//! Zero-allocation strict ISO C99 header generator for ITU-T X.691 (UPER & APER).

use asn1_ast::{ExtItem, Field, IntRange, Module, NamedNumber, TypeExpr};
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
fn c_type_name(name: &str) -> String { format!("{}_t", to_pascal_case(name)) }

fn c_field_type(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Boolean => "bool".to_owned(),
        TypeExpr::Null => "uint8_t".to_owned(),
        TypeExpr::Integer { .. } => "int64_t".to_owned(),
        TypeExpr::Enumerated { .. } => "uint64_t".to_owned(),
        TypeExpr::OctetString { size } => format!("struct {{ uint8_t data[{}]; size_t len; }}", size.as_ref().map(|r| r.max).unwrap_or(256)),
        TypeExpr::BitString { size, .. } => format!("struct {{ uint8_t data[{}]; size_t bit_len; }}", size.as_ref().map(|r| ((r.max + 7) / 8).max(1)).unwrap_or(32)),
        TypeExpr::Ia5String { size } => format!("struct {{ uint8_t data[{}]; size_t len; }}", size.as_ref().map(|r| r.max).unwrap_or(128)),
        TypeExpr::Utf8String { size } => format!("struct {{ uint8_t data[{}]; size_t len; }}", size.as_ref().map(|r| r.max * 4).unwrap_or(256)),
        TypeExpr::SequenceOf { size, element } => format!("struct {{ {} items[{}]; size_t len; }}", c_field_type(element), size.as_ref().map(|r| r.max).unwrap_or(64)),
        TypeExpr::Reference(r) => c_type_name(r),
        TypeExpr::Sequence { .. } | TypeExpr::Choice { .. } => "uint8_t".to_owned(),
    }
}

fn c_size_constraint(size: &Option<IntRange>) -> String {
    match size {
        Some(r) => format!("(asn1x_size_constraint_t){{ true, {}U, {}U, {} }}", r.min, r.max, r.extensible),
        None => "(asn1x_size_constraint_t){ false, 0U, 0U, false }".to_owned(),
    }
}

fn sorted_enum_items(items: &[NamedNumber]) -> Vec<(String, i128)> {
    let mut next_val: i128 = 0;
    let mut resolved: Vec<(String, i128)> = items.iter().map(|item| {
        let v = item.value.unwrap_or(next_val);
        next_val = v + 1;
        (item.name.clone(), v)
    }).collect();
    resolved.sort_by_key(|(_, v)| *v);
    resolved
}

fn emit_c_encode(out: &mut String, indent: &str, ty: &TypeExpr, ptr: &str) {
    match ty {
        TypeExpr::Boolean => { let _ = writeln!(out, "{indent}err = asn1x_write_bit(w, *({ptr})); if (err != ASN1X_OK) return err;"); }
        TypeExpr::Null => { let _ = writeln!(out, "{indent}(void)({ptr});"); }
        TypeExpr::Integer { range: Some(r), .. } => {
            let func = if r.extensible { "asn1x_write_extensible_constrained_i64" } else { "asn1x_write_constrained_i64" };
            let _ = writeln!(out, "{indent}err = {func}(w, rule, *({ptr}), (int64_t){}, (int64_t){}); if (err != ASN1X_OK) return err;", r.min, r.max);
        }
        TypeExpr::Integer { range: None, .. } => { let _ = writeln!(out, "{indent}err = asn1x_write_unconstrained_i64(w, rule, *({ptr})); if (err != ASN1X_OK) return err;"); }
        TypeExpr::OctetString { size } => { let _ = writeln!(out, "{indent}err = asn1x_write_octet_string(w, rule, ({ptr})->data, ({ptr})->len, {}); if (err != ASN1X_OK) return err;", c_size_constraint(size)); }
        TypeExpr::BitString { size, named } => { let _ = writeln!(out, "{indent}err = asn1x_write_bit_string(w, rule, ({ptr})->data, ({ptr})->bit_len, {}, {}); if (err != ASN1X_OK) return err;", c_size_constraint(size), !named.is_empty()); }
        TypeExpr::Ia5String { size } => { let _ = writeln!(out, "{indent}err = asn1x_write_ia5_string(w, rule, ({ptr})->data, ({ptr})->len, {}); if (err != ASN1X_OK) return err;", c_size_constraint(size)); }
        TypeExpr::Utf8String { .. } => { let _ = writeln!(out, "{indent}err = asn1x_write_utf8_string(w, rule, ({ptr})->data, ({ptr})->len); if (err != ASN1X_OK) return err;"); }
        TypeExpr::SequenceOf { size, element } => {
            let _ = writeln!(out, "{indent}err = asn1x_write_sequence_of_len(w, rule, ({ptr})->len, {}); if (err != ASN1X_OK) return err;", c_size_constraint(size));
            let _ = writeln!(out, "{indent}for (size_t i = 0U; i < ({ptr})->len; i++) {{");
            emit_c_encode(out, &format!("{indent}    "), element, &format!("&({ptr})->items[i]"));
            let _ = writeln!(out, "{indent}}}");
        }
        TypeExpr::Reference(rname) => { let _ = writeln!(out, "{indent}err = {}_encode({ptr}, w, rule); if (err != ASN1X_OK) return err;", to_pascal_case(rname)); }
        _ => { let _ = writeln!(out, "{indent}return ASN1X_ERR_UNSUPPORTED_EXT;"); }
    }
}

fn emit_c_decode(out: &mut String, indent: &str, ty: &TypeExpr, ptr: &str) {
    match ty {
        TypeExpr::Boolean => { let _ = writeln!(out, "{indent}err = asn1x_read_bit(r, {ptr}); if (err != ASN1X_OK) return err;"); }
        TypeExpr::Null => { let _ = writeln!(out, "{indent}(void)({ptr});"); }
        TypeExpr::Integer { range: Some(r), .. } => {
            let func = if r.extensible { "asn1x_read_extensible_constrained_i64" } else { "asn1x_read_constrained_i64" };
            let _ = writeln!(out, "{indent}err = {func}(r, rule, (int64_t){}, (int64_t){}, {ptr}); if (err != ASN1X_OK) return err;", r.min, r.max);
        }
        TypeExpr::Integer { range: None, .. } => { let _ = writeln!(out, "{indent}err = asn1x_read_unconstrained_i64(r, rule, {ptr}); if (err != ASN1X_OK) return err;"); }
        TypeExpr::OctetString { size } => { let _ = writeln!(out, "{indent}err = asn1x_read_octet_string(r, rule, {}, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); if (err != ASN1X_OK) return err;", c_size_constraint(size)); }
        TypeExpr::BitString { size, .. } => { let _ = writeln!(out, "{indent}err = asn1x_read_bit_string(r, rule, {}, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->bit_len); if (err != ASN1X_OK) return err;", c_size_constraint(size)); }
        TypeExpr::Ia5String { size } => { let _ = writeln!(out, "{indent}err = asn1x_read_ia5_string(r, rule, {}, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); if (err != ASN1X_OK) return err;", c_size_constraint(size)); }
        TypeExpr::Utf8String { .. } => { let _ = writeln!(out, "{indent}err = asn1x_read_utf8_string(r, rule, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); if (err != ASN1X_OK) return err;"); }
        TypeExpr::SequenceOf { size, element } => {
            let _ = writeln!(out, "{indent}err = asn1x_read_sequence_of_len(r, rule, {}, &({ptr})->len); if (err != ASN1X_OK) return err;", c_size_constraint(size));
            let _ = writeln!(out, "{indent}if (({ptr})->len > (sizeof(({ptr})->items) / sizeof(({ptr})->items[0]))) return ASN1X_ERR_BUF_TOO_SMALL;");
            let _ = writeln!(out, "{indent}for (size_t i = 0U; i < ({ptr})->len; i++) {{");
            emit_c_decode(out, &format!("{indent}    "), element, &format!("&({ptr})->items[i]"));
            let _ = writeln!(out, "{indent}}}");
        }
        TypeExpr::Reference(rname) => { let _ = writeln!(out, "{indent}err = {}_decode({ptr}, r, rule); if (err != ASN1X_OK) return err;", to_pascal_case(rname)); }
        _ => { let _ = writeln!(out, "{indent}return ASN1X_ERR_UNSUPPORTED_EXT;"); }
    }
}

fn emit_c_seq(out: &mut String, prefix: &str, fields: &[Field], extensible: bool, extensions: &[ExtItem]) {
    for (i, ext) in extensions.iter().enumerate() {
        if let ExtItem::Group(gfields) = ext {
            emit_c_seq(out, &format!("{prefix}_ext{i}"), gfields, false, &[]);
        }
    }
    let ty_name = format!("{prefix}_t");
    let _ = writeln!(out, "typedef struct {{");
    for f in fields {
        let fname = to_snake_case(&f.name);
        if f.optional { let _ = writeln!(out, "    bool has_{fname};"); }
        let _ = writeln!(out, "    {} {fname};", c_field_type(&f.ty));
    }
    for (i, ext) in extensions.iter().enumerate() {
        match ext {
            ExtItem::Single(f) => {
                let fname = to_snake_case(&f.name);
                let _ = writeln!(out, "    bool has_{fname};\n    {} {fname};", c_field_type(&f.ty));
            }
            ExtItem::Group(_) => {
                let _ = writeln!(out, "    bool has_ext_{i};\n    {prefix}_ext{i}_t ext_{i};");
            }
        }
    }
    let _ = writeln!(out, "}} {ty_name};\n");

    let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{");
    let _ = writeln!(out, "    asn1x_err_t err = ASN1X_OK;");
    if extensible {
        if extensions.is_empty() {
            let _ = writeln!(out, "    err = asn1x_write_bit(w, false); if (err != ASN1X_OK) return err;");
        } else {
            let checks: Vec<String> = extensions.iter().enumerate().map(|(i, e)| match e {
                ExtItem::Single(f) => format!("v->has_{}", to_snake_case(&f.name)),
                ExtItem::Group(_) => format!("v->has_ext_{i}"),
            }).collect();
            let _ = writeln!(out, "    bool has_ext = {};", checks.join(" || "));
            let _ = writeln!(out, "    err = asn1x_write_bit(w, has_ext); if (err != ASN1X_OK) return err;");
        }
    }
    for f in fields.iter().filter(|f| f.optional) { let _ = writeln!(out, "    err = asn1x_write_bit(w, v->has_{}); if (err != ASN1X_OK) return err;", to_snake_case(&f.name)); }
    for f in fields {
        let fname = to_snake_case(&f.name);
        if f.optional { let _ = writeln!(out, "    if (v->has_{fname}) {{"); emit_c_encode(out, "        ", &f.ty, &format!("&v->{fname}")); let _ = writeln!(out, "    }}"); }
        else { emit_c_encode(out, "    ", &f.ty, &format!("&v->{fname}")); }
    }
    if extensible && !extensions.is_empty() {
        let _ = writeln!(out, "    if (has_ext) {{");
        let _ = writeln!(out, "        err = asn1x_write_normally_small_nonneg(w, rule, {}U); if (err != ASN1X_OK) return err;", extensions.len() - 1);
        for (i, e) in extensions.iter().enumerate() {
            let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
            let _ = writeln!(out, "        err = asn1x_write_bit(w, v->has_{fnm}); if (err != ASN1X_OK) return err;");
        }
        for (i, e) in extensions.iter().enumerate() {
            let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
            let _ = writeln!(out, "        if (v->has_{fnm}) {{");
            let _ = writeln!(out, "            uint8_t eb[512]; asn1x_bitwriter_t ew; asn1x_bw_init(&ew, eb, sizeof(eb));");
            let _ = writeln!(out, "            asn1x_bitwriter_t *ow = w;");
            let _ = writeln!(out, "            {{ asn1x_bitwriter_t *w = &ew;");
            match e {
                ExtItem::Single(f) => emit_c_encode(out, "                ", &f.ty, &format!("&v->{fnm}")),
                ExtItem::Group(_) => { let _ = writeln!(out, "                err = {prefix}_ext{i}_encode(&v->ext_{i}, w, rule); if (err != ASN1X_OK) return err;"); }
            }
            let _ = writeln!(out, "            }}");
            let _ = writeln!(out, "            size_t elen = 0U; err = asn1x_bw_finish(&ew, &elen); if (err != ASN1X_OK) return err;");
            let _ = writeln!(out, "            if (elen == 0U) {{ err = asn1x_write_length_determinant(ow, rule, 1U); if (err == ASN1X_OK) err = asn1x_write_bits_u64(ow, 0U, 8U); }}");
            let _ = writeln!(out, "            else {{ err = asn1x_write_length_determinant(ow, rule, elen); if (err == ASN1X_OK) err = asn1x_write_bytes_raw(ow, eb, elen); }}");
            let _ = writeln!(out, "            if (err != ASN1X_OK) return err;\n        }}");
        }
        let _ = writeln!(out, "    }}");
    }
    let _ = writeln!(out, "    return ASN1X_OK;\n}}\n");

    let _ = writeln!(out, "static inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{");
    let _ = writeln!(out, "    asn1x_err_t err = ASN1X_OK;");
    if extensible { let _ = writeln!(out, "    bool ext_bit = false; err = asn1x_read_bit(r, &ext_bit); if (err != ASN1X_OK) return err;"); }
    for f in fields.iter().filter(|f| f.optional) { let _ = writeln!(out, "    err = asn1x_read_bit(r, &v->has_{}); if (err != ASN1X_OK) return err;", to_snake_case(&f.name)); }
    for f in fields {
        let fname = to_snake_case(&f.name);
        if f.optional { let _ = writeln!(out, "    if (v->has_{fname}) {{"); emit_c_decode(out, "        ", &f.ty, &format!("&v->{fname}")); let _ = writeln!(out, "    }}"); }
        else { emit_c_decode(out, "    ", &f.ty, &format!("&v->{fname}")); }
    }
    for (i, e) in extensions.iter().enumerate() {
        let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
        let _ = writeln!(out, "    v->has_{fnm} = false;");
    }
    if extensible {
        if extensions.is_empty() {
            let _ = writeln!(out, "    if (ext_bit) {{ err = asn1x_skip_sequence_extensions(r, rule); if (err != ASN1X_OK) return err; }}");
        } else {
            let _ = writeln!(out, "    if (ext_bit) {{");
            let _ = writeln!(out, "        uint64_t cm1 = 0U; err = asn1x_read_normally_small_nonneg(r, rule, &cm1); if (err != ASN1X_OK) return err;");
            let _ = writeln!(out, "        if (cm1 >= 64U) return ASN1X_ERR_TOO_MANY_EXT;");
            let _ = writeln!(out, "        uint32_t cnt = (uint32_t)cm1 + 1U; uint64_t bm = 0U;");
            let _ = writeln!(out, "        for (uint32_t i = 0U; i < cnt; i++) {{ bool p = false; err = asn1x_read_bit(r, &p); if (err != ASN1X_OK) return err; if (p) bm |= (1ULL << i); }}");
            let _ = writeln!(out, "        for (uint32_t i = 0U; i < cnt; i++) {{");
            let _ = writeln!(out, "            if ((bm & (1ULL << i)) == 0U) continue;");
            let _ = writeln!(out, "            switch (i) {{");
            for (i, e) in extensions.iter().enumerate() {
                let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
                let _ = writeln!(out, "                case {i}U: {{");
                let _ = writeln!(out, "                    size_t olen = 0U; err = asn1x_read_length_determinant(r, rule, &olen); if (err != ASN1X_OK) return err;");
                let _ = writeln!(out, "                    uint8_t ob[512]; if (olen > sizeof(ob)) return ASN1X_ERR_BUF_TOO_SMALL;");
                let _ = writeln!(out, "                    err = asn1x_read_bytes_raw(r, ob, olen); if (err != ASN1X_OK) return err;");
                let _ = writeln!(out, "                    asn1x_bitreader_t er; asn1x_br_init(&er, ob, olen);");
                let _ = writeln!(out, "                    {{ asn1x_bitreader_t *r = &er;");
                match e {
                    ExtItem::Single(f) => emit_c_decode(out, "                        ", &f.ty, &format!("&v->{fnm}")),
                    ExtItem::Group(_) => { let _ = writeln!(out, "                        err = {prefix}_ext{i}_decode(&v->ext_{i}, r, rule); if (err != ASN1X_OK) return err;"); }
                }
                let _ = writeln!(out, "                    }}\n                    v->has_{fnm} = true; break;\n                }}");
            }
            let _ = writeln!(out, "                default: err = asn1x_skip_open_type(r, rule); if (err != ASN1X_OK) return err; break;");
            let _ = writeln!(out, "            }}\n        }}\n    }}");
        }
    }
    let _ = writeln!(out, "    return ASN1X_OK;\n}}\n");
}

pub fn generate_c99_header(module: &Module) -> String {
    let mut out = String::new();
    let guard = format!("ASN1X_{}_H", to_upper_snake(&module.name));
    let _ = writeln!(out, "/* Generated by asn1x from module `{}` (zero-alloc ISO C99). */\n#ifndef {guard}\n#define {guard}\n\n#include \"asn1x_per.h\"\n", module.name);
    for assign in &module.assignments {
        let prefix = to_pascal_case(&assign.name);
        let ty_name = c_type_name(&assign.name);
        match &assign.ty {
            TypeExpr::Sequence { fields, extensible, extensions } => emit_c_seq(&mut out, &prefix, fields, *extensible, extensions),
            TypeExpr::Choice { alternatives, extensible } => {
                let tag_enum = format!("{prefix}_tag_t");
                let _ = writeln!(out, "typedef enum {{");
                for (idx, alt) in alternatives.iter().enumerate() {
                    let comma = if idx + 1 < alternatives.len() || *extensible { "," } else { "" };
                    let _ = writeln!(out, "    {prefix}_{} = {idx}{comma}", to_upper_snake(&alt.name));
                }
                if *extensible { let _ = writeln!(out, "    {prefix}_UNKNOWN_EXT = {}", alternatives.len()); }
                let _ = writeln!(out, "}} {tag_enum};\n\ntypedef struct {{\n    {tag_enum} tag;");
                if *extensible { let _ = writeln!(out, "    uint64_t ext_index;"); }
                if alternatives.iter().any(|a| !matches!(a.ty, TypeExpr::Null)) {
                    let _ = writeln!(out, "    union {{");
                    for alt in alternatives { if !matches!(alt.ty, TypeExpr::Null) { let _ = writeln!(out, "        {} {};", c_field_type(&alt.ty), to_snake_case(&alt.name)); } }
                    let _ = writeln!(out, "    }} u;");
                }
                let last_idx = alternatives.len().saturating_sub(1);
                let _ = writeln!(out, "}} {ty_name};\n\nstatic inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK;\n    switch (v->tag) {{");
                for (idx, alt) in alternatives.iter().enumerate() {
                    let _ = writeln!(out, "        case {prefix}_{}:", to_upper_snake(&alt.name));
                    if *extensible { let _ = writeln!(out, "            err = asn1x_write_bit(w, false); if (err != ASN1X_OK) return err;"); }
                    let _ = writeln!(out, "            err = asn1x_write_constrained_i64(w, rule, (int64_t){idx}, 0, (int64_t){last_idx}); if (err != ASN1X_OK) return err;");
                    if !matches!(alt.ty, TypeExpr::Null) { emit_c_encode(&mut out, "            ", &alt.ty, &format!("&v->u.{}", to_snake_case(&alt.name))); }
                    let _ = writeln!(out, "            return ASN1X_OK;");
                }
                let _ = writeln!(out, "        default: return ASN1X_ERR_UNSUPPORTED_EXT;\n    }}\n}}\n\nstatic inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK;");
                if *extensible {
                    let _ = writeln!(out, "    bool is_ext = false; err = asn1x_read_bit(r, &is_ext); if (err != ASN1X_OK) return err;\n    if (is_ext) {{ v->tag = {prefix}_UNKNOWN_EXT; err = asn1x_read_normally_small_nonneg(r, rule, &v->ext_index); if (err != ASN1X_OK) return err; return asn1x_skip_open_type(r, rule); }}");
                }
                let _ = writeln!(out, "    int64_t idx = 0; err = asn1x_read_constrained_i64(r, rule, 0, (int64_t){last_idx}, &idx); if (err != ASN1X_OK) return err;\n    switch (idx) {{");
                for (idx, alt) in alternatives.iter().enumerate() {
                    let _ = writeln!(out, "        case {idx}: v->tag = {prefix}_{};", to_upper_snake(&alt.name));
                    if !matches!(alt.ty, TypeExpr::Null) { emit_c_decode(&mut out, "            ", &alt.ty, &format!("&v->u.{}", to_snake_case(&alt.name))); }
                    let _ = writeln!(out, "            return ASN1X_OK;");
                }
                let _ = writeln!(out, "        default: return ASN1X_ERR_OUT_OF_RANGE;\n    }}\n}}\n");
            }
            TypeExpr::Enumerated { items, extensible } => {
                let sorted = sorted_enum_items(items);
                let last_idx = sorted.len().saturating_sub(1);
                let tag_enum = format!("{prefix}_tag_t");
                let _ = writeln!(out, "typedef enum {{");
                for (idx, (name, _)) in sorted.iter().enumerate() {
                    let comma = if idx + 1 < sorted.len() || *extensible { "," } else { "" };
                    let _ = writeln!(out, "    {prefix}_{} = {idx}{comma}", to_upper_snake(name));
                }
                if *extensible { let _ = writeln!(out, "    {prefix}_UNKNOWN_EXT = {}", sorted.len()); }
                let _ = writeln!(out, "}} {tag_enum};\n");
                if *extensible { let _ = writeln!(out, "typedef struct {{ {tag_enum} tag; uint64_t ext_index; }} {ty_name};\n"); } else { let _ = writeln!(out, "typedef {tag_enum} {ty_name};\n"); }
                let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK;");
                if *extensible { let _ = writeln!(out, "    if (v->tag == {prefix}_UNKNOWN_EXT) {{ err = asn1x_write_bit(w, true); if (err != ASN1X_OK) return err; return asn1x_write_normally_small_nonneg(w, rule, v->ext_index); }}\n    err = asn1x_write_bit(w, false); if (err != ASN1X_OK) return err; return asn1x_write_constrained_i64(w, rule, (int64_t)v->tag, 0, (int64_t){last_idx});"); }
                else { let _ = writeln!(out, "    (void)err; return asn1x_write_constrained_i64(w, rule, (int64_t)(*v), 0, (int64_t){last_idx});"); }
                let _ = writeln!(out, "}}\n\nstatic inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK;");
                if *extensible { let _ = writeln!(out, "    bool is_ext = false; err = asn1x_read_bit(r, &is_ext); if (err != ASN1X_OK) return err; if (is_ext) {{ v->tag = {prefix}_UNKNOWN_EXT; return asn1x_read_normally_small_nonneg(r, rule, &v->ext_index); }}"); }
                let _ = writeln!(out, "    int64_t idx = 0; err = asn1x_read_constrained_i64(r, rule, 0, (int64_t){last_idx}, &idx); if (err != ASN1X_OK) return err;");
                if *extensible { let _ = writeln!(out, "    v->tag = ({tag_enum})idx; v->ext_index = 0U; return ASN1X_OK;\n}}\n"); } else { let _ = writeln!(out, "    *v = ({tag_enum})idx; return ASN1X_OK;\n}}\n"); }
            }
            TypeExpr::OctetString { size } => {
                let (max, sc) = (size.as_ref().map(|r| r.max).unwrap_or(256), c_size_constraint(size));
                let _ = writeln!(out, "typedef struct {{ uint8_t data[{max}]; size_t len; }} {ty_name};\n\nstatic inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{ return asn1x_write_octet_string(w, rule, v->data, v->len, {sc}); }}\n\nstatic inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{ return asn1x_read_octet_string(r, rule, {sc}, v->data, sizeof(v->data), &v->len); }}\n");
            }
            TypeExpr::BitString { size, named } => {
                let (max_b, sc) = (size.as_ref().map(|r| ((r.max + 7) / 8).max(1)).unwrap_or(32), c_size_constraint(size));
                let _ = writeln!(out, "typedef struct {{ uint8_t data[{max_b}]; size_t bit_len; }} {ty_name};\n\nstatic inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{ return asn1x_write_bit_string(w, rule, v->data, v->bit_len, {sc}, {}); }}\n\nstatic inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{ return asn1x_read_bit_string(r, rule, {sc}, v->data, sizeof(v->data), &v->bit_len); }}\n", !named.is_empty());
            }
            TypeExpr::Ia5String { size } => {
                let (max, sc) = (size.as_ref().map(|r| r.max).unwrap_or(128), c_size_constraint(size));
                let _ = writeln!(out, "typedef struct {{ uint8_t data[{max}]; size_t len; }} {ty_name};\n\nstatic inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{ return asn1x_write_ia5_string(w, rule, v->data, v->len, {sc}); }}\n\nstatic inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{ return asn1x_read_ia5_string(r, rule, {sc}, v->data, sizeof(v->data), &v->len); }}\n");
            }
            TypeExpr::Utf8String { size } => {
                let max = size.as_ref().map(|r| r.max * 4).unwrap_or(256);
                let _ = writeln!(out, "typedef struct {{ uint8_t data[{max}]; size_t len; }} {ty_name};\n\nstatic inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{ return asn1x_write_utf8_string(w, rule, v->data, v->len); }}\n\nstatic inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{ return asn1x_read_utf8_string(r, rule, v->data, sizeof(v->data), &v->len); }}\n");
            }
            TypeExpr::SequenceOf { size, element } => {
                let (max, sc) = (size.as_ref().map(|r| r.max).unwrap_or(64), c_size_constraint(size));
                let _ = writeln!(out, "typedef struct {{ {} items[{max}]; size_t len; }} {ty_name};\n\nstatic inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{\n    asn1x_err_t err = asn1x_write_sequence_of_len(w, rule, v->len, {sc}); if (err != ASN1X_OK) return err;\n    for (size_t i = 0U; i < v->len; i++) {{", c_field_type(element));
                emit_c_encode(&mut out, "        ", element, "&v->items[i]");
                let _ = writeln!(out, "    }}\n    return ASN1X_OK;\n}}\n\nstatic inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{\n    asn1x_err_t err = asn1x_read_sequence_of_len(r, rule, {sc}, &v->len); if (err != ASN1X_OK) return err;\n    if (v->len > (sizeof(v->items) / sizeof(v->items[0]))) return ASN1X_ERR_BUF_TOO_SMALL;\n    for (size_t i = 0U; i < v->len; i++) {{");
                emit_c_decode(&mut out, "        ", element, "&v->items[i]");
                let _ = writeln!(out, "    }}\n    return ASN1X_OK;\n}}\n");
            }
            other => {
                let _ = writeln!(out, "typedef {} {ty_name};\n\nstatic inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK;", c_field_type(other));
                emit_c_encode(&mut out, "    ", other, "v");
                let _ = writeln!(out, "    (void)err; return ASN1X_OK;\n}}\n\nstatic inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK;");
                emit_c_decode(&mut out, "    ", other, "v");
                let _ = writeln!(out, "    (void)err; return ASN1X_OK;\n}}\n");
            }
        }
    }
    let _ = writeln!(out, "#endif /* {guard} */");
    out
}
