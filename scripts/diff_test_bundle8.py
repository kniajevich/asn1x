#!/usr/bin/env python3
"""Differential test: DEFAULT values, Visible/PrintableString, and CHOICE extensions vs pycrate."""

import importlib.util
import pathlib
import shutil
import subprocess
import sys
import tempfile

from pycrate_asn1c.asnproc import GLOBAL, PycrateGenerator, compile_text, generate_modules

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIXTURE = ROOT / "tests" / "fixtures" / "bundle8.asn"
C_PER = ROOT / "runtime" / "c" / "asn1x_per.h"
C_OER = ROOT / "runtime" / "c" / "asn1x_oer.h"

# Strict ITU-T X.696 (02/2021) §§8.6.2, 15, 20.2, 30:
# NULL encodes to 0 octets; COER open type has no 1-octet padding rule (unlike X.691 PER).
X696_COER_PICK = {
    "ext_d": bytes.fromhex("8300"),
}


def c_arr(d: bytes) -> str:
    return "{" + ", ".join(f"0x{b:02X}U" for b in d) + "}"


def rs_slice(d: bytes) -> str:
    return "&[" + ", ".join(f"0x{b:02X}" for b in d) + "]"


def rs_msg(m: dict) -> str:
    mode = "Mode::Low" if m["mode"] == "low" else "Mode::High"
    flag = "true" if m["flag"] else "false"
    return (
        f"Msg {{ flag: {flag}, count: {m['count']}, mode: {mode}, "
        f"label: \"{m['label']}\".to_owned(), code: \"{m['code']}\".to_owned(), "
        f"note: \"{m['note']}\".to_owned() }}"
    )


def rs_pick(p: tuple) -> str:
    k, v = p
    if k == "a":
        return f"Pick::A({v})"
    if k == "b":
        return f"Pick::B({'true' if v else 'false'})"
    if k == "c":
        return f"Pick::C(\"{v}\".to_owned())"
    if k == "d":
        return "Pick::D"
    raise ValueError(k)


def c_init_msg(m: dict, is_oer: bool) -> str:
    t = "Msg_oer_t" if is_oer else "Msg_t"
    if is_oer:
        mode = "Mode_OER_LOW" if m["mode"] == "low" else "Mode_OER_HIGH"
    else:
        mode = "Mode_LOW" if m["mode"] == "low" else "Mode_HIGH"
    flag = "true" if m["flag"] else "false"
    lb = m["label"].encode("ascii")
    cb = m["code"].encode("ascii")
    nb = m["note"].encode("utf-8")
    return "\n".join([
        f"    {t} e; memset(&e, 0, sizeof(e));",
        f"    e.flag = {flag}; e.count = {m['count']}; e.mode = {mode};",
        f"    memcpy(e.label.data, \"{m['label']}\", {len(lb)}U); e.label.len = {len(lb)}U;",
        f"    memcpy(e.code.data, \"{m['code']}\", {len(cb)}U); e.code.len = {len(cb)}U;",
        f"    memcpy(e.note.data, \"{m['note']}\", {len(nb)}U); e.note.len = {len(nb)}U;",
    ])


def c_init_pick(p: tuple, is_oer: bool) -> str:
    k, v = p
    t = "Pick_oer_t" if is_oer else "Pick_t"
    pfx = "Pick_OER" if is_oer else "Pick"
    lines = [f"    {t} p; memset(&p, 0, sizeof(p));"]
    if k == "a":
        lines.append(f"    p.tag = {pfx}_A; p.u.a = {v};")
    elif k == "b":
        lines.append(f"    p.tag = {pfx}_B; p.u.b = {'true' if v else 'false'};")
    elif k == "c":
        cb = v.encode("ascii")
        lines.append(f"    p.tag = {pfx}_C; memcpy(p.u.c.data, \"{v}\", {len(cb)}U); p.u.c.len = {len(cb)}U;")
    elif k == "d":
        lines.append(f"    p.tag = {pfx}_D;")
    return "\n".join(lines)


def main() -> int:
    asn_src = FIXTURE.read_text(encoding="utf-8")
    gen_per_rs = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen", str(FIXTURE)], cwd=ROOT, text=True)
    gen_oer_rs = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen-oer", str(FIXTURE)], cwd=ROOT, text=True)
    gen_per_h = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen-c", str(FIXTURE)], cwd=ROOT, text=True)
    gen_oer_h = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen-c-oer", str(FIXTURE)], cwd=ROOT, text=True)

    msg_cases = [
        ("all_default", {"flag": True, "count": 42, "mode": "low", "label": "ok", "code": "ABC", "note": "hi"}),
        ("num_enum_override", {"flag": False, "count": 7, "mode": "high", "label": "ok", "code": "ABC", "note": "hi"}),
        ("str_override", {"flag": True, "count": 42, "mode": "low", "label": "V2X-MSG", "code": "A1/B:2", "note": "hello"}),
        ("all_override", {"flag": False, "count": 255, "mode": "high", "label": "asn1x!", "code": "Z-9?", "note": "ok!"}),
    ]
    pick_cases = [
        ("root_a", ("a", 42)),
        ("ext_b", ("b", True)),
        ("ext_c", ("c", "V2X")),
        ("ext_d", ("d", 0)),
    ]

    with tempfile.TemporaryDirectory() as tmp:
        tp = pathlib.Path(tmp)
        py_mod_path = tp / "bundle8_pycrate.py"
        GLOBAL.clear()
        compile_text(text=asn_src)
        generate_modules(PycrateGenerator, str(py_mod_path))
        spec = importlib.util.spec_from_file_location("bundle8_pycrate", py_mod_path)
        py_mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(py_mod)
        msg_obj = py_mod.Bundle8Demo.Msg
        pick_obj = py_mod.Bundle8Demo.Pick

        per_rs_checks, oer_rs_checks, c_funcs, c_calls = [], [], [], []
        for i, (name, m) in enumerate(msg_cases):
            msg_obj.set_val(dict(m))
            u = msg_obj.to_uper()
            msg_obj.set_val(dict(m))
            a = msg_obj.to_aper()
            msg_obj.set_val(dict(m))
            o = msg_obj.to_coer()
            print(f"[Msg/{name}] UPER={u.hex().upper()} APER={a.hex().upper()} COER={o.hex().upper()}")
            per_rs_checks.append(f"    chk_msg(\"{name}\", \"UPER\", EncodingRule::Uper, &{rs_msg(m)}, {rs_slice(u)});")
            per_rs_checks.append(f"    chk_msg(\"{name}\", \"APER\", EncodingRule::Aper, &{rs_msg(m)}, {rs_slice(a)});")
            oer_rs_checks.append(f"    chk_msg(\"{name}\", &{rs_msg(m)}, {rs_slice(o)});")
            c_funcs.append(
                f"static void tm_{i}(void) {{\n"
                f"{c_init_msg(m, False)}\n"
                f"    {{ const uint8_t ru[] = {c_arr(u)}; chk_msg_per(\"{name}\", \"UPER\", ASN1X_UPER, &e, ru, sizeof(ru)); }}\n"
                f"    {{ const uint8_t ra[] = {c_arr(a)}; chk_msg_per(\"{name}\", \"APER\", ASN1X_APER, &e, ra, sizeof(ra)); }}\n"
                f"    {{ {c_init_msg(m, True).replace('    ', '')}\n"
                f"       const uint8_t ro[] = {c_arr(o)}; chk_msg_oer(\"{name}\", &e, ro, sizeof(ro)); }}\n}}"
            )
            c_calls.append(f"    tm_{i}();")

        for i, (name, p) in enumerate(pick_cases):
            pick_obj.set_val(p)
            u, a, o_pyc = pick_obj.to_uper(), pick_obj.to_aper(), pick_obj.to_coer()
            o_std = X696_COER_PICK.get(name, o_pyc)
            if o_std != o_pyc:
                print(f"[Pick/{name}] UPER={u.hex().upper()} APER={a.hex().upper()} COER_X696={o_std.hex().upper()} COER_PYC={o_pyc.hex().upper()}")
                try:
                    pick_obj.from_coer(o_std)
                    print(f"pycrate from_coer(X.696 {o_std.hex().upper()}) OK:", pick_obj.get_val())
                except Exception as exc:
                    print(f"pycrate from_coer(X.696 {o_std.hex().upper()}) ERR:", repr(exc))
            else:
                print(f"[Pick/{name}] UPER={u.hex().upper()} APER={a.hex().upper()} COER={o_std.hex().upper()}")
            per_rs_checks.append(f"    chk_pick(\"{name}\", \"UPER\", EncodingRule::Uper, &{rs_pick(p)}, {rs_slice(u)});")
            per_rs_checks.append(f"    chk_pick(\"{name}\", \"APER\", EncodingRule::Aper, &{rs_pick(p)}, {rs_slice(a)});")
            oer_rs_checks.append(f"    chk_pick(\"{name}\", &{rs_pick(p)}, {rs_slice(o_std)});")
            c_funcs.append(
                f"static void tp_{i}(void) {{\n"
                f"{c_init_pick(p, False)}\n"
                f"    {{ const uint8_t ru[] = {c_arr(u)}; chk_pick_per(\"{name}\", \"UPER\", ASN1X_UPER, &p, ru, sizeof(ru)); }}\n"
                f"    {{ const uint8_t ra[] = {c_arr(a)}; chk_pick_per(\"{name}\", \"APER\", ASN1X_APER, &p, ra, sizeof(ra)); }}\n"
                f"    {{ {c_init_pick(p, True).replace('    ', '')}\n"
                f"       const uint8_t ro[] = {c_arr(o_std)}; chk_pick_oer(\"{name}\", &p, ro, sizeof(ro)); }}\n}}"
            )
            c_calls.append(f"    tp_{i}();")

        # Unknown future v3 CHOICE extension (PER: ext=1, nsnn=5 -> 0x85, open len=2, DE AD)
        unk_per = bytes([0x85, 0x02, 0xDE, 0xAD])
        # Unknown future v3 CHOICE extension (COER: ctx tag 6 -> 0x86, open len=2, DE AD)
        unk_oer = bytes([0x86, 0x02, 0xDE, 0xAD])
        per_rs_checks.append(
            f"    {{ let mut br = BitReader::new({rs_slice(unk_per)}); assert_eq!(Pick::decode(&mut br, EncodingRule::Uper).unwrap(), Pick::UnknownExtension(5)); }}"
        )
        per_rs_checks.append(
            f"    {{ let mut br = BitReader::new({rs_slice(unk_per)}); assert_eq!(Pick::decode(&mut br, EncodingRule::Aper).unwrap(), Pick::UnknownExtension(5)); }}"
        )
        oer_rs_checks.append(
            f"    {{ let mut or_ = OerReader::new({rs_slice(unk_oer)}); assert_eq!(Pick::decode_oer(&mut or_).unwrap(), Pick::UnknownExtension(6)); }}"
        )

        # Charset rejection checks (Rust)
        per_rs_checks.append(
            "    { let mut b = [0u8; 128]; let mut bw = BitWriter::new(&mut b); "
            "let bad = Msg { flag: true, count: 42, mode: Mode::Low, label: \"bad\\t!\".to_owned(), code: \"ABC\".to_owned(), note: \"hi\".to_owned() }; "
            "assert!(bad.encode(&mut bw, EncodingRule::Uper).is_err()); }"
        )
        per_rs_checks.append(
            "    { let mut b = [0u8; 128]; let mut bw = BitWriter::new(&mut b); "
            "let bad = Msg { flag: true, count: 42, mode: Mode::Low, label: \"ok\".to_owned(), code: \"bad!\".to_owned(), note: \"hi\".to_owned() }; "
            "assert!(bad.encode(&mut bw, EncodingRule::Uper).is_err()); }"
        )
        oer_rs_checks.append(
            "    { let mut b = [0u8; 128]; let mut ow = OerWriter::new(&mut b); "
            "let bad = Msg { flag: true, count: 42, mode: Mode::Low, label: \"bad\\t!\".to_owned(), code: \"ABC\".to_owned(), note: \"hi\".to_owned() }; "
            "assert!(bad.encode_oer(&mut ow).is_err()); }"
        )
        oer_rs_checks.append(
            "    { let mut b = [0u8; 128]; let mut ow = OerWriter::new(&mut b); "
            "let bad = Msg { flag: true, count: 42, mode: Mode::Low, label: \"ok\".to_owned(), code: \"bad!\".to_owned(), note: \"hi\".to_owned() }; "
            "assert!(bad.encode_oer(&mut ow).is_err()); }"
        )

        h1 = tp / "rs_per"
        (h1 / "src").mkdir(parents=True)
        (h1 / "Cargo.toml").write_text(f'[package]\nname="b8p"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nasn1-codec-core={{path="{ROOT / "crates" / "asn1-codec-core"}"}}\n')
        (h1 / "src" / "gen.rs").write_text(gen_per_rs)
        (h1 / "src" / "main.rs").write_text(
            "mod gen; use gen::*; use asn1_codec_core::{BitReader, BitWriter, EncodingRule};\n"
            "fn hx(d: &[u8]) -> String { d.iter().map(|b| format!(\"{b:02X}\")).collect() }\n"
            "fn chk_msg(n: &str, rn: &str, r: EncodingRule, exp: &Msg, rf: &[u8]) {\n"
            "  let mut br = BitReader::new(rf); let dec = Msg::decode(&mut br, r).unwrap();\n"
            "  assert_eq!(&dec, exp, \"Msg/{n}/{rn}: value mismatch\");\n"
            "  let mut b = [0u8; 512]; let mut bw = BitWriter::new(&mut b); exp.encode(&mut bw, r).unwrap();\n"
            "  let enc = bw.finish().unwrap();\n"
            "  assert_eq!(enc, rf, \"Msg/{n}/{rn}: asn1x={} pycrate={}\", hx(enc), hx(rf));\n}\n"
            "fn chk_pick(n: &str, rn: &str, r: EncodingRule, exp: &Pick, rf: &[u8]) {\n"
            "  let mut br = BitReader::new(rf); let dec = Pick::decode(&mut br, r).unwrap();\n"
            "  assert_eq!(&dec, exp, \"Pick/{n}/{rn}: value mismatch\");\n"
            "  let mut b = [0u8; 512]; let mut bw = BitWriter::new(&mut b); exp.encode(&mut bw, r).unwrap();\n"
            "  let enc = bw.finish().unwrap();\n"
            "  assert_eq!(enc, rf, \"Pick/{n}/{rn}: asn1x={} pycrate={}\", hx(enc), hx(rf));\n}\n"
            "fn main() {\n" + "\n".join(per_rs_checks) + "\n    println!(\"OK: 16 Rust PER bundle8 vectors + v3 skip + charset checks passed!\");\n}\n"
        )
        subprocess.check_call(["cargo", "run", "--quiet"], cwd=h1)

        h2 = tp / "rs_oer"
        (h2 / "src").mkdir(parents=True)
        (h2 / "Cargo.toml").write_text(f'[package]\nname="b8o"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nasn1-oer={{path="{ROOT / "crates" / "asn1-oer"}"}}\n')
        (h2 / "src" / "gen.rs").write_text(gen_oer_rs)
        (h2 / "src" / "main.rs").write_text(
            "mod gen; use gen::*; use asn1_oer::{OerReader, OerWriter};\n"
            "fn hx(d: &[u8]) -> String { d.iter().map(|b| format!(\"{b:02X}\")).collect() }\n"
            "fn chk_msg(n: &str, exp: &Msg, rf: &[u8]) {\n"
            "  let mut or_ = OerReader::new(rf); let dec = Msg::decode_oer(&mut or_).unwrap();\n"
            "  assert_eq!(&dec, exp, \"Msg/{n}/COER: value mismatch\");\n"
            "  let mut b = [0u8; 512]; let mut ow = OerWriter::new(&mut b); exp.encode_oer(&mut ow).unwrap();\n"
            "  let enc = ow.finish();\n"
            "  assert_eq!(enc, rf, \"Msg/{n}/COER: asn1x={} ref={}\", hx(enc), hx(rf));\n}\n"
            "fn chk_pick(n: &str, exp: &Pick, rf: &[u8]) {\n"
            "  let mut or_ = OerReader::new(rf); let dec = Pick::decode_oer(&mut or_).unwrap();\n"
            "  assert_eq!(&dec, exp, \"Pick/{n}/COER: value mismatch\");\n"
            "  let mut b = [0u8; 512]; let mut ow = OerWriter::new(&mut b); exp.encode_oer(&mut ow).unwrap();\n"
            "  let enc = ow.finish();\n"
            "  assert_eq!(enc, rf, \"Pick/{n}/COER: asn1x={} ref={}\", hx(enc), hx(rf));\n}\n"
            "fn main() {\n" + "\n".join(oer_rs_checks) + "\n    println!(\"OK: 8 Rust COER bundle8 vectors + v3 skip + charset checks passed!\");\n}\n"
        )
        subprocess.check_call(["cargo", "run", "--quiet"], cwd=h2)

        cd = tp / "c_b8"
        cd.mkdir()
        shutil.copy2(C_PER, cd / "asn1x_per.h")
        shutil.copy2(C_OER, cd / "asn1x_oer.h")
        (cd / "b8_per.h").write_text(gen_per_h)
        (cd / "b8_oer.h").write_text(gen_oer_h)
        (cd / "test.c").write_text(
            "#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n#include \"b8_per.h\"\n#include \"b8_oer.h\"\n"
            "static void chk_msg_per(const char *n, const char *rn, asn1x_rule_t r, const Msg_t *exp, const uint8_t *rf, size_t rl) {\n"
            "  uint8_t b[512]; asn1x_bitwriter_t w; asn1x_bw_init(&w, b, sizeof(b)); size_t el = 0U;\n"
            "  if (Msg_encode(exp, &w, r) != ASN1X_OK || asn1x_bw_finish(&w, &el) != ASN1X_OK || el != rl || memcmp(b, rf, rl) != 0) { fprintf(stderr, \"C PER Msg/%s/%s enc mismatch\\n\", n, rn); exit(1); }\n"
            "  Msg_t d; memset(&d, 0, sizeof(d)); asn1x_bitreader_t br; asn1x_br_init(&br, rf, rl);\n"
            "  if (Msg_decode(&d, &br, r) != ASN1X_OK) { fprintf(stderr, \"C PER Msg/%s/%s dec fail\\n\", n, rn); exit(1); }\n"
            "  if (d.flag != exp->flag || d.count != exp->count || d.mode != exp->mode || d.label.len != exp->label.len || memcmp(d.label.data, exp->label.data, d.label.len) != 0 || d.code.len != exp->code.len || memcmp(d.code.data, exp->code.data, d.code.len) != 0 || d.note.len != exp->note.len || memcmp(d.note.data, exp->note.data, d.note.len) != 0) { fprintf(stderr, \"C PER Msg/%s/%s value mismatch\\n\", n, rn); exit(1); }\n}\n"
            "static void chk_msg_oer(const char *n, const Msg_oer_t *exp, const uint8_t *rf, size_t rl) {\n"
            "  uint8_t b[512]; asn1x_oer_writer_t w; asn1x_ow_init(&w, b, sizeof(b));\n"
            "  if (Msg_oer_encode(exp, &w) != ASN1X_OER_OK || w.pos != rl || memcmp(b, rf, rl) != 0) { fprintf(stderr, \"C COER Msg/%s enc mismatch\\n\", n); exit(1); }\n"
            "  Msg_oer_t d; memset(&d, 0, sizeof(d)); asn1x_oer_reader_t br; asn1x_or_init(&br, rf, rl);\n"
            "  if (Msg_oer_decode(&d, &br) != ASN1X_OER_OK) { fprintf(stderr, \"C COER Msg/%s dec fail\\n\", n); exit(1); }\n"
            "  if (d.flag != exp->flag || d.count != exp->count || d.mode != exp->mode || d.label.len != exp->label.len || memcmp(d.label.data, exp->label.data, d.label.len) != 0 || d.code.len != exp->code.len || memcmp(d.code.data, exp->code.data, d.code.len) != 0 || d.note.len != exp->note.len || memcmp(d.note.data, exp->note.data, d.note.len) != 0) { fprintf(stderr, \"C COER Msg/%s value mismatch\\n\", n); exit(1); }\n}\n"
            "static void chk_pick_per(const char *n, const char *rn, asn1x_rule_t r, const Pick_t *exp, const uint8_t *rf, size_t rl) {\n"
            "  uint8_t b[512]; asn1x_bitwriter_t w; asn1x_bw_init(&w, b, sizeof(b)); size_t el = 0U;\n"
            "  if (Pick_encode(exp, &w, r) != ASN1X_OK || asn1x_bw_finish(&w, &el) != ASN1X_OK || el != rl || memcmp(b, rf, rl) != 0) { fprintf(stderr, \"C PER Pick/%s/%s enc mismatch\\n\", n, rn); exit(1); }\n"
            "  Pick_t d; memset(&d, 0, sizeof(d)); asn1x_bitreader_t br; asn1x_br_init(&br, rf, rl);\n"
            "  if (Pick_decode(&d, &br, r) != ASN1X_OK || d.tag != exp->tag) { fprintf(stderr, \"C PER Pick/%s/%s dec fail\\n\", n, rn); exit(1); }\n"
            "  if (d.tag == Pick_A && d.u.a != exp->u.a) exit(1);\n"
            "  if (d.tag == Pick_B && d.u.b != exp->u.b) exit(1);\n"
            "  if (d.tag == Pick_C && (d.u.c.len != exp->u.c.len || memcmp(d.u.c.data, exp->u.c.data, d.u.c.len) != 0)) exit(1);\n}\n"
            "static void chk_pick_oer(const char *n, const Pick_oer_t *exp, const uint8_t *rf, size_t rl) {\n"
            "  uint8_t b[512]; asn1x_oer_writer_t w; asn1x_ow_init(&w, b, sizeof(b));\n"
            "  if (Pick_oer_encode(exp, &w) != ASN1X_OER_OK || w.pos != rl || memcmp(b, rf, rl) != 0) { fprintf(stderr, \"C COER Pick/%s enc mismatch\\n\", n); exit(1); }\n"
            "  Pick_oer_t d; memset(&d, 0, sizeof(d)); asn1x_oer_reader_t br; asn1x_or_init(&br, rf, rl);\n"
            "  if (Pick_oer_decode(&d, &br) != ASN1X_OER_OK || d.tag != exp->tag) { fprintf(stderr, \"C COER Pick/%s dec fail\\n\", n); exit(1); }\n"
            "  if (d.tag == Pick_OER_A && d.u.a != exp->u.a) exit(1);\n"
            "  if (d.tag == Pick_OER_B && d.u.b != exp->u.b) exit(1);\n"
            "  if (d.tag == Pick_OER_C && (d.u.c.len != exp->u.c.len || memcmp(d.u.c.data, exp->u.c.data, d.u.c.len) != 0)) exit(1);\n}\n"
            "static void t_neg_and_v3(void) {\n"
            f"  {{ const uint8_t up[] = {c_arr(unk_per)}; Pick_t p; memset(&p, 0, sizeof(p)); asn1x_bitreader_t br; asn1x_br_init(&br, up, sizeof(up)); if (Pick_decode(&p, &br, ASN1X_UPER) != ASN1X_OK || p.tag != Pick_UNKNOWN_EXT || p.ext_index != 5U) exit(1); }}\n"
            f"  {{ const uint8_t uo[] = {c_arr(unk_oer)}; Pick_oer_t p; memset(&p, 0, sizeof(p)); asn1x_oer_reader_t br; asn1x_or_init(&br, uo, sizeof(uo)); if (Pick_oer_decode(&p, &br) != ASN1X_OER_OK || p.tag != Pick_OER_UNKNOWN_EXT || p.ext_tag != 6U) exit(1); }}\n"
            "  { uint8_t b[128]; asn1x_bitwriter_t w; asn1x_bw_init(&w, b, sizeof(b)); Msg_t m; memset(&m, 0, sizeof(m)); m.flag = true; m.count = 42; m.mode = Mode_LOW; m.label.data[0] = 0x09U; m.label.len = 1U; memcpy(m.code.data, \"ABC\", 3U); m.code.len = 3U; memcpy(m.note.data, \"hi\", 2U); m.note.len = 2U; if (Msg_encode(&m, &w, ASN1X_UPER) == ASN1X_OK) exit(1); }\n"
            "  { uint8_t b[128]; asn1x_bitwriter_t w; asn1x_bw_init(&w, b, sizeof(b)); Msg_t m; memset(&m, 0, sizeof(m)); m.flag = true; m.count = 42; m.mode = Mode_LOW; memcpy(m.label.data, \"ok\", 2U); m.label.len = 2U; memcpy(m.code.data, \"bad!\", 4U); m.code.len = 4U; memcpy(m.note.data, \"hi\", 2U); m.note.len = 2U; if (Msg_encode(&m, &w, ASN1X_UPER) == ASN1X_OK) exit(1); }\n"
            "  { uint8_t b[128]; asn1x_oer_writer_t w; asn1x_ow_init(&w, b, sizeof(b)); Msg_oer_t m; memset(&m, 0, sizeof(m)); m.flag = true; m.count = 42; m.mode = Mode_OER_LOW; m.label.data[0] = 0x09U; m.label.len = 1U; memcpy(m.code.data, \"ABC\", 3U); m.code.len = 3U; memcpy(m.note.data, \"hi\", 2U); m.note.len = 2U; if (Msg_oer_encode(&m, &w) == ASN1X_OER_OK) exit(1); }\n"
            "  { uint8_t b[128]; asn1x_oer_writer_t w; asn1x_ow_init(&w, b, sizeof(b)); Msg_oer_t m; memset(&m, 0, sizeof(m)); m.flag = true; m.count = 42; m.mode = Mode_OER_LOW; memcpy(m.label.data, \"ok\", 2U); m.label.len = 2U; memcpy(m.code.data, \"bad!\", 4U); m.code.len = 4U; memcpy(m.note.data, \"hi\", 2U); m.note.len = 2U; if (Msg_oer_encode(&m, &w) == ASN1X_OER_OK) exit(1); }\n"
            "}\n\n"
            + "\n\n".join(c_funcs) + "\n\nint main(void) {\n" + "\n".join(c_calls)
            + "\n    t_neg_and_v3();\n    puts(\"OK: 24 C99 PER+COER bundle8 vectors + v3 skip + charset checks passed (ASan+UBSan clean)!\");\n    return 0;\n}\n"
        )
        subprocess.check_call(["gcc", "-std=c99", "-Wall", "-Wextra", "-Werror", "-pedantic", "-fsanitize=address,undefined", "-O1", "test.c", "-o", "test"], cwd=cd)
        subprocess.check_call(["./test"], cwd=cd)
    return 0


if __name__ == "__main__":
    sys.exit(main())
