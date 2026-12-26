//! Zero-allocation strict ISO C99 header generator for ITU-T X.691 (UPER & APER).

use asn1_ast::{Assignment, DefaultValue, ExtItem, Field, IntRange, Module, NamedNumber, TypeExpr};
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
        TypeExpr::Ia5String { size, .. }
        | TypeExpr::VisibleString { size, .. }
        | TypeExpr::PrintableString { size, .. }
        | TypeExpr::NumericString { size, .. } => {
            format!("struct {{ uint8_t data[{}]; size_t len; }}", size.as_ref().map(|r| r.max).unwrap_or(128))
        }
        TypeExpr::Utf8String { size } => format!("struct {{ uint8_t data[{}]; size_t len; }}", size.as_ref().map(|r| r.max * 4).unwrap_or(256)),
        TypeExpr::SequenceOf { size, element } | TypeExpr::SetOf { size, element } => format!("struct {{ {} items[{}]; size_t len; }}", c_field_type(element), size.as_ref().map(|r| r.max).unwrap_or(64)),
        TypeExpr::Reference(r) => c_type_name(r),
        TypeExpr::Sequence { .. } | TypeExpr::Set { .. } | TypeExpr::Choice { .. } => "uint8_t".to_owned(),
    }
}

fn c_size_constraint(size: &Option<IntRange>) -> String {
    match size {
        Some(r) => format!("(asn1x_size_constraint_t){{ true, {}U, {}U, {} }}", r.min, r.max, r.extensible),
        None => "(asn1x_size_constraint_t){ false, 0U, 0U, false }".to_owned(),
    }
}

fn c_alpha_bytes(alpha: &[u8]) -> String {
    alpha.iter().map(|b| format!("0x{b:02X}U")).collect::<Vec<_>>().join(", ")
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

fn resolve_named_value(items: &[NamedNumber], name: &str) -> Option<i128> {
    let mut next_val: i128 = 0;
    for item in items {
        let v = item.value.unwrap_or(next_val);
        next_val = v + 1;
        if item.name == name {
            return Some(v);
        }
    }
    None
}

fn find_assignment<'a>(assignments: &'a [Assignment], name: &str) -> Option<&'a Assignment> {
    assignments.iter().find(|a| a.name == name)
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

fn c_byte_list(s: &str) -> String {
    s.as_bytes().iter().map(|b| format!("0x{b:02X}U")).collect::<Vec<_>>().join(", ")
}

fn emit_c_default_check(out: &mut String, indent: &str, fname: &str, ty: &TypeExpr, def: &DefaultValue, ptr: &str, assignments: &[Assignment]) {
    match def {
        DefaultValue::Bool(b) => {
            let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == {});", if *b { "true" } else { "false" });
        }
        DefaultValue::Int(n) => {
            let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == (int64_t)({n}));");
        }
        DefaultValue::Null => {
            let _ = writeln!(out, "{indent}bool is_def_{fname} = true;");
        }
        DefaultValue::Str(s) => {
            let bytes = s.as_bytes();
            if bytes.is_empty() {
                let _ = writeln!(out, "{indent}bool is_def_{fname} = (({ptr})->len == 0U);");
            } else {
                let _ = writeln!(out, "{indent}static const uint8_t def_{fname}[{}] = {{ {} }};", bytes.len(), c_byte_list(s));
                let _ = writeln!(out, "{indent}bool is_def_{fname} = (({ptr})->len == {}U);", bytes.len());
                let _ = writeln!(out, "{indent}if (is_def_{fname}) {{ for (size_t di = 0U; di < {}U; di++) {{ if (({ptr})->data[di] != def_{fname}[di]) {{ is_def_{fname} = false; break; }} }} }}", bytes.len());
            }
        }
        DefaultValue::Ident(ident) => match ty {
            TypeExpr::Enumerated { items, .. } => {
                let sorted = sorted_enum_items(items);
                let idx = sorted.iter().position(|(n, _)| n == ident).unwrap_or(0);
                let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == (uint64_t){idx}U);");
            }
            TypeExpr::Integer { named, .. } => {
                let v = resolve_named_value(named, ident).unwrap_or(0);
                let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == (int64_t)({v}));");
            }
            TypeExpr::Reference(rname) => match find_assignment(assignments, rname).map(|a| &a.ty) {
                Some(TypeExpr::Enumerated { extensible: true, .. }) => {
                    let _ = writeln!(out, "{indent}bool is_def_{fname} = (({ptr})->tag == {}_{});", to_pascal_case(rname), to_upper_snake(ident));
                }
                Some(TypeExpr::Enumerated { extensible: false, .. }) => {
                    let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == {}_{});", to_pascal_case(rname), to_upper_snake(ident));
                }
                Some(TypeExpr::Integer { named, .. }) => {
                    let v = resolve_named_value(named, ident).unwrap_or(0);
                    let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == (int64_t)({v}));");
                }
                _ => {
                    let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == {}_{});", to_pascal_case(rname), to_upper_snake(ident));
                }
            },
            _ => {
                let _ = writeln!(out, "{indent}bool is_def_{fname} = false;");
            }
        },
    }
}

fn emit_c_default_assign(out: &mut String, indent: &str, fname: &str, ty: &TypeExpr, def: &DefaultValue, ptr: &str, assignments: &[Assignment]) {
    match def {
        DefaultValue::Bool(b) => {
            let _ = writeln!(out, "{indent}*({ptr}) = {};", if *b { "true" } else { "false" });
        }
        DefaultValue::Int(n) => {
            let _ = writeln!(out, "{indent}*({ptr}) = (int64_t)({n});");
        }
        DefaultValue::Null => {
            let _ = writeln!(out, "{indent}*({ptr}) = 0U;");
        }
        DefaultValue::Str(s) => {
            let bytes = s.as_bytes();
            if bytes.is_empty() {
                let _ = writeln!(out, "{indent}({ptr})->len = 0U;");
            } else {
                let _ = writeln!(out, "{indent}static const uint8_t def_{fname}[{}] = {{ {} }};", bytes.len(), c_byte_list(s));
                let _ = writeln!(out, "{indent}if (sizeof(({ptr})->data) < {}U) return ASN1X_ERR_BUF_TOO_SMALL;", bytes.len());
                let _ = writeln!(out, "{indent}for (size_t di = 0U; di < {}U; di++) {{ ({ptr})->data[di] = def_{fname}[di]; }} ({ptr})->len = {}U;", bytes.len(), bytes.len());
            }
        }
        DefaultValue::Ident(ident) => match ty {
            TypeExpr::Enumerated { items, .. } => {
                let sorted = sorted_enum_items(items);
                let idx = sorted.iter().position(|(n, _)| n == ident).unwrap_or(0);
                let _ = writeln!(out, "{indent}*({ptr}) = (uint64_t){idx}U;");
            }
            TypeExpr::Integer { named, .. } => {
                let v = resolve_named_value(named, ident).unwrap_or(0);
                let _ = writeln!(out, "{indent}*({ptr}) = (int64_t)({v});");
            }
            TypeExpr::Reference(rname) => match find_assignment(assignments, rname).map(|a| &a.ty) {
                Some(TypeExpr::Enumerated { extensible: true, .. }) => {
                    let _ = writeln!(out, "{indent}({ptr})->tag = {}_{}; ({ptr})->ext_index = 0U;", to_pascal_case(rname), to_upper_snake(ident));
                }
                Some(TypeExpr::Enumerated { extensible: false, .. }) => {
                    let _ = writeln!(out, "{indent}*({ptr}) = {}_{};", to_pascal_case(rname), to_upper_snake(ident));
                }
                Some(TypeExpr::Integer { named, .. }) => {
                    let v = resolve_named_value(named, ident).unwrap_or(0);
                    let _ = writeln!(out, "{indent}*({ptr}) = (int64_t)({v});");
                }
                _ => {
                    let _ = writeln!(out, "{indent}*({ptr}) = {}_{};", to_pascal_case(rname), to_upper_snake(ident));
                }
            },
            _ => {}
        },
    }
}

fn emit_c_visible_check(out: &mut String, indent: &str, ptr: &str) {
    let _ = writeln!(out, "{indent}for (size_t ci = 0U; ci < ({ptr})->len; ci++) {{ uint8_t ch = ({ptr})->data[ci]; if (ch < 0x20U || ch > 0x7EU) return ASN1X_ERR_OUT_OF_RANGE; }}");
}

fn emit_c_printable_check(out: &mut String, indent: &str, ptr: &str) {
    let _ = writeln!(out, "{indent}for (size_t ci = 0U; ci < ({ptr})->len; ci++) {{ uint8_t ch = ({ptr})->data[ci]; bool ok = (ch >= 0x41U && ch <= 0x5AU) || (ch >= 0x61U && ch <= 0x7AU) || (ch >= 0x30U && ch <= 0x39U) || ch == 0x20U || ch == 0x27U || ch == 0x28U || ch == 0x29U || ch == 0x2BU || ch == 0x2CU || ch == 0x2DU || ch == 0x2EU || ch == 0x2FU || ch == 0x3AU || ch == 0x3DU || ch == 0x3FU; if (!ok) return ASN1X_ERR_OUT_OF_RANGE; }}");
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
        TypeExpr::Ia5String { size, from: None } => { let _ = writeln!(out, "{indent}err = asn1x_write_ia5_string(w, rule, ({ptr})->data, ({ptr})->len, {}); if (err != ASN1X_OK) return err;", c_size_constraint(size)); }
        TypeExpr::Ia5String { size, from: Some(alpha) } => {
            let _ = writeln!(out, "{indent}{{ static const uint8_t pa[{}] = {{ {} }}; err = asn1x_write_permitted_string(w, rule, ({ptr})->data, ({ptr})->len, pa, {}U, {}); }} if (err != ASN1X_OK) return err;", alpha.len(), c_alpha_bytes(alpha), alpha.len(), c_size_constraint(size));
        }
        TypeExpr::VisibleString { size, from: None } => {
            emit_c_visible_check(out, indent, ptr);
            let _ = writeln!(out, "{indent}err = asn1x_write_ia5_string(w, rule, ({ptr})->data, ({ptr})->len, {}); if (err != ASN1X_OK) return err;", c_size_constraint(size));
        }
        TypeExpr::VisibleString { size, from: Some(alpha) } => {
            emit_c_visible_check(out, indent, ptr);
            let _ = writeln!(out, "{indent}{{ static const uint8_t pa[{}] = {{ {} }}; err = asn1x_write_permitted_string(w, rule, ({ptr})->data, ({ptr})->len, pa, {}U, {}); }} if (err != ASN1X_OK) return err;", alpha.len(), c_alpha_bytes(alpha), alpha.len(), c_size_constraint(size));
        }
        TypeExpr::PrintableString { size, from: None } => {
            emit_c_printable_check(out, indent, ptr);
            let _ = writeln!(out, "{indent}err = asn1x_write_ia5_string(w, rule, ({ptr})->data, ({ptr})->len, {}); if (err != ASN1X_OK) return err;", c_size_constraint(size));
        }
        TypeExpr::PrintableString { size, from: Some(alpha) } => {
            emit_c_printable_check(out, indent, ptr);
            let _ = writeln!(out, "{indent}{{ static const uint8_t pa[{}] = {{ {} }}; err = asn1x_write_permitted_string(w, rule, ({ptr})->data, ({ptr})->len, pa, {}U, {}); }} if (err != ASN1X_OK) return err;", alpha.len(), c_alpha_bytes(alpha), alpha.len(), c_size_constraint(size));
        }
        TypeExpr::NumericString { size, from: None } => { let _ = writeln!(out, "{indent}err = asn1x_write_numeric_string(w, rule, ({ptr})->data, ({ptr})->len, {}); if (err != ASN1X_OK) return err;", c_size_constraint(size)); }
        TypeExpr::NumericString { size, from: Some(alpha) } => {
            let _ = writeln!(out, "{indent}{{ static const uint8_t pa[{}] = {{ {} }}; err = asn1x_write_permitted_string(w, rule, ({ptr})->data, ({ptr})->len, pa, {}U, {}); }} if (err != ASN1X_OK) return err;", alpha.len(), c_alpha_bytes(alpha), alpha.len(), c_size_constraint(size));
        }
        TypeExpr::Utf8String { .. } => { let _ = writeln!(out, "{indent}err = asn1x_write_utf8_string(w, rule, ({ptr})->data, ({ptr})->len); if (err != ASN1X_OK) return err;"); }
        TypeExpr::SequenceOf { size, element } | TypeExpr::SetOf { size, element } => {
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
        TypeExpr::Ia5String { size, from: None } => { let _ = writeln!(out, "{indent}err = asn1x_read_ia5_string(r, rule, {}, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); if (err != ASN1X_OK) return err;", c_size_constraint(size)); }
        TypeExpr::Ia5String { size, from: Some(alpha) } => {
            let _ = writeln!(out, "{indent}{{ static const uint8_t pa[{}] = {{ {} }}; err = asn1x_read_permitted_string(r, rule, pa, {}U, {}, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); }} if (err != ASN1X_OK) return err;", alpha.len(), c_alpha_bytes(alpha), alpha.len(), c_size_constraint(size));
        }
        TypeExpr::VisibleString { size, from: None } => {
            let _ = writeln!(out, "{indent}err = asn1x_read_ia5_string(r, rule, {}, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); if (err != ASN1X_OK) return err;", c_size_constraint(size));
            emit_c_visible_check(out, indent, ptr);
        }
        TypeExpr::VisibleString { size, from: Some(alpha) } => {
            let _ = writeln!(out, "{indent}{{ static const uint8_t pa[{}] = {{ {} }}; err = asn1x_read_permitted_string(r, rule, pa, {}U, {}, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); }} if (err != ASN1X_OK) return err;", alpha.len(), c_alpha_bytes(alpha), alpha.len(), c_size_constraint(size));
            emit_c_visible_check(out, indent, ptr);
        }
        TypeExpr::PrintableString { size, from: None } => {
            let _ = writeln!(out, "{indent}err = asn1x_read_ia5_string(r, rule, {}, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); if (err != ASN1X_OK) return err;", c_size_constraint(size));
            emit_c_printable_check(out, indent, ptr);
        }
        TypeExpr::PrintableString { size, from: Some(alpha) } => {
            let _ = writeln!(out, "{indent}{{ static const uint8_t pa[{}] = {{ {} }}; err = asn1x_read_permitted_string(r, rule, pa, {}U, {}, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); }} if (err != ASN1X_OK) return err;", alpha.len(), c_alpha_bytes(alpha), alpha.len(), c_size_constraint(size));
            emit_c_printable_check(out, indent, ptr);
        }
        TypeExpr::NumericString { size, from: None } => { let _ = writeln!(out, "{indent}err = asn1x_read_numeric_string(r, rule, {}, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); if (err != ASN1X_OK) return err;", c_size_constraint(size)); }
        TypeExpr::NumericString { size, from: Some(alpha) } => {
            let _ = writeln!(out, "{indent}{{ static const uint8_t pa[{}] = {{ {} }}; err = asn1x_read_permitted_string(r, rule, pa, {}U, {}, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); }} if (err != ASN1X_OK) return err;", alpha.len(), c_alpha_bytes(alpha), alpha.len(), c_size_constraint(size));
        }
        TypeExpr::Utf8String { .. } => { let _ = writeln!(out, "{indent}err = asn1x_read_utf8_string(r, rule, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); if (err != ASN1X_OK) return err;"); }
        TypeExpr::SequenceOf { size, element } | TypeExpr::SetOf { size, element } => {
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

fn emit_c_seq(out: &mut String, prefix: &str, fields: &[Field], extensible: bool, extensions: &[ExtItem], assignments: &[Assignment]) {
    for (i, ext) in extensions.iter().enumerate() {
        if let ExtItem::Group(gfields) = ext {
            emit_c_seq(out, &format!("{prefix}_ext{i}"), gfields, false, &[], assignments);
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
    let _ = writeln!(out, "    asn1x_err_t err = ASN1X_OK; (void)err;");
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
    for f in fields.iter().filter(|f| f.optional || f.default.is_some()) {
        let fname = to_snake_case(&f.name);
        if f.optional {
            let _ = writeln!(out, "    err = asn1x_write_bit(w, v->has_{fname}); if (err != ASN1X_OK) return err;");
        } else if let Some(def) = &f.default {
            emit_c_default_check(out, "    ", &fname, &f.ty, def, &format!("&v->{fname}"), assignments);
            let _ = writeln!(out, "    err = asn1x_write_bit(w, !is_def_{fname}); if (err != ASN1X_OK) return err;");
        }
    }
    for f in fields {
        let fname = to_snake_case(&f.name);
        if f.optional {
            let _ = writeln!(out, "    if (v->has_{fname}) {{");
            emit_c_encode(out, "        ", &f.ty, &format!("&v->{fname}"));
            let _ = writeln!(out, "    }}");
        } else if f.default.is_some() {
            let _ = writeln!(out, "    if (!is_def_{fname}) {{");
            emit_c_encode(out, "        ", &f.ty, &format!("&v->{fname}"));
            let _ = writeln!(out, "    }}");
        } else {
            emit_c_encode(out, "    ", &f.ty, &format!("&v->{fname}"));
        }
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
            let _ = writeln!(out, "            err = asn1x_write_open_type(ow, rule, eb, elen);");
            let _ = writeln!(out, "            if (err != ASN1X_OK) return err;\n        }}");
        }
        let _ = writeln!(out, "    }}");
    }
    let _ = writeln!(out, "    return ASN1X_OK;\n}}\n");

    let _ = writeln!(out, "static inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{");
    let _ = writeln!(out, "    asn1x_err_t err = ASN1X_OK; (void)err;");
    if extensible { let _ = writeln!(out, "    bool ext_bit = false; err = asn1x_read_bit(r, &ext_bit); if (err != ASN1X_OK) return err;"); }
    for f in fields.iter().filter(|f| f.optional || f.default.is_some()) {
        let fname = to_snake_case(&f.name);
        if f.optional {
            let _ = writeln!(out, "    err = asn1x_read_bit(r, &v->has_{fname}); if (err != ASN1X_OK) return err;");
        } else {
            let _ = writeln!(out, "    bool pres_{fname} = false; err = asn1x_read_bit(r, &pres_{fname}); if (err != ASN1X_OK) return err;");
        }
    }
    for f in fields {
        let fname = to_snake_case(&f.name);
        if f.optional {
            let _ = writeln!(out, "    if (v->has_{fname}) {{");
            emit_c_decode(out, "        ", &f.ty, &format!("&v->{fname}"));
            let _ = writeln!(out, "    }}");
        } else if let Some(def) = &f.default {
            let _ = writeln!(out, "    if (pres_{fname}) {{");
            emit_c_decode(out, "        ", &f.ty, &format!("&v->{fname}"));
            let _ = writeln!(out, "    }} else {{");
            emit_c_default_assign(out, "        ", &fname, &f.ty, def, &format!("&v->{fname}"), assignments);
            let _ = writeln!(out, "    }}");
        } else {
            emit_c_decode(out, "    ", &f.ty, &format!("&v->{fname}"));
        }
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
            TypeExpr::Sequence { fields, extensible, extensions } | TypeExpr::Set { fields, extensible, extensions } => {
                emit_c_seq(&mut out, &prefix, fields, *extensible, extensions, &module.assignments);
            }
            TypeExpr::Choice { alternatives, extensible, extensions } => {
                let ext_alts = flatten_choice_extensions(extensions);
                let all_alts: Vec<&Field> = alternatives.iter().chain(ext_alts.iter().copied()).collect();
                let tag_enum = format!("{prefix}_tag_t");
                let _ = writeln!(out, "typedef enum {{");
                for (idx, alt) in all_alts.iter().enumerate() {
                    let comma = if idx + 1 < all_alts.len() || *extensible { "," } else { "" };
                    let _ = writeln!(out, "    {prefix}_{} = {idx}{comma}", to_upper_snake(&alt.name));
                }
                if *extensible { let _ = writeln!(out, "    {prefix}_UNKNOWN_EXT = {}", all_alts.len()); }
                let _ = writeln!(out, "}} {tag_enum};\n\ntypedef struct {{\n    {tag_enum} tag;");
                if *extensible { let _ = writeln!(out, "    uint64_t ext_index;"); }
                if all_alts.iter().any(|a| !matches!(a.ty, TypeExpr::Null)) {
                    let _ = writeln!(out, "    union {{");
                    for alt in &all_alts { if !matches!(alt.ty, TypeExpr::Null) { let _ = writeln!(out, "        {} {};", c_field_type(&alt.ty), to_snake_case(&alt.name)); } }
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
                for (ext_idx, alt) in ext_alts.iter().enumerate() {
                    let _ = writeln!(out, "        case {prefix}_{}: {{", to_upper_snake(&alt.name));
                    let _ = writeln!(out, "            err = asn1x_write_bit(w, true); if (err != ASN1X_OK) return err;");
                    let _ = writeln!(out, "            err = asn1x_write_normally_small_nonneg(w, rule, {ext_idx}U); if (err != ASN1X_OK) return err;");
                    let _ = writeln!(out, "            uint8_t eb[512]; asn1x_bitwriter_t ew; asn1x_bw_init(&ew, eb, sizeof(eb));");
                    let _ = writeln!(out, "            asn1x_bitwriter_t *ow = w;");
                    if !matches!(alt.ty, TypeExpr::Null) {
                        let _ = writeln!(out, "            {{ asn1x_bitwriter_t *w = &ew;");
                        emit_c_encode(&mut out, "                ", &alt.ty, &format!("&v->u.{}", to_snake_case(&alt.name)));
                        let _ = writeln!(out, "            }}");
                    }
                    let _ = writeln!(out, "            size_t elen = 0U; err = asn1x_bw_finish(&ew, &elen); if (err != ASN1X_OK) return err;");
                    let _ = writeln!(out, "            return asn1x_write_open_type(ow, rule, eb, elen);\n        }}");
                }
                let _ = writeln!(out, "        default: return ASN1X_ERR_UNSUPPORTED_EXT;\n    }}\n}}\n\nstatic inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK;");
                if *extensible {
                    let _ = writeln!(out, "    bool is_ext = false; err = asn1x_read_bit(r, &is_ext); if (err != ASN1X_OK) return err;");
                    let _ = writeln!(out, "    if (is_ext) {{");
                    let _ = writeln!(out, "        uint64_t ext_idx = 0U; err = asn1x_read_normally_small_nonneg(r, rule, &ext_idx); if (err != ASN1X_OK) return err;");
                    if ext_alts.is_empty() {
                        let _ = writeln!(out, "        v->tag = {prefix}_UNKNOWN_EXT; v->ext_index = ext_idx; return asn1x_skip_open_type(r, rule);");
                    } else {
                        let _ = writeln!(out, "        switch (ext_idx) {{");
                        for (ext_idx, alt) in ext_alts.iter().enumerate() {
                            let _ = writeln!(out, "            case {ext_idx}U: {{");
                            let _ = writeln!(out, "                size_t olen = 0U; err = asn1x_read_length_determinant(r, rule, &olen); if (err != ASN1X_OK) return err;");
                            let _ = writeln!(out, "                uint8_t ob[512]; if (olen > sizeof(ob)) return ASN1X_ERR_BUF_TOO_SMALL;");
                            let _ = writeln!(out, "                err = asn1x_read_bytes_raw(r, ob, olen); if (err != ASN1X_OK) return err;");
                            if !matches!(alt.ty, TypeExpr::Null) {
                                let _ = writeln!(out, "                asn1x_bitreader_t er; asn1x_br_init(&er, ob, olen);");
                                let _ = writeln!(out, "                {{ asn1x_bitreader_t *r = &er;");
                                emit_c_decode(&mut out, "                    ", &alt.ty, &format!("&v->u.{}", to_snake_case(&alt.name)));
                                let _ = writeln!(out, "                }}");
                            }
                            let _ = writeln!(out, "                v->tag = {prefix}_{}; return ASN1X_OK;\n            }}", to_upper_snake(&alt.name));
                        }
                        let _ = writeln!(out, "            default: v->tag = {prefix}_UNKNOWN_EXT; v->ext_index = ext_idx; return asn1x_skip_open_type(r, rule);");
                        let _ = writeln!(out, "        }}");
                    }
                    let _ = writeln!(out, "    }}");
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
            TypeExpr::Ia5String { size, .. }
            | TypeExpr::VisibleString { size, .. }
            | TypeExpr::PrintableString { size, .. }
            | TypeExpr::NumericString { size, .. } => {
                let max = size.as_ref().map(|r| r.max).unwrap_or(128);
                let _ = writeln!(out, "typedef struct {{ uint8_t data[{max}]; size_t len; }} {ty_name};\n\nstatic inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK; (void)err;");
                emit_c_encode(&mut out, "    ", &assign.ty, "v");
                let _ = writeln!(out, "    return ASN1X_OK;\n}}\n\nstatic inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK; (void)err;");
                emit_c_decode(&mut out, "    ", &assign.ty, "v");
                let _ = writeln!(out, "    return ASN1X_OK;\n}}\n");
            }
            TypeExpr::Utf8String { size } => {
                let max = size.as_ref().map(|r| r.max * 4).unwrap_or(256);
                let _ = writeln!(out, "typedef struct {{ uint8_t data[{max}]; size_t len; }} {ty_name};\n\nstatic inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{ return asn1x_write_utf8_string(w, rule, v->data, v->len); }}\n\nstatic inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{ return asn1x_read_utf8_string(r, rule, v->data, sizeof(v->data), &v->len); }}\n");
            }
            TypeExpr::SequenceOf { size, element } | TypeExpr::SetOf { size, element } => {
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
