#![no_main]

use asn1_codec_core::{BitReader, BitWriter, EncodingRule, SizeConstraint};
use libfuzzer_sys::fuzz_target;

const HEX_ALPHA: &[u8] = b"0123456789ABCDEF";

fuzz_target!(|data: &[u8]| {
    if data.is_empty() {
        return;
    }
    let rule = if (data[0] & 0x10) != 0 {
        EncodingRule::Aper
    } else {
        EncodingRule::Uper
    };
    let mode = data[0] & 0x0F;
    let rest = &data[1..];
    let mut r = BitReader::new(rest);
    let mut enc = [0u8; 512];
    let mut out = [0u8; 256];
    let mut out2 = [0u8; 256];

    match mode {
        0 => {
            if let Ok(v) = r.read_constrained_int(rule, -1000, 16_383) {
                let mut w = BitWriter::new(&mut enc);
                w.write_constrained_int(rule, v, -1000, 16_383).unwrap();
                let b = w.finish().unwrap();
                let mut r2 = BitReader::new(b);
                assert_eq!(r2.read_constrained_int(rule, -1000, 16_383).unwrap(), v);
            }
        }
        1 => {
            if let Ok(v) = r.read_constrained_int(rule, 0, 1_000_000) {
                let mut w = BitWriter::new(&mut enc);
                w.write_constrained_int(rule, v, 0, 1_000_000).unwrap();
                let b = w.finish().unwrap();
                let mut r2 = BitReader::new(b);
                assert_eq!(r2.read_constrained_int(rule, 0, 1_000_000).unwrap(), v);
            }
        }
        2 => {
            if let Ok(v) = r.read_extensible_constrained_int(rule, 0, 100) {
                let mut w = BitWriter::new(&mut enc);
                w.write_extensible_constrained_int(rule, v, 0, 100).unwrap();
                let b = w.finish().unwrap();
                let mut r2 = BitReader::new(b);
                assert_eq!(r2.read_extensible_constrained_int(rule, 0, 100).unwrap(), v);
            }
        }
        3 => {
            if let Ok(v) = r.read_unconstrained_int(rule) {
                let mut w = BitWriter::new(&mut enc);
                w.write_unconstrained_int(rule, v).unwrap();
                let b = w.finish().unwrap();
                let mut r2 = BitReader::new(b);
                assert_eq!(r2.read_unconstrained_int(rule).unwrap(), v);
            }
        }
        4 => {
            if let Ok(v) = r.read_normally_small_nonneg(rule) {
                let mut w = BitWriter::new(&mut enc);
                w.write_normally_small_nonneg(rule, v).unwrap();
                let b = w.finish().unwrap();
                let mut r2 = BitReader::new(b);
                assert_eq!(r2.read_normally_small_nonneg(rule).unwrap(), v);
            }
        }
        5 => {
            let sc = Some(SizeConstraint { min: 0, max: 64, extensible: true });
            if let Ok(n) = r.read_octet_string_into(rule, sc, &mut out) {
                let mut w = BitWriter::new(&mut enc);
                w.write_octet_string(rule, &out[..n], sc).unwrap();
                let b = w.finish().unwrap();
                let mut r2 = BitReader::new(b);
                let n2 = r2.read_octet_string_into(rule, sc, &mut out2).unwrap();
                assert_eq!(&out2[..n2], &out[..n]);
            }
        }
        6 => {
            let sc = Some(SizeConstraint { min: 0, max: 70_000, extensible: false });
            if let Ok(n) = r.read_octet_string_into(rule, sc, &mut out) {
                let mut w = BitWriter::new(&mut enc);
                w.write_octet_string(rule, &out[..n], sc).unwrap();
                let b = w.finish().unwrap();
                let mut r2 = BitReader::new(b);
                let n2 = r2.read_octet_string_into(rule, sc, &mut out2).unwrap();
                assert_eq!(&out2[..n2], &out[..n]);
            }
        }
        7 => {
            let sc = Some(SizeConstraint { min: 0, max: 2048, extensible: true });
            if let Ok(bl) = r.read_bit_string_into(rule, sc, &mut out) {
                let nb = (bl + 7) / 8;
                let mut w = BitWriter::new(&mut enc);
                w.write_bit_string(rule, &out[..nb], bl, sc, false).unwrap();
                let b = w.finish().unwrap();
                let mut r2 = BitReader::new(b);
                let bl2 = r2.read_bit_string_into(rule, sc, &mut out2).unwrap();
                assert_eq!(bl2, bl);
                assert_eq!(&out2[..nb], &out[..nb]);
            }
        }
        8 => {
            let sc = Some(SizeConstraint { min: 0, max: 64, extensible: true });
            if let Ok(n) = r.read_ia5_string_into(rule, sc, &mut out) {
                let mut w = BitWriter::new(&mut enc);
                w.write_ia5_string(rule, &out[..n], sc).unwrap();
                let b = w.finish().unwrap();
                let mut r2 = BitReader::new(b);
                let n2 = r2.read_ia5_string_into(rule, sc, &mut out2).unwrap();
                assert_eq!(&out2[..n2], &out[..n]);
            }
        }
        9 => {
            let sc = Some(SizeConstraint { min: 0, max: 64, extensible: true });
            if let Ok(n) = r.read_numeric_string_into(rule, sc, &mut out) {
                let mut w = BitWriter::new(&mut enc);
                w.write_numeric_string(rule, &out[..n], sc).unwrap();
                let b = w.finish().unwrap();
                let mut r2 = BitReader::new(b);
                let n2 = r2.read_numeric_string_into(rule, sc, &mut out2).unwrap();
                assert_eq!(&out2[..n2], &out[..n]);
            }
        }
        10 => {
            let sc = Some(SizeConstraint { min: 0, max: 64, extensible: true });
            if let Ok(n) = r.read_permitted_string_into(rule, HEX_ALPHA, sc, &mut out) {
                let mut w = BitWriter::new(&mut enc);
                w.write_permitted_string(rule, &out[..n], HEX_ALPHA, sc).unwrap();
                let b = w.finish().unwrap();
                let mut r2 = BitReader::new(b);
                let n2 = r2.read_permitted_string_into(rule, HEX_ALPHA, sc, &mut out2).unwrap();
                assert_eq!(&out2[..n2], &out[..n]);
            }
        }
        11 => {
            let _ = r.read_utf8_string_into(rule, &mut out);
        }
        12 => {
            let _ = r.read_constrained_int(rule, 0, 255);
            let _ = r.read_bit();
            let _ = r.read_length_fragment(rule);
            let _ = r.read_sequence_of_len(rule, Some(SizeConstraint { min: 0, max: 16, extensible: true }));
        }
        13 => {
            let _ = r.skip_sequence_extensions(rule);
        }
        _ => {
            let _ = r.skip_open_type(rule);
        }
    }
});
