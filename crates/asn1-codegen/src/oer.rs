//! Rust COER (ITU-T X.696) encoder/decoder code generator using `asn1-oer`.

use crate::{compute_recursion_info, RecursionInfo};
use asn1_ast::{
    Assignment, DefaultValue, ExtItem, Field, IntRange, Module, NamedNumber, ObjectFieldVal,
    ObjectSetEntry, Spec, TypeExpr,
};
use std::fmt::Write;

fn to_pascal_case(name: &str) -> String {
    let mut out = String::new();
    for part in name.split(['-', '_']) {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    if out == "Self" { "Self_".to_owned() } else { out }
}

fn to_snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (i, ch) in name.chars().enumerate() {
        if ch == '-' { out.push('_'); }
        else if ch.is_ascii_uppercase() { if i > 0 { out.push('_'); } out.push(ch.to_ascii_lowercase()); }
        else { out.push(ch); }
    }
    match out.as_str() {
        "type" | "match" | "ref" | "in" | "move" | "mod" | "fn" | "let" | "loop" | "use"
        | "struct" | "enum" | "impl" | "trait" | "where" | "as" | "const" | "static" | "mut" => format!("r#{out}"),
        _ => out,
    }
}

struct RecCtx<'a> {
    owner: &'a str,
    rust_rec: &'a RecursionInfo,
    use_depth: bool,
    in_seq_of: bool,
}

impl<'a> RecCtx<'a> {
    fn needs_box(&self, target: &str) -> bool {
        !self.in_seq_of && self.rust_rec.in_same_scc(self.owner, target)
    }
    fn with_seq_of(&self, v: bool) -> RecCtx<'a> {
        RecCtx { owner: self.owner, rust_rec: self.rust_rec, use_depth: self.use_depth, in_seq_of: v }
    }
}

fn resolve_open_type_field<'a>(spec: &'a Spec, class_name: &str, field_name: &str) -> Option<Option<&'a TypeExpr>> {
    let cls = spec.classes.iter().find(|c| c.name == class_name)?;
    let fld = cls.fields.iter().find(|f| f.name == field_name)?;
    Some(fld.ty.as_ref())
}

struct ResolvedOpenEntry {
    variant: String,
    key: ObjectFieldVal,
    ty: TypeExpr,
}

fn resolve_object_set_entries(spec: &Spec, object_set: &str, key_field: &str, val_field: &str) -> Vec<ResolvedOpenEntry> {
    let Some(os) = spec.object_sets.iter().find(|s| s.name == object_set) else { return Vec::new(); };
    let mut out = Vec::new();
    for (idx, entry) in os.entries.iter().enumerate() {
        let (ref_name, vals) = match entry {
            ObjectSetEntry::Ref(r) => {
                let Some(obj) = spec.objects.iter().find(|o| o.name == *r) else { continue; };
                (Some(r.as_str()), obj.values.as_slice())
            }
            ObjectSetEntry::Inline(vs) => (None, vs.as_slice()),
        };
        let Some((_, kv)) = vals.iter().find(|(k, _)| k == key_field) else { continue; };
        let Some((_, ObjectFieldVal::Type(ty))) = vals.iter().find(|(k, _)| k == val_field) else { continue; };
        let variant = match ref_name {
            Some(rn) => to_pascal_case(rn),
            None => match kv {
                ObjectFieldVal::Int(n) if *n >= 0 => format!("Id{n}"),
                ObjectFieldVal::Int(n) => format!("IdNeg{}", n.unsigned_abs()),
                ObjectFieldVal::Ident(nm) => to_pascal_case(nm),
                _ => format!("Entry{idx}"),
            },
        };
        out.push(ResolvedOpenEntry { variant, key: kv.clone(), ty: ty.clone() });
    }
    out
}

fn resolve_effective_type<'a>(ty: &'a TypeExpr, spec: &'a Spec) -> &'a TypeExpr {
    match ty {
        TypeExpr::OpenType { class_name, field_name, .. } => {
            if let Some(Some(fixed)) = resolve_open_type_field(spec, class_name, field_name) { fixed } else { ty }
        }
        _ => ty,
    }
}

fn rust_type(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Boolean => "bool".to_owned(),
        TypeExpr::Null => "()".to_owned(),
        TypeExpr::Integer { .. } | TypeExpr::Enumerated { .. } => "i128".to_owned(),
        TypeExpr::OctetString { .. } => "Vec<u8>".to_owned(),
        TypeExpr::BitString { .. } => "(Vec<u8>, usize)".to_owned(),
        TypeExpr::Ia5String { .. }
        | TypeExpr::Utf8String { .. }
        | TypeExpr::VisibleString { .. }
        | TypeExpr::PrintableString { .. }
        | TypeExpr::NumericString { .. } => "String".to_owned(),
        TypeExpr::SequenceOf { element, .. } | TypeExpr::SetOf { element, .. } => format!("Vec<{}>", rust_type(element)),
        TypeExpr::Containing { inner, .. } => rust_type(inner),
        TypeExpr::OpenType { .. } => "Vec<u8>".to_owned(),
        TypeExpr::Reference(r) => to_pascal_case(r),
        TypeExpr::Sequence { .. } | TypeExpr::Set { .. } | TypeExpr::Choice { .. } => "()".to_owned(),
    }
}

fn rust_type_spec(ty: &TypeExpr, spec: &Spec, enum_override: Option<&str>, rctx: &RecCtx<'_>) -> String {
    if let Some(en) = enum_override { return en.to_owned(); }
    match ty {
        TypeExpr::OpenType { class_name, field_name, .. } => {
            if let Some(Some(fixed)) = resolve_open_type_field(spec, class_name, field_name) {
                rust_type_spec(fixed, spec, None, rctx)
            } else {
                "Vec<u8>".to_owned()
            }
        }
        TypeExpr::Containing { inner, .. } => rust_type_spec(inner, spec, None, rctx),
        TypeExpr::SequenceOf { element, .. } | TypeExpr::SetOf { element, .. } => {
            format!("Vec<{}>", rust_type_spec(element, spec, None, &rctx.with_seq_of(true)))
        }
        TypeExpr::Reference(r) => {
            let base = to_pascal_case(r);
            if rctx.needs_box(r) { format!("Box<{base}>") } else { base }
        }
        _ => rust_type(ty),
    }
}

fn fixed_size(size: &Option<IntRange>) -> Option<usize> {
    match size {
        Some(r) if !r.extensible && r.min == r.max && r.min >= 0 => Some(r.min as usize),
        _ => None,
    }
}

fn resolve_enum_values(items: &[NamedNumber]) -> Vec<(String, i128)> {
    let mut next_val: i128 = 0;
    items.iter().map(|item| { let v = item.value.unwrap_or(next_val); next_val = v + 1; (item.name.clone(), v) }).collect()
}

fn resolve_named_value(items: &[NamedNumber], name: &str) -> Option<i128> {
    let mut next_val: i128 = 0;
    for item in items { let v = item.value.unwrap_or(next_val); next_val = v + 1; if item.name == name { return Some(v); } }
    None
}

fn find_assignment<'a>(assignments: &'a [Assignment], name: &str) -> Option<&'a Assignment> {
    assignments.iter().find(|a| a.name == name)
}

fn unwrap_ref_chain<'a>(ty: &'a TypeExpr, assignments: &'a [Assignment]) -> (Vec<String>, &'a TypeExpr) {
    let mut chain = Vec::new();
    let mut cur = ty;
    for _ in 0..32 {
        match cur {
            TypeExpr::Reference(rname) => {
                chain.push(rname.clone());
                if let Some(a) = find_assignment(assignments, rname) {
                    cur = &a.ty;
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
    (chain, cur)
}

fn rust_wrap_chain(mut expr: String, chain: &[String]) -> String {
    for rname in chain.iter().rev() {
        expr = format!("{}({expr})", to_pascal_case(rname));
    }
    expr
}

fn oer_key_match_pat(kv: &ObjectFieldVal, key_ty: &TypeExpr, spec: &Spec) -> String {
    let eff = resolve_effective_type(key_ty, spec);
    match kv {
        ObjectFieldVal::Int(n) => match eff {
            TypeExpr::Reference(rname) => match find_assignment(&spec.module.assignments, rname).map(|a| &a.ty) {
                Some(TypeExpr::Integer { .. }) => format!("{}({n}i128)", to_pascal_case(rname)),
                _ => format!("{n}i128"),
            },
            _ => format!("{n}i128"),
        },
        ObjectFieldVal::Bool(b) => if *b { "true".to_owned() } else { "false".to_owned() },
        ObjectFieldVal::Str(s) => format!("{s:?}"),
        ObjectFieldVal::Ident(ident) => match eff {
            TypeExpr::Enumerated { items, .. } | TypeExpr::Integer { named: items, .. } => format!("{}i128", resolve_named_value(items, ident).unwrap_or(0)),
            TypeExpr::Reference(rname) => match find_assignment(&spec.module.assignments, rname).map(|a| &a.ty) {
                Some(TypeExpr::Enumerated { .. }) => format!("{}::{}", to_pascal_case(rname), to_pascal_case(ident)),
                Some(TypeExpr::Integer { named, .. }) => format!("{}({}i128)", to_pascal_case(rname), resolve_named_value(named, ident).unwrap_or(0)),
                _ => format!("{}::{}", to_pascal_case(rname), to_pascal_case(ident)),
            },
            _ => to_pascal_case(ident),
        },
        ObjectFieldVal::Type(_) => "_".to_owned(),
    }
}

fn flatten_choice_extensions<'a>(extensions: &'a [ExtItem]) -> Vec<&'a Field> {
    let mut out = Vec::new();
    for ext in extensions {
        match ext {
            ExtItem::Single(f) => out.push(f),
            ExtItem::Group(gf) => out.extend(gf.iter()),
        }
    }
    out
}

fn oer_default_expr(ty: &TypeExpr, def: &DefaultValue, assignments: &[Assignment]) -> String {
    match def {
        DefaultValue::Bool(b) => if *b { "true".to_owned() } else { "false".to_owned() },
        DefaultValue::Int(n) => format!("{n}i128"),
        DefaultValue::Str(s) => format!("{s:?}.to_owned()"),
        DefaultValue::HexBytes(bytes) => {
            let (chain, base) = unwrap_ref_chain(ty, assignments);
            let list = bytes.iter().map(|b| format!("0x{b:02x}u8")).collect::<Vec<_>>().join(", ");
            let inner = if matches!(base, TypeExpr::BitString { .. }) {
                format!("(vec![{list}], {}usize)", bytes.len() * 8)
            } else {
                format!("vec![{list}]")
            };
            rust_wrap_chain(inner, &chain)
        }
        DefaultValue::BitString { bytes, bit_len } => {
            let (chain, base) = unwrap_ref_chain(ty, assignments);
            let list = bytes.iter().map(|b| format!("0x{b:02x}u8")).collect::<Vec<_>>().join(", ");
            let inner = if matches!(base, TypeExpr::BitString { .. }) {
                format!("(vec![{list}], {bit_len}usize)")
            } else {
                format!("vec![{list}]")
            };
            rust_wrap_chain(inner, &chain)
        }
        DefaultValue::Null => "()".to_owned(),
        DefaultValue::Ident(ident) => match ty {
            TypeExpr::Enumerated { items, .. } | TypeExpr::Integer { named: items, .. } => format!("{}i128", resolve_named_value(items, ident).unwrap_or(0)),
            TypeExpr::Reference(rname) => match find_assignment(assignments, rname).map(|a| &a.ty) {
                Some(TypeExpr::Enumerated { .. }) => format!("{}::{}", to_pascal_case(rname), to_pascal_case(ident)),
                Some(TypeExpr::Integer { named, .. }) => format!("{}({}i128)", to_pascal_case(rname), resolve_named_value(named, ident).unwrap_or(0)),
                _ => format!("{}::{}", to_pascal_case(rname), to_pascal_case(ident)),
            },
            _ => to_pascal_case(ident),
        },
    }
}

fn oer_default_eq_expr(val_expr: &str, ty: &TypeExpr, def: &DefaultValue, assignments: &[Assignment]) -> String {
    match def {
        DefaultValue::Str(s) => format!("{val_expr}.as_str() == {s:?}"),
        DefaultValue::Null => "true".to_owned(),
        _ => format!("{val_expr} == {}", oer_default_expr(ty, def, assignments)),
    }
}

fn rust_visible_check(bytes_expr: &str) -> String { format!("{bytes_expr}.iter().all(|&b| (0x20u8..=0x7eu8).contains(&b))") }
fn rust_printable_check(bytes_expr: &str) -> String { format!("{bytes_expr}.iter().all(|&b| matches!(b, 0x20u8 | 0x27u8 | 0x28u8 | 0x29u8 | 0x2bu8 | 0x2cu8 | 0x2du8 | 0x2eu8 | 0x2fu8 | 0x30u8..=0x39u8 | 0x3au8 | 0x3du8 | 0x3fu8 | 0x41u8..=0x5au8 | 0x61u8..=0x7au8))") }
fn rust_numeric_check(bytes_expr: &str) -> String { format!("{bytes_expr}.iter().all(|&b| b == 0x20u8 || (0x30u8..=0x39u8).contains(&b))") }
fn rust_from_check(bytes_expr: &str, from: &Option<Vec<u8>>) -> Option<String> {
    from.as_ref().map(|alpha| {
        let items: Vec<String> = alpha.iter().map(|b| format!("0x{b:02x}u8")).collect();
        format!("{bytes_expr}.iter().all(|b| [{}].binary_search(b).is_ok())", items.join(", "))
    })
}

fn emit_oer_encode(out: &mut String, indent: &str, ty: &TypeExpr, val_ref: &str, spec: &Spec, rctx: &RecCtx<'_>) {
    match ty {
        TypeExpr::Boolean => { let _ = writeln!(out, "{indent}w.write_bool(*{val_ref})?;"); }
        TypeExpr::Null => { let _ = writeln!(out, "{indent}let _ = {val_ref};"); }
        TypeExpr::Integer { range: Some(r), .. } => { let _ = writeln!(out, "{indent}w.write_constrained_int(*{val_ref}, {}, {}, {})?;", r.min, r.max, r.extensible); }
        TypeExpr::Integer { range: None, .. } => { let _ = writeln!(out, "{indent}w.write_var_signed_int(*{val_ref})?;"); }
        TypeExpr::OctetString { size } => { let _ = writeln!(out, "{indent}w.write_octet_string(({val_ref}).as_slice(), {:?})?;", fixed_size(size)); }
        TypeExpr::BitString { size, .. } => { let _ = writeln!(out, "{indent}w.write_bit_string(({val_ref}).0.as_slice(), ({val_ref}).1, {:?})?;", fixed_size(size)); }
        TypeExpr::Ia5String { size, from } => {
            if let Some(chk) = rust_from_check(&format!("({val_ref}).as_bytes()"), from) { let _ = writeln!(out, "{indent}if !({chk}) {{ return Err(OerError::ValueOutOfRange); }}"); }
            let _ = writeln!(out, "{indent}w.write_octet_string(({val_ref}).as_bytes(), {:?})?;", fixed_size(size));
        }
        TypeExpr::VisibleString { size, from } => {
            let _ = writeln!(out, "{indent}if !({}) {{ return Err(OerError::ValueOutOfRange); }}", rust_visible_check(&format!("({val_ref}).as_bytes()")));
            if let Some(chk) = rust_from_check(&format!("({val_ref}).as_bytes()"), from) { let _ = writeln!(out, "{indent}if !({chk}) {{ return Err(OerError::ValueOutOfRange); }}"); }
            let _ = writeln!(out, "{indent}w.write_octet_string(({val_ref}).as_bytes(), {:?})?;", fixed_size(size));
        }
        TypeExpr::PrintableString { size, from } => {
            let _ = writeln!(out, "{indent}if !({}) {{ return Err(OerError::ValueOutOfRange); }}", rust_printable_check(&format!("({val_ref}).as_bytes()")));
            if let Some(chk) = rust_from_check(&format!("({val_ref}).as_bytes()"), from) { let _ = writeln!(out, "{indent}if !({chk}) {{ return Err(OerError::ValueOutOfRange); }}"); }
            let _ = writeln!(out, "{indent}w.write_octet_string(({val_ref}).as_bytes(), {:?})?;", fixed_size(size));
        }
        TypeExpr::NumericString { size, from } => {
            let _ = writeln!(out, "{indent}if !({}) {{ return Err(OerError::ValueOutOfRange); }}", rust_numeric_check(&format!("({val_ref}).as_bytes()")));
            if let Some(chk) = rust_from_check(&format!("({val_ref}).as_bytes()"), from) { let _ = writeln!(out, "{indent}if !({chk}) {{ return Err(OerError::ValueOutOfRange); }}"); }
            let _ = writeln!(out, "{indent}w.write_octet_string(({val_ref}).as_bytes(), {:?})?;", fixed_size(size));
        }
        TypeExpr::Utf8String { .. } => { let _ = writeln!(out, "{indent}w.write_octet_string(({val_ref}).as_bytes(), None)?;"); }
        TypeExpr::SequenceOf { element, .. } | TypeExpr::SetOf { element, .. } => {
            let _ = writeln!(out, "{indent}w.write_sequence_of_len(({val_ref}).len())?;");
            let _ = writeln!(out, "{indent}for item in ({val_ref}).iter() {{");
            emit_oer_encode(out, &format!("{indent}    "), element, "item", spec, &rctx.with_seq_of(true));
            let _ = writeln!(out, "{indent}}}");
        }
        TypeExpr::Containing { is_bit_string, size, inner } => {
            let _ = writeln!(out, "{indent}{{ let mut _cb = vec![0u8; 4096]; let mut _cw = OerWriter::new(&mut _cb); {{ let w = &mut _cw;");
            emit_oer_encode(out, &format!("{indent}    "), inner, val_ref, spec, rctx);
            let _ = writeln!(out, "{indent}}} let _cbytes = _cw.finish();");
            if *is_bit_string { let _ = writeln!(out, "{indent}w.write_bit_string(_cbytes, _cbytes.len() * 8, {:?})?; }}", fixed_size(size)); }
            else { let _ = writeln!(out, "{indent}w.write_octet_string(_cbytes, {:?})?; }}", fixed_size(size)); }
        }
        TypeExpr::OpenType { class_name, field_name, .. } => {
            if let Some(Some(fixed)) = resolve_open_type_field(spec, class_name, field_name) { emit_oer_encode(out, indent, fixed, val_ref, spec, rctx); }
            else { let _ = writeln!(out, "{indent}w.write_length(({val_ref}).len())?; w.write_bytes(({val_ref}).as_slice())?;"); }
        }
        TypeExpr::Reference(_) => {
            if rctx.use_depth { let _ = writeln!(out, "{indent}({val_ref}).encode_oer_d(w, _depth + 1)?;"); }
            else { let _ = writeln!(out, "{indent}({val_ref}).encode_oer(w)?;"); }
        }
        _ => { let _ = writeln!(out, "{indent}return Err(OerError::UnsupportedLength);"); }
    }
}

fn emit_oer_str_decode(size: &Option<IntRange>, checks: Vec<String>) -> String {
    let read_part = match fixed_size(size) {
        Some(n) => format!("let mut _b = vec![0u8; {n}]; r.read_bytes(&mut _b)?;"),
        None => "let _l = r.read_length()?; let mut _b = vec![0u8; _l]; r.read_bytes(&mut _b)?;".to_owned(),
    };
    let chk_part: String = checks.into_iter().map(|c| format!(" if !({c}) {{ return Err(OerError::NonCanonicalEncoding); }}")).collect();
    format!("{{ {read_part}{chk_part} String::from_utf8(_b).map_err(|_| OerError::NonCanonicalEncoding)? }}")
}

fn emit_oer_decode_expr(ty: &TypeExpr, spec: &Spec, rctx: &RecCtx<'_>) -> String {
    match ty {
        TypeExpr::Boolean => "r.read_bool()?".to_owned(),
        TypeExpr::Null => "()".to_owned(),
        TypeExpr::Integer { range: Some(r), .. } => format!("r.read_constrained_int({}, {}, {})?", r.min, r.max, r.extensible),
        TypeExpr::Integer { range: None, .. } => "r.read_var_signed_int()?".to_owned(),
        TypeExpr::OctetString { size } => match fixed_size(size) {
            Some(n) => format!("{{ let mut _b = vec![0u8; {n}]; r.read_bytes(&mut _b)?; _b }}"),
            None => "{ let _l = r.read_length()?; let mut _b = vec![0u8; _l]; r.read_bytes(&mut _b)?; _b }".to_owned(),
        },
        TypeExpr::BitString { size, .. } => match fixed_size(size) {
            Some(n) => format!("{{ let mut _b = vec![0u8; {}]; r.read_bytes(&mut _b)?; (_b, {n}) }}", (n + 7) / 8),
            None => "{ let _l = r.read_length()?; if _l == 0 { return Err(OerError::NonCanonicalEncoding); } let _u = r.read_u8()? as usize; if _u > 7 { return Err(OerError::NonCanonicalEncoding); } let _nb = _l - 1; let mut _b = vec![0u8; _nb]; r.read_bytes(&mut _b)?; let _bl = (_nb * 8).checked_sub(_u).ok_or(OerError::NonCanonicalEncoding)?; (_b, _bl) }".to_owned(),
        },
        TypeExpr::Ia5String { size, from } => {
            let mut checks = Vec::new();
            if let Some(fc) = rust_from_check("_b", from) { checks.push(fc); }
            emit_oer_str_decode(size, checks)
        }
        TypeExpr::VisibleString { size, from } => {
            let mut checks = vec![rust_visible_check("_b")];
            if let Some(fc) = rust_from_check("_b", from) { checks.push(fc); }
            emit_oer_str_decode(size, checks)
        }
        TypeExpr::PrintableString { size, from } => {
            let mut checks = vec![rust_printable_check("_b")];
            if let Some(fc) = rust_from_check("_b", from) { checks.push(fc); }
            emit_oer_str_decode(size, checks)
        }
        TypeExpr::NumericString { size, from } => {
            let mut checks = vec![rust_numeric_check("_b")];
            if let Some(fc) = rust_from_check("_b", from) { checks.push(fc); }
            emit_oer_str_decode(size, checks)
        }
        TypeExpr::Utf8String { .. } => "{ let _l = r.read_length()?; let mut _b = vec![0u8; _l]; r.read_bytes(&mut _b)?; String::from_utf8(_b).map_err(|_| OerError::NonCanonicalEncoding)? }".to_owned(),
        TypeExpr::SequenceOf { element, .. } | TypeExpr::SetOf { element, .. } => format!("{{ let _n = r.read_sequence_of_len()?; let mut _items = Vec::with_capacity(_n); for _ in 0.._n {{ _items.push({}); }} _items }}", emit_oer_decode_expr(element, spec, &rctx.with_seq_of(true))),
        TypeExpr::Containing { is_bit_string, size, inner } => {
            let raw_dec = if *is_bit_string { emit_oer_decode_expr(&TypeExpr::BitString { size: size.clone(), named: Vec::new() }, spec, rctx) } else { emit_oer_decode_expr(&TypeExpr::OctetString { size: size.clone() }, spec, rctx) };
            let bytes_expr = if *is_bit_string { "_raw.0" } else { "_raw" };
            format!("{{ let _raw = {raw_dec}; let mut _cr = OerReader::new(&{bytes_expr}); let r = &mut _cr; {} }}", emit_oer_decode_expr(inner, spec, rctx))
        }
        TypeExpr::OpenType { class_name, field_name, .. } => {
            if let Some(Some(fixed)) = resolve_open_type_field(spec, class_name, field_name) { emit_oer_decode_expr(fixed, spec, rctx) }
            else { "{ let _l = r.read_length()?; let mut _b = vec![0u8; _l]; r.read_bytes(&mut _b)?; _b }".to_owned() }
        }
        TypeExpr::Reference(name) => {
            let call = if rctx.use_depth { format!("{}::decode_oer_d(r, _depth + 1)?", to_pascal_case(name)) } else { format!("{}::decode_oer(r)?", to_pascal_case(name)) };
            if rctx.needs_box(name) { format!("Box::new({call})") } else { call }
        }
        _ => "return Err(OerError::UnsupportedLength)".to_owned(),
    }
}

fn emit_oer_open_type_enum(out: &mut String, enum_name: &str, key_ty: &TypeExpr, entries: &[ResolvedOpenEntry], spec: &Spec, rctx: &RecCtx<'_>) {
    let key_rs = rust_type_spec(key_ty, spec, None, rctx);
    let _ = writeln!(out, "#[derive(Debug, Clone, PartialEq, Eq)]\npub enum {enum_name} {{");
    for e in entries {
        if matches!(e.ty, TypeExpr::Null) { let _ = writeln!(out, "    {},", e.variant); }
        else { let _ = writeln!(out, "    {}({}),", e.variant, rust_type_spec(&e.ty, spec, None, rctx)); }
    }
    let _ = writeln!(out, "    Unknown(Vec<u8>),\n}}\nimpl {enum_name} {{");
    if rctx.use_depth {
        let _ = writeln!(out, "    pub fn encode_oer_for(&self, w: &mut OerWriter<'_>, _key: &{key_rs}) -> Result<(), OerError> {{ self.encode_oer_for_d(w, _key, 0) }}");
        let _ = writeln!(out, "    pub fn decode_oer_for(r: &mut OerReader<'_>, _key: &{key_rs}) -> Result<Self, OerError> {{ Self::decode_oer_for_d(r, _key, 0) }}");
        let _ = writeln!(out, "    pub fn encode_oer_for_d(&self, w: &mut OerWriter<'_>, _key: &{key_rs}, _depth: usize) -> Result<(), OerError> {{");
        let _ = writeln!(out, "        if _depth >= ASN1X_MAX_DEPTH {{ return Err(OerError::NonCanonicalEncoding); }}");
    } else {
        let _ = writeln!(out, "    pub fn encode_oer_for(&self, w: &mut OerWriter<'_>, _key: &{key_rs}) -> Result<(), OerError> {{");
    }
    let _ = writeln!(out, "        let mut _eb = vec![0u8; 4096]; let mut _ew = OerWriter::new(&mut _eb);\n        match self {{");
    for e in entries {
        let pat = oer_key_match_pat(&e.key, key_ty, spec);
        if matches!(e.ty, TypeExpr::Null) { let _ = writeln!(out, "            Self::{} => {{ if !matches!(_key, {pat}) {{ return Err(OerError::ValueOutOfRange); }} return w.write_length(0); }}", e.variant); }
        else {
            let _ = writeln!(out, "            Self::{}(v) => {{ if !matches!(_key, {pat}) {{ return Err(OerError::ValueOutOfRange); }} let w = &mut _ew;", e.variant);
            emit_oer_encode(out, "                ", &e.ty, "v", spec, rctx);
            let _ = writeln!(out, "            }}");
        }
    }
    let _ = writeln!(out, "            Self::Unknown(raw) => {{ w.write_length(raw.len())?; return w.write_bytes(raw.as_slice()); }}\n        }}\n        let _pl = _ew.finish(); w.write_length(_pl.len())?; w.write_bytes(_pl)\n    }}");
    if rctx.use_depth {
        let _ = writeln!(out, "    pub fn decode_oer_for_d(r: &mut OerReader<'_>, _key: &{key_rs}, _depth: usize) -> Result<Self, OerError> {{");
        let _ = writeln!(out, "        if _depth >= ASN1X_MAX_DEPTH {{ return Err(OerError::NonCanonicalEncoding); }}");
    } else {
        let _ = writeln!(out, "    pub fn decode_oer_for(r: &mut OerReader<'_>, _key: &{key_rs}) -> Result<Self, OerError> {{");
    }
    let _ = writeln!(out, "        let _ol = r.read_length()?; let mut _ob = vec![0u8; _ol]; r.read_bytes(&mut _ob)?;\n        match _key {{");
    for e in entries {
        let pat = oer_key_match_pat(&e.key, key_ty, spec);
        if matches!(e.ty, TypeExpr::Null) { let _ = writeln!(out, "            {pat} => Ok(Self::{}),", e.variant); }
        else { let _ = writeln!(out, "            {pat} => {{ let mut _or = OerReader::new(&_ob); let r = &mut _or; Ok(Self::{}({})) }}", e.variant, emit_oer_decode_expr(&e.ty, spec, rctx)); }
    }
    let _ = writeln!(out, "            _ => Ok(Self::Unknown(_ob)),\n        }}\n    }}\n}}\n");
}

struct OpenFieldMeta { field_name: String, enum_name: String, key_field_name: String }

fn collect_open_fields(out: &mut String, ty_name: &str, fields: &[Field], spec: &Spec, rctx: &RecCtx<'_>) -> Vec<OpenFieldMeta> {
    let mut metas = Vec::new();
    for f in fields {
        if let TypeExpr::OpenType { class_name, field_name, object_set: Some(os_name), at_field: Some(at_nm) } = &f.ty {
            if matches!(resolve_open_type_field(spec, class_name, field_name), Some(None)) {
                let Some(key_f) = fields.iter().find(|sf| sf.name == *at_nm) else { continue; };
                let kcf = match &key_f.ty { TypeExpr::OpenType { field_name: kfn, .. } => kfn.as_str(), _ => at_nm.as_str() };
                let entries = resolve_object_set_entries(spec, os_name, kcf, field_name);
                if !entries.is_empty() {
                    let enum_name = format!("{ty_name}{}", to_pascal_case(&f.name));
                    emit_oer_open_type_enum(out, &enum_name, &key_f.ty, &entries, spec, rctx);
                    metas.push(OpenFieldMeta { field_name: f.name.clone(), enum_name, key_field_name: at_nm.clone() });
                }
            }
        }
    }
    metas
}

fn emit_seq_oer(out: &mut String, ty_name: &str, fields: &[Field], extensible: bool, extensions: &[ExtItem], spec: &Spec, rctx: &RecCtx<'_>) {
    for (i, ext) in extensions.iter().enumerate() { if let ExtItem::Group(gfields) = ext { emit_seq_oer(out, &format!("{ty_name}Ext{i}"), gfields, false, &[], spec, rctx); } }
    let open_metas = collect_open_fields(out, ty_name, fields, spec, rctx);
    let find_meta = |fname: &str| open_metas.iter().find(|m| m.field_name == fname);
    let assignments = &spec.module.assignments;
    let opt_fields: Vec<_> = fields.iter().filter(|f| f.optional || f.default.is_some()).collect();
    let total_bits = usize::from(extensible) + opt_fields.len();
    let preamble_bytes = (total_bits + 7) / 8;
    let _ = writeln!(out, "#[derive(Debug, Clone, PartialEq, Eq)]\npub struct {ty_name} {{");
    for f in fields {
        let fname = to_snake_case(&f.name);
        let fty = rust_type_spec(&f.ty, spec, find_meta(&f.name).map(|m| m.enum_name.as_str()), rctx);
        if f.optional { let _ = writeln!(out, "    pub {fname}: Option<{fty}>,"); } else { let _ = writeln!(out, "    pub {fname}: {fty},"); }
    }
    for (i, ext) in extensions.iter().enumerate() {
        match ext {
            ExtItem::Single(f) => { let _ = writeln!(out, "    pub {}: Option<{}>,", to_snake_case(&f.name), rust_type_spec(&f.ty, spec, None, rctx)); }
            ExtItem::Group(_) => { let _ = writeln!(out, "    pub ext_{i}: Option<{ty_name}Ext{i}>,"); }
        }
    }
    let _ = writeln!(out, "}}\nimpl {ty_name} {{");
    if rctx.use_depth {
        let _ = writeln!(out, "    pub fn encode_oer(&self, w: &mut OerWriter<'_>) -> Result<(), OerError> {{ self.encode_oer_d(w, 0) }}");
        let _ = writeln!(out, "    pub fn encode_oer_d(&self, w: &mut OerWriter<'_>, _depth: usize) -> Result<(), OerError> {{");
        let _ = writeln!(out, "        if _depth >= ASN1X_MAX_DEPTH {{ return Err(OerError::NonCanonicalEncoding); }}");
    } else { let _ = writeln!(out, "    pub fn encode_oer(&self, w: &mut OerWriter<'_>) -> Result<(), OerError> {{"); }
    if extensible && !extensions.is_empty() {
        let checks: Vec<String> = extensions.iter().enumerate().map(|(i, e)| match e { ExtItem::Single(f) => format!("self.{}.is_some()", to_snake_case(&f.name)), ExtItem::Group(_) => format!("self.ext_{i}.is_some()") }).collect();
        let _ = writeln!(out, "        let _has_ext = {};", checks.join(" || "));
    }
    for f in fields.iter().filter(|f| !f.optional && f.default.is_some()) {
        let fname = to_snake_case(&f.name);
        let eq = oer_default_eq_expr(&format!("self.{fname}"), &f.ty, f.default.as_ref().unwrap(), assignments);
        let _ = writeln!(out, "        let _is_def_{fname} = {eq};");
    }
    if total_bits > 0 {
        let opt_exprs: Vec<String> = opt_fields.iter().map(|f| { let fname = to_snake_case(&f.name); if f.optional { format!("self.{fname}.is_some()") } else { format!("!_is_def_{fname}") } }).collect();
        let ext_expr = if extensible && !extensions.is_empty() { "_has_ext" } else { "false" };
        let _ = writeln!(out, "        w.write_seq_preamble({ext_expr}, {extensible}, &[{}])?;", opt_exprs.join(", "));
    }
    for f in fields {
        let fname = to_snake_case(&f.name);
        if let Some(meta) = find_meta(&f.name) {
            let kname = to_snake_case(&meta.key_field_name);
            let call = if rctx.use_depth { format!("encode_oer_for_d(w, &self.{kname}, _depth + 1)?") } else { format!("encode_oer_for(w, &self.{kname})?") };
            if f.optional { let _ = writeln!(out, "        if let Some(v) = &self.{fname} {{ v.{call}; }}"); } else { let _ = writeln!(out, "        self.{fname}.{call};"); }
        } else if f.optional {
            let _ = writeln!(out, "        if let Some(v) = &self.{fname} {{");
            emit_oer_encode(out, "            ", &f.ty, "v", spec, rctx);
            let _ = writeln!(out, "        }}");
        } else if f.default.is_some() {
            let _ = writeln!(out, "        if !_is_def_{fname} {{");
            emit_oer_encode(out, "            ", &f.ty, &format!("&self.{fname}"), spec, rctx);
            let _ = writeln!(out, "        }}");
        } else { emit_oer_encode(out, "        ", &f.ty, &format!("&self.{fname}"), spec, rctx); }
    }
    if extensible && !extensions.is_empty() {
        let ext_cnt = extensions.len();
        let bm_bytes = (ext_cnt + 7) / 8;
        let unused = (8 - (ext_cnt % 8)) % 8;
        let _ = writeln!(out, "        if _has_ext {{\n            let mut _ebm = [0u8; {bm_bytes}];");
        for (i, e) in extensions.iter().enumerate() {
            let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
            let _ = writeln!(out, "            if self.{fnm}.is_some() {{ _ebm[{}] |= 1u8 << {}; }}", i / 8, 7 - (i % 8));
        }
        let _ = writeln!(out, "            w.write_length({})?; w.write_u8({unused})?; w.write_bytes(&_ebm)?;", 1 + bm_bytes);
        for (i, e) in extensions.iter().enumerate() {
            let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
            let _ = writeln!(out, "            if let Some(v) = &self.{fnm} {{\n                let mut _eb = [0u8; 512]; let mut _ew = OerWriter::new(&mut _eb);\n                {{ let w = &mut _ew;");
            match e {
                ExtItem::Single(f) => emit_oer_encode(out, "                    ", &f.ty, "v", spec, rctx),
                ExtItem::Group(_) => {
                    if rctx.use_depth { let _ = writeln!(out, "                    v.encode_oer_d(w, _depth + 1)?;"); }
                    else { let _ = writeln!(out, "                    v.encode_oer(w)?;"); }
                }
            }
            let _ = writeln!(out, "                }}\n                let _pl = _ew.finish(); w.write_length(_pl.len())?; w.write_bytes(_pl)?;\n            }}");
        }
        let _ = writeln!(out, "        }}");
    }
    let _ = writeln!(out, "        Ok(())\n    }}");
    if rctx.use_depth {
        let _ = writeln!(out, "    pub fn decode_oer(r: &mut OerReader<'_>) -> Result<Self, OerError> {{ Self::decode_oer_d(r, 0) }}");
        let _ = writeln!(out, "    pub fn decode_oer_d(r: &mut OerReader<'_>, _depth: usize) -> Result<Self, OerError> {{");
        let _ = writeln!(out, "        if _depth >= ASN1X_MAX_DEPTH {{ return Err(OerError::NonCanonicalEncoding); }}");
    } else { let _ = writeln!(out, "    pub fn decode_oer(r: &mut OerReader<'_>) -> Result<Self, OerError> {{"); }
    if preamble_bytes > 0 { let _ = writeln!(out, "        let mut _pre = [0u8; {preamble_bytes}]; r.read_bytes(&mut _pre)?;"); }
    let mut bit_idx = 0usize;
    if extensible { let _ = writeln!(out, "        let _ext_bit = (_pre[0] & 0x80) != 0;"); bit_idx = 1; }
    for f in &opt_fields { let _ = writeln!(out, "        let _has_{} = (_pre[{}] & (1u8 << {})) != 0;", to_snake_case(&f.name), bit_idx / 8, 7 - (bit_idx % 8)); bit_idx += 1; }
    for f in fields {
        let fname = to_snake_case(&f.name);
        let dec = if let Some(meta) = find_meta(&f.name) {
            if rctx.use_depth { format!("{}::decode_oer_for_d(r, &{}, _depth + 1)?", meta.enum_name, to_snake_case(&meta.key_field_name)) }
            else { format!("{}::decode_oer_for(r, &{})?", meta.enum_name, to_snake_case(&meta.key_field_name)) }
        } else { emit_oer_decode_expr(&f.ty, spec, rctx) };
        if f.optional { let _ = writeln!(out, "        let {fname} = if _has_{fname} {{ Some({dec}) }} else {{ None }};"); }
        else if let Some(def) = &f.default { let _ = writeln!(out, "        let {fname} = if _has_{fname} {{ {dec} }} else {{ {} }};", oer_default_expr(&f.ty, def, assignments)); }
        else { let _ = writeln!(out, "        let {fname} = {dec}; "); }
    }
    for (i, e) in extensions.iter().enumerate() { let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") }; let _ = writeln!(out, "        let mut {fnm} = None;"); }
    if extensible {
        let _ = writeln!(out, "        if _ext_bit {{\n            let _blen = r.read_length()?; if _blen == 0 {{ return Err(OerError::NonCanonicalEncoding); }}\n            let _unused = r.read_u8()? as usize; if _unused > 7 {{ return Err(OerError::NonCanonicalEncoding); }}\n            let _nb = _blen - 1; let mut _bm = vec![0u8; _nb]; r.read_bytes(&mut _bm)?;\n            let _cnt = (_nb * 8).checked_sub(_unused).ok_or(OerError::NonCanonicalEncoding)?;\n            for _i in 0.._cnt {{\n                if ((_bm[_i / 8] >> (7 - (_i % 8))) & 1) == 0 {{ continue; }}\n                let _ol = r.read_length()?; let mut _ob = vec![0u8; _ol]; r.read_bytes(&mut _ob)?;\n                match _i {{");
        for (i, e) in extensions.iter().enumerate() {
            let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
            let dec = match e {
                ExtItem::Single(f) => emit_oer_decode_expr(&f.ty, spec, rctx),
                ExtItem::Group(_) => if rctx.use_depth { format!("{ty_name}Ext{i}::decode_oer_d(r, _depth + 1)?") } else { format!("{ty_name}Ext{i}::decode_oer(r)?") },
            };
            let _ = writeln!(out, "                    {i} => {{ let mut _or = OerReader::new(&_ob); let r = &mut _or; {fnm} = Some({dec}); }}");
        }
        let _ = writeln!(out, "                    _ => {{}},\n                }}\n            }}\n        }}");
    }
    let _ = writeln!(out, "        Ok(Self {{");
    for f in fields { let _ = writeln!(out, "            {},", to_snake_case(&f.name)); }
    for (i, e) in extensions.iter().enumerate() { let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") }; let _ = writeln!(out, "            {fnm},"); }
    let _ = writeln!(out, "        }})\n    }}\n}}\n");
}

pub fn generate_rust_oer_spec(spec: &Spec) -> String {
    let module = &spec.module;
    let rust_rec = compute_recursion_info(spec, false);
    let depth_rec = compute_recursion_info(spec, true);
    let use_depth = depth_rec.has_recursion;
    let mut out = String::new();
    let _ = writeln!(out, "// Generated by asn1x (COER / ITU-T X.696) from module `{}`\n#![allow(dead_code, unused_variables, unused_parens, clippy::all)]", module.name);
    let _ = writeln!(out, "use asn1_oer::{{OerError, OerReader, OerWriter}};\n");
    if use_depth { let _ = writeln!(out, "pub const ASN1X_MAX_DEPTH: usize = 32;\n"); }
    for assign in &module.assignments {
        let ty_name = to_pascal_case(&assign.name);
        let rctx = RecCtx { owner: &assign.name, rust_rec: &rust_rec, use_depth, in_seq_of: false };
        match &assign.ty {
            TypeExpr::Sequence { fields, extensible, extensions } | TypeExpr::Set { fields, extensible, extensions } => emit_seq_oer(&mut out, &ty_name, fields, *extensible, extensions, spec, &rctx),
            TypeExpr::Choice { alternatives, extensible, extensions } => {
                let ext_alts = flatten_choice_extensions(extensions);
                let _ = writeln!(out, "#[derive(Debug, Clone, PartialEq, Eq)]\npub enum {ty_name} {{");
                for alt in alternatives.iter().chain(ext_alts.iter().copied()) {
                    let vname = to_pascal_case(&alt.name);
                    if matches!(alt.ty, TypeExpr::Null) { let _ = writeln!(out, "    {vname},"); } else { let _ = writeln!(out, "    {vname}({}),", rust_type_spec(&alt.ty, spec, None, &rctx)); }
                }
                if *extensible { let _ = writeln!(out, "    UnknownExtension(u32),"); }
                let _ = writeln!(out, "}}\nimpl {ty_name} {{");
                if use_depth {
                    let _ = writeln!(out, "    pub fn encode_oer(&self, w: &mut OerWriter<'_>) -> Result<(), OerError> {{ self.encode_oer_d(w, 0) }}");
                    let _ = writeln!(out, "    pub fn encode_oer_d(&self, w: &mut OerWriter<'_>, _depth: usize) -> Result<(), OerError> {{");
                    let _ = writeln!(out, "        if _depth >= ASN1X_MAX_DEPTH {{ return Err(OerError::NonCanonicalEncoding); }}");
                } else { let _ = writeln!(out, "    pub fn encode_oer(&self, w: &mut OerWriter<'_>) -> Result<(), OerError> {{"); }
                let _ = writeln!(out, "        match self {{");
                for (idx, alt) in alternatives.iter().enumerate() {
                    let vname = to_pascal_case(&alt.name);
                    if matches!(alt.ty, TypeExpr::Null) { let _ = writeln!(out, "            Self::{vname} => {{ w.write_choice_ctx_tag({idx})?; Ok(()) }}"); }
                    else { let _ = writeln!(out, "            Self::{vname}(v) => {{ w.write_choice_ctx_tag({idx})?;"); emit_oer_encode(&mut out, "                ", &alt.ty, "v", spec, &rctx); let _ = writeln!(out, "                Ok(()) }}"); }
                }
                for (ext_idx, alt) in ext_alts.iter().enumerate() {
                    let tag = alternatives.len() + ext_idx;
                    let vname = to_pascal_case(&alt.name);
                    if matches!(alt.ty, TypeExpr::Null) { let _ = writeln!(out, "            Self::{vname} => {{ w.write_choice_ctx_tag({tag})?; w.write_length(0)?; Ok(()) }}"); }
                    else {
                        let _ = writeln!(out, "            Self::{vname}(v) => {{ w.write_choice_ctx_tag({tag})?;\n                let mut _eb = [0u8; 512]; let mut _ew = OerWriter::new(&mut _eb);\n                {{ let w = &mut _ew;");
                        emit_oer_encode(&mut out, "                    ", &alt.ty, "v", spec, &rctx);
                        let _ = writeln!(out, "                }}\n                let _pl = _ew.finish(); w.write_length(_pl.len())?; w.write_bytes(_pl)?; Ok(()) }}");
                    }
                }
                if *extensible { let _ = writeln!(out, "            Self::UnknownExtension(_) => Err(OerError::InvalidTag), "); }
                let _ = writeln!(out, "        }}\n    }}");
                if use_depth {
                    let _ = writeln!(out, "    pub fn decode_oer(r: &mut OerReader<'_>) -> Result<Self, OerError> {{ Self::decode_oer_d(r, 0) }}");
                    let _ = writeln!(out, "    pub fn decode_oer_d(r: &mut OerReader<'_>, _depth: usize) -> Result<Self, OerError> {{");
                    let _ = writeln!(out, "        if _depth >= ASN1X_MAX_DEPTH {{ return Err(OerError::NonCanonicalEncoding); }}");
                } else { let _ = writeln!(out, "    pub fn decode_oer(r: &mut OerReader<'_>) -> Result<Self, OerError> {{"); }
                let _ = writeln!(out, "        match r.read_choice_ctx_tag()? {{");
                for (idx, alt) in alternatives.iter().enumerate() {
                    let vname = to_pascal_case(&alt.name);
                    if matches!(alt.ty, TypeExpr::Null) { let _ = writeln!(out, "            {idx} => Ok(Self::{vname}),"); } else { let _ = writeln!(out, "            {idx} => Ok(Self::{vname}({})),", emit_oer_decode_expr(&alt.ty, spec, &rctx)); }
                }
                for (ext_idx, alt) in ext_alts.iter().enumerate() {
                    let tag = alternatives.len() + ext_idx;
                    let vname = to_pascal_case(&alt.name);
                    if matches!(alt.ty, TypeExpr::Null) { let _ = writeln!(out, "            {tag} => {{ let _ol = r.read_length()?; let mut _ob = vec![0u8; _ol]; r.read_bytes(&mut _ob)?; Ok(Self::{vname}) }}"); }
                    else { let _ = writeln!(out, "            {tag} => {{ let _ol = r.read_length()?; let mut _ob = vec![0u8; _ol]; r.read_bytes(&mut _ob)?; let mut _or = OerReader::new(&_ob); let r = &mut _or; Ok(Self::{vname}({})) }}", emit_oer_decode_expr(&alt.ty, spec, &rctx)); }
                }
                if *extensible { let _ = writeln!(out, "            _tag => {{ let _ol = r.read_length()?; let mut _ob = vec![0u8; _ol]; r.read_bytes(&mut _ob)?; Ok(Self::UnknownExtension(_tag)) }},"); } else { let _ = writeln!(out, "            _ => Err(OerError::InvalidTag),"); }
                let _ = writeln!(out, "        }}\n    }}\n}}\n");
            }
            TypeExpr::Enumerated { items, extensible } => {
                let vals = resolve_enum_values(items);
                let _ = writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq)]\npub enum {ty_name} {{");
                for (name, val) in &vals { let _ = writeln!(out, "    /// ASN.1 value {val}\n    {},", to_pascal_case(name)); }
                if *extensible { let _ = writeln!(out, "    UnknownExtension(i128),"); }
                let _ = writeln!(out, "}}\nimpl {ty_name} {{");
                if use_depth {
                    let _ = writeln!(out, "    pub fn encode_oer_d(&self, w: &mut OerWriter<'_>, _depth: usize) -> Result<(), OerError> {{ self.encode_oer(w) }}");
                    let _ = writeln!(out, "    pub fn decode_oer_d(r: &mut OerReader<'_>, _depth: usize) -> Result<Self, OerError> {{ Self::decode_oer(r) }}");
                }
                let _ = writeln!(out, "    pub fn encode_oer(&self, w: &mut OerWriter<'_>) -> Result<(), OerError> {{\n        match self {{");
                for (name, val) in &vals { let _ = writeln!(out, "            Self::{} => w.write_enumerated({val}),", to_pascal_case(name)); }
                if *extensible { let _ = writeln!(out, "            Self::UnknownExtension(v) => w.write_enumerated(*v), "); }
                let _ = writeln!(out, "        }}\n    }}\n    pub fn decode_oer(r: &mut OerReader<'_>) -> Result<Self, OerError> {{\n        match r.read_enumerated()? {{");
                for (name, val) in &vals { let _ = writeln!(out, "            {val} => Ok(Self::{}),", to_pascal_case(name)); }
                if *extensible { let _ = writeln!(out, "            v => Ok(Self::UnknownExtension(v)),"); } else { let _ = writeln!(out, "            _ => Err(OerError::ValueOutOfRange),"); }
                let _ = writeln!(out, "        }}\n    }}\n}}\n");
            }
            other => {
                let _ = writeln!(out, "#[derive(Debug, Clone, PartialEq, Eq)]\npub struct {ty_name}(pub {});\nimpl {ty_name} {{", rust_type_spec(other, spec, None, &rctx));
                if use_depth {
                    let _ = writeln!(out, "    pub fn encode_oer(&self, w: &mut OerWriter<'_>) -> Result<(), OerError> {{ self.encode_oer_d(w, 0) }}");
                    let _ = writeln!(out, "    pub fn encode_oer_d(&self, w: &mut OerWriter<'_>, _depth: usize) -> Result<(), OerError> {{ if _depth >= ASN1X_MAX_DEPTH {{ return Err(OerError::NonCanonicalEncoding); }}");
                } else { let _ = writeln!(out, "    pub fn encode_oer(&self, w: &mut OerWriter<'_>) -> Result<(), OerError> {{"); }
                emit_oer_encode(&mut out, "        ", other, "&self.0", spec, &rctx);
                let _ = writeln!(out, "        Ok(())\n    }}");
                if use_depth {
                    let _ = writeln!(out, "    pub fn decode_oer(r: &mut OerReader<'_>) -> Result<Self, OerError> {{ Self::decode_oer_d(r, 0) }}");
                    let _ = writeln!(out, "    pub fn decode_oer_d(r: &mut OerReader<'_>, _depth: usize) -> Result<Self, OerError> {{ if _depth >= ASN1X_MAX_DEPTH {{ return Err(OerError::NonCanonicalEncoding); }} Ok(Self({})) }}\n}}\n", emit_oer_decode_expr(other, spec, &rctx));
                } else { let _ = writeln!(out, "    pub fn decode_oer(r: &mut OerReader<'_>) -> Result<Self, OerError> {{ Ok(Self({})) }}\n}}\n", emit_oer_decode_expr(other, spec, &rctx)); }
            }
        }
    }
    out
}

pub fn generate_rust_oer(module: &Module) -> String {
    let spec = Spec { module: module.clone(), classes: Vec::new(), objects: Vec::new(), object_sets: Vec::new() };
    generate_rust_oer_spec(&spec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use asn1_ast::{ClassField, InfoObject, InfoObjectClass, InfoObjectSet, TaggingMode};

    #[test]
    fn emits_oer_defaults_strings_and_choice_extensions() {
        let module = Module {
            name: "Demo8Oer".to_owned(),
            tagging: TaggingMode::Automatic,
            extensibility_implied: false,
            imports: Vec::new(),
            assignments: vec![
                Assignment {
                    name: "Msg".to_owned(),
                    ty: TypeExpr::Sequence {
                        extensible: false,
                        fields: vec![
                            Field { name: "flag".to_owned(), ty: TypeExpr::Boolean, optional: false, default: Some(DefaultValue::Bool(true)) },
                            Field { name: "label".to_owned(), ty: TypeExpr::VisibleString { size: None, from: None }, optional: false, default: Some(DefaultValue::Str("ok".to_owned())) },
                            Field { name: "code".to_owned(), ty: TypeExpr::PrintableString { size: None, from: None }, optional: false, default: None },
                        ],
                        extensions: Vec::new(),
                    },
                },
                Assignment {
                    name: "Pick".to_owned(),
                    ty: TypeExpr::Choice {
                        extensible: true,
                        alternatives: vec![Field { name: "a".to_owned(), ty: TypeExpr::Boolean, optional: false, default: None }],
                        extensions: vec![
                            ExtItem::Single(Field { name: "b".to_owned(), ty: TypeExpr::Null, optional: false, default: None }),
                            ExtItem::Group(vec![Field { name: "c".to_owned(), ty: TypeExpr::Boolean, optional: false, default: None }]),
                        ],
                    },
                },
            ],
        };
        let code = generate_rust_oer(&module);
        assert!(code.contains("let _is_def_flag = self.flag == true;"));
        assert!(code.contains("let _is_def_label = self.label.as_str() == \"ok\";"));
        assert!(code.contains("0x20u8..=0x7eu8"));
        assert!(code.contains("w.write_choice_ctx_tag(1)?; w.write_length(0)?;"));
        assert!(code.contains("w.write_choice_ctx_tag(2)?;"));
    }

    #[test]
    fn emits_oer_numeric_from_and_set() {
        let module = Module {
            name: "Demo9Oer".to_owned(),
            tagging: TaggingMode::Automatic,
            extensibility_implied: false,
            imports: Vec::new(),
            assignments: vec![
                Assignment { name: "Pin".to_owned(), ty: TypeExpr::NumericString { size: Some(IntRange { min: 1, max: 8, extensible: false }), from: None } },
                Assignment { name: "Hex".to_owned(), ty: TypeExpr::Ia5String { size: Some(IntRange { min: 2, max: 4, extensible: false }), from: Some(b"0123456789ABCDEF".to_vec()) } },
                Assignment { name: "BoxSet".to_owned(), ty: TypeExpr::Set { extensible: false, fields: vec![Field { name: "a".to_owned(), ty: TypeExpr::Boolean, optional: false, default: None }], extensions: Vec::new() } },
                Assignment { name: "FlagSet".to_owned(), ty: TypeExpr::SetOf { size: Some(IntRange { min: 1, max: 4, extensible: false }), element: Box::new(TypeExpr::Boolean) } },
            ],
        };
        let code = generate_rust_oer(&module);
        assert!(code.contains("0x30u8..=0x39u8"));
        assert!(code.contains("binary_search"));
        assert!(code.contains("pub struct BoxSet"));
        assert!(code.contains("pub struct FlagSet(pub Vec<bool>);"));
    }

    #[test]
    fn emits_oer_ioc_open_type_dispatcher_and_containing() {
        let spec = Spec {
            module: Module {
                name: "Demo10Oer".to_owned(),
                tagging: TaggingMode::Automatic,
                extensibility_implied: false,
                imports: Vec::new(),
                assignments: vec![
                    Assignment {
                        name: "ProtocolIE".to_owned(),
                        ty: TypeExpr::Sequence {
                            extensible: false,
                            fields: vec![
                                Field { name: "id".to_owned(), ty: TypeExpr::OpenType { class_name: "MY-IE".to_owned(), field_name: "id".to_owned(), object_set: Some("MyIEs".to_owned()), at_field: None }, optional: false, default: None },
                                Field { name: "value".to_owned(), ty: TypeExpr::OpenType { class_name: "MY-IE".to_owned(), field_name: "Value".to_owned(), object_set: Some("MyIEs".to_owned()), at_field: Some("id".to_owned()) }, optional: false, default: None },
                            ],
                            extensions: Vec::new(),
                        },
                    },
                    Assignment {
                        name: "Wrap".to_owned(),
                        ty: TypeExpr::Containing { is_bit_string: false, size: None, inner: Box::new(TypeExpr::Boolean) },
                    },
                ],
            },
            classes: vec![InfoObjectClass {
                name: "MY-IE".to_owned(),
                fields: vec![
                    ClassField { name: "id".to_owned(), ty: Some(TypeExpr::Integer { range: Some(IntRange { min: 0, max: 255, extensible: false }), named: Vec::new() }), unique: true, optional: false },
                    ClassField { name: "Value".to_owned(), ty: None, unique: false, optional: false },
                ],
                syntax: Vec::new(),
            }],
            objects: vec![InfoObject {
                name: "ie-Count".to_owned(),
                class_name: "MY-IE".to_owned(),
                values: vec![
                    ("id".to_owned(), ObjectFieldVal::Int(1)),
                    ("Value".to_owned(), ObjectFieldVal::Type(TypeExpr::Boolean)),
                ],
            }],
            object_sets: vec![InfoObjectSet {
                name: "MyIEs".to_owned(),
                class_name: "MY-IE".to_owned(),
                entries: vec![ObjectSetEntry::Ref("ie-Count".to_owned())],
                extensible: true,
            }],
        };
        let code = generate_rust_oer_spec(&spec);
        assert!(code.contains("pub enum ProtocolIEValue"));
        assert!(code.contains("IeCount(bool)"));
        assert!(code.contains("pub struct Wrap(pub bool);"));
    }

    #[test]
    fn emits_oer_recursive_types_with_box_and_depth_guard() {
        let module = Module {
            name: "DemoRecOer".to_owned(),
            tagging: TaggingMode::Automatic,
            extensibility_implied: false,
            imports: Vec::new(),
            assignments: vec![Assignment {
                name: "Node".to_owned(),
                ty: TypeExpr::Sequence {
                    extensible: false,
                    fields: vec![
                        Field { name: "val".to_owned(), ty: TypeExpr::Integer { range: Some(IntRange { min: 0, max: 255, extensible: false }), named: Vec::new() }, optional: false, default: None },
                        Field { name: "next".to_owned(), ty: TypeExpr::Reference("Node".to_owned()), optional: true, default: None },
                    ],
                    extensions: Vec::new(),
                },
            }],
        };
        let code = generate_rust_oer(&module);
        assert!(code.contains("pub const ASN1X_MAX_DEPTH: usize = 32;"));
        assert!(code.contains("pub next: Option<Box<Node>>, "));
        assert!(code.contains("Box::new(Node::decode_oer_d(r, _depth + 1)?)"));
    }
}
