# Commercial Licensing — asn1x

**asn1x** is a zero-allocation ASN.1 compiler and runtime (**UPER / APER / COER**) engineered as a modern, memory-safe replacement for `asn1c` and an alternative to proprietary toolchains (such as OSS Nokalva) for:

- **5G / LTE Telecom:** NGAP, S1AP, RRC, F1AP
- **V2X / ITS & Automotive:** ETSI CAM / DENM, IEEE 1609.2
- **Resource-constrained embedded targets:** bare-metal MCUs, RTOS firmware, safety-critical ECUs, and Rust `#![no_std]` systems

## Planned Dual Licensing Model

> Note: The repository is currently private during pre-release development. No `LICENSE` file is included until public release.

Upon release, `asn1x` will be offered under a dual-license model:

1. **Open-Source License (`GPLv3`):** Free to use for open-source projects distributed under GPLv3-compatible terms.
2. **Commercial License:** Allows linking, embedding, and distributing `asn1x` runtime code and generated encoders/decoders inside proprietary closed-source products without GPLv3 copyleft obligations.

## Why Teams License asn1x

- **Zero dynamic allocation in C99:** zero `malloc` / `free`, deterministic stack and typed pool-arena memory budgets (`asn1x_<mod>_arena_t`, `asn1x_<mod>_oer_arena_t`), explicit recursion depth limits (`ASN1X_MAX_DEPTH`).
- **Strict ISO C99 compliance:** verified in CI under `gcc -std=c99 -Wall -Wextra -Werror -pedantic -fsanitize=address,undefined` — single-header integration, no VLAs, no zero-length arrays, no implicit `<string.h>` in generated headers.
- **Rust `#![no_std]` core codecs:** zero-dependency `asn1-codec-core` (X.691) and `asn1-oer` (X.696).
- **Differential verification:** automated CI comparison against `pycrate` and strict ITU-T X.691 / X.696 vectors, plus standalone `cargo-fuzz` targets (`fuzz_per`, `fuzz_oer`, `fuzz_parser`).
- **Modern ASN.1 subset:** multi-file `IMPORTS`, `-I` search paths, unused-symbol pruning, `CLASS` / `WITH SYNTAX`, object sets, open-type dispatchers, `CONTAINING`, PER fragmentation (`>= 16384` / `65536+`), extension groups `[[ ... ]]`, and recursive type graphs.

## Commercial Tiers (Contact for Quote)

| Tier | Typical Fit | Included |
|---|---|---|
| **Team / Product** | Single closed-source product or ECU line | Perpetual commercial license for generated code & C99/Rust runtimes, priority bug fixes |
| **Enterprise / Multi-Product** | Multiple product lines, Tier-1 / telecom vendors | Organization-wide license, custom ASN.1 spec onboarding (ETSI / 3GPP / IEEE), SLA support |
| **Custom Engineering** | Certification or specialized targets | Bare-metal/MISRA hardening, `#![no_std]` generated Rust backend, custom encoding rules (DER/BER/XER), dedicated support |

## Contact

For commercial licensing inquiries, evaluation builds, or specification onboarding, please contact the repository maintainer (`kniajevich`) via private repository inquiry.
