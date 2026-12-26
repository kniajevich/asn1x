# asn1x

Zero-allocation ASN.1 compiler and runtime (`UPER` / `APER` / `OER`) targeting Rust `no_std` and C99.

> Private development repository. License to be added before public release.

## Status

- `asn1-codec-core`: `#![no_std]`, zero-dependency X.691 primitives (`UPER` & `APER`), open types & forward-compatible extension skipping.
- `asn1-parser`: ITU-T X.680 lexer and recursive-descent parser.
- `asn1-codegen`: Rust `encode`/`decode` emitter with X.691 §14.2 `ENUMERATED` value sorting.
- CI: unit tests + automated bit-exact differential verification against `pycrate` (`UPER` & `APER`).

## Quick Start

```bash
cargo test --workspace
cargo run -p asn1-cli -- selftest
cargo run -p asn1-cli -- gen tests/fixtures/sample_its.asn
python3 scripts/diff_test_pycrate.py
```
