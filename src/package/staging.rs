//! Bounded, traversal-resistant staging for verified update payload files.
//!
//! This module deliberately does not parse ZIP/TAR archives or activate an
//! application. A format-specific extractor must validate archive metadata
//! and pass each regular file through this staging boundary.

use std::{
    error::Error,
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const COPY_BUFFER_SIZE: usize = 8192;
const MAX_CREATE_ATTEMPTS: u8 = 16;
static NEXT_STAGING_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StagingPolicy {
    max_files: u64,
    max_file_bytes: u64,
    max_total_bytes: u64,
}

impl StagingPolicy {
    pub const fn new(max_files: u64, max_file_bytes: u64, max_total_bytes: u64) -> Self {
        Self {
            max_files,
            max_file_bytes,
            max_total_bytes,
        }
    }
}

#[derive(Debug)]
pub enum StagingError {
    InvalidPolicy,
    InvalidRelativePath,
    TooManyFiles,
    FileTooLarge,
    TotalSizeExceeded,
    PathIsNotDirectory,
    SymlinkNotAllowed,
    AttemptsExhausted,
    Io(io::Error),
}

impl fmt::Display for StagingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::InvalidPolicy => "staging limits must all be greater than zero",
            Self::InvalidRelativePath => "staged file path must be a safe relative path",
            Self::TooManyFiles => "staging file-count limit exceeded",
            Self::FileTooLarge => "staged file exceeds its size limit",
            Self::TotalSizeExceeded => "staged payload exceeds its total size limit",
            Self::PathIsNotDirectory => "staging path component is not a directory",
            Self::SymlinkNotAllowed => "symbolic links are not allowed in staging paths",
            Self::AttemptsExhausted => "could not allocate a unique staging directory",
            Self::Io(_) => "staging filesystem operation failed",
        };
        formatter.write_str(message)
    }
}

impl Error for StagingError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

pub struct StagingArea {
    root: PathBuf,
    policy: StagingPolicy,
    files_written: u64,
    bytes_written: u64,
    cleanup_on_drop: bool,
}

impl StagingArea {
    pub fn create(parent: &Path, policy: StagingPolicy) -> Result<Self, StagingError> {
        if policy.max_files == 0 || policy.max_file_bytes == 0 || policy.max_total_bytes == 0 {
            return Err(StagingError::InvalidPolicy);
        }
        let parent = fs::canonicalize(parent).map_err(StagingError::Io)?;
        if !fs::metadata(&parent).map_err(StagingError::Io)?.is_dir() {
            return Err(StagingError::PathIsNotDirectory);
        }

        for _ in 0..MAX_CREATE_ATTEMPTS {
            let id = NEXT_STAGING_ID.fetch_add(1, Ordering::Relaxed);
            let root = parent.join(format!("alimango-stage-{}-{id}", std::process::id()));
            match fs::create_dir(&root) {
                Ok(()) => {
                    set_private_permissions(&root)?;
                    return Ok(Self {
                        root,
                        policy,
                        files_written: 0,
                        bytes_written: 0,
                        cleanup_on_drop: true,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(StagingError::Io(error)),
            }
        }
        Err(StagingError::AttemptsExhausted)
    }

    pub fn write_file<R: Read>(
        &mut self,
        relative_path: &Path,
        reader: &mut R,
    ) -> Result<u64, StagingError> {
        let components = safe_components(relative_path)?;
        if self.files_written >= self.policy.max_files {
            return Err(StagingError::TooManyFiles);
        }

        let mut parent = self.root.clone();
        for component in &components[..components.len() - 1] {
            parent.push(component);
            ensure_private_directory(&parent)?;
        }
        let file_name = components.last().ok_or(StagingError::InvalidRelativePath)?;
        let destination = parent.join(file_name);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&destination)
            .map_err(StagingError::Io)?;

        let result = copy_bounded(
            reader,
            &mut file,
            self.policy.max_file_bytes,
            self.policy
                .max_total_bytes
                .saturating_sub(self.bytes_written),
        );
        let bytes = match result {
            Ok(bytes) => bytes,
            Err(error) => {
                drop(file);
                let _ = fs::remove_file(&destination);
                return Err(error);
            }
        };
        if let Err(error) = file.sync_all() {
            drop(file);
            let _ = fs::remove_file(&destination);
            return Err(StagingError::Io(error));
        }
        self.files_written += 1;
        self.bytes_written += bytes;
        Ok(bytes)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub const fn files_written(&self) -> u64 {
        self.files_written
    }

    pub const fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// Transfers ownership of the staging directory to the caller.
    pub fn persist(mut self) -> PathBuf {
        self.cleanup_on_drop = false;
        self.root.clone()
    }
}

impl Drop for StagingArea {
    fn drop(&mut self) {
        if self.cleanup_on_drop {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

pub(crate) fn validate_relative_path(path: &Path) -> Result<(), StagingError> {
    safe_components(path).map(|_| ())
}

fn safe_components(path: &Path) -> Result<Vec<std::ffi::OsString>, StagingError> {
    if path.as_os_str().is_empty() || path.to_string_lossy().contains('\\') {
        return Err(StagingError::InvalidRelativePath);
    }
    let components: Vec<_> = path
        .components()
        .map(|component| match component {
            Component::Normal(value) if !value.to_string_lossy().contains(':') => {
                Ok(value.to_os_string())
            }
            Component::Normal(_) => Err(StagingError::InvalidRelativePath),
            _ => Err(StagingError::InvalidRelativePath),
        })
        .collect::<Result<_, _>>()?;
    if components.is_empty() {
        return Err(StagingError::InvalidRelativePath);
    }
    Ok(components)
}

fn ensure_private_directory(path: &Path) -> Result<(), StagingError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(StagingError::SymlinkNotAllowed),
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(StagingError::PathIsNotDirectory),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir(path).map_err(StagingError::Io)?;
            set_private_permissions(path).inspect_err(|_| {
                let _ = fs::remove_dir(path);
            })
        }
        Err(error) => Err(StagingError::Io(error)),
    }
}

fn set_private_permissions(path: &Path) -> Result<(), StagingError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(StagingError::Io)?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn copy_bounded<R: Read>(
    reader: &mut R,
    destination: &mut File,
    max_file_bytes: u64,
    remaining_total_bytes: u64,
) -> Result<u64, StagingError> {
    let mut buffer = [0_u8; COPY_BUFFER_SIZE];
    let mut written = 0_u64;
    loop {
        let count = reader.read(&mut buffer).map_err(StagingError::Io)?;
        if count == 0 {
            return Ok(written);
        }
        let next = written
            .checked_add(count as u64)
            .ok_or(StagingError::FileTooLarge)?;
        if next > max_file_bytes {
            return Err(StagingError::FileTooLarge);
        }
        if next > remaining_total_bytes {
            return Err(StagingError::TotalSizeExceeded);
        }
        destination
            .write_all(&buffer[..count])
            .map_err(StagingError::Io)?;
        written = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Cursor,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(0);

    fn parent() -> Result<PathBuf, io::Error> {
        let id = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("alimango-staging-test-{}-{id}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(path)
    }

    fn policy() -> StagingPolicy {
        StagingPolicy::new(3, 8, 12)
    }

    #[test]
    fn writes_nested_file_with_limits() -> Result<(), Box<dyn Error>> {
        let parent = parent()?;
        let mut stage = StagingArea::create(&parent, policy())?;
        assert_eq!(
            stage.write_file(Path::new("assets/app.bin"), &mut Cursor::new(b"payload"))?,
            7
        );
        assert_eq!(stage.files_written(), 1);
        assert_eq!(stage.bytes_written(), 7);
        assert_eq!(fs::read(stage.root().join("assets/app.bin"))?, b"payload");
        drop(stage);
        fs::remove_dir_all(parent)?;
        Ok(())
    }

    #[test]
    fn rejects_traversal_and_absolute_paths() -> Result<(), Box<dyn Error>> {
        let parent = parent()?;
        let mut stage = StagingArea::create(&parent, policy())?;
        for path in [
            "../escape",
            "/absolute",
            "a/../../escape",
            "a\\escape",
            "C:/escape",
        ] {
            assert!(matches!(
                stage.write_file(Path::new(path), &mut Cursor::new(b"x")),
                Err(StagingError::InvalidRelativePath)
            ));
        }
        drop(stage);
        fs::remove_dir_all(parent)?;
        Ok(())
    }

    #[test]
    fn rejects_duplicate_files() -> Result<(), Box<dyn Error>> {
        let parent = parent()?;
        let mut stage = StagingArea::create(&parent, policy())?;
        stage.write_file(Path::new("app.bin"), &mut Cursor::new(b"first"))?;
        assert!(matches!(
            stage.write_file(Path::new("app.bin"), &mut Cursor::new(b"other")),
            Err(StagingError::Io(error)) if error.kind() == io::ErrorKind::AlreadyExists
        ));
        drop(stage);
        fs::remove_dir_all(parent)?;
        Ok(())
    }

    #[test]
    fn rejects_file_size_and_total_size_overflow() -> Result<(), Box<dyn Error>> {
        let parent = parent()?;
        let mut stage = StagingArea::create(&parent, policy())?;
        assert!(matches!(
            stage.write_file(Path::new("large.bin"), &mut Cursor::new(b"123456789")),
            Err(StagingError::FileTooLarge)
        ));
        stage.write_file(Path::new("first.bin"), &mut Cursor::new(b"12345678"))?;
        assert!(matches!(
            stage.write_file(Path::new("second.bin"), &mut Cursor::new(b"12345")),
            Err(StagingError::TotalSizeExceeded)
        ));
        drop(stage);
        fs::remove_dir_all(parent)?;
        Ok(())
    }

    #[test]
    fn rejects_file_count_limit() -> Result<(), Box<dyn Error>> {
        let parent = parent()?;
        let mut stage = StagingArea::create(&parent, StagingPolicy::new(1, 8, 12))?;
        stage.write_file(Path::new("one"), &mut Cursor::new(b"1"))?;
        assert!(matches!(
            stage.write_file(Path::new("two"), &mut Cursor::new(b"2")),
            Err(StagingError::TooManyFiles)
        ));
        drop(stage);
        fs::remove_dir_all(parent)?;
        Ok(())
    }

    #[test]
    fn cleans_partial_file_after_size_failure() -> Result<(), Box<dyn Error>> {
        let parent = parent()?;
        let mut stage = StagingArea::create(&parent, policy())?;
        assert!(
            stage
                .write_file(Path::new("partial.bin"), &mut Cursor::new(b"123456789"))
                .is_err()
        );
        assert!(!stage.root().join("partial.bin").exists());
        drop(stage);
        fs::remove_dir_all(parent)?;
        Ok(())
    }

    #[test]
    fn rejects_symlinked_parent_component() -> Result<(), Box<dyn Error>> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let parent = parent()?;
            let outside = parent.join("outside");
            fs::create_dir(&outside)?;
            let mut stage = StagingArea::create(&parent, policy())?;
            symlink(&outside, stage.root().join("link"))?;
            assert!(matches!(
                stage.write_file(Path::new("link/escape"), &mut Cursor::new(b"x")),
                Err(StagingError::SymlinkNotAllowed)
            ));
            drop(stage);
            fs::remove_dir_all(parent)?;
        }
        Ok(())
    }
}
