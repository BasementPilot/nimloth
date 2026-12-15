# 0009 — Unicode property tables generated from UCD files

Status: accepted (milestone 6)

## Context

Regular expressions need general categories (`\p{Lu}`, `\w`, `\d`) and
block names (`\p{IsBasicLatin}`); `fn:normalize-unicode` needs canonical
and compatibility decompositions, combining classes and composition
exclusions; collations need decompositions too. The Rust standard library
exposes none of these, and third-party crates are not allowed (ADR 0001).

## Decision

`tools/unicode-gen` (a dependency-free workspace binary) reads Unicode
Character Database data and writes
`crates/pegnix-functions/src/unicode/tables.rs`, which is committed.
The generator reads `UnicodeData.txt`, `Blocks.txt` and
`DerivedNormalizationProps.txt` from `UCD.zip` of a Unicode release. The
committed tables are Unicode 18.0.0 (`pegnix::UNICODE_VERSION`), like the
collation table (ADR 0016). At first they were 15.0.0, read from the files
that ship with Perl.

Case mapping (`upper-case`, `lower-case`, case-insensitive regexes) uses
the Rust standard library, whose Unicode version may be newer.

## Consequences

- Nothing is read at run time; the build stays hermetic.
- Updating Unicode means running the generator on newer data and
  re-running QT3 (tests pinned to other Unicode versions are not
  applicable: the runner compares `unicode-version` dependencies with
  `UNICODE_VERSION`).
- The tables were checked once against `DerivedGeneralCategory.txt` and with
  all of `NormalizationTest.txt` (both 18.0.0), without differences. These
  files are too large to be part of the repository.
- The tables add about 400 KB of source.
