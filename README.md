# asn1x

Zero-allocation ASN.1 compiler and runtime (**UPER / APER / COER**) targeting **Rust `no_std`** and **strict ISO C99**.

> Private development repository. License to be added before public release.

## Verified Capabilities (330/330 Differential Vectors vs `pycrate`)

| Rule | Standard | Rust (`#![no_std]`, 0 deps) | ISO C99 (single-header, 0 `malloc`, ASan+UBSan) |
|---|---|---|---|
| **UPER** | ITU-T X.691 | 55/55 bit-exact | 55/55 bit-exact + truncation/bit-flip safe |
| **APER** | ITU-T X.691 | 55/55 bit-exact | 55/55 bit-exact + truncation/bit-flip safe |
| **COER** | ITU-T X.696 | 55/55 byte-exact | 55/55 byte-exact + truncation/bit-flip safe |

Supported types: `BOOLEAN`, `NULL`, `INTEGER` (constrained / negative / unconstrained / extensible `...`), `ENUMERATED` (sorted root index for PER, signed value for COER, extensible), `OCTET STRING` (fixed / variable / extensible), `BIT STRING` (fixed / variable / NamedBitList §16.2 trimming), `IA5String` (7-bit UPER / 8-bit APER / OER), `UTF8String`, `SEQUENCE` (`OPTIONAL`, `...`), `CHOICE` (`...`), `SEQUENCE OF`.

## CLI Commands

```bash
cargo test --workspace
cargo run -p asn1-cli -- selftest
cargo run -p asn1-cli -- parse tests/fixtures/sample_its.asn
cargo run -p asn1-cli -- gen tests/fixtures/sample_its.asn        # Rust UPER/APER
cargo run -p asn1-cli -- gen-c tests/fixtures/sample_its.asn      # C99  UPER/APER
cargo run -p asn1-cli -- gen-oer tests/fixtures/sample_its.asn    # Rust COER
cargo run -p asn1-cli -- gen-c-oer tests/fixtures/sample_its.asn  # C99  COER
```
