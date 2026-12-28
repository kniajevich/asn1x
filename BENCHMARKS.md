# Benchmarks — asn1x

Verified measurements captured automatically in GitHub Actions (**CI #85**, commit `6b5db03`, `ubuntu-latest`, Python 3.12, `gcc -std=c99 -O2` / `-Os`, `cargo --release`) via:

```bash
python3 scripts/bench.py --iters 100000 --py-iters 5000
```

Workload: `tests/fixtures/sample_its.asn` (`SampleITS::Message` containing a full `VehicleAlert` with constrained/negative/extensible integers, `ENUMERATED`, fixed/variable `OCTET STRING` & `BIT STRING`, `NamedBitList`, `IA5String`, `UTF8String`, `CHOICE`, and a nested `extra` `SEQUENCE OF` entry).

## Throughput & Wire Size

| Rule | Implementation | Encode (ns/op) | Encode (ops/s) | Decode (ns/op) | Decode (ops/s) | Wire (B) | Struct (B) |
|---|---|---:|---:|---:|---:|---:|---:|
| **UPER** | `asn1x` C99 | 1,004.0 | 996,006 | 653.8 | 1,529,590 | 63 | 9,696 |
| **UPER** | `asn1x` Rust | 908.1 | 1,101,164 | 1,129.5 | 885,355 | 63 | 416 |
| **UPER** | `pycrate` (Python) | 91,002.9 | 10,989 | 94,747.7 | 10,554 | 63 | - |
| **APER** | `asn1x` C99 | 1,062.6 | 941,079 | 723.5 | 1,382,113 | 70 | 9,696 |
| **APER** | `asn1x` Rust | 1,005.4 | 994,629 | 1,213.6 | 823,968 | 70 | 416 |
| **APER** | `pycrate` (Python) | 83,463.7 | 11,981 | 93,619.5 | 10,682 | 70 | - |
| **COER** | `asn1x` C99 | 87.7 | 11,407,712 | 155.7 | 6,423,020 | 82 | 9,552 |
| **COER** | `asn1x` Rust | 123.5 | 8,096,510 | 466.5 | 2,143,531 | 82 | 416 |
| **COER** | `pycrate` (Python) | 61,059.0 | 16,378 | 79,653.6 | 12,554 | 82 | - |

### Speedup vs `pycrate` (Pure Python Baseline)

| Rule | C99 Encode | C99 Decode | Rust Encode | Rust Decode |
|---|---:|---:|---:|---:|
| **UPER** | **91×** | **145×** | **100×** | **84×** |
| **APER** | **79×** | **129×** | **83×** | **77×** |
| **COER** | **696×** | **512×** | **494×** | **171×** |

Wire compactness relative to `UPER` (63 B): `APER` is 70 B (+11.1%), `COER` is 82 B (+30.2%).

## Code Size Footprint

| Artifact | Size |
|---|---:|
| `runtime/c/asn1x_per.h` (single-header PER runtime) | 43,639 B |
| `runtime/c/asn1x_oer.h` (single-header OER/COER runtime) | 13,871 B |
| Generated `sample_its.h` (C99 PER) | 16,565 B |
| Generated `sample_its_oer.h` (C99 COER) | 16,611 B |
| Generated `generated.rs` (Rust PER) | 14,725 B |
| Generated `generated.rs` (Rust COER) | 13,345 B |
| Generated `sample_its_pycrate.py` | 9,299 B |
| **C99 PER codec `.text`** (`gcc -std=c99 -Os -c`) | **10,614 B (10.4 KiB)** |
| **C99 COER codec `.text`** (`gcc -std=c99 -Os -c`) | **5,942 B (5.8 KiB)** |

## Methodology & Notes

- Correctness is verified byte-for-byte before timing begins for every rule and target.
- Warmup iterations (`iters / 10`) run prior to measurement; timing loops prevent dead-code elimination via `volatile` sinks (C99) and `std::hint::black_box` (Rust).
- **C99 vs Rust decode:** C99 structs store all bounded fields inline (`9.5–9.7 KB`, zero `malloc`/`free`, including `memset` before each decode call). Generated Rust structs (`416 B` stack frame) own heap-backed `Vec<T>` / `String` buffers, which accounts for the `1.7×–3.0×` decode advantage of zero-alloc C99.
- **`pycrate` baseline:** `s2.namedFlags` uses `(0b1, 1)` (non-empty `NamedBitList`) because `pycrate`'s `from_coer` raises `TypeError` on a zero-length bit string (`char.get_uint(0) >> 0`).
- `.text` measurements compile a minimal translation unit exposing `obj_enc` and `obj_dec` wrappers (excluding `libc`, `main`, and timing code).
