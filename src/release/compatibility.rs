//! Fail-closed release compatibility checks performed before installation.
//!
//! Compatibility is evaluated independently from authenticity: callers must
//! verify the manifest signature before relying on a successful decision.

use std::fmt;

use crate::manifest::{AppId, Manifest, PackageFormat, ReleaseChannel, Target, Version};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompatibilityError {
    WrongApplication,
    WrongTarget,
    WrongChannel,
    UnsupportedPackageFormat,
    NotNewerRelease,
}

impl fmt::Display for CompatibilityError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::WrongApplication => "release targets a different application",
            Self::WrongTarget => "release targets a different platform or architecture",
            Self::WrongChannel => "release channel is not accepted by this installation",
            Self::UnsupportedPackageFormat => "package format is not supported by this host",
            Self::NotNewerRelease => "release version is not newer than the installed version",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for CompatibilityError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatibilityPolicy {
    app_id: AppId,
    target: Target,
    channel: ReleaseChannel,
    installed_version: Version,
    supported_formats: Vec<PackageFormat>,
}

impl CompatibilityPolicy {
    pub fn new(
        app_id: AppId,
        target: Target,
        channel: ReleaseChannel,
        installed_version: Version,
        supported_formats: Vec<PackageFormat>,
    ) -> Self {
        Self {
            app_id,
            target,
            channel,
            installed_version,
            supported_formats,
        }
    }

    /// Accepts only a strictly newer release matching every host constraint.
    pub fn validate(&self, manifest: &Manifest) -> Result<(), CompatibilityError> {
        if manifest.app_id() != &self.app_id {
            return Err(CompatibilityError::WrongApplication);
        }
        if manifest.target() != self.target {
            return Err(CompatibilityError::WrongTarget);
        }
        if manifest.channel() != self.channel {
            return Err(CompatibilityError::WrongChannel);
        }
        if !self
            .supported_formats
            .contains(&manifest.package().format())
        {
            return Err(CompatibilityError::UnsupportedPackageFormat);
        }
        if manifest.version() <= self.installed_version {
            return Err(CompatibilityError::NotNewerRelease);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{
        Architecture, CURRENT_SCHEMA_VERSION, HttpsUrl, ManifestDetails, Package, Platform,
        ReleaseId, Sha256Digest,
    };

    fn manifest(
        app_id: &str,
        target: Target,
        channel: ReleaseChannel,
        version: Version,
        format: PackageFormat,
    ) -> Result<Manifest, crate::manifest::ManifestError> {
        Manifest::new(ManifestDetails {
            schema_version: CURRENT_SCHEMA_VERSION,
            app_id: AppId::new(app_id)?,
            release_id: ReleaseId::new("release-002")?,
            version,
            channel,
            target,
            package: Package::new(
                HttpsUrl::new("https://updates.example.com/package")?,
                1,
                Sha256Digest::new("a".repeat(64))?,
                format,
            )?,
        })
    }

    fn policy() -> Result<CompatibilityPolicy, crate::manifest::ManifestError> {
        Ok(CompatibilityPolicy::new(
            AppId::new("ph.suki.mobile")?,
            Target::new(Platform::Android, Architecture::Arm64),
            ReleaseChannel::Stable,
            Version::new(1, 2, 0),
            vec![PackageFormat::Zip, PackageFormat::Raw],
        ))
    }

    #[test]
    fn accepts_matching_newer_release() -> Result<(), Box<dyn std::error::Error>> {
        let candidate = manifest(
            "ph.suki.mobile",
            Target::new(Platform::Android, Architecture::Arm64),
            ReleaseChannel::Stable,
            Version::new(1, 3, 0),
            PackageFormat::Zip,
        )?;
        policy()?.validate(&candidate)?;
        Ok(())
    }

    #[test]
    fn rejects_different_application() -> Result<(), Box<dyn std::error::Error>> {
        let candidate = manifest(
            "ph.other.mobile",
            Target::new(Platform::Android, Architecture::Arm64),
            ReleaseChannel::Stable,
            Version::new(1, 3, 0),
            PackageFormat::Zip,
        )?;
        assert_eq!(
            policy()?.validate(&candidate),
            Err(CompatibilityError::WrongApplication)
        );
        Ok(())
    }

    #[test]
    fn rejects_platform_and_architecture_mismatch() -> Result<(), Box<dyn std::error::Error>> {
        let candidate = manifest(
            "ph.suki.mobile",
            Target::new(Platform::Android, Architecture::X86_64),
            ReleaseChannel::Stable,
            Version::new(1, 3, 0),
            PackageFormat::Zip,
        )?;
        assert_eq!(
            policy()?.validate(&candidate),
            Err(CompatibilityError::WrongTarget)
        );
        Ok(())
    }

    #[test]
    fn rejects_channel_mismatch() -> Result<(), Box<dyn std::error::Error>> {
        let candidate = manifest(
            "ph.suki.mobile",
            Target::new(Platform::Android, Architecture::Arm64),
            ReleaseChannel::Beta,
            Version::new(1, 3, 0),
            PackageFormat::Zip,
        )?;
        assert_eq!(
            policy()?.validate(&candidate),
            Err(CompatibilityError::WrongChannel)
        );
        Ok(())
    }

    #[test]
    fn rejects_unsupported_package_format() -> Result<(), Box<dyn std::error::Error>> {
        let candidate = manifest(
            "ph.suki.mobile",
            Target::new(Platform::Android, Architecture::Arm64),
            ReleaseChannel::Stable,
            Version::new(1, 3, 0),
            PackageFormat::TarGz,
        )?;
        assert_eq!(
            policy()?.validate(&candidate),
            Err(CompatibilityError::UnsupportedPackageFormat)
        );
        Ok(())
    }

    #[test]
    fn rejects_same_or_older_versions() -> Result<(), Box<dyn std::error::Error>> {
        for version in [Version::new(1, 2, 0), Version::new(1, 1, 99)] {
            let candidate = manifest(
                "ph.suki.mobile",
                Target::new(Platform::Android, Architecture::Arm64),
                ReleaseChannel::Stable,
                version,
                PackageFormat::Zip,
            )?;
            assert_eq!(
                policy()?.validate(&candidate),
                Err(CompatibilityError::NotNewerRelease)
            );
        }
        Ok(())
    }
}
