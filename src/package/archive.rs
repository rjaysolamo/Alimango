//! Archive entry validation and bounded extraction into private staging.
//!
//! Format-specific adapters parse archive metadata and expose entries in
//! archive order. This module owns policy enforcement and never follows links.

use std::{
    error::Error,
    fmt,
    io::{self, Read},
    path::{Path, PathBuf},
};

use super::staging::{StagingArea, StagingError, StagingPolicy, validate_relative_path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveEntryKind {
    RegularFile,
    Directory,
    SymbolicLink,
    HardLink,
    Special,
}

pub struct ArchiveEntry<R> {
    path: PathBuf,
    kind: ArchiveEntryKind,
    declared_size: u64,
    reader: R,
}

impl<R> ArchiveEntry<R> {
    pub fn new(path: PathBuf, kind: ArchiveEntryKind, declared_size: u64, reader: R) -> Self {
        Self {
            path,
            kind,
            declared_size,
            reader,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractionPolicy {
    max_entries: u64,
    max_entry_bytes: u64,
    max_total_bytes: u64,
}

impl ExtractionPolicy {
    pub const fn new(max_entries: u64, max_entry_bytes: u64, max_total_bytes: u64) -> Self {
        Self {
            max_entries,
            max_entry_bytes,
            max_total_bytes,
        }
    }
}

#[derive(Debug)]
pub enum ExtractionError {
    InvalidPolicy,
    TooManyEntries,
    EntryTooLarge,
    TotalSizeExceeded,
    UnsupportedEntryType(ArchiveEntryKind),
    DeclaredSizeMismatch,
    Archive(io::Error),
    Staging(StagingError),
}

impl fmt::Display for ExtractionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPolicy => {
                formatter.write_str("archive extraction limits must be greater than zero")
            }
            Self::TooManyEntries => formatter.write_str("archive entry-count limit exceeded"),
            Self::EntryTooLarge => {
                formatter.write_str("archive entry exceeds its uncompressed size limit")
            }
            Self::TotalSizeExceeded => {
                formatter.write_str("archive exceeds its total uncompressed size limit")
            }
            Self::UnsupportedEntryType(kind) => {
                write!(formatter, "archive entry type is not permitted: {kind:?}")
            }
            Self::DeclaredSizeMismatch => {
                formatter.write_str("archive entry size differs from its declared size")
            }
            Self::Archive(error) => write!(formatter, "archive reader failed: {error}"),
            Self::Staging(error) => write!(formatter, "safe package staging failed: {error}"),
        }
    }
}

impl Error for ExtractionError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Archive(error) => Some(error),
            Self::Staging(error) => Some(error),
            _ => None,
        }
    }
}

/// Extracts regular files from a format adapter into a new private staging area.
///
/// The adapter must reject malformed archive framing and surface parser errors
/// as io::Error. Declared sizes are checked before reading and actual output is
/// independently bounded. Directories are metadata only; links and special
/// files fail closed.
pub fn extract_archive<I, R>(
    entries: I,
    staging_parent: &Path,
    extraction_policy: ExtractionPolicy,
    staging_policy: StagingPolicy,
) -> Result<PathBuf, ExtractionError>
where
    I: IntoIterator<Item = io::Result<ArchiveEntry<R>>>,
    R: Read,
{
    if extraction_policy.max_entries == 0
        || extraction_policy.max_entry_bytes == 0
        || extraction_policy.max_total_bytes == 0
    {
        return Err(ExtractionError::InvalidPolicy);
    }

    let mut staging =
        StagingArea::create(staging_parent, staging_policy).map_err(ExtractionError::Staging)?;
    let mut entries_seen = 0_u64;
    let mut bytes_written = 0_u64;

    for entry in entries {
        entries_seen = entries_seen
            .checked_add(1)
            .ok_or(ExtractionError::TooManyEntries)?;
        if entries_seen > extraction_policy.max_entries {
            return Err(ExtractionError::TooManyEntries);
        }

        let mut entry = entry.map_err(ExtractionError::Archive)?;
        validate_relative_path(&entry.path).map_err(ExtractionError::Staging)?;

        match entry.kind {
            ArchiveEntryKind::Directory if entry.declared_size == 0 => continue,
            ArchiveEntryKind::RegularFile => {}
            kind => return Err(ExtractionError::UnsupportedEntryType(kind)),
        }

        if entry.declared_size > extraction_policy.max_entry_bytes {
            return Err(ExtractionError::EntryTooLarge);
        }
        if entry.declared_size
            > extraction_policy
                .max_total_bytes
                .saturating_sub(bytes_written)
        {
            return Err(ExtractionError::TotalSizeExceeded);
        }

        let read_limit = entry
            .declared_size
            .checked_add(1)
            .ok_or(ExtractionError::EntryTooLarge)?;
        let mut limited_reader = (&mut entry.reader).take(read_limit);
        let written = staging
            .write_file(&entry.path, &mut limited_reader)
            .map_err(ExtractionError::Staging)?;
        if written != entry.declared_size {
            return Err(ExtractionError::DeclaredSizeMismatch);
        }
        bytes_written = bytes_written
            .checked_add(written)
            .ok_or(ExtractionError::TotalSizeExceeded)?;
    }

    Ok(staging.persist())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::{Cursor, ErrorKind},
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(0);

    fn parent() -> Result<PathBuf, io::Error> {
        let id = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir()
            .join(format!("alimango-extraction-test-{}-{id}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(path)
    }

    fn policies() -> (ExtractionPolicy, StagingPolicy) {
        (ExtractionPolicy::new(8, 16, 24), StagingPolicy::new(8, 16, 24))
    }

    fn file(path: &str, bytes: &'static [u8]) -> io::Result<ArchiveEntry<Cursor<&'static [u8]>>> {
        Ok(ArchiveEntry::new(
            PathBuf::from(path),
            ArchiveEntryKind::RegularFile,
            bytes.len() as u64,
            Cursor::new(bytes),
        ))
    }

    #[test]
    fn extracts_files_and_accepts_safe_directories() -> Result<(), Box<dyn Error>> {
        let parent = parent()?;
        let (limits, staging) = policies();
        let entries = vec![
            Ok(ArchiveEntry::new(
                PathBuf::from("assets"),
                ArchiveEntryKind::Directory,
                0,
                Cursor::new(&b""[..]),
            )),
            file("assets/app.bin", b"payload")?,
        ];
        let output = extract_archive(entries, &parent, limits, staging)?;
        assert_eq!(fs::read(output.join("assets/app.bin"))?, b"payload");
        fs::remove_dir_all(output)?;
        fs::remove_dir(parent)?;
        Ok(())
    }

    #[test]
    fn rejects_traversal_before_writing() -> Result<(), Box<dyn Error>> {
        let parent = parent()?;
        let (limits, staging) = policies();
        let result =
            extract_archive(vec![file("../escape", b"x")?], &parent, limits, staging);
        assert!(matches!(
            result,
            Err(ExtractionError::Staging(StagingError::InvalidRelativePath))
        ));
        assert_eq!(fs::read_dir(&parent)?.count(), 0);
        fs::remove_dir(parent)?;
        Ok(())
    }

    #[test]
    fn rejects_links_and_special_entries() -> Result<(), Box<dyn Error>> {
        let parent = parent()?;
        let (limits, staging) = policies();
        for kind in [
            ArchiveEntryKind::SymbolicLink,
            ArchiveEntryKind::HardLink,
            ArchiveEntryKind::Special,
        ] {
            let entry = ArchiveEntry::new(PathBuf::from("link"), kind, 0, Cursor::new(b""));
            assert!(matches!(
                extract_archive(vec![Ok(entry)], &parent, limits, staging),
                Err(ExtractionError::UnsupportedEntryType(found)) if found == kind
            ));
            assert_eq!(fs::read_dir(&parent)?.count(), 0);
        }
        fs::remove_dir(parent)?;
        Ok(())
    }

    #[test]
    fn enforces_declared_and_actual_uncompressed_sizes() -> Result<(), Box<dyn Error>> {
        let parent = parent()?;
        let (limits, staging) = policies();
        let oversized = ArchiveEntry::new(
            PathBuf::from("large"),
            ArchiveEntryKind::RegularFile,
            17,
            Cursor::new(b"12345678901234567"),
        );
        assert!(matches!(
            extract_archive(vec![Ok(oversized)], &parent, limits, staging),
            Err(ExtractionError::EntryTooLarge)
        ));
        let mismatch = ArchiveEntry::new(
            PathBuf::from("short"),
            ArchiveEntryKind::RegularFile,
            5,
            Cursor::new(b"abc"),
        );
        assert!(matches!(
            extract_archive(vec![Ok(mismatch)], &parent, limits, staging),
            Err(ExtractionError::DeclaredSizeMismatch)
        ));
        assert_eq!(fs::read_dir(&parent)?.count(), 0);
        fs::remove_dir(parent)?;
        Ok(())
    }

    #[test]
    fn rejects_decompression_overrun_and_cleans_staging() -> Result<(), Box<dyn Error>> {
        let parent = parent()?;
        let (limits, staging) = policies();
        let overrun = ArchiveEntry::new(
            PathBuf::from("overrun"),
            ArchiveEntryKind::RegularFile,
            4,
            Cursor::new(b"12345"),
        );
        assert!(matches!(
            extract_archive(vec![Ok(overrun)], &parent, limits, staging),
            Err(ExtractionError::DeclaredSizeMismatch)
        ));
        assert_eq!(fs::read_dir(&parent)?.count(), 0);
        fs::remove_dir(parent)?;
        Ok(())
    }

    #[test]
    fn rejects_archive_reader_errors_and_cleans_staging() -> Result<(), Box<dyn Error>> {
        let parent = parent()?;
        let (limits, staging) = policies();
        let entries: Vec<io::Result<ArchiveEntry<Cursor<&[u8]>>>> =
            vec![Err(io::Error::new(ErrorKind::InvalidData, "invalid archive"))];
        assert!(matches!(
            extract_archive(entries, &parent, limits, staging),
            Err(ExtractionError::Archive(_))
        ));
        assert_eq!(fs::read_dir(&parent)?.count(), 0);
        fs::remove_dir(parent)?;
        Ok(())
    }

    #[test]
    fn enforces_entry_and_total_limits() -> Result<(), Box<dyn Error>> {
        let parent = parent()?;
        let (limits, staging) = policies();
        let too_many = vec![file("one", b"1")?, file("two", b"2")?];
        assert!(matches!(
            extract_archive(
                too_many,
                &parent,
                ExtractionPolicy::new(1, 16, 24),
                staging
            ),
            Err(ExtractionError::TooManyEntries)
        ));
        let too_large = vec![
            file("one", b"12345678")?,
            file("two", b"12345678")?,
        ];
        assert!(matches!(
            extract_archive(
                too_large,
                &parent,
                ExtractionPolicy::new(8, 16, 12),
                staging
            ),
            Err(ExtractionError::TotalSizeExceeded)
        ));
        assert_eq!(fs::read_dir(&parent)?.count(), 0);
        fs::remove_dir(parent)?;
        Ok(())
    }
}
