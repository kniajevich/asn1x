# asn1x

Zero-allocation ASN.1 compiler and runtime (`UPER` / `APER`) targeting Rust `no_std` and strict ISO C99.

> Private development repository. License to be added before public release.

## Status

- `asn1-codec-core`: `#![no_std]`, zero-dependency X.691 primitives (`UPER` & `APER`), open types & forward-compatible extension skipping.
- `runtime/c/asn1x_per.h`: single-header, zero-`malloc`, strict ISO C99 runtime (ASan/UBSan clean).
- `asn1-parser`: ITU-T X.680 lexer and recursive-descent parser.
- `asn1-codegen`: Rust `encode`/`decode` emitter + zero-alloc ISO C99 header emitter (`gen` / `gen-c`).
- CI: unit tests + automated bit-exact differential verification against `pycrate` for **both Rust and C99** (`-std=c99 -Wall -Wextra -Werror -pedantic -fsanitize=address,undefined`).

## Quick Start

```bash
cargo test --workspace
cargo run -p asn1-cli -- selftest
cargo run -p asn1-cli -- gen tests/fixtures/sample_its.asn
cargo run -p asn1-cli -- gen-c tests/fixtures/sample_its.asn
python3 scripts/diff_test_pycrate.py
```
