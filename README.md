# asn1x

Zero-allocation ASN.1 compiler and runtime (`UPER` / `APER` / `OER`) targeting Rust `no_std` and C99.

> Private development repository. License to be added before public release.

## Workspace Layout

- `crates/asn1-codec-core` — `#![no_std]`, zero-dependency X.691 bit cursor & UPER/APER primitives.
- `crates/asn1-ast` — ITU-T X.680 abstract syntax tree.
- `crates/asn1-parser` — lexer and recursive-descent parser for ASN.1 modules.
- `crates/asn1-codegen` — code generator (Rust `no_std` now, C99 next).
- `crates/asn1-cli` — CLI (`selftest`, `parse`, `gen`).

## Quick Start

```bash
cargo test --workspace
cargo check -p asn1-codec-core
cargo run -p asn1-cli -- selftest
```
