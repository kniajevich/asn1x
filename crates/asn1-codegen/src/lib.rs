//! Rust and zero-allocation ISO C99 code generators (UPER / APER / COER).

pub mod c99;
pub mod c99_oer;
pub mod oer;
pub use c99::generate_c99_header;
pub use c99_oer::generate_c99_oer_header;
pub use oer::generate_rust_oer;

use asn1_ast::{
    Assignment, DefaultValue, ExtItem, Field, IntRange, Module, NamedNumber, ObjectFieldVal,
    ObjectSetEntry, Spec, TypeExpr,
};
use std::collections::{HashMap, HashSet};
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

fn resolve_object_set_entries(
    spec: &Spec,
    object_set: &str,
    key_field: &str,
    val_field: &str,
) -> Vec<ResolvedOpenEntry> {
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

/// Strongly-connected-component recursion metadata shared by Rust and C99 codegens.
pub(crate) struct RecursionInfo {
    index_by_name: HashMap<String, usize>,
    scc_id: Vec<usize>,
    is_cyclic_scc: Vec<bool>,
    pub(crate) has_recursion: bool,
    pub(crate) recursive_targets: Vec<String>,
    adj: Vec<Vec<usize>>,
}

impl RecursionInfo {
    pub(crate) fn in_same_scc(&self, owner: &str, target: &str) -> bool {
        let (Some(&u), Some(&v)) = (self.index_by_name.get(owner), self.index_by_name.get(target)) else {
            return false;
        };
        self.scc_id[u] == self.scc_id[v] && self.is_cyclic_scc[self.scc_id[u]]
    }

    /// Deterministic topological order over non-cyclic (by-value) dependencies: deps before owners.
    pub(crate) fn topo_order(&self) -> Vec<usize> {
        let n = self.adj.len();
        let mut state = vec![0u8; n];
        let mut order = Vec::with_capacity(n);
        fn dfs(u: usize, adj: &[Vec<usize>], scc_id: &[usize], is_cyc: &[bool], state: &mut [u8], order: &mut Vec<usize>) {
            if state[u] != 0 { return; }
            state[u] = 1;
            for &v in &adj[u] {
                if scc_id[u] == scc_id[v] && is_cyc[scc_id[u]] { continue; }
                dfs(v, adj, scc_id, is_cyc, state, order);
            }
            state[u] = 2;
            order.push(u);
        }
        for i in 0..n {
            dfs(i, &self.adj, &self.scc_id, &self.is_cyclic_scc, &mut state, &mut order);
        }
        order
    }
}

fn collect_deps_from_type(
    ty: &TypeExpr,
    spec: &Spec,
    name_to_idx: &HashMap<String, usize>,
    include_seq_of: bool,
    out: &mut Vec<usize>,
) {
    match ty {
        TypeExpr::Reference(r) => {
            if let Some(&idx) = name_to_idx.get(r) {
                if !out.contains(&idx) { out.push(idx); }
            }
        }
        TypeExpr::Sequence { fields, extensions, .. }
        | TypeExpr::Set { fields, extensions, .. }
        | TypeExpr::Choice { alternatives: fields, extensions, .. } => {
            for f in fields {
                if let TypeExpr::OpenType { class_name, field_name, object_set: Some(os_name), at_field: Some(at_nm) } = &f.ty {
                    if matches!(resolve_open_type_field(spec, class_name, field_name), Some(None)) {
                        if let Some(key_f) = fields.iter().find(|sf| sf.name == *at_nm) {
                            let kcf = match &key_f.ty {
                                TypeExpr::OpenType { field_name: kfn, .. } => kfn.as_str(),
                                _ => at_nm.as_str(),
                            };
                            for e in resolve_object_set_entries(spec, os_name, kcf, field_name) {
                                collect_deps_from_type(&e.ty, spec, name_to_idx, include_seq_of, out);
                            }
                        }
                    } else if let Some(Some(fixed)) = resolve_open_type_field(spec, class_name, field_name) {
                        collect_deps_from_type(fixed, spec, name_to_idx, include_seq_of, out);
                    }
                } else {
                    collect_deps_from_type(&f.ty, spec, name_to_idx, include_seq_of, out);
                }
            }
            for ext in extensions {
                match ext {
                    ExtItem::Single(f) => collect_deps_from_type(&f.ty, spec, name_to_idx, include_seq_of, out),
                    ExtItem::Group(gf) => {
                        for f in gf { collect_deps_from_type(&f.ty, spec, name_to_idx, include_seq_of, out); }
                    }
                }
            }
        }
        TypeExpr::SequenceOf { element, .. } | TypeExpr::SetOf { element, .. } => {
            if include_seq_of {
                collect_deps_from_type(element, spec, name_to_idx, include_seq_of, out);
            }
        }
        TypeExpr::Containing { inner, .. } => {
            collect_deps_from_type(inner, spec, name_to_idx, include_seq_of, out);
        }
        TypeExpr::OpenType { class_name, field_name, .. } => {
            if let Some(Some(fixed)) = resolve_open_type_field(spec, class_name, field_name) {
                collect_deps_from_type(fixed, spec, name_to_idx, include_seq_of, out);
            }
        }
        _ => {}
    }
}

pub(crate) fn compute_recursion_info(spec: &Spec, include_seq_of: bool) -> RecursionInfo {
    let assigns = &spec.module.assignments;
    let n = assigns.len();
    let mut index_by_name = HashMap::with_capacity(n);
    for (i, a) in assigns.iter().enumerate() {
        index_by_name.insert(a.name.clone(), i);
    }
    let mut adj = vec![Vec::new(); n];
    for (i, a) in assigns.iter().enumerate() {
        collect_deps_from_type(&a.ty, spec, &index_by_name, include_seq_of, &mut adj[i]);
    }

    // Tarjan's SCC algorithm.
    struct Tarjan<'a> {
        adj: &'a [Vec<usize>],
        index: usize,
        indices: Vec<Option<usize>>,
        lowlink: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        scc_id: Vec<usize>,
        scc_sizes: Vec<usize>,
    }
    impl<'a> Tarjan<'a> {
        fn strongconnect(&mut self, v: usize) {
            self.indices[v] = Some(self.index);
            self.lowlink[v] = self.index;
            self.index += 1;
            self.stack.push(v);
            self.on_stack[v] = true;
            for &w in &self.adj[v] {
                if self.indices[w].is_none() {
                    self.strongconnect(w);
                    self.lowlink[v] = self.lowlink[v].min(self.lowlink[w]);
                } else if self.on_stack[w] {
                    self.lowlink[v] = self.lowlink[v].min(self.indices[w].unwrap());
                }
            }
            if self.lowlink[v] == self.indices[v].unwrap() {
                let sid = self.scc_sizes.len();
                let mut sz = 0usize;
                loop {
                    let w = self.stack.pop().unwrap();
                    self.on_stack[w] = false;
                    self.scc_id[w] = sid;
                    sz += 1;
                    if w == v { break; }
                }
                self.scc_sizes.push(sz);
            }
        }
    }
    let mut tj = Tarjan {
        adj: &adj,
        index: 0,
        indices: vec![None; n],
        lowlink: vec![0; n],
        on_stack: vec![false; n],
        stack: Vec::new(),
        scc_id: vec![0; n],
        scc_sizes: Vec::new(),
    };
    for v in 0..n {
        if tj.indices[v].is_none() { tj.strongconnect(v); }
    }
    let mut is_cyclic_scc = vec![false; tj.scc_sizes.len()];
    for u in 0..n {
        let sid = tj.scc_id[u];
        if tj.scc_sizes[sid] > 1 || adj[u].contains(&u) {
            is_cyclic_scc[sid] = true;
        }
    }
    let has_recursion = is_cyclic_scc.iter().any(|&c| c);
    let mut targets_set = HashSet::new();
    let mut recursive_targets = Vec::new();
    for u in 0..n {
        for &v in &adj[u] {
            if tj.scc_id[u] == tj.scc_id[v] && is_cyclic_scc[tj.scc_id[u]] {
                let nm = &assigns[v].name;
                if targets_set.insert(nm.clone()) {
                    recursive_targets.push(nm.clone());
                }
            }
        }
    }
    RecursionInfo {
        index_by_name,
        scc_id: tj.scc_id,
        is_cyclic_scc,
        has_recursion,
        recursive_targets,
        adj,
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

fn resolve_effective_type<'a>(ty: &'a TypeExpr, spec: &'a Spec) -> &'a TypeExpr {
    match ty {
        TypeExpr::OpenType { class_name, field_name, .. } => {
            if let Some(Some(fixed)) = resolve_open_type_field(spec, class_name, field_name) {
                fixed
            } else {
                ty
            }
        }
        _ => ty,
    }
}

fn rust_type(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Boolean => "bool".to_owned(),
        TypeExpr::Null => "()".to_owned(),
        TypeExpr::Integer { .. } => "i128".to_owned(),
        TypeExpr::Enumerated { .. } => "u128".to_owned(),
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

fn size_constraint_expr(size: &Option<IntRange>) -> String {
    match size {
        Some(r) => format!("Some(SizeConstraint {{ min: {}, max: {}, extensible: {} }})", r.min, r.max, r.extensible),
        None => "None".to_owned(),
    }
}

fn emit_len_check(var: &str, sc: &IntRange) -> String {
    if sc.min == 0 {
        format!("if {var} > {} {{ return Err(CodecError::ValueOutOfRange); }}", sc.max)
    } else if sc.min == sc.max {
        format!("if {var} != {} {{ return Err(CodecError::ValueOutOfRange); }}", sc.min)
    } else {
        format!("if {var} < {} || {var} > {} {{ return Err(CodecError::ValueOutOfRange); }}", sc.min, sc.max)
    }
}

fn rust_byte_slice(alpha: &[u8]) -> String {
    let items: Vec<String> = alpha.iter().map(|b| format!("0x{b:02x}u8")).collect();
    format!("&[{}]", items.join(", "))
}

fn string_cap_expr(size: &Option<IntRange>) -> usize {
    match size {
        Some(r) if !r.extensible && r.max >= 0 => r.max as usize,
        Some(r) if r.max >= 0 => (r.max as usize).max(2048),
        _ => 65_536,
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

fn key_match_pat(kv: &ObjectFieldVal, key_ty: &TypeExpr, spec: &Spec) -> String {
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
            TypeExpr::Enumerated { items, .. } => {
                let sorted = sorted_enum_items(items);
                let idx = sorted.iter().position(|(n, _)| n == ident).unwrap_or(0);
                format!("{idx}u128")
            }
            TypeExpr::Integer { named, .. } => {
                let v = resolve_named_value(named, ident).unwrap_or(0);
                format!("{v}i128")
            }
            TypeExpr::Reference(rname) => match find_assignment(&spec.module.assignments, rname).map(|a| &a.ty) {
                Some(TypeExpr::Enumerated { .. }) => format!("{}::{}", to_pascal_case(rname), to_pascal_case(ident)),
                Some(TypeExpr::Integer { named, .. }) => {
                    let v = resolve_named_value(named, ident).unwrap_or(0);
                    format!("{}({v}i128)", to_pascal_case(rname))
                }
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

fn rust_default_expr(ty: &TypeExpr, def: &DefaultValue, assignments: &[Assignment]) -> String {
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
            TypeExpr::Enumerated { items, .. } => {
                let sorted = sorted_enum_items(items);
                let idx = sorted.iter().position(|(n, _)| n == ident).unwrap_or(0);
                format!("{idx}u128")
            }
            TypeExpr::Integer { named, .. } => {
                let v = resolve_named_value(named, ident).unwrap_or(0);
                format!("{v}i128")
            }
            TypeExpr::Reference(rname) => match find_assignment(assignments, rname).map(|a| &a.ty) {
                Some(TypeExpr::Enumerated { .. }) => format!("{}::{}", to_pascal_case(rname), to_pascal_case(ident)),
                Some(TypeExpr::Integer { named, .. }) => {
                    let v = resolve_named_value(named, ident).unwrap_or(0);
                    format!("{}({v}i128)", to_pascal_case(rname))
                }
                _ => format!("{}::{}", to_pascal_case(rname), to_pascal_case(ident)),
            },
            _ => to_pascal_case(ident),
        },
    }
}

fn rust_default_eq_expr(val_expr: &str, ty: &TypeExpr, def: &DefaultValue, assignments: &[Assignment]) -> String {
    match def {
        DefaultValue::Str(s) => format!("{val_expr}.as_str() == {s:?}"),
        DefaultValue::Null => "true".to_owned(),
        _ => format!("{val_expr} == {}", rust_default_expr(ty, def, assignments)),
    }
}

fn rust_visible_check(bytes_expr: &str) -> String {
    format!("{bytes_expr}.iter().all(|&b| (0x20u8..=0x7eu8).contains(&b))")
}

fn rust_printable_check(bytes_expr: &str) -> String {
    format!("{bytes_expr}.iter().all(|&b| matches!(b, 0x20u8 | 0x27u8 | 0x28u8 | 0x29u8 | 0x2bu8 | 0x2cu8 | 0x2du8 | 0x2eu8 | 0x2fu8 | 0x30u8..=0x39u8 | 0x3au8 | 0x3du8 | 0x3fu8 | 0x41u8..=0x5au8 | 0x61u8..=0x7au8))")
}

fn emit_encode(out: &mut String, indent: &str, ty: &TypeExpr, val_ref: &str, spec: &Spec, rctx: &RecCtx<'_>) {
    match ty {
        TypeExpr::Boolean => { let _ = writeln!(out, "{indent}w.write_bit(*{val_ref})?;"); }
        TypeExpr::Null => { let _ = writeln!(out, "{indent}let _ = {val_ref};"); }
        TypeExpr::Integer { range: Some(r), .. } => {
            if r.extensible { let _ = writeln!(out, "{indent}w.write_extensible_constrained_int(rule, *{val_ref}, {}, {})?;", r.min, r.max); }
            else { let _ = writeln!(out, "{indent}w.write_constrained_int(rule, *{val_ref}, {}, {})?;", r.min, r.max); }
        }
        TypeExpr::Integer { range: None, .. } => { let _ = writeln!(out, "{indent}w.write_unconstrained_int(rule, *{val_ref})?;"); }
        TypeExpr::OctetString { size } => { let _ = writeln!(out, "{indent}w.write_octet_string(rule, ({val_ref}).as_slice(), {})?;", size_constraint_expr(size)); }
        TypeExpr::BitString { size, named } => { let _ = writeln!(out, "{indent}w.write_bit_string(rule, ({val_ref}).0.as_slice(), ({val_ref}).1, {}, {})?;", size_constraint_expr(size), !named.is_empty()); }
        TypeExpr::Ia5String { size, from: None } => { let _ = writeln!(out, "{indent}w.write_ia5_string(rule, ({val_ref}).as_bytes(), {})?;", size_constraint_expr(size)); }
        TypeExpr::Ia5String { size, from: Some(alpha) } => { let _ = writeln!(out, "{indent}w.write_permitted_string(rule, ({val_ref}).as_bytes(), {}, {})?;", rust_byte_slice(alpha), size_constraint_expr(size)); }
        TypeExpr::VisibleString { size, from: None } => {
            let _ = writeln!(out, "{indent}if !({}) {{ return Err(CodecError::ValueOutOfRange); }}", rust_visible_check(&format!("({val_ref}).as_bytes()")));
            let _ = writeln!(out, "{indent}w.write_ia5_string(rule, ({val_ref}).as_bytes(), {})?;", size_constraint_expr(size));
        }
        TypeExpr::VisibleString { size, from: Some(alpha) } => {
            let _ = writeln!(out, "{indent}if !({}) {{ return Err(CodecError::ValueOutOfRange); }}", rust_visible_check(&format!("({val_ref}).as_bytes()")));
            let _ = writeln!(out, "{indent}w.write_permitted_string(rule, ({val_ref}).as_bytes(), {}, {})?;", rust_byte_slice(alpha), size_constraint_expr(size));
        }
        TypeExpr::PrintableString { size, from: None } => {
            let _ = writeln!(out, "{indent}if !({}) {{ return Err(CodecError::ValueOutOfRange); }}", rust_printable_check(&format!("({val_ref}).as_bytes()")));
            let _ = writeln!(out, "{indent}w.write_ia5_string(rule, ({val_ref}).as_bytes(), {})?;", size_constraint_expr(size));
        }
        TypeExpr::PrintableString { size, from: Some(alpha) } => {
            let _ = writeln!(out, "{indent}if !({}) {{ return Err(CodecError::ValueOutOfRange); }}", rust_printable_check(&format!("({val_ref}).as_bytes()")));
            let _ = writeln!(out, "{indent}w.write_permitted_string(rule, ({val_ref}).as_bytes(), {}, {})?;", rust_byte_slice(alpha), size_constraint_expr(size));
        }
        TypeExpr::NumericString { size, from: None } => { let _ = writeln!(out, "{indent}w.write_numeric_string(rule, ({val_ref}).as_bytes(), {})?;", size_constraint_expr(size)); }
        TypeExpr::NumericString { size, from: Some(alpha) } => { let _ = writeln!(out, "{indent}w.write_permitted_string(rule, ({val_ref}).as_bytes(), {}, {})?;", rust_byte_slice(alpha), size_constraint_expr(size)); }
        TypeExpr::Utf8String { .. } => { let _ = writeln!(out, "{indent}w.write_utf8_string(rule, ({val_ref}).as_str())?;"); }
        TypeExpr::SequenceOf { size, element } | TypeExpr::SetOf { size, element } => {
            let _ = writeln!(out, "{indent}w.write_sequence_of_len(rule, ({val_ref}).len(), {})?;", size_constraint_expr(size));
            let _ = writeln!(out, "{indent}for item in ({val_ref}).iter() {{");
            emit_encode(out, &format!("{indent}    "), element, "item", spec, &rctx.with_seq_of(true));
            let _ = writeln!(out, "{indent}}}");
        }
        TypeExpr::Containing { is_bit_string, size, inner } => {
            let _ = writeln!(out, "{indent}{{");
            let _ = writeln!(out, "{indent}    let mut _cb = vec![0u8; 4096]; let mut _cw = BitWriter::new(&mut _cb);");
            let _ = writeln!(out, "{indent}    {{ let w = &mut _cw;");
            emit_encode(out, &format!("{indent}        "), inner, val_ref, spec, rctx);
            let _ = writeln!(out, "{indent}    }}");
            let _ = writeln!(out, "{indent}    let _cbytes = _cw.finish()?;");
            if *is_bit_string {
                let _ = writeln!(out, "{indent}    w.write_bit_string(rule, _cbytes, _cbytes.len() * 8, {}, false)?;", size_constraint_expr(size));
            } else {
                let _ = writeln!(out, "{indent}    w.write_octet_string(rule, _cbytes, {})?;", size_constraint_expr(size));
            }
            let _ = writeln!(out, "{indent}}}");
        }
        TypeExpr::OpenType { class_name, field_name, .. } => {
            if let Some(Some(fixed)) = resolve_open_type_field(spec, class_name, field_name) {
                emit_encode(out, indent, fixed, val_ref, spec, rctx);
            } else {
                let _ = writeln!(out, "{indent}w.write_open_type(rule, ({val_ref}).as_slice())?;");
            }
        }
        TypeExpr::Reference(_) => {
            if rctx.use_depth {
                let _ = writeln!(out, "{indent}({val_ref}).encode_d(w, rule, _depth + 1)?;");
            } else {
                let _ = writeln!(out, "{indent}({val_ref}).encode(w, rule)?;");
            }
        }
        _ => { let _ = writeln!(out, "{indent}return Err(CodecError::UnsupportedExtension);"); }
    }
}

fn emit_decode_expr(ty: &TypeExpr, spec: &Spec, rctx: &RecCtx<'_>) -> String {
    match ty {
        TypeExpr::Boolean => "r.read_bit()?".to_owned(),
        TypeExpr::Null => "()".to_owned(),
        TypeExpr::Integer { range: Some(r), .. } => {
            if r.extensible { format!("r.read_extensible_constrained_int(rule, {}, {})?", r.min, r.max) }
            else { format!("r.read_constrained_int(rule, {}, {})?", r.min, r.max) }
        }
        TypeExpr::Integer { range: None, .. } => "r.read_unconstrained_int(rule)?".to_owned(),
        TypeExpr::OctetString { size } => match size {
            None => "{ let mut _buf = Vec::new(); loop { let (_ch, _more) = r.read_length_fragment(rule)?; let _st = _buf.len(); _buf.resize(_st + _ch, 0u8); r.read_bytes_raw(&mut _buf[_st..])?; if !_more { break; } } _buf }".to_owned(),
            Some(sc) if !sc.extensible && sc.max >= 65_536 => format!(
                "{{ let mut _buf = Vec::new(); loop {{ let (_ch, _more) = r.read_length_fragment(rule)?; let _st = _buf.len(); _buf.resize(_st + _ch, 0u8); r.read_bytes_raw(&mut _buf[_st..])?; if !_more {{ break; }} }} {} _buf }}",
                emit_len_check("_buf.len()", sc)
            ),
            Some(sc) if sc.extensible => format!(
                "{{ if r.read_bit()? {{ let mut _buf = Vec::new(); loop {{ let (_ch, _more) = r.read_length_fragment(rule)?; let _st = _buf.len(); _buf.resize(_st + _ch, 0u8); r.read_bytes_raw(&mut _buf[_st..])?; if !_more {{ break; }} }} _buf }} else {{ let _hdr = r.read_octet_string_header(rule, Some(SizeConstraint {{ min: {}, max: {}, extensible: false }}))?; let mut _buf = vec![0u8; _hdr.len]; r.read_octet_string_body(_hdr, &mut _buf)?; _buf }} }}",
                sc.min, sc.max
            ),
            _ => format!("{{ let _hdr = r.read_octet_string_header(rule, {})?; let mut _buf = vec![0u8; _hdr.len]; r.read_octet_string_body(_hdr, &mut _buf)?; _buf }}", size_constraint_expr(size)),
        },
        TypeExpr::BitString { size, .. } => match size {
            None => "{ let mut _buf = Vec::new(); let mut _bl = 0usize; loop { let (_ch, _more) = r.read_length_fragment(rule)?; let _bo = _bl / 8; if _more { let _cb = _ch / 8; _buf.resize(_bo + _cb, 0u8); r.read_bytes_raw(&mut _buf[_bo.._bo + _cb])?; _bl += _ch; } else { let _need = (_ch + 7) / 8; _buf.resize(_bo + _need, 0u8); r.read_bits_slice(&mut _buf[_bo..], _ch)?; _bl += _ch; break; } } (_buf, _bl) }".to_owned(),
            Some(sc) if !sc.extensible && sc.max >= 65_536 => format!(
                "{{ let mut _buf = Vec::new(); let mut _bl = 0usize; loop {{ let (_ch, _more) = r.read_length_fragment(rule)?; let _bo = _bl / 8; if _more {{ let _cb = _ch / 8; _buf.resize(_bo + _cb, 0u8); r.read_bytes_raw(&mut _buf[_bo.._bo + _cb])?; _bl += _ch; }} else {{ let _need = (_ch + 7) / 8; _buf.resize(_bo + _need, 0u8); r.read_bits_slice(&mut _buf[_bo..], _ch)?; _bl += _ch; break; }} }} {} (_buf, _bl) }}",
                emit_len_check("_bl", sc)
            ),
            Some(sc) if sc.extensible => format!(
                "{{ if r.read_bit()? {{ let mut _buf = Vec::new(); let mut _bl = 0usize; loop {{ let (_ch, _more) = r.read_length_fragment(rule)?; let _bo = _bl / 8; if _more {{ let _cb = _ch / 8; _buf.resize(_bo + _cb, 0u8); r.read_bytes_raw(&mut _buf[_bo.._bo + _cb])?; _bl += _ch; }} else {{ let _need = (_ch + 7) / 8; _buf.resize(_bo + _need, 0u8); r.read_bits_slice(&mut _buf[_bo..], _ch)?; _bl += _ch; break; }} }} (_buf, _bl) }} else {{ let _hdr = r.read_bit_string_header(rule, Some(SizeConstraint {{ min: {}, max: {}, extensible: false }}))?; let mut _buf = vec![0u8; _hdr.byte_len]; r.read_bit_string_body(_hdr, &mut _buf)?; (_buf, _hdr.bit_len) }} }}",
                sc.min, sc.max
            ),
            _ => format!("{{ let _hdr = r.read_bit_string_header(rule, {})?; let mut _buf = vec![0u8; _hdr.byte_len]; r.read_bit_string_body(_hdr, &mut _buf)?; (_buf, _hdr.bit_len) }}", size_constraint_expr(size)),
        },
        TypeExpr::Ia5String { size, from: None } => format!("{{ let _hdr = r.read_ia5_string_header(rule, {})?; let mut _buf = vec![0u8; _hdr.len]; r.read_ia5_string_body(rule, _hdr, &mut _buf)?; String::from_utf8(_buf).map_err(|_| CodecError::NonCanonicalEncoding)? }}", size_constraint_expr(size)),
        TypeExpr::Ia5String { size, from: Some(alpha) } => format!("{{ let mut _buf = vec![0u8; {}]; let _n = r.read_permitted_string_into(rule, {}, {}, &mut _buf)?; _buf.truncate(_n); String::from_utf8(_buf).map_err(|_| CodecError::NonCanonicalEncoding)? }}", string_cap_expr(size), rust_byte_slice(alpha), size_constraint_expr(size)),
        TypeExpr::VisibleString { size, from: None } => format!("{{ let _hdr = r.read_ia5_string_header(rule, {})?; let mut _buf = vec![0u8; _hdr.len]; r.read_ia5_string_body(rule, _hdr, &mut _buf)?; if !({}) {{ return Err(CodecError::NonCanonicalEncoding); }} String::from_utf8(_buf).map_err(|_| CodecError::NonCanonicalEncoding)? }}", size_constraint_expr(size), rust_visible_check("_buf")),
        TypeExpr::VisibleString { size, from: Some(alpha) } => format!("{{ let mut _buf = vec![0u8; {}]; let _n = r.read_permitted_string_into(rule, {}, {}, &mut _buf)?; _buf.truncate(_n); if !({}) {{ return Err(CodecError::NonCanonicalEncoding); }} String::from_utf8(_buf).map_err(|_| CodecError::NonCanonicalEncoding)? }}", string_cap_expr(size), rust_byte_slice(alpha), size_constraint_expr(size), rust_visible_check("_buf")),
        TypeExpr::PrintableString { size, from: None } => format!("{{ let _hdr = r.read_ia5_string_header(rule, {})?; let mut _buf = vec![0u8; _hdr.len]; r.read_ia5_string_body(rule, _hdr, &mut _buf)?; if !({}) {{ return Err(CodecError::NonCanonicalEncoding); }} String::from_utf8(_buf).map_err(|_| CodecError::NonCanonicalEncoding)? }}", size_constraint_expr(size), rust_printable_check("_buf")),
        TypeExpr::PrintableString { size, from: Some(alpha) } => format!("{{ let mut _buf = vec![0u8; {}]; let _n = r.read_permitted_string_into(rule, {}, {}, &mut _buf)?; _buf.truncate(_n); if !({}) {{ return Err(CodecError::NonCanonicalEncoding); }} String::from_utf8(_buf).map_err(|_| CodecError::NonCanonicalEncoding)? }}", string_cap_expr(size), rust_byte_slice(alpha), size_constraint_expr(size), rust_printable_check("_buf")),
        TypeExpr::NumericString { size, from: None } => format!("{{ let mut _buf = vec![0u8; {}]; let _n = r.read_numeric_string_into(rule, {}, &mut _buf)?; _buf.truncate(_n); String::from_utf8(_buf).map_err(|_| CodecError::NonCanonicalEncoding)? }}", string_cap_expr(size), size_constraint_expr(size)),
        TypeExpr::NumericString { size, from: Some(alpha) } => format!("{{ let mut _buf = vec![0u8; {}]; let _n = r.read_permitted_string_into(rule, {}, {}, &mut _buf)?; _buf.truncate(_n); String::from_utf8(_buf).map_err(|_| CodecError::NonCanonicalEncoding)? }}", string_cap_expr(size), rust_byte_slice(alpha), size_constraint_expr(size)),
        TypeExpr::Utf8String { .. } => "{ let mut _buf = Vec::new(); loop { let (_ch, _more) = r.read_length_fragment(rule)?; let _st = _buf.len(); _buf.resize(_st + _ch, 0u8); r.read_bytes_raw(&mut _buf[_st..])?; if !_more { break; } } String::from_utf8(_buf).map_err(|_| CodecError::NonCanonicalEncoding)? }".to_owned(),
        TypeExpr::SequenceOf { size, element } | TypeExpr::SetOf { size, element } => format!("{{ let _len = r.read_sequence_of_len(rule, {})?; let mut _items = Vec::with_capacity(_len); for _ in 0.._len {{ _items.push({}); }} _items }}", size_constraint_expr(size), emit_decode_expr(element, spec, &rctx.with_seq_of(true))),
        TypeExpr::Containing { is_bit_string, size, inner } => {
            let raw_dec = if *is_bit_string {
                emit_decode_expr(&TypeExpr::BitString { size: size.clone(), named: Vec::new() }, spec, rctx)
            } else {
                emit_decode_expr(&TypeExpr::OctetString { size: size.clone() }, spec, rctx)
            };
            let bytes_expr = if *is_bit_string { "_raw.0" } else { "_raw" };
            format!("{{ let _raw = {raw_dec}; let mut _cr = BitReader::new(&{bytes_expr}); let r = &mut _cr; {} }}", emit_decode_expr(inner, spec, rctx))
        }
        TypeExpr::OpenType { class_name, field_name, .. } => {
            if let Some(Some(fixed)) = resolve_open_type_field(spec, class_name, field_name) {
                emit_decode_expr(fixed, spec, rctx)
            } else {
                "{ let mut _ob = Vec::new(); loop { let (_ch, _more) = r.read_length_fragment(rule)?; let _st = _ob.len(); _ob.resize(_st + _ch, 0u8); r.read_bytes_raw(&mut _ob[_st..])?; if !_more { break; } } _ob }".to_owned()
            }
        }
        TypeExpr::Reference(name) => {
            let call = if rctx.use_depth {
                format!("{}::decode_d(r, rule, _depth + 1)?", to_pascal_case(name))
            } else {
                format!("{}::decode(r, rule)?", to_pascal_case(name))
            };
            if rctx.needs_box(name) { format!("Box::new({call})") } else { call }
        }
        _ => "return Err(CodecError::UnsupportedExtension)".to_owned(),
    }
}

fn emit_open_type_enum(
    out: &mut String,
    enum_name: &str,
    key_ty: &TypeExpr,
    entries: &[ResolvedOpenEntry],
    spec: &Spec,
    rctx: &RecCtx<'_>,
) {
    let key_rs = rust_type_spec(key_ty, spec, None, rctx);
    let _ = writeln!(out, "#[derive(Debug, Clone, PartialEq, Eq)]\npub enum {enum_name} {{");
    for e in entries {
        if matches!(e.ty, TypeExpr::Null) {
            let _ = writeln!(out, "    {},", e.variant);
        } else {
            let _ = writeln!(out, "    {}({}),", e.variant, rust_type_spec(&e.ty, spec, None, rctx));
        }
    }
    let _ = writeln!(out, "    Unknown(Vec<u8>),");
    let _ = writeln!(out, "}}\nimpl {enum_name} {{");
    let enc_sig = if rctx.use_depth { "encode_for_d" } else { "encode_for" };
    let dec_sig = if rctx.use_depth { "decode_for_d" } else { "decode_for" };
    let enc_params = if rctx.use_depth {
        format!("&self, w: &mut BitWriter<'_>, rule: EncodingRule, _key: &{key_rs}, _depth: usize")
    } else {
        format!("&self, w: &mut BitWriter<'_>, rule: EncodingRule, _key: &{key_rs}")
    };
    let dec_params = if rctx.use_depth {
        format!("r: &mut BitReader<'_>, rule: EncodingRule, _key: &{key_rs}, _depth: usize")
    } else {
        format!("r: &mut BitReader<'_>, rule: EncodingRule, _key: &{key_rs}")
    };
    if rctx.use_depth {
        let _ = writeln!(out, "    pub fn encode_for(&self, w: &mut BitWriter<'_>, rule: EncodingRule, _key: &{key_rs}) -> Result<(), CodecError> {{ self.encode_for_d(w, rule, _key, 0) }}");
        let _ = writeln!(out, "    pub fn decode_for(r: &mut BitReader<'_>, rule: EncodingRule, _key: &{key_rs}) -> Result<Self, CodecError> {{ Self::decode_for_d(r, rule, _key, 0) }}");
    }
    let _ = writeln!(out, "    pub fn {enc_sig}({enc_params}) -> Result<(), CodecError> {{");
    if rctx.use_depth { let _ = writeln!(out, "        if _depth >= ASN1X_MAX_DEPTH {{ return Err(CodecError::TooManyExtensions); }}"); }
    let _ = writeln!(out, "        let mut _eb = vec![0u8; 4096]; let mut _ew = BitWriter::new(&mut _eb);");
    let _ = writeln!(out, "        match self {{");
    for e in entries {
        let pat = key_match_pat(&e.key, key_ty, spec);
        if matches!(e.ty, TypeExpr::Null) {
            let _ = writeln!(out, "            Self::{} => {{ if !matches!(_key, {pat}) {{ return Err(CodecError::ValueOutOfRange); }} }}", e.variant);
        } else {
            let _ = writeln!(out, "            Self::{}(v) => {{ if !matches!(_key, {pat}) {{ return Err(CodecError::ValueOutOfRange); }} let w = &mut _ew;", e.variant);
            emit_encode(out, "                ", &e.ty, "v", spec, rctx);
            let _ = writeln!(out, "            }}");
        }
    }
    let _ = writeln!(out, "            Self::Unknown(raw) => {{ return w.write_open_type(rule, raw.as_slice()); }}");
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "        let _bytes = _ew.finish()?; if _bytes.is_empty() {{ w.write_open_type(rule, &[0u8]) }} else {{ w.write_open_type(rule, _bytes) }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "    pub fn {dec_sig}({dec_params}) -> Result<Self, CodecError> {{");
    if rctx.use_depth { let _ = writeln!(out, "        if _depth >= ASN1X_MAX_DEPTH {{ return Err(CodecError::TooManyExtensions); }}"); }
    let _ = writeln!(out, "        let mut _ob = Vec::new(); loop {{ let (_ch, _more) = r.read_length_fragment(rule)?; let _st = _ob.len(); _ob.resize(_st + _ch, 0u8); r.read_bytes_raw(&mut _ob[_st..])?; if !_more {{ break; }} }}");
    let _ = writeln!(out, "        match _key {{");
    for e in entries {
        let pat = key_match_pat(&e.key, key_ty, spec);
        if matches!(e.ty, TypeExpr::Null) {
            let _ = writeln!(out, "            {pat} => Ok(Self::{}),", e.variant);
        } else {
            let _ = writeln!(out, "            {pat} => {{ let mut _or = BitReader::new(&_ob); let r = &mut _or; Ok(Self::{}({})) }}", e.variant, emit_decode_expr(&e.ty, spec, rctx));
        }
    }
    let _ = writeln!(out, "            _ => Ok(Self::Unknown(_ob)),");
    let _ = writeln!(out, "        }}\n    }}\n}}\n");
}

struct OpenFieldMeta {
    field_name: String,
    enum_name: String,
    key_field_name: String,
}

fn collect_open_fields(
    out: &mut String,
    ty_name: &str,
    fields: &[Field],
    spec: &Spec,
    rctx: &RecCtx<'_>,
) -> Vec<OpenFieldMeta> {
    let mut metas = Vec::new();
    for f in fields {
        if let TypeExpr::OpenType { class_name, field_name, object_set: Some(os_name), at_field: Some(at_nm) } = &f.ty {
            if matches!(resolve_open_type_field(spec, class_name, field_name), Some(None)) {
                let Some(key_f) = fields.iter().find(|sf| sf.name == *at_nm) else { continue; };
                let key_class_field = match &key_f.ty {
                    TypeExpr::OpenType { field_name: kfn, .. } => kfn.as_str(),
                    _ => at_nm.as_str(),
                };
                let entries = resolve_object_set_entries(spec, os_name, key_class_field, field_name);
                if !entries.is_empty() {
                    let enum_name = format!("{ty_name}{}", to_pascal_case(&f.name));
                    emit_open_type_enum(out, &enum_name, &key_f.ty, &entries, spec, rctx);
                    metas.push(OpenFieldMeta {
                        field_name: f.name.clone(),
                        enum_name,
                        key_field_name: at_nm.clone(),
                    });
                }
            }
        }
    }
    metas
}

fn emit_seq_struct(out: &mut String, ty_name: &str, fields: &[Field], extensible: bool, extensions: &[ExtItem], spec: &Spec, rctx: &RecCtx<'_>) {
    for (i, ext) in extensions.iter().enumerate() {
        if let ExtItem::Group(gfields) = ext {
            emit_seq_struct(out, &format!("{ty_name}Ext{i}"), gfields, false, &[], spec, rctx);
        }
    }
    let open_metas = collect_open_fields(out, ty_name, fields, spec, rctx);
    let find_meta = |fname: &str| open_metas.iter().find(|m| m.field_name == fname);
    let assignments = &spec.module.assignments;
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
        let _ = writeln!(out, "    pub fn encode(&self, w: &mut BitWriter<'_>, rule: EncodingRule) -> Result<(), CodecError> {{ self.encode_d(w, rule, 0) }}");
        let _ = writeln!(out, "    pub fn encode_d(&self, w: &mut BitWriter<'_>, rule: EncodingRule, _depth: usize) -> Result<(), CodecError> {{");
        let _ = writeln!(out, "        if _depth >= ASN1X_MAX_DEPTH {{ return Err(CodecError::TooManyExtensions); }}");
    } else {
        let _ = writeln!(out, "    pub fn encode(&self, w: &mut BitWriter<'_>, rule: EncodingRule) -> Result<(), CodecError> {{");
    }
    if extensible {
        if extensions.is_empty() {
            let _ = writeln!(out, "        w.write_bit(false)?;");
        } else {
            let checks: Vec<String> = extensions.iter().enumerate().map(|(i, e)| match e {
                ExtItem::Single(f) => format!("self.{}.is_some()", to_snake_case(&f.name)),
                ExtItem::Group(_) => format!("self.ext_{i}.is_some()"),
            }).collect();
            let _ = writeln!(out, "        let _has_ext = {};", checks.join(" || "));
            let _ = writeln!(out, "        w.write_bit(_has_ext)?;");
        }
    }
    for f in fields.iter().filter(|f| f.optional || f.default.is_some()) {
        let fname = to_snake_case(&f.name);
        if f.optional {
            let _ = writeln!(out, "        w.write_bit(self.{fname}.is_some())?;");
        } else if let Some(def) = &f.default {
            let eq = rust_default_eq_expr(&format!("self.{fname}"), &f.ty, def, assignments);
            let _ = writeln!(out, "        let _is_def_{fname} = {eq};");
            let _ = writeln!(out, "        w.write_bit(!_is_def_{fname})?;");
        }
    }
    for f in fields {
        let fname = to_snake_case(&f.name);
        if let Some(meta) = find_meta(&f.name) {
            let kname = to_snake_case(&meta.key_field_name);
            let call = if rctx.use_depth { format!("encode_for_d(w, rule, &self.{kname}, _depth + 1)?") } else { format!("encode_for(w, rule, &self.{kname})?") };
            if f.optional {
                let _ = writeln!(out, "        if let Some(v) = &self.{fname} {{ v.{call}; }}");
            } else {
                let _ = writeln!(out, "        self.{fname}.{call};");
            }
        } else if f.optional {
            let _ = writeln!(out, "        if let Some(v) = &self.{fname} {{");
            emit_encode(out, "            ", &f.ty, "v", spec, rctx);
            let _ = writeln!(out, "        }}");
        } else if f.default.is_some() {
            let _ = writeln!(out, "        if !_is_def_{fname} {{");
            emit_encode(out, "            ", &f.ty, &format!("&self.{fname}"), spec, rctx);
            let _ = writeln!(out, "        }}");
        } else { emit_encode(out, "        ", &f.ty, &format!("&self.{fname}"), spec, rctx); }
    }
    if extensible && !extensions.is_empty() {
        let ext_cnt = extensions.len();
        let _ = writeln!(out, "        if _has_ext {{");
        let _ = writeln!(out, "            w.write_normally_small_nonneg(rule, {})?;", ext_cnt - 1);
        for (i, e) in extensions.iter().enumerate() {
            let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
            let _ = writeln!(out, "            w.write_bit(self.{fnm}.is_some())?;");
        }
        for (i, e) in extensions.iter().enumerate() {
            let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
            let _ = writeln!(out, "            if let Some(v) = &self.{fnm} {{");
            let _ = writeln!(out, "                let mut _eb = [0u8; 512]; let mut _ew = BitWriter::new(&mut _eb);");
            let _ = writeln!(out, "                {{ let w = &mut _ew;");
            match e {
                ExtItem::Single(f) => emit_encode(out, "                    ", &f.ty, "v", spec, rctx),
                ExtItem::Group(_) => {
                    if rctx.use_depth {
                        let _ = writeln!(out, "                    v.encode_d(w, rule, _depth + 1)?;");
                    } else {
                        let _ = writeln!(out, "                    v.encode(w, rule)?;");
                    }
                }
            }
            let _ = writeln!(out, "                }}");
            let _ = writeln!(out, "                let _bytes = _ew.finish()?; if _bytes.is_empty() {{ w.write_open_type(rule, &[0u8])?; }} else {{ w.write_open_type(rule, _bytes)?; }}");
            let _ = writeln!(out, "            }}");
        }
        let _ = writeln!(out, "        }}");
    }
    let _ = writeln!(out, "        Ok(())\n    }}");
    if rctx.use_depth {
        let _ = writeln!(out, "    pub fn decode(r: &mut BitReader<'_>, rule: EncodingRule) -> Result<Self, CodecError> {{ Self::decode_d(r, rule, 0) }}");
        let _ = writeln!(out, "    pub fn decode_d(r: &mut BitReader<'_>, rule: EncodingRule, _depth: usize) -> Result<Self, CodecError> {{");
        let _ = writeln!(out, "        if _depth >= ASN1X_MAX_DEPTH {{ return Err(CodecError::TooManyExtensions); }}");
    } else {
        let _ = writeln!(out, "    pub fn decode(r: &mut BitReader<'_>, rule: EncodingRule) -> Result<Self, CodecError> {{");
    }
    if extensible { let _ = writeln!(out, "        let _ext_bit = r.read_bit()?;"); }
    for f in fields.iter().filter(|f| f.optional || f.default.is_some()) { let _ = writeln!(out, "        let _has_{} = r.read_bit()?;", to_snake_case(&f.name)); }
    for f in fields {
        let fname = to_snake_case(&f.name);
        let dec = if let Some(meta) = find_meta(&f.name) {
            if rctx.use_depth {
                format!("{}::decode_for_d(r, rule, &{}, _depth + 1)?", meta.enum_name, to_snake_case(&meta.key_field_name))
            } else {
                format!("{}::decode_for(r, rule, &{})?", meta.enum_name, to_snake_case(&meta.key_field_name))
            }
        } else {
            emit_decode_expr(&f.ty, spec, rctx)
        };
        if f.optional { let _ = writeln!(out, "        let {fname} = if _has_{fname} {{ Some({dec}) }} else {{ None }};"); }
        else if let Some(def) = &f.default {
            let def_expr = rust_default_expr(&f.ty, def, assignments);
            let _ = writeln!(out, "        let {fname} = if _has_{fname} {{ {dec} }} else {{ {def_expr} }};");
        }
        else { let _ = writeln!(out, "        let {fname} = {dec};"); }
    }
    for (i, e) in extensions.iter().enumerate() {
        let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
        let _ = writeln!(out, "        let mut {fnm} = None;");
    }
    if extensible {
        if extensions.is_empty() {
            let _ = writeln!(out, "        if _ext_bit {{ r.skip_sequence_extensions(rule)?; }}");
        } else {
            let _ = writeln!(out, "        if _ext_bit {{");
            let _ = writeln!(out, "            let _cm1 = r.read_normally_small_nonneg(rule)?;");
            let _ = writeln!(out, "            if _cm1 >= 128 {{ return Err(CodecError::TooManyExtensions); }}");
            let _ = writeln!(out, "            let _cnt = (_cm1 as usize) + 1;");
            let _ = writeln!(out, "            let mut _bm = 0u128;");
            let _ = writeln!(out, "            for _i in 0.._cnt {{ if r.read_bit()? {{ _bm |= 1u128 << _i; }} }}");
            let _ = writeln!(out, "            for _i in 0.._cnt {{");
            let _ = writeln!(out, "                if (_bm & (1u128 << _i)) == 0 {{ continue; }}");
            let _ = writeln!(out, "                match _i {{");
            for (i, e) in extensions.iter().enumerate() {
                let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
                let dec = match e {
                    ExtItem::Single(f) => emit_decode_expr(&f.ty, spec, rctx),
                    ExtItem::Group(_) => {
                        if rctx.use_depth {
                            format!("{ty_name}Ext{i}::decode_d(r, rule, _depth + 1)?")
                        } else {
                            format!("{ty_name}Ext{i}::decode(r, rule)?")
                        }
                    }
                };
                let _ = writeln!(out, "                    {i} => {{ let _ol = r.read_length_determinant(rule)?; let mut _ob = vec![0u8; _ol]; r.read_bytes_raw(&mut _ob)?; let mut _or = BitReader::new(&_ob); let r = &mut _or; {fnm} = Some({dec}); }}");
            }
            let _ = writeln!(out, "                    _ => r.skip_open_type(rule)?,");
            let _ = writeln!(out, "                }}\n            }}\n        }}");
        }
    }
    let _ = writeln!(out, "        Ok(Self {{");
    for f in fields { let _ = writeln!(out, "            {},", to_snake_case(&f.name)); }
    for (i, e) in extensions.iter().enumerate() {
        let fnm = match e { ExtItem::Single(f) => to_snake_case(&f.name), ExtItem::Group(_) => format!("ext_{i}") };
        let _ = writeln!(out, "            {fnm},");
    }
    let _ = writeln!(out, "        }})\n    }}\n}}\n");
}

pub fn generate_rust_types_spec(spec: &Spec) -> String {
    let module = &spec.module;
    let rust_rec = compute_recursion_info(spec, false);
    let depth_rec = compute_recursion_info(spec, true);
    let use_depth = depth_rec.has_recursion;
    let mut out = String::new();
    let _ = writeln!(out, "// Generated by asn1x from module `{}`\n#![allow(dead_code, unused_variables, unused_parens, clippy::all)]", module.name);
    let _ = writeln!(out, "use asn1_codec_core::{{BitReader, BitWriter, CodecError, EncodingRule, SizeConstraint}};\n");
    if use_depth {
        let _ = writeln!(out, "pub const ASN1X_MAX_DEPTH: usize = 32;\n");
    }
    for assign in &module.assignments {
        let ty_name = to_pascal_case(&assign.name);
        let rctx = RecCtx { owner: &assign.name, rust_rec: &rust_rec, use_depth, in_seq_of: false };
        match &assign.ty {
            TypeExpr::Sequence { fields, extensible, extensions } | TypeExpr::Set { fields, extensible, extensions } => {
                emit_seq_struct(&mut out, &ty_name, fields, *extensible, extensions, spec, &rctx);
            }
            TypeExpr::Choice { alternatives, extensible, extensions } => {
                let ext_alts = flatten_choice_extensions(extensions);
                let _ = writeln!(out, "#[derive(Debug, Clone, PartialEq, Eq)]\npub enum {ty_name} {{");
                for alt in alternatives.iter().chain(ext_alts.iter().copied()) {
                    let vname = to_pascal_case(&alt.name);
                    if matches!(alt.ty, TypeExpr::Null) { let _ = writeln!(out, "    {vname},"); } else { let _ = writeln!(out, "    {vname}({}),", rust_type_spec(&alt.ty, spec, None, &rctx)); }
                }
                if *extensible { let _ = writeln!(out, "    UnknownExtension(u128),"); }
                let last_idx = alternatives.len().saturating_sub(1) as i128;
                let _ = writeln!(out, "}}\nimpl {ty_name} {{");
                if use_depth {
                    let _ = writeln!(out, "    pub fn encode(&self, w: &mut BitWriter<'_>, rule: EncodingRule) -> Result<(), CodecError> {{ self.encode_d(w, rule, 0) }}");
                    let _ = writeln!(out, "    pub fn encode_d(&self, w: &mut BitWriter<'_>, rule: EncodingRule, _depth: usize) -> Result<(), CodecError> {{");
                    let _ = writeln!(out, "        if _depth >= ASN1X_MAX_DEPTH {{ return Err(CodecError::TooManyExtensions); }}");
                } else {
                    let _ = writeln!(out, "    pub fn encode(&self, w: &mut BitWriter<'_>, rule: EncodingRule) -> Result<(), CodecError> {{");
                }
                let _ = writeln!(out, "        match self {{");
                for (idx, alt) in alternatives.iter().enumerate() {
                    let vname = to_pascal_case(&alt.name);
                    if matches!(alt.ty, TypeExpr::Null) {
                        let _ = writeln!(out, "            Self::{vname} => {{");
                        if *extensible { let _ = writeln!(out, "                w.write_bit(false)?;"); }
                        let _ = writeln!(out, "                w.write_constrained_int(rule, {idx}, 0, {last_idx})?;\n                Ok(())\n            }}");
                    } else {
                        let _ = writeln!(out, "            Self::{vname}(v) => {{");
                        if *extensible { let _ = writeln!(out, "                w.write_bit(false)?;"); }
                        let _ = writeln!(out, "                w.write_constrained_int(rule, {idx}, 0, {last_idx})?;");
                        emit_encode(&mut out, "                ", &alt.ty, "v", spec, &rctx);
                        let _ = writeln!(out, "                Ok(())\n            }}");
                    }
                }
                for (ext_idx, alt) in ext_alts.iter().enumerate() {
                    let vname = to_pascal_case(&alt.name);
                    if matches!(alt.ty, TypeExpr::Null) { let _ = writeln!(out, "            Self::{vname} => {{"); }
                    else { let _ = writeln!(out, "            Self::{vname}(v) => {{"); }
                    let _ = writeln!(out, "                w.write_bit(true)?;");
                    let _ = writeln!(out, "                w.write_normally_small_nonneg(rule, {ext_idx})?;");
                    let _ = writeln!(out, "                let mut _eb = [0u8; 512]; let mut _ew = BitWriter::new(&mut _eb);");
                    if !matches!(alt.ty, TypeExpr::Null) {
                        let _ = writeln!(out, "                {{ let w = &mut _ew;");
                        emit_encode(&mut out, "                    ", &alt.ty, "v", spec, &rctx);
                        let _ = writeln!(out, "                }}");
                    }
                    let _ = writeln!(out, "                let _bytes = _ew.finish()?; if _bytes.is_empty() {{ w.write_open_type(rule, &[0u8])?; }} else {{ w.write_open_type(rule, _bytes)?; }}");
                    let _ = writeln!(out, "                Ok(())\n            }}");
                }
                if *extensible { let _ = writeln!(out, "            Self::UnknownExtension(_) => Err(CodecError::UnsupportedExtension),"); }
                let _ = writeln!(out, "        }}\n    }}");
                if use_depth {
                    let _ = writeln!(out, "    pub fn decode(r: &mut BitReader<'_>, rule: EncodingRule) -> Result<Self, CodecError> {{ Self::decode_d(r, rule, 0) }}");
                    let _ = writeln!(out, "    pub fn decode_d(r: &mut BitReader<'_>, rule: EncodingRule, _depth: usize) -> Result<Self, CodecError> {{");
                    let _ = writeln!(out, "        if _depth >= ASN1X_MAX_DEPTH {{ return Err(CodecError::TooManyExtensions); }}");
                } else {
                    let _ = writeln!(out, "    pub fn decode(r: &mut BitReader<'_>, rule: EncodingRule) -> Result<Self, CodecError> {{");
                }
                if *extensible {
                    let _ = writeln!(out, "        if r.read_bit()? {{");
                    let _ = writeln!(out, "            let ext_idx = r.read_normally_small_nonneg(rule)?;");
                    let _ = writeln!(out, "            return match ext_idx {{");
                    for (ext_idx, alt) in ext_alts.iter().enumerate() {
                        let vname = to_pascal_case(&alt.name);
                        if matches!(alt.ty, TypeExpr::Null) {
                            let _ = writeln!(out, "                {ext_idx} => {{ let _ol = r.read_length_determinant(rule)?; let mut _ob = vec![0u8; _ol]; r.read_bytes_raw(&mut _ob)?; Ok(Self::{vname}) }}");
                        } else {
                            let _ = writeln!(out, "                {ext_idx} => {{ let _ol = r.read_length_determinant(rule)?; let mut _ob = vec![0u8; _ol]; r.read_bytes_raw(&mut _ob)?; let mut _or = BitReader::new(&_ob); let r = &mut _or; Ok(Self::{vname}({})) }}", emit_decode_expr(&alt.ty, spec, &rctx));
                        }
                    }
                    let _ = writeln!(out, "                _ => {{ r.skip_open_type(rule)?; Ok(Self::UnknownExtension(ext_idx)) }}");
                    let _ = writeln!(out, "            }};");
                    let _ = writeln!(out, "        }}");
                }
                let _ = writeln!(out, "        match r.read_constrained_int(rule, 0, {last_idx})? {{");
                for (idx, alt) in alternatives.iter().enumerate() {
                    let vname = to_pascal_case(&alt.name);
                    if matches!(alt.ty, TypeExpr::Null) { let _ = writeln!(out, "            {idx} => Ok(Self::{vname}),"); } else { let _ = writeln!(out, "            {idx} => Ok(Self::{vname}({})),", emit_decode_expr(&alt.ty, spec, &rctx)); }
                }
                let _ = writeln!(out, "            _ => Err(CodecError::ValueOutOfRange),\n        }}\n    }}\n}}\n");
            }
            TypeExpr::Enumerated { items, extensible } => {
                let sorted = sorted_enum_items(items);
                let last_idx = sorted.len().saturating_sub(1) as i128;
                let _ = writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq)]\npub enum {ty_name} {{");
                for (name, val) in &sorted { let _ = writeln!(out, "    /// ASN.1 value {val}\n    {},", to_pascal_case(name)); }
                if *extensible { let _ = writeln!(out, "    UnknownExtension(u128),"); }
                let _ = writeln!(out, "}}\nimpl {ty_name} {{");
                if use_depth {
                    let _ = writeln!(out, "    pub fn encode_d(&self, w: &mut BitWriter<'_>, rule: EncodingRule, _depth: usize) -> Result<(), CodecError> {{ self.encode(w, rule) }}");
                    let _ = writeln!(out, "    pub fn decode_d(r: &mut BitReader<'_>, rule: EncodingRule, _depth: usize) -> Result<Self, CodecError> {{ Self::decode(r, rule) }}");
                }
                let _ = writeln!(out, "    pub fn encode(&self, w: &mut BitWriter<'_>, rule: EncodingRule) -> Result<(), CodecError> {{");
                let _ = writeln!(out, "        match self {{");
                for (idx, (name, _)) in sorted.iter().enumerate() {
                    let vname = to_pascal_case(name);
                    if *extensible { let _ = writeln!(out, "            Self::{vname} => {{ w.write_bit(false)?; w.write_constrained_int(rule, {idx}, 0, {last_idx}) }}"); }
                    else { let _ = writeln!(out, "            Self::{vname} => w.write_constrained_int(rule, {idx}, 0, {last_idx}),"); }
                }
                if *extensible { let _ = writeln!(out, "            Self::UnknownExtension(ext_idx) => {{ w.write_bit(true)?; w.write_normally_small_nonneg(rule, *ext_idx) }}"); }
                let _ = writeln!(out, "        }}\n    }}");
                let _ = writeln!(out, "    pub fn decode(r: &mut BitReader<'_>, rule: EncodingRule) -> Result<Self, CodecError> {{");
                if *extensible { let _ = writeln!(out, "        if r.read_bit()? {{ return Ok(Self::UnknownExtension(r.read_normally_small_nonneg(rule)?)); }}"); }
                let _ = writeln!(out, "        match r.read_constrained_int(rule, 0, {last_idx})? {{");
                for (idx, (name, _)) in sorted.iter().enumerate() { let _ = writeln!(out, "            {idx} => Ok(Self::{}),", to_pascal_case(name)); }
                let _ = writeln!(out, "            _ => Err(CodecError::ValueOutOfRange),\n        }}\n    }}\n}}\n");
            }
            other => {
                let _ = writeln!(out, "#[derive(Debug, Clone, PartialEq, Eq)]\npub struct {ty_name}(pub {});\nimpl {ty_name} {{", rust_type_spec(other, spec, None, &rctx));
                if use_depth {
                    let _ = writeln!(out, "    pub fn encode(&self, w: &mut BitWriter<'_>, rule: EncodingRule) -> Result<(), CodecError> {{ self.encode_d(w, rule, 0) }}");
                    let _ = writeln!(out, "    pub fn encode_d(&self, w: &mut BitWriter<'_>, rule: EncodingRule, _depth: usize) -> Result<(), CodecError> {{");
                    let _ = writeln!(out, "        if _depth >= ASN1X_MAX_DEPTH {{ return Err(CodecError::TooManyExtensions); }}");
                } else {
                    let _ = writeln!(out, "    pub fn encode(&self, w: &mut BitWriter<'_>, rule: EncodingRule) -> Result<(), CodecError> {{");
                }
                emit_encode(&mut out, "        ", other, "&self.0", spec, &rctx);
                let _ = writeln!(out, "        Ok(())\n    }}");
                if use_depth {
                    let _ = writeln!(out, "    pub fn decode(r: &mut BitReader<'_>, rule: EncodingRule) -> Result<Self, CodecError> {{ Self::decode_d(r, rule, 0) }}");
                    let _ = writeln!(out, "    pub fn decode_d(r: &mut BitReader<'_>, rule: EncodingRule, _depth: usize) -> Result<Self, CodecError> {{ if _depth >= ASN1X_MAX_DEPTH {{ return Err(CodecError::TooManyExtensions); }} Ok(Self({})) }}\n}}\n", emit_decode_expr(other, spec, &rctx));
                } else {
                    let _ = writeln!(out, "    pub fn decode(r: &mut BitReader<'_>, rule: EncodingRule) -> Result<Self, CodecError> {{ Ok(Self({})) }}\n}}\n", emit_decode_expr(other, spec, &rctx));
                }
            }
        }
    }
    out
}

pub fn generate_rust_types(module: &Module) -> String {
    let spec = Spec { module: module.clone(), classes: Vec::new(), objects: Vec::new(), object_sets: Vec::new() };
    generate_rust_types_spec(&spec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use asn1_ast::{ClassField, InfoObject, InfoObjectClass, InfoObjectSet, TaggingMode};

    #[test]
    fn emits_extension_group_and_open_type() {
        let module = Module {
            name: "ExtDemo".to_owned(),
            tagging: TaggingMode::Automatic,
            extensibility_implied: false,
            imports: Vec::new(),
            assignments: vec![Assignment {
                name: "Msg".to_owned(),
                ty: TypeExpr::Sequence {
                    extensible: true,
                    fields: vec![Field { name: "id".to_owned(), ty: TypeExpr::Integer { range: Some(IntRange { min: 0, max: 255, extensible: false }), named: Vec::new() }, optional: false, default: None }],
                    extensions: vec![
                        ExtItem::Single(Field { name: "v2Tag".to_owned(), ty: TypeExpr::Boolean, optional: true, default: None }),
                        ExtItem::Group(vec![Field { name: "gA".to_owned(), ty: TypeExpr::Boolean, optional: false, default: None }]),
                    ],
                },
            }],
        };
        let code = generate_rust_types(&module);
        assert!(code.contains("pub struct MsgExt1"));
        assert!(code.contains("write_open_type"));
        assert!(code.contains("pub v2_tag: Option<bool>"));
    }

    #[test]
    fn emits_defaults_strings_and_choice_extensions() {
        let module = Module {
            name: "Demo8".to_owned(),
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
        let code = generate_rust_types(&module);
        assert!(code.contains("let _is_def_flag = self.flag == true;"));
        assert!(code.contains("let _is_def_label = self.label.as_str() == \"ok\";"));
        assert!(code.contains("0x20u8..=0x7eu8"));
        assert!(code.contains("Self::B => {"));
        assert!(code.contains("Self::C(v) => {"));
        assert!(code.contains("write_normally_small_nonneg(rule, 1)"));
    }

    #[test]
    fn emits_numeric_from_and_set() {
        let module = Module {
            name: "Demo9".to_owned(),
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
        let code = generate_rust_types(&module);
        assert!(code.contains("write_numeric_string"));
        assert!(code.contains("read_numeric_string_into"));
        assert!(code.contains("write_permitted_string"));
        assert!(code.contains("0x30u8"));
        assert!(code.contains("pub struct BoxSet"));
        assert!(code.contains("pub struct FlagSet(pub Vec<bool>);"));
    }

    #[test]
    fn emits_fragmented_bit_string_decode() {
        let module = Module {
            name: "DemoFrag".to_owned(),
            tagging: TaggingMode::Automatic,
            extensibility_implied: false,
            imports: Vec::new(),
            assignments: vec![Assignment {
                name: "BigBits".to_owned(),
                ty: TypeExpr::BitString { size: Some(IntRange { min: 0, max: 70_000, extensible: false }), named: Vec::new() },
            }],
        };
        let code = generate_rust_types(&module);
        assert!(code.contains("read_length_fragment"));
        assert!(code.contains("if _bl > 70000"));
    }

    #[test]
    fn emits_ioc_open_type_dispatcher_and_containing() {
        let spec = Spec {
            module: Module {
                name: "Demo10".to_owned(),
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
        let code = generate_rust_types_spec(&spec);
        assert!(code.contains("pub enum ProtocolIEValue"));
        assert!(code.contains("IeCount(bool)"));
        assert!(code.contains("pub struct Wrap(pub bool);"));
    }

    #[test]
    fn emits_recursive_types_with_box_and_depth_guard() {
        let module = Module {
            name: "DemoRec".to_owned(),
            tagging: TaggingMode::Automatic,
            extensibility_implied: false,
            imports: Vec::new(),
            assignments: vec![
                Assignment {
                    name: "Node".to_owned(),
                    ty: TypeExpr::Sequence {
                        extensible: false,
                        fields: vec![
                            Field { name: "val".to_owned(), ty: TypeExpr::Integer { range: Some(IntRange { min: 0, max: 255, extensible: false }), named: Vec::new() }, optional: false, default: None },
                            Field { name: "next".to_owned(), ty: TypeExpr::Reference("Node".to_owned()), optional: true, default: None },
                        ],
                        extensions: Vec::new(),
                    },
                },
                Assignment {
                    name: "Tree".to_owned(),
                    ty: TypeExpr::Sequence {
                        extensible: false,
                        fields: vec![
                            Field { name: "kids".to_owned(), ty: TypeExpr::SequenceOf { size: None, element: Box::new(TypeExpr::Reference("Tree".to_owned())) }, optional: false, default: None },
                        ],
                        extensions: Vec::new(),
                    },
                },
            ],
        };
        let code = generate_rust_types(&module);
        assert!(code.contains("pub const ASN1X_MAX_DEPTH: usize = 32;"));
        assert!(code.contains("pub next: Option<Box<Node>>,"));
        assert!(code.contains("pub kids: Vec<Tree>,"));
        assert!(code.contains("Box::new(Node::decode_d(r, rule, _depth + 1)?)"));
    }
}
