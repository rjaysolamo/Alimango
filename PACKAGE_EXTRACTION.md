# Secure Package Extraction

M16 defines a format-independent extraction boundary. Archive format adapters
are responsible for parsing ZIP/TAR framing and translating each archive
header into an `ArchiveEntry`. They must classify file types from trusted
archive metadata, reject malformed headers, and return parser failures as
`io::Error`.

## Entry policy

- Regular files are extracted using exclusive creation in a private staging area.
- Zero-length directory entries are accepted as metadata; parent directories
  are created only as needed for regular files.
- Symbolic links, hard links, devices, sockets, and other special entries are
  rejected. No archive link is ever followed.
- Every path is validated as a normalized relative path by the staging layer.
  Absolute paths, parent traversal, prefixes, and backslash separators fail.
- Duplicate output files fail because staging uses create-new semantics.

## Resource limits

The caller supplies independent limits for archive entry count, each entry's
uncompressed size, and total uncompressed output. Declared sizes are checked
before reading. Each entry reader is additionally capped at declared size plus
one byte so an over-expanding stream is detected. The staging policy applies
its own file-count, per-file, and aggregate limits while writing.

A format adapter must not trust compressed-size metadata as a substitute for
uncompressed limits. The extraction boundary limits bytes actually emitted by
the decompressor, which prevents unbounded decompression output. Adapters
should also enforce format-specific compressed input and parser-work limits.

## Failure and ownership

Any invalid entry, unsupported type, size mismatch, parser error, or staging
failure returns a typed error. The unpersisted staging directory is removed
when extraction exits with an error. On success, the returned directory is
owned by the caller, which must retain it until the platform-approved
installation or recovery process is complete and then remove it.

## Scope boundary

This milestone does not ship a concrete ZIP or TAR parser, activate an update,
roll back an installed release, or replace native Android/iOS application
binaries. It provides the shared security boundary that concrete format
adapters must use. Platform distribution policies remain unchanged.
