# Journal Store Contract (M8)

M8 adds a platform-independent `JournalStore` boundary and
`JournalRepository`. The repository validates encoded snapshots and enforces
the expected generation progression. The host implements the actual storage.

## Required adapter guarantees

A `JournalStore` implementation must:

1. Bound reads to the requested maximum (512 bytes) before allocating or
   returning journal data.
2. Return an error for missing/corrupt/unreadable storage distinctions as
   appropriate; only a genuinely absent journal may return `Ok(None)`.
3. Implement `compare_and_store` as one serialized/atomic compare-and-replace
   operation across every writer, including other processes where applicable.
4. Compare the persisted generation with `expected_generation`; `None`
   means the journal must not already exist.
5. Make the replacement durable according to the platform's documented
   procedure before returning success. Preserve the previous valid journal
   until the replacement is confirmed durable.
6. Never silently overwrite a newer generation or recover by guessing.

The repository encodes snapshots before calling the adapter and accepts only
an initial generation 0 when no journal exists, or exactly the next generation
when updating an existing journal. It validates every loaded payload through
the M7 decoder and rejects corrupt or oversized data.

## API

- `JournalStore::load(max_bytes)` returns the current bounded byte payload.
- `JournalStore::compare_and_store(expected_generation, bytes)` performs the
  host's atomic, durable generation check and replacement.
- `JournalRepository::load()` returns a validated snapshot or an error.
- `JournalRepository::save(expected_generation, snapshot)` validates the
  generation progression, encodes the snapshot, then delegates storage.

A storage conflict is an error, not a retry instruction. The caller must reload
the latest snapshot, reconcile the activation state, and decide whether a new
transition is valid before trying again.

## Security and platform limits

The trait is a contract, not an implementation of filesystem locking, atomic
rename, fsync, directory metadata durability, or authenticated storage. A host
must use platform-supported primitives and test crash/power-loss behavior on
its actual filesystem and device. Do not claim that an adapter is durable or
atomic until those guarantees are demonstrated.

M8 does not implement a concrete filesystem/database store, encryption or
authentication, process locking, package installation, health checks, or native
application replacement. Android and iOS native application updates must still
use their permitted distribution mechanisms.
