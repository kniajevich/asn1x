#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.len() > 8192 {
        return;
    }
    let Ok(src) = std::str::from_utf8(data) else {
        return;
    };
    if let Some((a, b)) = src.split_once("---SPLIT---") {
        let _ = asn1_parser::resolve_sources(&[("a.asn", a), ("b.asn", b)], None);
    } else {
        let _ = asn1_parser::parse_specs(src);
    }
});
