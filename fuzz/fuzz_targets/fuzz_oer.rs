#![no_main]

use asn1_oer::{OerReader, OerWriter};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.is_empty() {
        return;
    }
    let mode = data[0] & 0x0F;
    let rest = &data[1..];
    let mut r = OerReader::new(rest);
    let mut enc = [0u8; 64];

    match mode {
        0 => {
            if let Ok(v) = r.read_bool() {
                let mut w = OerWriter::new(&mut enc);
                w.write_bool(v).unwrap();
                let b = w.finish();
                let mut r2 = OerReader::new(b);
                assert_eq!(r2.read_bool().unwrap(), v);
            }
        }
        1 => {
            if let Ok(v) = r.read_length() {
                let mut w = OerWriter::new(&mut enc);
                w.write_length(v).unwrap();
                let b = w.finish();
                let mut r2 = OerReader::new(b);
                assert_eq!(r2.read_length().unwrap(), v);
            }
        }
        2 => {
            if let Ok(v) = r.read_var_signed_int() {
                let mut w = OerWriter::new(&mut enc);
                w.write_var_signed_int(v).unwrap();
                let b = w.finish();
                let mut r2 = OerReader::new(b);
                assert_eq!(r2.read_var_signed_int().unwrap(), v);
            }
        }
        3 => {
            if let Ok(v) = r.read_constrained_int(-1000, 16_383, false) {
                let mut w = OerWriter::new(&mut enc);
                w.write_constrained_int(v, -1000, 16_383, false).unwrap();
                let b = w.finish();
                let mut r2 = OerReader::new(b);
                assert_eq!(r2.read_constrained_int(-1000, 16_383, false).unwrap(), v);
            }
        }
        4 => {
            if let Ok(v) = r.read_constrained_int(0, 65_535, false) {
                let mut w = OerWriter::new(&mut enc);
                w.write_constrained_int(v, 0, 65_535, false).unwrap();
                let b = w.finish();
                let mut r2 = OerReader::new(b);
                assert_eq!(r2.read_constrained_int(0, 65_535, false).unwrap(), v);
            }
        }
        5 => {
            if let Ok(v) = r.read_constrained_int(0, 100, true) {
                let mut w = OerWriter::new(&mut enc);
                w.write_constrained_int(v, 0, 100, true).unwrap();
                let b = w.finish();
                let mut r2 = OerReader::new(b);
                assert_eq!(r2.read_constrained_int(0, 100, true).unwrap(), v);
            }
        }
        6 => {
            if let Ok(v) = r.read_constrained_int(i128::MIN, i128::MAX, false) {
                let mut w = OerWriter::new(&mut enc);
                w.write_constrained_int(v, i128::MIN, i128::MAX, false).unwrap();
                let b = w.finish();
                let mut r2 = OerReader::new(b);
                assert_eq!(r2.read_constrained_int(i128::MIN, i128::MAX, false).unwrap(), v);
            }
        }
        7 => {
            if let Ok(v) = r.read_enumerated() {
                let mut w = OerWriter::new(&mut enc);
                w.write_enumerated(v).unwrap();
                let b = w.finish();
                let mut r2 = OerReader::new(b);
                assert_eq!(r2.read_enumerated().unwrap(), v);
            }
        }
        8 => {
            if let Ok(v) = r.read_sequence_of_len() {
                let mut w = OerWriter::new(&mut enc);
                w.write_sequence_of_len(v).unwrap();
                let b = w.finish();
                let mut r2 = OerReader::new(b);
                assert_eq!(r2.read_sequence_of_len().unwrap(), v);
            }
        }
        9 => {
            if let Ok(v) = r.read_choice_ctx_tag() {
                let mut w = OerWriter::new(&mut enc);
                w.write_choice_ctx_tag(v).unwrap();
                let b = w.finish();
                let mut r2 = OerReader::new(b);
                assert_eq!(r2.read_choice_ctx_tag().unwrap(), v);
            }
        }
        _ => {
            let len = (data[0] >> 4) as usize;
            let mut out = [0u8; 16];
            let _ = r.read_bytes(&mut out[..len]);
        }
    }
});
