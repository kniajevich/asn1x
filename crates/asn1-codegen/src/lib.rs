//! Rust and zero-allocation ISO C99 code generators for ITU-T X.691 (UPER & APER).

pub mod c99;
pub use c99::generate_c99_header;

use asn1_ast::{IntRange, Module, NamedNumber, TypeExpr};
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
    out
}

fn to_snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (i, ch) in name.chars().enumerate() {
        if ch == '-' {
            out.push('_');
        } else if ch.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    match out.as_str() {
        "type" | "match" | "ref" | "in" | "move" | "mod" | "fn" | "let" | "loop" | "use"
        | "struct" | "enum" | "impl" | "trait" | "where" | "as" | "const" | "static" | "mut" => {
            format!("r#{out}")
        }
        _ => out,
    }
}

fn rust_type(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Boolean => "bool".to_owned(),
        TypeExpr::Null => "()".to_owned(),
        TypeExpr::Integer { .. } => "i128".to_owned(),
        TypeExpr::Enumerated { .. } => "u128".to_owned(),
        TypeExpr::OctetString { .. } => "Vec<u8>".to_owned(),
        TypeExpr::BitString { .. } => "Vec<u8>".to_owned(),
        TypeExpr::SequenceOf { element, .. } => format!("Vec<{}>", rust_type(element)),
        TypeExpr::Reference(r) => to_pascal_case(r),
        TypeExpr::Sequence { .. } | TypeExpr::Choice { .. } => "()".to_owned(),
    }
}

fn size_constraint_expr(size: &Option<IntRange>) -> String {
    match size {
        Some(r) => format!(
            "Some(SizeConstraint {{ min: {}, max: {}, extensible: {} }})",
            r.min, r.max, r.extensible
        ),
        None => "None".to_owned(),
    }
}

fn sorted_enum_items(items: &[NamedNumber]) -> Vec<(String, i128)> {
    let mut next_val: i128 = 0;
    let mut resolved: Vec<(String, i128)> = items
        .iter()
        .map(|item| {
            let v = item.value.unwrap_or(next_val);
            next_val = v + 1;
            (item.name.clone(), v)
        })
        .collect();
    // X.691 §14.2: root enumeration items are indexed by ascending numeric value.
    resolved.sort_by_key(|(_, v)| *v);
    resolved
}

fn emit_encode(out: &mut String, indent: &str, ty: &TypeExpr, val_ref: &str) {
    match ty {
        TypeExpr::Boolean => {
            let _ = writeln!(out, "{indent}w.write_bit(*{val_ref})?;");
        }
        TypeExpr::Null => {
            let _ = writeln!(out, "{indent}let _ = {val_ref};");
        }
        TypeExpr::Integer { range: Some(r), .. } => {
            if r.extensible {
                let _ = writeln!(
                    out,
                    "{indent}w.write_extensible_constrained_int(rule, *{val_ref}, {}, {})?;",
                    r.min, r.max
                );
            } else {
                let _ = writeln!(
                    out,
                    "{indent}w.write_constrained_int(rule, *{val_ref}, {}, {})?;",
                    r.min, r.max
                );
            }
        }
        TypeExpr::Integer { range: None, .. } => {
            let _ = writeln!(out, "{indent}w.write_unconstrained_int(rule, *{val_ref})?;");
        }
        TypeExpr::OctetString { size } => {
            let sc = size_constraint_expr(size);
            let _ = writeln!(
                out,
                "{indent}w.write_octet_string(rule, ({val_ref}).as_slice(), {sc})?;"
            );
        }
        TypeExpr::SequenceOf { size, element } => {
            let sc = size_constraint_expr(size);
            let _ = writeln!(
                out,
                "{indent}w.write_sequence_of_len(rule, ({val_ref}).len(), {sc})?;"
            );
            let _ = writeln!(out, "{indent}for item in ({val_ref}).iter() {{");
            emit_encode(out, &format!("{indent}    "), element, "item");
            let _ = writeln!(out, "{indent}}}");
        }
        TypeExpr::Reference(_) => {
            let _ = writeln!(out, "{indent}({val_ref}).encode(w, rule)?;");
        }
        _ => {
            let _ = writeln!(out, "{indent}return Err(CodecError::UnsupportedExtension);");
        }
    }
}

fn emit_decode_expr(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Boolean => "r.read_bit()?".to_owned(),
        TypeExpr::Null => "()".to_owned(),
        TypeExpr::Integer { range: Some(r), .. } => {
            if r.extensible {
                format!(
                    "r.read_extensible_constrained_int(rule, {}, {})?",
                    r.min, r.max
                )
            } else {
                format!("r.read_constrained_int(rule, {}, {})?", r.min, r.max)
            }
        }
        TypeExpr::Integer { range: None, .. } => "r.read_unconstrained_int(rule)?".to_owned(),
        TypeExpr::OctetString { size } => {
            let sc = size_constraint_expr(size);
            format!(
                "{{ let _hdr = r.read_octet_string_header(rule, {sc})?; let mut _buf = vec![0u8; _hdr.len]; r.read_octet_string_body(_hdr, &mut _buf)?; _buf }}"
            )
        }
        TypeExpr::SequenceOf { size, element } => {
            let sc = size_constraint_expr(size);
            let elem_dec = emit_decode_expr(element);
            format!(
                "{{ let _len = r.read_sequence_of_len(rule, {sc})?; let mut _items = Vec::with_capacity(_len); for _ in 0.._len {{ _items.push({elem_dec}); }} _items }}"
            )
        }
        TypeExpr::Reference(name) => {
            format!("{}::decode(r, rule)?", to_pascal_case(name))
        }
        _ => "return Err(CodecError::UnsupportedExtension)".to_owned(),
    }
}

pub fn generate_rust_types(module: &Module) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "// Generated by asn1x from module `{}`", module.name);
    let _ = writeln!(
        out,
        "#![allow(dead_code, unused_variables, unused_parens, clippy::all)]"
    );
    let _ = writeln!(
        out,
        "use asn1_codec_core::{{BitReader, BitWriter, CodecError, EncodingRule, SizeConstraint}};"
    );
    let _ = writeln!(out);

    for assign in &module.assignments {
        let ty_name = to_pascal_case(&assign.name);
        match &assign.ty {
            TypeExpr::Sequence { fields, extensible } => {
                let _ = writeln!(out, "#[derive(Debug, Clone, PartialEq, Eq)]");
                let _ = writeln!(out, "pub struct {ty_name} {{");
                for f in fields {
                    let fname = to_snake_case(&f.name);
                    let fty = rust_type(&f.ty);
                    if f.optional {
                        let _ = writeln!(out, "    pub {fname}: Option<{fty}>,");
                    } else {
                        let _ = writeln!(out, "    pub {fname}: {fty},");
                    }
                }
                let _ = writeln!(out, "}}");
                let _ = writeln!(out, "impl {ty_name} {{");
                let _ = writeln!(
                    out,
                    "    pub fn encode(&self, w: &mut BitWriter<'_>, rule: EncodingRule) -> Result<(), CodecError> {{"
                );
                if *extensible {
                    let _ = writeln!(out, "        w.write_bit(false)?;");
                }
                for f in fields.iter().filter(|f| f.optional) {
                    let fname = to_snake_case(&f.name);
                    let _ = writeln!(out, "        w.write_bit(self.{fname}.is_some())?;");
                }
                for f in fields {
                    let fname = to_snake_case(&f.name);
                    if f.optional {
                        let _ = writeln!(out, "        if let Some(v) = &self.{fname} {{");
                        emit_encode(&mut out, "            ", &f.ty, "v");
                        let _ = writeln!(out, "        }}");
                    } else {
                        emit_encode(&mut out, "        ", &f.ty, &format!("&self.{fname}"));
                    }
                }
                let _ = writeln!(out, "        Ok(())");
                let _ = writeln!(out, "    }}");

                let _ = writeln!(
                    out,
                    "    pub fn decode(r: &mut BitReader<'_>, rule: EncodingRule) -> Result<Self, CodecError> {{"
                );
                if *extensible {
                    let _ = writeln!(out, "        let _ext_bit = r.read_bit()?;");
                }
                for f in fields.iter().filter(|f| f.optional) {
                    let fname = to_snake_case(&f.name);
                    let _ = writeln!(out, "        let _has_{fname} = r.read_bit()?;");
                }
                for f in fields {
                    let fname = to_snake_case(&f.name);
                    let dec = emit_decode_expr(&f.ty);
                    if f.optional {
                        let _ = writeln!(
                            out,
                            "        let {fname} = if _has_{fname} {{ Some({dec}) }} else {{ None }};"
                        );
                    } else {
                        let _ = writeln!(out, "        let {fname} = {dec};");
                    }
                }
                if *extensible {
                    let _ = writeln!(
                        out,
                        "        if _ext_bit {{ r.skip_sequence_extensions(rule)?; }}"
                    );
                }
                let _ = writeln!(out, "        Ok(Self {{");
                for f in fields {
                    let fname = to_snake_case(&f.name);
                    let _ = writeln!(out, "            {fname},");
                }
                let _ = writeln!(out, "        }})");
                let _ = writeln!(out, "    }}");
                let _ = writeln!(out, "}}\n");
            }
            TypeExpr::Choice {
                alternatives,
                extensible,
            } => {
                let _ = writeln!(out, "#[derive(Debug, Clone, PartialEq, Eq)]");
                let _ = writeln!(out, "pub enum {ty_name} {{");
                for alt in alternatives {
                    let vname = to_pascal_case(&alt.name);
                    if matches!(alt.ty, TypeExpr::Null) {
                        let _ = writeln!(out, "    {vname},");
                    } else {
                        let vty = rust_type(&alt.ty);
                        let _ = writeln!(out, "    {vname}({vty}),");
                    }
                }
                if *extensible {
                    let _ = writeln!(out, "    UnknownExtension(u128),");
                }
                let _ = writeln!(out, "}}");

                let last_idx = alternatives.len().saturating_sub(1) as i128;
                let _ = writeln!(out, "impl {ty_name} {{");
                let _ = writeln!(
                    out,
                    "    pub fn encode(&self, w: &mut BitWriter<'_>, rule: EncodingRule) -> Result<(), CodecError> {{"
                );
                let _ = writeln!(out, "        match self {{");
                for (idx, alt) in alternatives.iter().enumerate() {
                    let vname = to_pascal_case(&alt.name);
                    if matches!(alt.ty, TypeExpr::Null) {
                        let _ = writeln!(out, "            Self::{vname} => {{");
                        if *extensible {
                            let _ = writeln!(out, "                w.write_bit(false)?;");
                        }
                        let _ = writeln!(
                            out,
                            "                w.write_constrained_int(rule, {idx}, 0, {last_idx})?;"
                        );
                        let _ = writeln!(out, "                Ok(())");
                        let _ = writeln!(out, "            }}");
                    } else {
                        let _ = writeln!(out, "            Self::{vname}(v) => {{");
                        if *extensible {
                            let _ = writeln!(out, "                w.write_bit(false)?;");
                        }
                        let _ = writeln!(
                            out,
                            "                w.write_constrained_int(rule, {idx}, 0, {last_idx})?;"
                        );
                        emit_encode(&mut out, "                ", &alt.ty, "v");
                        let _ = writeln!(out, "                Ok(())");
                        let _ = writeln!(out, "            }}");
                    }
                }
                if *extensible {
                    let _ = writeln!(
                        out,
                        "            Self::UnknownExtension(_) => Err(CodecError::UnsupportedExtension),"
                    );
                }
                let _ = writeln!(out, "        }}");
                let _ = writeln!(out, "    }}");

                let _ = writeln!(
                    out,
                    "    pub fn decode(r: &mut BitReader<'_>, rule: EncodingRule) -> Result<Self, CodecError> {{"
                );
                if *extensible {
                    let _ = writeln!(out, "        if r.read_bit()? {{");
                    let _ = writeln!(
                        out,
                        "            let ext_idx = r.read_normally_small_nonneg(rule)?;"
                    );
                    let _ = writeln!(out, "            r.skip_open_type(rule)?;");
                    let _ = writeln!(out, "            return Ok(Self::UnknownExtension(ext_idx));");
                    let _ = writeln!(out, "        }}");
                }
                let _ = writeln!(
                    out,
                    "        match r.read_constrained_int(rule, 0, {last_idx})? {{"
                );
                for (idx, alt) in alternatives.iter().enumerate() {
                    let vname = to_pascal_case(&alt.name);
                    if matches!(alt.ty, TypeExpr::Null) {
                        let _ = writeln!(out, "            {idx} => Ok(Self::{vname}),");
                    } else {
                        let dec = emit_decode_expr(&alt.ty);
                        let _ = writeln!(out, "            {idx} => Ok(Self::{vname}({dec})),");
                    }
                }
                let _ = writeln!(out, "            _ => Err(CodecError::ValueOutOfRange),");
                let _ = writeln!(out, "        }}");
                let _ = writeln!(out, "    }}");
                let _ = writeln!(out, "}}\n");
            }
            TypeExpr::Enumerated { items, extensible } => {
                let sorted = sorted_enum_items(items);
                let last_idx = sorted.len().saturating_sub(1) as i128;
                let _ = writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq)]");
                let _ = writeln!(out, "pub enum {ty_name} {{");
                for (name, val) in &sorted {
                    let vname = to_pascal_case(name);
                    let _ = writeln!(out, "    /// ASN.1 value {val}");
                    let _ = writeln!(out, "    {vname},");
                }
                if *extensible {
                    let _ = writeln!(out, "    UnknownExtension(u128),");
                }
                let _ = writeln!(out, "}}");

                let _ = writeln!(out, "impl {ty_name} {{");
                let _ = writeln!(
                    out,
                    "    pub fn encode(&self, w: &mut BitWriter<'_>, rule: EncodingRule) -> Result<(), CodecError> {{"
                );
                let _ = writeln!(out, "        match self {{");
                for (idx, (name, _)) in sorted.iter().enumerate() {
                    let vname = to_pascal_case(name);
                    if *extensible {
                        let _ = writeln!(
                            out,
                            "            Self::{vname} => {{ w.write_bit(false)?; w.write_constrained_int(rule, {idx}, 0, {last_idx}) }}"
                        );
                    } else {
                        let _ = writeln!(
                            out,
                            "            Self::{vname} => w.write_constrained_int(rule, {idx}, 0, {last_idx}),"
                        );
                    }
                }
                if *extensible {
                    let _ = writeln!(
                        out,
                        "            Self::UnknownExtension(ext_idx) => {{ w.write_bit(true)?; w.write_normally_small_nonneg(rule, *ext_idx) }}"
                    );
                }
                let _ = writeln!(out, "        }}");
                let _ = writeln!(out, "    }}");

                let _ = writeln!(
                    out,
                    "    pub fn decode(r: &mut BitReader<'_>, rule: EncodingRule) -> Result<Self, CodecError> {{"
                );
                if *extensible {
                    let _ = writeln!(out, "        if r.read_bit()? {{");
                    let _ = writeln!(
                        out,
                        "            return Ok(Self::UnknownExtension(r.read_normally_small_nonneg(rule)?));"
                    );
                    let _ = writeln!(out, "        }}");
                }
                let _ = writeln!(
                    out,
                    "        match r.read_constrained_int(rule, 0, {last_idx})? {{"
                );
                for (idx, (name, _)) in sorted.iter().enumerate() {
                    let vname = to_pascal_case(name);
                    let _ = writeln!(out, "            {idx} => Ok(Self::{vname}),");
                }
                let _ = writeln!(out, "            _ => Err(CodecError::ValueOutOfRange),");
                let _ = writeln!(out, "        }}");
                let _ = writeln!(out, "    }}");
                let _ = writeln!(out, "}}\n");
            }
            other => {
                let inner_ty = rust_type(other);
                let _ = writeln!(out, "#[derive(Debug, Clone, PartialEq, Eq)]");
                let _ = writeln!(out, "pub struct {ty_name}(pub {inner_ty});");
                let _ = writeln!(out, "impl {ty_name} {{");
                let _ = writeln!(
                    out,
                    "    pub fn encode(&self, w: &mut BitWriter<'_>, rule: EncodingRule) -> Result<(), CodecError> {{"
                );
                emit_encode(&mut out, "        ", other, "&self.0");
                let _ = writeln!(out, "        Ok(())");
                let _ = writeln!(out, "    }}");
                let dec = emit_decode_expr(other);
                let _ = writeln!(
                    out,
                    "    pub fn decode(r: &mut BitReader<'_>, rule: EncodingRule) -> Result<Self, CodecError> {{"
                );
                let _ = writeln!(out, "        Ok(Self({dec}))");
                let _ = writeln!(out, "    }}");
                let _ = writeln!(out, "}}\n");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use asn1_ast::{Assignment, Field, TaggingMode};

    #[test]
    fn emits_struct_with_codec_methods() {
        let module = Module {
            name: "Demo".to_owned(),
            tagging: TaggingMode::Automatic,
            extensibility_implied: false,
            assignments: vec![Assignment {
                name: "heart-beat".to_owned(),
                ty: TypeExpr::Sequence {
                    extensible: true,
                    fields: vec![Field {
                        name: "seqNum".to_owned(),
                        ty: TypeExpr::Integer {
                            range: Some(IntRange {
                                min: 0,
                                max: 65535,
                                extensible: false,
                            }),
                            named: Vec::new(),
                        },
                        optional: false,
                    }],
                },
            }],
        };
        let code = generate_rust_types(&module);
        assert!(code.contains("pub struct HeartBeat"));
        assert!(code.contains("pub seq_num: i128,"));
        assert!(code.contains("pub fn encode(&self"));
        assert!(code.contains("pub fn decode(r: &mut BitReader"));
    }

    #[test]
    fn sorts_enumerated_by_numeric_value() {
        let items = vec![
            NamedNumber { name: "b".to_owned(), value: Some(10) },
            NamedNumber { name: "a".to_owned(), value: Some(2) },
            NamedNumber { name: "c".to_owned(), value: Some(5) },
        ];
        let sorted = sorted_enum_items(&items);
        let names: Vec<&str> = sorted.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["a", "c", "b"]);
    }
}
