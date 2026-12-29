use asn1_codec_core::{BitReader, BitWriter, EncodingRule};
use asn1_codegen::generate_rust_types_spec;
use asn1_parser::{parse_spec, resolve_files};
use std::path::PathBuf;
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

struct CliInput {
    files: Vec<PathBuf>,
    include_dirs: Vec<PathBuf>,
    root: Option<String>,
}

fn parse_input_args(args: &[String]) -> CliInput {
    let mut files = Vec::new();
    let mut include_dirs = Vec::new();
    let mut root = None;
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "-I" {
            let dir = args.get(i + 1).unwrap_or_else(|| {
                eprintln!("missing directory after -I");
                process::exit(2);
            });
            include_dirs.push(PathBuf::from(dir));
            i += 2;
        } else if let Some(dir) = a.strip_prefix("-I") {
            if dir.is_empty() {
                eprintln!("missing directory after -I");
                process::exit(2);
            }
            include_dirs.push(PathBuf::from(dir));
            i += 1;
        } else if a == "--root" {
            let m = args.get(i + 1).unwrap_or_else(|| {
                eprintln!("missing module name after --root");
                process::exit(2);
            });
            root = Some(m.clone());
            i += 2;
        } else if let Some(m) = a.strip_prefix("--root=") {
            root = Some(m.to_owned());
            i += 1;
        } else {
            files.push(PathBuf::from(a));
            i += 1;
        }
    }
    if files.is_empty() {
        eprintln!("missing <file.asn> argument");
        process::exit(2);
    }
    CliInput { files, include_dirs, root }
}

fn load_spec(args: &[String]) -> asn1_ast::Spec {
    let inp = parse_input_args(args);
    if inp.files.len() == 1 && inp.include_dirs.is_empty() && inp.root.is_none() {
        let path = &inp.files[0];
        let src = fs::read(path)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_else(|e| {
                eprintln!("failed to read {}: {e}", path.display());
                process::exit(1);
            });
        return parse_spec(&src).unwrap_or_else(|e| {
            eprintln!("parse error: {e}");
            process::exit(1);
        });
    }
    resolve_files(&inp.files, &inp.include_dirs, inp.root.as_deref()).unwrap_or_else(|e| {
        eprintln!("resolve error: {e}");
        process::exit(1);
    })
}

fn print_usage() {
    eprintln!(
        "asn1x commands:\n  asn1x selftest\n  asn1x parse <file.asn>... [-I <dir>] [--root <Module>]\n  asn1x gen <file.asn>... [-I <dir>] [--root <Module>]\n  asn1x gen-c <file.asn>... [-I <dir>] [--root <Module>]\n  asn1x gen-oer <file.asn>... [-I <dir>] [--root <Module>]\n  asn1x gen-c-oer <file.asn>... [-I <dir>] [--root <Module>]"
    );
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let rest = if args.len() > 2 { &args[2..] } else { &[] };
    match args.get(1).map(String::as_str) {
        Some("selftest") => run_selftest(),
        Some("parse") => {
            let s = load_spec(rest);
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
        Some("gen") => print!("{}", generate_rust_types_spec(&load_spec(rest))),
        Some("gen-c") => print!("{}", asn1_codegen::c99::generate_c99_header_spec(&load_spec(rest))),
        Some("gen-oer") => print!("{}", asn1_codegen::oer::generate_rust_oer_spec(&load_spec(rest))),
        Some("gen-c-oer") => print!("{}", asn1_codegen::c99_oer::generate_c99_oer_header_spec(&load_spec(rest))),
        _ => {
            print_usage();
            process::exit(2);
        }
    }
}
