#!/usr/bin/env python3
"""Benchmark asn1x Rust (--release) and ISO C99 (-O2) vs pycrate on SampleITS."""

import argparse
import copy
import importlib.util
import pathlib
import shutil
import subprocess
import sys
import tempfile
import time

from pycrate_asn1c.asnproc import GLOBAL, PycrateGenerator, compile_text, generate_modules

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIXTURE = ROOT / "tests" / "fixtures" / "sample_its.asn"
C_PER_RT = ROOT / "runtime" / "c" / "asn1x_per.h"
C_OER_RT = ROOT / "runtime" / "c" / "asn1x_oer.h"

RUST_ENUM = {
    "unknown": "StationType::Unknown",
    "pedestrian": "StationType::Pedestrian",
    "passengerCar": "StationType::PassengerCar",
    "bus": "StationType::Bus",
}
C_PER_ENUM = {
    "unknown": "StationType_UNKNOWN",
    "pedestrian": "StationType_PEDESTRIAN",
    "passengerCar": "StationType_PASSENGER_CAR",
    "bus": "StationType_BUS",
}
C_OER_ENUM = {
    "unknown": "StationType_OER_UNKNOWN",
    "pedestrian": "StationType_OER_PEDESTRIAN",
    "passengerCar": "StationType_OER_PASSENGER_CAR",
    "bus": "StationType_OER_BUS",
}


def bytes_c(data: bytes) -> str:
    return "{" + ", ".join(f"0x{b:02X}U" for b in data) + "}" if data else "{0U}"


def bytes_rs_slice(data: bytes) -> str:
    return "&[" + ", ".join(f"0x{b:02X}" for b in data) + "]"


def bytes_rs_vec(data: bytes) -> str:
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
    return f"String::from_utf8({bytes_rs_vec(s.encode('utf-8'))}).unwrap()"


def build_alert_rust(a: dict) -> str:
    speed = f"Some(Speed({a['speed']}))" if "speed" in a else "None"
    ext = f"Some(ExtCounter({a['extCount']}))" if "extCount" in a else "None"
    note = f"Some(Note({rust_str(a['note'])}))" if "note" in a else "None"
    nf_v, nf_l = trim_named_bits(*a["namedFlags"])
    return (
        "VehicleAlert { "
        f"station_id: {a['stationId']}, active: {'true' if a['active'] else 'false'}, "
        f"station_type: {RUST_ENUM[a['stationType']]}, speed: {speed}, ext_count: {ext}, "
        f"short_tag: ShortTag({bytes_rs_vec(a['shortTag'])}), "
        f"device_id: DeviceId({bytes_rs_vec(a['deviceId'])}), "
        f"tag8: Tag8(({bytes_rs_vec(bitstr_to_bytes(*a['tag8']))}, {a['tag8'][1]})), "
        f"mask20: Mask20(({bytes_rs_vec(bitstr_to_bytes(*a['mask20']))}, {a['mask20'][1]})), "
        f"flags: Flags(({bytes_rs_vec(bitstr_to_bytes(*a['flags']))}, {a['flags'][1]})), "
        f"named_flags: NamedFlags(({bytes_rs_vec(bitstr_to_bytes(nf_v, nf_l))}, {nf_l})), "
        f"label: Label({rust_str(a['label'])}), note: {note}, "
        f"payload: Payload({bytes_rs_vec(a['payload'])}), }}"
    )


def build_message_rust(m: dict) -> str:
    alt_val = m["body"][1]
    extra = f"Some(AlertList(vec![{', '.join(build_alert_rust(x) for x in m['extra'])}]))"
    return f"Message {{ version: {m['version']}, body: AlertChoice::Alert({build_alert_rust(alt_val)}), extra: {extra} }}"


def c_copy(var: str, field: str, data: bytes, len_field: str = "len", len_val: int | None = None) -> str:
    lval = len(data) if len_val is None else len_val
    if not data:
        return f"    ({var}).{field}.{len_field} = {lval}U;"
    return f"    {{ const uint8_t tb[] = {bytes_c(data)}; memcpy(({var}).{field}.data, tb, {len(data)}U); ({var}).{field}.{len_field} = {lval}U; }}"


def build_alert_c(a: dict, var: str, oer: bool) -> str:
    enum_map = C_OER_ENUM if oer else C_PER_ENUM
    enum_assign = f"({var}).station_type = {enum_map[a['stationType']]};" if oer else f"({var}).station_type.tag = {enum_map[a['stationType']]};"
    lines = [
        f"    memset(&({var}), 0, sizeof({var}));",
        f"    ({var}).station_id = (int64_t){a['stationId']};",
        f"    ({var}).active = {'true' if a['active'] else 'false'};",
        f"    {enum_assign}",
    ]
    if "speed" in a:
        lines.append(f"    ({var}).has_speed = true; ({var}).speed = (int64_t){a['speed']};")
    if "extCount" in a:
        lines.append(f"    ({var}).has_ext_count = true; ({var}).ext_count = (int64_t){a['extCount']};")
    lines.append(c_copy(var, "short_tag", a["shortTag"]))
    lines.append(c_copy(var, "device_id", a["deviceId"]))
    lines.append(c_copy(var, "tag8", bitstr_to_bytes(*a["tag8"]), "bit_len", a["tag8"][1]))
    lines.append(c_copy(var, "mask20", bitstr_to_bytes(*a["mask20"]), "bit_len", a["mask20"][1]))
    lines.append(c_copy(var, "flags", bitstr_to_bytes(*a["flags"]), "bit_len", a["flags"][1]))
    nf_v, nf_l = trim_named_bits(*a["namedFlags"])
    lines.append(c_copy(var, "named_flags", bitstr_to_bytes(nf_v, nf_l), "bit_len", nf_l))
    lines.append(c_copy(var, "label", a["label"].encode("ascii")))
    if "note" in a:
        lines.append(f"    ({var}).has_note = true;")
        lines.append(c_copy(var, "note", a["note"].encode("utf-8")))
    lines.append(c_copy(var, "payload", a["payload"]))
    return "\n".join(lines)


def text_size_bytes(obj_path: pathlib.Path) -> int | None:
    if not shutil.which("size"):
        return None
    out = subprocess.check_output(["size", str(obj_path)], text=True)
    lines = [ln.strip() for ln in out.splitlines() if ln.strip()]
    if len(lines) < 2:
        return None
    return int(lines[1].split()[0])


def parse_csv_rows(stdout: str) -> list[dict]:
    rows = []
    for ln in stdout.splitlines():
        ln = ln.strip()
        if not ln:
            continue
        rule, impl, enc_ns, dec_ns, wire_len, struct_sz = ln.split(",")
        rows.append({
            "rule": rule,
            "impl": impl,
            "enc_ns": float(enc_ns),
            "dec_ns": float(dec_ns),
            "wire_len": int(wire_len),
            "struct_sz": int(struct_sz),
        })
    return rows


def fmt_ns(ns: float | None) -> str:
    return f"{ns:.1f}" if ns is not None else "N/A"


def fmt_ops(ns: float | None) -> str:
    if ns is None:
        return "N/A"
    return f"{1e9 / ns:,.0f}" if ns > 0 else "inf"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--iters", type=int, default=100_000)
    ap.add_argument("--py-iters", type=int, default=5_000)
    args = ap.parse_args()
    iters = max(100, args.iters)
    py_iters = max(50, args.py_iters)
    warmup = max(10, iters // 10)

    asn_src = FIXTURE.read_text(encoding="utf-8")
    gen_rs_per = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen", str(FIXTURE)], cwd=ROOT, text=True)
    gen_h_per = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen-c", str(FIXTURE)], cwd=ROOT, text=True)
    gen_rs_oer = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen-oer", str(FIXTURE)], cwd=ROOT, text=True)
    gen_h_oer = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen-c-oer", str(FIXTURE)], cwd=ROOT, text=True)

    note_bytes = bytes([0x63, 0x61, 0x66, 0xC3, 0xA9, 0xF0, 0x9F, 0x9A, 0x80])
    s1 = {
        "stationId": 0x1234, "active": True, "stationType": "passengerCar", "speed": -250,
        "extCount": 42, "shortTag": bytes([0xDE, 0xAD]), "deviceId": bytes([1, 2, 3, 4]),
        "tag8": (0b10110011, 8), "mask20": (0xABCDE, 20), "flags": (0b10101, 5),
        "namedFlags": trim_named_bits(0b1010, 4), "label": "V2X-OK",
        "note": note_bytes.decode("utf-8"), "payload": b"hello-v2x",
    }
    # Use non-empty NamedBitList (0b1, 1) to avoid pycrate from_coer crash on get_uint(0).
    s2 = {
        "stationId": 65535, "active": False, "stationType": "bus",
        "shortTag": bytes([0, 0xFF]), "deviceId": bytes([0xCA, 0xFE, 0xBA, 0xBE]),
        "tag8": (0, 8), "mask20": (1, 20), "flags": (1, 1), "namedFlags": (0b1, 1),
        "label": "A", "payload": bytes([0xAA]),
    }
    msg = {"version": 3, "body": ("alert", s1), "extra": [s2]}

    rows: list[dict] = []
    notes: list[str] = []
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

        refs = {}
        for rule, enc_fn, dec_fn in [
            ("UPER", "to_uper", "from_uper"),
            ("APER", "to_aper", "from_aper"),
            ("COER", "to_coer", "from_coer"),
        ]:
            msg_obj.set_val(copy.deepcopy(msg))
            ref_bytes = getattr(msg_obj, enc_fn)()
            refs[rule] = ref_bytes
            for _ in range(max(10, py_iters // 10)):
                _ = getattr(msg_obj, enc_fn)()
            t0 = time.perf_counter_ns()
            last_enc = b""
            for _ in range(py_iters):
                last_enc = getattr(msg_obj, enc_fn)()
            enc_ns = (time.perf_counter_ns() - t0) / py_iters
            assert last_enc == ref_bytes, f"pycrate {rule} encode changed output"
            dec_ns: float | None = None
            try:
                for _ in range(max(10, py_iters // 10)):
                    getattr(msg_obj, dec_fn)(ref_bytes)
                t0 = time.perf_counter_ns()
                for _ in range(py_iters):
                    getattr(msg_obj, dec_fn)(ref_bytes)
                dec_ns = (time.perf_counter_ns() - t0) / py_iters
            except Exception as exc:
                notes.append(f"pycrate {rule} decode failed ({type(exc).__name__}: {exc})")
            rows.append({
                "rule": rule, "impl": "pycrate (Python)", "enc_ns": enc_ns,
                "dec_ns": dec_ns, "wire_len": len(ref_bytes), "struct_sz": 0,
            })

        rust_msg = build_message_rust(msg)
        rust_per_dir = tmp_path / "rust_per"
        (rust_per_dir / "src").mkdir(parents=True)
        (rust_per_dir / "Cargo.toml").write_text(
            '[package]\nname = "bench-per"\nversion = "0.1.0"\nedition = "2021"\n'
            f'[dependencies]\nasn1-codec-core = {{ path = "{ROOT / "crates" / "asn1-codec-core"}" }}\n',
            encoding="utf-8",
        )
        (rust_per_dir / "src" / "generated.rs").write_text(gen_rs_per, encoding="utf-8")
        (rust_per_dir / "src" / "main.rs").write_text(
            "mod generated;\nuse generated::*;\n"
            "use asn1_codec_core::{BitReader, BitWriter, EncodingRule};\n"
            "use std::hint::black_box;\nuse std::time::Instant;\n"
            f"const ITERS: usize = {iters};\nconst WARMUP: usize = {warmup};\n"
            "fn bench_rule(rn: &str, rule: EncodingRule, msg: &Message, ref_b: &[u8]) {\n"
            "    let mut buf = [0u8; 4096];\n"
            "    { let mut w = BitWriter::new(&mut buf); msg.encode(&mut w, rule).unwrap(); assert_eq!(w.finish().unwrap(), ref_b); }\n"
            "    { let mut r = BitReader::new(ref_b); assert_eq!(&Message::decode(&mut r, rule).unwrap(), msg); }\n"
            "    for _ in 0..WARMUP { let mut w = BitWriter::new(&mut buf); black_box(msg).encode(&mut w, rule).unwrap(); black_box(w.finish().unwrap()); }\n"
            "    let t0 = Instant::now();\n"
            "    for _ in 0..ITERS { let mut w = BitWriter::new(&mut buf); black_box(msg).encode(&mut w, rule).unwrap(); black_box(w.finish().unwrap()); }\n"
            "    let enc_ns = t0.elapsed().as_nanos() as f64 / ITERS as f64;\n"
            "    for _ in 0..WARMUP { let mut r = BitReader::new(black_box(ref_b)); black_box(Message::decode(&mut r, rule).unwrap()); }\n"
            "    let t1 = Instant::now();\n"
            "    for _ in 0..ITERS { let mut r = BitReader::new(black_box(ref_b)); black_box(Message::decode(&mut r, rule).unwrap()); }\n"
            "    let dec_ns = t1.elapsed().as_nanos() as f64 / ITERS as f64;\n"
            "    println!(\"{rn},asn1x Rust,{enc_ns:.2},{dec_ns:.2},{},{}\", ref_b.len(), std::mem::size_of::<Message>());\n"
            "}\nfn main() {\n"
            f"    let msg = {rust_msg};\n"
            f"    bench_rule(\"UPER\", EncodingRule::Uper, &msg, {bytes_rs_slice(refs['UPER'])});\n"
            f"    bench_rule(\"APER\", EncodingRule::Aper, &msg, {bytes_rs_slice(refs['APER'])});\n"
            "}\n",
            encoding="utf-8",
        )
        out_rp = subprocess.check_output(["cargo", "run", "--release", "--quiet"], cwd=rust_per_dir, text=True)
        rows.extend(parse_csv_rows(out_rp))

        rust_oer_dir = tmp_path / "rust_oer"
        (rust_oer_dir / "src").mkdir(parents=True)
        (rust_oer_dir / "Cargo.toml").write_text(
            '[package]\nname = "bench-oer"\nversion = "0.1.0"\nedition = "2021"\n'
            f'[dependencies]\nasn1-oer = {{ path = "{ROOT / "crates" / "asn1-oer"}" }}\n',
            encoding="utf-8",
        )
        (rust_oer_dir / "src" / "generated.rs").write_text(gen_rs_oer, encoding="utf-8")
        (rust_oer_dir / "src" / "main.rs").write_text(
            "mod generated;\nuse generated::*;\n"
            "use asn1_oer::{OerReader, OerWriter};\n"
            "use std::hint::black_box;\nuse std::time::Instant;\n"
            f"const ITERS: usize = {iters};\nconst WARMUP: usize = {warmup};\n"
            "fn main() {\n"
            f"    let msg = {rust_msg};\n"
            f"    let ref_b: &[u8] = {bytes_rs_slice(refs['COER'])};\n"
            "    let mut buf = [0u8; 4096];\n"
            "    { let mut w = OerWriter::new(&mut buf); msg.encode_oer(&mut w).unwrap(); assert_eq!(w.finish(), ref_b); }\n"
            "    { let mut r = OerReader::new(ref_b); assert_eq!(&Message::decode_oer(&mut r).unwrap(), &msg); }\n"
            "    for _ in 0..WARMUP { let mut w = OerWriter::new(&mut buf); black_box(&msg).encode_oer(&mut w).unwrap(); black_box(w.finish()); }\n"
            "    let t0 = Instant::now();\n"
            "    for _ in 0..ITERS { let mut w = OerWriter::new(&mut buf); black_box(&msg).encode_oer(&mut w).unwrap(); black_box(w.finish()); }\n"
            "    let enc_ns = t0.elapsed().as_nanos() as f64 / ITERS as f64;\n"
            "    for _ in 0..WARMUP { let mut r = OerReader::new(black_box(ref_b)); black_box(Message::decode_oer(&mut r).unwrap()); }\n"
            "    let t1 = Instant::now();\n"
            "    for _ in 0..ITERS { let mut r = OerReader::new(black_box(ref_b)); black_box(Message::decode_oer(&mut r).unwrap()); }\n"
            "    let dec_ns = t1.elapsed().as_nanos() as f64 / ITERS as f64;\n"
            "    println!(\"COER,asn1x Rust,{enc_ns:.2},{dec_ns:.2},{},{}\", ref_b.len(), std::mem::size_of::<Message>());\n"
            "}\n",
            encoding="utf-8",
        )
        out_ro = subprocess.check_output(["cargo", "run", "--release", "--quiet"], cwd=rust_oer_dir, text=True)
        rows.extend(parse_csv_rows(out_ro))

        c_dir = tmp_path / "c_bench"
        c_dir.mkdir()
        shutil.copy2(C_PER_RT, c_dir / "asn1x_per.h")
        shutil.copy2(C_OER_RT, c_dir / "asn1x_oer.h")
        (c_dir / "sample_its.h").write_text(gen_h_per, encoding="utf-8")
        (c_dir / "sample_its_oer.h").write_text(gen_h_oer, encoding="utf-8")

        c_init_per = (
            "    Message_t msg; memset(&msg, 0, sizeof(msg)); msg.version = 3; msg.body.tag = AlertChoice_ALERT;\n"
            + build_alert_c(s1, "msg.body.u.alert", False) + "\n"
            + "    msg.has_extra = true; msg.extra.len = 1U;\n"
            + build_alert_c(s2, "msg.extra.items[0]", False)
        )
        c_per_src = (
            "#define _POSIX_C_SOURCE 200809L\n"
            "#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n#include <time.h>\n"
            "#include \"sample_its.h\"\n"
            "static unsigned long long now_ns(void) { struct timespec ts; clock_gettime(CLOCK_MONOTONIC, &ts); return (unsigned long long)ts.tv_sec * 1000000000ULL + (unsigned long long)ts.tv_nsec; }\n"
            "static void bench_rule(const char *rn, asn1x_rule_t rule, const Message_t *msg, const uint8_t *ref, size_t ref_len, size_t iters) {\n"
            "    uint8_t out_buf[4096]; asn1x_bitwriter_t w; size_t enc_len = 0U; volatile size_t sink = 0U;\n"
            "    asn1x_bw_init(&w, out_buf, sizeof(out_buf));\n"
            "    if (Message_encode(msg, &w, rule) != ASN1X_OK || asn1x_bw_finish(&w, &enc_len) != ASN1X_OK || enc_len != ref_len || memcmp(out_buf, ref, ref_len) != 0) { fputs(\"C PER mismatch\", stderr); fputc(10, stderr); exit(1); }\n"
            "    Message_t dec; memset(&dec, 0, sizeof(dec)); asn1x_bitreader_t r; asn1x_br_init(&r, ref, ref_len);\n"
            "    if (Message_decode(&dec, &r, rule) != ASN1X_OK) { fputs(\"C PER decode fail\", stderr); fputc(10, stderr); exit(1); }\n"
            "    size_t wu = iters / 10U; if (wu == 0U) { wu = 1U; }\n"
            "    for (size_t i = 0U; i < wu; i++) { asn1x_bw_init(&w, out_buf, sizeof(out_buf)); (void)Message_encode(msg, &w, rule); (void)asn1x_bw_finish(&w, &enc_len); sink += enc_len; }\n"
            "    unsigned long long t0 = now_ns();\n"
            "    for (size_t i = 0U; i < iters; i++) { asn1x_bw_init(&w, out_buf, sizeof(out_buf)); (void)Message_encode(msg, &w, rule); (void)asn1x_bw_finish(&w, &enc_len); sink += out_buf[0] + enc_len; }\n"
            "    unsigned long long enc_dt = now_ns() - t0;\n"
            "    for (size_t i = 0U; i < wu; i++) { memset(&dec, 0, sizeof(dec)); asn1x_br_init(&r, ref, ref_len); (void)Message_decode(&dec, &r, rule); sink += (size_t)dec.version; }\n"
            "    unsigned long long t1 = now_ns();\n"
            "    for (size_t i = 0U; i < iters; i++) { memset(&dec, 0, sizeof(dec)); asn1x_br_init(&r, ref, ref_len); (void)Message_decode(&dec, &r, rule); sink += (size_t)dec.version; }\n"
            "    unsigned long long dec_dt = now_ns() - t1;\n"
            "    if (sink == 0xDEADBEEFUL) { puts(\"x\"); }\n"
            "    printf(\"%s,asn1x C99,%.2f,%.2f,%zu,%zu\", rn, (double)enc_dt / (double)iters, (double)dec_dt / (double)iters, ref_len, sizeof(Message_t)); putchar(10);\n"
            "}\nint main(void) {\n" + c_init_per + "\n"
            f"    {{ const uint8_t ru[] = {bytes_c(refs['UPER'])}; bench_rule(\"UPER\", ASN1X_UPER, &msg, ru, sizeof(ru), {iters}U); }}\n"
            f"    {{ const uint8_t ra[] = {bytes_c(refs['APER'])}; bench_rule(\"APER\", ASN1X_APER, &msg, ra, sizeof(ra), {iters}U); }}\n"
            "    return 0;\n}\n"
        )
        (c_dir / "bench_per.c").write_text(c_per_src, encoding="utf-8")
        subprocess.check_call(["gcc", "-std=c99", "-Wall", "-Wextra", "-Werror", "-pedantic", "-O2", "bench_per.c", "-o", "bench_per"], cwd=c_dir)
        out_cp = subprocess.check_output(["./bench_per"], cwd=c_dir, text=True)
        rows.extend(parse_csv_rows(out_cp))

        c_init_oer = (
            "    Message_oer_t msg; memset(&msg, 0, sizeof(msg)); msg.version = 3; msg.body.tag = AlertChoice_OER_ALERT;\n"
            + build_alert_c(s1, "msg.body.u.alert", True) + "\n"
            + "    msg.has_extra = true; msg.extra.len = 1U;\n"
            + build_alert_c(s2, "msg.extra.items[0]", True)
        )
        c_oer_src = (
            "#define _POSIX_C_SOURCE 200809L\n"
            "#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n#include <time.h>\n"
            "#include \"sample_its_oer.h\"\n"
            "static unsigned long long now_ns(void) { struct timespec ts; clock_gettime(CLOCK_MONOTONIC, &ts); return (unsigned long long)ts.tv_sec * 1000000000ULL + (unsigned long long)ts.tv_nsec; }\n"
            "int main(void) {\n" + c_init_oer + "\n"
            f"    const uint8_t ref[] = {bytes_c(refs['COER'])}; const size_t ref_len = sizeof(ref); const size_t iters = {iters}U;\n"
            "    uint8_t out_buf[4096]; asn1x_oer_writer_t w; volatile size_t sink = 0U;\n"
            "    asn1x_ow_init(&w, out_buf, sizeof(out_buf));\n"
            "    if (Message_oer_encode(&msg, &w) != ASN1X_OER_OK || w.pos != ref_len || memcmp(out_buf, ref, ref_len) != 0) { fputs(\"C COER mismatch\", stderr); fputc(10, stderr); exit(1); }\n"
            "    Message_oer_t dec; memset(&dec, 0, sizeof(dec)); asn1x_oer_reader_t r; asn1x_or_init(&r, ref, ref_len);\n"
            "    if (Message_oer_decode(&dec, &r) != ASN1X_OER_OK) { fputs(\"C COER decode fail\", stderr); fputc(10, stderr); exit(1); }\n"
            "    size_t wu = iters / 10U; if (wu == 0U) { wu = 1U; }\n"
            "    for (size_t i = 0U; i < wu; i++) { asn1x_ow_init(&w, out_buf, sizeof(out_buf)); (void)Message_oer_encode(&msg, &w); sink += w.pos; }\n"
            "    unsigned long long t0 = now_ns();\n"
            "    for (size_t i = 0U; i < iters; i++) { asn1x_ow_init(&w, out_buf, sizeof(out_buf)); (void)Message_oer_encode(&msg, &w); sink += out_buf[0] + w.pos; }\n"
            "    unsigned long long enc_dt = now_ns() - t0;\n"
            "    for (size_t i = 0U; i < wu; i++) { memset(&dec, 0, sizeof(dec)); asn1x_or_init(&r, ref, ref_len); (void)Message_oer_decode(&dec, &r); sink += (size_t)dec.version; }\n"
            "    unsigned long long t1 = now_ns();\n"
            "    for (size_t i = 0U; i < iters; i++) { memset(&dec, 0, sizeof(dec)); asn1x_or_init(&r, ref, ref_len); (void)Message_oer_decode(&dec, &r); sink += (size_t)dec.version; }\n"
            "    unsigned long long dec_dt = now_ns() - t1;\n"
            "    if (sink == 0xDEADBEEFUL) { puts(\"x\"); }\n"
            "    printf(\"COER,asn1x C99,%.2f,%.2f,%zu,%zu\", (double)enc_dt / (double)iters, (double)dec_dt / (double)iters, ref_len, sizeof(Message_oer_t)); putchar(10);\n"
            "    return 0;\n}\n"
        )
        (c_dir / "bench_oer.c").write_text(c_oer_src, encoding="utf-8")
        subprocess.check_call(["gcc", "-std=c99", "-Wall", "-Wextra", "-Werror", "-pedantic", "-O2", "bench_oer.c", "-o", "bench_oer"], cwd=c_dir)
        out_co = subprocess.check_output(["./bench_oer"], cwd=c_dir, text=True)
        rows.extend(parse_csv_rows(out_co))

        (c_dir / "obj_per.c").write_text(
            "#include \"sample_its.h\"\n"
            "asn1x_err_t obj_enc(const Message_t *m, uint8_t *b, size_t n, asn1x_rule_t rule, size_t *out) { asn1x_bitwriter_t w; asn1x_bw_init(&w, b, n); asn1x_err_t e = Message_encode(m, &w, rule); if (e != ASN1X_OK) { return e; } return asn1x_bw_finish(&w, out); }\n"
            "asn1x_err_t obj_dec(Message_t *m, const uint8_t *b, size_t n, asn1x_rule_t rule) { asn1x_bitreader_t r; asn1x_br_init(&r, b, n); return Message_decode(m, &r, rule); }\n",
            encoding="utf-8",
        )
        (c_dir / "obj_oer.c").write_text(
            "#include \"sample_its_oer.h\"\n"
            "asn1x_oer_err_t obj_enc(const Message_oer_t *m, uint8_t *b, size_t n, size_t *out) { asn1x_oer_writer_t w; asn1x_ow_init(&w, b, n); asn1x_oer_err_t e = Message_oer_encode(m, &w); *out = w.pos; return e; }\n"
            "asn1x_oer_err_t obj_dec(Message_oer_t *m, const uint8_t *b, size_t n) { asn1x_oer_reader_t r; asn1x_or_init(&r, b, n); return Message_oer_decode(m, &r); }\n",
            encoding="utf-8",
        )
        subprocess.check_call(["gcc", "-std=c99", "-Wall", "-Wextra", "-Werror", "-pedantic", "-Os", "-c", "obj_per.c", "-o", "obj_per.o"], cwd=c_dir)
        subprocess.check_call(["gcc", "-std=c99", "-Wall", "-Wextra", "-Werror", "-pedantic", "-Os", "-c", "obj_oer.c", "-o", "obj_oer.o"], cwd=c_dir)
        per_text = text_size_bytes(c_dir / "obj_per.o")
        oer_text = text_size_bytes(c_dir / "obj_oer.o")
        py_mod_sz = py_mod_path.stat().st_size

    print(f"### SampleITS Benchmark (native iters={iters:,}, pycrate iters={py_iters:,})")
    print("| Rule | Implementation | Encode (ns/op) | Encode (ops/s) | Decode (ns/op) | Decode (ops/s) | Wire (B) | Struct (B) |")
    print("|---|---|---:|---:|---:|---:|---:|---:|")
    order = {"UPER": 0, "APER": 1, "COER": 2}
    impl_order = {"asn1x C99": 0, "asn1x Rust": 1, "pycrate (Python)": 2}
    for r in sorted(rows, key=lambda x: (order[x["rule"]], impl_order[x["impl"]])):
        ssz = str(r["struct_sz"]) if r["struct_sz"] else "-"
        print(f"| {r['rule']} | {r['impl']} | {fmt_ns(r['enc_ns'])} | {fmt_ops(r['enc_ns'])} | {fmt_ns(r['dec_ns'])} | {fmt_ops(r['dec_ns'])} | {r['wire_len']} | {ssz} |")
    print()
    print("### Code Size Footprint")
    print(f"- `runtime/c/asn1x_per.h`: {C_PER_RT.stat().st_size:,} B")
    print(f"- `runtime/c/asn1x_oer.h`: {C_OER_RT.stat().st_size:,} B")
    print(f"- Generated `sample_its.h` (C99 PER): {len(gen_h_per.encode('utf-8')):,} B")
    print(f"- Generated `sample_its_oer.h` (C99 COER): {len(gen_h_oer.encode('utf-8')):,} B")
    print(f"- Generated `generated.rs` (Rust PER): {len(gen_rs_per.encode('utf-8')):,} B")
    print(f"- Generated `generated.rs` (Rust COER): {len(gen_rs_oer.encode('utf-8')):,} B")
    print(f"- Generated `sample_its_pycrate.py`: {py_mod_sz:,} B")
    if per_text is not None:
        print(f"- C99 PER codec `.text` (`gcc -std=c99 -Os -c`): {per_text:,} B")
    if oer_text is not None:
        print(f"- C99 COER codec `.text` (`gcc -std=c99 -Os -c`): {oer_text:,} B")
    for note in notes:
        print(f"NOTE: {note}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
