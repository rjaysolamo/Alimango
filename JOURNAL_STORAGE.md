# Journal Storage Contract (M7)

M7 defines a deterministic, dependency-free binary codec for M6 activation
snapshots. The codec validates snapshots before encoding and after decoding.
It rejects payloads larger than 512 bytes, unsupported schema versions,
invalid phase/generation combinations, invalid release identifiers, malformed
UTF-8, unknown phase/option tags, truncated input, and trailing bytes.

## Encoding

The byte representation is versioned by the fixed magic prefix
`ALIMANGO-JOURNAL-V1\0`. It then stores the schema version (little-endian
u16), generation (little-endian u64), phase tag, and phase fields. Optional
release identifiers use a one-byte presence marker. Identifiers are length-
prefixed UTF-8 strings and are validated by the M6 release-ID rules.

The codec is deterministic for a given snapshot. It is not an authentication
mechanism: a local attacker able to replace journal bytes may also replace
valid state. Hosts must protect journal storage with platform-appropriate
permissions and, where the threat model requires it, authenticated storage.

## Host storage responsibilities

The codec operates on byte slices and does not read or write files. A host
adapter must:

1. Load at most 512 bytes from its journal source before decoding.
2. Treat every decode error as an invalid journal and fail closed.
3. Serialize writers so an older generation cannot overwrite a newer one.
4. Write encoded bytes to a host-controlled temporary object, flush data and
   required metadata using the platform's documented durability procedure,
   then replace the journal using a platform-supported atomic/durable method.
5. Keep the previous journal intact until replacement is confirmed durable.
6. On startup, decode and validate the journal before acting on the M6 recovery
   action. Reconcile it with the actual active-release state; never infer state
   from an unreadable or inconsistent journal.

Do not assume that a generic rename, file move, or directory replacement is
atomic or power-loss durable on every platform or filesystem. M7 does not
implement a filesystem journal store, inter-process lock, authenticated
journal, or platform-specific durability primitive.

## API

- `encode_snapshot(&ActivationSnapshot) -> Result<Vec<u8>, JournalCodecError>`
- `decode_snapshot(&[u8]) -> Result<ActivationSnapshot, JournalCodecError>`

The decoder consumes exactly one complete snapshot. It does not accept trailing
records or unknown extensions; a future incompatible representation requires
a new magic/version and an explicit migration policy.
