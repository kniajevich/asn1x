#!/usr/bin/env python3
"""Differential test: compare asn1x generated Rust UPER/APER codecs against pycrate."""

import importlib.util
import pathlib
import subprocess
import sys
import tempfile

from pycrate_asn1c.asnproc import GLOBAL, PycrateGenerator, compile_text, generate_modules

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIXTURE = ROOT / "tests" / "fixtures" / "sample_its.asn"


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


def main() -> int:
    asn_src = FIXTURE.read_text(encoding="utf-8")

    gen_rs = subprocess.check_output(
        ["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen", str(FIXTURE)],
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

        checks = []
        for name, msg in cases:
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
                checks.append(
                    f"    check_vector(\"{name}\", \"{rule_name}\", {rule_expr}, &{rust_msg}, {bytes_to_rust_slice(ref)});"
                )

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
            "    println!(\"OK  {name}/{rule_name} ({} bytes bit-exact)\", encoded.len());\n"
            "}\n\n"
            "fn main() {\n"
            + "\n".join(checks)
            + "\n    println!(\"ALL 10 DIFFERENTIAL VECTORS MATCHED PYCRATE BIT-FOR-BIT!\");\n"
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

    return 0


if __name__ == "__main__":
    sys.exit(main())
