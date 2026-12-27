use asn1_codec_core::{BitReader, BitWriter, EncodingRule};
use asn1_codegen::generate_rust_types_spec;
use asn1_parser::parse_spec;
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
        for b in encoded { print!("{b:02X} "); }
        println!();
    }
    println!("selftest: OK");
}

fn read_and_parse(path: &str) -> asn1_ast::Spec {
    let src = fs::read_to_string(path).unwrap_or_else(|e| {
        eprintln!("failed to read {path}: {e}");
        process::exit(1);
    });
    parse_spec(&src).unwrap_or_else(|e| {
        eprintln!("parse error: {e}");
        process::exit(1);
    })
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let need_path = || {
        args.get(2).unwrap_or_else(|| {
            eprintln!("missing <file.asn> argument");
            process::exit(2);
        })
    };
    match args.get(1).map(String::as_str) {
        Some("selftest") => run_selftest(),
        Some("parse") => {
            let s = read_and_parse(need_path());
            println!(
                "module {} ({} assignments, {} classes, {} objects, {} object sets)",
                s.module.name,
                s.module.assignments.len(),
                s.classes.len(),
                s.objects.len(),
                s.object_sets.len(),
            );
            for a in &s.module.assignments { println!("  - {}", a.name); }
            for c in &s.classes { println!("  - [CLASS] {}", c.name); }
            for o in &s.objects { println!("  - [OBJECT] {} : {}", o.name, o.class_name); }
            for os in &s.object_sets { println!("  - [OBJECT SET] {} : {}", os.name, os.class_name); }
        }
        Some("gen") => print!("{}", generate_rust_types_spec(&read_and_parse(need_path()))),
        Some("gen-c") => print!("{}", asn1_codegen::c99::generate_c99_header_spec(&read_and_parse(need_path()))),
        Some("gen-oer") => print!("{}", asn1_codegen::oer::generate_rust_oer_spec(&read_and_parse(need_path()))),
        Some("gen-c-oer") => print!("{}", asn1_codegen::c99_oer::generate_c99_oer_header_spec(&read_and_parse(need_path()))),
        _ => {
            eprintln!("asn1x commands:\n  asn1x selftest\n  asn1x parse <file.asn>\n  asn1x gen <file.asn>\n  asn1x gen-c <file.asn>\n  asn1x gen-oer <file.asn>\n  asn1x gen-c-oer <file.asn>");
            process::exit(2);
        }
    }
}
