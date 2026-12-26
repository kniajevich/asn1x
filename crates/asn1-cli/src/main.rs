use asn1_codec_core::{BitReader, BitWriter, EncodingRule};
use asn1_codegen::generate_rust_types;
use asn1_parser::parse_module;
use std::{env, fs, process};

fn run_selftest() {
    for (label, rule) in [("UPER", EncodingRule::Uper), ("APER", EncodingRule::Aper)] {
        let mut buf = [0u8; 16];
        let mut w = BitWriter::new(&mut buf);
        w.write_bit(true).unwrap();
        w.write_constrained_int(rule, 500_000, 0, 1_000_000).unwrap();
        w.write_length_determinant(rule, 300).unwrap();
        let used_bits = w.bit_pos();
        let encoded = w.finish().unwrap();

        let mut r = BitReader::new(encoded);
        assert!(r.read_bit().unwrap());
        assert_eq!(r.read_constrained_int(rule, 0, 1_000_000).unwrap(), 500_000);
        assert_eq!(r.read_length_determinant(rule).unwrap(), 300);

        print!("{label}: {used_bits} bits -> ");
        for b in encoded {
            print!("{b:02X} ");
        }
        println!();
    }
    println!("selftest: OK");
}

fn main() {
    let args: Vec<String> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("selftest") => run_selftest(),
        Some("parse") => {
            let path = args.get(2).unwrap_or_else(|| {
                eprintln!("usage: asn1x parse <file.asn>");
                process::exit(2);
            });
            let src = fs::read_to_string(path).unwrap_or_else(|e| {
                eprintln!("failed to read {path}: {e}");
                process::exit(1);
            });
            match parse_module(&src) {
                Ok(m) => {
                    println!("module {} ({} assignments)", m.name, m.assignments.len());
                    for a in &m.assignments {
                        println!("  - {}", a.name);
                    }
                }
                Err(e) => {
                    eprintln!("parse error: {e}");
                    process::exit(1);
                }
            }
        }
        Some("gen") => {
            let path = args.get(2).unwrap_or_else(|| {
                eprintln!("usage: asn1x gen <file.asn>");
                process::exit(2);
            });
            let src = fs::read_to_string(path).unwrap_or_else(|e| {
                eprintln!("failed to read {path}: {e}");
                process::exit(1);
            });
            match parse_module(&src) {
                Ok(m) => print!("{}", generate_rust_types(&m)),
                Err(e) => {
                    eprintln!("parse error: {e}");
                    process::exit(1);
                }
            }
        }
        _ => {
            eprintln!("asn1x commands:\n  asn1x selftest\n  asn1x parse <file.asn>\n  asn1x gen <file.asn>");
            process::exit(2);
        }
    }
}
