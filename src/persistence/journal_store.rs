//! Generation-aware storage boundary for activation journal snapshots.
//!
//! The host supplies the durable, atomic compare-and-store implementation.
//! This module validates bytes and generation progression before delegating.

use std::{error::Error, fmt};

use crate::{
    activation::ActivationSnapshot,
    journal::{JournalCodecError, decode_snapshot, encode_snapshot},
};

pub const MAX_JOURNAL_BYTES: usize = 512;

/// Host storage must bound reads and durably compare-and-store one journal.
pub trait JournalStore {
    type Error;

    /// Return the current bytes, reading no more than `max_bytes`.
    ///
    /// Implementations must return an error rather than allocate/read beyond
    /// the supplied bound. The repository independently checks returned size.
    fn load(&mut self, max_bytes: usize) -> Result<Option<Vec<u8>>, Self::Error>;

    /// Replace the journal only if its current generation matches
    /// `expected_generation` (`None` means no journal exists).
    ///
    /// Success means the replacement is durable according to the host
    /// platform's documented guarantees. The comparison and replacement must
    /// be one serialized/atomic operation across all writers.
    fn compare_and_store(
        &mut self,
        expected_generation: Option<u64>,
        encoded_snapshot: &[u8],
    ) -> Result<(), Self::Error>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum JournalRepositoryError<E> {
    Store(E),
    Codec(JournalCodecError),
    PayloadTooLarge,
    InvalidGeneration,
}

impl<E: fmt::Display> fmt::Display for JournalRepositoryError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => write!(formatter, "journal storage failed: {error}"),
            Self::Codec(error) => write!(formatter, "journal data is invalid: {error}"),
            Self::PayloadTooLarge => formatter.write_str("journal payload exceeds size limit"),
            Self::InvalidGeneration => formatter.write_str("journal generation is invalid"),
        }
    }
}

impl<E: Error + 'static> Error for JournalRepositoryError<E> {}

/// Validates journal snapshots and delegates durable storage to a host adapter.
pub struct JournalRepository<S> {
    store: S,
}

impl<S: JournalStore> JournalRepository<S> {
    pub const fn new(store: S) -> Self {
        Self { store }
    }

    /// Loads and validates the persisted snapshot; corrupt data is never ignored.
    pub fn load(&mut self) -> Result<Option<ActivationSnapshot>, JournalRepositoryError<S::Error>> {
        let Some(bytes) = self
            .store
            .load(MAX_JOURNAL_BYTES)
            .map_err(JournalRepositoryError::Store)?
        else {
            return Ok(None);
        };
        if bytes.len() > MAX_JOURNAL_BYTES {
            return Err(JournalRepositoryError::PayloadTooLarge);
        }
        decode_snapshot(&bytes)
            .map(Some)
            .map_err(JournalRepositoryError::Codec)
    }

    /// Persists only the initial generation or the exact next generation.
    ///
    /// The host store must atomically compare the previous generation and make
    /// the new encoded snapshot durable before returning success.
    pub fn save(
        &mut self,
        expected_generation: Option<u64>,
        snapshot: &ActivationSnapshot,
    ) -> Result<(), JournalRepositoryError<S::Error>> {
        let expected_next = match expected_generation {
            None => Some(0),
            Some(generation) => generation.checked_add(1),
        };
        if expected_next != Some(snapshot.generation) {
            return Err(JournalRepositoryError::InvalidGeneration);
        }

        let bytes = encode_snapshot(snapshot).map_err(JournalRepositoryError::Codec)?;
        self.store
            .compare_and_store(expected_generation, &bytes)
            .map_err(JournalRepositoryError::Store)
    }

    pub fn into_inner(self) -> S {
        self.store
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activation::ActivationJournal;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum MemoryStoreError {
        Conflict,
        ReadLimitExceeded,
    }

    impl fmt::Display for MemoryStoreError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str(match self {
                Self::Conflict => "generation conflict",
                Self::ReadLimitExceeded => "read limit exceeded",
            })
        }
    }

    impl Error for MemoryStoreError {}

    #[derive(Default)]
    struct MemoryStore {
        bytes: Option<Vec<u8>>,
    }

    impl JournalStore for MemoryStore {
        type Error = MemoryStoreError;

        fn load(&mut self, max_bytes: usize) -> Result<Option<Vec<u8>>, Self::Error> {
            if self
                .bytes
                .as_ref()
                .is_some_and(|bytes| bytes.len() > max_bytes)
            {
                return Err(MemoryStoreError::ReadLimitExceeded);
            }
            Ok(self.bytes.clone())
        }

        fn compare_and_store(
            &mut self,
            expected_generation: Option<u64>,
            encoded_snapshot: &[u8],
        ) -> Result<(), Self::Error> {
            let actual_generation = self
                .bytes
                .as_deref()
                .map(decode_snapshot)
                .transpose()
                .map_err(|_| MemoryStoreError::Conflict)?
                .map(|snapshot| snapshot.generation);
            if actual_generation != expected_generation {
                return Err(MemoryStoreError::Conflict);
            }
            self.bytes = Some(encoded_snapshot.to_vec());
            Ok(())
        }
    }

    #[test]
    fn stores_and_loads_validated_snapshots() -> Result<(), JournalRepositoryError<MemoryStoreError>>
    {
        let mut repository = JournalRepository::new(MemoryStore::default());
        let journal = ActivationJournal::prepare(None, "release-1")
            .map_err(|_| JournalRepositoryError::InvalidGeneration)?;
        let snapshot = journal.snapshot();
        repository.save(None, &snapshot)?;
        assert_eq!(repository.load()?, Some(snapshot));
        Ok(())
    }

    #[test]
    fn rejects_skipped_or_repeated_generations() -> Result<(), Box<dyn Error>> {
        let mut repository = JournalRepository::new(MemoryStore::default());
        let mut journal = ActivationJournal::prepare(None, "release-1")?;
        assert_eq!(
            repository.save(Some(0), &journal.snapshot()),
            Err(JournalRepositoryError::InvalidGeneration)
        );
        repository.save(None, &journal.snapshot())?;
        assert_eq!(
            repository.save(None, &journal.snapshot()),
            Err(JournalRepositoryError::Store(MemoryStoreError::Conflict))
        );
        journal.begin_switch()?;
        repository.save(Some(0), &journal.snapshot())?;
        Ok(())
    }

    #[test]
    fn rejects_corrupt_persisted_bytes() {
        let store = MemoryStore {
            bytes: Some(vec![0; 8]),
        };
        let mut repository = JournalRepository::new(store);
        assert!(matches!(
            repository.load(),
            Err(JournalRepositoryError::Codec(_))
        ));
    }

    struct OversizedStore;

    impl JournalStore for OversizedStore {
        type Error = MemoryStoreError;

        fn load(&mut self, _max_bytes: usize) -> Result<Option<Vec<u8>>, Self::Error> {
            Ok(Some(vec![0; MAX_JOURNAL_BYTES + 1]))
        }

        fn compare_and_store(
            &mut self,
            _expected_generation: Option<u64>,
            _encoded_snapshot: &[u8],
        ) -> Result<(), Self::Error> {
            Ok(())
        }
    }

    #[test]
    fn rejects_store_that_returns_oversized_data() {
        let mut repository = JournalRepository::new(OversizedStore);
        assert_eq!(
            repository.load(),
            Err(JournalRepositoryError::PayloadTooLarge)
        );
    }
}
