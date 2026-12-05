//! Typed release-manifest model and validation.
//!
//! This module does not parse a wire format, download packages, or verify
//! signatures. Those responsibilities are intentionally separate milestones.

use std::{error::Error, fmt, str::FromStr};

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
            Self::InvalidAppId => formatter.write_str("invalid application identifier"),
            Self::InvalidReleaseId => formatter.write_str("invalid release identifier"),
            Self::InvalidVersion => formatter.write_str("version must be MAJOR.MINOR.PATCH"),
            Self::InvalidPackageUrl => formatter.write_str("package URL must use HTTPS"),
            Self::InvalidDigest => {
                formatter.write_str("SHA-256 digest must be 64 hexadecimal characters")
            },
            Self::EmptyPackage => formatter.write_str("package size must be greater than zero"),
            Self::UnsupportedSchemaVersion(version) => {
                write!(formatter, "unsupported manifest schema version {version}")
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
                    && label.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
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
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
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
        Self {
            major,
            minor,
            patch,
        }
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
        let version = Self::new(
            parse_version_part(parts.next())?,
            parse_version_part(parts.next())?,
            parse_version_part(parts.next())?,
        );
        if parts.next().is_some() {
            return Err(ManifestError::InvalidVersion);
        }
        Ok(version)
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
        let Some(rest) = value.strip_prefix("https://") else {
            return Err(ManifestError::InvalidPackageUrl);
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let host = authority.split(':').next().unwrap_or_default();
        let valid_host = !host.is_empty()
            && host.split('.').all(|label| {
                !label.is_empty()
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            });
        let valid_port = authority
            .strip_prefix(host)
            .filter(|suffix| !suffix.is_empty())
            .is_none_or(|suffix| {
                suffix.strip_prefix(':').is_some_and(|port| {
                    !port.is_empty()
                        && port.bytes().all(|byte| byte.is_ascii_digit())
                        && port.parse::<u16>().is_ok_and(|port| port != 0)
                })
            });
        if !valid_host
            || !valid_port
            || authority.contains('@')
            || value
                .bytes()
                .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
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
pub struct ManifestDetails {
    pub schema_version: u32,
    pub app_id: AppId,
    pub release_id: ReleaseId,
    pub version: Version,
    pub channel: ReleaseChannel,
    pub target: Target,
    pub package: Package,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest(ManifestDetails);

impl Manifest {
    pub fn new(details: ManifestDetails) -> Result<Self, ManifestError> {
        if details.schema_version != CURRENT_SCHEMA_VERSION {
            return Err(ManifestError::UnsupportedSchemaVersion(
                details.schema_version,
            ));
        }
        Ok(Self(details))
    }

    pub const fn schema_version(&self) -> u32 {
        self.0.schema_version
    }

    pub fn app_id(&self) -> &AppId {
        &self.0.app_id
    }

    pub fn release_id(&self) -> &ReleaseId {
        &self.0.release_id
    }

    pub const fn version(&self) -> Version {
        self.0.version
    }

    pub const fn channel(&self) -> ReleaseChannel {
        self.0.channel
    }

    pub const fn target(&self) -> Target {
        self.0.target
    }

    pub fn package(&self) -> &Package {
        &self.0.package
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package() -> Result<Package, ManifestError> {
        Package::new(
            HttpsUrl::new("https://updates.example.com/app.zip")?,
            1024,
            Sha256Digest::new("a".repeat(64))?,
            PackageFormat::Zip,
        )
    }

    fn manifest() -> Result<Manifest, ManifestError> {
        Manifest::new(ManifestDetails {
            schema_version: CURRENT_SCHEMA_VERSION,
            app_id: AppId::new("ph.suki.mobile")?,
            release_id: ReleaseId::new("release-001")?,
            version: Version::new(1, 2, 3),
            channel: ReleaseChannel::Stable,
            target: Target::new(Platform::Android, Architecture::Arm64),
            package: package()?,
        })
    }

    #[test]
    fn accepts_valid_manifest() -> Result<(), ManifestError> {
        let value = manifest()?;
        assert_eq!(value.version(), Version::new(1, 2, 3));
        assert_eq!(value.target().platform(), Platform::Android);
        assert_eq!(value.package().size_bytes(), 1024);
        Ok(())
    }

    #[test]
    fn rejects_invalid_identifiers() {
        assert!(AppId::new("Suki").is_err());
        assert!(AppId::new("ph..suki").is_err());
        assert!(ReleaseId::new("").is_err());
        assert!(ReleaseId::new("../release").is_err());
    }

    #[test]
    fn parses_strict_numeric_versions() {
        assert_eq!("1.2.3".parse::<Version>(), Ok(Version::new(1, 2, 3)));
        assert!("01.2.3".parse::<Version>().is_err());
        assert!("1.2".parse::<Version>().is_err());
        assert!("1.2.3-beta".parse::<Version>().is_err());
    }

    #[test]
    fn versions_are_ordered_numerically() {
        assert!(Version::new(1, 10, 0) > Version::new(1, 9, 9));
    }

    #[test]
    fn rejects_invalid_package_urls() {
        assert!(HttpsUrl::new("http://updates.example.com/app.zip").is_err());
        assert!(HttpsUrl::new("https:///app.zip").is_err());
        assert!(HttpsUrl::new("https://user@example.com/app.zip").is_err());
        assert!(HttpsUrl::new("https://example.com:abc/app.zip").is_err());
    }

    #[test]
    fn normalizes_sha256_digest() -> Result<(), ManifestError> {
        let digest = Sha256Digest::new("A".repeat(64))?;
        assert_eq!(digest.as_str(), "a".repeat(64));
        assert!(Sha256Digest::new("abc").is_err());
        Ok(())
    }

    #[test]
    fn rejects_zero_byte_packages() {
        let url = HttpsUrl::new("https://updates.example.com/app.zip");
        let digest = Sha256Digest::new("a".repeat(64));
        assert!(matches!(
            (url, digest),
            (Ok(url), Ok(digest))
                if matches!(Package::new(url, 0, digest, PackageFormat::Zip), Err(ManifestError::EmptyPackage))
        ));
    }

    #[test]
    fn rejects_unknown_schema_versions() -> Result<(), ManifestError> {
        let result = Manifest::new(ManifestDetails {
            schema_version: CURRENT_SCHEMA_VERSION + 1,
            app_id: AppId::new("ph.suki.mobile")?,
            release_id: ReleaseId::new("release-001")?,
            version: Version::new(1, 0, 0),
            channel: ReleaseChannel::Stable,
            target: Target::new(Platform::Android, Architecture::Arm64),
            package: package()?,
        });
        assert!(matches!(
            result,
            Err(ManifestError::UnsupportedSchemaVersion(version))
                if version == CURRENT_SCHEMA_VERSION + 1
        ));
        Ok(())
    }
}
