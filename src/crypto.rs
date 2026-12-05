//! Release authenticity and package-integrity verification.
//!
//! The signed representation is a deterministic binary encoding, not a
//! serialization of Rust's Debug output or an unspecified JSON document.
//! Changes to this encoding require a new domain/version identifier.

use std::{
    collections::BTreeMap,
    error::Error,
    fmt,
    io::{self, Read},
};

use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};

use crate::manifest::{Architecture, Manifest, Package, PackageFormat, Platform, ReleaseChannel};

const SIGNING_DOMAIN: &[u8] = b"ALIMANGO-MANIFEST-V1\0";
const READ_BUFFER_SIZE: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct KeyId(String);

impl KeyId {
    pub fn new(value: impl Into<String>) -> Result<Self, VerificationError> {
        let value = value.into();
        let valid = !value.is_empty()
            && value.len() <= 64
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
        if !valid {
            return Err(VerificationError::InvalidKeyId);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseSignature {
    key_id: KeyId,
    bytes: [u8; 64],
}

impl ReleaseSignature {
    pub const fn new(key_id: KeyId, bytes: [u8; 64]) -> Self {
        Self { key_id, bytes }
    }

    pub fn key_id(&self) -> &KeyId {
        &self.key_id
    }
}

#[derive(Debug, Default)]
pub struct TrustedKeyring {
    keys: BTreeMap<KeyId, VerifyingKey>,
}

impl TrustedKeyring {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, key_id: KeyId, public_key: [u8; 32]) -> Result<(), VerificationError> {
        if self.keys.contains_key(&key_id) {
            return Err(VerificationError::DuplicateKey);
        }
        let key = VerifyingKey::from_bytes(&public_key)
            .map_err(|_| VerificationError::InvalidPublicKey)?;
        self.keys.insert(key_id, key);
        Ok(())
    }

    pub fn remove(&mut self, key_id: &KeyId) -> bool {
        self.keys.remove(key_id).is_some()
    }

    pub fn contains(&self, key_id: &KeyId) -> bool {
        self.keys.contains_key(key_id)
    }

    pub fn verify_manifest(
        &self,
        manifest: &Manifest,
        signature: &ReleaseSignature,
    ) -> Result<(), VerificationError> {
        let key = self
            .keys
            .get(signature.key_id())
            .ok_or(VerificationError::UnknownKey)?;
        let signature = Signature::from_bytes(&signature.bytes);
        key.verify_strict(&canonical_manifest_bytes(manifest), &signature)
            .map_err(|_| VerificationError::InvalidSignature)
    }
}

/// Encodes every security-relevant M1 manifest field in a stable byte order.
///
/// Strings use an unsigned 64-bit big-endian byte length followed by UTF-8.
/// Integers use fixed-width big-endian encoding. Enum values use explicit
/// one-byte tags. The domain prefix prevents cross-protocol signature reuse.
pub fn canonical_manifest_bytes(manifest: &Manifest) -> Vec<u8> {
    let mut output = Vec::with_capacity(256);
    output.extend_from_slice(SIGNING_DOMAIN);
    output.extend_from_slice(&manifest.schema_version().to_be_bytes());
    append_string(&mut output, manifest.app_id().as_str());
    append_string(&mut output, manifest.release_id().as_str());

    let version = manifest.version();
    output.extend_from_slice(&version.major().to_be_bytes());
    output.extend_from_slice(&version.minor().to_be_bytes());
    output.extend_from_slice(&version.patch().to_be_bytes());

    output.push(channel_tag(manifest.channel()));
    output.push(platform_tag(manifest.target().platform()));
    output.push(architecture_tag(manifest.target().architecture()));

    let package = manifest.package();
    append_string(&mut output, package.url().as_str());
    output.extend_from_slice(&package.size_bytes().to_be_bytes());
    append_string(&mut output, package.sha256().as_str());
    output.push(format_tag(package.format()));
    output
}

fn append_string(output: &mut Vec<u8>, value: &str) {
    output.extend_from_slice(&(value.len() as u64).to_be_bytes());
    output.extend_from_slice(value.as_bytes());
}

const fn channel_tag(channel: ReleaseChannel) -> u8 {
    match channel {
        ReleaseChannel::Stable => 0,
        ReleaseChannel::Beta => 1,
        ReleaseChannel::Alpha => 2,
    }
}

const fn platform_tag(platform: Platform) -> u8 {
    match platform {
        Platform::Android => 0,
        Platform::Ios => 1,
        Platform::Linux => 2,
        Platform::Macos => 3,
        Platform::Windows => 4,
    }
}

const fn architecture_tag(architecture: Architecture) -> u8 {
    match architecture {
        Architecture::Arm64 => 0,
        Architecture::X86_64 => 1,
        Architecture::Wasm32 => 2,
    }
}

const fn format_tag(format: PackageFormat) -> u8 {
    match format {
        PackageFormat::Zip => 0,
        PackageFormat::TarGz => 1,
        PackageFormat::Raw => 2,
    }
}

/// Reads a package incrementally and verifies both its declared size and SHA-256.
///
/// The reader is consumed only up to the declared size plus one read chunk;
/// oversized input is rejected immediately without buffering the whole file.
pub fn verify_package<R: Read>(package: &Package, reader: &mut R) -> Result<(), VerificationError> {
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; READ_BUFFER_SIZE];
    let mut actual_size = 0_u64;

    loop {
        let read = reader.read(&mut buffer).map_err(VerificationError::Io)?;
        if read == 0 {
            break;
        }
        actual_size = actual_size
            .checked_add(read as u64)
            .ok_or(VerificationError::PackageSizeOverflow)?;
        if actual_size > package.size_bytes() {
            return Err(VerificationError::PackageSizeMismatch {
                expected: package.size_bytes(),
                actual: actual_size,
            });
        }
        hasher.update(&buffer[..read]);
    }

    if actual_size != package.size_bytes() {
        return Err(VerificationError::PackageSizeMismatch {
            expected: package.size_bytes(),
            actual: actual_size,
        });
    }

    let actual_digest = format!("{:x}", hasher.finalize());
    if actual_digest != package.sha256().as_str() {
        return Err(VerificationError::DigestMismatch);
    }
    Ok(())
}

#[derive(Debug)]
pub enum VerificationError {
    InvalidKeyId,
    DuplicateKey,
    InvalidPublicKey,
    UnknownKey,
    InvalidSignature,
    PackageSizeMismatch { expected: u64, actual: u64 },
    PackageSizeOverflow,
    DigestMismatch,
    Io(io::Error),
}

impl fmt::Display for VerificationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidKeyId => formatter.write_str("invalid signing key identifier"),
            Self::DuplicateKey => formatter.write_str("signing key identifier already exists"),
            Self::InvalidPublicKey => formatter.write_str("invalid Ed25519 public key"),
            Self::UnknownKey => formatter.write_str("signing key is not trusted"),
            Self::InvalidSignature => formatter.write_str("release signature is invalid"),
            Self::PackageSizeMismatch { expected, actual } => write!(
                formatter,
                "package size mismatch: expected {expected}, received {actual}"
            ),
            Self::PackageSizeOverflow => formatter.write_str("package size counter overflowed"),
            Self::DigestMismatch => formatter.write_str("package SHA-256 digest does not match"),
            Self::Io(error) => write!(formatter, "package read failed: {error}"),
        }
    }
}

impl Error for VerificationError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use ed25519_dalek::{Signer, SigningKey};
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::manifest::{
        AppId, Architecture, CURRENT_SCHEMA_VERSION, HttpsUrl, ManifestDetails, Package,
        PackageFormat, Platform, ReleaseId, Sha256Digest, Target, Version,
    };

    fn package(bytes: &[u8]) -> Result<Package, crate::manifest::ManifestError> {
        Package::new(
            HttpsUrl::new("https://updates.example.com/app.zip")?,
            bytes.len() as u64,
            Sha256Digest::new(format!("{:x}", Sha256::digest(bytes)))?,
            PackageFormat::Zip,
        )
    }

    fn manifest(version: Version) -> Result<Manifest, crate::manifest::ManifestError> {
        Manifest::new(ManifestDetails {
            schema_version: CURRENT_SCHEMA_VERSION,
            app_id: AppId::new("ph.suki.mobile")?,
            release_id: ReleaseId::new("release-001")?,
            version,
            channel: ReleaseChannel::Stable,
            target: Target::new(Platform::Android, Architecture::Arm64),
            package: package(b"verified package")?,
        })
    }

    #[test]
    fn canonical_encoding_is_deterministic_and_domain_separated() -> Result<(), VerificationError> {
        let first =
            manifest(Version::new(1, 2, 3)).map_err(|_| VerificationError::InvalidSignature)?;
        let second =
            manifest(Version::new(1, 2, 3)).map_err(|_| VerificationError::InvalidSignature)?;
        let changed =
            manifest(Version::new(1, 2, 4)).map_err(|_| VerificationError::InvalidSignature)?;

        assert_eq!(
            canonical_manifest_bytes(&first),
            canonical_manifest_bytes(&second)
        );
        assert_ne!(
            canonical_manifest_bytes(&first),
            canonical_manifest_bytes(&changed)
        );
        assert!(canonical_manifest_bytes(&first).starts_with(SIGNING_DOMAIN));
        Ok(())
    }

    #[test]
    fn verifies_signature_from_trusted_key() -> Result<(), VerificationError> {
        let signing_key = SigningKey::from_bytes(&[7_u8; 32]);
        let manifest =
            manifest(Version::new(1, 2, 3)).map_err(|_| VerificationError::InvalidSignature)?;
        let signature_bytes = signing_key
            .sign(&canonical_manifest_bytes(&manifest))
            .to_bytes();
        let key_id = KeyId::new("release-2026")?;
        let signature = ReleaseSignature::new(key_id.clone(), signature_bytes);
        let mut keyring = TrustedKeyring::new();
        keyring.insert(key_id, signing_key.verifying_key().to_bytes())?;

        keyring.verify_manifest(&manifest, &signature)
    }

    #[test]
    fn rejects_manifest_tampering() -> Result<(), VerificationError> {
        let signing_key = SigningKey::from_bytes(&[9_u8; 32]);
        let original =
            manifest(Version::new(1, 2, 3)).map_err(|_| VerificationError::InvalidSignature)?;
        let modified =
            manifest(Version::new(1, 2, 4)).map_err(|_| VerificationError::InvalidSignature)?;
        let key_id = KeyId::new("release-key")?;
        let signature = ReleaseSignature::new(
            key_id.clone(),
            signing_key
                .sign(&canonical_manifest_bytes(&original))
                .to_bytes(),
        );
        let mut keyring = TrustedKeyring::new();
        keyring.insert(key_id, signing_key.verifying_key().to_bytes())?;

        assert!(matches!(
            keyring.verify_manifest(&modified, &signature),
            Err(VerificationError::InvalidSignature)
        ));
        Ok(())
    }

    #[test]
    fn rejects_unknown_and_revoked_keys() -> Result<(), VerificationError> {
        let signing_key = SigningKey::from_bytes(&[3_u8; 32]);
        let manifest =
            manifest(Version::new(1, 0, 0)).map_err(|_| VerificationError::InvalidSignature)?;
        let key_id = KeyId::new("rotated-key")?;
        let signature = ReleaseSignature::new(
            key_id.clone(),
            signing_key
                .sign(&canonical_manifest_bytes(&manifest))
                .to_bytes(),
        );
        let mut keyring = TrustedKeyring::new();

        assert!(matches!(
            keyring.verify_manifest(&manifest, &signature),
            Err(VerificationError::UnknownKey)
        ));
        keyring.insert(key_id.clone(), signing_key.verifying_key().to_bytes())?;
        assert!(keyring.remove(&key_id));
        assert!(matches!(
            keyring.verify_manifest(&manifest, &signature),
            Err(VerificationError::UnknownKey)
        ));
        Ok(())
    }

    #[test]
    fn rejects_duplicate_key_ids() -> Result<(), VerificationError> {
        let signing_key = SigningKey::from_bytes(&[4_u8; 32]);
        let key_id = KeyId::new("primary")?;
        let mut keyring = TrustedKeyring::new();
        keyring.insert(key_id.clone(), signing_key.verifying_key().to_bytes())?;
        assert!(matches!(
            keyring.insert(key_id, signing_key.verifying_key().to_bytes()),
            Err(VerificationError::DuplicateKey)
        ));
        Ok(())
    }

    #[test]
    fn rejects_invalid_key_ids() {
        assert!(KeyId::new("").is_err());
        assert!(KeyId::new("../root").is_err());
        assert!(KeyId::new("x".repeat(65)).is_err());
    }

    #[test]
    fn verifies_package_stream_and_rejects_wrong_content() -> Result<(), VerificationError> {
        let content = b"verified package";
        let package = package(content).map_err(|_| VerificationError::DigestMismatch)?;
        verify_package(&package, &mut Cursor::new(content))?;
        assert!(matches!(
            verify_package(&package, &mut Cursor::new(b"tampered package")),
            Err(VerificationError::PackageSizeMismatch { .. })
        ));
        Ok(())
    }

    #[test]
    fn rejects_digest_mismatch_when_size_matches() -> Result<(), VerificationError> {
        let package =
            package(b"expected content").map_err(|_| VerificationError::DigestMismatch)?;
        assert!(matches!(
            verify_package(&package, &mut Cursor::new(b"tampered content")),
            Err(VerificationError::DigestMismatch)
        ));
        Ok(())
    }

    #[test]
    fn rejects_truncated_package() -> Result<(), VerificationError> {
        let package = package(b"expected content")
            .map_err(|_| VerificationError::DigestMismatch)?;
        assert!(matches!(
            verify_package(&package, &mut Cursor::new(b"short")),
            Err(VerificationError::PackageSizeMismatch { .. })
        ));
        Ok(())
    }
}
