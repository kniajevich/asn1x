//! Zero-allocation strict ISO C99 COER (ITU-T X.696) header generator.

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
        if ch == '-' { out.push('_'); }
        else if ch.is_ascii_uppercase() { if i > 0 { out.push('_'); } out.push(ch.to_ascii_lowercase()); }
        else { out.push(ch); }
    }
    out
}

fn to_upper_snake(name: &str) -> String { to_snake_case(name).to_ascii_uppercase() }
fn c_type_name(name: &str) -> String { format!("{}_oer_t", to_pascal_case(name)) }

fn fixed_size(size: &Option<IntRange>) -> Option<usize> {
    match size {
        Some(r) if !r.extensible && r.min == r.max && r.min >= 0 => Some(r.min as usize),
        _ => None,
    }
}

fn resolve_enum_values(items: &[NamedNumber]) -> Vec<(String, i128)> {
    let mut next_val: i128 = 0;
    items.iter().map(|item| {
        let v = item.value.unwrap_or(next_val);
        next_val = v + 1;
        (item.name.clone(), v)
    }).collect()
}

fn c_field_type(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Boolean => "bool".to_owned(),
        TypeExpr::Null => "uint8_t".to_owned(),
        TypeExpr::Integer { .. } | TypeExpr::Enumerated { .. } => "int64_t".to_owned(),
        TypeExpr::OctetString { size } => format!("struct {{ uint8_t data[{}]; size_t len; }}", size.as_ref().map(|r| r.max).unwrap_or(256)),
        TypeExpr::BitString { size, .. } => format!("struct {{ uint8_t data[{}]; size_t bit_len; }}", size.as_ref().map(|r| ((r.max + 7) / 8).max(1)).unwrap_or(32)),
        TypeExpr::Ia5String { size } => format!("struct {{ uint8_t data[{}]; size_t len; }}", size.as_ref().map(|r| r.max).unwrap_or(128)),
        TypeExpr::Utf8String { size } => format!("struct {{ uint8_t data[{}]; size_t len; }}", size.as_ref().map(|r| r.max * 4).unwrap_or(256)),
        TypeExpr::SequenceOf { size, element } => format!("struct {{ {} items[{}]; size_t len; }}", c_field_type(element), size.as_ref().map(|r| r.max).unwrap_or(64)),
        TypeExpr::Reference(r) => c_type_name(r),
        TypeExpr::Sequence { .. } | TypeExpr::Choice { .. } => "uint8_t".to_owned(),
    }
}

fn emit_c_oer_encode(out: &mut String, indent: &str, ty: &TypeExpr, ptr: &str) {
    match ty {
        TypeExpr::Boolean => { let _ = writeln!(out, "{indent}err = asn1x_oer_write_bool(w, *({ptr})); if (err != ASN1X_OER_OK) return err;"); }
        TypeExpr::Null => { let _ = writeln!(out, "{indent}(void)({ptr});"); }
        TypeExpr::Integer { range: Some(r), .. } => {
            let _ = writeln!(out, "{indent}err = asn1x_oer_write_constrained_i64(w, *({ptr}), (int64_t){}, (int64_t){}, {}); if (err != ASN1X_OER_OK) return err;", r.min, r.max, r.extensible);
        }
        TypeExpr::Integer { range: None, .. } => { let _ = writeln!(out, "{indent}err = asn1x_oer_write_var_signed_i64(w, *({ptr})); if (err != ASN1X_OER_OK) return err;"); }
        TypeExpr::OctetString { size } | TypeExpr::Ia5String { size } => {
            let (is_f, fl) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
            let _ = writeln!(out, "{indent}err = asn1x_oer_write_octet_string(w, ({ptr})->data, ({ptr})->len, {is_f}, {fl}U); if (err != ASN1X_OER_OK) return err;");
        }
        TypeExpr::Utf8String { .. } => {
            let _ = writeln!(out, "{indent}err = asn1x_oer_write_octet_string(w, ({ptr})->data, ({ptr})->len, false, 0U); if (err != ASN1X_OER_OK) return err;");
        }
        TypeExpr::BitString { size, .. } => {
            let (is_f, fb) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
            let _ = writeln!(out, "{indent}err = asn1x_oer_write_bit_string(w, ({ptr})->data, ({ptr})->bit_len, {is_f}, {fb}U); if (err != ASN1X_OER_OK) return err;");
        }
        TypeExpr::SequenceOf { element, .. } => {
            let _ = writeln!(out, "{indent}err = asn1x_oer_write_seq_of_len(w, ({ptr})->len); if (err != ASN1X_OER_OK) return err;");
            let _ = writeln!(out, "{indent}for (size_t i = 0U; i < ({ptr})->len; i++) {{");
            emit_c_oer_encode(out, &format!("{indent}    "), element, &format!("&({ptr})->items[i]"));
            let _ = writeln!(out, "{indent}}}");
        }
        TypeExpr::Reference(rname) => { let _ = writeln!(out, "{indent}err = {}_oer_encode({ptr}, w); if (err != ASN1X_OER_OK) return err;", to_pascal_case(rname)); }
        _ => { let _ = writeln!(out, "{indent}return ASN1X_OER_ERR_UNSUPPORTED_LEN;"); }
    }
}

fn emit_c_oer_decode(out: &mut String, indent: &str, ty: &TypeExpr, ptr: &str) {
    match ty {
        TypeExpr::Boolean => { let _ = writeln!(out, "{indent}err = asn1x_oer_read_bool(r, {ptr}); if (err != ASN1X_OER_OK) return err;"); }
        TypeExpr::Null => { let _ = writeln!(out, "{indent}(void)({ptr});"); }
        TypeExpr::Integer { range: Some(r), .. } => {
            let _ = writeln!(out, "{indent}err = asn1x_oer_read_constrained_i64(r, (int64_t){}, (int64_t){}, {}, {ptr}); if (err != ASN1X_OER_OK) return err;", r.min, r.max, r.extensible);
        }
        TypeExpr::Integer { range: None, .. } => { let _ = writeln!(out, "{indent}err = asn1x_oer_read_var_signed_i64(r, {ptr}); if (err != ASN1X_OER_OK) return err;"); }
        TypeExpr::OctetString { size } | TypeExpr::Ia5String { size } => {
            let (is_f, fl) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
            let _ = writeln!(out, "{indent}err = asn1x_oer_read_octet_string(r, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len, {is_f}, {fl}U); if (err != ASN1X_OER_OK) return err;");
        }
        TypeExpr::Utf8String { .. } => {
            let _ = writeln!(out, "{indent}err = asn1x_oer_read_octet_string(r, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len, false, 0U); if (err != ASN1X_OER_OK) return err;");
        }
        TypeExpr::BitString { size, .. } => {
            let (is_f, fb) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
            let _ = writeln!(out, "{indent}err = asn1x_oer_read_bit_string(r, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->bit_len, {is_f}, {fb}U); if (err != ASN1X_OER_OK) return err;");
        }
        TypeExpr::SequenceOf { element, .. } => {
            let _ = writeln!(out, "{indent}err = asn1x_oer_read_seq_of_len(r, &({ptr})->len); if (err != ASN1X_OER_OK) return err;");
            let _ = writeln!(out, "{indent}if (({ptr})->len > (sizeof(({ptr})->items) / sizeof(({ptr})->items[0]))) return ASN1X_OER_ERR_BUF_TOO_SMALL;");
            let _ = writeln!(out, "{indent}for (size_t i = 0U; i < ({ptr})->len; i++) {{");
            emit_c_oer_decode(out, &format!("{indent}    "), element, &format!("&({ptr})->items[i]"));
            let _ = writeln!(out, "{indent}}}");
        }
        TypeExpr::Reference(rname) => { let _ = writeln!(out, "{indent}err = {}_oer_decode({ptr}, r); if (err != ASN1X_OER_OK) return err;", to_pascal_case(rname)); }
        _ => { let _ = writeln!(out, "{indent}return ASN1X_OER_ERR_UNSUPPORTED_LEN;"); }
    }
}

pub fn generate_c99_oer_header(module: &Module) -> String {
    let mut out = String::new();
    let guard = format!("ASN1X_{}_OER_H", to_upper_snake(&module.name));
    let _ = writeln!(out, "/* Generated by asn1x COER (zero-alloc ISO C99) from module `{}`. */", module.name);
    let _ = writeln!(out, "#ifndef {guard}\n#define {guard}\n\n#include \"asn1x_oer.h\"\n");

    for assign in &module.assignments {
        let prefix = to_pascal_case(&assign.name);
        let ty_name = c_type_name(&assign.name);
        match &assign.ty {
            TypeExpr::Sequence { fields, extensible } => {
                let opt_fields: Vec<_> = fields.iter().filter(|f| f.optional).collect();
                let total_bits = usize::from(*extensible) + opt_fields.len();
                let pre_bytes = (total_bits + 7) / 8;
                let _ = writeln!(out, "typedef struct {{");
                for f in fields {
                    let fname = to_snake_case(&f.name);
                    if f.optional { let _ = writeln!(out, "    bool has_{fname};"); }
                    let _ = writeln!(out, "    {} {fname};", c_field_type(&f.ty));
                }
                let _ = writeln!(out, "}} {ty_name};\n");
                let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_encode(const {ty_name} *v, asn1x_oer_writer_t *w) {{");
                let _ = writeln!(out, "    asn1x_oer_err_t err = ASN1X_OER_OK;");
                if pre_bytes > 0 {
                    let _ = writeln!(out, "    uint8_t pre[{pre_bytes}] = {{0}};");
                    let mut bi = usize::from(*extensible);
                    for f in &opt_fields {
                        let fname = to_snake_case(&f.name);
                        let byte_i = bi / 8;
                        let shift = 7 - (bi % 8);
                        let _ = writeln!(out, "    if (v->has_{fname}) pre[{byte_i}] |= (uint8_t)(1U << {shift}U);");
                        bi += 1;
                    }
                    let _ = writeln!(out, "    err = asn1x_oer_write_bytes(w, pre, {pre_bytes}U); if (err != ASN1X_OER_OK) return err;");
                }
                for f in fields {
                    let fname = to_snake_case(&f.name);
                    if f.optional { let _ = writeln!(out, "    if (v->has_{fname}) {{"); emit_c_oer_encode(&mut out, "        ", &f.ty, &format!("&v->{fname}")); let _ = writeln!(out, "    }}"); }
                    else { emit_c_oer_encode(&mut out, "    ", &f.ty, &format!("&v->{fname}")); }
                }
                let _ = writeln!(out, "    return ASN1X_OER_OK;\n}}\n");
                let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_decode({ty_name} *v, asn1x_oer_reader_t *r) {{");
                let _ = writeln!(out, "    asn1x_oer_err_t err = ASN1X_OER_OK;");
                if pre_bytes > 0 {
                    let _ = writeln!(out, "    uint8_t pre[{pre_bytes}] = {{0}}; err = asn1x_oer_read_bytes(r, pre, {pre_bytes}U); if (err != ASN1X_OER_OK) return err;");
                    if *extensible { let _ = writeln!(out, "    bool ext_bit = (pre[0] & 0x80U) != 0U;"); }
                    let mut bi = usize::from(*extensible);
                    for f in &opt_fields {
                        let fname = to_snake_case(&f.name);
                        let byte_i = bi / 8;
                        let shift = 7 - (bi % 8);
                        let _ = writeln!(out, "    v->has_{fname} = (pre[{byte_i}] & (uint8_t)(1U << {shift}U)) != 0U;");
                        bi += 1;
                    }
                }
                for f in fields {
                    let fname = to_snake_case(&f.name);
                    if f.optional { let _ = writeln!(out, "    if (v->has_{fname}) {{"); emit_c_oer_decode(&mut out, "        ", &f.ty, &format!("&v->{fname}")); let _ = writeln!(out, "    }}"); }
                    else { emit_c_oer_decode(&mut out, "    ", &f.ty, &format!("&v->{fname}")); }
                }
                if *extensible { let _ = writeln!(out, "    if (ext_bit) return ASN1X_OER_ERR_UNSUPPORTED_LEN;"); }
                let _ = writeln!(out, "    return ASN1X_OER_OK;\n}}\n");
            }
            TypeExpr::Choice { alternatives, extensible } => {
                let tag_enum = format!("{prefix}_oer_tag_t");
                let _ = writeln!(out, "typedef enum {{");
                for (idx, alt) in alternatives.iter().enumerate() {
                    let comma = if idx + 1 < alternatives.len() { "," } else { "" };
                    let _ = writeln!(out, "    {prefix}_OER_{} = {idx}{comma}", to_upper_snake(&alt.name));
                }
                let _ = writeln!(out, "}} {tag_enum};\n\ntypedef struct {{\n    {tag_enum} tag;");
                if alternatives.iter().any(|a| !matches!(a.ty, TypeExpr::Null)) {
                    let _ = writeln!(out, "    union {{");
                    for alt in alternatives { if !matches!(alt.ty, TypeExpr::Null) { let _ = writeln!(out, "        {} {};", c_field_type(&alt.ty), to_snake_case(&alt.name)); } }
                    let _ = writeln!(out, "    }} u;");
                }
                let _ = writeln!(out, "}} {ty_name};\n");
                let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_encode(const {ty_name} *v, asn1x_oer_writer_t *w) {{");
                let _ = writeln!(out, "    asn1x_oer_err_t err = ASN1X_OER_OK;\n    switch (v->tag) {{");
                for (idx, alt) in alternatives.iter().enumerate() {
                    let _ = writeln!(out, "        case {prefix}_OER_{}:", to_upper_snake(&alt.name));
                    let _ = writeln!(out, "            err = asn1x_oer_write_choice_ctx_tag(w, {idx}U); if (err != ASN1X_OER_OK) return err;");
                    if !matches!(alt.ty, TypeExpr::Null) { emit_c_oer_encode(&mut out, "            ", &alt.ty, &format!("&v->u.{}", to_snake_case(&alt.name))); }
                    let _ = writeln!(out, "            return ASN1X_OER_OK;");
                }
                let _ = writeln!(out, "        default: return ASN1X_OER_ERR_INVALID_TAG;\n    }}\n}}\n");
                let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_decode({ty_name} *v, asn1x_oer_reader_t *r) {{");
                let _ = writeln!(out, "    uint32_t tag = 0U; asn1x_oer_err_t err = asn1x_oer_read_choice_ctx_tag(r, &tag); if (err != ASN1X_OER_OK) return err;\n    switch (tag) {{");
                for (idx, alt) in alternatives.iter().enumerate() {
                    let _ = writeln!(out, "        case {idx}U: v->tag = {prefix}_OER_{};", to_upper_snake(&alt.name));
                    if !matches!(alt.ty, TypeExpr::Null) { emit_c_oer_decode(&mut out, "            ", &alt.ty, &format!("&v->u.{}", to_snake_case(&alt.name))); }
                    let _ = writeln!(out, "            return ASN1X_OER_OK;");
                }
                let _ = writeln!(out, "        default: return {};\n    }}\n}}\n", if *extensible { "ASN1X_OER_ERR_UNSUPPORTED_LEN" } else { "ASN1X_OER_ERR_INVALID_TAG" });
            }
            TypeExpr::Enumerated { items, extensible } => {
                let vals = resolve_enum_values(items);
                let _ = writeln!(out, "typedef enum {{");
                for (idx, (name, val)) in vals.iter().enumerate() {
                    let comma = if idx + 1 < vals.len() { "," } else { "" };
                    let _ = writeln!(out, "    {prefix}_OER_{} = {val}{comma}", to_upper_snake(name));
                }
                let _ = writeln!(out, "}} {prefix}_oer_val_t;\n\ntypedef int64_t {ty_name};\n");
                let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_encode(const {ty_name} *v, asn1x_oer_writer_t *w) {{ return asn1x_oer_write_enum(w, *v); }}\n");
                let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_decode({ty_name} *v, asn1x_oer_reader_t *r) {{");
                let _ = writeln!(out, "    asn1x_oer_err_t err = asn1x_oer_read_enum(r, v); if (err != ASN1X_OER_OK) return err;");
                if !*extensible {
                    let checks: Vec<String> = vals.iter().map(|(_, val)| format!("*v == {val}")).collect();
                    let _ = writeln!(out, "    if (!({})) return ASN1X_OER_ERR_OUT_OF_RANGE;", checks.join(" || "));
                }
                let _ = writeln!(out, "    return ASN1X_OER_OK;\n}}\n");
            }
            TypeExpr::OctetString { size } | TypeExpr::Ia5String { size } => {
                let max = size.as_ref().map(|r| r.max).unwrap_or(256);
                let (is_f, fl) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
                let _ = writeln!(out, "typedef struct {{ uint8_t data[{max}]; size_t len; }} {ty_name};\n");
                let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_encode(const {ty_name} *v, asn1x_oer_writer_t *w) {{ return asn1x_oer_write_octet_string(w, v->data, v->len, {is_f}, {fl}U); }}\n");
                let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_decode({ty_name} *v, asn1x_oer_reader_t *r) {{ return asn1x_oer_read_octet_string(r, v->data, sizeof(v->data), &v->len, {is_f}, {fl}U); }}\n");
            }
            TypeExpr::Utf8String { size } => {
                let max = size.as_ref().map(|r| r.max * 4).unwrap_or(256);
                let _ = writeln!(out, "typedef struct {{ uint8_t data[{max}]; size_t len; }} {ty_name};\n");
                let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_encode(const {ty_name} *v, asn1x_oer_writer_t *w) {{ return asn1x_oer_write_octet_string(w, v->data, v->len, false, 0U); }}\n");
                let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_decode({ty_name} *v, asn1x_oer_reader_t *r) {{ return asn1x_oer_read_octet_string(r, v->data, sizeof(v->data), &v->len, false, 0U); }}\n");
            }
            TypeExpr::BitString { size, .. } => {
                let max_b = size.as_ref().map(|r| ((r.max + 7) / 8).max(1)).unwrap_or(32);
                let (is_f, fb) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
                let _ = writeln!(out, "typedef struct {{ uint8_t data[{max_b}]; size_t bit_len; }} {ty_name};\n");
                let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_encode(const {ty_name} *v, asn1x_oer_writer_t *w) {{ return asn1x_oer_write_bit_string(w, v->data, v->bit_len, {is_f}, {fb}U); }}\n");
                let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_decode({ty_name} *v, asn1x_oer_reader_t *r) {{ return asn1x_oer_read_bit_string(r, v->data, sizeof(v->data), &v->bit_len, {is_f}, {fb}U); }}\n");
            }
            TypeExpr::SequenceOf { size, element } => {
                let max = size.as_ref().map(|r| r.max).unwrap_or(64);
                let _ = writeln!(out, "typedef struct {{ {} items[{max}]; size_t len; }} {ty_name};\n", c_field_type(element));
                let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_encode(const {ty_name} *v, asn1x_oer_writer_t *w) {{");
                let _ = writeln!(out, "    asn1x_oer_err_t err = asn1x_oer_write_seq_of_len(w, v->len); if (err != ASN1X_OER_OK) return err;");
                let _ = writeln!(out, "    for (size_t i = 0U; i < v->len; i++) {{");
                emit_c_oer_encode(&mut out, "        ", element, "&v->items[i]");
                let _ = writeln!(out, "    }}\n    return ASN1X_OER_OK;\n}}\n");
                let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_decode({ty_name} *v, asn1x_oer_reader_t *r) {{");
                let _ = writeln!(out, "    asn1x_oer_err_t err = asn1x_oer_read_seq_of_len(r, &v->len); if (err != ASN1X_OER_OK) return err;");
                let _ = writeln!(out, "    if (v->len > (sizeof(v->items) / sizeof(v->items[0]))) return ASN1X_OER_ERR_BUF_TOO_SMALL;");
                let _ = writeln!(out, "    for (size_t i = 0U; i < v->len; i++) {{");
                emit_c_oer_decode(&mut out, "        ", element, "&v->items[i]");
                let _ = writeln!(out, "    }}\n    return ASN1X_OER_OK;\n}}\n");
            }
            other => {
                let _ = writeln!(out, "typedef {} {ty_name};\n", c_field_type(other));
                let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_encode(const {ty_name} *v, asn1x_oer_writer_t *w) {{\n    asn1x_oer_err_t err = ASN1X_OER_OK;");
                emit_c_oer_encode(&mut out, "    ", other, "v");
                let _ = writeln!(out, "    (void)err; return ASN1X_OER_OK;\n}}\n");
                let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_decode({ty_name} *v, asn1x_oer_reader_t *r) {{\n    asn1x_oer_err_t err = ASN1X_OER_OK;");
                emit_c_oer_decode(&mut out, "    ", other, "v");
                let _ = writeln!(out, "    (void)err; return ASN1X_OER_OK;\n}}\n");
            }
        }
    }
    let _ = writeln!(out, "#endif /* {guard} */");
    out
}
