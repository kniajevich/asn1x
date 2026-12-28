# asn1x

Zero-allocation ASN.1 compiler and runtime (**UPER / APER / COER**) targeting **Rust** (`#![no_std]` core codecs) and **strict ISO C99** (single-header, zero `malloc`/`free`, typed pool arenas for recursive types).

> **Status:** Private development repository. Planned dual licensing (**GPLv3** + commercial license; see [COMMERCIAL.md](COMMERCIAL.md)). No `LICENSE` file is distributed prior to public release.

## Highlights (CI #85, `SampleITS` V2X Message)

See [BENCHMARKS.md](BENCHMARKS.md) for full methodology, wire sizes, and code-size footprint.

| Rule | C99 Encode | C99 Decode | Rust Encode | Rust Decode | C99 `.text` (`-Os`) |
|---|---:|---:|---:|---:|---:|
| **UPER** (63 B) | 1,004.0 ns (~1.00M ops/s) | 653.8 ns (1.53M ops/s) | 908.1 ns (1.10M ops/s) | 1,129.5 ns (885k ops/s) | 10.4 KiB |
| **APER** (70 B) | 1,062.6 ns (941k ops/s) | 723.5 ns (1.38M ops/s) | 1,005.4 ns (995k ops/s) | 1,213.6 ns (824k ops/s) | (shared) |
| **COER** (82 B) | 87.7 ns (11.4M ops/s) | 155.7 ns (6.42M ops/s) | 123.5 ns (8.10M ops/s) | 466.5 ns (2.14M ops/s) | 5.8 KiB |

## Architecture & Workspace

| Crate / Path | Role |
|---|---|
| `crates/asn1-codec-core` | `#![no_std]`, zero-dependency ITU-T X.691 (`UPER` / `APER`) bit cursor & primitives |
| `crates/asn1-oer` | `#![no_std]`, zero-dependency ITU-T X.696 (`OER` / `COER`) byte cursor & primitives |
| `crates/asn1-ast` | ASN.1 AST (`Module`, `ImportGroup`, `CLASS`, objects, object sets, constraints) |
| `crates/asn1-parser` | Lexer, parser, nested `/* ... */` comments, multi-file `IMPORTS` resolver & symbol pruner |
| `crates/asn1-codegen` | Rust & strict ISO C99 code generators (Tarjan SCC recursion, `ASN1X_MAX_DEPTH = 32`, typed pool arenas) |
| `crates/asn1-cli` | Multi-file CLI compiler (`<file.asn>... [-I <dir>] [--root <Module>]`) |
| `runtime/c/asn1x_per.h` | Single-header zero-alloc ISO C99 runtime for `UPER` / `APER` |
| `runtime/c/asn1x_oer.h` | Single-header zero-alloc ISO C99 runtime for `OER` / `COER` |
| `fuzz/` | Standalone `cargo-fuzz` workspace (`fuzz_per`, `fuzz_oer`, `fuzz_parser`) |
| `scripts/bench.py` | Throughput & code-size benchmark harness (Rust `--release` & C99 `-O2` vs `pycrate`) |

> Note: The core runtime crates (`asn1-codec-core`, `asn1-oer`) and all generated C99 codecs perform zero dynamic allocation. Generated Rust code currently uses standard owned types (`Vec<T>`, `String`, `Box<T>` for direct recursion).

## Supported ASN.1 Features

- **Core types:** `BOOLEAN`, `NULL`, `INTEGER` (constrained, negative, unconstrained, extensible `...`, named numbers), `ENUMERATED` (sorted root index for PER, signed value for COER, extensible), `OCTET STRING` (fixed / variable / extensible / fragmented), `BIT STRING` (fixed / variable / extensible / fragmented / `NamedBitList` §16.2 trailing-zero trimming).
- **Strings & constraints:** `IA5String`, `UTF8String`, `VisibleString`, `PrintableString`, `NumericString`, `FROM(...)` permitted alphabets, `SIZE(...)`, PER length fragmentation (`>= 16384` and `65536+`).
- **Constructed types & extensibility:** `SEQUENCE`, `SET`, `SEQUENCE OF`, `SET OF`, `CHOICE`, `OPTIONAL`, `DEFAULT`, extension markers `...`, extension addition groups `[[ ... ]]`, unknown extension skipping (including `CHOICE` v3 payloads).
- **X.681 / X.682:** `CLASS`, `WITH SYNTAX`, information objects and object sets, open-type dispatchers, `CONTAINING` (`OCTET STRING` and `BIT STRING`).
- **Modules & recursion:** multi-file `IMPORTS ... FROM Mod [{ oid }];`, `EXPORTS`, OID module headers, nested `/* ... */` comments, optional `[...]` tags, integer constants `maxFoo INTEGER ::= N`, order-independent `CLASS` pre-scan, `-I` include directories, unused-symbol pruning, Tarjan SCC cycle detection (`Box<T>` in Rust; forward `typedef struct` + zero-alloc typed pool arenas `asn1x_<mod>_arena_t` / `asn1x_<mod>_oer_arena_t` in C99), recursion depth guard (`ASN1X_MAX_DEPTH = 32`).

## Verification & Standards Compliance

Every commit is verified in GitHub Actions against `pycrate` and strict ITU-T X.691 / X.696 reference vectors. All generated C99 code is compiled and tested under:

```text
gcc -std=c99 -Wall -Wextra -Werror -pedantic -fsanitize=address,undefined
```

C99 guarantees: `/* ... */` comments only, no VLAs, no zero-length arrays, no `malloc`/`free`, no implicit `<string.h>` in generated headers, explicit `NULL` and depth guards.

| CI Suite | Scope | Verified Result |
|---|---|---|
| `diff_test_pycrate.py` + `diff_test_oer.py` | `SampleITS` UPER / APER / COER (Rust + C99 ASan/UBSan, truncation & bit-flip checks) | 330/330 vectors (`55 x 3 rules x 2 targets`) |
| `diff_test_ext.py` | `SEQUENCE` extensions & `[[ ... ]]` groups (Rust + C99) | Passed |
| `diff_test_bundle8.py` | `DEFAULT`, `VisibleString` / `PrintableString`, `CHOICE` extensions & charset checks | 402/402 vectors |
| `diff_test_bundle9.py` | PER fragmentation (`>= 16384` / `65536+`), `NumericString`, `FROM(...)`, `SET` / `SET OF` | 192/192 vectors |
| `diff_test_bundle10.py` | `CLASS`, `WITH SYNTAX`, objects / object sets, open-type dispatchers, `CONTAINING` | 42/42 vectors |
| `diff_test_bundle11.py` | Multi-file `IMPORTS`, `-I`, reverse-order, pruning, recursion & depth guard, ETSI ITS (`CAM-PDU`, `DENM-PDU`) & 3GPP (`NGAP-InitialUEMessage`, `RRC-Container`) smoke | Passed |

### Strict Standard Compliance vs Known `pycrate` Quirks

Where `pycrate` diverges from ITU-T X.691 / X.696, `asn1x` follows the standard strictly:

1. `NamedBitList` without fixed `SIZE`: `asn1x` trims trailing zero bits per X.691 §16.2 (`(0b1010, 4)` -> `(0b101, 3)`).
2. `APER` `SEQUENCE` extensions: `asn1x` does not emit the spurious extra `0x00` byte between extension presence bitmap and first open type.
3. `COER` `NULL` open type / `CHOICE`: `asn1x` encodes an empty open type (`00`) per X.696 §30.
4. `COER` `BIT STRING (CONTAINING T)`: verified strictly against X.696 (working around `pycrate`'s `from_coer` decoding bug).

## CLI Usage

```bash
cargo test --workspace
cargo run -p asn1-cli -- selftest
cargo run -p asn1-cli -- parse tests/fixtures/sample_its.asn
cargo run -p asn1-cli -- gen tests/fixtures/sample_its.asn        # Rust UPER/APER
cargo run -p asn1-cli -- gen-c tests/fixtures/sample_its.asn      # C99  UPER/APER
cargo run -p asn1-cli -- gen-oer tests/fixtures/sample_its.asn    # Rust COER
cargo run -p asn1-cli -- gen-c-oer tests/fixtures/sample_its.asn  # C99  COER

# Multi-file compilation with IMPORTS resolution and pruning
cargo run -p asn1-cli -- gen-c main.asn -I ./asn1_defs --root MainModule
```

## Fuzzing & Benchmarks

```bash
# Continuous libFuzzer targets (requires nightly + cargo-fuzz)
cd fuzz
cargo +nightly fuzz run fuzz_per
cargo +nightly fuzz run fuzz_oer
cargo +nightly fuzz run fuzz_parser

# Throughput & code-size benchmark (Rust --release & ISO C99 -O2 vs pycrate)
python3 scripts/bench.py --iters 100000 --py-iters 5000
```

For commercial licensing and enterprise support, see [COMMERCIAL.md](COMMERCIAL.md).
