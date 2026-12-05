//! Bounded, resumable package delivery over a caller-provided HTTPS transport.
//!
//! The adapter must validate TLS certificates and hostnames, reject HTTPS
//! downgrade redirects, and enforce finite connection/read timeouts.

use crate::{
    crypto::{VerificationError, verify_package},
    manifest::{HttpsUrl, Package},
};
use std::{
    error::Error,
    fmt,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    num::NonZeroU8,
};

const BUFFER_SIZE: usize = 8192;
const MAX_ATTEMPTS: u8 = 5;

pub struct DownloadResponse {
    status: u16,
    content_length: Option<u64>,
    range_start: Option<u64>,
    etag: Option<String>,
    body: Box<dyn Read + Send>,
}

impl DownloadResponse {
    pub fn new(
        status: u16,
        content_length: Option<u64>,
        range_start: Option<u64>,
        etag: Option<String>,
        body: impl Read + Send + 'static,
    ) -> Self {
        Self {
            status,
            content_length,
            range_start,
            etag,
            body: Box::new(body),
        }
    }
}

/// Implementations MUST use HTTPS with certificate-chain and hostname
/// verification, reject redirects to HTTP, and enforce finite timeouts.
pub trait HttpsTransport {
    fn get(
        &mut self,
        url: &HttpsUrl,
        range_start: Option<u64>,
        if_range: Option<&str>,
    ) -> io::Result<DownloadResponse>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadConfig {
    max_attempts: NonZeroU8,
}

impl DownloadConfig {
    pub fn new(attempts: u8) -> Result<Self, DownloadError> {
        let max_attempts = NonZeroU8::new(attempts).ok_or(DownloadError::InvalidConfiguration)?;
        if attempts > MAX_ATTEMPTS {
            return Err(DownloadError::InvalidConfiguration);
        }
        Ok(Self { max_attempts })
    }

    pub const fn max_attempts(self) -> u8 {
        self.max_attempts.get()
    }
}

impl Default for DownloadConfig {
    fn default() -> Self {
        Self {
            max_attempts: NonZeroU8::new(3).unwrap_or(NonZeroU8::MIN),
        }
    }
}

/// Downloads into a file. Resume is permitted only with a matching strong
/// ETag. The final file is accepted only after size and SHA-256 verification.
pub fn download_package<T: HttpsTransport>(
    package: &Package,
    transport: &mut T,
    destination: &mut File,
    config: DownloadConfig,
) -> Result<(), DownloadError> {
    let expected = package.size_bytes();
    let mut validator: Option<String> = None;
    let mut last_error = DownloadError::AttemptsExhausted;

    for _ in 0..config.max_attempts() {
        let mut offset = destination
            .seek(SeekFrom::End(0))
            .map_err(DownloadError::Io)?;
        if offset > expected || (offset > 0 && validator.is_none()) {
            reset(destination)?;
            offset = 0;
        }

        let response = match transport.get(
            package.url(),
            (offset > 0).then_some(offset),
            validator.as_deref(),
        ) {
            Ok(response) => response,
            Err(error) => {
                last_error = DownloadError::Transport(error);
                continue;
            }
        };
        let DownloadResponse {
            status,
            content_length,
            range_start,
            etag,
            mut body,
        } = response;

        if offset > 0 && status == 200 {
            reset(destination)?;
            offset = 0;
            validator = None;
        } else if offset == 0 && status == 206 {
            return Err(DownloadError::UnexpectedPartialResponse);
        } else if offset > 0
            && (status != 206
                || range_start != Some(offset)
                || etag.as_deref() != validator.as_deref())
        {
            return Err(DownloadError::InvalidRangeResponse);
        } else if status != 200 && status != 206 {
            last_error = DownloadError::HttpStatus(status);
            continue;
        }

        if content_length.is_some_and(|length| length != expected.saturating_sub(offset)) {
            return Err(DownloadError::InvalidContentLength);
        }
        if offset == 0 {
            validator = etag.filter(|value| is_strong_etag(value));
        }
        destination
            .seek(SeekFrom::Start(offset))
            .map_err(DownloadError::Io)?;

        match copy_body(&mut body, destination, offset, expected) {
            Ok(total) if total == expected => {
                destination.flush().map_err(DownloadError::Io)?;
                destination
                    .seek(SeekFrom::Start(0))
                    .map_err(DownloadError::Io)?;
                if let Err(error) = verify_package(package, destination) {
                    reset(destination)?;
                    return Err(DownloadError::Verification(error));
                }
                destination.sync_all().map_err(DownloadError::Io)?;
                destination
                    .seek(SeekFrom::End(0))
                    .map_err(DownloadError::Io)?;
                return Ok(());
            }
            Ok(_) => last_error = DownloadError::IncompleteBody,
            Err(DownloadError::Transport(error)) => last_error = DownloadError::Transport(error),
            Err(error) => return Err(error),
        }
    }
    Err(last_error)
}

fn copy_body(
    reader: &mut dyn Read,
    destination: &mut File,
    initial: u64,
    expected: u64,
) -> Result<u64, DownloadError> {
    let mut buffer = [0_u8; BUFFER_SIZE];
    let mut total = initial;
    loop {
        let count = reader.read(&mut buffer).map_err(DownloadError::Transport)?;
        if count == 0 {
            return Ok(total);
        }
        total = total
            .checked_add(count as u64)
            .ok_or(DownloadError::PackageSizeOverflow)?;
        if total > expected {
            return Err(DownloadError::PackageTooLarge);
        }
        destination
            .write_all(&buffer[..count])
            .map_err(DownloadError::Io)?;
    }
}

fn reset(file: &mut File) -> Result<(), DownloadError> {
    file.set_len(0).map_err(DownloadError::Io)?;
    file.seek(SeekFrom::Start(0)).map_err(DownloadError::Io)?;
    Ok(())
}

fn is_strong_etag(value: &str) -> bool {
    value.len() >= 2
        && value.starts_with('"')
        && value.ends_with('"')
        && !value.bytes().any(|byte| byte.is_ascii_control())
}

#[derive(Debug)]
pub enum DownloadError {
    InvalidConfiguration,
    HttpStatus(u16),
    UnexpectedPartialResponse,
    InvalidRangeResponse,
    InvalidContentLength,
    PackageTooLarge,
    PackageSizeOverflow,
    IncompleteBody,
    AttemptsExhausted,
    Transport(io::Error),
    Io(io::Error),
    Verification(VerificationError),
}

impl fmt::Display for DownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfiguration => f.write_str("invalid download retry configuration"),
            Self::HttpStatus(status) => write!(f, "package server returned HTTP {status}"),
            Self::UnexpectedPartialResponse => f.write_str("unexpected partial response"),
            Self::InvalidRangeResponse => f.write_str("invalid or stale range response"),
            Self::InvalidContentLength => {
                f.write_str("response length does not match expected bytes")
            }
            Self::PackageTooLarge => f.write_str("download exceeds declared package size"),
            Self::PackageSizeOverflow => f.write_str("download size counter overflowed"),
            Self::IncompleteBody => f.write_str("download ended before all package bytes arrived"),
            Self::AttemptsExhausted => f.write_str("package download attempts exhausted"),
            Self::Transport(error) => write!(f, "HTTPS transport failed: {error}"),
            Self::Io(error) => write!(f, "package file operation failed: {error}"),
            Self::Verification(error) => write!(f, "download verification failed: {error}"),
        }
    }
}

impl Error for DownloadError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Transport(error) | Self::Io(error) => Some(error),
            Self::Verification(error) => Some(error),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};
    use super::*;
    use crate::manifest::{PackageFormat, Sha256Digest};
    use std::{
        collections::VecDeque,
        fs::OpenOptions,
        io::Cursor,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct FakeTransport {
        responses: VecDeque<DownloadResponse>,
        requests: Vec<(Option<u64>, Option<String>)>,
    }

    impl FakeTransport {
        fn new(responses: Vec<DownloadResponse>) -> Self {
            Self {
                responses: responses.into(),
                requests: Vec::new(),
            }
        }
    }

    impl HttpsTransport for FakeTransport {
        fn get(
            &mut self,
            _: &HttpsUrl,
            range: Option<u64>,
            validator: Option<&str>,
        ) -> io::Result<DownloadResponse> {
            self.requests.push((range, validator.map(str::to_owned)));
            self.responses
                .pop_front()
                .ok_or_else(|| io::Error::other("no fake response"))
        }
    }

    fn package(bytes: &[u8]) -> Result<Package, crate::manifest::ManifestError> {
        Package::new(
            HttpsUrl::new("https://updates.example.com/app.zip")?,
            bytes.len() as u64,
            Sha256Digest::new(format!("{:x}", Sha256::digest(bytes)))?,
            PackageFormat::Zip,
        )
    }

    fn destination() -> Result<(File, PathBuf), io::Error> {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("alimango-download-{}-{id}.tmp", std::process::id()));
        let file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&path)?;
        Ok((file, path))
    }

    #[test]
    fn downloads_and_verifies_package() -> Result<(), DownloadError> {
        let bytes = b"complete package";
        let package = package(bytes).map_err(|_| DownloadError::InvalidContentLength)?;
        let response = DownloadResponse::new(
            200,
            Some(bytes.len() as u64),
            None,
            Some("\"v1\"".to_owned()),
            Cursor::new(bytes),
        );
        let mut transport = FakeTransport::new(vec![response]);
        let (mut file, path) = destination().map_err(DownloadError::Io)?;
        let result = download_package(
            &package,
            &mut transport,
            &mut file,
            DownloadConfig::default(),
        );
        let _ = std::fs::remove_file(path);
        result
    }

    #[test]
    fn resumes_only_with_matching_strong_etag() -> Result<(), DownloadError> {
        let bytes = b"abcdef";
        let package = package(bytes).map_err(|_| DownloadError::InvalidContentLength)?;
        let first = DownloadResponse::new(
            200,
            None,
            None,
            Some("\"stable\"".to_owned()),
            Cursor::new(b"abc"),
        );
        let second = DownloadResponse::new(
            206,
            Some(3),
            Some(3),
            Some("\"stable\"".to_owned()),
            Cursor::new(b"def"),
        );
        let mut transport = FakeTransport::new(vec![first, second]);
        let (mut file, path) = destination().map_err(DownloadError::Io)?;
        let result = download_package(&package, &mut transport, &mut file, DownloadConfig::new(2)?);
        let _ = std::fs::remove_file(path);
        result?;
        assert_eq!(
            transport.requests.first().map(|request| request.0),
            Some(None)
        );
        assert_eq!(
            transport.requests.get(1).map(|request| request.0),
            Some(Some(3))
        );
        assert_eq!(
            transport
                .requests
                .get(1)
                .and_then(|request| request.1.as_deref()),
            Some("\"stable\"")
        );
        Ok(())
    }

    #[test]
    fn restarts_from_zero_without_strong_etag() -> Result<(), DownloadError> {
        let bytes = b"abcdef";
        let package = package(bytes).map_err(|_| DownloadError::InvalidContentLength)?;
        let first = DownloadResponse::new(200, None, None, None, Cursor::new(b"abc"));
        let second = DownloadResponse::new(200, Some(6), None, None, Cursor::new(bytes));
        let mut transport = FakeTransport::new(vec![first, second]);
        let (mut file, path) = destination().map_err(DownloadError::Io)?;
        let result = download_package(&package, &mut transport, &mut file, DownloadConfig::new(2)?);
        let _ = std::fs::remove_file(path);
        result?;
        assert_eq!(
            transport.requests.get(1).map(|request| request.0),
            Some(None)
        );
        Ok(())
    }

    #[test]
    fn rejects_wrong_range_offset() -> Result<(), DownloadError> {
        let package = package(b"abcdef").map_err(|_| DownloadError::InvalidContentLength)?;
        let first = DownloadResponse::new(
            200,
            None,
            None,
            Some("\"v1\"".to_owned()),
            Cursor::new(b"abc"),
        );
        let second = DownloadResponse::new(
            206,
            Some(3),
            Some(2),
            Some("\"v1\"".to_owned()),
            Cursor::new(b"def"),
        );
        let mut transport = FakeTransport::new(vec![first, second]);
        let (mut file, path) = destination().map_err(DownloadError::Io)?;
        let result = download_package(&package, &mut transport, &mut file, DownloadConfig::new(2)?);
        let _ = std::fs::remove_file(path);
        assert!(matches!(result, Err(DownloadError::InvalidRangeResponse)));
        Ok(())
    }

    #[test]
    fn rejects_content_larger_than_manifest() -> Result<(), DownloadError> {
        let package = package(b"small").map_err(|_| DownloadError::InvalidContentLength)?;
        let response = DownloadResponse::new(200, None, None, None, Cursor::new(b"too large"));
        let mut transport = FakeTransport::new(vec![response]);
        let (mut file, path) = destination().map_err(DownloadError::Io)?;
        let result = download_package(
            &package,
            &mut transport,
            &mut file,
            DownloadConfig::default(),
        );
        let _ = std::fs::remove_file(path);
        assert!(matches!(result, Err(DownloadError::PackageTooLarge)));
        Ok(())
    }

    #[test]
    fn invalid_digest_removes_downloaded_bytes() -> Result<(), DownloadError> {
        let package = package(b"expected").map_err(|_| DownloadError::InvalidContentLength)?;
        let response = DownloadResponse::new(200, Some(8), None, None, Cursor::new(b"tampered"));
        let mut transport = FakeTransport::new(vec![response]);
        let (mut file, path) = destination().map_err(DownloadError::Io)?;
        let result = download_package(
            &package,
            &mut transport,
            &mut file,
            DownloadConfig::default(),
        );
        let size = file.metadata().map_err(DownloadError::Io)?.len();
        let _ = std::fs::remove_file(path);
        assert!(matches!(result, Err(DownloadError::Verification(_))));
        assert_eq!(size, 0);
        Ok(())
    }

    #[test]
    fn validates_retry_configuration() {
        assert!(DownloadConfig::new(0).is_err());
        assert!(DownloadConfig::new(MAX_ATTEMPTS + 1).is_err());
    }
}
##[group]Run cargo fmt --all -- --check
[36;1mcargo fmt --all -- --check[0m
shell: /usr/bin/bash -e {0}
env:
  CARGO_HOME: /home/runner/.cargo
  CARGO_INCREMENTAL: 0
  CARGO_TERM_COLOR: always
