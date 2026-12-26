#!/usr/bin/env python3
"""Differential test: verify SEQUENCE inline extensions & [[ ... ]] groups vs pycrate."""

import importlib.util
import pathlib
import shutil
import subprocess
import sys
import tempfile

from pycrate_asn1c.asnproc import GLOBAL, PycrateGenerator, compile_text, generate_modules

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIXTURE = ROOT / "tests" / "fixtures" / "ext_v2.asn"
C_PER = ROOT / "runtime" / "c" / "asn1x_per.h"
C_OER = ROOT / "runtime" / "c" / "asn1x_oer.h"

# Strict ITU-T X.691 (02/2021) §§11.2.2, 11.9.3.4, 19.8-19.9 APER reference bytes.
X691_APER = {
    "v1_only": bytes.fromhex("000100"),
    "single_ext": bytes.fromhex("802A81800190"),
    "group_no_opt": bytes.fromhex("800701400140"),
    "all_ext": bytes.fromhex("80FF81C001F007E85632582D4F4B"),
}


def c_arr(d: bytes) -> str:
    return "{" + ", ".join(f"0x{b:02X}U" for b in d) + "}"


def rs_slice(d: bytes) -> str:
    return "&[" + ", ".join(f"0x{b:02X}" for b in d) + "]"


def rs_msg(m: dict) -> str:
    v2 = f"Some({m['v2Tag']})" if "v2Tag" in m else "None"
    if "gFlag" in m:
        gc = f"Some(\"{m['gCode']}\".to_owned())" if "gCode" in m else "None"
        ext1 = f"Some(ExtMsgExt1 {{ g_flag: {'true' if m['gFlag'] else 'false'}, g_code: {gc} }})"
    else:
        ext1 = "None"
    return f"ExtMsg {{ id: {m['id']}, active: {'true' if m['active'] else 'false'}, v2_tag: {v2}, ext_1: {ext1} }}"


def c_init(m: dict, is_oer: bool) -> str:
    t = "ExtMsg_oer_t" if is_oer else "ExtMsg_t"
    lines = [f"    {t} e; memset(&e, 0, sizeof(e));", f"    e.id = {m['id']}; e.active = {'true' if m['active'] else 'false'};"]
    if "v2Tag" in m:
        lines.append(f"    e.has_v2_tag = true; e.v2_tag = {m['v2Tag']};")
    if "gFlag" in m:
        lines.append(f"    e.has_ext_1 = true; e.ext_1.g_flag = {'true' if m['gFlag'] else 'false'};")
        if "gCode" in m:
            raw = m["gCode"].encode("ascii")
            lines.append(f"    e.ext_1.has_g_code = true; memcpy(e.ext_1.g_code.data, \"{m['gCode']}\", {len(raw)}U); e.ext_1.g_code.len = {len(raw)}U;")
    return "\n".join(lines)


def main() -> int:
    asn_src = FIXTURE.read_text(encoding="utf-8")
    gen_per_rs = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen", str(FIXTURE)], cwd=ROOT, text=True)
    gen_oer_rs = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen-oer", str(FIXTURE)], cwd=ROOT, text=True)
    gen_per_h = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen-c", str(FIXTURE)], cwd=ROOT, text=True)
    gen_oer_h = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen-c-oer", str(FIXTURE)], cwd=ROOT, text=True)

    cases = [
        ("v1_only", {"id": 1, "active": False}),
        ("single_ext", {"id": 42, "active": True, "v2Tag": 9}),
        ("group_no_opt", {"id": 7, "active": False, "gFlag": True}),
        ("all_ext", {"id": 255, "active": True, "v2Tag": 15, "gFlag": True, "gCode": "V2X-OK"}),
    ]

    with tempfile.TemporaryDirectory() as tmp:
        tp = pathlib.Path(tmp)
        py_mod_path = tp / "ext_v2_pycrate.py"
        GLOBAL.clear()
        compile_text(text=asn_src)
        generate_modules(PycrateGenerator, str(py_mod_path))
        spec = importlib.util.spec_from_file_location("ext_v2_pycrate", py_mod_path)
        py_mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(py_mod)
        obj = py_mod.ExtV2Demo.ExtMsg

        per_rs_checks, oer_rs_checks, c_funcs, c_calls = [], [], [], []
        for i, (name, m) in enumerate(cases):
            obj.set_val(m)
            u, a_pyc, o = obj.to_uper(), obj.to_aper(), obj.to_coer()
            a_std = X691_APER[name]
            print(f"[{name}] UPER={u.hex().upper()} APER_X691={a_std.hex().upper()} APER_PYC={a_pyc.hex().upper()} COER={o.hex().upper()}")
            if name == "single_ext" and a_pyc != a_std:
                _ = obj.to_aper_ws()
                print("--- pycrate single_ext APER struct ---")
                print(obj._struct.show())
                try:
                    obj.from_aper(a_std)
                    print("pycrate from_aper(X.691) OK:", obj.get_val())
                except Exception as exc:
                    print("pycrate from_aper(X.691) ERR:", repr(exc))
            per_rs_checks.append(f"    chk_per(\"{name}\", \"UPER\", EncodingRule::Uper, &{rs_msg(m)}, {rs_slice(u)});")
            per_rs_checks.append(f"    chk_per(\"{name}\", \"APER\", EncodingRule::Aper, &{rs_msg(m)}, {rs_slice(a_std)});")
            oer_rs_checks.append(f"    chk_oer(\"{name}\", &{rs_msg(m)}, {rs_slice(o)});")
            c_funcs.append(
                f"static void t_{i}(void) {{\n"
                f"{c_init(m, False)}\n"
                f"    {{ const uint8_t ru[] = {c_arr(u)}; chk_per(\"{name}\", \"UPER\", ASN1X_UPER, &e, ru, sizeof(ru)); }}\n"
                f"    {{ const uint8_t ra[] = {c_arr(a_std)}; chk_per(\"{name}\", \"APER\", ASN1X_APER, &e, ra, sizeof(ra)); }}\n"
                f"    {{ {c_init(m, True).replace('    e.', 'e.')}\n"
                f"       const uint8_t ro[] = {c_arr(o)}; chk_oer(\"{name}\", &e, ro, sizeof(ro)); }}\n}}"
            )
            c_calls.append(f"    t_{i}();")

        h1 = tp / "rs_per"
        (h1 / "src").mkdir(parents=True)
        (h1 / "Cargo.toml").write_text(f'[package]\nname="ep"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nasn1-codec-core={{path="{ROOT / "crates" / "asn1-codec-core"}"}}\n')
        (h1 / "src" / "gen.rs").write_text(gen_per_rs)
        (h1 / "src" / "main.rs").write_text(
            "mod gen; use gen::*; use asn1_codec_core::{BitReader, BitWriter, EncodingRule};\n"
            "fn hx(d: &[u8]) -> String { d.iter().map(|b| format!(\"{b:02X}\")).collect() }\n"
            "fn chk_per(n: &str, rn: &str, r: EncodingRule, exp: &ExtMsg, rf: &[u8]) {\n"
            "  let mut br = BitReader::new(rf); let dec = ExtMsg::decode(&mut br, r).unwrap();\n"
            "  assert_eq!(&dec, exp, \"{n}/{rn}: value mismatch\");\n"
            "  let mut b = [0u8; 512]; let mut bw = BitWriter::new(&mut b); exp.encode(&mut bw, r).unwrap();\n"
            "  let enc = bw.finish().unwrap();\n"
            "  assert_eq!(enc, rf, \"{n}/{rn}: asn1x={} ref={}\", hx(enc), hx(rf));\n"
            "}\nfn main() {\n" + "\n".join(per_rs_checks) + "\n    println!(\"OK: 8 Rust PER ext vectors matched (UPER vs pycrate, APER vs X.691)!\");\n}\n"
        )
        subprocess.check_call(["cargo", "run", "--quiet"], cwd=h1)

        h2 = tp / "rs_oer"
        (h2 / "src").mkdir(parents=True)
        (h2 / "Cargo.toml").write_text(f'[package]\nname="eo"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nasn1-oer={{path="{ROOT / "crates" / "asn1-oer"}"}}\n')
        (h2 / "src" / "gen.rs").write_text(gen_oer_rs)
        (h2 / "src" / "main.rs").write_text(
            "mod gen; use gen::*; use asn1_oer::{OerReader, OerWriter};\n"
            "fn hx(d: &[u8]) -> String { d.iter().map(|b| format!(\"{b:02X}\")).collect() }\n"
            "fn chk_oer(n: &str, exp: &ExtMsg, rf: &[u8]) {\n"
            "  let mut or_ = OerReader::new(rf); let dec = ExtMsg::decode_oer(&mut or_).unwrap();\n"
            "  assert_eq!(&dec, exp, \"{n}/COER: value mismatch\");\n"
            "  let mut b = [0u8; 512]; let mut ow = OerWriter::new(&mut b); exp.encode_oer(&mut ow).unwrap();\n"
            "  let enc = ow.finish();\n"
            "  assert_eq!(enc, rf, \"{n}/COER: asn1x={} pycrate={}\", hx(enc), hx(rf));\n"
            "}\nfn main() {\n" + "\n".join(oer_rs_checks) + "\n    println!(\"OK: 4 Rust COER ext vectors matched pycrate!\");\n}\n"
        )
        subprocess.check_call(["cargo", "run", "--quiet"], cwd=h2)

        cd = tp / "c_ext"
        cd.mkdir()
        shutil.copy2(C_PER, cd / "asn1x_per.h")
        shutil.copy2(C_OER, cd / "asn1x_oer.h")
        (cd / "ext_per.h").write_text(gen_per_h)
        (cd / "ext_oer.h").write_text(gen_oer_h)
        (cd / "test.c").write_text(
            "#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n#include \"ext_per.h\"\n#include \"ext_oer.h\"\n"
            "static void chk_per(const char *n, const char *rn, asn1x_rule_t r, const ExtMsg_t *exp, const uint8_t *rf, size_t rl) {\n"
            "  uint8_t b[512]; asn1x_bitwriter_t w; asn1x_bw_init(&w, b, sizeof(b)); size_t el = 0U;\n"
            "  if (ExtMsg_encode(exp, &w, r) != ASN1X_OK || asn1x_bw_finish(&w, &el) != ASN1X_OK || el != rl || memcmp(b, rf, rl) != 0) { fprintf(stderr, \"C PER %s/%s mismatch\\n\", n, rn); exit(1); }\n"
            "  ExtMsg_t d; memset(&d, 0, sizeof(d)); asn1x_bitreader_t br; asn1x_br_init(&br, rf, rl);\n"
            "  if (ExtMsg_decode(&d, &br, r) != ASN1X_OK) { fprintf(stderr, \"C PER %s/%s decode fail\\n\", n, rn); exit(1); }\n"
            "}\n"
            "static void chk_oer(const char *n, const ExtMsg_oer_t *exp, const uint8_t *rf, size_t rl) {\n"
            "  uint8_t b[512]; asn1x_oer_writer_t w; asn1x_ow_init(&w, b, sizeof(b));\n"
            "  if (ExtMsg_oer_encode(exp, &w) != ASN1X_OER_OK || w.pos != rl || memcmp(b, rf, rl) != 0) { fprintf(stderr, \"C COER %s mismatch\\n\", n); exit(1); }\n"
            "  ExtMsg_oer_t d; memset(&d, 0, sizeof(d)); asn1x_oer_reader_t br; asn1x_or_init(&br, rf, rl);\n"
            "  if (ExtMsg_oer_decode(&d, &br) != ASN1X_OER_OK) { fprintf(stderr, \"C COER %s decode fail\\n\", n); exit(1); }\n"
            "}\n\n"
            + "\n\n".join(c_funcs) + "\n\nint main(void) {\n" + "\n".join(c_calls)
            + "\n    puts(\"OK: 12 C99 PER+COER ext vectors matched (ASan+UBSan clean)!\");\n    return 0;\n}\n"
        )
        subprocess.check_call(["gcc", "-std=c99", "-Wall", "-Wextra", "-Werror", "-pedantic", "-fsanitize=address,undefined", "-O1", "test.c", "-o", "test"], cwd=cd)
        subprocess.check_call(["./test"], cwd=cd)
    return 0


if __name__ == "__main__":
    sys.exit(main())
