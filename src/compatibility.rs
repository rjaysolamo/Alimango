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
        if !self.supported_formats.contains(&manifest.package().format()) {
            return Err(CompatibilityError::UnsupportedPackageFormat);
        }
        if manifest.version() <= self.installed_version {
            return Err(CompatibilityError::NotNewerRelease);
        }
        Ok(())
    }
}
