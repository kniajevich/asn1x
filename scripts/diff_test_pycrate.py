#!/usr/bin/env python3
"""Differential test: verify asn1x Rust AND zero-alloc ISO C99 UPER/APER codecs vs pycrate."""

import importlib.util
import pathlib
import shutil
import subprocess
import sys
import tempfile

from pycrate_asn1c.asnproc import GLOBAL, PycrateGenerator, compile_text, generate_modules

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIXTURE = ROOT / "tests" / "fixtures" / "sample_its.asn"
C_RUNTIME = ROOT / "runtime" / "c" / "asn1x_per.h"


def bytes_to_c_array(data: bytes) -> str:
    return "{" + ", ".join(f"0x{b:02X}U" for b in data) + "}"


def bytes_to_rust_slice(data: bytes) -> str:
    return "&[" + ", ".join(f"0x{b:02X}" for b in data) + "]"


def bytes_to_rust_vec(data: bytes) -> str:
    return "vec![" + ", ".join(f"0x{b:02X}" for b in data) + "]"


def build_alert_rust(a: dict) -> str:
    speed = f"Some(Speed({a['speed']}))" if "speed" in a else "None"
    ext = f"Some(ExtCounter({a['extCount']}))" if "extCount" in a else "None"
    enum_map = {
        "unknown": "StationType::Unknown",
        "pedestrian": "StationType::Pedestrian",
        "passengerCar": "StationType::PassengerCar",
        "bus": "StationType::Bus",
    }
    return (
        "VehicleAlert { "
        f"station_id: {a['stationId']}, "
        f"active: {'true' if a['active'] else 'false'}, "
        f"station_type: {enum_map[a['stationType']]}, "
        f"speed: {speed}, "
        f"ext_count: {ext}, "
        f"short_tag: ShortTag({bytes_to_rust_vec(a['shortTag'])}), "
        f"device_id: DeviceId({bytes_to_rust_vec(a['deviceId'])}), "
        f"payload: Payload({bytes_to_rust_vec(a['payload'])}), "
        "}"
    )


def build_message_rust(m: dict) -> str:
    alt_name, alt_val = m["body"]
    if alt_name == "alert":
        body = f"AlertChoice::Alert({build_alert_rust(alt_val)})"
    elif alt_name == "empty":
        body = "AlertChoice::Empty"
    elif alt_name == "ping":
        body = f"AlertChoice::Ping({alt_val})"
    else:
        raise ValueError(f"unexpected alt: {alt_name}")

    if "extra" in m:
        items = ", ".join(build_alert_rust(x) for x in m["extra"])
        extra = f"Some(AlertList(vec![{items}]))"
    else:
        extra = "None"
    return f"Message {{ version: {m['version']}, body: {body}, extra: {extra} }}"


def build_alert_c_init(a: dict, var: str) -> str:
    enum_map = {
        "unknown": "StationType_UNKNOWN",
        "pedestrian": "StationType_PEDESTRIAN",
        "passengerCar": "StationType_PASSENGER_CAR",
        "bus": "StationType_BUS",
    }
    lines = [
        f"    memset(&({var}), 0, sizeof({var}));",
        f"    ({var}).station_id = (int64_t){a['stationId']};",
        f"    ({var}).active = {'true' if a['active'] else 'false'};",
        f"    ({var}).station_type.tag = {enum_map[a['stationType']]};",
    ]
    if "speed" in a:
        lines.append(f"    ({var}).has_speed = true;")
        lines.append(f"    ({var}).speed = (int64_t){a['speed']};")
    if "extCount" in a:
        lines.append(f"    ({var}).has_ext_count = true;")
        lines.append(f"    ({var}).ext_count = (int64_t){a['extCount']};")
    lines.append(f"    {{ const uint8_t st[] = {bytes_to_c_array(a['shortTag'])}; memcpy(({var}).short_tag.data, st, sizeof(st)); ({var}).short_tag.len = sizeof(st); }}")
    lines.append(f"    {{ const uint8_t di[] = {bytes_to_c_array(a['deviceId'])}; memcpy(({var}).device_id.data, di, sizeof(di)); ({var}).device_id.len = sizeof(di); }}")
    lines.append(f"    {{ const uint8_t pl[] = {bytes_to_c_array(a['payload'])}; memcpy(({var}).payload.data, pl, sizeof(pl)); ({var}).payload.len = sizeof(pl); }}")
    return "\n".join(lines)


def build_message_c_func(idx: int, name: str, m: dict, uper: bytes, aper: bytes) -> str:
    lines = [f"static void test_case_{idx}(void) {{", "    Message_t expected;", "    memset(&expected, 0, sizeof(expected));"]
    lines.append(f"    expected.version = (int64_t){m['version']};")
    alt_name, alt_val = m["body"]
    if alt_name == "alert":
        lines.append("    expected.body.tag = AlertChoice_ALERT;")
        lines.append(build_alert_c_init(alt_val, "expected.body.u.alert"))
    elif alt_name == "empty":
        lines.append("    expected.body.tag = AlertChoice_EMPTY;")
    elif alt_name == "ping":
        lines.append("    expected.body.tag = AlertChoice_PING;")
        lines.append(f"    expected.body.u.ping = (int64_t){alt_val};")
    if "extra" in m:
        lines.append("    expected.has_extra = true;")
        lines.append(f"    expected.extra.len = {len(m['extra'])}U;")
        for i, item in enumerate(m["extra"]):
            lines.append(build_alert_c_init(item, f"expected.extra.items[{i}]"))
    lines.append(f"    {{ const uint8_t ref_u[] = {bytes_to_c_array(uper)}; check_c(\"{name}\", \"UPER\", ASN1X_UPER, &expected, ref_u, sizeof(ref_u)); }}")
    lines.append(f"    {{ const uint8_t ref_a[] = {bytes_to_c_array(aper)}; check_c(\"{name}\", \"APER\", ASN1X_APER, &expected, ref_a, sizeof(ref_a)); }}")
    lines.append("}")
    return "\n".join(lines)


def main() -> int:
    asn_src = FIXTURE.read_text(encoding="utf-8")

    gen_rs = subprocess.check_output(
        ["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen", str(FIXTURE)],
        cwd=ROOT,
        text=True,
    )
    gen_h = subprocess.check_output(
        ["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen-c", str(FIXTURE)],
        cwd=ROOT,
        text=True,
    )

    sample_a1 = {
        "stationId": 0x1234,
        "active": True,
        "stationType": "passengerCar",
        "speed": -250,
        "extCount": 42,
        "shortTag": bytes([0xDE, 0xAD]),
        "deviceId": bytes([0x01, 0x02, 0x03, 0x04]),
        "payload": b"hello-v2x",
    }
    sample_a2 = {
        "stationId": 65535,
        "active": False,
        "stationType": "bus",
        "shortTag": bytes([0x00, 0xFF]),
        "deviceId": bytes([0xCA, 0xFE, 0xBA, 0xBE]),
        "payload": bytes([0xAA]),
    }
    sample_a3 = {
        "stationId": 1,
        "active": True,
        "stationType": "unknown",
        "speed": 16383,
        "extCount": 100000,
        "shortTag": bytes([0x12, 0x34]),
        "deviceId": bytes([0xFF, 0xEE, 0xDD, 0xCC]),
        "payload": bytes(range(64)),
    }
    sample_a4 = {
        "stationId": 7,
        "active": False,
        "stationType": "pedestrian",
        "speed": -1000,
        "extCount": -5,
        "shortTag": bytes([0x55, 0x66]),
        "deviceId": bytes([0x77, 0x88, 0x99, 0x00]),
        "payload": b"neg",
    }

    cases = [
        ("basic_alert_with_optionals", {"version": 3, "body": ("alert", sample_a1), "extra": [sample_a2]}),
        ("alert_no_optionals", {"version": 0, "body": ("alert", sample_a2)}),
        ("alert_ext_int_and_max_payload", {"version": 7, "body": ("alert", sample_a3), "extra": []}),
        ("choice_empty_null", {"version": 5, "body": ("empty", 0)}),
        ("choice_ping_with_neg_ext", {"version": 1, "body": ("ping", 255), "extra": [sample_a4, sample_a1]}),
    ]

    with tempfile.TemporaryDirectory() as tmp:
        tmp_path = pathlib.Path(tmp)
        py_mod_path = tmp_path / "sample_its_pycrate.py"

        GLOBAL.clear()
        compile_text(text=asn_src)
        generate_modules(PycrateGenerator, str(py_mod_path))

        spec = importlib.util.spec_from_file_location("sample_its_pycrate", py_mod_path)
        py_mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(py_mod)
        msg_obj = py_mod.SampleITS.Message

        rust_checks = []
        c_funcs = []
        c_calls = []
        for idx, (name, msg) in enumerate(cases):
            msg_obj.set_val(msg)
            uper = msg_obj.to_uper()
            aper = msg_obj.to_aper()
            rust_msg = build_message_rust(msg)
            print(f"[{name}]")
            print(f"  pycrate UPER ({len(uper)}B): {uper.hex().upper()}")
            print(f"  pycrate APER ({len(aper)}B): {aper.hex().upper()}")
            for rule_name, rule_expr, ref in [
                ("UPER", "EncodingRule::Uper", uper),
                ("APER", "EncodingRule::Aper", aper),
            ]:
                rust_checks.append(
                    f"    check_vector(\"{name}\", \"{rule_name}\", {rule_expr}, &{rust_msg}, {bytes_to_rust_slice(ref)});"
                )
            c_funcs.append(build_message_c_func(idx, name, msg, uper, aper))
            c_calls.append(f"    test_case_{idx}();")

        # 1) Rust differential harness
        main_rs = (
            "mod generated;\n"
            "use generated::*;\n"
            "use asn1_codec_core::{BitReader, BitWriter, EncodingRule};\n\n"
            "fn hex(data: &[u8]) -> String {\n"
            "    data.iter().map(|b| format!(\"{b:02X}\")).collect()\n"
            "}\n\n"
            "fn check_vector(name: &str, rule_name: &str, rule: EncodingRule, expected: &Message, pycrate_bytes: &[u8]) {\n"
            "    let mut r = BitReader::new(pycrate_bytes);\n"
            "    let decoded = Message::decode(&mut r, rule).unwrap_or_else(|e| {\n"
            "        panic!(\"{name}/{rule_name}: decode failed: {e}\")\n"
            "    });\n"
            "    assert_eq!(&decoded, expected, \"{name}/{rule_name}: decoded value mismatch\");\n"
            "    let mut out_buf = [0u8; 4096];\n"
            "    let mut w = BitWriter::new(&mut out_buf);\n"
            "    expected.encode(&mut w, rule).unwrap_or_else(|e| {\n"
            "        panic!(\"{name}/{rule_name}: encode failed: {e}\")\n"
            "    });\n"
            "    let encoded = w.finish().unwrap();\n"
            "    assert_eq!(encoded, pycrate_bytes, \"{name}/{rule_name}: byte mismatch\\n  asn1x  : {}\\n  pycrate: {}\", hex(encoded), hex(pycrate_bytes));\n"
            "    println!(\"OK  Rust {name}/{rule_name} ({} bytes bit-exact)\", encoded.len());\n"
            "}\n\n"
            "fn main() {\n"
            + "\n".join(rust_checks)
            + "\n    println!(\"ALL 10 RUST DIFFERENTIAL VECTORS MATCHED PYCRATE BIT-FOR-BIT!\");\n"
            "}\n"
        )

        harness = tmp_path / "harness"
        (harness / "src").mkdir(parents=True)
        (harness / "Cargo.toml").write_text(
            f'[package]\nname = "diff-harness"\nversion = "0.1.0"\nedition = "2021"\n\n'
            f'[dependencies]\nasn1-codec-core = {{ path = "{ROOT / "crates" / "asn1-codec-core"}" }}\n',
            encoding="utf-8",
        )
        (harness / "src" / "generated.rs").write_text(gen_rs, encoding="utf-8")
        (harness / "src" / "main.rs").write_text(main_rs, encoding="utf-8")
        subprocess.check_call(["cargo", "run", "--quiet"], cwd=harness)

        # 2) Zero-alloc strict ISO C99 + ASan/UBSan differential harness
        c_dir = tmp_path / "c_harness"
        c_dir.mkdir()
        shutil.copy2(C_RUNTIME, c_dir / "asn1x_per.h")
        (c_dir / "sample_its.h").write_text(gen_h, encoding="utf-8")
        c_main = (
            "#include <stdio.h>\n"
            "#include <stdlib.h>\n"
            "#include <string.h>\n"
            "#include \"sample_its.h\"\n\n"
            "static void check_c(const char *name, const char *rule_name, asn1x_rule_t rule, const Message_t *expected, const uint8_t *ref, size_t ref_len) {\n"
            "    uint8_t out_buf[4096];\n"
            "    asn1x_bitwriter_t w;\n"
            "    asn1x_bw_init(&w, out_buf, sizeof(out_buf));\n"
            "    asn1x_err_t err = Message_encode(expected, &w, rule);\n"
            "    if (err != ASN1X_OK) { fprintf(stderr, \"C %s/%s encode err=%d\\n\", name, rule_name, (int)err); exit(1); }\n"
            "    size_t enc_len = 0U;\n"
            "    err = asn1x_bw_finish(&w, &enc_len);\n"
            "    if (err != ASN1X_OK || enc_len != ref_len || memcmp(out_buf, ref, ref_len) != 0) {\n"
            "        fprintf(stderr, \"C %s/%s byte mismatch (enc=%zu ref=%zu)\\n\", name, rule_name, enc_len, ref_len);\n"
            "        exit(1);\n"
            "    }\n"
            "    Message_t decoded;\n"
            "    memset(&decoded, 0, sizeof(decoded));\n"
            "    asn1x_bitreader_t r;\n"
            "    asn1x_br_init(&r, ref, ref_len);\n"
            "    err = Message_decode(&decoded, &r, rule);\n"
            "    if (err != ASN1X_OK) { fprintf(stderr, \"C %s/%s decode err=%d\\n\", name, rule_name, (int)err); exit(1); }\n"
            "    uint8_t reenc[4096];\n"
            "    asn1x_bw_init(&w, reenc, sizeof(reenc));\n"
            "    err = Message_encode(&decoded, &w, rule);\n"
            "    size_t re_len = 0U;\n"
            "    if (err != ASN1X_OK || asn1x_bw_finish(&w, &re_len) != ASN1X_OK || re_len != ref_len || memcmp(reenc, ref, ref_len) != 0) {\n"
            "        fprintf(stderr, \"C %s/%s roundtrip mismatch\\n\", name, rule_name);\n"
            "        exit(1);\n"
            "    }\n"
            "    /* Negative safety check: every truncated prefix and single-bit flip must never crash/UB. */\n"
            "    for (size_t cut = 0U; cut < ref_len; cut++) {\n"
            "        Message_t tmp;\n"
            "        memset(&tmp, 0, sizeof(tmp));\n"
            "        asn1x_br_init(&r, ref, cut);\n"
            "        (void)Message_decode(&tmp, &r, rule);\n"
            "    }\n"
            "    uint8_t mutated[4096];\n"
            "    for (size_t byte_i = 0U; byte_i < ref_len; byte_i++) {\n"
            "        memcpy(mutated, ref, ref_len);\n"
            "        mutated[byte_i] ^= 0x5AU;\n"
            "        Message_t tmp;\n"
            "        memset(&tmp, 0, sizeof(tmp));\n"
            "        asn1x_br_init(&r, mutated, ref_len);\n"
            "        (void)Message_decode(&tmp, &r, rule);\n"
            "    }\n"
            "    printf(\"OK  C99 %s/%s (%zu bytes bit-exact + truncation/flip safe)\\n\", name, rule_name, enc_len);\n"
            "}\n\n"
            + "\n\n".join(c_funcs)
            + "\n\nint main(void) {\n"
            + "\n".join(c_calls)
            + "\n    puts(\"ALL 10 C99 DIFFERENTIAL VECTORS MATCHED PYCRATE BIT-FOR-BIT (ASan+UBSan clean)!\");\n"
            "    return 0;\n}\n"
        )
        (c_dir / "test_c99.c").write_text(c_main, encoding="utf-8")
        subprocess.check_call(
            [
                "gcc",
                "-std=c99",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-pedantic",
                "-fsanitize=address,undefined",
                "-O1",
                "test_c99.c",
                "-o",
                "test_c99",
            ],
            cwd=c_dir,
        )
        subprocess.check_call(["./test_c99"], cwd=c_dir)

    return 0


if __name__ == "__main__":
    sys.exit(main())
