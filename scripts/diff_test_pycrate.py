#!/usr/bin/env python3
"""Differential fuzz test: verify asn1x Rust & ISO C99 UPER/APER codecs vs pycrate."""

import importlib.util
import pathlib
import random
import shutil
import string
import subprocess
import sys
import tempfile

from pycrate_asn1c.asnproc import GLOBAL, PycrateGenerator, compile_text, generate_modules

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIXTURE = ROOT / "tests" / "fixtures" / "sample_its.asn"
C_RUNTIME = ROOT / "runtime" / "c" / "asn1x_per.h"

ENUM_KEYS = ["unknown", "pedestrian", "passengerCar", "bus"]
RUST_ENUM = {
    "unknown": "StationType::Unknown",
    "pedestrian": "StationType::Pedestrian",
    "passengerCar": "StationType::PassengerCar",
    "bus": "StationType::Bus",
}
C_ENUM = {
    "unknown": "StationType_UNKNOWN",
    "pedestrian": "StationType_PEDESTRIAN",
    "passengerCar": "StationType_PASSENGER_CAR",
    "bus": "StationType_BUS",
}
UTF8_SAMPLES = ["ok", "V2X-alert", "caf\u00e9", "\u043f\u0440\u0438\u0432\u0435\u0442", "edge\U0001f680"]


def bytes_to_c_array(data: bytes) -> str:
    return "{" + ", ".join(f"0x{b:02X}U" for b in data) + "}" if data else "{0U}"


def bytes_to_rust_slice(data: bytes) -> str:
    return "&[" + ", ".join(f"0x{b:02X}" for b in data) + "]"


def bytes_to_rust_vec(data: bytes) -> str:
    return "vec![" + ", ".join(f"0x{b:02X}" for b in data) + "]"


def bitstr_to_bytes(val: int, bit_len: int) -> bytes:
    nbytes = (bit_len + 7) // 8
    if nbytes == 0:
        return b""
    rem = bit_len % 8
    padded = (val << (8 - rem)) if rem else val
    return padded.to_bytes(nbytes, "big")


def trim_named_bits(val: int, bit_len: int) -> tuple[int, int]:
    while bit_len > 0 and (val & 1) == 0:
        val >>= 1
        bit_len -= 1
    return (val, bit_len)


def rust_str(s: str) -> str:
    return f"String::from_utf8({bytes_to_rust_vec(s.encode('utf-8'))}).unwrap()"


def build_alert_rust(a: dict) -> str:
    speed = f"Some(Speed({a['speed']}))" if "speed" in a else "None"
    ext = f"Some(ExtCounter({a['extCount']}))" if "extCount" in a else "None"
    note = f"Some(Note({rust_str(a['note'])}))" if "note" in a else "None"
    nf_v, nf_l = trim_named_bits(*a["namedFlags"])
    return (
        "VehicleAlert { "
        f"station_id: {a['stationId']}, active: {'true' if a['active'] else 'false'}, "
        f"station_type: {RUST_ENUM[a['stationType']]}, speed: {speed}, ext_count: {ext}, "
        f"short_tag: ShortTag({bytes_to_rust_vec(a['shortTag'])}), "
        f"device_id: DeviceId({bytes_to_rust_vec(a['deviceId'])}), "
        f"tag8: Tag8(({bytes_to_rust_vec(bitstr_to_bytes(*a['tag8']))}, {a['tag8'][1]})), "
        f"mask20: Mask20(({bytes_to_rust_vec(bitstr_to_bytes(*a['mask20']))}, {a['mask20'][1]})), "
        f"flags: Flags(({bytes_to_rust_vec(bitstr_to_bytes(*a['flags']))}, {a['flags'][1]})), "
        f"named_flags: NamedFlags(({bytes_to_rust_vec(bitstr_to_bytes(nf_v, nf_l))}, {nf_l})), "
        f"label: Label({rust_str(a['label'])}), note: {note}, "
        f"payload: Payload({bytes_to_rust_vec(a['payload'])}), }}"
    )


def build_message_rust(m: dict) -> str:
    alt_name, alt_val = m["body"]
    if alt_name == "alert":
        body = f"AlertChoice::Alert({build_alert_rust(alt_val)})"
    elif alt_name == "empty":
        body = "AlertChoice::Empty"
    else:
        body = f"AlertChoice::Ping({alt_val})"
    extra = f"Some(AlertList(vec![{', '.join(build_alert_rust(x) for x in m['extra'])}]))" if "extra" in m else "None"
    return f"Message {{ version: {m['version']}, body: {body}, extra: {extra} }}"


def c_copy_bytes(var: str, field: str, data: bytes, len_field: str = "len", len_val: int | None = None) -> str:
    lval = len(data) if len_val is None else len_val
    if not data:
        return f"    ({var}).{field}.{len_field} = {lval}U;"
    return f"    {{ const uint8_t tb[] = {bytes_to_c_array(data)}; memcpy(({var}).{field}.data, tb, {len(data)}U); ({var}).{field}.{len_field} = {lval}U; }}"


def build_alert_c_init(a: dict, var: str) -> str:
    lines = [
        f"    memset(&({var}), 0, sizeof({var}));",
        f"    ({var}).station_id = (int64_t){a['stationId']};",
        f"    ({var}).active = {'true' if a['active'] else 'false'};",
        f"    ({var}).station_type.tag = {C_ENUM[a['stationType']]};",
    ]
    if "speed" in a:
        lines.append(f"    ({var}).has_speed = true; ({var}).speed = (int64_t){a['speed']};")
    if "extCount" in a:
        lines.append(f"    ({var}).has_ext_count = true; ({var}).ext_count = (int64_t){a['extCount']};")
    lines.append(c_copy_bytes(var, "short_tag", a["shortTag"]))
    lines.append(c_copy_bytes(var, "device_id", a["deviceId"]))
    lines.append(c_copy_bytes(var, "tag8", bitstr_to_bytes(*a["tag8"]), "bit_len", a["tag8"][1]))
    lines.append(c_copy_bytes(var, "mask20", bitstr_to_bytes(*a["mask20"]), "bit_len", a["mask20"][1]))
    lines.append(c_copy_bytes(var, "flags", bitstr_to_bytes(*a["flags"]), "bit_len", a["flags"][1]))
    nf_v, nf_l = trim_named_bits(*a["namedFlags"])
    lines.append(c_copy_bytes(var, "named_flags", bitstr_to_bytes(nf_v, nf_l), "bit_len", nf_l))
    lines.append(c_copy_bytes(var, "label", a["label"].encode("ascii")))
    if "note" in a:
        lines.append(f"    ({var}).has_note = true;")
        lines.append(c_copy_bytes(var, "note", a["note"].encode("utf-8")))
    lines.append(c_copy_bytes(var, "payload", a["payload"]))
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
    else:
        lines.append("    expected.body.tag = AlertChoice_PING;")
        lines.append(f"    expected.body.u.ping = (int64_t){alt_val};")
    if "extra" in m:
        lines.append(f"    expected.has_extra = true; expected.extra.len = {len(m['extra'])}U;")
        for i, item in enumerate(m["extra"]):
            lines.append(build_alert_c_init(item, f"expected.extra.items[{i}]"))
    lines.append(f"    {{ const uint8_t ru[] = {bytes_to_c_array(uper)}; check_c(\"{name}\", \"UPER\", ASN1X_UPER, &expected, ru, sizeof(ru)); }}")
    lines.append(f"    {{ const uint8_t ra[] = {bytes_to_c_array(aper)}; check_c(\"{name}\", \"APER\", ASN1X_APER, &expected, ra, sizeof(ra)); }}")
    lines.append("}")
    return "\n".join(lines)


def random_alert(rng: random.Random) -> dict:
    fl_len = rng.randint(1, 24)
    nf_len = rng.randint(0, 4)
    a = {
        "stationId": rng.randint(0, 65535), "active": rng.choice([True, False]), "stationType": rng.choice(ENUM_KEYS),
        "shortTag": rng.randbytes(2), "deviceId": rng.randbytes(4),
        "tag8": (rng.getrandbits(8), 8), "mask20": (rng.getrandbits(20), 20),
        "flags": (rng.getrandbits(fl_len), fl_len),
        "namedFlags": trim_named_bits(rng.getrandbits(nf_len) if nf_len else 0, nf_len),
        "label": "".join(rng.choices(string.ascii_letters + string.digits + "-_", k=rng.randint(1, 32))),
        "payload": rng.randbytes(rng.randint(1, 64)),
    }
    if rng.random() < 0.6: a["speed"] = rng.randint(-1000, 16383)
    if rng.random() < 0.6: a["extCount"] = rng.choice([rng.randint(0, 100), rng.randint(-1_000_000, 1_000_000)])
    if rng.random() < 0.6: a["note"] = rng.choice(UTF8_SAMPLES)
    return a


def random_message(rng: random.Random) -> dict:
    kind = rng.choice(["alert", "alert", "empty", "ping"])
    if kind == "alert": body = ("alert", random_alert(rng))
    elif kind == "empty": body = ("empty", 0)
    else: body = ("ping", rng.randint(0, 255))
    m = {"version": rng.randint(0, 7), "body": body}
    if rng.random() < 0.65: m["extra"] = [random_alert(rng) for _ in range(rng.randint(0, 3))]
    return m


def main() -> int:
    asn_src = FIXTURE.read_text(encoding="utf-8")
    gen_rs = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen", str(FIXTURE)], cwd=ROOT, text=True)
    gen_h = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen-c", str(FIXTURE)], cwd=ROOT, text=True)

    rng = random.Random(20261226)
    # NamedBitList values are pre-trimmed per X.691 §16.2 because pycrate preserves
    # explicit tuple bit lengths instead of stripping trailing zero bits.
    s1 = {"stationId": 0x1234, "active": True, "stationType": "passengerCar", "speed": -250, "extCount": 42, "shortTag": bytes([0xDE, 0xAD]), "deviceId": bytes([1, 2, 3, 4]), "tag8": (0b10110011, 8), "mask20": (0xABCDE, 20), "flags": (0b10101, 5), "namedFlags": trim_named_bits(0b1010, 4), "label": "V2X-OK", "note": "caf\u00e9\U0001f680", "payload": b"hello-v2x"}
    s2 = {"stationId": 65535, "active": False, "stationType": "bus", "shortTag": bytes([0, 0xFF]), "deviceId": bytes([0xCA, 0xFE, 0xBA, 0xBE]), "tag8": (0, 8), "mask20": (1, 20), "flags": (1, 1), "namedFlags": (0, 0), "label": "A", "payload": bytes([0xAA])}
    s3 = {"stationId": 1, "active": True, "stationType": "unknown", "speed": 16383, "extCount": 100000, "shortTag": bytes([0x12, 0x34]), "deviceId": bytes([0xFF, 0xEE, 0xDD, 0xCC]), "tag8": (0xFF, 8), "mask20": (0xFFFFF, 20), "flags": (0xFFFFFF, 24), "namedFlags": (0b1001, 4), "label": "X" * 32, "note": "\u043f\u0440\u0438\u0432\u0435\u0442", "payload": bytes(range(64))}
    s4 = {"stationId": 7, "active": False, "stationType": "pedestrian", "speed": -1000, "extCount": -5, "shortTag": bytes([0x55, 0x66]), "deviceId": bytes([0x77, 0x88, 0x99, 0]), "tag8": (0x55, 8), "mask20": (0x5A5A5, 20), "flags": (0x123, 12), "namedFlags": trim_named_bits(0b0100, 4), "label": "HI", "note": "ok", "payload": b"neg"}

    cases = [
        ("basic_alert_all_types", {"version": 3, "body": ("alert", s1), "extra": [s2]}),
        ("alert_minimal", {"version": 0, "body": ("alert", s2)}),
        ("alert_max_ext_and_unicode", {"version": 7, "body": ("alert", s3), "extra": []}),
        ("choice_empty_null", {"version": 5, "body": ("empty", 0)}),
        ("choice_ping_with_neg_ext", {"version": 1, "body": ("ping", 255), "extra": [s4, s1]}),
    ]
    for i in range(50):
        cases.append((f"fuzz_{i:02d}", random_message(rng)))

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

        nf_obj = py_mod.SampleITS.NamedFlags
        nf_obj.set_val((0b1010, 4))
        print(f"NOTE: pycrate NamedFlags((0b1010, 4)) -> {nf_obj.to_uper().hex().upper()} (asn1x trims per X.691 §16.2)")

        rust_checks, c_funcs, c_calls = [], [], []
        for idx, (name, msg) in enumerate(cases):
            msg_obj.set_val(msg)
            uper = msg_obj.to_uper()
            aper = msg_obj.to_aper()
            rust_msg = build_message_rust(msg)
            for rn, re, ref in [("UPER", "EncodingRule::Uper", uper), ("APER", "EncodingRule::Aper", aper)]:
                rust_checks.append(f"    check_vector(\"{name}\", \"{rn}\", {re}, &{rust_msg}, {bytes_to_rust_slice(ref)});")
            c_funcs.append(build_message_c_func(idx, name, msg, uper, aper))
            c_calls.append(f"    test_case_{idx}();")

        main_rs = (
            "mod generated;\nuse generated::*;\nuse asn1_codec_core::{BitReader, BitWriter, EncodingRule};\n"
            "fn hex(d: &[u8]) -> String { d.iter().map(|b| format!(\"{b:02X}\")).collect() }\n"
            "fn check_vector(name: &str, rn: &str, rule: EncodingRule, expected: &Message, ref_b: &[u8]) {\n"
            "    let mut r = BitReader::new(ref_b);\n"
            "    let dec = Message::decode(&mut r, rule).unwrap_or_else(|e| panic!(\"{name}/{rn}: decode err: {e}\"));\n"
            "    assert_eq!(&dec, expected, \"{name}/{rn}: value mismatch\");\n"
            "    let mut buf = [0u8; 4096]; let mut w = BitWriter::new(&mut buf);\n"
            "    expected.encode(&mut w, rule).unwrap_or_else(|e| panic!(\"{name}/{rn}: encode err: {e}\"));\n"
            "    let enc = w.finish().unwrap();\n"
            "    assert_eq!(enc, ref_b, \"{name}/{rn}: mismatch\\n  asn1x  : {}\\n  pycrate: {}\", hex(enc), hex(ref_b));\n"
            "}\nfn main() {\n" + "\n".join(rust_checks)
            + f"\n    println!(\"ALL {len(cases)*2} RUST VECTORS MATCHED PYCRATE BIT-FOR-BIT!\");\n}}\n"
        )
        harness = tmp_path / "harness"
        (harness / "src").mkdir(parents=True)
        (harness / "Cargo.toml").write_text(
            f'[package]\nname = "diff-harness"\nversion = "0.1.0"\nedition = "2021"\n'
            f'[dependencies]\nasn1-codec-core = {{ path = "{ROOT / "crates" / "asn1-codec-core"}" }}\n',
            encoding="utf-8",
        )
        (harness / "src" / "generated.rs").write_text(gen_rs, encoding="utf-8")
        (harness / "src" / "main.rs").write_text(main_rs, encoding="utf-8")
        subprocess.check_call(["cargo", "run", "--quiet"], cwd=harness)

        c_dir = tmp_path / "c_harness"
        c_dir.mkdir()
        shutil.copy2(C_RUNTIME, c_dir / "asn1x_per.h")
        (c_dir / "sample_its.h").write_text(gen_h, encoding="utf-8")
        c_main = (
            "#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n#include \"sample_its.h\"\n"
            "static void check_c(const char *name, const char *rn, asn1x_rule_t rule, const Message_t *expected, const uint8_t *ref, size_t ref_len) {\n"
            "    uint8_t out_buf[4096]; asn1x_bitwriter_t w; asn1x_bw_init(&w, out_buf, sizeof(out_buf));\n"
            "    asn1x_err_t err = Message_encode(expected, &w, rule);\n"
            "    if (err != ASN1X_OK) { fprintf(stderr, \"C %s/%s encode err=%d\\n\", name, rn, (int)err); exit(1); }\n"
            "    size_t enc_len = 0U; err = asn1x_bw_finish(&w, &enc_len);\n"
            "    if (err != ASN1X_OK || enc_len != ref_len || memcmp(out_buf, ref, ref_len) != 0) {\n"
            "        fprintf(stderr, \"C %s/%s byte mismatch (enc=%zu ref=%zu)\\n\", name, rn, enc_len, ref_len); exit(1); }\n"
            "    Message_t dec; memset(&dec, 0, sizeof(dec)); asn1x_bitreader_t r; asn1x_br_init(&r, ref, ref_len);\n"
            "    err = Message_decode(&dec, &r, rule);\n"
            "    if (err != ASN1X_OK) { fprintf(stderr, \"C %s/%s decode err=%d\\n\", name, rn, (int)err); exit(1); }\n"
            "    uint8_t reenc[4096]; asn1x_bw_init(&w, reenc, sizeof(reenc));\n"
            "    err = Message_encode(&dec, &w, rule); size_t re_len = 0U;\n"
            "    if (err != ASN1X_OK || asn1x_bw_finish(&w, &re_len) != ASN1X_OK || re_len != ref_len || memcmp(reenc, ref, ref_len) != 0) {\n"
            "        fprintf(stderr, \"C %s/%s roundtrip mismatch\\n\", name, rn); exit(1); }\n"
            "    if (strncmp(name, \"fuzz_\", 5) != 0) {\n"
            "        for (size_t cut = 0U; cut < ref_len; cut++) { Message_t t; memset(&t, 0, sizeof(t)); asn1x_br_init(&r, ref, cut); (void)Message_decode(&t, &r, rule); }\n"
            "        uint8_t mut[4096];\n"
            "        for (size_t bi = 0U; bi < ref_len; bi++) { memcpy(mut, ref, ref_len); mut[bi] ^= 0x5AU; Message_t t; memset(&t, 0, sizeof(t)); asn1x_br_init(&r, mut, ref_len); (void)Message_decode(&t, &r, rule); }\n"
            "    }\n}\n\n"
            + "\n\n".join(c_funcs) + "\n\nint main(void) {\n" + "\n".join(c_calls)
            + f"\n    puts(\"ALL {len(cases)*2} C99 VECTORS MATCHED PYCRATE BIT-FOR-BIT (ASan+UBSan clean)!\");\n    return 0;\n}}\n"
        )
        (c_dir / "test_c99.c").write_text(c_main, encoding="utf-8")
        subprocess.check_call(
            ["gcc", "-std=c99", "-Wall", "-Wextra", "-Werror", "-pedantic", "-fsanitize=address,undefined", "-O1", "test_c99.c", "-o", "test_c99"],
            cwd=c_dir,
        )
        subprocess.check_call(["./test_c99"], cwd=c_dir)
    return 0


if __name__ == "__main__":
    sys.exit(main())
