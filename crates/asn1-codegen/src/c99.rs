//! Zero-allocation strict ISO C99 header generator for ITU-T X.691 (UPER & APER).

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
    out
}

fn to_upper_snake(name: &str) -> String {
    to_snake_case(name).to_ascii_uppercase()
}

fn c_type_name(name: &str) -> String {
    format!("{}_t", to_pascal_case(name))
}

fn c_field_type(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Boolean => "bool".to_owned(),
        TypeExpr::Null => "uint8_t".to_owned(),
        TypeExpr::Integer { .. } => "int64_t".to_owned(),
        TypeExpr::Enumerated { .. } => "uint64_t".to_owned(),
        TypeExpr::OctetString { size } => {
            let max = size.as_ref().map(|r| r.max).unwrap_or(256);
            format!("struct {{ uint8_t data[{max}]; size_t len; }}")
        }
        TypeExpr::BitString { size } => {
            let max = size.as_ref().map(|r| (r.max + 7) / 8).unwrap_or(32);
            format!("struct {{ uint8_t data[{max}]; size_t len; }}")
        }
        TypeExpr::SequenceOf { size, element } => {
            let max = size.as_ref().map(|r| r.max).unwrap_or(64);
            format!("struct {{ {} items[{max}]; size_t len; }}", c_field_type(element))
        }
        TypeExpr::Reference(r) => c_type_name(r),
        TypeExpr::Sequence { .. } | TypeExpr::Choice { .. } => "uint8_t".to_owned(),
    }
}

fn c_size_constraint(size: &Option<IntRange>) -> String {
    match size {
        Some(r) => format!(
            "(asn1x_size_constraint_t){{ true, {}U, {}U, {} }}",
            r.min, r.max, r.extensible
        ),
        None => "(asn1x_size_constraint_t){ false, 0U, 0U, false }".to_owned(),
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
    resolved.sort_by_key(|(_, v)| *v);
    resolved
}

fn emit_c_encode(out: &mut String, indent: &str, ty: &TypeExpr, ptr: &str) {
    match ty {
        TypeExpr::Boolean => {
            let _ = writeln!(out, "{indent}err = asn1x_write_bit(w, *({ptr}));");
            let _ = writeln!(out, "{indent}if (err != ASN1X_OK) return err;");
        }
        TypeExpr::Null => {
            let _ = writeln!(out, "{indent}(void)({ptr});");
        }
        TypeExpr::Integer { range: Some(r), .. } => {
            let func = if r.extensible {
                "asn1x_write_extensible_constrained_i64"
            } else {
                "asn1x_write_constrained_i64"
            };
            let _ = writeln!(
                out,
                "{indent}err = {func}(w, rule, *({ptr}), (int64_t){}, (int64_t){});",
                r.min, r.max
            );
            let _ = writeln!(out, "{indent}if (err != ASN1X_OK) return err;");
        }
        TypeExpr::Integer { range: None, .. } => {
            let _ = writeln!(out, "{indent}err = asn1x_write_unconstrained_i64(w, rule, *({ptr}));");
            let _ = writeln!(out, "{indent}if (err != ASN1X_OK) return err;");
        }
        TypeExpr::OctetString { size } => {
            let sc = c_size_constraint(size);
            let _ = writeln!(
                out,
                "{indent}err = asn1x_write_octet_string(w, rule, ({ptr})->data, ({ptr})->len, {sc});"
            );
            let _ = writeln!(out, "{indent}if (err != ASN1X_OK) return err;");
        }
        TypeExpr::SequenceOf { size, element } => {
            let sc = c_size_constraint(size);
            let _ = writeln!(
                out,
                "{indent}err = asn1x_write_sequence_of_len(w, rule, ({ptr})->len, {sc});"
            );
            let _ = writeln!(out, "{indent}if (err != ASN1X_OK) return err;");
            let _ = writeln!(out, "{indent}for (size_t i = 0U; i < ({ptr})->len; i++) {{");
            emit_c_encode(out, &format!("{indent}    "), element, &format!("&({ptr})->items[i]"));
            let _ = writeln!(out, "{indent}}}");
        }
        TypeExpr::Reference(rname) => {
            let fn_prefix = to_pascal_case(rname);
            let _ = writeln!(out, "{indent}err = {fn_prefix}_encode({ptr}, w, rule);");
            let _ = writeln!(out, "{indent}if (err != ASN1X_OK) return err;");
        }
        _ => {
            let _ = writeln!(out, "{indent}return ASN1X_ERR_UNSUPPORTED_EXT;");
        }
    }
}

fn emit_c_decode(out: &mut String, indent: &str, ty: &TypeExpr, ptr: &str) {
    match ty {
        TypeExpr::Boolean => {
            let _ = writeln!(out, "{indent}err = asn1x_read_bit(r, {ptr});");
            let _ = writeln!(out, "{indent}if (err != ASN1X_OK) return err;");
        }
        TypeExpr::Null => {
            let _ = writeln!(out, "{indent}(void)({ptr});");
        }
        TypeExpr::Integer { range: Some(r), .. } => {
            let func = if r.extensible {
                "asn1x_read_extensible_constrained_i64"
            } else {
                "asn1x_read_constrained_i64"
            };
            let _ = writeln!(
                out,
                "{indent}err = {func}(r, rule, (int64_t){}, (int64_t){}, {ptr});",
                r.min, r.max
            );
            let _ = writeln!(out, "{indent}if (err != ASN1X_OK) return err;");
        }
        TypeExpr::Integer { range: None, .. } => {
            let _ = writeln!(out, "{indent}err = asn1x_read_unconstrained_i64(r, rule, {ptr});");
            let _ = writeln!(out, "{indent}if (err != ASN1X_OK) return err;");
        }
        TypeExpr::OctetString { size } => {
            let sc = c_size_constraint(size);
            let _ = writeln!(
                out,
                "{indent}err = asn1x_read_octet_string(r, rule, {sc}, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len);"
            );
            let _ = writeln!(out, "{indent}if (err != ASN1X_OK) return err;");
        }
        TypeExpr::SequenceOf { size, element } => {
            let sc = c_size_constraint(size);
            let _ = writeln!(
                out,
                "{indent}err = asn1x_read_sequence_of_len(r, rule, {sc}, &({ptr})->len);"
            );
            let _ = writeln!(out, "{indent}if (err != ASN1X_OK) return err;");
            let _ = writeln!(
                out,
                "{indent}if (({ptr})->len > (sizeof(({ptr})->items) / sizeof(({ptr})->items[0]))) return ASN1X_ERR_BUF_TOO_SMALL;"
            );
            let _ = writeln!(out, "{indent}for (size_t i = 0U; i < ({ptr})->len; i++) {{");
            emit_c_decode(out, &format!("{indent}    "), element, &format!("&({ptr})->items[i]"));
            let _ = writeln!(out, "{indent}}}");
        }
        TypeExpr::Reference(rname) => {
            let fn_prefix = to_pascal_case(rname);
            let _ = writeln!(out, "{indent}err = {fn_prefix}_decode({ptr}, r, rule);");
            let _ = writeln!(out, "{indent}if (err != ASN1X_OK) return err;");
        }
        _ => {
            let _ = writeln!(out, "{indent}return ASN1X_ERR_UNSUPPORTED_EXT;");
        }
    }
}

pub fn generate_c99_header(module: &Module) -> String {
    let mut out = String::new();
    let guard = format!("ASN1X_{}_H", to_upper_snake(&module.name));
    let _ = writeln!(out, "/* Generated by asn1x from module `{}` (zero-alloc ISO C99). */", module.name);
    let _ = writeln!(out, "#ifndef {guard}");
    let _ = writeln!(out, "#define {guard}");
    let _ = writeln!(out);
    let _ = writeln!(out, "#include \"asn1x_per.h\"");
    let _ = writeln!(out);

    for assign in &module.assignments {
        let prefix = to_pascal_case(&assign.name);
        let ty_name = c_type_name(&assign.name);
        match &assign.ty {
            TypeExpr::Sequence { fields, extensible } => {
                let _ = writeln!(out, "typedef struct {{");
                for f in fields {
                    let fname = to_snake_case(&f.name);
                    if f.optional {
                        let _ = writeln!(out, "    bool has_{fname};");
                    }
                    let _ = writeln!(out, "    {} {fname};", c_field_type(&f.ty));
                }
                let _ = writeln!(out, "}} {ty_name};\n");

                let _ = writeln!(
                    out,
                    "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{"
                );
                let _ = writeln!(out, "    asn1x_err_t err = ASN1X_OK;");
                if *extensible {
                    let _ = writeln!(out, "    err = asn1x_write_bit(w, false);");
                    let _ = writeln!(out, "    if (err != ASN1X_OK) return err;");
                }
                for f in fields.iter().filter(|f| f.optional) {
                    let fname = to_snake_case(&f.name);
                    let _ = writeln!(out, "    err = asn1x_write_bit(w, v->has_{fname});");
                    let _ = writeln!(out, "    if (err != ASN1X_OK) return err;");
                }
                for f in fields {
                    let fname = to_snake_case(&f.name);
                    if f.optional {
                        let _ = writeln!(out, "    if (v->has_{fname}) {{");
                        emit_c_encode(&mut out, "        ", &f.ty, &format!("&v->{fname}"));
                        let _ = writeln!(out, "    }}");
                    } else {
                        emit_c_encode(&mut out, "    ", &f.ty, &format!("&v->{fname}"));
                    }
                }
                let _ = writeln!(out, "    return ASN1X_OK;");
                let _ = writeln!(out, "}}\n");

                let _ = writeln!(
                    out,
                    "static inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{"
                );
                let _ = writeln!(out, "    asn1x_err_t err = ASN1X_OK;");
                if *extensible {
                    let _ = writeln!(out, "    bool ext_bit = false;");
                    let _ = writeln!(out, "    err = asn1x_read_bit(r, &ext_bit);");
                    let _ = writeln!(out, "    if (err != ASN1X_OK) return err;");
                }
                for f in fields.iter().filter(|f| f.optional) {
                    let fname = to_snake_case(&f.name);
                    let _ = writeln!(out, "    err = asn1x_read_bit(r, &v->has_{fname});");
                    let _ = writeln!(out, "    if (err != ASN1X_OK) return err;");
                }
                for f in fields {
                    let fname = to_snake_case(&f.name);
                    if f.optional {
                        let _ = writeln!(out, "    if (v->has_{fname}) {{");
                        emit_c_decode(&mut out, "        ", &f.ty, &format!("&v->{fname}"));
                        let _ = writeln!(out, "    }}");
                    } else {
                        emit_c_decode(&mut out, "    ", &f.ty, &format!("&v->{fname}"));
                    }
                }
                if *extensible {
                    let _ = writeln!(out, "    if (ext_bit) {{");
                    let _ = writeln!(out, "        err = asn1x_skip_sequence_extensions(r, rule);");
                    let _ = writeln!(out, "        if (err != ASN1X_OK) return err;");
                    let _ = writeln!(out, "    }}");
                }
                let _ = writeln!(out, "    return ASN1X_OK;");
                let _ = writeln!(out, "}}\n");
            }
            TypeExpr::Choice {
                alternatives,
                extensible,
            } => {
                let tag_enum = format!("{prefix}_tag_t");
                let _ = writeln!(out, "typedef enum {{");
                for (idx, alt) in alternatives.iter().enumerate() {
                    let ename = format!("{prefix}_{}", to_upper_snake(&alt.name));
                    let comma = if idx + 1 < alternatives.len() || *extensible { "," } else { "" };
                    let _ = writeln!(out, "    {ename} = {idx}{comma}");
                }
                if *extensible {
                    let _ = writeln!(out, "    {prefix}_UNKNOWN_EXT = {}", alternatives.len());
                }
                let _ = writeln!(out, "}} {tag_enum};\n");

                let _ = writeln!(out, "typedef struct {{");
                let _ = writeln!(out, "    {tag_enum} tag;");
                if *extensible {
                    let _ = writeln!(out, "    uint64_t ext_index;");
                }
                let has_payload = alternatives.iter().any(|a| !matches!(a.ty, TypeExpr::Null));
                if has_payload {
                    let _ = writeln!(out, "    union {{");
                    for alt in alternatives {
                        if !matches!(alt.ty, TypeExpr::Null) {
                            let fname = to_snake_case(&alt.name);
                            let _ = writeln!(out, "        {} {fname};", c_field_type(&alt.ty));
                        }
                    }
                    let _ = writeln!(out, "    }} u;");
                }
                let _ = writeln!(out, "}} {ty_name};\n");

                let last_idx = alternatives.len().saturating_sub(1);
                let _ = writeln!(
                    out,
                    "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{"
                );
                let _ = writeln!(out, "    asn1x_err_t err = ASN1X_OK;");
                let _ = writeln!(out, "    switch (v->tag) {{");
                for (idx, alt) in alternatives.iter().enumerate() {
                    let ename = format!("{prefix}_{}", to_upper_snake(&alt.name));
                    let _ = writeln!(out, "        case {ename}:");
                    if *extensible {
                        let _ = writeln!(out, "            err = asn1x_write_bit(w, false);");
                        let _ = writeln!(out, "            if (err != ASN1X_OK) return err;");
                    }
                    let _ = writeln!(
                        out,
                        "            err = asn1x_write_constrained_i64(w, rule, (int64_t){idx}, 0, (int64_t){last_idx});"
                    );
                    let _ = writeln!(out, "            if (err != ASN1X_OK) return err;");
                    if !matches!(alt.ty, TypeExpr::Null) {
                        let fname = to_snake_case(&alt.name);
                        emit_c_encode(&mut out, "            ", &alt.ty, &format!("&v->u.{fname}"));
                    }
                    let _ = writeln!(out, "            return ASN1X_OK;");
                }
                let _ = writeln!(out, "        default:");
                let _ = writeln!(out, "            return ASN1X_ERR_UNSUPPORTED_EXT;");
                let _ = writeln!(out, "    }}");
                let _ = writeln!(out, "}}\n");

                let _ = writeln!(
                    out,
                    "static inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{"
                );
                let _ = writeln!(out, "    asn1x_err_t err = ASN1X_OK;");
                if *extensible {
                    let _ = writeln!(out, "    bool is_ext = false;");
                    let _ = writeln!(out, "    err = asn1x_read_bit(r, &is_ext);");
                    let _ = writeln!(out, "    if (err != ASN1X_OK) return err;");
                    let _ = writeln!(out, "    if (is_ext) {{");
                    let _ = writeln!(out, "        v->tag = {prefix}_UNKNOWN_EXT;");
                    let _ = writeln!(out, "        err = asn1x_read_normally_small_nonneg(r, rule, &v->ext_index);");
                    let _ = writeln!(out, "        if (err != ASN1X_OK) return err;");
                    let _ = writeln!(out, "        return asn1x_skip_open_type(r, rule);");
                    let _ = writeln!(out, "    }}");
                }
                let _ = writeln!(out, "    int64_t idx = 0;");
                let _ = writeln!(
                    out,
                    "    err = asn1x_read_constrained_i64(r, rule, 0, (int64_t){last_idx}, &idx);"
                );
                let _ = writeln!(out, "    if (err != ASN1X_OK) return err;");
                let _ = writeln!(out, "    switch (idx) {{");
                for (idx, alt) in alternatives.iter().enumerate() {
                    let ename = format!("{prefix}_{}", to_upper_snake(&alt.name));
                    let _ = writeln!(out, "        case {idx}:");
                    let _ = writeln!(out, "            v->tag = {ename};");
                    if !matches!(alt.ty, TypeExpr::Null) {
                        let fname = to_snake_case(&alt.name);
                        emit_c_decode(&mut out, "            ", &alt.ty, &format!("&v->u.{fname}"));
                    }
                    let _ = writeln!(out, "            return ASN1X_OK;");
                }
                let _ = writeln!(out, "        default:");
                let _ = writeln!(out, "            return ASN1X_ERR_OUT_OF_RANGE;");
                let _ = writeln!(out, "    }}");
                let _ = writeln!(out, "}}\n");
            }
            TypeExpr::Enumerated { items, extensible } => {
                let sorted = sorted_enum_items(items);
                let last_idx = sorted.len().saturating_sub(1);
                let tag_enum = format!("{prefix}_tag_t");
                let _ = writeln!(out, "typedef enum {{");
                for (idx, (name, _)) in sorted.iter().enumerate() {
                    let ename = format!("{prefix}_{}", to_upper_snake(name));
                    let comma = if idx + 1 < sorted.len() || *extensible { "," } else { "" };
                    let _ = writeln!(out, "    {ename} = {idx}{comma}");
                }
                if *extensible {
                    let _ = writeln!(out, "    {prefix}_UNKNOWN_EXT = {}", sorted.len());
                }
                let _ = writeln!(out, "}} {tag_enum};\n");

                if *extensible {
                    let _ = writeln!(out, "typedef struct {{");
                    let _ = writeln!(out, "    {tag_enum} tag;");
                    let _ = writeln!(out, "    uint64_t ext_index;");
                    let _ = writeln!(out, "}} {ty_name};\n");
                } else {
                    let _ = writeln!(out, "typedef {tag_enum} {ty_name};\n");
                }

                let _ = writeln!(
                    out,
                    "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{"
                );
                let _ = writeln!(out, "    asn1x_err_t err = ASN1X_OK;");
                if *extensible {
                    let _ = writeln!(out, "    if (v->tag == {prefix}_UNKNOWN_EXT) {{");
                    let _ = writeln!(out, "        err = asn1x_write_bit(w, true);");
                    let _ = writeln!(out, "        if (err != ASN1X_OK) return err;");
                    let _ = writeln!(out, "        return asn1x_write_normally_small_nonneg(w, rule, v->ext_index);");
                    let _ = writeln!(out, "    }}");
                    let _ = writeln!(out, "    err = asn1x_write_bit(w, false);");
                    let _ = writeln!(out, "    if (err != ASN1X_OK) return err;");
                    let _ = writeln!(
                        out,
                        "    return asn1x_write_constrained_i64(w, rule, (int64_t)v->tag, 0, (int64_t){last_idx});"
                    );
                } else {
                    let _ = writeln!(out, "    (void)err;");
                    let _ = writeln!(
                        out,
                        "    return asn1x_write_constrained_i64(w, rule, (int64_t)(*v), 0, (int64_t){last_idx});"
                    );
                }
                let _ = writeln!(out, "}}\n");

                let _ = writeln!(
                    out,
                    "static inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{"
                );
                let _ = writeln!(out, "    asn1x_err_t err = ASN1X_OK;");
                if *extensible {
                    let _ = writeln!(out, "    bool is_ext = false;");
                    let _ = writeln!(out, "    err = asn1x_read_bit(r, &is_ext);");
                    let _ = writeln!(out, "    if (err != ASN1X_OK) return err;");
                    let _ = writeln!(out, "    if (is_ext) {{");
                    let _ = writeln!(out, "        v->tag = {prefix}_UNKNOWN_EXT;");
                    let _ = writeln!(out, "        return asn1x_read_normally_small_nonneg(r, rule, &v->ext_index);");
                    let _ = writeln!(out, "    }}");
                }
                let _ = writeln!(out, "    int64_t idx = 0;");
                let _ = writeln!(
                    out,
                    "    err = asn1x_read_constrained_i64(r, rule, 0, (int64_t){last_idx}, &idx);"
                );
                let _ = writeln!(out, "    if (err != ASN1X_OK) return err;");
                if *extensible {
                    let _ = writeln!(out, "    v->tag = ({tag_enum})idx;");
                    let _ = writeln!(out, "    v->ext_index = 0U;");
                } else {
                    let _ = writeln!(out, "    *v = ({tag_enum})idx;");
                }
                let _ = writeln!(out, "    return ASN1X_OK;");
                let _ = writeln!(out, "}}\n");
            }
            TypeExpr::OctetString { size } => {
                let max = size.as_ref().map(|r| r.max).unwrap_or(256);
                let sc = c_size_constraint(size);
                let _ = writeln!(out, "typedef struct {{ uint8_t data[{max}]; size_t len; }} {ty_name};\n");
                let _ = writeln!(
                    out,
                    "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{"
                );
                let _ = writeln!(out, "    return asn1x_write_octet_string(w, rule, v->data, v->len, {sc});");
                let _ = writeln!(out, "}}\n");
                let _ = writeln!(
                    out,
                    "static inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{"
                );
                let _ = writeln!(
                    out,
                    "    return asn1x_read_octet_string(r, rule, {sc}, v->data, sizeof(v->data), &v->len);"
                );
                let _ = writeln!(out, "}}\n");
            }
            TypeExpr::SequenceOf { size, element } => {
                let max = size.as_ref().map(|r| r.max).unwrap_or(64);
                let sc = c_size_constraint(size);
                let elem_c = c_field_type(element);
                let _ = writeln!(out, "typedef struct {{ {elem_c} items[{max}]; size_t len; }} {ty_name};\n");
                let _ = writeln!(
                    out,
                    "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{"
                );
                let _ = writeln!(out, "    asn1x_err_t err = asn1x_write_sequence_of_len(w, rule, v->len, {sc});");
                let _ = writeln!(out, "    if (err != ASN1X_OK) return err;");
                let _ = writeln!(out, "    for (size_t i = 0U; i < v->len; i++) {{");
                emit_c_encode(&mut out, "        ", element, "&v->items[i]");
                let _ = writeln!(out, "    }}");
                let _ = writeln!(out, "    return ASN1X_OK;");
                let _ = writeln!(out, "}}\n");
                let _ = writeln!(
                    out,
                    "static inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{"
                );
                let _ = writeln!(out, "    asn1x_err_t err = asn1x_read_sequence_of_len(r, rule, {sc}, &v->len);");
                let _ = writeln!(out, "    if (err != ASN1X_OK) return err;");
                let _ = writeln!(out, "    if (v->len > (sizeof(v->items) / sizeof(v->items[0]))) return ASN1X_ERR_BUF_TOO_SMALL;");
                let _ = writeln!(out, "    for (size_t i = 0U; i < v->len; i++) {{");
                emit_c_decode(&mut out, "        ", element, "&v->items[i]");
                let _ = writeln!(out, "    }}");
                let _ = writeln!(out, "    return ASN1X_OK;");
                let _ = writeln!(out, "}}\n");
            }
            other => {
                let inner_c = c_field_type(other);
                let _ = writeln!(out, "typedef {inner_c} {ty_name};\n");
                let _ = writeln!(
                    out,
                    "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{"
                );
                let _ = writeln!(out, "    asn1x_err_t err = ASN1X_OK;");
                emit_c_encode(&mut out, "    ", other, "v");
                let _ = writeln!(out, "    (void)err;");
                let _ = writeln!(out, "    return ASN1X_OK;");
                let _ = writeln!(out, "}}\n");
                let _ = writeln!(
                    out,
                    "static inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{"
                );
                let _ = writeln!(out, "    asn1x_err_t err = ASN1X_OK;");
                emit_c_decode(&mut out, "    ", other, "v");
                let _ = writeln!(out, "    (void)err;");
                let _ = writeln!(out, "    return ASN1X_OK;");
                let _ = writeln!(out, "}}\n");
            }
        }
    }

    let _ = writeln!(out, "#endif /* {guard} */");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use asn1_ast::{Assignment, Field, TaggingMode};

    #[test]
    fn emits_zero_alloc_c99_header() {
        let module = Module {
            name: "Demo".to_owned(),
            tagging: TaggingMode::Automatic,
            extensibility_implied: false,
            assignments: vec![Assignment {
                name: "Ping".to_owned(),
                ty: TypeExpr::Sequence {
                    extensible: true,
                    fields: vec![Field {
                        name: "seq".to_owned(),
                        ty: TypeExpr::Integer {
                            range: Some(IntRange {
                                min: 0,
                                max: 255,
                                extensible: false,
                            }),
                            named: Vec::new(),
                        },
                        optional: false,
                    }],
                },
            }],
        };
        let h = generate_c99_header(&module);
        assert!(h.contains("#include \"asn1x_per.h\""));
        assert!(h.contains("typedef struct"));
        assert!(h.contains("Ping_encode"));
        assert!(h.contains("Ping_decode"));
        assert!(!h.contains("malloc"));
    }
}
