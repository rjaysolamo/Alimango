//! Bounded, dependency-free binary codec for activation journal snapshots.
//!
//! This module encodes validated snapshots. It does not persist them to disk;
//! durable storage and atomic replacement remain host-adapter responsibilities.

use std::{error::Error, fmt, str};

use crate::activation::{
    ActivationError, ActivationJournal, ActivationPhase, ActivationSnapshot,
};

const MAGIC: &[u8] = b"ALIMANGO-JOURNAL-V1\0";
const MAX_ENCODED_SIZE: usize = 512;
const MAX_RELEASE_ID_LEN: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalCodecError {
    PayloadTooLarge,
    InvalidEncoding,
    InvalidSnapshot(ActivationError),
}

impl fmt::Display for JournalCodecError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PayloadTooLarge => formatter.write_str("journal payload exceeds size limit"),
            Self::InvalidEncoding => formatter.write_str("journal payload encoding is invalid"),
            Self::InvalidSnapshot(error) => write!(formatter, "journal snapshot is invalid: {error}"),
        }
    }
}

impl Error for JournalCodecError {}

/// Encodes a validated snapshot into a deterministic, bounded binary representation.
pub fn encode_snapshot(
    snapshot: &ActivationSnapshot,
) -> Result<Vec<u8>, JournalCodecError> {
    ActivationJournal::restore(snapshot.clone())
        .map_err(JournalCodecError::InvalidSnapshot)?;

    let mut output = Vec::with_capacity(MAX_ENCODED_SIZE);
    output.extend_from_slice(MAGIC);
    output.extend_from_slice(&snapshot.schema_version.to_le_bytes());
    output.extend_from_slice(&snapshot.generation.to_le_bytes());

    match &snapshot.phase {
        ActivationPhase::Prepared {
            previous,
            candidate,
        } => {
            output.push(0);
            write_optional_id(&mut output, previous.as_deref())?;
            write_id(&mut output, candidate)?;
        }
        ActivationPhase::Switching {
            previous,
            candidate,
        } => {
            output.push(1);
            write_optional_id(&mut output, previous.as_deref())?;
            write_id(&mut output, candidate)?;
        }
        ActivationPhase::AwaitingHealthCheck {
            previous,
            candidate,
        } => {
            output.push(2);
            write_optional_id(&mut output, previous.as_deref())?;
            write_id(&mut output, candidate)?;
        }
        ActivationPhase::RollingBack { previous, rejected } => {
            output.push(3);
            write_optional_id(&mut output, previous.as_deref())?;
            write_id(&mut output, rejected)?;
        }
        ActivationPhase::Committed { previous, current } => {
            output.push(4);
            write_optional_id(&mut output, previous.as_deref())?;
            write_id(&mut output, current)?;
        }
        ActivationPhase::RolledBack { current, rejected } => {
            output.push(5);
            write_optional_id(&mut output, current.as_deref())?;
            write_id(&mut output, rejected)?;
        }
    }

    if output.len() > MAX_ENCODED_SIZE {
        return Err(JournalCodecError::PayloadTooLarge);
    }
    Ok(output)
}

/// Decodes one complete snapshot, rejecting oversized, truncated, trailing, or invalid data.
pub fn decode_snapshot(bytes: &[u8]) -> Result<ActivationSnapshot, JournalCodecError> {
    if bytes.len() > MAX_ENCODED_SIZE {
        return Err(JournalCodecError::PayloadTooLarge);
    }

    let mut input = Decoder::new(bytes);
    if input.read_exact(MAGIC.len())? != MAGIC {
        return Err(JournalCodecError::InvalidEncoding);
    }
    let schema_version = input.read_u16()?;
    let generation = input.read_u64()?;
    let phase_tag = input.read_u8()?;
    let first_id = input.read_optional_id()?;
    let second_id = input.read_id()?;

    let phase = match phase_tag {
        0 => ActivationPhase::Prepared {
            previous: first_id,
            candidate: second_id,
        },
        1 => ActivationPhase::Switching {
            previous: first_id,
            candidate: second_id,
        },
        2 => ActivationPhase::AwaitingHealthCheck {
            previous: first_id,
            candidate: second_id,
        },
        3 => ActivationPhase::RollingBack {
            previous: first_id,
            rejected: second_id,
        },
        4 => ActivationPhase::Committed {
            previous: first_id,
            current: second_id,
        },
        5 => ActivationPhase::RolledBack {
            current: first_id,
            rejected: second_id,
        },
        _ => return Err(JournalCodecError::InvalidEncoding),
    };

    if !input.is_finished() {
        return Err(JournalCodecError::InvalidEncoding);
    }

    let snapshot = ActivationSnapshot {
        schema_version,
        generation,
        phase,
    };
    ActivationJournal::restore(snapshot.clone())
        .map_err(JournalCodecError::InvalidSnapshot)?;
    Ok(snapshot)
}

fn write_optional_id(
    output: &mut Vec<u8>,
    value: Option<&str>,
) -> Result<(), JournalCodecError> {
    match value {
        Some(value) => {
            output.push(1);
            write_id(output, value)
        }
        None => {
            output.push(0);
            Ok(())
        }
    }
}

fn write_id(output: &mut Vec<u8>, value: &str) -> Result<(), JournalCodecError> {
    let length = u16::try_from(value.len()).map_err(|_| JournalCodecError::PayloadTooLarge)?;
    if value.is_empty() || value.len() > MAX_RELEASE_ID_LEN {
        return Err(JournalCodecError::InvalidEncoding);
    }
    output.extend_from_slice(&length.to_le_bytes());
    output.extend_from_slice(value.as_bytes());
    Ok(())
}

struct Decoder<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Decoder<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn read_exact(&mut self, length: usize) -> Result<&'a [u8], JournalCodecError> {
        let end = self
            .offset
            .checked_add(length)
            .ok_or(JournalCodecError::InvalidEncoding)?;
        let value = self
            .bytes
            .get(self.offset..end)
            .ok_or(JournalCodecError::InvalidEncoding)?;
        self.offset = end;
        Ok(value)
    }

    fn read_u8(&mut self) -> Result<u8, JournalCodecError> {
        self.read_exact(1)?
            .first()
            .copied()
            .ok_or(JournalCodecError::InvalidEncoding)
    }

    fn read_u16(&mut self) -> Result<u16, JournalCodecError> {
        let bytes = self.read_exact(2)?;
        let mut value = [0; 2];
        value.copy_from_slice(bytes);
        Ok(u16::from_le_bytes(value))
    }

    fn read_u64(&mut self) -> Result<u64, JournalCodecError> {
        let bytes = self.read_exact(8)?;
        let mut value = [0; 8];
        value.copy_from_slice(bytes);
        Ok(u64::from_le_bytes(value))
    }

    fn read_optional_id(&mut self) -> Result<Option<String>, JournalCodecError> {
        match self.read_u8()? {
            0 => Ok(None),
            1 => self.read_id().map(Some),
            _ => Err(JournalCodecError::InvalidEncoding),
        }
    }

    fn read_id(&mut self) -> Result<String, JournalCodecError> {
        let length = usize::from(self.read_u16()?);
        if length == 0 || length > MAX_RELEASE_ID_LEN {
            return Err(JournalCodecError::InvalidEncoding);
        }
        let value = str::from_utf8(self.read_exact(length)?)
            .map_err(|_| JournalCodecError::InvalidEncoding)?;
        Ok(value.to_owned())
    }

    fn is_finished(&self) -> bool {
        self.offset == self.bytes.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_every_activation_phase() -> Result<(), JournalCodecError> {
        let mut journal = ActivationJournal::prepare(Some("release-1"), "release-2")
            .map_err(JournalCodecError::InvalidSnapshot)?;
        let mut snapshots = vec![journal.snapshot()];
        journal
            .begin_switch()
            .map_err(|error| JournalCodecError::InvalidSnapshot(error))?;
        snapshots.push(journal.snapshot());
        journal
            .confirm_switched()
            .map_err(JournalCodecError::InvalidSnapshot)?;
        snapshots.push(journal.snapshot());
        journal
            .begin_rollback()
            .map_err(|error| JournalCodecError::InvalidSnapshot(error))?;
        snapshots.push(journal.snapshot());
        journal
            .confirm_rollback()
            .map_err(|error| JournalCodecError::InvalidSnapshot(error))?;
        snapshots.push(journal.snapshot());

        let mut committed = ActivationJournal::prepare(Some("release-1"), "release-2")
            .map_err(JournalCodecError::InvalidSnapshot)?;
        committed
            .begin_switch()
            .map_err(JournalCodecError::InvalidSnapshot)?;
        committed
            .confirm_switched()
            .map_err(JournalCodecError::InvalidSnapshot)?;
        committed
            .commit()
            .map_err(JournalCodecError::InvalidSnapshot)?;
        snapshots.push(committed.snapshot());

        for snapshot in snapshots {
            let encoded = encode_snapshot(&snapshot)?;
            assert_eq!(decode_snapshot(&encoded)?, snapshot);
        }
        Ok(())
    }

    #[test]
    fn rejects_truncated_and_trailing_data() -> Result<(), JournalCodecError> {
        let snapshot = ActivationJournal::prepare(None, "first")
            .map_err(JournalCodecError::InvalidSnapshot)?
            .snapshot();
        let encoded = encode_snapshot(&snapshot)?;

        assert_eq!(
            decode_snapshot(&encoded[..encoded.len() - 1]),
            Err(JournalCodecError::InvalidEncoding)
        );

        let mut trailing = encoded;
        trailing.push(0);
        assert_eq!(
            decode_snapshot(&trailing),
            Err(JournalCodecError::InvalidEncoding)
        );
        Ok(())
    }

    #[test]
    fn rejects_unknown_phase_and_invalid_optional_marker() -> Result<(), JournalCodecError> {
        let snapshot = ActivationJournal::prepare(None, "first")
            .map_err(JournalCodecError::InvalidSnapshot)?
            .snapshot();
        let mut encoded = encode_snapshot(&snapshot)?;

        encoded[MAGIC.len() + 2 + 8] = 99;
        assert_eq!(
            decode_snapshot(&encoded),
            Err(JournalCodecError::InvalidEncoding)
        );

        let mut encoded = encode_snapshot(&snapshot)?;
        encoded[MAGIC.len() + 2 + 8 + 1] = 7;
        assert_eq!(
            decode_snapshot(&encoded),
            Err(JournalCodecError::InvalidEncoding)
        );
        Ok(())
    }

    #[test]
    fn rejects_oversized_payloads() {
        let bytes = vec![0; MAX_ENCODED_SIZE + 1];
        assert_eq!(
            decode_snapshot(&bytes),
            Err(JournalCodecError::PayloadTooLarge)
        );
    }

    #[test]
    fn rejects_invalid_schema_and_generation() -> Result<(), JournalCodecError> {
        let snapshot = ActivationJournal::prepare(None, "first")
            .map_err(JournalCodecError::InvalidSnapshot)?
            .snapshot();
        let mut encoded = encode_snapshot(&snapshot)?;

        encoded[MAGIC.len()] = 2;
        assert!(matches!(
            decode_snapshot(&encoded),
            Err(JournalCodecError::InvalidSnapshot(
                ActivationError::UnsupportedSchema
            ))
        ));

        let mut encoded = encode_snapshot(&snapshot)?;
        encoded[MAGIC.len() + 2] = 1;
        assert!(matches!(
            decode_snapshot(&encoded),
            Err(JournalCodecError::InvalidSnapshot(
                ActivationError::InvalidSnapshot
            ))
        ));
        Ok(())
    }

    #[test]
    fn encoding_is_deterministic() -> Result<(), JournalCodecError> {
        let snapshot = ActivationJournal::prepare(Some("old"), "new")
            .map_err(JournalCodecError::InvalidSnapshot)?
            .snapshot();
        assert_eq!(
            encode_snapshot(&snapshot)?,
            encode_snapshot(&snapshot)?
        );
        Ok(())
    }
}
