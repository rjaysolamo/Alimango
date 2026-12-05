//! Ordered, fail-closed orchestration for preparing a verified update.
//!
//! This module stops at a durable staging boundary. It does not extract
//! archives, activate releases, or bypass platform installation policies.

use std::{
    error::Error,
    fmt,
    fs::File,
    io::{self, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use crate::{
    compatibility::{CompatibilityError, CompatibilityPolicy},
    crypto::{ReleaseSignature, TrustedKeyring, VerificationError, verify_package},
    downloader::{DownloadConfig, DownloadError, HttpsTransport, download_package},
    manifest::{Manifest, ReleaseId, Version},
    staging::{StagingArea, StagingError, StagingPolicy},
};

#[derive(Debug)]
pub enum UpdatePipelineError {
    Signature(VerificationError),
    Compatibility(CompatibilityError),
    Download(DownloadError),
    Staging(StagingError),
    StagedPackageVerification(VerificationError),
    Io(io::Error),
}

impl fmt::Display for UpdatePipelineError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Signature(error) => {
                write!(formatter, "release authenticity check failed: {error}")
            }
            Self::Compatibility(error) => {
                write!(formatter, "release compatibility check failed: {error}")
            }
            Self::Download(error) => write!(formatter, "package download failed: {error}"),
            Self::Staging(error) => write!(formatter, "package staging failed: {error}"),
            Self::StagedPackageVerification(error) => {
                write!(formatter, "staged package verification failed: {error}")
            }
            Self::Io(error) => write!(formatter, "update pipeline file operation failed: {error}"),
        }
    }
}

impl Error for UpdatePipelineError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Signature(error) | Self::StagedPackageVerification(error) => Some(error),
            Self::Compatibility(error) => Some(error),
            Self::Download(error) => Some(error),
            Self::Staging(error) => Some(error),
            Self::Io(error) => Some(error),
        }
    }
}

/// A verified package directory ready for a platform-approved installer.
///
/// The caller owns cleanup and must retain the directory until installation
/// or any required recovery operation has completed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedUpdate {
    release_id: ReleaseId,
    version: Version,
    staging_directory: PathBuf,
}

impl PreparedUpdate {
    pub fn release_id(&self) -> &ReleaseId {
        &self.release_id
    }

    pub const fn version(&self) -> Version {
        self.version
    }

    pub fn staging_directory(&self) -> &Path {
        &self.staging_directory
    }
}

/// Inputs required to prepare one authenticated and compatible release.
pub struct UpdateRequest<'a> {
    pub manifest: &'a Manifest,
    pub signature: &'a ReleaseSignature,
    pub keyring: &'a TrustedKeyring,
    pub compatibility: &'a CompatibilityPolicy,
    pub download_config: DownloadConfig,
    pub staging_parent: &'a Path,
    pub staging_policy: StagingPolicy,
    pub staged_relative_path: &'a Path,
}

/// Verifies, downloads, re-verifies, and stages one release in strict order.
///
/// The caller supplies an empty, readable/writable scratch file. The HTTPS
/// transport must enforce certificate and hostname validation, HTTPS-only
/// redirects, and finite timeouts. No staging directory is retained on error.
pub fn prepare_update<T: HttpsTransport>(
    request: UpdateRequest<'_>,
    transport: &mut T,
    download_file: &mut File,
) -> Result<PreparedUpdate, UpdatePipelineError> {
    request
        .keyring
        .verify_manifest(request.manifest, request.signature)
        .map_err(UpdatePipelineError::Signature)?;
    request
        .compatibility
        .validate(request.manifest)
        .map_err(UpdatePipelineError::Compatibility)?;

    download_package(
        request.manifest.package(),
        transport,
        download_file,
        request.download_config,
    )
    .map_err(UpdatePipelineError::Download)?;
    download_file
        .seek(SeekFrom::Start(0))
        .map_err(UpdatePipelineError::Io)?;

    let mut staging = StagingArea::create(request.staging_parent, request.staging_policy)
        .map_err(UpdatePipelineError::Staging)?;
    staging
        .write_file(request.staged_relative_path, download_file)
        .map_err(UpdatePipelineError::Staging)?;

    let staged_path = staging.root().join(request.staged_relative_path);
    let mut staged_file = File::open(staged_path).map_err(UpdatePipelineError::Io)?;
    verify_package(request.manifest.package(), &mut staged_file)
        .map_err(UpdatePipelineError::StagedPackageVerification)?;

    Ok(PreparedUpdate {
        release_id: request.manifest.release_id().clone(),
        version: request.manifest.version(),
        staging_directory: staging.persist(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        compatibility::CompatibilityPolicy,
        crypto::{KeyId, ReleaseSignature, TrustedKeyring, canonical_manifest_bytes},
        downloader::{DownloadResponse, HttpsTransport},
        manifest::{
            AppId, Architecture, CURRENT_SCHEMA_VERSION, HttpsUrl, ManifestDetails, Package,
            PackageFormat, Platform, ReleaseChannel, Sha256Digest, Target,
        },
    };
    use ed25519_dalek::{Signer, SigningKey};
    use sha2::{Digest, Sha256};
    use std::{
        collections::VecDeque,
        fs::{self, OpenOptions},
        io::{self, Cursor},
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(0);

    struct FakeTransport {
        responses: VecDeque<DownloadResponse>,
        requests: usize,
    }

    impl HttpsTransport for FakeTransport {
        fn get(
            &mut self,
            _: &HttpsUrl,
            _: Option<u64>,
            _: Option<&str>,
        ) -> io::Result<DownloadResponse> {
            self.requests += 1;
            self.responses
                .pop_front()
                .ok_or_else(|| io::Error::other("no response configured"))
        }
    }

    fn manifest(bytes: &[u8]) -> Result<Manifest, Box<dyn Error>> {
        Ok(Manifest::new(ManifestDetails {
            schema_version: CURRENT_SCHEMA_VERSION,
            app_id: AppId::new("ph.suki.mobile")?,
            release_id: crate::manifest::ReleaseId::new("release-015")?,
            version: Version::new(1, 5, 0),
            channel: ReleaseChannel::Stable,
            target: Target::new(Platform::Android, Architecture::Arm64),
            package: Package::new(
                HttpsUrl::new("https://updates.example.com/suki.zip")?,
                bytes.len() as u64,
                Sha256Digest::new(format!("{:x}", Sha256::digest(bytes)))?,
                PackageFormat::Raw,
            )?,
        })?)
    }

    fn signed_release(
        manifest: &Manifest,
    ) -> Result<(TrustedKeyring, ReleaseSignature), Box<dyn Error>> {
        let signing_key = SigningKey::from_bytes(&[7; 32]);
        let key_id = KeyId::new("release-key-1")?;
        let mut keyring = TrustedKeyring::new();
        keyring.insert(key_id.clone(), signing_key.verifying_key().to_bytes())?;
        let signature = signing_key.sign(&canonical_manifest_bytes(manifest));
        Ok((keyring, ReleaseSignature::new(key_id, signature.to_bytes())))
    }

    fn compatibility() -> Result<CompatibilityPolicy, Box<dyn Error>> {
        Ok(CompatibilityPolicy::new(
            AppId::new("ph.suki.mobile")?,
            Target::new(Platform::Android, Architecture::Arm64),
            ReleaseChannel::Stable,
            Version::new(1, 4, 0),
            vec![PackageFormat::Raw],
        ))
    }

    fn test_paths() -> Result<(PathBuf, PathBuf, File), Box<dyn Error>> {
        let id = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "alimango-pipeline-test-{}-{id}",
            std::process::id()
        ));
        fs::create_dir(&root)?;
        let download_path = root.join("download.tmp");
        let download_file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&download_path)?;
        Ok((root, download_path, download_file))
    }

    fn transport(bytes: &[u8]) -> FakeTransport {
        FakeTransport {
            responses: VecDeque::from([DownloadResponse::new(
                200,
                Some(bytes.len() as u64),
                None,
                Some("\"release-1\"".to_owned()),
                Cursor::new(bytes.to_vec()),
            )]),
            requests: 0,
        }
    }

    #[test]
    fn verifies_downloads_and_stages_a_signed_compatible_release() -> Result<(), Box<dyn Error>> {
        let bytes = b"verified update payload";
        let manifest = manifest(bytes)?;
        let (keyring, signature) = signed_release(&manifest)?;
        let mut transport = transport(bytes);
        let (root, download_path, mut download_file) = test_paths()?;

        let prepared = prepare_update(
            UpdateRequest {
                manifest: &manifest,
                signature: &signature,
                keyring: &keyring,
                compatibility: &compatibility()?,
                download_config: DownloadConfig::default(),
                staging_parent: &root,
                staging_policy: StagingPolicy::new(2, 1024, 1024),
                staged_relative_path: Path::new("package/update.bin"),
            },
            &mut transport,
            &mut download_file,
        )?;

        assert_eq!(transport.requests, 1);
        assert_eq!(prepared.release_id().as_str(), "release-015");
        assert_eq!(prepared.version(), Version::new(1, 5, 0));
        assert_eq!(
            fs::read(prepared.staging_directory().join("package/update.bin"))?,
            bytes
        );
        fs::remove_dir_all(prepared.staging_directory())?;
        drop(download_file);
        fs::remove_file(download_path)?;
        fs::remove_dir(root)?;
        Ok(())
    }

    #[test]
    fn rejects_invalid_signature_before_network_access() -> Result<(), Box<dyn Error>> {
        let bytes = b"verified update payload";
        let manifest = manifest(bytes)?;
        let (keyring, _) = signed_release(&manifest)?;
        let wrong_key = SigningKey::from_bytes(&[8; 32]);
        let signature = wrong_key.sign(&canonical_manifest_bytes(&manifest));
        let signature = ReleaseSignature::new(KeyId::new("release-key-1")?, signature.to_bytes());
        let mut transport = FakeTransport {
            responses: VecDeque::new(),
            requests: 0,
        };
        let (root, download_path, mut download_file) = test_paths()?;

        let result = prepare_update(
            UpdateRequest {
                manifest: &manifest,
                signature: &signature,
                keyring: &keyring,
                compatibility: &compatibility()?,
                download_config: DownloadConfig::default(),
                staging_parent: &root,
                staging_policy: StagingPolicy::new(2, 1024, 1024),
                staged_relative_path: Path::new("package/update.bin"),
            },
            &mut transport,
            &mut download_file,
        );

        assert!(matches!(result, Err(UpdatePipelineError::Signature(_))));
        assert_eq!(transport.requests, 0);
        drop(download_file);
        fs::remove_file(download_path)?;
        fs::remove_dir(root)?;
        Ok(())
    }

    #[test]
    fn rejects_incompatible_release_before_network_access() -> Result<(), Box<dyn Error>> {
        let bytes = b"verified update payload";
        let manifest = manifest(bytes)?;
        let (keyring, signature) = signed_release(&manifest)?;
        let incompatible = CompatibilityPolicy::new(
            AppId::new("ph.other.mobile")?,
            Target::new(Platform::Android, Architecture::Arm64),
            ReleaseChannel::Stable,
            Version::new(1, 4, 0),
            vec![PackageFormat::Raw],
        );
        let mut transport = FakeTransport {
            responses: VecDeque::new(),
            requests: 0,
        };
        let (root, download_path, mut download_file) = test_paths()?;

        let result = prepare_update(
            UpdateRequest {
                manifest: &manifest,
                signature: &signature,
                keyring: &keyring,
                compatibility: &incompatible,
                download_config: DownloadConfig::default(),
                staging_parent: &root,
                staging_policy: StagingPolicy::new(2, 1024, 1024),
                staged_relative_path: Path::new("package/update.bin"),
            },
            &mut transport,
            &mut download_file,
        );

        assert!(matches!(result, Err(UpdatePipelineError::Compatibility(_))));
        assert_eq!(transport.requests, 0);
        drop(download_file);
        fs::remove_file(download_path)?;
        fs::remove_dir(root)?;
        Ok(())
    }
}
