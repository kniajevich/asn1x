//! Zero-allocation strict ISO C99 COER (ITU-T X.696) header generator.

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

fn c_alpha_bytes(alpha: &[u8]) -> String {
    alpha.iter().map(|b| format!("0x{b:02X}U")).collect::<Vec<_>>().join(", ")
}

fn emit_c_oer_default_check(out: &mut String, indent: &str, fname: &str, ty: &TypeExpr, def: &DefaultValue, ptr: &str, assignments: &[Assignment]) {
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
            TypeExpr::Enumerated { items, .. } | TypeExpr::Integer { named: items, .. } => {
                let v = resolve_named_value(items, ident).unwrap_or(0);
                let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == (int64_t)({v}));");
            }
            TypeExpr::Reference(rname) => match find_assignment(assignments, rname).map(|a| &a.ty) {
                Some(TypeExpr::Enumerated { .. }) => {
                    let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == {}_{});", format!("{}_OER", to_pascal_case(rname)), to_upper_snake(ident));
                }
                Some(TypeExpr::Integer { named, .. }) => {
                    let v = resolve_named_value(named, ident).unwrap_or(0);
                    let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == (int64_t)({v}));");
                }
                _ => {
                    let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == {}_{});", format!("{}_OER", to_pascal_case(rname)), to_upper_snake(ident));
                }
            },
            _ => {
                let _ = writeln!(out, "{indent}bool is_def_{fname} = false;");
            }
        },
    }
}

fn emit_c_oer_default_assign(out: &mut String, indent: &str, fname: &str, ty: &TypeExpr, def: &DefaultValue, ptr: &str, assignments: &[Assignment]) {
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
                let _ = writeln!(out, "{indent}if (sizeof(({ptr})->data) < {}U) return ASN1X_OER_ERR_BUF_TOO_SMALL;", bytes.len());
                let _ = writeln!(out, "{indent}for (size_t di = 0U; di < {}U; di++) {{ ({ptr})->data[di] = def_{fname}[di]; }} ({ptr})->len = {}U;", bytes.len(), bytes.len());
            }
        }
        DefaultValue::Ident(ident) => match ty {
            TypeExpr::Enumerated { items, .. } | TypeExpr::Integer { named: items, .. } => {
                let v = resolve_named_value(items, ident).unwrap_or(0);
                let _ = writeln!(out, "{indent}*({ptr}) = (int64_t)({v});");
            }
            TypeExpr::Reference(rname) => match find_assignment(assignments, rname).map(|a| &a.ty) {
                Some(TypeExpr::Enumerated { .. }) => {
                    let _ = writeln!(out, "{indent}*({ptr}) = {}_{};", format!("{}_OER", to_pascal_case(rname)), to_upper_snake(ident));
                }
                Some(TypeExpr::Integer { named, .. }) => {
                    let v = resolve_named_value(named, ident).unwrap_or(0);
                    let _ = writeln!(out, "{indent}*({ptr}) = (int64_t)({v});");
                }
                _ => {
                    let _ = writeln!(out, "{indent}*({ptr}) = {}_{};", format!("{}_OER", to_pascal_case(rname)), to_upper_snake(ident));
                }
            },
            _ => {}
        },
    }
}

fn emit_c_oer_visible_check(out: &mut String, indent: &str, ptr: &str, err_code: &str) {
    let _ = writeln!(out, "{indent}for (size_t ci = 0U; ci < ({ptr})->len; ci++) {{ uint8_t ch = ({ptr})->data[ci]; if (ch < 0x20U || ch > 0x7EU) return {err_code}; }}");
}

fn emit_c_oer_printable_check(out: &mut String, indent: &str, ptr: &str, err_code: &str) {
    let _ = writeln!(out, "{indent}for (size_t ci = 0U; ci < ({ptr})->len; ci++) {{ uint8_t ch = ({ptr})->data[ci]; bool ok = (ch >= 0x41U && ch <= 0x5AU) || (ch >= 0x61U && ch <= 0x7AU) || (ch >= 0x30U && ch <= 0x39U) || ch == 0x20U || ch == 0x27U || ch == 0x28U || ch == 0x29U || ch == 0x2BU || ch == 0x2CU || ch == 0x2DU || ch == 0x2EU || ch == 0x2FU || ch == 0x3AU || ch == 0x3DU || ch == 0x3FU; if (!ok) return {err_code}; }}");
}

fn emit_c_oer_numeric_check(out: &mut String, indent: &str, ptr: &str, err_code: &str) {
    let _ = writeln!(out, "{indent}for (size_t ci = 0U; ci < ({ptr})->len; ci++) {{ uint8_t ch = ({ptr})->data[ci]; if (ch != 0x20U && (ch < 0x30U || ch > 0x39U)) return {err_code}; }}");
}

fn emit_c_oer_from_check(out: &mut String, indent: &str, ptr: &str, from: &Option<Vec<u8>>, err_code: &str) {
    if let Some(alpha) = from {
        let _ = writeln!(out, "{indent}{{ static const uint8_t pa[{}] = {{ {} }}; for (size_t ci = 0U; ci < ({ptr})->len; ci++) {{ uint8_t ch = ({ptr})->data[ci]; bool found = false; for (size_t ai = 0U; ai < {}U; ai++) {{ if (pa[ai] == ch) {{ found = true; break; }} }} if (!found) return {err_code}; }} }}", alpha.len(), c_alpha_bytes(alpha), alpha.len());
    }
}

fn c_field_type(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Boolean => "bool".to_owned(),
        TypeExpr::Null => "uint8_t".to_owned(),
        TypeExpr::Integer { .. } | TypeExpr::Enumerated { .. } => "int64_t".to_owned(),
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

fn emit_c_oer_encode(out: &mut String, indent: &str, ty: &TypeExpr, ptr: &str) {
    match ty {
        TypeExpr::Boolean => { let _ = writeln!(out, "{indent}err = asn1x_oer_write_bool(w, *({ptr})); if (err != ASN1X_OER_OK) return err;"); }
        TypeExpr::Null => { let _ = writeln!(out, "{indent}(void)({ptr});"); }
        TypeExpr::Integer { range: Some(r), .. } => { let _ = writeln!(out, "{indent}err = asn1x_oer_write_constrained_i64(w, *({ptr}), (int64_t){}, (int64_t){}, {}); if (err != ASN1X_OER_OK) return err;", r.min, r.max, r.extensible); }
        TypeExpr::Integer { range: None, .. } => { let _ = writeln!(out, "{indent}err = asn1x_oer_write_var_signed_i64(w, *({ptr})); if (err != ASN1X_OER_OK) return err;"); }
        TypeExpr::OctetString { size } => {
            let (is_f, fl) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
            let _ = writeln!(out, "{indent}err = asn1x_oer_write_octet_string(w, ({ptr})->data, ({ptr})->len, {is_f}, {fl}U); if (err != ASN1X_OER_OK) return err;");
        }
        TypeExpr::Ia5String { size, from } => {
            emit_c_oer_from_check(out, indent, ptr, from, "ASN1X_OER_ERR_OUT_OF_RANGE");
            let (is_f, fl) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
            let _ = writeln!(out, "{indent}err = asn1x_oer_write_octet_string(w, ({ptr})->data, ({ptr})->len, {is_f}, {fl}U); if (err != ASN1X_OER_OK) return err;");
        }
        TypeExpr::VisibleString { size, from } => {
            emit_c_oer_visible_check(out, indent, ptr, "ASN1X_OER_ERR_OUT_OF_RANGE");
            emit_c_oer_from_check(out, indent, ptr, from, "ASN1X_OER_ERR_OUT_OF_RANGE");
            let (is_f, fl) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
            let _ = writeln!(out, "{indent}err = asn1x_oer_write_octet_string(w, ({ptr})->data, ({ptr})->len, {is_f}, {fl}U); if (err != ASN1X_OER_OK) return err;");
        }
        TypeExpr::PrintableString { size, from } => {
            emit_c_oer_printable_check(out, indent, ptr, "ASN1X_OER_ERR_OUT_OF_RANGE");
            emit_c_oer_from_check(out, indent, ptr, from, "ASN1X_OER_ERR_OUT_OF_RANGE");
            let (is_f, fl) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
            let _ = writeln!(out, "{indent}err = asn1x_oer_write_octet_string(w, ({ptr})->data, ({ptr})->len, {is_f}, {fl}U); if (err != ASN1X_OER_OK) return err;");
        }
        TypeExpr::NumericString { size, from } => {
            emit_c_oer_numeric_check(out, indent, ptr, "ASN1X_OER_ERR_OUT_OF_RANGE");
            emit_c_oer_from_check(out, indent, ptr, from, "ASN1X_OER_ERR_OUT_OF_RANGE");
            let (is_f, fl) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
            let _ = writeln!(out, "{indent}err = asn1x_oer_write_octet_string(w, ({ptr})->data, ({ptr})->len, {is_f}, {fl}U); if (err != ASN1X_OER_OK) return err;");
        }
        TypeExpr::Utf8String { .. } => { let _ = writeln!(out, "{indent}err = asn1x_oer_write_octet_string(w, ({ptr})->data, ({ptr})->len, false, 0U); if (err != ASN1X_OER_OK) return err;"); }
        TypeExpr::BitString { size, .. } => {
            let (is_f, fb) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
            let _ = writeln!(out, "{indent}err = asn1x_oer_write_bit_string(w, ({ptr})->data, ({ptr})->bit_len, {is_f}, {fb}U); if (err != ASN1X_OER_OK) return err;");
        }
        TypeExpr::SequenceOf { element, .. } | TypeExpr::SetOf { element, .. } => {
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
        TypeExpr::Integer { range: Some(r), .. } => { let _ = writeln!(out, "{indent}err = asn1x_oer_read_constrained_i64(r, (int64_t){}, (int64_t){}, {}, {ptr}); if (err != ASN1X_OER_OK) return err;", r.min, r.max, r.extensible); }
        TypeExpr::Integer { range: None, .. } => { let _ = writeln!(out, "{indent}err = asn1x_oer_read_var_signed_i64(r, {ptr}); if (err != ASN1X_OER_OK) return err;"); }
        TypeExpr::OctetString { size } => {
            let (is_f, fl) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
            let _ = writeln!(out, "{indent}err = asn1x_oer_read_octet_string(r, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len, {is_f}, {fl}U); if (err != ASN1X_OER_OK) return err;");
        }
        TypeExpr::Ia5String { size, from } => {
            let (is_f, fl) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
            let _ = writeln!(out, "{indent}err = asn1x_oer_read_octet_string(r, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len, {is_f}, {fl}U); if (err != ASN1X_OER_OK) return err;");
            emit_c_oer_from_check(out, indent, ptr, from, "ASN1X_OER_ERR_NON_CANONICAL");
        }
        TypeExpr::VisibleString { size, from } => {
            let (is_f, fl) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
            let _ = writeln!(out, "{indent}err = asn1x_oer_read_octet_string(r, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len, {is_f}, {fl}U); if (err != ASN1X_OER_OK) return err;");
            emit_c_oer_visible_check(out, indent, ptr, "ASN1X_OER_ERR_NON_CANONICAL");
            emit_c_oer_from_check(out, indent, ptr, from, "ASN1X_OER_ERR_NON_CANONICAL");
        }
        TypeExpr::PrintableString { size, from } => {
            let (is_f, fl) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
            let _ = writeln!(out, "{indent}err = asn1x_oer_read_octet_string(r, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len, {is_f}, {fl}U); if (err != ASN1X_OER_OK) return err;");
            emit_c_oer_printable_check(out, indent, ptr, "ASN1X_OER_ERR_NON_CANONICAL");
            emit_c_oer_from_check(out, indent, ptr, from, "ASN1X_OER_ERR_NON_CANONICAL");
        }
        TypeExpr::NumericString { size, from } => {
            let (is_f, fl) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
            let _ = writeln!(out, "{indent}err = asn1x_oer_read_octet_string(r, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len, {is_f}, {fl}U); if (err != ASN1X_OER_OK) return err;");
            emit_c_oer_numeric_check(out, indent, ptr, "ASN1X_OER_ERR_NON_CANONICAL");
            emit_c_oer_from_check(out, indent, ptr, from, "ASN1X_OER_ERR_NON_CANONICAL");
        }
        TypeExpr::Utf8String { .. } => { let _ = writeln!(out, "{indent}err = asn1x_oer_read_octet_string(r, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len, false, 0U); if (err != ASN1X_OER_OK) return err;"); }
        TypeExpr::BitString { size, .. } => {
            let (is_f, fb) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
            let _ = writeln!(out, "{indent}err = asn1x_oer_read_bit_string(r, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->bit_len, {is_f}, {fb}U); if (err != ASN1X_OER_OK) return err;");
        }
        TypeExpr::SequenceOf { element, .. } | TypeExpr::SetOf { element, .. } => {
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

fn emit_c_oer_seq(out: &mut String, prefix: &str, fields: &[Field], extensible: bool, extensions: &[ExtItem], assignments: &[Assignment]) {
    for (i, ext) in extensions.iter().enumerate() {
        if let ExtItem::Group(gfields) = ext {
            emit_c_oer_seq(out, &format!("{prefix}_ext{i}"), gfields, false, &[], assignments);
        }
    }
    let ty_name = format!("{prefix}_oer_t");
    let opt_fields: Vec<_> = fields.iter().filter(|f| f.optional || f.default.is_some()).collect();
    let total_bits = usize::from(extensible) + opt_fields.len();
    let pre_bytes = (total_bits + 7) / 8;
    let _ = writeln!(out, "typedef struct {{");
    for f in fields {
        let fname = to_snake_case(&f.name);
        if f.optional { let _ = writeln!(out, "    bool has_{fname};"); }
        let _ = writeln!(out, "    {} {fname};", c_field_type(&f.ty));
    }
    for (i, ext) in extensions.iter().enumerate() {
        match ext {
            ExtItem::Single(f) => { let fname = to_snake_case(&f.name); let _ = writeln!(out, "    bool has_{fname};\n    {} {fname};", c_field_type(&f.ty)); }
            ExtItem::Group(_) => { let _ = writeln!(out, "    bool has_ext_{i};\n    {prefix}_ext{i}_oer_t ext_{i};"); }
        }
    }
    let _ = writeln!(out, "}} {ty_name};\n");

    let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_encode(const {ty_name} *v, asn1x_oer_writer_t *w) {{\n    asn1x_oer_err_t err = ASN1X_OER_OK; (void)err;");
    if extensible && !extensions.is_empty() {
        let checks: Vec<String> = extensions.iter().enumerate().map(|(i, e)| match e {
            ExtItem::Single(f) => format!("v->has_{}", to_snake_case(&f.name)),
            ExtItem::Group(_) => format!("v->has_ext_{i}"),
        }).collect();
        let _ = writeln!(out, "    bool has_ext = {};", checks.join(" || "));
    }
    for f in fields.iter().filter(|f| !f.optional && f.default.is_some()) {
        let fname = to_snake_case(&f.name);
        let def = f.default.as_ref().unwrap();
        emit_c_oer_default_check(out, "    ", &fname, &f.ty, def, &format!("&v->{fname}"), assignments);
    }
    if pre_bytes > 0 {
        let _ = writeln!(out, "    uint8_t pre[{pre_bytes}] = {{0}};");
        if extensible && !extensions.is_empty() { let _ = writeln!(out, "    if (has_ext) pre[0] |= 0x80U;"); }
        let mut bi = usize::from(extensible);
        for f in &opt_fields {
            let fname = to_snake_case(&f.name);
            let cond = if f.optional { format!("v->has_{fname}") } else { format!("!is_def_{fname}") };
            let _ = writeln!(out, "    if ({cond}) pre[{}] |= (uint8_t)(1U << {}U);", bi / 8, 7 - (bi % 8));
            bi += 1;
        }
        let _ = writeln!(out, "    err = asn1x_oer_write_bytes(w, pre, {pre_bytes}U); if (err != ASN1X_OER_OK) return err;");
    }
    for f in fields {
        let fname = to_snake_case(&f.name);
        if f.optional {
            let _ = writeln!(out, "    if (v->has_{fname}) {{");
            emit_c_oer_encode(out, "        ", &f.ty, &format!("&v->{fname}"));
            let _ = writeln!(out, "    }}");
        } else if f.default.is_some() {
            let _ = writeln!(out, "    if (!is_def_{fname}) {{");
            emit_c_oer_encode(out, "        ", &f.ty, &format!("&v->{fname}"));
            let _ = writeln!(out, "    }}");
        } else { emit_c_oer_encode(out, "    ", &f.ty, &format!("&v->{fname}")); }
    }
    if extensible && !extensions.is_empty() {
        let ext_cnt = extensions.len();
        let bm_bytes = (ext_cnt + 7) / 8;
        let unused = (8 - (ext_cnt % 8)) % 8;
        let _ = writeln!(out, "    if (has_ext) {{\n        uint8_t ebm[{bm_bytes}] = {{0}};");
        for (i, e) in extensions.iter().enumerate() {
            let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
            let _ = writeln!(out, "        if (v->has_{fnm}) ebm[{}] |= (uint8_t)(1U << {}U);", i / 8, 7 - (i % 8));
        }
        let _ = writeln!(out, "        err = asn1x_oer_write_length(w, {}U); if (err != ASN1X_OER_OK) return err;", 1 + bm_bytes);
        let _ = writeln!(out, "        err = asn1x_oer_write_u8(w, {unused}U); if (err != ASN1X_OER_OK) return err;");
        let _ = writeln!(out, "        err = asn1x_oer_write_bytes(w, ebm, {bm_bytes}U); if (err != ASN1X_OER_OK) return err;");
        for (i, e) in extensions.iter().enumerate() {
            let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
            let _ = writeln!(out, "        if (v->has_{fnm}) {{\n            uint8_t eb[512]; asn1x_oer_writer_t ew; asn1x_ow_init(&ew, eb, sizeof(eb));\n            asn1x_oer_writer_t *ow = w;\n            {{ asn1x_oer_writer_t *w = &ew;");
            match e {
                ExtItem::Single(f) => emit_c_oer_encode(out, "                ", &f.ty, &format!("&v->{fnm}")),
                ExtItem::Group(_) => { let _ = writeln!(out, "                err = {prefix}_ext{i}_oer_encode(&v->ext_{i}, w); if (err != ASN1X_OER_OK) return err;"); }
            }
            let _ = writeln!(out, "            }}\n            err = asn1x_oer_write_length(ow, ew.pos); if (err != ASN1X_OER_OK) return err;\n            err = asn1x_oer_write_bytes(ow, eb, ew.pos); if (err != ASN1X_OER_OK) return err;\n        }}");
        }
        let _ = writeln!(out, "    }}");
    }
    let _ = writeln!(out, "    return ASN1X_OER_OK;\n}}\n");

    let _ = writeln!(out, "static inline asn1x_oer_err_t {prefix}_oer_decode({ty_name} *v, asn1x_oer_reader_t *r) {{\n    asn1x_oer_err_t err = ASN1X_OER_OK; (void)err;");
    if pre_bytes > 0 {
        let _ = writeln!(out, "    uint8_t pre[{pre_bytes}] = {{0}}; err = asn1x_oer_read_bytes(r, pre, {pre_bytes}U); if (err != ASN1X_OER_OK) return err;");
        if extensible { let _ = writeln!(out, "    bool ext_bit = (pre[0] & 0x80U) != 0U;"); }
        let mut bi = usize::from(extensible);
        for f in &opt_fields {
            let fname = to_snake_case(&f.name);
            if f.optional {
                let _ = writeln!(out, "    v->has_{fname} = (pre[{}] & (uint8_t)(1U << {}U)) != 0U;", bi / 8, 7 - (bi % 8));
            } else {
                let _ = writeln!(out, "    bool pres_{fname} = (pre[{}] & (uint8_t)(1U << {}U)) != 0U;", bi / 8, 7 - (bi % 8));
            }
            bi += 1;
        }
    }
    for f in fields {
        let fname = to_snake_case(&f.name);
        if f.optional {
            let _ = writeln!(out, "    if (v->has_{fname}) {{");
            emit_c_oer_decode(out, "        ", &f.ty, &format!("&v->{fname}"));
            let _ = writeln!(out, "    }}");
        } else if let Some(def) = &f.default {
            let _ = writeln!(out, "    if (pres_{fname}) {{");
            emit_c_oer_decode(out, "        ", &f.ty, &format!("&v->{fname}"));
            let _ = writeln!(out, "    }} else {{");
            emit_c_oer_default_assign(out, "        ", &fname, &f.ty, def, &format!("&v->{fname}"), assignments);
            let _ = writeln!(out, "    }}");
        } else { emit_c_oer_decode(out, "    ", &f.ty, &format!("&v->{fname}")); }
    }
    for (i, e) in extensions.iter().enumerate() {
        let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
        let _ = writeln!(out, "    v->has_{fnm} = false;");
    }
    if extensible {
        let _ = writeln!(out, "    if (ext_bit) {{");
        let _ = writeln!(out, "        size_t blen = 0U; err = asn1x_oer_read_length(r, &blen); if (err != ASN1X_OER_OK) return err;");
        let _ = writeln!(out, "        if (blen == 0U || blen > 17U) return ASN1X_OER_ERR_NON_CANONICAL;");
        let _ = writeln!(out, "        uint8_t unused = 0U; err = asn1x_oer_read_u8(r, &unused); if (err != ASN1X_OER_OK) return err;");
        let _ = writeln!(out, "        if (unused > 7U) return ASN1X_OER_ERR_NON_CANONICAL;");
        let _ = writeln!(out, "        size_t nb = blen - 1U; uint8_t bm[16] = {{0}}; err = asn1x_oer_read_bytes(r, bm, nb); if (err != ASN1X_OER_OK) return err;");
        let _ = writeln!(out, "        size_t cnt = (nb * 8U) - (size_t)unused;");
        let _ = writeln!(out, "        for (size_t i = 0U; i < cnt; i++) {{");
        let _ = writeln!(out, "            if (((bm[i / 8U] >> (7U - (uint32_t)(i % 8U))) & 1U) == 0U) continue;");
        let _ = writeln!(out, "            size_t olen = 0U; err = asn1x_oer_read_length(r, &olen); if (err != ASN1X_OER_OK) return err;");
        let _ = writeln!(out, "            if (olen > r->len - r->pos) return ASN1X_OER_ERR_EOF;");
        if extensions.is_empty() {
            let _ = writeln!(out, "            r->pos += olen;");
        } else {
            let _ = writeln!(out, "            switch (i) {{");
            for (i, e) in extensions.iter().enumerate() {
                let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
                let _ = writeln!(out, "                case {i}U: {{ uint8_t ob[512]; if (olen > sizeof(ob)) return ASN1X_OER_ERR_BUF_TOO_SMALL; err = asn1x_oer_read_bytes(r, ob, olen); if (err != ASN1X_OER_OK) return err; asn1x_oer_reader_t er; asn1x_or_init(&er, ob, olen); {{ asn1x_oer_reader_t *r = &er;");
                match e {
                    ExtItem::Single(f) => emit_c_oer_decode(out, "                    ", &f.ty, &format!("&v->{fnm}")),
                    ExtItem::Group(_) => { let _ = writeln!(out, "                    err = {prefix}_ext{i}_oer_decode(&v->ext_{i}, r); if (err != ASN1X_OER_OK) return err;"); }
                }
                let _ = writeln!(out, "                }} v->has_{fnm} = true; break; }}");
            }
            let _ = writeln!(out, "                default: r->pos += olen; break;\n            }}");
        }
        let _ = writeln!(out, "        }}\n    }}");
    }
    let _ = writeln!(out, "    return ASN1X_OER_OK;\n}}\n");
}

pub fn generate_c99_oer_header(module: &Module) -> String {
    let mut out = String::new();
    let guard = format!("ASN1X_{}_OER_H", to_upper_snake(&module.name));
    let _ = writeln!(out, "/* Generated by asn1x COER (zero-alloc ISO C99) from module `{}`. */\n#ifndef {guard}\n#define {guard}\n\n#include \"asn1x_oer.h\"\n", module.name);
    for assign in &module.assignments {
        let prefix = to_pascal_case(&assign.name);
        let ty_name = c_type_name(&assign.name);
        match &assign.ty {
            TypeExpr::Sequence { fields, extensible, extensions } | TypeExpr::Set { fields, extensible, extensions } => {
                emit_c_oer_seq(&mut out, &prefix, fields, *extensible, extensions, &module.assignments);
            }
            TypeExpr::Choice { alternatives, extensible, extensions } => {
                let ext_alts = flatten_choice_extensions(extensions);
                let all_alts: Vec<&Field> = alternatives.iter().chain(ext_alts.iter().copied()).collect();
                let tag_enum = format!("{prefix}_oer_tag_t");
                let _ = writeln!(out, "typedef enum {{");
                for (idx, alt) in all_alts.iter().enumerate() {
                    let comma = if idx + 1 < all_alts.len() || *extensible { "," } else { "" };
                    let _ = writeln!(out, "    {prefix}_OER_{} = {idx}{comma}", to_upper_snake(&alt.name));
                }
                if *extensible { let _ = writeln!(out, "    {prefix}_OER_UNKNOWN_EXT = {}", all_alts.len()); }
                let _ = writeln!(out, "}} {tag_enum};\n\ntypedef struct {{\n    {tag_enum} tag;");
                if *extensible { let _ = writeln!(out, "    uint32_t ext_tag;"); }
                if all_alts.iter().any(|a| !matches!(a.ty, TypeExpr::Null)) {
                    let _ = writeln!(out, "    union {{");
                    for alt in &all_alts { if !matches!(alt.ty, TypeExpr::Null) { let _ = writeln!(out, "        {} {};", c_field_type(&alt.ty), to_snake_case(&alt.name)); } }
                    let _ = writeln!(out, "    }} u;");
                }
                let _ = writeln!(out, "}} {ty_name};\n\nstatic inline asn1x_oer_err_t {prefix}_oer_encode(const {ty_name} *v, asn1x_oer_writer_t *w) {{\n    asn1x_oer_err_t err = ASN1X_OER_OK;\n    switch (v->tag) {{");
                for (idx, alt) in alternatives.iter().enumerate() {
                    let _ = writeln!(out, "        case {prefix}_OER_{}:\n            err = asn1x_oer_write_choice_ctx_tag(w, {idx}U); if (err != ASN1X_OER_OK) return err;", to_upper_snake(&alt.name));
                    if !matches!(alt.ty, TypeExpr::Null) { emit_c_oer_encode(&mut out, "            ", &alt.ty, &format!("&v->u.{}", to_snake_case(&alt.name))); }
                    let _ = writeln!(out, "            return ASN1X_OER_OK;");
                }
                for (ext_idx, alt) in ext_alts.iter().enumerate() {
                    let tag = alternatives.len() + ext_idx;
                    let _ = writeln!(out, "        case {prefix}_OER_{}: {{\n            err = asn1x_oer_write_choice_ctx_tag(w, {tag}U); if (err != ASN1X_OER_OK) return err;", to_upper_snake(&alt.name));
                    if matches!(alt.ty, TypeExpr::Null) {
                        let _ = writeln!(out, "            return asn1x_oer_write_length(w, 0U);");
                    } else {
                        let _ = writeln!(out, "            uint8_t eb[512]; asn1x_oer_writer_t ew; asn1x_ow_init(&ew, eb, sizeof(eb));\n            asn1x_oer_writer_t *ow = w;\n            {{ asn1x_oer_writer_t *w = &ew;");
                        emit_c_oer_encode(&mut out, "                ", &alt.ty, &format!("&v->u.{}", to_snake_case(&alt.name)));
                        let _ = writeln!(out, "            }}\n            err = asn1x_oer_write_length(ow, ew.pos); if (err != ASN1X_OER_OK) return err;\n            return asn1x_oer_write_bytes(ow, eb, ew.pos);");
                    }
                    let _ = writeln!(out, "        }}");
                }
                let _ = writeln!(out, "        default: return ASN1X_OER_ERR_INVALID_TAG;\n    }}\n}}\n\nstatic inline asn1x_oer_err_t {prefix}_oer_decode({ty_name} *v, asn1x_oer_reader_t *r) {{\n    uint32_t tag = 0U; asn1x_oer_err_t err = asn1x_oer_read_choice_ctx_tag(r, &tag); if (err != ASN1X_OER_OK) return err;\n    switch (tag) {{");
                for (idx, alt) in alternatives.iter().enumerate() {
                    let _ = writeln!(out, "        case {idx}U: v->tag = {prefix}_OER_{};", to_upper_snake(&alt.name));
                    if !matches!(alt.ty, TypeExpr::Null) { emit_c_oer_decode(&mut out, "            ", &alt.ty, &format!("&v->u.{}", to_snake_case(&alt.name))); }
                    let _ = writeln!(out, "            return ASN1X_OER_OK;");
                }
                for (ext_idx, alt) in ext_alts.iter().enumerate() {
                    let tag = alternatives.len() + ext_idx;
                    let _ = writeln!(out, "        case {tag}U: {{\n            size_t olen = 0U; err = asn1x_oer_read_length(r, &olen); if (err != ASN1X_OER_OK) return err;");
                    if matches!(alt.ty, TypeExpr::Null) {
                        let _ = writeln!(out, "            if (olen > r->len - r->pos) return ASN1X_OER_ERR_EOF;\n            r->pos += olen;\n            v->tag = {prefix}_OER_{};\n            return ASN1X_OER_OK;\n        }}", to_upper_snake(&alt.name));
                    } else {
                        let _ = writeln!(out, "            uint8_t ob[512]; if (olen > sizeof(ob)) return ASN1X_OER_ERR_BUF_TOO_SMALL;\n            err = asn1x_oer_read_bytes(r, ob, olen); if (err != ASN1X_OER_OK) return err;\n            asn1x_oer_reader_t er; asn1x_or_init(&er, ob, olen);\n            {{ asn1x_oer_reader_t *r = &er;");
                        emit_c_oer_decode(&mut out, "                ", &alt.ty, &format!("&v->u.{}", to_snake_case(&alt.name)));
                        let _ = writeln!(out, "            }}\n            v->tag = {prefix}_OER_{};\n            return ASN1X_OER_OK;\n        }}", to_upper_snake(&alt.name));
                    }
                }
                if *extensible {
                    let _ = writeln!(out, "        default: {{ size_t olen = 0U; err = asn1x_oer_read_length(r, &olen); if (err != ASN1X_OER_OK) return err; if (olen > r->len - r->pos) return ASN1X_OER_ERR_EOF; r->pos += olen; v->tag = {prefix}_OER_UNKNOWN_EXT; v->ext_tag = tag; return ASN1X_OER_OK; }}\n    }}\n}}\n");
                } else {
                    let _ = writeln!(out, "        default: return ASN1X_OER_ERR_INVALID_TAG;\n    }}\n}}\n");
                }
            }
            TypeExpr::Enumerated { items, extensible } => {
                let vals = resolve_enum_values(items);
                let _ = writeln!(out, "typedef enum {{");
                for (idx, (name, val)) in vals.iter().enumerate() {
                    let comma = if idx + 1 < vals.len() { "," } else { "" };
                    let _ = writeln!(out, "    {prefix}_OER_{} = {val}{comma}", to_upper_snake(name));
                }
                let _ = writeln!(out, "}} {prefix}_oer_val_t;\n\ntypedef int64_t {ty_name};\n\nstatic inline asn1x_oer_err_t {prefix}_oer_encode(const {ty_name} *v, asn1x_oer_writer_t *w) {{ return asn1x_oer_write_enum(w, *v); }}\n\nstatic inline asn1x_oer_err_t {prefix}_oer_decode({ty_name} *v, asn1x_oer_reader_t *r) {{\n    asn1x_oer_err_t err = asn1x_oer_read_enum(r, v); if (err != ASN1X_OER_OK) return err;");
                if !*extensible { let checks: Vec<String> = vals.iter().map(|(_, val)| format!("*v == {val}")).collect(); let _ = writeln!(out, "    if (!({})) return ASN1X_OER_ERR_OUT_OF_RANGE;", checks.join(" || ")); }
                let _ = writeln!(out, "    return ASN1X_OER_OK;\n}}\n");
            }
            TypeExpr::OctetString { size } => {
                let max = size.as_ref().map(|r| r.max).unwrap_or(256);
                let (is_f, fl) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
                let _ = writeln!(out, "typedef struct {{ uint8_t data[{max}]; size_t len; }} {ty_name};\n\nstatic inline asn1x_oer_err_t {prefix}_oer_encode(const {ty_name} *v, asn1x_oer_writer_t *w) {{ return asn1x_oer_write_octet_string(w, v->data, v->len, {is_f}, {fl}U); }}\n\nstatic inline asn1x_oer_err_t {prefix}_oer_decode({ty_name} *v, asn1x_oer_reader_t *r) {{ return asn1x_oer_read_octet_string(r, v->data, sizeof(v->data), &v->len, {is_f}, {fl}U); }}\n");
            }
            TypeExpr::Ia5String { size, .. }
            | TypeExpr::VisibleString { size, .. }
            | TypeExpr::PrintableString { size, .. }
            | TypeExpr::NumericString { size, .. } => {
                let max = size.as_ref().map(|r| r.max).unwrap_or(128);
                let _ = writeln!(out, "typedef struct {{ uint8_t data[{max}]; size_t len; }} {ty_name};\n\nstatic inline asn1x_oer_err_t {prefix}_oer_encode(const {ty_name} *v, asn1x_oer_writer_t *w) {{\n    asn1x_oer_err_t err = ASN1X_OER_OK; (void)err;");
                emit_c_oer_encode(&mut out, "    ", &assign.ty, "v");
                let _ = writeln!(out, "    return ASN1X_OER_OK;\n}}\n\nstatic inline asn1x_oer_err_t {prefix}_oer_decode({ty_name} *v, asn1x_oer_reader_t *r) {{\n    asn1x_oer_err_t err = ASN1X_OER_OK; (void)err;");
                emit_c_oer_decode(&mut out, "    ", &assign.ty, "v");
                let _ = writeln!(out, "    return ASN1X_OER_OK;\n}}\n");
            }
            TypeExpr::Utf8String { size } => {
                let max = size.as_ref().map(|r| r.max * 4).unwrap_or(256);
                let _ = writeln!(out, "typedef struct {{ uint8_t data[{max}]; size_t len; }} {ty_name};\n\nstatic inline asn1x_oer_err_t {prefix}_oer_encode(const {ty_name} *v, asn1x_oer_writer_t *w) {{ return asn1x_oer_write_octet_string(w, v->data, v->len, false, 0U); }}\n\nstatic inline asn1x_oer_err_t {prefix}_oer_decode({ty_name} *v, asn1x_oer_reader_t *r) {{ return asn1x_oer_read_octet_string(r, v->data, sizeof(v->data), &v->len, false, 0U); }}\n");
            }
            TypeExpr::BitString { size, .. } => {
                let max_b = size.as_ref().map(|r| ((r.max + 7) / 8).max(1)).unwrap_or(32);
                let (is_f, fb) = match fixed_size(size) { Some(n) => ("true", n), None => ("false", 0) };
                let _ = writeln!(out, "typedef struct {{ uint8_t data[{max_b}]; size_t bit_len; }} {ty_name};\n\nstatic inline asn1x_oer_err_t {prefix}_oer_encode(const {ty_name} *v, asn1x_oer_writer_t *w) {{ return asn1x_oer_write_bit_string(w, v->data, v->bit_len, {is_f}, {fb}U); }}\n\nstatic inline asn1x_oer_err_t {prefix}_oer_decode({ty_name} *v, asn1x_oer_reader_t *r) {{ return asn1x_oer_read_bit_string(r, v->data, sizeof(v->data), &v->bit_len, {is_f}, {fb}U); }}\n");
            }
            TypeExpr::SequenceOf { size, element } | TypeExpr::SetOf { size, element } => {
                let max = size.as_ref().map(|r| r.max).unwrap_or(64);
                let _ = writeln!(out, "typedef struct {{ {} items[{max}]; size_t len; }} {ty_name};\n\nstatic inline asn1x_oer_err_t {prefix}_oer_encode(const {ty_name} *v, asn1x_oer_writer_t *w) {{\n    asn1x_oer_err_t err = asn1x_oer_write_seq_of_len(w, v->len); if (err != ASN1X_OER_OK) return err;\n    for (size_t i = 0U; i < v->len; i++) {{", c_field_type(element));
                emit_c_oer_encode(&mut out, "        ", element, "&v->items[i]");
                let _ = writeln!(out, "    }}\n    return ASN1X_OER_OK;\n}}\n\nstatic inline asn1x_oer_err_t {prefix}_oer_decode({ty_name} *v, asn1x_oer_reader_t *r) {{\n    asn1x_oer_err_t err = asn1x_oer_read_seq_of_len(r, &v->len); if (err != ASN1X_OER_OK) return err;\n    if (v->len > (sizeof(v->items) / sizeof(v->items[0]))) return ASN1X_OER_ERR_BUF_TOO_SMALL;\n    for (size_t i = 0U; i < v->len; i++) {{");
                emit_c_oer_decode(&mut out, "        ", element, "&v->items[i]");
                let _ = writeln!(out, "    }}\n    return ASN1X_OER_OK;\n}}\n");
            }
            other => {
                let _ = writeln!(out, "typedef {} {ty_name};\n\nstatic inline asn1x_oer_err_t {prefix}_oer_encode(const {ty_name} *v, asn1x_oer_writer_t *w) {{\n    asn1x_oer_err_t err = ASN1X_OER_OK;", c_field_type(other));
                emit_c_oer_encode(&mut out, "    ", other, "v");
                let _ = writeln!(out, "    (void)err; return ASN1X_OER_OK;\n}}\n\nstatic inline asn1x_oer_err_t {prefix}_oer_decode({ty_name} *v, asn1x_oer_reader_t *r) {{\n    asn1x_oer_err_t err = ASN1X_OER_OK;");
                emit_c_oer_decode(&mut out, "    ", other, "v");
                let _ = writeln!(out, "    (void)err; return ASN1X_OER_OK;\n}}\n");
            }
        }
    }
    let _ = writeln!(out, "#endif /* {guard} */");
    out
}
