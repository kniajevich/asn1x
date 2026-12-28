#!/usr/bin/env python3
"""Differential & smoke test for Bundle 11:
  - multi-file IMPORTS resolution (reverse order, -I dir, unused pruning, imported CLASS + WITH SYNTAX)
  - recursive types (self-rec SEQUENCE, recursive CHOICE, SEQUENCE OF tree, mutual recursion Alpha<->Beta)
  - recursion depth-limit rejection (ASN1X_MAX_DEPTH) in Rust and strict ISO C99 (ASan+UBSan)
  - ETSI ITS (CAM/DENM) and 3GPP (NGAP/RRC) smoke tests against pycrate (UPER/APER/COER)
"""

import importlib.util
import pathlib
import subprocess
import sys
import tempfile

from pycrate_asn1c.asnproc import GLOBAL, PycrateGenerator, compile_text, generate_modules

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIXTURES = ROOT / "tests" / "fixtures"
ASN1X_BIN = None
C_INC_PER = next(ROOT.rglob("asn1x_per.h")).parent
C_INC_OER = next(ROOT.rglob("asn1x_oer.h")).parent


def run(cmd, cwd=None, check=True):
    res = subprocess.run(cmd, cwd=cwd, text=True, capture_output=True)
    if check and res.returncode != 0:
        print(f"COMMAND FAILED: {' '.join(map(str, cmd))}", file=sys.stderr)
        print("STDOUT:", res.stdout, file=sys.stderr)
        print("STDERR:", res.stderr, file=sys.stderr)
        sys.exit(1)
    return res


def gen(subcmd, *args):
    return run([str(ASN1X_BIN), subcmd, *map(str, args)]).stdout


def compile_pycrate(texts, out_py):
    GLOBAL.clear()
    compile_text(texts)
    generate_modules(PycrateGenerator, str(out_py))
    spec = importlib.util.spec_from_file_location(out_py.stem, out_py)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def enc_py(mod, tname, val, rule):
    obj = getattr(mod, tname.replace("-", "_"))
    obj.set_val(val)
    if rule == "uper":
        return obj.to_uper().hex().upper()
    if rule == "aper":
        return obj.to_aper().hex().upper()
    return obj.to_coer().hex().upper()


def main():
    global ASN1X_BIN
    run(["cargo", "build", "-p", "asn1-cli", "--quiet"], cwd=ROOT)
    for cand in (ROOT / "target" / "debug" / "asn1-cli", ROOT / "target" / "debug" / "asn1x"):
        if cand.exists():
            ASN1X_BIN = cand
            break
    assert ASN1X_BIN is not None, "compiled asn1-cli binary not found in target/debug"

    f_common = FIXTURES / "bundle11_common.asn"
    f_main = FIXTURES / "bundle11_main.asn"
    f_etsi_c = FIXTURES / "bundle11_etsi_common.asn"
    f_smoke = FIXTURES / "bundle11_etsi_3gpp_smoke.asn"

    # 1. Verify multi-file IMPORTS resolution equivalence & pruning
    rs_rev = gen("gen", f_main, f_common, "--root", "Bundle11-Main")
    rs_inc = gen("gen", f_main, "-I", FIXTURES)
    assert rs_rev == rs_inc, "reverse-order and -I resolution outputs must match"
    assert "UnusedCommon" not in rs_rev, "unused imported-module type should be pruned"
    assert "pub enum EnvelopeBody" in rs_rev, "imported CLASS WITH SYNTAX open type missing"
    assert "pub next: Option<Box<Node>>" in rs_rev, "Node.next must be Box<Node>"
    assert "pub children: Vec<TreeNode>" in rs_rev, "TreeNode.children stays Vec<TreeNode>"
    assert "ASN1X_MAX_DEPTH" in rs_rev, "depth guard constant missing"
    print("IMPORTS resolution & pruning: OK")

    c_per_main = gen("gen-c", f_main, "-I", FIXTURES)
    rs_oer_main = gen("gen-oer", f_main, "-I", FIXTURES)
    c_oer_main = gen("gen-c-oer", f_main, "-I", FIXTURES)

    rs_per_etsi = gen("gen", f_smoke, "-I", FIXTURES, "--root", "ETSI-ITS-Smoke")
    c_per_etsi = gen("gen-c", f_smoke, "-I", FIXTURES, "--root", "ETSI-ITS-Smoke")
    rs_oer_etsi = gen("gen-oer", f_smoke, "-I", FIXTURES, "--root", "ETSI-ITS-Smoke")
    c_oer_etsi = gen("gen-c-oer", f_smoke, "-I", FIXTURES, "--root", "ETSI-ITS-Smoke")

    rs_per_ngap = gen("gen", f_smoke, "--root", "NGAP-RRC-Smoke")
    c_per_ngap = gen("gen-c", f_smoke, "--root", "NGAP-RRC-Smoke")
    rs_oer_ngap = gen("gen-oer", f_smoke, "--root", "NGAP-RRC-Smoke")
    c_oer_ngap = gen("gen-c-oer", f_smoke, "--root", "NGAP-RRC-Smoke")

    with tempfile.TemporaryDirectory() as td:
        td = pathlib.Path(td)
        # 2. Compute reference vectors via pycrate
        py_b11 = compile_pycrate([f_common.read_text(), f_main.read_text()], td / "py_b11.py")
        m_main = py_b11.Bundle11_Main

        # Workaround for pycrate_asn1rt bug in SEQ_OF.__to_per_cont (shared _cont across recursion)
        tree_ref_asn = """
        TreeRef DEFINITIONS AUTOMATIC TAGS ::= BEGIN
        TreeL2 ::= SEQUENCE { label IA5String (SIZE (1..16)), children SEQUENCE (SIZE (0..4)) OF INTEGER (0..0) }
        TreeL1 ::= SEQUENCE { label IA5String (SIZE (1..16)), children SEQUENCE (SIZE (0..4)) OF TreeL2 }
        TreeL0 ::= SEQUENCE { label IA5String (SIZE (1..16)), children SEQUENCE (SIZE (0..4)) OF TreeL1 }
        END
        """
        py_tree = compile_pycrate([tree_ref_asn], td / "py_tree.py")
        m_tree = py_tree.TreeRef

        node_val = lambda: {"value": 10, "status": "ok", "next": {"value": 20, "status": "warn", "next": {"value": 30, "status": "fail"}}}
        expr_val = lambda: ("neg", ("neg", ("lit", 42)))
        tree_val = lambda: {"label": "root", "children": [{"label": "c1", "children": []}, {"label": "c2", "children": [{"label": "leaf", "children": []}]}]}
        alpha_val = lambda: {"id": 5, "beta": {"flag": True, "alpha": {"id": 9}}}
        env_node = lambda: {"id": 1, "body": ("Node", {"value": 7, "status": "warn"})}
        env_stat = lambda: {"id": 2, "body": ("Status", "fail")}

        vecs = {
            "node_uper": enc_py(m_main, "Node", node_val(), "uper"),
            "node_aper": enc_py(m_main, "Node", node_val(), "aper"),
            "node_coer": enc_py(m_main, "Node", node_val(), "coer"),
            "expr_uper": enc_py(m_main, "Expr", expr_val(), "uper"),
            "expr_aper": enc_py(m_main, "Expr", expr_val(), "aper"),
            "expr_coer": enc_py(m_main, "Expr", expr_val(), "coer"),
            "tree_uper": enc_py(m_tree, "TreeL0", tree_val(), "uper"),
            "tree_aper": enc_py(m_tree, "TreeL0", tree_val(), "aper"),
            "tree_coer": enc_py(m_tree, "TreeL0", tree_val(), "coer"),
            "alpha_uper": enc_py(m_main, "Alpha", alpha_val(), "uper"),
            "alpha_aper": enc_py(m_main, "Alpha", alpha_val(), "aper"),
            "alpha_coer": enc_py(m_main, "Alpha", alpha_val(), "coer"),
            "envn_uper": enc_py(m_main, "Envelope", env_node(), "uper"),
            "envn_aper": enc_py(m_main, "Envelope", env_node(), "aper"),
            "envn_coer": enc_py(m_main, "Envelope", env_node(), "coer"),
            "envs_uper": enc_py(m_main, "Envelope", env_stat(), "uper"),
            "envs_aper": enc_py(m_main, "Envelope", env_stat(), "aper"),
            "envs_coer": enc_py(m_main, "Envelope", env_stat(), "coer"),
        }

        py_smoke = compile_pycrate([f_etsi_c.read_text(), f_smoke.read_text()], td / "py_smoke.py")
        m_etsi = py_smoke.ETSI_ITS_Smoke
        m_ngap = py_smoke.NGAP_RRC_Smoke
        cam_val = lambda: {"header": {"protocolVersion": 2, "messageID": 2, "stationID": 123456}, "genDeltaTime": 5555, "refPos": {"latitude": 523702160, "longitude": 48951680}, "highFreq": {"heading": 1800, "speed": 500, "accelerationControl": (0b1010000, 7)}}
        denm_val = lambda: {"header": {"protocolVersion": 2, "messageID": 1, "stationID": 42}, "eventPosition": {"latitude": -100, "longitude": 200}, "eventType": {"causeCode": 3, "subCauseCode": 1}, "validityDuration": 3600}
        ngap_val = lambda: {"protocolIEs": [{"id": 10, "criticality": "reject", "value": ("AMF-UE-NGAP-ID", 9876543210)}, {"id": 85, "criticality": "reject", "value": ("RAN-UE-NGAP-ID", 777)}, {"id": 15, "criticality": "ignore", "value": ("RRC-EstablishCause", "mo-Data")}]}
        rrc_val = lambda: ("RRC-EstablishCause", "emergency")

        vecs["cam_uper"] = enc_py(m_etsi, "CAM-PDU", cam_val(), "uper")
        vecs["cam_coer"] = enc_py(m_etsi, "CAM-PDU", cam_val(), "coer")
        vecs["denm_uper"] = enc_py(m_etsi, "DENM-PDU", denm_val(), "uper")
        vecs["denm_coer"] = enc_py(m_etsi, "DENM-PDU", denm_val(), "coer")
        vecs["ngap_uper"] = enc_py(m_ngap, "NGAP-InitialUEMessage", ngap_val(), "uper")
        vecs["ngap_coer"] = enc_py(m_ngap, "NGAP-InitialUEMessage", ngap_val(), "coer")
        vecs["rrc_uper"] = enc_py(m_ngap, "RRC-Container", rrc_val(), "uper")
        vecs["rrc_coer"] = enc_py(m_ngap, "RRC-Container", rrc_val(), "coer")

        # 3. Compile & run Rust verification crate
        src_dir = td / "src"
        src_dir.mkdir()
        (td / "Cargo.toml").write_text(
            '[package]\nname = "b11_check"\nversion = "0.1.0"\nedition = "2021"\n'
            f'[dependencies]\nasn1-codec-core = {{ path = "{ROOT / "crates" / "asn1-codec-core"}" }}\n'
            f'asn1-oer = {{ path = "{ROOT / "crates" / "asn1-oer"}" }}\n'
        )
        (src_dir / "main_per.rs").write_text(rs_rev)
        (src_dir / "main_oer.rs").write_text(rs_oer_main)
        (src_dir / "etsi_per.rs").write_text(rs_per_etsi)
        (src_dir / "etsi_oer.rs").write_text(rs_oer_etsi)
        (src_dir / "ngap_per.rs").write_text(rs_per_ngap)
        (src_dir / "ngap_oer.rs").write_text(rs_oer_ngap)

        rs_main = f'''mod main_per; mod main_oer; mod etsi_per; mod etsi_oer; mod ngap_per; mod ngap_oer;
use asn1_codec_core::{{BitReader, BitWriter, EncodingRule}};
use asn1_oer::{{OerReader, OerWriter}};
fn hex(b: &[u8]) -> String {{ b.iter().map(|x| format!("{{x:02X}}")).collect() }}
fn unhex(s: &str) -> Vec<u8> {{ (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i+2], 16).unwrap()).collect() }}
fn chk_per<T: std::fmt::Debug + PartialEq>(name: &str, v: &T, exp: &str, rule: EncodingRule, enc: fn(&T, &mut BitWriter<'_>, EncodingRule) -> Result<(), asn1_codec_core::CodecError>, dec: fn(&mut BitReader<'_>, EncodingRule) -> Result<T, asn1_codec_core::CodecError>) {{
    let mut buf = vec![0u8; 4096]; let mut w = BitWriter::new(&mut buf); enc(v, &mut w, rule).unwrap(); let got = hex(w.finish().unwrap());
    assert_eq!(got, exp, "{{name}} encode mismatch");
    let raw = unhex(exp); let mut r = BitReader::new(&raw); let d = dec(&mut r, rule).unwrap(); assert_eq!(&d, v, "{{name}} decode mismatch");
}}
fn chk_oer<T: std::fmt::Debug + PartialEq>(name: &str, v: &T, exp: &str, enc: fn(&T, &mut OerWriter<'_>) -> Result<(), asn1_oer::OerError>, dec: fn(&mut OerReader<'_>) -> Result<T, asn1_oer::OerError>) {{
    let mut buf = vec![0u8; 4096]; let mut w = OerWriter::new(&mut buf); enc(v, &mut w).unwrap(); let got = hex(w.finish());
    assert_eq!(got, exp, "{{name}} oer encode mismatch");
    let raw = unhex(exp); let mut r = OerReader::new(&raw); let d = dec(&mut r).unwrap(); assert_eq!(&d, v, "{{name}} oer decode mismatch");
}}
fn main() {{
    let mut cnt = 0usize;
    let node = main_per::Node {{ value: 10, status: main_per::Status::Ok, next: Some(Box::new(main_per::Node {{ value: 20, status: main_per::Status::Warn, next: Some(Box::new(main_per::Node {{ value: 30, status: main_per::Status::Fail, next: None }})) }})) }};
    chk_per("node_uper", &node, "{vecs['node_uper']}", EncodingRule::Uper, main_per::Node::encode, main_per::Node::decode); cnt += 1;
    chk_per("node_aper", &node, "{vecs['node_aper']}", EncodingRule::Aper, main_per::Node::encode, main_per::Node::decode); cnt += 1;
    let expr = main_per::Expr::Neg(Box::new(main_per::Expr::Neg(Box::new(main_per::Expr::Lit(42)))));
    chk_per("expr_uper", &expr, "{vecs['expr_uper']}", EncodingRule::Uper, main_per::Expr::encode, main_per::Expr::decode); cnt += 1;
    chk_per("expr_aper", &expr, "{vecs['expr_aper']}", EncodingRule::Aper, main_per::Expr::encode, main_per::Expr::decode); cnt += 1;
    let tree = main_per::TreeNode {{ label: "root".into(), children: vec![main_per::TreeNode {{ label: "c1".into(), children: vec![] }}, main_per::TreeNode {{ label: "c2".into(), children: vec![main_per::TreeNode {{ label: "leaf".into(), children: vec![] }}] }}] }};
    chk_per("tree_uper", &tree, "{vecs['tree_uper']}", EncodingRule::Uper, main_per::TreeNode::encode, main_per::TreeNode::decode); cnt += 1;
    chk_per("tree_aper", &tree, "{vecs['tree_aper']}", EncodingRule::Aper, main_per::TreeNode::encode, main_per::TreeNode::decode); cnt += 1;
    let alpha = main_per::Alpha {{ id: 5, beta: Some(Box::new(main_per::Beta {{ flag: true, alpha: Some(Box::new(main_per::Alpha {{ id: 9, beta: None }})) }})) }};
    chk_per("alpha_uper", &alpha, "{vecs['alpha_uper']}", EncodingRule::Uper, main_per::Alpha::encode, main_per::Alpha::decode); cnt += 1;
    chk_per("alpha_aper", &alpha, "{vecs['alpha_aper']}", EncodingRule::Aper, main_per::Alpha::encode, main_per::Alpha::decode); cnt += 1;
    let env_n = main_per::Envelope {{ id: 1, body: main_per::EnvelopeBody::IeNode(main_per::Node {{ value: 7, status: main_per::Status::Warn, next: None }}) }};
    chk_per("envn_uper", &env_n, "{vecs['envn_uper']}", EncodingRule::Uper, main_per::Envelope::encode, main_per::Envelope::decode); cnt += 1;
    chk_per("envn_aper", &env_n, "{vecs['envn_aper']}", EncodingRule::Aper, main_per::Envelope::encode, main_per::Envelope::decode); cnt += 1;
    let env_s = main_per::Envelope {{ id: 2, body: main_per::EnvelopeBody::IeStatus(main_per::Status::Fail) }};
    chk_per("envs_uper", &env_s, "{vecs['envs_uper']}", EncodingRule::Uper, main_per::Envelope::encode, main_per::Envelope::decode); cnt += 1;
    chk_per("envs_aper", &env_s, "{vecs['envs_aper']}", EncodingRule::Aper, main_per::Envelope::encode, main_per::Envelope::decode); cnt += 1;

    let node_o = main_oer::Node {{ value: 10, status: main_oer::Status::Ok, next: Some(Box::new(main_oer::Node {{ value: 20, status: main_oer::Status::Warn, next: Some(Box::new(main_oer::Node {{ value: 30, status: main_oer::Status::Fail, next: None }})) }})) }};
    chk_oer("node_coer", &node_o, "{vecs['node_coer']}", main_oer::Node::encode_oer, main_oer::Node::decode_oer); cnt += 1;
    let expr_o = main_oer::Expr::Neg(Box::new(main_oer::Expr::Neg(Box::new(main_oer::Expr::Lit(42)))));
    chk_oer("expr_coer", &expr_o, "{vecs['expr_coer']}", main_oer::Expr::encode_oer, main_oer::Expr::decode_oer); cnt += 1;
    let tree_o = main_oer::TreeNode {{ label: "root".into(), children: vec![main_oer::TreeNode {{ label: "c1".into(), children: vec![] }}, main_oer::TreeNode {{ label: "c2".into(), children: vec![main_oer::TreeNode {{ label: "leaf".into(), children: vec![] }}] }}] }};
    chk_oer("tree_coer", &tree_o, "{vecs['tree_coer']}", main_oer::TreeNode::encode_oer, main_oer::TreeNode::decode_oer); cnt += 1;
    let alpha_o = main_oer::Alpha {{ id: 5, beta: Some(Box::new(main_oer::Beta {{ flag: true, alpha: Some(Box::new(main_oer::Alpha {{ id: 9, beta: None }})) }})) }};
    chk_oer("alpha_coer", &alpha_o, "{vecs['alpha_coer']}", main_oer::Alpha::encode_oer, main_oer::Alpha::decode_oer); cnt += 1;
    let env_no = main_oer::Envelope {{ id: 1, body: main_oer::EnvelopeBody::IeNode(main_oer::Node {{ value: 7, status: main_oer::Status::Warn, next: None }}) }};
    chk_oer("envn_coer", &env_no, "{vecs['envn_coer']}", main_oer::Envelope::encode_oer, main_oer::Envelope::decode_oer); cnt += 1;
    let env_so = main_oer::Envelope {{ id: 2, body: main_oer::EnvelopeBody::IeStatus(main_oer::Status::Fail) }};
    chk_oer("envs_coer", &env_so, "{vecs['envs_coer']}", main_oer::Envelope::encode_oer, main_oer::Envelope::decode_oer); cnt += 1;

    // Depth limit rejection (PER & COER)
    let mut deep = main_per::Node {{ value: 1, status: main_per::Status::Ok, next: None }};
    for _ in 0..35 {{ deep = main_per::Node {{ value: 1, status: main_per::Status::Ok, next: Some(Box::new(deep)) }}; }}
    let mut db = vec![0u8; 4096]; let mut dw = BitWriter::new(&mut db);
    assert!(deep.encode(&mut dw, EncodingRule::Uper).is_err(), "PER encode must reject depth > ASN1X_MAX_DEPTH"); cnt += 1;
    let mut raw_deep = vec![0u8; 128]; let mut rw = BitWriter::new(&mut raw_deep);
    for _ in 0..36 {{ rw.write_bit(true).unwrap(); rw.write_constrained_int(EncodingRule::Uper, 1, 0, 255).unwrap(); rw.write_constrained_int(EncodingRule::Uper, 0, 0, 2).unwrap(); }}
    let deep_bytes = rw.finish().unwrap().to_vec();
    let mut dr = BitReader::new(&deep_bytes);
    assert!(main_per::Node::decode(&mut dr, EncodingRule::Uper).is_err(), "PER decode must reject depth > ASN1X_MAX_DEPTH"); cnt += 1;
    let mut deep_o = main_oer::Node {{ value: 1, status: main_oer::Status::Ok, next: None }};
    for _ in 0..35 {{ deep_o = main_oer::Node {{ value: 1, status: main_oer::Status::Ok, next: Some(Box::new(deep_o)) }}; }}
    let mut ob = vec![0u8; 4096]; let mut ow = OerWriter::new(&mut ob);
    assert!(deep_o.encode_oer(&mut ow).is_err(), "COER encode must reject depth > ASN1X_MAX_DEPTH"); cnt += 1;
    let mut raw_deep_o = Vec::new();
    for _ in 0..36 {{ raw_deep_o.extend_from_slice(&[0x80, 0x01, 0x00]); }}
    let mut dor = OerReader::new(&raw_deep_o);
    assert!(main_oer::Node::decode_oer(&mut dor).is_err(), "COER decode must reject depth > ASN1X_MAX_DEPTH"); cnt += 1;

    // ETSI ITS & 3GPP smoke (UPER + COER vs pycrate, APER roundtrip)
    let cam = etsi_per::CAMPDU {{ header: etsi_per::ItsPduHeader {{ protocol_version: 2, message_i_d: 2, station_i_d: etsi_per::StationID(123456) }}, gen_delta_time: 5555, ref_pos: etsi_per::ReferencePosition {{ latitude: etsi_per::Latitude(523702160), longitude: etsi_per::Longitude(48951680) }}, high_freq: etsi_per::BasicVehicleContainerHighFrequency {{ heading: 1800, speed: 500, acceleration_control: Some(etsi_per::AccelerationControl((vec![0xA0], 7))) }} }};
    chk_per("cam_uper", &cam, "{vecs['cam_uper']}", EncodingRule::Uper, etsi_per::CAMPDU::encode, etsi_per::CAMPDU::decode); cnt += 1;
    let mut cb = vec![0u8; 512]; let mut cw = BitWriter::new(&mut cb); cam.encode(&mut cw, EncodingRule::Aper).unwrap(); let c_dec = etsi_per::CAMPDU::decode(&mut BitReader::new(cw.finish().unwrap()), EncodingRule::Aper).unwrap(); assert_eq!(c_dec, cam); cnt += 1;
    let denm = etsi_per::DENMPDU {{ header: etsi_per::ItsPduHeader {{ protocol_version: 2, message_i_d: 1, station_i_d: etsi_per::StationID(42) }}, event_position: etsi_per::ReferencePosition {{ latitude: etsi_per::Latitude(-100), longitude: etsi_per::Longitude(200) }}, event_type: Some(etsi_per::CauseCode {{ cause_code: 3, sub_cause_code: 1 }}), ext_0: Some(etsi_per::DENMPDUExt0 {{ validity_duration: 3600 }}) }};
    chk_per("denm_uper", &denm, "{vecs['denm_uper']}", EncodingRule::Uper, etsi_per::DENMPDU::encode, etsi_per::DENMPDU::decode); cnt += 1;
    let ngap = ngap_per::NGAPInitialUEMessage {{ protocol_i_es: vec![
        ngap_per::ProtocolIEField {{ id: ngap_per::ProtocolIEID(10), criticality: ngap_per::Criticality::Reject, value: ngap_per::ProtocolIEFieldValue::IeAmfUeId(ngap_per::AMFUENGAPID(9876543210)) }},
        ngap_per::ProtocolIEField {{ id: ngap_per::ProtocolIEID(85), criticality: ngap_per::Criticality::Reject, value: ngap_per::ProtocolIEFieldValue::IeRanUeId(ngap_per::RANUENGAPID(777)) }},
        ngap_per::ProtocolIEField {{ id: ngap_per::ProtocolIEID(15), criticality: ngap_per::Criticality::Ignore, value: ngap_per::ProtocolIEFieldValue::IeCause(ngap_per::RRCEstablishCause::MoData) }},
    ] }};
    chk_per("ngap_uper", &ngap, "{vecs['ngap_uper']}", EncodingRule::Uper, ngap_per::NGAPInitialUEMessage::encode, ngap_per::NGAPInitialUEMessage::decode); cnt += 1;
    let rrc = ngap_per::RRCContainer(ngap_per::RRCEstablishCause::Emergency);
    chk_per("rrc_uper", &rrc, "{vecs['rrc_uper']}", EncodingRule::Uper, ngap_per::RRCContainer::encode, ngap_per::RRCContainer::decode); cnt += 1;

    let cam_o = etsi_oer::CAMPDU {{ header: etsi_oer::ItsPduHeader {{ protocol_version: 2, message_i_d: 2, station_i_d: etsi_oer::StationID(123456) }}, gen_delta_time: 5555, ref_pos: etsi_oer::ReferencePosition {{ latitude: etsi_oer::Latitude(523702160), longitude: etsi_oer::Longitude(48951680) }}, high_freq: etsi_oer::BasicVehicleContainerHighFrequency {{ heading: 1800, speed: 500, acceleration_control: Some(etsi_oer::AccelerationControl((vec![0xA0], 7))) }} }};
    chk_oer("cam_coer", &cam_o, "{vecs['cam_coer']}", etsi_oer::CAMPDU::encode_oer, etsi_oer::CAMPDU::decode_oer); cnt += 1;
    let denm_o = etsi_oer::DENMPDU {{ header: etsi_oer::ItsPduHeader {{ protocol_version: 2, message_i_d: 1, station_i_d: etsi_oer::StationID(42) }}, event_position: etsi_oer::ReferencePosition {{ latitude: etsi_oer::Latitude(-100), longitude: etsi_oer::Longitude(200) }}, event_type: Some(etsi_oer::CauseCode {{ cause_code: 3, sub_cause_code: 1 }}), ext_0: Some(etsi_oer::DENMPDUExt0 {{ validity_duration: 3600 }}) }};
    chk_oer("denm_coer", &denm_o, "{vecs['denm_coer']}", etsi_oer::DENMPDU::encode_oer, etsi_oer::DENMPDU::decode_oer); cnt += 1;
    let ngap_o = ngap_oer::NGAPInitialUEMessage {{ protocol_i_es: vec![
        ngap_oer::ProtocolIEField {{ id: ngap_oer::ProtocolIEID(10), criticality: ngap_oer::Criticality::Reject, value: ngap_oer::ProtocolIEFieldValue::IeAmfUeId(ngap_oer::AMFUENGAPID(9876543210)) }},
        ngap_oer::ProtocolIEField {{ id: ngap_oer::ProtocolIEID(85), criticality: ngap_oer::Criticality::Reject, value: ngap_oer::ProtocolIEFieldValue::IeRanUeId(ngap_oer::RANUENGAPID(777)) }},
        ngap_oer::ProtocolIEField {{ id: ngap_oer::ProtocolIEID(15), criticality: ngap_oer::Criticality::Ignore, value: ngap_oer::ProtocolIEFieldValue::IeCause(ngap_oer::RRCEstablishCause::MoData) }},
    ] }};
    chk_oer("ngap_coer", &ngap_o, "{vecs['ngap_coer']}", ngap_oer::NGAPInitialUEMessage::encode_oer, ngap_oer::NGAPInitialUEMessage::decode_oer); cnt += 1;
    let rrc_o = ngap_oer::RRCContainer(ngap_oer::RRCEstablishCause::Emergency);
    chk_oer("rrc_coer", &rrc_o, "{vecs['rrc_coer']}", ngap_oer::RRCContainer::encode_oer, ngap_oer::RRCContainer::decode_oer); cnt += 1;
    println!("Rust Bundle 11 checks PASSED: {{cnt}}");
}}
'''
        (src_dir / "main.rs").write_text(rs_main)
        rres = run(["cargo", "run", "--quiet"], cwd=td)
        print(rres.stdout.strip())

        # 4. Compile & run strict ISO C99 + ASan + UBSan verification
        (td / "b11_per.h").write_text(c_per_main)
        (td / "b11_oer.h").write_text(c_oer_main)
        (td / "etsi_per.h").write_text(c_per_etsi)
        (td / "etsi_oer.h").write_text(c_oer_etsi)
        (td / "ngap_per.h").write_text(c_per_ngap)
        (td / "ngap_oer.h").write_text(c_oer_ngap)

        def c_hex_arr(h):
            bs = bytes.fromhex(h)
            return ", ".join(f"0x{b:02X}U" for b in bs)

        c_src = "\n".join([
            '#include <stdint.h>',
            '#include <stdio.h>',
            '#include <string.h>',
            '#include "b11_per.h"',
            '#include "b11_oer.h"',
            '#include "etsi_per.h"',
            '#include "etsi_oer.h"',
            '#include "ngap_per.h"',
            '#include "ngap_oer.h"',
            'static int fails = 0; static int passed = 0;',
            'static void chk_bytes(const char *nm, const uint8_t *got, size_t glen, const uint8_t *exp, size_t elen) { if (glen != elen || memcmp(got, exp, elen) != 0) { fprintf(stderr, "FAIL %s (len %zu vs %zu)", nm, glen, elen); fputc(10, stderr); fails++; } else { passed++; } }',
            'static void chk_cond(const char *nm, int cond) { if (!cond) { fprintf(stderr, "FAIL %s", nm); fputc(10, stderr); fails++; } else { passed++; } }',
            'static asn1x_bundle11_main_arena_t per_arena;',
            'static asn1x_bundle11_main_oer_arena_t oer_arena;',
            'int main(void) {',
            '    uint8_t buf[4096]; size_t len = 0U; asn1x_bitwriter_t w; asn1x_bitreader_t r; asn1x_oer_writer_t ow; asn1x_oer_reader_t orr;',
            '    /* Node PER */',
            '    Node_t n3 = {30, Status_FAIL, false, NULL}; Node_t n2 = {20, Status_WARN, true, &n3}; Node_t n1 = {10, Status_OK, true, &n2};',
            f'    static const uint8_t e_nu[] = {{ {c_hex_arr(vecs["node_uper"])} }};',
            f'    static const uint8_t e_na[] = {{ {c_hex_arr(vecs["node_aper"])} }};',
            '    asn1x_bw_init(&w, buf, sizeof(buf)); chk_cond("n_uper_e", Node_encode(&n1, &w, ASN1X_UPER) == ASN1X_OK && asn1x_bw_finish(&w, &len) == ASN1X_OK); chk_bytes("n_uper", buf, len, e_nu, sizeof(e_nu));',
            '    asn1x_bundle11_main_arena_reset(&per_arena); Node_t nd; asn1x_br_init(&r, e_nu, sizeof(e_nu));',
            '    chk_cond("n_uper_d", Node_decode_a(&nd, &r, ASN1X_UPER, &per_arena) == ASN1X_OK && nd.value == 10 && nd.has_next && nd.next->next->value == 30 && !nd.next->next->has_next);',
            '    asn1x_bw_init(&w, buf, sizeof(buf)); chk_cond("n_aper_e", Node_encode(&n1, &w, ASN1X_APER) == ASN1X_OK && asn1x_bw_finish(&w, &len) == ASN1X_OK); chk_bytes("n_aper", buf, len, e_na, sizeof(e_na));',
            '    /* Expr PER */',
            '    Expr_t ex0; ex0.tag = Expr_LIT; ex0.u.lit = 42; Expr_t ex1; ex1.tag = Expr_NEG; ex1.u.neg = &ex0; Expr_t ex2; ex2.tag = Expr_NEG; ex2.u.neg = &ex1;',
            f'    static const uint8_t e_eu[] = {{ {c_hex_arr(vecs["expr_uper"])} }};',
            '    asn1x_bw_init(&w, buf, sizeof(buf)); chk_cond("ex_uper_e", Expr_encode(&ex2, &w, ASN1X_UPER) == ASN1X_OK && asn1x_bw_finish(&w, &len) == ASN1X_OK); chk_bytes("ex_uper", buf, len, e_eu, sizeof(e_eu));',
            '    asn1x_bundle11_main_arena_reset(&per_arena); Expr_t exd; asn1x_br_init(&r, e_eu, sizeof(e_eu));',
            '    chk_cond("ex_uper_d", Expr_decode_a(&exd, &r, ASN1X_UPER, &per_arena) == ASN1X_OK && exd.tag == Expr_NEG && exd.u.neg->u.neg->u.lit == 42);',
            '    /* TreeNode PER */',
            '    TreeNode_t tleaf; memcpy(tleaf.label.data, "leaf", 4U); tleaf.label.len = 4U; tleaf.children.len = 0U;',
            '    TreeNode_t tc1; memcpy(tc1.label.data, "c1", 2U); tc1.label.len = 2U; tc1.children.len = 0U;',
            '    TreeNode_t tc2; memcpy(tc2.label.data, "c2", 2U); tc2.label.len = 2U; tc2.children.len = 1U; tc2.children.items[0] = &tleaf;',
            '    TreeNode_t tr; memcpy(tr.label.data, "root", 4U); tr.label.len = 4U; tr.children.len = 2U; tr.children.items[0] = &tc1; tr.children.items[1] = &tc2;',
            f'    static const uint8_t e_tu[] = {{ {c_hex_arr(vecs["tree_uper"])} }};',
            '    asn1x_bw_init(&w, buf, sizeof(buf)); chk_cond("tr_uper_e", TreeNode_encode(&tr, &w, ASN1X_UPER) == ASN1X_OK && asn1x_bw_finish(&w, &len) == ASN1X_OK); chk_bytes("tr_uper", buf, len, e_tu, sizeof(e_tu));',
            '    asn1x_bundle11_main_arena_reset(&per_arena); static TreeNode_t trd; asn1x_br_init(&r, e_tu, sizeof(e_tu));',
            '    chk_cond("tr_uper_d", TreeNode_decode_a(&trd, &r, ASN1X_UPER, &per_arena) == ASN1X_OK && trd.children.len == 2U && trd.children.items[1]->children.items[0]->label.len == 4U);',
            '    /* Alpha/Beta mutual recursion PER */',
            '    Alpha_t a2 = {9, false, NULL}; Beta_t b1 = {true, true, &a2}; Alpha_t a1 = {5, true, &b1};',
            f'    static const uint8_t e_au[] = {{ {c_hex_arr(vecs["alpha_uper"])} }};',
            '    asn1x_bw_init(&w, buf, sizeof(buf)); chk_cond("a_uper_e", Alpha_encode(&a1, &w, ASN1X_UPER) == ASN1X_OK && asn1x_bw_finish(&w, &len) == ASN1X_OK); chk_bytes("a_uper", buf, len, e_au, sizeof(e_au));',
            '    asn1x_bundle11_main_arena_reset(&per_arena); Alpha_t ad; asn1x_br_init(&r, e_au, sizeof(e_au));',
            '    chk_cond("a_uper_d", Alpha_decode_a(&ad, &r, ASN1X_UPER, &per_arena) == ASN1X_OK && ad.id == 5 && ad.has_beta && ad.beta->flag && ad.beta->alpha->id == 9);',
            '    /* Envelope PER (imported CLASS open type) */',
            '    Envelope_t evn; memset(&evn, 0, sizeof(evn)); evn.id = 1; evn.body.tag = Envelope_body_IE_NODE; evn.body.u.ie_node.value = 7; evn.body.u.ie_node.status = Status_WARN; evn.body.u.ie_node.has_next = false;',
            f'    static const uint8_t e_enu[] = {{ {c_hex_arr(vecs["envn_uper"])} }};',
            '    asn1x_bw_init(&w, buf, sizeof(buf)); chk_cond("evn_e", Envelope_encode(&evn, &w, ASN1X_UPER) == ASN1X_OK && asn1x_bw_finish(&w, &len) == ASN1X_OK); chk_bytes("evn_uper", buf, len, e_enu, sizeof(e_enu));',
            '    /* Node COER + depth reject */',
            '    Node_oer_t no3 = {30, Status_OER_FAIL, false, NULL}; Node_oer_t no2 = {20, Status_OER_WARN, true, &no3}; Node_oer_t no1 = {10, Status_OER_OK, true, &no2};',
            f'    static const uint8_t e_nc[] = {{ {c_hex_arr(vecs["node_coer"])} }};',
            '    asn1x_ow_init(&ow, buf, sizeof(buf)); chk_cond("n_coer_e", Node_oer_encode(&no1, &ow) == ASN1X_OER_OK); chk_bytes("n_coer", buf, ow.pos, e_nc, sizeof(e_nc));',
            '    asn1x_bundle11_main_oer_arena_reset(&oer_arena); Node_oer_t nod; asn1x_or_init(&orr, e_nc, sizeof(e_nc));',
            '    chk_cond("n_coer_d", Node_oer_decode_a(&nod, &orr, &oer_arena) == ASN1X_OER_OK && nod.next->next->value == 30 && !nod.next->next->has_next);',
            '    static Node_t dchain[36]; for (int i = 0; i < 36; i++) { dchain[i].value = 1; dchain[i].status = Status_OK; dchain[i].has_next = (i < 35); dchain[i].next = (i < 35) ? &dchain[i + 1] : NULL; }',
            '    asn1x_bw_init(&w, buf, sizeof(buf)); chk_cond("depth_enc_per", Node_encode(&dchain[0], &w, ASN1X_UPER) == ASN1X_ERR_TOO_MANY_EXT);',
            '    asn1x_bw_init(&w, buf, sizeof(buf)); for (int i = 0; i < 36; i++) { (void)asn1x_write_bit(&w, true); (void)asn1x_write_constrained_i64(&w, ASN1X_UPER, 1, 0, 255); (void)asn1x_write_constrained_i64(&w, ASN1X_UPER, 0, 0, 2); } (void)asn1x_bw_finish(&w, &len);',
            '    asn1x_bundle11_main_arena_reset(&per_arena); asn1x_br_init(&r, buf, len); chk_cond("depth_dec_per", Node_decode_a(&nd, &r, ASN1X_UPER, &per_arena) == ASN1X_ERR_TOO_MANY_EXT);',
            '    static Node_oer_t dochain[36]; for (int i = 0; i < 36; i++) { dochain[i].value = 1; dochain[i].status = Status_OER_OK; dochain[i].has_next = (i < 35); dochain[i].next = (i < 35) ? &dochain[i + 1] : NULL; }',
            '    asn1x_ow_init(&ow, buf, sizeof(buf)); chk_cond("depth_enc_oer", Node_oer_encode(&dochain[0], &ow) == ASN1X_OER_ERR_NON_CANONICAL);',
            '    uint8_t dobuf[108]; for (int i = 0; i < 36; i++) { dobuf[i*3] = 0x80U; dobuf[i*3+1] = 0x01U; dobuf[i*3+2] = 0x00U; }',
            '    asn1x_bundle11_main_oer_arena_reset(&oer_arena); asn1x_or_init(&orr, dobuf, sizeof(dobuf)); chk_cond("depth_dec_oer", Node_oer_decode_a(&nod, &orr, &oer_arena) == ASN1X_OER_ERR_NON_CANONICAL);',
            '    /* ETSI ITS & 3GPP C99 smoke */',
            '    CAMPDU_t cam; memset(&cam, 0, sizeof(cam)); cam.header.protocol_version = 2; cam.header.message_i_d = 2; cam.header.station_i_d = 123456; cam.gen_delta_time = 5555; cam.ref_pos.latitude = 523702160; cam.ref_pos.longitude = 48951680; cam.high_freq.heading = 1800; cam.high_freq.speed = 500; cam.high_freq.has_acceleration_control = true; cam.high_freq.acceleration_control.data[0] = 0xA0U; cam.high_freq.acceleration_control.bit_len = 7U;',
            f'    static const uint8_t e_cu[] = {{ {c_hex_arr(vecs["cam_uper"])} }};',
            '    asn1x_bw_init(&w, buf, sizeof(buf)); chk_cond("cam_e", CAMPDU_encode(&cam, &w, ASN1X_UPER) == ASN1X_OK && asn1x_bw_finish(&w, &len) == ASN1X_OK); chk_bytes("cam_uper", buf, len, e_cu, sizeof(e_cu));',
            '    DENMPDU_t denm; memset(&denm, 0, sizeof(denm)); denm.header.protocol_version = 2; denm.header.message_i_d = 1; denm.header.station_i_d = 42; denm.event_position.latitude = -100; denm.event_position.longitude = 200; denm.has_event_type = true; denm.event_type.cause_code = 3; denm.event_type.sub_cause_code = 1; denm.has_ext_0 = true; denm.ext_0.validity_duration = 3600;',
            f'    static const uint8_t e_du[] = {{ {c_hex_arr(vecs["denm_uper"])} }};',
            '    asn1x_bw_init(&w, buf, sizeof(buf)); chk_cond("denm_e", DENMPDU_encode(&denm, &w, ASN1X_UPER) == ASN1X_OK && asn1x_bw_finish(&w, &len) == ASN1X_OK); chk_bytes("denm_uper", buf, len, e_du, sizeof(e_du));',
            '    static NGAPInitialUEMessage_t ngap; memset(&ngap, 0, sizeof(ngap)); ngap.protocol_i_es.len = 3U;',
            '    ngap.protocol_i_es.items[0].id = 10; ngap.protocol_i_es.items[0].criticality = Criticality_REJECT; ngap.protocol_i_es.items[0].value.tag = ProtocolIEField_value_IE_AMF_UE_ID; ngap.protocol_i_es.items[0].value.u.ie_amf_ue_id = 9876543210LL;',
            '    ngap.protocol_i_es.items[1].id = 85; ngap.protocol_i_es.items[1].criticality = Criticality_REJECT; ngap.protocol_i_es.items[1].value.tag = ProtocolIEField_value_IE_RAN_UE_ID; ngap.protocol_i_es.items[1].value.u.ie_ran_ue_id = 777;',
            '    ngap.protocol_i_es.items[2].id = 15; ngap.protocol_i_es.items[2].criticality = Criticality_IGNORE; ngap.protocol_i_es.items[2].value.tag = ProtocolIEField_value_IE_CAUSE; ngap.protocol_i_es.items[2].value.u.ie_cause.tag = RRCEstablishCause_MO_DATA;',
            f'    static const uint8_t e_ngu[] = {{ {c_hex_arr(vecs["ngap_uper"])} }};',
            '    asn1x_bw_init(&w, buf, sizeof(buf)); chk_cond("ngap_e", NGAPInitialUEMessage_encode(&ngap, &w, ASN1X_UPER) == ASN1X_OK && asn1x_bw_finish(&w, &len) == ASN1X_OK); chk_bytes("ngap_uper", buf, len, e_ngu, sizeof(e_ngu));',
            '    RRCContainer_t rrc; rrc.tag = RRCEstablishCause_EMERGENCY; rrc.ext_index = 0U;',
            f'    static const uint8_t e_rru[] = {{ {c_hex_arr(vecs["rrc_uper"])} }};',
            '    asn1x_bw_init(&w, buf, sizeof(buf)); chk_cond("rrc_e", RRCContainer_encode(&rrc, &w, ASN1X_UPER) == ASN1X_OK && asn1x_bw_finish(&w, &len) == ASN1X_OK); chk_bytes("rrc_uper", buf, len, e_rru, sizeof(e_rru));',
            '    CAMPDU_oer_t camo; memset(&camo, 0, sizeof(camo)); camo.header.protocol_version = 2; camo.header.message_i_d = 2; camo.header.station_i_d = 123456; camo.gen_delta_time = 5555; camo.ref_pos.latitude = 523702160; camo.ref_pos.longitude = 48951680; camo.high_freq.heading = 1800; camo.high_freq.speed = 500; camo.high_freq.has_acceleration_control = true; camo.high_freq.acceleration_control.data[0] = 0xA0U; camo.high_freq.acceleration_control.bit_len = 7U;',
            f'    static const uint8_t e_cc[] = {{ {c_hex_arr(vecs["cam_coer"])} }};',
            '    asn1x_ow_init(&ow, buf, sizeof(buf)); chk_cond("cam_ce", CAMPDU_oer_encode(&camo, &ow) == ASN1X_OER_OK); chk_bytes("cam_coer", buf, ow.pos, e_cc, sizeof(e_cc));',
            '    printf("C99 Bundle 11 checks PASSED: %d", passed); putchar(10);',
            '    return fails ? 1 : 0;',
            '}',
        ])
        c_file = td / "test_b11.c"
        c_bin = td / "test_b11"
        c_file.write_text(c_src)
        run(["cc", "-std=c99", "-Wall", "-Wextra", "-Werror", "-pedantic", "-fsanitize=address,undefined", f"-I{td}", f"-I{C_INC_PER}", f"-I{C_INC_OER}", str(c_file), "-o", str(c_bin)])
        cres = run([str(c_bin)])
        print(cres.stdout.strip())


if __name__ == "__main__":
    main()
