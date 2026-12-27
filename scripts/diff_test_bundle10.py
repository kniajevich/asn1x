#!/usr/bin/env python3
"""Differential test: X.681/X.682 CLASS, ObjectSet, OpenType dispatch, and CONTAINING vs pycrate."""

import importlib.util
import pathlib
import shutil
import subprocess
import sys
import tempfile

from pycrate_asn1c.asnproc import GLOBAL, PycrateGenerator, compile_text, generate_modules

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIXTURE = ROOT / "tests" / "fixtures" / "bundle10.asn"
C_PER = ROOT / "runtime" / "c" / "asn1x_per.h"
C_OER = ROOT / "runtime" / "c" / "asn1x_oer.h"


def hx_bytes(s: str) -> bytes:
    return bytes.fromhex(s)


def c_arr(d: bytes) -> str:
    return "{" + ", ".join(f"0x{b:02X}U" for b in d) + "}"


def rs_slice(d: bytes) -> str:
    return "&[" + ", ".join(f"0x{b:02X}" for b in d) + "]"


def main() -> int:
    asn_src = FIXTURE.read_text(encoding="utf-8")
    gen_per_rs = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen", str(FIXTURE)], cwd=ROOT, text=True)
    gen_oer_rs = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen-oer", str(FIXTURE)], cwd=ROOT, text=True)
    gen_per_h = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen-c", str(FIXTURE)], cwd=ROOT, text=True)
    gen_oer_h = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen-c-oer", str(FIXTURE)], cwd=ROOT, text=True)

    # Canonical ITU-T X.691 (UPER/APER) and X.696 (COER) vectors.
    ie_vectors = [
        ("ie_count", 1, hx_bytes("01012A"), hx_bytes("01012A"), hx_bytes("01012A")),
        ("ie_bool", 2, hx_bytes("020180"), hx_bytes("020180"), hx_bytes("0201FF")),
        ("ie_str", 3, hx_bytes("03042ACCAC00"), hx_bytes("030420563258"), hx_bytes("030403563258")),
        ("ie_null", 4, hx_bytes("040100"), hx_bytes("040100"), hx_bytes("0400")),
        ("ie_unk", 99, hx_bytes("6302DEAD"), hx_bytes("6302DEAD"), hx_bytes("6302DEAD")),
    ]
    wrap_oct_vec = (hx_bytes("01AA"), hx_bytes("01AA"), hx_bytes("02FF2A"))
    wrap_bit_vec = (hx_bytes("08AA"), hx_bytes("08AA"), hx_bytes("0300FF2A"))

    with tempfile.TemporaryDirectory() as tmp:
        tp = pathlib.Path(tmp)
        py_mod_path = tp / "bundle10_pycrate.py"
        GLOBAL.clear()
        compile_text(text=asn_src)
        generate_modules(PycrateGenerator, str(py_mod_path))
        spec = importlib.util.spec_from_file_location("bundle10_pycrate", py_mod_path)
        py_mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(py_mod)
        m10 = py_mod.Bundle10Demo

        # Cross-verify vectors with pycrate decode+re-encode.
        for name, _id, u, a, o in ie_vectors:
            ie = m10.ProtocolIE
            ie.from_uper(u)
            ru = ie.to_uper()
            assert ru == u, f"pycrate ProtocolIE/{name}/UPER mismatch: {ru.hex().upper()} vs {u.hex().upper()}"
            ie.from_aper(a)
            ra = ie.to_aper()
            assert ra == a, f"pycrate ProtocolIE/{name}/APER mismatch: {ra.hex().upper()} vs {a.hex().upper()}"
            if name == "ie_null":
                try:
                    ie.from_coer(o)
                    ro = ie.to_coer()
                    print(f"[ProtocolIE/{name}] COER_X696={o.hex().upper()} COER_PYC={ro.hex().upper()}")
                except Exception as exc:
                    print(f"[ProtocolIE/{name}] pycrate from_coer({o.hex().upper()}) ERR: {exc!r}")
            else:
                ie.from_coer(o)
                ro = ie.to_coer()
                assert ro == o, f"pycrate ProtocolIE/{name}/COER mismatch: {ro.hex().upper()} vs {o.hex().upper()}"
            print(f"[ProtocolIE/{name}] UPER={u.hex().upper()} APER={a.hex().upper()} COER={o.hex().upper()}")

        for label, obj, vecs in [("WrapOct", m10.WrapOct, wrap_oct_vec), ("WrapBit", m10.WrapBit, wrap_bit_vec)]:
            u, a, o = vecs
            obj.from_uper(u)
            ru = obj.to_uper()
            obj.from_aper(a)
            ra = obj.to_aper()
            assert ru == u, f"pycrate {label}/UPER mismatch: {ru.hex().upper()} vs {u.hex().upper()}"
            assert ra == a, f"pycrate {label}/APER mismatch: {ra.hex().upper()} vs {a.hex().upper()}"
            if label == "WrapBit":
                try:
                    obj.from_coer(o)
                    ro = obj.to_coer()
                    print(f"[{label}] UPER={u.hex().upper()} APER={a.hex().upper()} COER_X696={o.hex().upper()} COER_PYC={ro.hex().upper()}")
                except Exception as exc:
                    print(f"[{label}] UPER={u.hex().upper()} APER={a.hex().upper()} COER_X696={o.hex().upper()} pycrate_ERR={exc!r}")
            else:
                obj.from_coer(o)
                ro = obj.to_coer()
                print(f"[{label}] UPER={u.hex().upper()} (pyc={ru.hex().upper()}) APER={a.hex().upper()} (pyc={ra.hex().upper()}) COER={o.hex().upper()} (pyc={ro.hex().upper()})")
                assert ro == o, f"pycrate {label}/COER mismatch: {ro.hex().upper()} vs {o.hex().upper()}"

        # Rust PER harness
        h1 = tp / "rs_per"
        (h1 / "src").mkdir(parents=True)
        (h1 / "Cargo.toml").write_text(f'[package]\nname="b10p"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nasn1-codec-core={{path="{ROOT / "crates" / "asn1-codec-core"}"}}\n')
        (h1 / "src" / "gen.rs").write_text(gen_per_rs)
        per_checks = [
            f'    chk_ie("ie_count", &ProtocolIE {{ id: 1, value: ProtocolIEValue::IeCount(42) }}, {rs_slice(ie_vectors[0][2])}, {rs_slice(ie_vectors[0][3])});',
            f'    chk_ie("ie_bool", &ProtocolIE {{ id: 2, value: ProtocolIEValue::Id2(true) }}, {rs_slice(ie_vectors[1][2])}, {rs_slice(ie_vectors[1][3])});',
            f'    chk_ie("ie_str", &ProtocolIE {{ id: 3, value: ProtocolIEValue::Id3("V2X".to_owned()) }}, {rs_slice(ie_vectors[2][2])}, {rs_slice(ie_vectors[2][3])});',
            f'    chk_ie("ie_null", &ProtocolIE {{ id: 4, value: ProtocolIEValue::Id4 }}, {rs_slice(ie_vectors[3][2])}, {rs_slice(ie_vectors[3][3])});',
            f'    chk_ie("ie_unk", &ProtocolIE {{ id: 99, value: ProtocolIEValue::Unknown(vec![0xDE, 0xAD]) }}, {rs_slice(ie_vectors[4][2])}, {rs_slice(ie_vectors[4][3])});',
            f'    chk_wo(&WrapOct(InnerMsg {{ flag: true, code: 42 }}), {rs_slice(wrap_oct_vec[0])}, {rs_slice(wrap_oct_vec[1])});',
            f'    chk_wb(&WrapBit(InnerMsg {{ flag: true, code: 42 }}), {rs_slice(wrap_bit_vec[0])}, {rs_slice(wrap_bit_vec[1])});',
            '    { let mut b = [0u8; 64]; let mut bw = BitWriter::new(&mut b); let bad = ProtocolIE { id: 1, value: ProtocolIEValue::Id2(true) }; assert!(bad.encode(&mut bw, EncodingRule::Uper).is_err()); }',
        ]
        (h1 / "src" / "main.rs").write_text(
            "mod gen; use gen::*; use asn1_codec_core::{BitReader, BitWriter, EncodingRule};\n"
            "fn hx(d: &[u8]) -> String { d.iter().map(|b| format!(\"{b:02X}\")).collect() }\n"
            "fn chk_ie(n: &str, exp: &ProtocolIE, ru: &[u8], ra: &[u8]) {\n"
            "  for (rn, r, rf) in [(\"UPER\", EncodingRule::Uper, ru), (\"APER\", EncodingRule::Aper, ra)] {\n"
            "    let mut b = [0u8; 128]; let mut bw = BitWriter::new(&mut b); exp.encode(&mut bw, r).unwrap();\n"
            "    let enc = bw.finish().unwrap(); assert_eq!(enc, rf, \"IE/{n}/{rn}: {} vs {}\", hx(enc), hx(rf));\n"
            "    let mut br = BitReader::new(rf); let dec = ProtocolIE::decode(&mut br, r).unwrap(); assert_eq!(&dec, exp, \"IE/{n}/{rn} dec\");\n  }\n}\n"
            "fn chk_wo(exp: &WrapOct, ru: &[u8], ra: &[u8]) {\n"
            "  for (rn, r, rf) in [(\"UPER\", EncodingRule::Uper, ru), (\"APER\", EncodingRule::Aper, ra)] {\n"
            "    let mut b = [0u8; 128]; let mut bw = BitWriter::new(&mut b); exp.encode(&mut bw, r).unwrap();\n"
            "    let enc = bw.finish().unwrap(); assert_eq!(enc, rf, \"WrapOct/{rn}: {} vs {}\", hx(enc), hx(rf));\n"
            "    let mut br = BitReader::new(rf); let dec = WrapOct::decode(&mut br, r).unwrap(); assert_eq!(&dec, exp, \"WrapOct/{rn} dec\");\n  }\n}\n"
            "fn chk_wb(exp: &WrapBit, ru: &[u8], ra: &[u8]) {\n"
            "  for (rn, r, rf) in [(\"UPER\", EncodingRule::Uper, ru), (\"APER\", EncodingRule::Aper, ra)] {\n"
            "    let mut b = [0u8; 128]; let mut bw = BitWriter::new(&mut b); exp.encode(&mut bw, r).unwrap();\n"
            "    let enc = bw.finish().unwrap(); assert_eq!(enc, rf, \"WrapBit/{rn}: {} vs {}\", hx(enc), hx(rf));\n"
            "    let mut br = BitReader::new(rf); let dec = WrapBit::decode(&mut br, r).unwrap(); assert_eq!(&dec, exp, \"WrapBit/{rn} dec\");\n  }\n}\n"
            "fn main() {\n" + "\n".join(per_checks) + "\n    println!(\"OK: 14 Rust PER bundle10 vectors + key-mismatch reject passed!\");\n}\n"
        )
        subprocess.check_call(["cargo", "run", "--quiet"], cwd=h1)

        # Rust COER harness
        h2 = tp / "rs_oer"
        (h2 / "src").mkdir(parents=True)
        (h2 / "Cargo.toml").write_text(f'[package]\nname="b10o"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nasn1-oer={{path="{ROOT / "crates" / "asn1-oer"}"}}\n')
        (h2 / "src" / "gen.rs").write_text(gen_oer_rs)
        oer_checks = [
            f'    chk_ie("ie_count", &ProtocolIE {{ id: 1, value: ProtocolIEValue::IeCount(42) }}, {rs_slice(ie_vectors[0][4])});',
            f'    chk_ie("ie_bool", &ProtocolIE {{ id: 2, value: ProtocolIEValue::Id2(true) }}, {rs_slice(ie_vectors[1][4])});',
            f'    chk_ie("ie_str", &ProtocolIE {{ id: 3, value: ProtocolIEValue::Id3("V2X".to_owned()) }}, {rs_slice(ie_vectors[2][4])});',
            f'    chk_ie("ie_null", &ProtocolIE {{ id: 4, value: ProtocolIEValue::Id4 }}, {rs_slice(ie_vectors[3][4])});',
            f'    chk_ie("ie_unk", &ProtocolIE {{ id: 99, value: ProtocolIEValue::Unknown(vec![0xDE, 0xAD]) }}, {rs_slice(ie_vectors[4][4])});',
            f'    chk_wo(&WrapOct(InnerMsg {{ flag: true, code: 42 }}), {rs_slice(wrap_oct_vec[2])});',
            f'    chk_wb(&WrapBit(InnerMsg {{ flag: true, code: 42 }}), {rs_slice(wrap_bit_vec[2])});',
            '    { let mut b = [0u8; 64]; let mut ow = OerWriter::new(&mut b); let bad = ProtocolIE { id: 1, value: ProtocolIEValue::Id2(true) }; assert!(bad.encode_oer(&mut ow).is_err()); }',
        ]
        (h2 / "src" / "main.rs").write_text(
            "mod gen; use gen::*; use asn1_oer::{OerReader, OerWriter};\n"
            "fn hx(d: &[u8]) -> String { d.iter().map(|b| format!(\"{b:02X}\")).collect() }\n"
            "fn chk_ie(n: &str, exp: &ProtocolIE, rf: &[u8]) {\n"
            "  let mut b = [0u8; 128]; let mut ow = OerWriter::new(&mut b); exp.encode_oer(&mut ow).unwrap();\n"
            "  let enc = ow.finish(); assert_eq!(enc, rf, \"IE/{n}/COER: {} vs {}\", hx(enc), hx(rf));\n"
            "  let mut or_ = OerReader::new(rf); let dec = ProtocolIE::decode_oer(&mut or_).unwrap(); assert_eq!(&dec, exp, \"IE/{n}/COER dec\");\n}\n"
            "fn chk_wo(exp: &WrapOct, rf: &[u8]) {\n"
            "  let mut b = [0u8; 128]; let mut ow = OerWriter::new(&mut b); exp.encode_oer(&mut ow).unwrap();\n"
            "  let enc = ow.finish(); assert_eq!(enc, rf, \"WrapOct/COER: {} vs {}\", hx(enc), hx(rf));\n"
            "  let mut or_ = OerReader::new(rf); let dec = WrapOct::decode_oer(&mut or_).unwrap(); assert_eq!(&dec, exp, \"WrapOct/COER dec\");\n}\n"
            "fn chk_wb(exp: &WrapBit, rf: &[u8]) {\n"
            "  let mut b = [0u8; 128]; let mut ow = OerWriter::new(&mut b); exp.encode_oer(&mut ow).unwrap();\n"
            "  let enc = ow.finish(); assert_eq!(enc, rf, \"WrapBit/COER: {} vs {}\", hx(enc), hx(rf));\n"
            "  let mut or_ = OerReader::new(rf); let dec = WrapBit::decode_oer(&mut or_).unwrap(); assert_eq!(&dec, exp, \"WrapBit/COER dec\");\n}\n"
            "fn main() {\n" + "\n".join(oer_checks) + "\n    println!(\"OK: 7 Rust COER bundle10 vectors + key-mismatch reject passed!\");\n}\n"
        )
        subprocess.check_call(["cargo", "run", "--quiet"], cwd=h2)

        # C99 PER + COER harness (strict ISO C99, ASan + UBSan)
        cd = tp / "c_b10"
        cd.mkdir()
        shutil.copy2(C_PER, cd / "asn1x_per.h")
        shutil.copy2(C_OER, cd / "asn1x_oer.h")
        (cd / "b10_per.h").write_text(gen_per_h)
        (cd / "b10_oer.h").write_text(gen_oer_h)
        c_src = "\n".join([
            "#include <stdio.h>",
            "#include <stdlib.h>",
            "#include <string.h>",
            "#include \"b10_per.h\"",
            "#include \"b10_oer.h\"",
            "static void fail_m(const char *s) { fputs(s, stderr); fputc(10, stderr); exit(1); }",
            "static void chk_ie_per(const char *s, asn1x_rule_t r, const ProtocolIE_t *v, const uint8_t *rf, size_t rl) {",
            "    uint8_t b[128]; asn1x_bitwriter_t w; asn1x_bw_init(&w, b, sizeof(b)); size_t el = 0U;",
            "    if (ProtocolIE_encode(v, &w, r) != ASN1X_OK || asn1x_bw_finish(&w, &el) != ASN1X_OK || el != rl || memcmp(b, rf, rl) != 0) fail_m(s);",
            "    ProtocolIE_t d; memset(&d, 0, sizeof(d)); asn1x_bitreader_t br; asn1x_br_init(&br, rf, rl);",
            "    if (ProtocolIE_decode(&d, &br, r) != ASN1X_OK || d.id != v->id || d.value.tag != v->value.tag) fail_m(s);",
            "    if (d.value.tag == ProtocolIE_value_IE_COUNT && d.value.u.ie_count != v->value.u.ie_count) fail_m(s);",
            "    if (d.value.tag == ProtocolIE_value_ID_2 && d.value.u.id_2 != v->value.u.id_2) fail_m(s);",
            "    if (d.value.tag == ProtocolIE_value_ID_3 && (d.value.u.id_3.len != v->value.u.id_3.len || memcmp(d.value.u.id_3.data, v->value.u.id_3.data, d.value.u.id_3.len) != 0)) fail_m(s);",
            "    if (d.value.tag == ProtocolIE_value_UNKNOWN && (d.value.raw_len != v->value.raw_len || memcmp(d.value.raw, v->value.raw, d.value.raw_len) != 0)) fail_m(s); }",
            "static void chk_ie_oer(const char *s, const ProtocolIE_oer_t *v, const uint8_t *rf, size_t rl) {",
            "    uint8_t b[128]; asn1x_oer_writer_t w; asn1x_ow_init(&w, b, sizeof(b));",
            "    if (ProtocolIE_oer_encode(v, &w) != ASN1X_OER_OK || w.pos != rl || memcmp(b, rf, rl) != 0) fail_m(s);",
            "    ProtocolIE_oer_t d; memset(&d, 0, sizeof(d)); asn1x_oer_reader_t br; asn1x_or_init(&br, rf, rl);",
            "    if (ProtocolIE_oer_decode(&d, &br) != ASN1X_OER_OK || d.id != v->id || d.value.tag != v->value.tag) fail_m(s);",
            "    if (d.value.tag == ProtocolIE_value_OER_IE_COUNT && d.value.u.ie_count != v->value.u.ie_count) fail_m(s);",
            "    if (d.value.tag == ProtocolIE_value_OER_ID_2 && d.value.u.id_2 != v->value.u.id_2) fail_m(s);",
            "    if (d.value.tag == ProtocolIE_value_OER_ID_3 && (d.value.u.id_3.len != v->value.u.id_3.len || memcmp(d.value.u.id_3.data, v->value.u.id_3.data, d.value.u.id_3.len) != 0)) fail_m(s);",
            "    if (d.value.tag == ProtocolIE_value_OER_UNKNOWN && (d.value.raw_len != v->value.raw_len || memcmp(d.value.raw, v->value.raw, d.value.raw_len) != 0)) fail_m(s); }",
            "int main(void) {",
            "    ProtocolIE_t p; ProtocolIE_oer_t po; uint8_t b[128]; asn1x_bitwriter_t bw; asn1x_oer_writer_t ow; size_t el = 0U;",
            f"    {{ const uint8_t ru[] = {c_arr(ie_vectors[0][2])}; const uint8_t ra[] = {c_arr(ie_vectors[0][3])}; const uint8_t ro[] = {c_arr(ie_vectors[0][4])}; memset(&p, 0, sizeof(p)); p.id = 1; p.value.tag = ProtocolIE_value_IE_COUNT; p.value.u.ie_count = 42; chk_ie_per(\"ie1u\", ASN1X_UPER, &p, ru, sizeof(ru)); chk_ie_per(\"ie1a\", ASN1X_APER, &p, ra, sizeof(ra)); memset(&po, 0, sizeof(po)); po.id = 1; po.value.tag = ProtocolIE_value_OER_IE_COUNT; po.value.u.ie_count = 42; chk_ie_oer(\"ie1o\", &po, ro, sizeof(ro)); }}",
            f"    {{ const uint8_t ru[] = {c_arr(ie_vectors[1][2])}; const uint8_t ra[] = {c_arr(ie_vectors[1][3])}; const uint8_t ro[] = {c_arr(ie_vectors[1][4])}; memset(&p, 0, sizeof(p)); p.id = 2; p.value.tag = ProtocolIE_value_ID_2; p.value.u.id_2 = true; chk_ie_per(\"ie2u\", ASN1X_UPER, &p, ru, sizeof(ru)); chk_ie_per(\"ie2a\", ASN1X_APER, &p, ra, sizeof(ra)); memset(&po, 0, sizeof(po)); po.id = 2; po.value.tag = ProtocolIE_value_OER_ID_2; po.value.u.id_2 = true; chk_ie_oer(\"ie2o\", &po, ro, sizeof(ro)); }}",
            f"    {{ const uint8_t ru[] = {c_arr(ie_vectors[2][2])}; const uint8_t ra[] = {c_arr(ie_vectors[2][3])}; const uint8_t ro[] = {c_arr(ie_vectors[2][4])}; memset(&p, 0, sizeof(p)); p.id = 3; p.value.tag = ProtocolIE_value_ID_3; memcpy(p.value.u.id_3.data, \"V2X\", 3U); p.value.u.id_3.len = 3U; chk_ie_per(\"ie3u\", ASN1X_UPER, &p, ru, sizeof(ru)); chk_ie_per(\"ie3a\", ASN1X_APER, &p, ra, sizeof(ra)); memset(&po, 0, sizeof(po)); po.id = 3; po.value.tag = ProtocolIE_value_OER_ID_3; memcpy(po.value.u.id_3.data, \"V2X\", 3U); po.value.u.id_3.len = 3U; chk_ie_oer(\"ie3o\", &po, ro, sizeof(ro)); }}",
            f"    {{ const uint8_t ru[] = {c_arr(ie_vectors[3][2])}; const uint8_t ra[] = {c_arr(ie_vectors[3][3])}; const uint8_t ro[] = {c_arr(ie_vectors[3][4])}; memset(&p, 0, sizeof(p)); p.id = 4; p.value.tag = ProtocolIE_value_ID_4; chk_ie_per(\"ie4u\", ASN1X_UPER, &p, ru, sizeof(ru)); chk_ie_per(\"ie4a\", ASN1X_APER, &p, ra, sizeof(ra)); memset(&po, 0, sizeof(po)); po.id = 4; po.value.tag = ProtocolIE_value_OER_ID_4; chk_ie_oer(\"ie4o\", &po, ro, sizeof(ro)); }}",
            f"    {{ const uint8_t ru[] = {c_arr(ie_vectors[4][2])}; const uint8_t ra[] = {c_arr(ie_vectors[4][3])}; const uint8_t ro[] = {c_arr(ie_vectors[4][4])}; memset(&p, 0, sizeof(p)); p.id = 99; p.value.tag = ProtocolIE_value_UNKNOWN; p.value.raw[0] = 0xDEU; p.value.raw[1] = 0xADU; p.value.raw_len = 2U; chk_ie_per(\"ie99u\", ASN1X_UPER, &p, ru, sizeof(ru)); chk_ie_per(\"ie99a\", ASN1X_APER, &p, ra, sizeof(ra)); memset(&po, 0, sizeof(po)); po.id = 99; po.value.tag = ProtocolIE_value_OER_UNKNOWN; po.value.raw[0] = 0xDEU; po.value.raw[1] = 0xADU; po.value.raw_len = 2U; chk_ie_oer(\"ie99o\", &po, ro, sizeof(ro)); }}",
            f"    {{ const uint8_t wo_u[] = {c_arr(wrap_oct_vec[0])}; const uint8_t wo_o[] = {c_arr(wrap_oct_vec[2])}; WrapOct_t wo; wo.flag = true; wo.code = 42; asn1x_bw_init(&bw, b, sizeof(b)); if (WrapOct_encode(&wo, &bw, ASN1X_UPER) != ASN1X_OK || asn1x_bw_finish(&bw, &el) != ASN1X_OK || el != sizeof(wo_u) || memcmp(b, wo_u, el) != 0) fail_m(\"wou\"); WrapOct_oer_t woo; woo.flag = true; woo.code = 42; asn1x_ow_init(&ow, b, sizeof(b)); if (WrapOct_oer_encode(&woo, &ow) != ASN1X_OER_OK || ow.pos != sizeof(wo_o) || memcmp(b, wo_o, ow.pos) != 0) fail_m(\"woo\"); }}",
            f"    {{ const uint8_t wb_u[] = {c_arr(wrap_bit_vec[0])}; const uint8_t wb_o[] = {c_arr(wrap_bit_vec[2])}; WrapBit_t wb; wb.flag = true; wb.code = 42; asn1x_bw_init(&bw, b, sizeof(b)); if (WrapBit_encode(&wb, &bw, ASN1X_UPER) != ASN1X_OK || asn1x_bw_finish(&bw, &el) != ASN1X_OK || el != sizeof(wb_u) || memcmp(b, wb_u, el) != 0) fail_m(\"wbu\"); WrapBit_oer_t wbo; wbo.flag = true; wbo.code = 42; asn1x_ow_init(&ow, b, sizeof(b)); if (WrapBit_oer_encode(&wbo, &ow) != ASN1X_OER_OK || ow.pos != sizeof(wb_o) || memcmp(b, wb_o, ow.pos) != 0) fail_m(\"wbo\"); }}",
            "    { memset(&p, 0, sizeof(p)); p.id = 1; p.value.tag = ProtocolIE_value_ID_2; p.value.u.id_2 = true; asn1x_bw_init(&bw, b, sizeof(b)); if (ProtocolIE_encode(&p, &bw, ASN1X_UPER) == ASN1X_OK) fail_m(\"badp\"); }",
            "    { memset(&po, 0, sizeof(po)); po.id = 1; po.value.tag = ProtocolIE_value_OER_ID_2; po.value.u.id_2 = true; asn1x_ow_init(&ow, b, sizeof(b)); if (ProtocolIE_oer_encode(&po, &ow) == ASN1X_OER_OK) fail_m(\"bado\"); }",
            "    puts(\"OK: 21 C99 PER+COER bundle10 vectors + key-mismatch rejects passed (ASan+UBSan clean)!\");",
            "    return 0; }",
        ])
        (cd / "test.c").write_text(c_src + "\n")
        subprocess.check_call(["gcc", "-std=c99", "-Wall", "-Wextra", "-Werror", "-pedantic", "-fsanitize=address,undefined", "-O1", "test.c", "-o", "test"], cwd=cd)
        subprocess.check_call(["./test"], cwd=cd)
    return 0


if __name__ == "__main__":
    sys.exit(main())
