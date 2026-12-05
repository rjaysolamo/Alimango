//! Typed release-manifest model and validation.
//!
//! This module deliberately does not parse JSON, fetch packages, or verify
//! signatures. Those concerns belong to later milestones.

use std::error::Error;
use std::fmt;
use std::str::FromStr;

pub const CURRENT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    InvalidAppId,
    InvalidReleaseId,
    InvalidVersion,
    InvalidPackageUrl,
    InvalidDigest,
    EmptyPackage,
    UnsupportedSchemaVersion(u32),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAppId => formatter.write_str("application identifier is invalid"),
            Self::InvalidReleaseId => formatter.write_str("release identifier is invalid"),
            Self::InvalidVersion => formatter.write_str("version must use MAJOR.MINOR.PATCH numeric form"),
            Self::InvalidPackageUrl => formatter.write_str("package URL must be a valid HTTPS URL"),
            Self::InvalidDigest => formatter.write_str("SHA-256 digest must contain exactly 64 hexadecimal characters"),
            Self::EmptyPackage => formatter.write_str("package size must be greater than zero"),
            Self::UnsupportedSchemaVersion(version) => {
                write!(formatter, "manifest schema version {version} is unsupported")
            }
        }
    }
}

impl Error for ManifestError {}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AppId(String);

impl AppId {
    pub fn new(value: impl Into<String>) -> Result<Self, ManifestError> {
        let value = value.into();
        let valid = value.split('.').count() >= 2
            && value.split('.').all(|label| {
                !label.is_empty()
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
            });

        if !valid {
            return Err(ManifestError::InvalidAppId);
        }

        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReleaseId(String);

impl ReleaseId {
    pub fn new(value: impl Into<String>) -> Result<Self, ManifestError> {
        let value = value.into();
        let valid = !value.is_empty()
            && value.len() <= 128
            && value.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
            });

        if !valid {
            return Err(ManifestError::InvalidReleaseId);
        }

        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
}

impl Version {
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self { major, minor, patch }
    }

    pub const fn major(self) -> u64 {
        self.major
    }

    pub const fn minor(self) -> u64 {
        self.minor
    }

    pub const fn patch(self) -> u64 {
        self.patch
    }
}

impl FromStr for Version {
    type Err = ManifestError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let mut parts = value.split('.');
        let major = parse_version_part(parts.next())?;
        let minor = parse_version_part(parts.next())?;
        let patch = parse_version_part(parts.next())?;

        if parts.next().is_some() {
            return Err(ManifestError::InvalidVersion);
        }

        Ok(Self::new(major, minor, patch))
    }
}

fn parse_version_part(value: Option<&str>) -> Result<u64, ManifestError> {
    let value = value.ok_or(ManifestError::InvalidVersion)?;
    if value.is_empty()
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(ManifestError::InvalidVersion);
    }

    value.parse().map_err(|_| ManifestError::InvalidVersion)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReleaseChannel {
    Stable,
    Beta,
    Alpha,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    Android,
    Ios,
    Linux,
    Macos,
    Windows,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Architecture {
    Arm64,
    X86_64,
    Wasm32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Target {
    platform: Platform,
    architecture: Architecture,
}

impl Target {
    pub const fn new(platform: Platform, architecture: Architecture) -> Self {
        Self {
            platform,
            architecture,
        }
    }

    pub const fn platform(self) -> Platform {
        self.platform
    }

    pub const fn architecture(self) -> Architecture {
        self.architecture
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HttpsUrl(String);

impl HttpsUrl {
    pub fn new(value: impl Into<String>) -> Result<Self, ManifestError> {
        let value = value.into();
        let Some(authority_and_path) = value.strip_prefix("https://") else {
            return Err(ManifestError::InvalidPackageUrl);
        };
        let authority = authority_and_path
            .split(['/', '?', '#'])
            .next()
            .unwrap_or_default();

        if authority.is_empty()
            || authority.contains('@')
            || value.bytes().any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
        {
            return Err(ManifestError::InvalidPackageUrl);
        }

        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Sha256Digest(String);

impl Sha256Digest {
    pub fn new(value: impl Into<String>) -> Result<Self, ManifestError> {
        let value = value.into();
        if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ManifestError::InvalidDigest);
        }

        Ok(Self(value.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PackageFormat {
    Zip,
    TarGz,
    Raw,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    url: HttpsUrl,
    size_bytes: u64,
    sha256: Sha256Digest,
    format: PackageFormat,
}

impl Package {
    pub fn new(
        url: HttpsUrl,
        size_bytes: u64,
        sha256: Sha256Digest,
        format: PackageFormat,
    ) -> Result<Self, ManifestError> {
        if size_bytes == 0 {
            return Err(ManifestError::EmptyPackage);
        }

        Ok(Self {
            url,
            size_bytes,
            sha256,
            format,
        })
    }

    pub fn url(&self) -> &HttpsUrl {
        &self.url
    }

    pub const fn size_bytes(&self) -> u64 {
        self.size_bytes
    }

    pub fn sha256(&self) -> &Sha256Digest {
        &self.sha256
    }

    pub const fn format(&self) -> PackageFormat {
        self.format
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    schema_version: u32,
    app_id: AppId,
    release_id: ReleaseId,
    version: Version,
    channel: ReleaseChannel,
    target: Target,
    package: Package,
}

impl Manifest {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        schema_version: u32,
        app_id: AppId,
        release_id: ReleaseId,
        version: Version,
        channel: ReleaseChannel,
        target: Target,
        package: Package,
    ) -> Result<Self, ManifestError> {
        if schema_version != CURRENT_SCHEMA_VERSION {
            return Err(ManifestError::UnsupportedSchemaVersion(schema_version));
        }

        Ok(Self {
            schema_version,
            app_id,
            release_id,
            version,
            channel,
            target,
            package,
        })
    }

    pub const fn schema_version(&self) -> u32 {
        self.schema_version
    }

    pub fn app_id(&self) -> &AppId {
        &self.app_id
    }

    pub fn release_id(&self) -> &ReleaseId {
        &self.release_id
    }

    pub const fn version(&self) -> Version {
        self.version
    }

    pub const fn channel(&self) -> ReleaseChannel {
        self.channel
    }

    pub const fn target(&self) -> Target {
        self.target
    }

    pub fn package(&self) -> &Package {
        &self.package
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package() -> Package {
        let url = HttpsUrl::new("https://updates.example.com/app.zip")
            .expect("test URL should be valid");
        let digest = Sha256Digest::new("a".repeat(64))
            .expect("test digest should be valid");
        Package::new(url, 1024, digest, PackageFormat::Zip)
            .expect("test package should be valid")
    }

    fn manifest() -> Manifest {
        Manifest::new(
            CURRENT_SCHEMA_VERSION,
            AppId::new("ph.suki.mobile").expect("test app id should be valid"),
            ReleaseId::new("release-001").expect("test release id should be valid"),
            Version::new(1, 2, 3),
            ReleaseChannel::Stable,
            Target::new(Platform::Android, Architecture::Arm64),
            package(),
        )
        .expect("test manifest should be valid")
    }

    #[test]
    fn accepts_valid_manifest() {
        let value = manifest();
        assert_eq!(value.version(), Version::new(1, 2, 3));
        assert_eq!(value.target().platform(), Platform::Android);
        assert_eq!(value.package().size_bytes(), 1024);
    }

    #[test]
    fn rejects_invalid_application_identifier() {
        assert_eq!(AppId::new("Suki").unwrap_err(), ManifestError::InvalidAppId);
        assert_eq!(AppId::new("ph..suki").unwrap_err(), ManifestError::InvalidAppId);
    }

    #[test]
    fn rejects_invalid_release_identifier() {
        assert_eq!(ReleaseId::new("").unwrap_err(), ManifestError::InvalidReleaseId);
        assert_eq!(ReleaseId::new("../release").unwrap_err(), ManifestError::InvalidReleaseId);
    }

    #[test]
    fn parses_strict_numeric_versions() {
        assert_eq!("1.2.3".parse::<Version>().unwrap(), Version::new(1, 2, 3));
        assert!("01.2.3".parse::<Version>().is_err());
        assert!("1.2".parse::<Version>().is_err());
        assert!("1.2.3-beta".parse::<Version>().is_err());
    }

    #[test]
    fn versions_are_ordered_numerically() {
        assert!(Version::new(1, 10, 0) > Version::new(1, 9, 9));
    }

    #[test]
    fn rejects_non_https_package_urls() {
        assert!(HttpsUrl::new("http://updates.example.com/app.zip").is_err());
        assert!(HttpsUrl::new("https:///app.zip").is_err());
        assert!(HttpsUrl::new("https://user@example.com/app.zip").is_err());
    }

    #[test]
    fn normalizes_sha256_digest_to_lowercase() {
        let digest = Sha256Digest::new("A".repeat(64)).unwrap();
        assert_eq!(digest.as_str(), "a".repeat(64));
        assert!(Sha256Digest::new("abc").is_err());
    }

    #[test]
    fn rejects_zero_byte_packages() {
        let url = HttpsUrl::new("https://updates.example.com/app.zip").unwrap();
        let digest = Sha256Digest::new("a".repeat(64)).unwrap();
        assert_eq!(
            Package::new(url, 0, digest, PackageFormat::Zip).unwrap_err(),
            ManifestError::EmptyPackage
        );
    }

    #[test]
    fn rejects_unknown_schema_versions() {
        let result = Manifest::new(
            CURRENT_SCHEMA_VERSION + 1,
            AppId::new("ph.suki.mobile").unwrap(),
            ReleaseId::new("release-001").unwrap(),
            Version::new(1, 0, 0),
            ReleaseChannel::Stable,
            Target::new(Platform::Android, Architecture::Arm64),
            package(),
        );

        assert_eq!(
            result.unwrap_err(),
            ManifestError::UnsupportedSchemaVersion(CURRENT_SCHEMA_VERSION + 1)
        );
    }
}
