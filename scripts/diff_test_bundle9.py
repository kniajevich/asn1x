#!/usr/bin/env python3
"""Differential test: PER fragmentation >=16384, NumericString, FROM(...), SET/SET OF vs pycrate."""

import importlib.util
import pathlib
import shutil
import subprocess
import sys
import tempfile

from pycrate_asn1c.asnproc import GLOBAL, PycrateGenerator, compile_text, generate_modules

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIXTURE = ROOT / "tests" / "fixtures" / "bundle9.asn"
C_PER = ROOT / "runtime" / "c" / "asn1x_per.h"
C_OER = ROOT / "runtime" / "c" / "asn1x_oer.h"


def pat_bytes(n: int) -> bytes:
    return bytes(((i * 37 + 13) & 0xFF) for i in range(n))


def pat_bits(bit_len: int) -> tuple[bytes, int]:
    nbytes = (bit_len + 7) // 8
    raw = bytearray(pat_bytes(nbytes))
    unused = nbytes * 8 - bit_len
    if unused and nbytes:
        raw[-1] &= (0xFF << unused) & 0xFF
    return bytes(raw), bit_len


def bits_to_pyc(data: bytes, bit_len: int) -> tuple[int, int]:
    if bit_len == 0:
        return (0, 0)
    unused = ((bit_len + 7) // 8) * 8 - bit_len
    return (int.from_bytes(data, "big") >> unused, bit_len)


def enc3(obj, val) -> tuple[bytes, bytes, bytes]:
    obj.set_val(dict(val) if isinstance(val, dict) else (list(val) if isinstance(val, list) else val))
    u = obj.to_uper()
    obj.set_val(dict(val) if isinstance(val, dict) else (list(val) if isinstance(val, list) else val))
    a = obj.to_aper()
    obj.set_val(dict(val) if isinstance(val, dict) else (list(val) if isinstance(val, list) else val))
    o = obj.to_coer()
    return u, a, o


def main() -> int:
    asn_src = FIXTURE.read_text(encoding="utf-8")
    gen_per_rs = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen", str(FIXTURE)], cwd=ROOT, text=True)
    gen_oer_rs = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen-oer", str(FIXTURE)], cwd=ROOT, text=True)
    gen_per_h = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen-c", str(FIXTURE)], cwd=ROOT, text=True)
    gen_oer_h = subprocess.check_output(["cargo", "run", "--quiet", "-p", "asn1-cli", "--", "gen-c-oer", str(FIXTURE)], cwd=ROOT, text=True)

    big_oct_lens = [0, 16383, 16384, 20000, 65536, 65537]
    med_oct_lens = [0, 16384, 20000]
    big_bit_lens = [0, 16383, 16384, 20000, 65536, 65537]
    big_utf_lens = [0, 16383, 16384, 20000]
    pin_vals = ["0", "1234 5678", "9876543210", "0000000000000000"]
    hex_vals = ["00", "DEADBEEF", "09AF", "123456"]
    set_msgs = [
        {"flag": True, "count": 42, "pin": "1234"},
        {"flag": False, "count": 255, "pin": "98 76"},
    ]
    flag_sets = [[], [7], [0, 1, 5, 10, 15]]

    with tempfile.TemporaryDirectory() as tmp:
        tp = pathlib.Path(tmp)
        vec = tp / "vec"
        vec.mkdir()

        def save(tag: str, u: bytes, a: bytes, o: bytes) -> str:
            (vec / f"{tag}.u").write_bytes(u)
            (vec / f"{tag}.a").write_bytes(a)
            (vec / f"{tag}.o").write_bytes(o)
            return str(vec / tag)

        py_mod_path = tp / "bundle9_pycrate.py"
        GLOBAL.clear()
        compile_text(text=asn_src)
        generate_modules(PycrateGenerator, str(py_mod_path))
        spec = importlib.util.spec_from_file_location("bundle9_pycrate", py_mod_path)
        py_mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(py_mod)
        m9 = py_mod.Bundle9Demo

        # Diagnostic for unsorted SET OF in pycrate COER.
        _, _, diag_o = enc3(m9.FlagSet, [10, 1, 5])
        print(f"[diag FlagSet unsorted] pycrate COER([10,1,5])={diag_o.hex().upper()}")

        per_rs, oer_rs, c_calls = [], [], []
        count = 0

        def add_chk(label: str, tag: str, rs_p: str, rs_o: str, c_stmt: str) -> None:
            nonlocal count
            count += 1
            per_rs.append(rs_p)
            oer_rs.append(rs_o)
            c_calls.append(f"    /* {label} ({tag}) */\n    {c_stmt}")

        for n in big_oct_lens:
            data = pat_bytes(n)
            u, a, o = enc3(m9.BigOctet, data)
            p = save(f"bo_{n}", u, a, o)
            print(f"[BigOctet/{n}] UPER={len(u)}B APER={len(a)}B COER={len(o)}B")
            add_chk(
                f"BigOctet/{n}", f"bo_{n}",
                f'chk_per!(BigOctet, BigOctet(pat({n})), "{p}");',
                f'chk_oer!(BigOctet, BigOctet(pat({n})), "{p}");',
                f'chk_bo("{p}", {n}U);',
            )

        for n in med_oct_lens:
            data = pat_bytes(n)
            u, a, o = enc3(m9.MedOctet, data)
            p = save(f"mo_{n}", u, a, o)
            print(f"[MedOctet/{n}] UPER={len(u)}B APER={len(a)}B COER={len(o)}B")
            add_chk(
                f"MedOctet/{n}", f"mo_{n}",
                f'chk_per!(MedOctet, MedOctet(pat({n})), "{p}");',
                f'chk_oer!(MedOctet, MedOctet(pat({n})), "{p}");',
                f'chk_mo("{p}", {n}U);',
            )

        for bl in big_bit_lens:
            raw, _ = pat_bits(bl)
            u, a, o = enc3(m9.BigBits, bits_to_pyc(raw, bl))
            p = save(f"bb_{bl}", u, a, o)
            print(f"[BigBits/{bl}] UPER={len(u)}B APER={len(a)}B COER={len(o)}B")
            add_chk(
                f"BigBits/{bl}", f"bb_{bl}",
                f'chk_per!(BigBits, BigBits(pat_bits({bl})), "{p}");',
                f'chk_oer!(BigBits, BigBits(pat_bits({bl})), "{p}");',
                f'chk_bb("{p}", {bl}U);',
            )

        for n in big_utf_lens:
            s = "A" * n
            u, a, o = enc3(m9.BigUtf8, s)
            p = save(f"bu_{n}", u, a, o)
            print(f"[BigUtf8/{n}] UPER={len(u)}B APER={len(a)}B COER={len(o)}B")
            add_chk(
                f"BigUtf8/{n}", f"bu_{n}",
                f'chk_per!(BigUtf8, BigUtf8("A".repeat({n})), "{p}");',
                f'chk_oer!(BigUtf8, BigUtf8("A".repeat({n})), "{p}");',
                f'chk_bu("{p}", {n}U);',
            )

        for i, s in enumerate(pin_vals):
            u, a, o = enc3(m9.Pin, s)
            p = save(f"pin_{i}", u, a, o)
            print(f"[Pin/{s}] UPER={u.hex().upper()} APER={a.hex().upper()} COER={o.hex().upper()}")
            add_chk(
                f"Pin/{s}", f"pin_{i}",
                f'chk_per!(Pin, Pin("{s}".to_owned()), "{p}");',
                f'chk_oer!(Pin, Pin("{s}".to_owned()), "{p}");',
                f'chk_pin("{p}", "{s}", {len(s)}U);',
            )

        for i, s in enumerate(hex_vals):
            u, a, o = enc3(m9.Hex, s)
            p = save(f"hex_{i}", u, a, o)
            print(f"[Hex/{s}] UPER={u.hex().upper()} APER={a.hex().upper()} COER={o.hex().upper()}")
            add_chk(
                f"Hex/{s}", f"hex_{i}",
                f'chk_per!(Hex, Hex("{s}".to_owned()), "{p}");',
                f'chk_oer!(Hex, Hex("{s}".to_owned()), "{p}");',
                f'chk_hex("{p}", "{s}", {len(s)}U);',
            )

        for i, sm in enumerate(set_msgs):
            u, a, o = enc3(m9.SetMsg, sm)
            p = save(f"sm_{i}", u, a, o)
            fl = "true" if sm["flag"] else "false"
            pn = sm["pin"]
            print(f"[SetMsg/{i}] UPER={u.hex().upper()} APER={a.hex().upper()} COER={o.hex().upper()}")
            add_chk(
                f"SetMsg/{i}", f"sm_{i}",
                f'chk_per!(SetMsg, SetMsg {{ flag: {fl}, count: {sm["count"]}, pin: Pin("{pn}".to_owned()) }}, "{p}");',
                f'chk_oer!(SetMsg, SetMsg {{ flag: {fl}, count: {sm["count"]}, pin: Pin("{pn}".to_owned()) }}, "{p}");',
                f'chk_sm("{p}", {fl}, {sm["count"]}, "{pn}", {len(pn)}U);',
            )

        for i, fs in enumerate(flag_sets):
            u, a, o = enc3(m9.FlagSet, fs)
            p = save(f"fs_{i}", u, a, o)
            rs_vec = "vec![" + ", ".join(str(x) for x in fs) + "]"
            c_arr = "{" + ", ".join(str(x) for x in (fs if fs else [0])) + "}"
            print(f"[FlagSet/{i}] UPER={u.hex().upper()} APER={a.hex().upper()} COER={o.hex().upper()}")
            add_chk(
                f"FlagSet/{i}", f"fs_{i}",
                f'chk_per!(FlagSet, FlagSet({rs_vec}), "{p}");',
                f'chk_oer!(FlagSet, FlagSet({rs_vec}), "{p}");',
                f'{{ const int64_t xs[] = {c_arr}; chk_fs("{p}", xs, {len(fs)}U); }}',
            )

        # Negative charset checks
        per_rs.append('    { let mut b = [0u8; 64]; let mut bw = BitWriter::new(&mut b); assert!(Pin("12A4".to_owned()).encode(&mut bw, EncodingRule::Uper).is_err()); }')
        per_rs.append('    { let mut b = [0u8; 64]; let mut bw = BitWriter::new(&mut b); assert!(Hex("DEADg0".to_owned()).encode(&mut bw, EncodingRule::Uper).is_err()); }')
        oer_rs.append('    { let mut b = [0u8; 64]; let mut ow = OerWriter::new(&mut b); assert!(Pin("12A4".to_owned()).encode_oer(&mut ow).is_err()); }')
        oer_rs.append('    { let mut b = [0u8; 64]; let mut ow = OerWriter::new(&mut b); assert!(Hex("DEADg0".to_owned()).encode_oer(&mut ow).is_err()); }')

        h1 = tp / "rs_per"
        (h1 / "src").mkdir(parents=True)
        (h1 / "Cargo.toml").write_text(f'[package]\nname="b9p"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nasn1-codec-core={{path="{ROOT / "crates" / "asn1-codec-core"}"}}\n')
        (h1 / "src" / "gen.rs").write_text(gen_per_rs)
        (h1 / "src" / "main.rs").write_text(
            "mod gen; use gen::*; use asn1_codec_core::{BitReader, BitWriter, EncodingRule};\n"
            "fn pat(n: usize) -> Vec<u8> { (0..n).map(|i| ((i * 37 + 13) & 0xFF) as u8).collect() }\n"
            "fn pat_bits(bl: usize) -> (Vec<u8>, usize) {\n"
            "    let nb = (bl + 7) / 8; let mut v = pat(nb); let u = nb * 8 - bl;\n"
            "    if u > 0 && nb > 0 { v[nb - 1] &= (0xFFu16 << u) as u8; } (v, bl)\n}"
            "\nmacro_rules! chk_per { ($ty:ident, $exp:expr, $p:expr) => {{ let exp = $exp;\n"
            "    for (rn, r, ext) in [(\"UPER\", EncodingRule::Uper, \".u\"), (\"APER\", EncodingRule::Aper, \".a\")] {\n"
            "        let rf = std::fs::read(format!(\"{}{ext}\", $p)).unwrap();\n"
            "        let mut b = vec![0u8; rf.len() + 1024]; let mut bw = BitWriter::new(&mut b);\n"
            "        exp.encode(&mut bw, r).unwrap(); let enc = bw.finish().unwrap();\n"
            "        assert_eq!(enc, rf.as_slice(), \"{} {rn} enc len {} vs {}\", $p, enc.len(), rf.len());\n"
            "        let mut br = BitReader::new(&rf); let dec = $ty::decode(&mut br, r).unwrap();\n"
            "        assert_eq!(dec, exp, \"{} {rn} dec mismatch\", $p);\n    }\n}}; }\n"
            "fn main() {\n" + "\n".join(per_rs) + f"\n    println!(\"OK: {count * 2} Rust PER bundle9 vectors + charset rejects passed!\");\n}}\n"
        )
        subprocess.check_call(["cargo", "run", "--quiet"], cwd=h1)

        h2 = tp / "rs_oer"
        (h2 / "src").mkdir(parents=True)
        (h2 / "Cargo.toml").write_text(f'[package]\nname="b9o"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nasn1-oer={{path="{ROOT / "crates" / "asn1-oer"}"}}\n')
        (h2 / "src" / "gen.rs").write_text(gen_oer_rs)
        (h2 / "src" / "main.rs").write_text(
            "mod gen; use gen::*; use asn1_oer::{OerReader, OerWriter};\n"
            "fn pat(n: usize) -> Vec<u8> { (0..n).map(|i| ((i * 37 + 13) & 0xFF) as u8).collect() }\n"
            "fn pat_bits(bl: usize) -> (Vec<u8>, usize) {\n"
            "    let nb = (bl + 7) / 8; let mut v = pat(nb); let u = nb * 8 - bl;\n"
            "    if u > 0 && nb > 0 { v[nb - 1] &= (0xFFu16 << u) as u8; } (v, bl)\n}"
            "\nmacro_rules! chk_oer { ($ty:ident, $exp:expr, $p:expr) => {{ let exp = $exp;\n"
            "    let rf = std::fs::read(format!(\"{}.o\", $p)).unwrap();\n"
            "    let mut b = vec![0u8; rf.len() + 1024]; let mut ow = OerWriter::new(&mut b);\n"
            "    exp.encode_oer(&mut ow).unwrap(); let enc = ow.finish();\n"
            "    assert_eq!(enc, rf.as_slice(), \"{} COER enc len {} vs {}\", $p, enc.len(), rf.len());\n"
            "    let mut or_ = OerReader::new(&rf); let dec = $ty::decode_oer(&mut or_).unwrap();\n"
            "    assert_eq!(dec, exp, \"{} COER dec mismatch\", $p);\n}}; }\n"
            "fn main() {\n" + "\n".join(oer_rs) + f"\n    println!(\"OK: {count} Rust COER bundle9 vectors + charset rejects passed!\");\n}}\n"
        )
        subprocess.check_call(["cargo", "run", "--quiet"], cwd=h2)

        cd = tp / "c_b9"
        cd.mkdir()
        shutil.copy2(C_PER, cd / "asn1x_per.h")
        shutil.copy2(C_OER, cd / "asn1x_oer.h")
        (cd / "b9_per.h").write_text(gen_per_h)
        (cd / "b9_oer.h").write_text(gen_oer_h)
        c_src = "\n".join([
            "#include <stdio.h>",
            "#include <stdlib.h>",
            "#include <string.h>",
            "#include \"b9_per.h\"",
            "#include \"b9_oer.h\"",
            "static uint8_t g_enc[80000];", "static uint8_t g_ref[80000];", "static char g_path[512];",
            "static BigOctet_t g_bo, g_bo_d;", "static BigOctet_oer_t g_bo_o, g_bo_od;",
            "static MedOctet_t g_mo, g_mo_d;", "static MedOctet_oer_t g_mo_o, g_mo_od;",
            "static BigBits_t g_bb, g_bb_d;", "static BigBits_oer_t g_bb_o, g_bb_od;",
            "static BigUtf8_t g_bu, g_bu_d;", "static BigUtf8_oer_t g_bu_o, g_bu_od;",
            "static size_t rd_bin(const char *base, const char *ext) {",
            "    snprintf(g_path, sizeof(g_path), \"%s%s\", base, ext);",
            "    FILE *f = fopen(g_path, \"rb\"); if (!f) { fprintf(stderr, \"fopen %s\n\", g_path); exit(1); }",
            "    size_t n = fread(g_ref, 1U, sizeof(g_ref), f); fclose(f); return n; }",
            "static void fill_pat(uint8_t *d, size_t n) { for (size_t i = 0U; i < n; i++) d[i] = (uint8_t)((i * 37U + 13U) & 0xFFU); }",
            "static void fill_bits(uint8_t *d, size_t bl) {",
            "    size_t nb = (bl + 7U) / 8U, u = nb * 8U - bl; fill_pat(d, nb);",
            "    if (u > 0U && nb > 0U) d[nb - 1U] &= (uint8_t)((0xFFU << u) & 0xFFU); }",
            "static void fail_m(const char *b, const char *rn, const char *w) { fprintf(stderr, \"C %s %s %s\n\", b, rn, w); exit(1); }",
            "#define CHK_PER(T, fn, p, v, vd, cmp) do { \\",
            "    const char *_ex[2] = {\".u\", \".a\"}; asn1x_rule_t _rl[2] = {ASN1X_UPER, ASN1X_APER}; const char *_rn[2] = {\"UPER\", \"APER\"}; \\",
            "    for (int _k = 0; _k < 2; _k++) { size_t _n = rd_bin(p, _ex[_k]), _el = 0U; \\",
            "        asn1x_bitwriter_t _w; asn1x_bw_init(&_w, g_enc, sizeof(g_enc)); \\",
            "        if (fn##_encode(&(v), &_w, _rl[_k]) != ASN1X_OK || asn1x_bw_finish(&_w, &_el) != ASN1X_OK || _el != _n || memcmp(g_enc, g_ref, _n) != 0) fail_m(p, _rn[_k], \"enc\"); \\",
            "        memset(&(vd), 0, sizeof(vd)); asn1x_bitreader_t _r; asn1x_br_init(&_r, g_ref, _n); \\",
            "        if (fn##_decode(&(vd), &_r, _rl[_k]) != ASN1X_OK || !(cmp)) fail_m(p, _rn[_k], \"dec\"); } } while (0)",
            "#define CHK_OER(T, fn, p, v, vd, cmp) do { size_t _n = rd_bin(p, \".o\"); \\",
            "    asn1x_oer_writer_t _w; asn1x_ow_init(&_w, g_enc, sizeof(g_enc)); \\",
            "    if (fn##_oer_encode(&(v), &_w) != ASN1X_OER_OK || _w.pos != _n || memcmp(g_enc, g_ref, _n) != 0) fail_m(p, \"COER\", \"enc\"); \\",
            "    memset(&(vd), 0, sizeof(vd)); asn1x_oer_reader_t _r; asn1x_or_init(&_r, g_ref, _n); \\",
            "    if (fn##_oer_decode(&(vd), &_r) != ASN1X_OER_OK || !(cmp)) fail_m(p, \"COER\", \"dec\"); } while (0)",
            "static void chk_bo(const char *p, size_t n) {",
            "    fill_pat(g_bo.data, n); g_bo.len = n; fill_pat(g_bo_o.data, n); g_bo_o.len = n;",
            "    CHK_PER(BigOctet_t, BigOctet, p, g_bo, g_bo_d, g_bo_d.len == n && memcmp(g_bo_d.data, g_bo.data, n) == 0);",
            "    CHK_OER(BigOctet_oer_t, BigOctet, p, g_bo_o, g_bo_od, g_bo_od.len == n && memcmp(g_bo_od.data, g_bo_o.data, n) == 0); }",
            "static void chk_mo(const char *p, size_t n) {",
            "    fill_pat(g_mo.data, n); g_mo.len = n; fill_pat(g_mo_o.data, n); g_mo_o.len = n;",
            "    CHK_PER(MedOctet_t, MedOctet, p, g_mo, g_mo_d, g_mo_d.len == n && memcmp(g_mo_d.data, g_mo.data, n) == 0);",
            "    CHK_OER(MedOctet_oer_t, MedOctet, p, g_mo_o, g_mo_od, g_mo_od.len == n && memcmp(g_mo_od.data, g_mo_o.data, n) == 0); }",
            "static void chk_bb(const char *p, size_t bl) { size_t nb = (bl + 7U) / 8U;",
            "    fill_bits(g_bb.data, bl); g_bb.bit_len = bl; fill_bits(g_bb_o.data, bl); g_bb_o.bit_len = bl;",
            "    CHK_PER(BigBits_t, BigBits, p, g_bb, g_bb_d, g_bb_d.bit_len == bl && memcmp(g_bb_d.data, g_bb.data, nb) == 0);",
            "    CHK_OER(BigBits_oer_t, BigBits, p, g_bb_o, g_bb_od, g_bb_od.bit_len == bl && memcmp(g_bb_od.data, g_bb_o.data, nb) == 0); }",
            "static void chk_bu(const char *p, size_t n) {",
            "    memset(g_bu.data, 'A', n); g_bu.len = n; memset(g_bu_o.data, 'A', n); g_bu_o.len = n;",
            "    CHK_PER(BigUtf8_t, BigUtf8, p, g_bu, g_bu_d, g_bu_d.len == n && memcmp(g_bu_d.data, g_bu.data, n) == 0);",
            "    CHK_OER(BigUtf8_oer_t, BigUtf8, p, g_bu_o, g_bu_od, g_bu_od.len == n && memcmp(g_bu_od.data, g_bu_o.data, n) == 0); }",
            "static void chk_pin(const char *p, const char *s, size_t n) {",
            "    Pin_t v, d; memcpy(v.data, s, n); v.len = n; Pin_oer_t vo, do_; memcpy(vo.data, s, n); vo.len = n;",
            "    CHK_PER(Pin_t, Pin, p, v, d, d.len == n && memcmp(d.data, s, n) == 0);",
            "    CHK_OER(Pin_oer_t, Pin, p, vo, do_, do_.len == n && memcmp(do_.data, s, n) == 0); }",
            "static void chk_hex(const char *p, const char *s, size_t n) {",
            "    Hex_t v, d; memcpy(v.data, s, n); v.len = n; Hex_oer_t vo, do_; memcpy(vo.data, s, n); vo.len = n;",
            "    CHK_PER(Hex_t, Hex, p, v, d, d.len == n && memcmp(d.data, s, n) == 0);",
            "    CHK_OER(Hex_oer_t, Hex, p, vo, do_, do_.len == n && memcmp(do_.data, s, n) == 0); }",
            "static void chk_sm(const char *p, bool fl, int64_t cnt, const char *s, size_t n) {",
            "    SetMsg_t v, d; memset(&v, 0, sizeof(v)); v.flag = fl; v.count = cnt; memcpy(v.pin.data, s, n); v.pin.len = n;",
            "    SetMsg_oer_t vo, do_; memset(&vo, 0, sizeof(vo)); vo.flag = fl; vo.count = cnt; memcpy(vo.pin.data, s, n); vo.pin.len = n;",
            "    CHK_PER(SetMsg_t, SetMsg, p, v, d, d.flag == fl && d.count == cnt && d.pin.len == n && memcmp(d.pin.data, s, n) == 0);",
            "    CHK_OER(SetMsg_oer_t, SetMsg, p, vo, do_, do_.flag == fl && do_.count == cnt && do_.pin.len == n && memcmp(do_.pin.data, s, n) == 0); }",
            "static void chk_fs(const char *p, const int64_t *xs, size_t n) {",
            "    FlagSet_t v, d; memset(&v, 0, sizeof(v)); v.len = n; for (size_t i = 0U; i < n; i++) v.items[i] = xs[i];",
            "    FlagSet_oer_t vo, do_; memset(&vo, 0, sizeof(vo)); vo.len = n; for (size_t i = 0U; i < n; i++) vo.items[i] = xs[i];",
            "    CHK_PER(FlagSet_t, FlagSet, p, v, d, d.len == n && (n == 0U || memcmp(d.items, xs, n * sizeof(int64_t)) == 0));",
            "    CHK_OER(FlagSet_oer_t, FlagSet, p, vo, do_, do_.len == n && (n == 0U || memcmp(do_.items, xs, n * sizeof(int64_t)) == 0)); }",
            "static void t_neg(void) {",
            "    uint8_t b[64]; asn1x_bitwriter_t w; asn1x_oer_writer_t ow;",
            "    Pin_t badp; memcpy(badp.data, \"12A4\", 4U); badp.len = 4U; asn1x_bw_init(&w, b, sizeof(b)); if (Pin_encode(&badp, &w, ASN1X_UPER) == ASN1X_OK) exit(1);",
            "    Hex_t badh; memcpy(badh.data, \"DEADg0\", 6U); badh.len = 6U; asn1x_bw_init(&w, b, sizeof(b)); if (Hex_encode(&badh, &w, ASN1X_UPER) == ASN1X_OK) exit(1);",
            "    Pin_oer_t badpo; memcpy(badpo.data, \"12A4\", 4U); badpo.len = 4U; asn1x_ow_init(&ow, b, sizeof(b)); if (Pin_oer_encode(&badpo, &ow) == ASN1X_OER_OK) exit(1);",
            "    Hex_oer_t badho; memcpy(badho.data, \"DEADg0\", 6U); badho.len = 6U; asn1x_ow_init(&ow, b, sizeof(b)); if (Hex_oer_encode(&badho, &ow) == ASN1X_OER_OK) exit(1); }",
            "int main(void) {",
            "\n".join(c_calls),
            "    t_neg();",
            f"    puts(\"OK: {count * 3} C99 PER+COER bundle9 vectors + charset rejects passed (ASan+UBSan clean)!\");",
            "    return 0; }",
        ])
        (cd / "test.c").write_text(c_src + "\n")
        subprocess.check_call(["gcc", "-std=c99", "-Wall", "-Wextra", "-Werror", "-pedantic", "-fsanitize=address,undefined", "-O1", "test.c", "-o", "test"], cwd=cd)
        subprocess.check_call(["./test"], cwd=cd)
    return 0


if __name__ == "__main__":
    sys.exit(main())
