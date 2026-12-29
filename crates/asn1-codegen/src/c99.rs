//! Zero-allocation strict ISO C99 header generator for ITU-T X.691 (UPER & APER).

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
    out
}

fn to_snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (i, ch) in name.chars().enumerate() {
        if ch == '-' { out.push('_'); }
        else if ch.is_ascii_uppercase() { if i > 0 && !out.ends_with('_') { out.push('_'); } out.push(ch.to_ascii_lowercase()); }
        else { out.push(ch); }
    }
    out
}

fn to_upper_snake(name: &str) -> String { to_snake_case(name).to_ascii_uppercase() }
fn c_type_name(name: &str) -> String { format!("{}_t", to_pascal_case(name)) }

fn is_u64_int_range(r: &IntRange) -> bool {
    !r.extensible && r.min >= 0 && r.max > i64::MAX as i128 && r.max <= u64::MAX as i128
}

struct CRecCtx<'a> {
    owner: &'a str,
    rec: &'a RecursionInfo,
    use_arena: bool,
    arena_type: &'a str,
}

impl<'a> CRecCtx<'a> {
    fn is_ptr(&self, target: &str) -> bool {
        self.use_arena && self.rec.in_same_scc(self.owner, target)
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
            Some(rn) => to_snake_case(rn),
            None => match kv {
                ObjectFieldVal::Int(n) if *n >= 0 => format!("id_{n}"),
                ObjectFieldVal::Int(n) => format!("id_neg_{}", n.unsigned_abs()),
                ObjectFieldVal::Ident(nm) => to_snake_case(nm),
                _ => format!("entry_{idx}"),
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

fn resolve_is_bit_string(ty: &TypeExpr, assignments: &[Assignment]) -> bool {
    let mut cur = ty;
    for _ in 0..32 {
        match cur {
            TypeExpr::BitString { .. } => return true,
            TypeExpr::Reference(rname) => {
                if let Some(a) = find_assignment(assignments, rname) { cur = &a.ty; } else { return false; }
            }
            _ => return false,
        }
    }
    false
}

fn c_field_type(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Boolean => "bool".to_owned(),
        TypeExpr::Null => "uint8_t".to_owned(),
        TypeExpr::Integer { range: Some(r), .. } if is_u64_int_range(r) => "uint64_t".to_owned(),
        TypeExpr::Integer { .. } => "int64_t".to_owned(),
        TypeExpr::Enumerated { .. } => "uint64_t".to_owned(),
        TypeExpr::OctetString { size } => format!("struct {{ uint8_t data[{}]; size_t len; }}", size.as_ref().map(|r| r.max).unwrap_or(256)),
        TypeExpr::BitString { size, .. } => format!("struct {{ uint8_t data[{}]; size_t bit_len; }}", size.as_ref().map(|r| ((r.max + 7) / 8).max(1)).unwrap_or(32)),
        TypeExpr::Ia5String { size, .. }
        | TypeExpr::VisibleString { size, .. }
        | TypeExpr::PrintableString { size, .. }
        | TypeExpr::NumericString { size, .. } => format!("struct {{ uint8_t data[{}]; size_t len; }}", size.as_ref().map(|r| r.max).unwrap_or(128)),
        TypeExpr::Utf8String { size } => format!("struct {{ uint8_t data[{}]; size_t len; }}", size.as_ref().map(|r| r.max * 4).unwrap_or(256)),
        TypeExpr::SequenceOf { size, element } | TypeExpr::SetOf { size, element } => format!("struct {{ {} items[{}]; size_t len; }}", c_field_type(element), size.as_ref().map(|r| r.max).unwrap_or(64)),
        TypeExpr::Containing { inner, .. } => c_field_type(inner),
        TypeExpr::OpenType { .. } => "struct { uint8_t data[512]; size_t len; }".to_owned(),
        TypeExpr::Reference(r) => c_type_name(r),
        TypeExpr::Sequence { .. } | TypeExpr::Set { .. } | TypeExpr::Choice { .. } => "uint8_t".to_owned(),
    }
}

fn c_field_type_spec(ty: &TypeExpr, spec: &Spec, type_override: Option<&str>, rctx: &CRecCtx<'_>) -> String {
    if let Some(ov) = type_override { return ov.to_owned(); }
    match ty {
        TypeExpr::OpenType { class_name, field_name, .. } => {
            if let Some(Some(fixed)) = resolve_open_type_field(spec, class_name, field_name) {
                c_field_type_spec(fixed, spec, None, rctx)
            } else {
                "struct { uint8_t data[512]; size_t len; }".to_owned()
            }
        }
        TypeExpr::Containing { inner, .. } => c_field_type_spec(inner, spec, None, rctx),
        TypeExpr::SequenceOf { size, element } | TypeExpr::SetOf { size, element } => {
            format!("struct {{ {} items[{}]; size_t len; }}", c_field_type_spec(element, spec, None, rctx), size.as_ref().map(|r| r.max).unwrap_or(64))
        }
        TypeExpr::Reference(r) => {
            let base = c_type_name(r);
            if rctx.is_ptr(r) { format!("{base} *") } else { base }
        }
        _ => c_field_type(ty),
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
        if item.name == name { return Some(v); }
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

fn emit_c_nonrec_wrappers(out: &mut String, prefix: &str, ty_name: &str, rctx: &CRecCtx<'_>) {
    if rctx.use_arena {
        let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode_d(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule, size_t depth) {{ (void)depth; return {prefix}_encode(v, w, rule); }}");
        let _ = writeln!(out, "static inline asn1x_err_t {prefix}_decode_a({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule, {} *arena) {{ (void)arena; return {prefix}_decode(v, r, rule); }}\n", rctx.arena_type);
    }
}

fn emit_c_depth_decode_wrapper(out: &mut String, prefix: &str, ty_name: &str, arena_type: &str) {
    let _ = writeln!(out, "static inline asn1x_err_t {prefix}_decode_a({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule, {arena_type} *arena) {{");
    let _ = writeln!(out, "    asn1x_err_t err = ASN1X_OK; if (arena == NULL) return ASN1X_ERR_BUF_TOO_SMALL;");
    let _ = writeln!(out, "    if (arena->depth >= ASN1X_MAX_DEPTH) return ASN1X_ERR_TOO_MANY_EXT;");
    let _ = writeln!(out, "    arena->depth++; err = {prefix}_decode_a_body(v, r, rule, arena); arena->depth--; return err;\n}}\n");
}

fn c_key_eq_expr(kv: &ObjectFieldVal, key_ty: &TypeExpr, key_ptr: &str, spec: &Spec) -> String {
    let eff = resolve_effective_type(key_ty, spec);
    match kv {
        ObjectFieldVal::Int(n) => format!("(*({key_ptr}) == (int64_t)({n}))"),
        ObjectFieldVal::Bool(b) => format!("(*({key_ptr}) == {})", if *b { "true" } else { "false" }),
        ObjectFieldVal::Ident(ident) => match eff {
            TypeExpr::Enumerated { items, .. } => {
                let sorted = sorted_enum_items(items);
                let idx = sorted.iter().position(|(n, _)| n == ident).unwrap_or(0);
                format!("(*({key_ptr}) == (uint64_t){idx}U)")
            }
            TypeExpr::Integer { named, .. } => {
                let v = resolve_named_value(named, ident).unwrap_or(0);
                format!("(*({key_ptr}) == (int64_t)({v}))")
            }
            TypeExpr::Reference(rname) => match find_assignment(&spec.module.assignments, rname).map(|a| &a.ty) {
                Some(TypeExpr::Enumerated { extensible: true, .. }) => format!("({key_ptr})->tag == {}_{}", to_pascal_case(rname), to_upper_snake(ident)),
                Some(TypeExpr::Enumerated { extensible: false, .. }) => format!("(*({key_ptr}) == {}_{})", to_pascal_case(rname), to_upper_snake(ident)),
                Some(TypeExpr::Integer { named, .. }) => format!("(*({key_ptr}) == (int64_t)({}))", resolve_named_value(named, ident).unwrap_or(0)),
                _ => format!("(*({key_ptr}) == {}_{})", to_pascal_case(rname), to_upper_snake(ident)),
            },
            _ => "false".to_owned(),
        },
        _ => "false".to_owned(),
    }
}

fn emit_c_bytes_default_check(out: &mut String, indent: &str, fname: &str, bytes: &[u8], is_bit: bool, bit_len: usize, ptr: &str) {
    let lf = if is_bit { "bit_len" } else { "len" };
    let lv = if is_bit { bit_len } else { bytes.len() };
    let _ = writeln!(out, "{indent}bool is_def_{fname} = (({ptr})->{lf} == {lv}U);");
    if !bytes.is_empty() {
        let _ = writeln!(out, "{indent}static const uint8_t def_{fname}[{}] = {{ {} }};", bytes.len(), c_alpha_bytes(bytes));
        let _ = writeln!(out, "{indent}if (is_def_{fname}) {{ for (size_t di = 0U; di < {}U; di++) {{ if (({ptr})->data[di] != def_{fname}[di]) {{ is_def_{fname} = false; break; }} }} }}", bytes.len());
    }
}

fn emit_c_bytes_default_assign(out: &mut String, indent: &str, fname: &str, bytes: &[u8], is_bit: bool, bit_len: usize, ptr: &str) {
    let lf = if is_bit { "bit_len" } else { "len" };
    let lv = if is_bit { bit_len } else { bytes.len() };
    if bytes.is_empty() {
        let _ = writeln!(out, "{indent}({ptr})->{lf} = {lv}U;");
    } else {
        let _ = writeln!(out, "{indent}static const uint8_t def_{fname}[{}] = {{ {} }};", bytes.len(), c_alpha_bytes(bytes));
        let _ = writeln!(out, "{indent}if (sizeof(({ptr})->data) < {}U) return ASN1X_ERR_BUF_TOO_SMALL;", bytes.len());
        let _ = writeln!(out, "{indent}for (size_t di = 0U; di < {}U; di++) {{ ({ptr})->data[di] = def_{fname}[di]; }} ({ptr})->{lf} = {lv}U;", bytes.len());
    }
}

fn emit_c_default_check(out: &mut String, indent: &str, fname: &str, ty: &TypeExpr, def: &DefaultValue, ptr: &str, assignments: &[Assignment]) {
    match def {
        DefaultValue::Bool(b) => { let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == {});", if *b { "true" } else { "false" }); }
        DefaultValue::Int(n) => { let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == (int64_t)({n}));"); }
        DefaultValue::Null => { let _ = writeln!(out, "{indent}bool is_def_{fname} = true;"); }
        DefaultValue::Str(s) => {
            let bytes = s.as_bytes();
            if bytes.is_empty() { let _ = writeln!(out, "{indent}bool is_def_{fname} = (({ptr})->len == 0U);"); }
            else {
                let _ = writeln!(out, "{indent}static const uint8_t def_{fname}[{}] = {{ {} }};", bytes.len(), c_byte_list(s));
                let _ = writeln!(out, "{indent}bool is_def_{fname} = (({ptr})->len == {}U);", bytes.len());
                let _ = writeln!(out, "{indent}if (is_def_{fname}) {{ for (size_t di = 0U; di < {}U; di++) {{ if (({ptr})->data[di] != def_{fname}[di]) {{ is_def_{fname} = false; break; }} }} }}", bytes.len());
            }
        }
        DefaultValue::HexBytes(bytes) => emit_c_bytes_default_check(out, indent, fname, bytes, resolve_is_bit_string(ty, assignments), bytes.len() * 8, ptr),
        DefaultValue::BitString { bytes, bit_len } => emit_c_bytes_default_check(out, indent, fname, bytes, resolve_is_bit_string(ty, assignments), *bit_len, ptr),
        DefaultValue::Ident(ident) => match ty {
            TypeExpr::Enumerated { items, .. } => {
                let idx = sorted_enum_items(items).iter().position(|(n, _)| n == ident).unwrap_or(0);
                let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == (uint64_t){idx}U);");
            }
            TypeExpr::Integer { named, .. } => { let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == (int64_t)({}));", resolve_named_value(named, ident).unwrap_or(0)); }
            TypeExpr::Reference(rname) => match find_assignment(assignments, rname).map(|a| &a.ty) {
                Some(TypeExpr::Enumerated { extensible: true, .. }) => { let _ = writeln!(out, "{indent}bool is_def_{fname} = (({ptr})->tag == {}_{});", to_pascal_case(rname), to_upper_snake(ident)); }
                Some(TypeExpr::Enumerated { extensible: false, .. }) => { let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == {}_{});", to_pascal_case(rname), to_upper_snake(ident)); }
                Some(TypeExpr::Integer { named, .. }) => { let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == (int64_t)({}));", resolve_named_value(named, ident).unwrap_or(0)); }
                _ => { let _ = writeln!(out, "{indent}bool is_def_{fname} = (*({ptr}) == {}_{});", to_pascal_case(rname), to_upper_snake(ident)); }
            },
            _ => { let _ = writeln!(out, "{indent}bool is_def_{fname} = false;"); }
        },
    }
}

fn emit_c_default_assign(out: &mut String, indent: &str, fname: &str, ty: &TypeExpr, def: &DefaultValue, ptr: &str, assignments: &[Assignment]) {
    match def {
        DefaultValue::Bool(b) => { let _ = writeln!(out, "{indent}*({ptr}) = {};", if *b { "true" } else { "false" }); }
        DefaultValue::Int(n) => { let _ = writeln!(out, "{indent}*({ptr}) = (int64_t)({n});"); }
        DefaultValue::Null => { let _ = writeln!(out, "{indent}*({ptr}) = 0U;"); }
        DefaultValue::Str(s) => {
            let bytes = s.as_bytes();
            if bytes.is_empty() { let _ = writeln!(out, "{indent}({ptr})->len = 0U;"); }
            else {
                let _ = writeln!(out, "{indent}static const uint8_t def_{fname}[{}] = {{ {} }};", bytes.len(), c_byte_list(s));
                let _ = writeln!(out, "{indent}if (sizeof(({ptr})->data) < {}U) return ASN1X_ERR_BUF_TOO_SMALL;", bytes.len());
                let _ = writeln!(out, "{indent}for (size_t di = 0U; di < {}U; di++) {{ ({ptr})->data[di] = def_{fname}[di]; }} ({ptr})->len = {}U;", bytes.len(), bytes.len());
            }
        }
        DefaultValue::HexBytes(bytes) => emit_c_bytes_default_assign(out, indent, fname, bytes, resolve_is_bit_string(ty, assignments), bytes.len() * 8, ptr),
        DefaultValue::BitString { bytes, bit_len } => emit_c_bytes_default_assign(out, indent, fname, bytes, resolve_is_bit_string(ty, assignments), *bit_len, ptr),
        DefaultValue::Ident(ident) => match ty {
            TypeExpr::Enumerated { items, .. } => {
                let idx = sorted_enum_items(items).iter().position(|(n, _)| n == ident).unwrap_or(0);
                let _ = writeln!(out, "{indent}*({ptr}) = (uint64_t){idx}U;");
            }
            TypeExpr::Integer { named, .. } => { let _ = writeln!(out, "{indent}*({ptr}) = (int64_t)({});", resolve_named_value(named, ident).unwrap_or(0)); }
            TypeExpr::Reference(rname) => match find_assignment(assignments, rname).map(|a| &a.ty) {
                Some(TypeExpr::Enumerated { extensible: true, .. }) => { let _ = writeln!(out, "{indent}({ptr})->tag = {}_{}; ({ptr})->ext_index = 0U;", to_pascal_case(rname), to_upper_snake(ident)); }
                Some(TypeExpr::Enumerated { extensible: false, .. }) => { let _ = writeln!(out, "{indent}*({ptr}) = {}_{};", to_pascal_case(rname), to_upper_snake(ident)); }
                Some(TypeExpr::Integer { named, .. }) => { let _ = writeln!(out, "{indent}*({ptr}) = (int64_t)({});", resolve_named_value(named, ident).unwrap_or(0)); }
                _ => { let _ = writeln!(out, "{indent}*({ptr}) = {}_{};", to_pascal_case(rname), to_upper_snake(ident)); }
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

fn emit_c_encode(out: &mut String, indent: &str, ty: &TypeExpr, ptr: &str, spec: &Spec, rctx: &CRecCtx<'_>) {
    match ty {
        TypeExpr::Boolean => { let _ = writeln!(out, "{indent}err = asn1x_write_bit(w, *({ptr})); if (err != ASN1X_OK) return err;"); }
        TypeExpr::Null => { let _ = writeln!(out, "{indent}(void)({ptr});"); }
        TypeExpr::Integer { range: Some(r), .. } if is_u64_int_range(r) => {
            let _ = writeln!(out, "{indent}err = asn1x_write_constrained_u64(w, rule, *({ptr}), (uint64_t){}ULL, (uint64_t){}ULL); if (err != ASN1X_OK) return err;", r.min, r.max);
        }
        TypeExpr::Integer { range: Some(r), .. } => {
            let func = if r.extensible { "asn1x_write_extensible_constrained_i64" } else { "asn1x_write_constrained_i64" };
            let _ = writeln!(out, "{indent}err = {func}(w, rule, *({ptr}), (int64_t){}, (int64_t){}); if (err != ASN1X_OK) return err;", r.min, r.max);
        }
        TypeExpr::Integer { range: None, .. } => { let _ = writeln!(out, "{indent}err = asn1x_write_unconstrained_i64(w, rule, *({ptr})); if (err != ASN1X_OK) return err;"); }
        TypeExpr::OctetString { size } => { let _ = writeln!(out, "{indent}err = asn1x_write_octet_string(w, rule, ({ptr})->data, ({ptr})->len, {}); if (err != ASN1X_OK) return err;", c_size_constraint(size)); }
        TypeExpr::BitString { size, named } => { let _ = writeln!(out, "{indent}err = asn1x_write_bit_string(w, rule, ({ptr})->data, ({ptr})->bit_len, {}, {}); if (err != ASN1X_OK) return err;", c_size_constraint(size), !named.is_empty()); }
        TypeExpr::Ia5String { size, from: None } => { let _ = writeln!(out, "{indent}err = asn1x_write_ia5_string(w, rule, ({ptr})->data, ({ptr})->len, {}); if (err != ASN1X_OK) return err;", c_size_constraint(size)); }
        TypeExpr::Ia5String { size, from: Some(alpha) } => { let _ = writeln!(out, "{indent}{{ static const uint8_t pa[{}] = {{ {} }}; err = asn1x_write_permitted_string(w, rule, ({ptr})->data, ({ptr})->len, pa, {}U, {}); }} if (err != ASN1X_OK) return err;", alpha.len(), c_alpha_bytes(alpha), alpha.len(), c_size_constraint(size)); }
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
        TypeExpr::NumericString { size, from: Some(alpha) } => { let _ = writeln!(out, "{indent}{{ static const uint8_t pa[{}] = {{ {} }}; err = asn1x_write_permitted_string(w, rule, ({ptr})->data, ({ptr})->len, pa, {}U, {}); }} if (err != ASN1X_OK) return err;", alpha.len(), c_alpha_bytes(alpha), alpha.len(), c_size_constraint(size)); }
        TypeExpr::Utf8String { .. } => { let _ = writeln!(out, "{indent}err = asn1x_write_utf8_string(w, rule, ({ptr})->data, ({ptr})->len); if (err != ASN1X_OK) return err;"); }
        TypeExpr::SequenceOf { size, element } | TypeExpr::SetOf { size, element } => {
            let _ = writeln!(out, "{indent}err = asn1x_write_sequence_of_len(w, rule, ({ptr})->len, {}); if (err != ASN1X_OK) return err;", c_size_constraint(size));
            let _ = writeln!(out, "{indent}for (size_t i = 0U; i < ({ptr})->len; i++) {{");
            emit_c_encode(out, &format!("{indent}    "), element, &format!("&({ptr})->items[i]"), spec, rctx);
            let _ = writeln!(out, "{indent}}}");
        }
        TypeExpr::Containing { is_bit_string, size, inner } => {
            let _ = writeln!(out, "{indent}{{ uint8_t cb[1024]; asn1x_bitwriter_t cw; asn1x_bw_init(&cw, cb, sizeof(cb)); asn1x_bitwriter_t *ow = w;");
            let _ = writeln!(out, "{indent}    {{ asn1x_bitwriter_t *w = &cw;");
            emit_c_encode(out, &format!("{indent}        "), inner, ptr, spec, rctx);
            let _ = writeln!(out, "{indent}    }} size_t clen = 0U; err = asn1x_bw_finish(&cw, &clen); if (err != ASN1X_OK) return err;");
            if *is_bit_string { let _ = writeln!(out, "{indent}    err = asn1x_write_bit_string(ow, rule, cb, clen * 8U, {}, false); if (err != ASN1X_OK) return err; }}", c_size_constraint(size)); }
            else { let _ = writeln!(out, "{indent}    err = asn1x_write_octet_string(ow, rule, cb, clen, {}); if (err != ASN1X_OK) return err; }}", c_size_constraint(size)); }
        }
        TypeExpr::OpenType { class_name, field_name, .. } => {
            if let Some(Some(fixed)) = resolve_open_type_field(spec, class_name, field_name) { emit_c_encode(out, indent, fixed, ptr, spec, rctx); }
            else { let _ = writeln!(out, "{indent}err = asn1x_write_open_type(w, rule, ({ptr})->data, ({ptr})->len); if (err != ASN1X_OK) return err;"); }
        }
        TypeExpr::Reference(rname) => {
            let p = to_pascal_case(rname);
            if rctx.is_ptr(rname) {
                let _ = writeln!(out, "{indent}if (*({ptr}) == NULL) return ASN1X_ERR_BUF_TOO_SMALL;");
                let _ = writeln!(out, "{indent}err = {p}_encode_d(*({ptr}), w, rule, depth + 1U); if (err != ASN1X_OK) return err;");
            } else if rctx.use_arena {
                let _ = writeln!(out, "{indent}err = {p}_encode_d({ptr}, w, rule, depth + 1U); if (err != ASN1X_OK) return err;");
            } else {
                let _ = writeln!(out, "{indent}err = {p}_encode({ptr}, w, rule); if (err != ASN1X_OK) return err;");
            }
        }
        _ => { let _ = writeln!(out, "{indent}return ASN1X_ERR_UNSUPPORTED_EXT;"); }
    }
}

fn emit_c_decode(out: &mut String, indent: &str, ty: &TypeExpr, ptr: &str, spec: &Spec, rctx: &CRecCtx<'_>) {
    match ty {
        TypeExpr::Boolean => { let _ = writeln!(out, "{indent}err = asn1x_read_bit(r, {ptr}); if (err != ASN1X_OK) return err;"); }
        TypeExpr::Null => { let _ = writeln!(out, "{indent}(void)({ptr});"); }
        TypeExpr::Integer { range: Some(r), .. } if is_u64_int_range(r) => {
            let _ = writeln!(out, "{indent}err = asn1x_read_constrained_u64(r, rule, (uint64_t){}ULL, (uint64_t){}ULL, {ptr}); if (err != ASN1X_OK) return err;", r.min, r.max);
        }
        TypeExpr::Integer { range: Some(r), .. } => {
            let func = if r.extensible { "asn1x_read_extensible_constrained_i64" } else { "asn1x_read_constrained_i64" };
            let _ = writeln!(out, "{indent}err = {func}(r, rule, (int64_t){}, (int64_t){}, {ptr}); if (err != ASN1X_OK) return err;", r.min, r.max);
        }
        TypeExpr::Integer { range: None, .. } => { let _ = writeln!(out, "{indent}err = asn1x_read_unconstrained_i64(r, rule, {ptr}); if (err != ASN1X_OK) return err;"); }
        TypeExpr::OctetString { size } => { let _ = writeln!(out, "{indent}err = asn1x_read_octet_string(r, rule, {}, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); if (err != ASN1X_OK) return err;", c_size_constraint(size)); }
        TypeExpr::BitString { size, .. } => { let _ = writeln!(out, "{indent}err = asn1x_read_bit_string(r, rule, {}, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->bit_len); if (err != ASN1X_OK) return err;", c_size_constraint(size)); }
        TypeExpr::Ia5String { size, from: None } => { let _ = writeln!(out, "{indent}err = asn1x_read_ia5_string(r, rule, {}, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); if (err != ASN1X_OK) return err;", c_size_constraint(size)); }
        TypeExpr::Ia5String { size, from: Some(alpha) } => { let _ = writeln!(out, "{indent}{{ static const uint8_t pa[{}] = {{ {} }}; err = asn1x_read_permitted_string(r, rule, pa, {}U, {}, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); }} if (err != ASN1X_OK) return err;", alpha.len(), c_alpha_bytes(alpha), alpha.len(), c_size_constraint(size)); }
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
        TypeExpr::NumericString { size, from: Some(alpha) } => { let _ = writeln!(out, "{indent}{{ static const uint8_t pa[{}] = {{ {} }}; err = asn1x_read_permitted_string(r, rule, pa, {}U, {}, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); }} if (err != ASN1X_OK) return err;", alpha.len(), c_alpha_bytes(alpha), alpha.len(), c_size_constraint(size)); }
        TypeExpr::Utf8String { .. } => { let _ = writeln!(out, "{indent}err = asn1x_read_utf8_string(r, rule, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); if (err != ASN1X_OK) return err;"); }
        TypeExpr::SequenceOf { size, element } | TypeExpr::SetOf { size, element } => {
            let _ = writeln!(out, "{indent}err = asn1x_read_sequence_of_len(r, rule, {}, &({ptr})->len); if (err != ASN1X_OK) return err;", c_size_constraint(size));
            let _ = writeln!(out, "{indent}if (({ptr})->len > (sizeof(({ptr})->items) / sizeof(({ptr})->items[0]))) return ASN1X_ERR_BUF_TOO_SMALL;");
            let _ = writeln!(out, "{indent}for (size_t i = 0U; i < ({ptr})->len; i++) {{");
            emit_c_decode(out, &format!("{indent}    "), element, &format!("&({ptr})->items[i]"), spec, rctx);
            let _ = writeln!(out, "{indent}}}");
        }
        TypeExpr::Containing { is_bit_string, size, inner } => {
            let _ = writeln!(out, "{indent}{{ uint8_t cb[1024]; size_t clen = 0U;");
            if *is_bit_string { let _ = writeln!(out, "{indent}    size_t cbl = 0U; err = asn1x_read_bit_string(r, rule, {}, cb, sizeof(cb), &cbl); if (err != ASN1X_OK) return err; clen = (cbl + 7U) / 8U;", c_size_constraint(size)); }
            else { let _ = writeln!(out, "{indent}    err = asn1x_read_octet_string(r, rule, {}, cb, sizeof(cb), &clen); if (err != ASN1X_OK) return err;", c_size_constraint(size)); }
            let _ = writeln!(out, "{indent}    asn1x_bitreader_t cr; asn1x_br_init(&cr, cb, clen); {{ asn1x_bitreader_t *r = &cr;");
            emit_c_decode(out, &format!("{indent}        "), inner, ptr, spec, rctx);
            let _ = writeln!(out, "{indent}    }} }}");
        }
        TypeExpr::OpenType { class_name, field_name, .. } => {
            if let Some(Some(fixed)) = resolve_open_type_field(spec, class_name, field_name) { emit_c_decode(out, indent, fixed, ptr, spec, rctx); }
            else { let _ = writeln!(out, "{indent}err = asn1x_read_fragmented_bytes(r, rule, ({ptr})->data, sizeof(({ptr})->data), &({ptr})->len); if (err != ASN1X_OK) return err;"); }
        }
        TypeExpr::Reference(rname) => {
            let p = to_pascal_case(rname);
            if rctx.is_ptr(rname) {
                let sn = to_snake_case(rname);
                let up = to_upper_snake(rname);
                let _ = writeln!(out, "{indent}if (arena->{sn}_used >= ASN1X_POOL_{up}) return ASN1X_ERR_BUF_TOO_SMALL;");
                let _ = writeln!(out, "{indent}*({ptr}) = &arena->{sn}_pool[arena->{sn}_used++];");
                let _ = writeln!(out, "{indent}err = {p}_decode_a(*({ptr}), r, rule, arena); if (err != ASN1X_OK) return err;");
            } else if rctx.use_arena {
                let _ = writeln!(out, "{indent}err = {p}_decode_a({ptr}, r, rule, arena); if (err != ASN1X_OK) return err;");
            } else {
                let _ = writeln!(out, "{indent}err = {p}_decode({ptr}, r, rule); if (err != ASN1X_OK) return err;");
            }
        }
        _ => { let _ = writeln!(out, "{indent}return ASN1X_ERR_UNSUPPORTED_EXT;"); }
    }
}

struct OpenFieldMeta {
    field_name: String,
    pfx: String,
    ty_name: String,
    key_field_name: String,
    key_ty: TypeExpr,
    entries: Vec<ResolvedOpenEntry>,
}

fn find_open_fields_meta(prefix: &str, fields: &[Field], spec: &Spec) -> Vec<OpenFieldMeta> {
    let mut metas = Vec::new();
    for f in fields {
        if let TypeExpr::OpenType { class_name, field_name, object_set: Some(os_name), at_field: Some(at_nm) } = &f.ty {
            if matches!(resolve_open_type_field(spec, class_name, field_name), Some(None)) {
                let Some(key_f) = fields.iter().find(|sf| sf.name == *at_nm) else { continue; };
                let kcf = match &key_f.ty { TypeExpr::OpenType { field_name: kfn, .. } => kfn.as_str(), _ => at_nm.as_str() };
                let entries = resolve_object_set_entries(spec, os_name, kcf, field_name);
                if !entries.is_empty() {
                    let pfx = format!("{prefix}_{}", to_snake_case(&f.name));
                    metas.push(OpenFieldMeta { field_name: f.name.clone(), ty_name: format!("{pfx}_t"), pfx, key_field_name: at_nm.clone(), key_ty: key_f.ty.clone(), entries });
                }
            }
        }
    }
    metas
}

fn emit_c_open_type_type(out: &mut String, meta: &OpenFieldMeta, spec: &Spec, rctx: &CRecCtx<'_>) {
    let (pfx, ty_name) = (&meta.pfx, &meta.ty_name);
    let tag_enum = format!("{pfx}_tag_t");
    let _ = writeln!(out, "typedef enum {{");
    for (idx, e) in meta.entries.iter().enumerate() { let _ = writeln!(out, "    {pfx}_{} = {idx},", to_upper_snake(&e.variant)); }
    let _ = writeln!(out, "    {pfx}_UNKNOWN = {}\n}} {tag_enum};\n\ntypedef struct {{\n    {tag_enum} tag;", meta.entries.len());
    if meta.entries.iter().any(|e| !matches!(e.ty, TypeExpr::Null)) {
        let _ = writeln!(out, "    union {{");
        for e in &meta.entries { if !matches!(e.ty, TypeExpr::Null) { let _ = writeln!(out, "        {} {};", c_field_type_spec(&e.ty, spec, None, rctx), e.variant); } }
        let _ = writeln!(out, "    }} u;");
    }
    let _ = writeln!(out, "    uint8_t raw[512];\n    size_t raw_len;\n}} {ty_name};\n");
}

fn emit_c_open_type_funcs(out: &mut String, meta: &OpenFieldMeta, spec: &Spec, rctx: &CRecCtx<'_>) {
    let (pfx, ty_name) = (&meta.pfx, &meta.ty_name);
    let key_c = c_field_type_spec(&meta.key_ty, spec, None, rctx);
    if rctx.use_arena {
        let _ = writeln!(out, "static inline asn1x_err_t {pfx}_encode_for_d(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule, const {key_c} *key, size_t depth) {{\n    asn1x_err_t err = ASN1X_OK; (void)err; (void)key; (void)depth;\n    if (depth >= ASN1X_MAX_DEPTH) return ASN1X_ERR_TOO_MANY_EXT;");
    } else {
        let _ = writeln!(out, "static inline asn1x_err_t {pfx}_encode_for(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule, const {key_c} *key) {{\n    asn1x_err_t err = ASN1X_OK; (void)err; (void)key;");
    }
    let _ = writeln!(out, "    if (v->tag == {pfx}_UNKNOWN) {{ return asn1x_write_open_type(w, rule, v->raw, v->raw_len); }}");
    let _ = writeln!(out, "    uint8_t eb[1024]; asn1x_bitwriter_t ew; asn1x_bw_init(&ew, eb, sizeof(eb)); asn1x_bitwriter_t *ow = w;\n    switch (v->tag) {{");
    for e in &meta.entries {
        let eq = c_key_eq_expr(&e.key, &meta.key_ty, "key", spec);
        let _ = writeln!(out, "        case {pfx}_{}: {{ if (!({eq})) return ASN1X_ERR_OUT_OF_RANGE;", to_upper_snake(&e.variant));
        if !matches!(e.ty, TypeExpr::Null) {
            let _ = writeln!(out, "            {{ asn1x_bitwriter_t *w = &ew;");
            emit_c_encode(out, "                ", &e.ty, &format!("(&v->u.{})", e.variant), spec, rctx);
            let _ = writeln!(out, "            }}");
        }
        let _ = writeln!(out, "            break; }}");
    }
    let _ = writeln!(out, "        default: return ASN1X_ERR_UNSUPPORTED_EXT;\n    }}\n    size_t elen = 0U; err = asn1x_bw_finish(&ew, &elen); if (err != ASN1X_OK) return err;\n    return asn1x_write_open_type(ow, rule, eb, elen);\n}}\n");
    if rctx.use_arena {
        let _ = writeln!(out, "static inline asn1x_err_t {pfx}_encode_for(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule, const {key_c} *key) {{ return {pfx}_encode_for_d(v, w, rule, key, 0U); }}\n");
        let _ = writeln!(out, "static inline asn1x_err_t {pfx}_decode_for_a({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule, const {key_c} *key, {} *arena) {{\n    asn1x_err_t err = asn1x_read_fragmented_bytes(r, rule, v->raw, sizeof(v->raw), &v->raw_len); (void)arena; if (err != ASN1X_OK) return err;", rctx.arena_type);
    } else {
        let _ = writeln!(out, "static inline asn1x_err_t {pfx}_decode_for({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule, const {key_c} *key) {{\n    asn1x_err_t err = asn1x_read_fragmented_bytes(r, rule, v->raw, sizeof(v->raw), &v->raw_len); if (err != ASN1X_OK) return err;");
    }
    for (idx, e) in meta.entries.iter().enumerate() {
        let kw = if idx == 0 { "if" } else { "else if" };
        let eq = c_key_eq_expr(&e.key, &meta.key_ty, "key", spec);
        let _ = writeln!(out, "    {kw} ({eq}) {{ v->tag = {pfx}_{};", to_upper_snake(&e.variant));
        if !matches!(e.ty, TypeExpr::Null) {
            let _ = writeln!(out, "        asn1x_bitreader_t er; asn1x_br_init(&er, v->raw, v->raw_len); {{ asn1x_bitreader_t *r = &er;");
            emit_c_decode(out, "            ", &e.ty, &format!("(&v->u.{})", e.variant), spec, rctx);
            let _ = writeln!(out, "        }}");
        }
        let _ = writeln!(out, "    }}");
    }
    let _ = writeln!(out, "    else {{ v->tag = {pfx}_UNKNOWN; }}\n    return ASN1X_OK;\n}}\n");
}

fn emit_c_seq_type(out: &mut String, prefix: &str, fields: &[Field], extensions: &[ExtItem], spec: &Spec, rctx: &CRecCtx<'_>) {
    for (i, ext) in extensions.iter().enumerate() { if let ExtItem::Group(gfields) = ext { emit_c_seq_type(out, &format!("{prefix}_ext{i}"), gfields, &[], spec, rctx); } }
    let open_metas = find_open_fields_meta(prefix, fields, spec);
    for m in &open_metas { emit_c_open_type_type(out, m, spec, rctx); }
    let find_meta = |fname: &str| open_metas.iter().find(|m| m.field_name == fname);
    if rctx.use_arena { let _ = writeln!(out, "struct {prefix}_s {{"); } else { let _ = writeln!(out, "typedef struct {{"); }
    for f in fields {
        let fname = to_snake_case(&f.name);
        if f.optional { let _ = writeln!(out, "    bool has_{fname};"); }
        let _ = writeln!(out, "    {} {fname};", c_field_type_spec(&f.ty, spec, find_meta(&f.name).map(|m| m.ty_name.as_str()), rctx));
    }
    for (i, ext) in extensions.iter().enumerate() {
        match ext {
            ExtItem::Single(f) => { let fname = to_snake_case(&f.name); let _ = writeln!(out, "    bool has_{fname};\n    {} {fname};", c_field_type_spec(&f.ty, spec, None, rctx)); }
            ExtItem::Group(_) => { let _ = writeln!(out, "    bool has_ext_{i};\n    {prefix}_ext{i}_t ext_{i};"); }
        }
    }
    if rctx.use_arena { let _ = writeln!(out, "}};\n"); } else { let _ = writeln!(out, "}} {prefix}_t;\n"); }
}

fn emit_c_seq_funcs(out: &mut String, prefix: &str, fields: &[Field], extensible: bool, extensions: &[ExtItem], spec: &Spec, rctx: &CRecCtx<'_>) {
    for (i, ext) in extensions.iter().enumerate() { if let ExtItem::Group(gfields) = ext { emit_c_seq_funcs(out, &format!("{prefix}_ext{i}"), gfields, false, &[], spec, rctx); } }
    let open_metas = find_open_fields_meta(prefix, fields, spec);
    for m in &open_metas { emit_c_open_type_funcs(out, m, spec, rctx); }
    let find_meta = |fname: &str| open_metas.iter().find(|m| m.field_name == fname);
    let assignments = &spec.module.assignments;
    let ty_name = format!("{prefix}_t");
    if rctx.use_arena {
        let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode_d(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule, size_t depth) {{\n    asn1x_err_t err = ASN1X_OK; (void)err; (void)rule; (void)depth;\n    if (depth >= ASN1X_MAX_DEPTH) return ASN1X_ERR_TOO_MANY_EXT;");
    } else {
        let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK; (void)err; (void)rule;");
    }
    if extensible {
        if extensions.is_empty() { let _ = writeln!(out, "    err = asn1x_write_bit(w, false); if (err != ASN1X_OK) return err;"); }
        else {
            let checks: Vec<String> = extensions.iter().enumerate().map(|(i, e)| match e { ExtItem::Single(f) => format!("v->has_{}", to_snake_case(&f.name)), ExtItem::Group(_) => format!("v->has_ext_{i}") }).collect();
            let _ = writeln!(out, "    bool has_ext = {};\n    err = asn1x_write_bit(w, has_ext); if (err != ASN1X_OK) return err;", checks.join(" || "));
        }
    }
    for f in fields.iter().filter(|f| f.optional || f.default.is_some()) {
        let fname = to_snake_case(&f.name);
        if f.optional { let _ = writeln!(out, "    err = asn1x_write_bit(w, v->has_{fname}); if (err != ASN1X_OK) return err;"); }
        else if let Some(def) = &f.default {
            emit_c_default_check(out, "    ", &fname, &f.ty, def, &format!("&v->{fname}"), assignments);
            let _ = writeln!(out, "    err = asn1x_write_bit(w, !is_def_{fname}); if (err != ASN1X_OK) return err;");
        }
    }
    for f in fields {
        let fname = to_snake_case(&f.name);
        if let Some(meta) = find_meta(&f.name) {
            let kname = to_snake_case(&meta.key_field_name);
            let call = if rctx.use_arena { format!("{}_encode_for_d(&v->{fname}, w, rule, &v->{kname}, depth + 1U)", meta.pfx) } else { format!("{}_encode_for(&v->{fname}, w, rule, &v->{kname})", meta.pfx) };
            if f.optional { let _ = writeln!(out, "    if (v->has_{fname}) {{ err = {call}; if (err != ASN1X_OK) return err; }}"); } else { let _ = writeln!(out, "    err = {call}; if (err != ASN1X_OK) return err;"); }
        } else if f.optional {
            let _ = writeln!(out, "    if (v->has_{fname}) {{");
            emit_c_encode(out, "        ", &f.ty, &format!("&v->{fname}"), spec, rctx);
            let _ = writeln!(out, "    }}");
        } else if f.default.is_some() {
            let _ = writeln!(out, "    if (!is_def_{fname}) {{");
            emit_c_encode(out, "        ", &f.ty, &format!("&v->{fname}"), spec, rctx);
            let _ = writeln!(out, "    }}");
        } else { emit_c_encode(out, "    ", &f.ty, &format!("&v->{fname}"), spec, rctx); }
    }
    if extensible && !extensions.is_empty() {
        let _ = writeln!(out, "    if (has_ext) {{\n        err = asn1x_write_normally_small_nonneg(w, rule, {}U); if (err != ASN1X_OK) return err;", extensions.len() - 1);
        for (i, e) in extensions.iter().enumerate() {
            let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
            let _ = writeln!(out, "        err = asn1x_write_bit(w, v->has_{fnm}); if (err != ASN1X_OK) return err;");
        }
        for (i, e) in extensions.iter().enumerate() {
            let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
            let _ = writeln!(out, "        if (v->has_{fnm}) {{\n            uint8_t eb[512]; asn1x_bitwriter_t ew; asn1x_bw_init(&ew, eb, sizeof(eb)); asn1x_bitwriter_t *ow = w;\n            {{ asn1x_bitwriter_t *w = &ew;");
            match e {
                ExtItem::Single(f) => emit_c_encode(out, "                ", &f.ty, &format!("&v->{fnm}"), spec, rctx),
                ExtItem::Group(_) => {
                    if rctx.use_arena { let _ = writeln!(out, "                err = {prefix}_ext{i}_encode_d(&v->ext_{i}, w, rule, depth + 1U); if (err != ASN1X_OK) return err;"); }
                    else { let _ = writeln!(out, "                err = {prefix}_ext{i}_encode(&v->ext_{i}, w, rule); if (err != ASN1X_OK) return err;"); }
                }
            }
            let _ = writeln!(out, "            }} size_t elen = 0U; err = asn1x_bw_finish(&ew, &elen); if (err != ASN1X_OK) return err;\n            err = asn1x_write_open_type(ow, rule, eb, elen); if (err != ASN1X_OK) return err;\n        }}");
        }
        let _ = writeln!(out, "    }}");
    }
    let _ = writeln!(out, "    return ASN1X_OK;\n}}\n");
    if rctx.use_arena {
        let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{ return {prefix}_encode_d(v, w, rule, 0U); }}\n");
        let _ = writeln!(out, "static inline asn1x_err_t {prefix}_decode_a_body({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule, {} *arena) {{\n    asn1x_err_t err = ASN1X_OK; (void)err; (void)rule; (void)arena;", rctx.arena_type);
    } else {
        let _ = writeln!(out, "static inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK; (void)err; (void)rule;");
    }
    if extensible { let _ = writeln!(out, "    bool ext_bit = false; err = asn1x_read_bit(r, &ext_bit); if (err != ASN1X_OK) return err;"); }
    for f in fields.iter().filter(|f| f.optional || f.default.is_some()) {
        let fname = to_snake_case(&f.name);
        if f.optional { let _ = writeln!(out, "    err = asn1x_read_bit(r, &v->has_{fname}); if (err != ASN1X_OK) return err;"); }
        else { let _ = writeln!(out, "    bool pres_{fname} = false; err = asn1x_read_bit(r, &pres_{fname}); if (err != ASN1X_OK) return err;"); }
    }
    for f in fields {
        let fname = to_snake_case(&f.name);
        if let Some(meta) = find_meta(&f.name) {
            let kname = to_snake_case(&meta.key_field_name);
            let call = if rctx.use_arena { format!("{}_decode_for_a(&v->{fname}, r, rule, &v->{kname}, arena)", meta.pfx) } else { format!("{}_decode_for(&v->{fname}, r, rule, &v->{kname})", meta.pfx) };
            if f.optional { let _ = writeln!(out, "    if (v->has_{fname}) {{ err = {call}; if (err != ASN1X_OK) return err; }}"); } else { let _ = writeln!(out, "    err = {call}; if (err != ASN1X_OK) return err;"); }
        } else if f.optional {
            let _ = writeln!(out, "    if (v->has_{fname}) {{");
            emit_c_decode(out, "        ", &f.ty, &format!("&v->{fname}"), spec, rctx);
            let _ = writeln!(out, "    }}");
            if matches!(&f.ty, TypeExpr::Reference(rn) if rctx.is_ptr(rn)) { let _ = writeln!(out, "    else {{ v->{fname} = NULL; }}"); }
        } else if let Some(def) = &f.default {
            let _ = writeln!(out, "    if (pres_{fname}) {{");
            emit_c_decode(out, "        ", &f.ty, &format!("&v->{fname}"), spec, rctx);
            let _ = writeln!(out, "    }} else {{");
            emit_c_default_assign(out, "        ", &fname, &f.ty, def, &format!("&v->{fname}"), assignments);
            let _ = writeln!(out, "    }}");
        } else { emit_c_decode(out, "    ", &f.ty, &format!("&v->{fname}"), spec, rctx); }
    }
    for (i, e) in extensions.iter().enumerate() {
        let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
        let _ = writeln!(out, "    v->has_{fnm} = false;");
    }
    if extensible {
        if extensions.is_empty() { let _ = writeln!(out, "    if (ext_bit) {{ err = asn1x_skip_sequence_extensions(r, rule); if (err != ASN1X_OK) return err; }}"); }
        else {
            let _ = writeln!(out, "    if (ext_bit) {{\n        uint64_t cm1 = 0U; err = asn1x_read_normally_small_nonneg(r, rule, &cm1); if (err != ASN1X_OK) return err;\n        if (cm1 >= 64U) return ASN1X_ERR_TOO_MANY_EXT;\n        uint32_t cnt = (uint32_t)cm1 + 1U; uint64_t bm = 0U;\n        for (uint32_t i = 0U; i < cnt; i++) {{ bool p = false; err = asn1x_read_bit(r, &p); if (err != ASN1X_OK) return err; if (p) bm |= (1ULL << i); }}\n        for (uint32_t i = 0U; i < cnt; i++) {{\n            if ((bm & (1ULL << i)) == 0U) continue;\n            switch (i) {{");
            for (i, e) in extensions.iter().enumerate() {
                let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
                let _ = writeln!(out, "                case {i}U: {{ size_t olen = 0U; err = asn1x_read_length_determinant(r, rule, &olen); if (err != ASN1X_OK) return err; uint8_t ob[512]; if (olen > sizeof(ob)) return ASN1X_ERR_BUF_TOO_SMALL; err = asn1x_read_bytes_raw(r, ob, olen); if (err != ASN1X_OK) return err; asn1x_bitreader_t er; asn1x_br_init(&er, ob, olen); {{ asn1x_bitreader_t *r = &er;");
                match e {
                    ExtItem::Single(f) => emit_c_decode(out, "                    ", &f.ty, &format!("&v->{fnm}"), spec, rctx),
                    ExtItem::Group(_) => {
                        if rctx.use_arena { let _ = writeln!(out, "                    err = {prefix}_ext{i}_decode_a(&v->ext_{i}, r, rule, arena); if (err != ASN1X_OK) return err;"); }
                        else { let _ = writeln!(out, "                    err = {prefix}_ext{i}_decode(&v->ext_{i}, r, rule); if (err != ASN1X_OK) return err;"); }
                    }
                }
                let _ = writeln!(out, "                }} v->has_{fnm} = true; break; }}");
            }
            let _ = writeln!(out, "                default: err = asn1x_skip_open_type(r, rule); if (err != ASN1X_OK) return err; break;\n            }}\n        }}\n    }}");
        }
    }
    let _ = writeln!(out, "    return ASN1X_OK;\n}}\n");
    if rctx.use_arena { emit_c_depth_decode_wrapper(out, prefix, &ty_name, rctx.arena_type); }
}

fn emit_c_assign_type(out: &mut String, assign: &Assignment, spec: &Spec, rctx: &CRecCtx<'_>) {
    let prefix = to_pascal_case(&assign.name);
    let ty_name = c_type_name(&assign.name);
    match &assign.ty {
        TypeExpr::Sequence { fields, extensions, .. } | TypeExpr::Set { fields, extensions, .. } => emit_c_seq_type(out, &prefix, fields, extensions, spec, rctx),
        TypeExpr::Choice { alternatives, extensible, extensions } => {
            let ext_alts = flatten_choice_extensions(extensions);
            let all_alts: Vec<&Field> = alternatives.iter().chain(ext_alts.iter().copied()).collect();
            let tag_enum = format!("{prefix}_tag_t");
            let _ = writeln!(out, "typedef enum {{");
            for (idx, alt) in all_alts.iter().enumerate() { let comma = if idx + 1 < all_alts.len() || *extensible { "," } else { "" }; let _ = writeln!(out, "    {prefix}_{} = {idx}{comma}", to_upper_snake(&alt.name)); }
            if *extensible { let _ = writeln!(out, "    {prefix}_UNKNOWN_EXT = {}", all_alts.len()); }
            let _ = writeln!(out, "}} {tag_enum};\n");
            if rctx.use_arena { let _ = writeln!(out, "struct {prefix}_s {{\n    {tag_enum} tag;"); } else { let _ = writeln!(out, "typedef struct {{\n    {tag_enum} tag;"); }
            if *extensible { let _ = writeln!(out, "    uint64_t ext_index;"); }
            if all_alts.iter().any(|a| !matches!(a.ty, TypeExpr::Null)) {
                let _ = writeln!(out, "    union {{");
                for alt in &all_alts { if !matches!(alt.ty, TypeExpr::Null) { let _ = writeln!(out, "        {} {};", c_field_type_spec(&alt.ty, spec, None, rctx), to_snake_case(&alt.name)); } }
                let _ = writeln!(out, "    }} u;");
            }
            if rctx.use_arena { let _ = writeln!(out, "}};\n"); } else { let _ = writeln!(out, "}} {ty_name};\n"); }
        }
        TypeExpr::Enumerated { items, extensible } => {
            let sorted = sorted_enum_items(items);
            let tag_enum = format!("{prefix}_tag_t");
            let _ = writeln!(out, "typedef enum {{");
            for (idx, (name, _)) in sorted.iter().enumerate() { let comma = if idx + 1 < sorted.len() || *extensible { "," } else { "" }; let _ = writeln!(out, "    {prefix}_{} = {idx}{comma}", to_upper_snake(name)); }
            if *extensible { let _ = writeln!(out, "    {prefix}_UNKNOWN_EXT = {}", sorted.len()); }
            let _ = writeln!(out, "}} {tag_enum};\n");
            if *extensible { let _ = writeln!(out, "typedef struct {{ {tag_enum} tag; uint64_t ext_index; }} {ty_name};\n"); } else { let _ = writeln!(out, "typedef {tag_enum} {ty_name};\n"); }
        }
        TypeExpr::OctetString { size } => { let _ = writeln!(out, "typedef struct {{ uint8_t data[{}]; size_t len; }} {ty_name};\n", size.as_ref().map(|r| r.max).unwrap_or(256)); }
        TypeExpr::BitString { size, .. } => { let _ = writeln!(out, "typedef struct {{ uint8_t data[{}]; size_t bit_len; }} {ty_name};\n", size.as_ref().map(|r| ((r.max + 7) / 8).max(1)).unwrap_or(32)); }
        TypeExpr::Ia5String { size, .. } | TypeExpr::VisibleString { size, .. } | TypeExpr::PrintableString { size, .. } | TypeExpr::NumericString { size, .. } => { let _ = writeln!(out, "typedef struct {{ uint8_t data[{}]; size_t len; }} {ty_name};\n", size.as_ref().map(|r| r.max).unwrap_or(128)); }
        TypeExpr::Utf8String { size } => { let _ = writeln!(out, "typedef struct {{ uint8_t data[{}]; size_t len; }} {ty_name};\n", size.as_ref().map(|r| r.max * 4).unwrap_or(256)); }
        TypeExpr::SequenceOf { size, element } | TypeExpr::SetOf { size, element } => {
            let max = size.as_ref().map(|r| r.max).unwrap_or(64);
            if rctx.use_arena { let _ = writeln!(out, "struct {prefix}_s {{ {} items[{max}]; size_t len; }};\n", c_field_type_spec(element, spec, None, rctx)); }
            else { let _ = writeln!(out, "typedef struct {{ {} items[{max}]; size_t len; }} {ty_name};\n", c_field_type_spec(element, spec, None, rctx)); }
        }
        other => { let _ = writeln!(out, "typedef {} {ty_name};\n", c_field_type_spec(other, spec, None, rctx)); }
    }
}

fn emit_c_assign_funcs(out: &mut String, assign: &Assignment, spec: &Spec, rctx: &CRecCtx<'_>) {
    let prefix = to_pascal_case(&assign.name);
    let ty_name = c_type_name(&assign.name);
    match &assign.ty {
        TypeExpr::Sequence { fields, extensible, extensions } | TypeExpr::Set { fields, extensible, extensions } => emit_c_seq_funcs(out, &prefix, fields, *extensible, extensions, spec, rctx),
        TypeExpr::Choice { alternatives, extensible, extensions } => {
            let ext_alts = flatten_choice_extensions(extensions);
            let last_idx = alternatives.len().saturating_sub(1);
            if rctx.use_arena { let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode_d(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule, size_t depth) {{\n    asn1x_err_t err = ASN1X_OK; (void)err; (void)depth;\n    if (depth >= ASN1X_MAX_DEPTH) return ASN1X_ERR_TOO_MANY_EXT;\n    switch (v->tag) {{"); }
            else { let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK;\n    switch (v->tag) {{"); }
            for (idx, alt) in alternatives.iter().enumerate() {
                let _ = writeln!(out, "        case {prefix}_{}:", to_upper_snake(&alt.name));
                if *extensible { let _ = writeln!(out, "            err = asn1x_write_bit(w, false); if (err != ASN1X_OK) return err;"); }
                let _ = writeln!(out, "            err = asn1x_write_constrained_i64(w, rule, (int64_t){idx}, 0, (int64_t){last_idx}); if (err != ASN1X_OK) return err;");
                if !matches!(alt.ty, TypeExpr::Null) { emit_c_encode(out, "            ", &alt.ty, &format!("&v->u.{}", to_snake_case(&alt.name)), spec, rctx); }
                let _ = writeln!(out, "            return ASN1X_OK;");
            }
            for (ext_idx, alt) in ext_alts.iter().enumerate() {
                let _ = writeln!(out, "        case {prefix}_{}: {{\n            err = asn1x_write_bit(w, true); if (err != ASN1X_OK) return err;\n            err = asn1x_write_normally_small_nonneg(w, rule, {ext_idx}U); if (err != ASN1X_OK) return err;\n            uint8_t eb[512]; asn1x_bitwriter_t ew; asn1x_bw_init(&ew, eb, sizeof(eb)); asn1x_bitwriter_t *ow = w;", to_upper_snake(&alt.name));
                if !matches!(alt.ty, TypeExpr::Null) {
                    let _ = writeln!(out, "            {{ asn1x_bitwriter_t *w = &ew;");
                    emit_c_encode(out, "                ", &alt.ty, &format!("&v->u.{}", to_snake_case(&alt.name)), spec, rctx);
                    let _ = writeln!(out, "            }}");
                }
                let _ = writeln!(out, "            size_t elen = 0U; err = asn1x_bw_finish(&ew, &elen); if (err != ASN1X_OK) return err;\n            return asn1x_write_open_type(ow, rule, eb, elen);\n        }}");
            }
            let _ = writeln!(out, "        default: return ASN1X_ERR_UNSUPPORTED_EXT;\n    }}\n}}\n");
            if rctx.use_arena {
                let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{ return {prefix}_encode_d(v, w, rule, 0U); }}\n");
                let _ = writeln!(out, "static inline asn1x_err_t {prefix}_decode_a_body({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule, {} *arena) {{\n    asn1x_err_t err = ASN1X_OK; (void)arena;", rctx.arena_type);
            } else { let _ = writeln!(out, "static inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK;"); }
            if *extensible {
                let _ = writeln!(out, "    bool is_ext = false; err = asn1x_read_bit(r, &is_ext); if (err != ASN1X_OK) return err;\n    if (is_ext) {{\n        uint64_t ext_idx = 0U; err = asn1x_read_normally_small_nonneg(r, rule, &ext_idx); if (err != ASN1X_OK) return err;");
                if ext_alts.is_empty() { let _ = writeln!(out, "        v->tag = {prefix}_UNKNOWN_EXT; v->ext_index = ext_idx; return asn1x_skip_open_type(r, rule);"); }
                else {
                    let _ = writeln!(out, "        switch (ext_idx) {{");
                    for (ext_idx, alt) in ext_alts.iter().enumerate() {
                        let _ = writeln!(out, "            case {ext_idx}U: {{ size_t olen = 0U; err = asn1x_read_length_determinant(r, rule, &olen); if (err != ASN1X_OK) return err; uint8_t ob[512]; if (olen > sizeof(ob)) return ASN1X_ERR_BUF_TOO_SMALL; err = asn1x_read_bytes_raw(r, ob, olen); if (err != ASN1X_OK) return err;");
                        if !matches!(alt.ty, TypeExpr::Null) {
                            let _ = writeln!(out, "                asn1x_bitreader_t er; asn1x_br_init(&er, ob, olen); {{ asn1x_bitreader_t *r = &er;");
                            emit_c_decode(out, "                    ", &alt.ty, &format!("&v->u.{}", to_snake_case(&alt.name)), spec, rctx);
                            let _ = writeln!(out, "                }}");
                        }
                        let _ = writeln!(out, "                v->tag = {prefix}_{}; return ASN1X_OK; }}", to_upper_snake(&alt.name));
                    }
                    let _ = writeln!(out, "            default: v->tag = {prefix}_UNKNOWN_EXT; v->ext_index = ext_idx; return asn1x_skip_open_type(r, rule);\n        }}");
                }
                let _ = writeln!(out, "    }}");
            }
            let _ = writeln!(out, "    int64_t idx = 0; err = asn1x_read_constrained_i64(r, rule, 0, (int64_t){last_idx}, &idx); if (err != ASN1X_OK) return err;\n    switch (idx) {{");
            for (idx, alt) in alternatives.iter().enumerate() {
                let _ = writeln!(out, "        case {idx}: v->tag = {prefix}_{};", to_upper_snake(&alt.name));
                if !matches!(alt.ty, TypeExpr::Null) { emit_c_decode(out, "            ", &alt.ty, &format!("&v->u.{}", to_snake_case(&alt.name)), spec, rctx); }
                let _ = writeln!(out, "            return ASN1X_OK;");
            }
            let _ = writeln!(out, "        default: return ASN1X_ERR_OUT_OF_RANGE;\n    }}\n}}\n");
            if rctx.use_arena { emit_c_depth_decode_wrapper(out, &prefix, &ty_name, rctx.arena_type); }
        }
        TypeExpr::Enumerated { items, extensible } => {
            let sorted = sorted_enum_items(items);
            let last_idx = sorted.len().saturating_sub(1);
            let tag_enum = format!("{prefix}_tag_t");
            let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK;");
            if *extensible { let _ = writeln!(out, "    if (v->tag == {prefix}_UNKNOWN_EXT) {{ err = asn1x_write_bit(w, true); if (err != ASN1X_OK) return err; return asn1x_write_normally_small_nonneg(w, rule, v->ext_index); }}\n    err = asn1x_write_bit(w, false); if (err != ASN1X_OK) return err; return asn1x_write_constrained_i64(w, rule, (int64_t)v->tag, 0, (int64_t){last_idx});"); }
            else { let _ = writeln!(out, "    (void)err; return asn1x_write_constrained_i64(w, rule, (int64_t)(*v), 0, (int64_t){last_idx});"); }
            let _ = writeln!(out, "}}\n\nstatic inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK;");
            if *extensible { let _ = writeln!(out, "    bool is_ext = false; err = asn1x_read_bit(r, &is_ext); if (err != ASN1X_OK) return err; if (is_ext) {{ v->tag = {prefix}_UNKNOWN_EXT; return asn1x_read_normally_small_nonneg(r, rule, &v->ext_index); }}"); }
            let _ = writeln!(out, "    int64_t idx = 0; err = asn1x_read_constrained_i64(r, rule, 0, (int64_t){last_idx}, &idx); if (err != ASN1X_OK) return err;");
            if *extensible { let _ = writeln!(out, "    v->tag = ({tag_enum})idx; v->ext_index = 0U; return ASN1X_OK;\n}}\n"); } else { let _ = writeln!(out, "    *v = ({tag_enum})idx; return ASN1X_OK;\n}}\n"); }
            emit_c_nonrec_wrappers(out, &prefix, &ty_name, rctx);
        }
        TypeExpr::OctetString { size } => {
            let sc = c_size_constraint(size);
            let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{ return asn1x_write_octet_string(w, rule, v->data, v->len, {sc}); }}\n\nstatic inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{ return asn1x_read_octet_string(r, rule, {sc}, v->data, sizeof(v->data), &v->len); }}\n");
            emit_c_nonrec_wrappers(out, &prefix, &ty_name, rctx);
        }
        TypeExpr::BitString { size, named } => {
            let sc = c_size_constraint(size);
            let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{ return asn1x_write_bit_string(w, rule, v->data, v->bit_len, {sc}, {}); }}\n\nstatic inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{ return asn1x_read_bit_string(r, rule, {sc}, v->data, sizeof(v->data), &v->bit_len); }}\n", !named.is_empty());
            emit_c_nonrec_wrappers(out, &prefix, &ty_name, rctx);
        }
        TypeExpr::Ia5String { .. } | TypeExpr::VisibleString { .. } | TypeExpr::PrintableString { .. } | TypeExpr::NumericString { .. } => {
            let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK; (void)err;");
            emit_c_encode(out, "    ", &assign.ty, "v", spec, rctx);
            let _ = writeln!(out, "    return ASN1X_OK;\n}}\n\nstatic inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK; (void)err;");
            emit_c_decode(out, "    ", &assign.ty, "v", spec, rctx);
            let _ = writeln!(out, "    return ASN1X_OK;\n}}\n");
            emit_c_nonrec_wrappers(out, &prefix, &ty_name, rctx);
        }
        TypeExpr::Utf8String { .. } => {
            let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{ return asn1x_write_utf8_string(w, rule, v->data, v->len); }}\n\nstatic inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{ return asn1x_read_utf8_string(r, rule, v->data, sizeof(v->data), &v->len); }}\n");
            emit_c_nonrec_wrappers(out, &prefix, &ty_name, rctx);
        }
        TypeExpr::SequenceOf { size, element } | TypeExpr::SetOf { size, element } => {
            let sc = c_size_constraint(size);
            if rctx.use_arena { let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode_d(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule, size_t depth) {{\n    (void)depth; if (depth >= ASN1X_MAX_DEPTH) return ASN1X_ERR_TOO_MANY_EXT;\n    asn1x_err_t err = asn1x_write_sequence_of_len(w, rule, v->len, {sc}); if (err != ASN1X_OK) return err;\n    for (size_t i = 0U; i < v->len; i++) {{"); }
            else { let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{\n    asn1x_err_t err = asn1x_write_sequence_of_len(w, rule, v->len, {sc}); if (err != ASN1X_OK) return err;\n    for (size_t i = 0U; i < v->len; i++) {{"); }
            emit_c_encode(out, "        ", element, "&v->items[i]", spec, rctx);
            let _ = writeln!(out, "    }}\n    return ASN1X_OK;\n}}\n");
            if rctx.use_arena {
                let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{ return {prefix}_encode_d(v, w, rule, 0U); }}\n");
                let _ = writeln!(out, "static inline asn1x_err_t {prefix}_decode_a_body({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule, {} *arena) {{\n    (void)arena;\n    asn1x_err_t err = asn1x_read_sequence_of_len(r, rule, {sc}, &v->len); if (err != ASN1X_OK) return err;\n    if (v->len > (sizeof(v->items) / sizeof(v->items[0]))) return ASN1X_ERR_BUF_TOO_SMALL;\n    for (size_t i = 0U; i < v->len; i++) {{", rctx.arena_type);
            } else { let _ = writeln!(out, "static inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{\n    asn1x_err_t err = asn1x_read_sequence_of_len(r, rule, {sc}, &v->len); if (err != ASN1X_OK) return err;\n    if (v->len > (sizeof(v->items) / sizeof(v->items[0]))) return ASN1X_ERR_BUF_TOO_SMALL;\n    for (size_t i = 0U; i < v->len; i++) {{"); }
            emit_c_decode(out, "        ", element, "&v->items[i]", spec, rctx);
            let _ = writeln!(out, "    }}\n    return ASN1X_OK;\n}}\n");
            if rctx.use_arena { emit_c_depth_decode_wrapper(out, &prefix, &ty_name, rctx.arena_type); }
        }
        other => {
            if rctx.use_arena { let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode_d(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule, size_t depth) {{\n    asn1x_err_t err = ASN1X_OK; (void)err; (void)rule; (void)depth;\n    if (depth >= ASN1X_MAX_DEPTH) return ASN1X_ERR_TOO_MANY_EXT;"); }
            else { let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK; (void)err; (void)rule;"); }
            emit_c_encode(out, "    ", other, "v", spec, rctx);
            let _ = writeln!(out, "    return ASN1X_OK;\n}}\n");
            if rctx.use_arena {
                let _ = writeln!(out, "static inline asn1x_err_t {prefix}_encode(const {ty_name} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule) {{ return {prefix}_encode_d(v, w, rule, 0U); }}\n");
                let _ = writeln!(out, "static inline asn1x_err_t {prefix}_decode_a_body({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule, {} *arena) {{\n    asn1x_err_t err = ASN1X_OK; (void)err; (void)rule; (void)arena;", rctx.arena_type);
            } else { let _ = writeln!(out, "static inline asn1x_err_t {prefix}_decode({ty_name} *v, asn1x_bitreader_t *r, asn1x_rule_t rule) {{\n    asn1x_err_t err = ASN1X_OK; (void)err; (void)rule;"); }
            emit_c_decode(out, "    ", other, "v", spec, rctx);
            let _ = writeln!(out, "    return ASN1X_OK;\n}}\n");
            if rctx.use_arena { emit_c_depth_decode_wrapper(out, &prefix, &ty_name, rctx.arena_type); }
        }
    }
}

pub fn generate_c99_header_spec(spec: &Spec) -> String {
    let module = &spec.module;
    let rec = compute_recursion_info(spec, true);
    let mut out = String::new();
    let guard = format!("ASN1X_{}_H", to_upper_snake(&module.name));
    let mod_snake = to_snake_case(&module.name);
    let arena_type = format!("asn1x_{mod_snake}_arena_t");
    let _ = writeln!(out, "/* Generated by asn1x from module `{}` (zero-alloc ISO C99). */\n#ifndef {guard}\n#define {guard}\n\n#include \"asn1x_per.h\"\n", module.name);
    if !rec.has_recursion {
        let dummy = CRecCtx { owner: "", rec: &rec, use_arena: false, arena_type: "" };
        let order = rec.topo_order();
        for &idx in &order { emit_c_assign_type(&mut out, &module.assignments[idx], spec, &dummy); }
        for &idx in &order { emit_c_assign_funcs(&mut out, &module.assignments[idx], spec, &dummy); }
        let _ = writeln!(out, "#endif /* {guard} */");
        return out;
    }
    let _ = writeln!(out, "#ifndef ASN1X_MAX_DEPTH\n#define ASN1X_MAX_DEPTH 32U\n#endif\n");
    for target in &rec.recursive_targets { let up = to_upper_snake(target); let _ = writeln!(out, "#ifndef ASN1X_POOL_{up}\n#define ASN1X_POOL_{up} 64U\n#endif"); }
    let _ = writeln!(out);
    let order = rec.topo_order();
    for &idx in &order {
        let a = &module.assignments[idx];
        let pfx = to_pascal_case(&a.name);
        match &a.ty {
            TypeExpr::Sequence { extensions, .. } | TypeExpr::Set { extensions, .. } => {
                for (i, ext) in extensions.iter().enumerate() { if let ExtItem::Group(_) = ext { let _ = writeln!(out, "typedef struct {pfx}_ext{i}_s {pfx}_ext{i}_t;"); } }
                let _ = writeln!(out, "typedef struct {pfx}_s {pfx}_t;");
            }
            TypeExpr::Choice { .. } | TypeExpr::SequenceOf { .. } | TypeExpr::SetOf { .. } => { let _ = writeln!(out, "typedef struct {pfx}_s {pfx}_t;"); }
            _ => {}
        }
    }
    let _ = writeln!(out, "typedef struct asn1x_{mod_snake}_arena_s {arena_type};\n");
    for &idx in &order { let a = &module.assignments[idx]; let rctx = CRecCtx { owner: &a.name, rec: &rec, use_arena: true, arena_type: &arena_type }; emit_c_assign_type(&mut out, a, spec, &rctx); }
    let _ = writeln!(out, "struct asn1x_{mod_snake}_arena_s {{\n    size_t depth;");
    for target in &rec.recursive_targets { let _ = writeln!(out, "    {} {}_pool[ASN1X_POOL_{}];\n    size_t {}_used;", c_type_name(target), to_snake_case(target), to_upper_snake(target), to_snake_case(target)); }
    let _ = writeln!(out, "}};\n\nstatic inline void asn1x_{mod_snake}_arena_reset({arena_type} *a) {{\n    a->depth = 0U;");
    for target in &rec.recursive_targets { let _ = writeln!(out, "    a->{}_used = 0U;", to_snake_case(target)); }
    let _ = writeln!(out, "}}\n");
    for &idx in &order {
        let a = &module.assignments[idx];
        let (pfx, ty) = (to_pascal_case(&a.name), c_type_name(&a.name));
        if let TypeExpr::Sequence { extensions, .. } | TypeExpr::Set { extensions, .. } = &a.ty {
            for (i, ext) in extensions.iter().enumerate() { if let ExtItem::Group(_) = ext { let _ = writeln!(out, "static inline asn1x_err_t {pfx}_ext{i}_encode_d(const {pfx}_ext{i}_t *v, asn1x_bitwriter_t *w, asn1x_rule_t rule, size_t depth);\nstatic inline asn1x_err_t {pfx}_ext{i}_decode_a({pfx}_ext{i}_t *v, asn1x_bitreader_t *r, asn1x_rule_t rule, {arena_type} *arena);"); } }
        }
        let _ = writeln!(out, "static inline asn1x_err_t {pfx}_encode_d(const {ty} *v, asn1x_bitwriter_t *w, asn1x_rule_t rule, size_t depth);\nstatic inline asn1x_err_t {pfx}_decode_a({ty} *v, asn1x_bitreader_t *r, asn1x_rule_t rule, {arena_type} *arena);");
    }
    let _ = writeln!(out);
    for &idx in &order { let a = &module.assignments[idx]; let rctx = CRecCtx { owner: &a.name, rec: &rec, use_arena: true, arena_type: &arena_type }; emit_c_assign_funcs(&mut out, a, spec, &rctx); }
    let _ = writeln!(out, "#endif /* {guard} */");
    out
}

pub fn generate_c99_header(module: &Module) -> String {
    let spec = Spec { module: module.clone(), classes: Vec::new(), objects: Vec::new(), object_sets: Vec::new() };
    generate_c99_header_spec(&spec)
}
