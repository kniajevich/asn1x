# asn1x — Session Handoff

Private repo: `kniajevich/asn1x` (branch `main`, push via `github-scaffold-agent`, no `LICENSE` yet — dual licensing GPLv3 + Commercial planned before public release).

## Architecture
- `crates/asn1-codec-core` — `#![no_std]`, zero-dep ITU-T X.691 (`UPER` & `APER`).
- `crates/asn1-oer` — `#![no_std]`, zero-dep ITU-T X.696 (`OER` / `COER`).
- `runtime/c/asn1x_per.h` — single-header, zero-`malloc`, strict ISO C99 PER runtime.
- `runtime/c/asn1x_oer.h` — single-header, zero-`malloc`, strict ISO C99 COER runtime.
- `crates/asn1-ast` — X.680 AST (`ExtItem::Single`, `ExtItem::Group` for `[[ ... ]]`).
- `crates/asn1-parser` — lexer & recursive-descent parser.
- `crates/asn1-codegen` — 4 emitters: `lib.rs` (Rust PER), `c99.rs` (C99 PER), `oer.rs` (Rust COER), `c99_oer.rs` (C99 COER).
- `crates/asn1-cli` — commands: `selftest`, `parse`, `gen`, `gen-c`, `gen-oer`, `gen-c-oer`.

## CI (`.github/workflows/ci.yml`)
- `test`: `cargo check/test --workspace`, `asn1x selftest`.
- `differential-pycrate`: `diff_test_pycrate.py` (220 UPER/APER vectors), `diff_test_oer.py` (110 COER vectors), `diff_test_ext.py` (24 extension & `[[ ... ]]` vectors) — Rust + C99 (`-std=c99 -Wall -Wextra -Werror -pedantic -fsanitize=address,undefined`).

## Rules / Conventions
- Keep JSON push bundles small (1–2 files per message) to avoid truncation.
- Known pycrate quirk: `NamedBitList` passed as explicit tuple `(0b1010, 4)` is not trimmed by `pycrate`; `asn1x` strictly trims per X.691 §16.2.

## Next Milestones
1. `DEFAULT` values in `SEQUENCE` + `VisibleString`/`PrintableString`.
2. `CHOICE` extension additions (encoding known ones, not just skipping).
3. Real ETSI ITS (CAM/DENM) or 3GPP RRC snippet smoke test + `CLASS` / Open Types (`&id`, `CONTAINING`).
4. Benchmark suite vs `pycrate` / `asn1c` (`BENCHMARKS.md`), `cargo-fuzz`, and Dual-License release (`GPLv3` + `COMMERCIAL.md`).
