//! Core ITU-T X.680 / X.681 / X.682 abstract syntax tree for `asn1x`.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaggingMode {
    Explicit,
    Implicit,
    Automatic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportGroup {
    pub symbols: Vec<String>,
    pub from_module: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    pub name: String,
    pub tagging: TaggingMode,
    pub extensibility_implied: bool,
    pub imports: Vec<ImportGroup>,
    pub assignments: Vec<Assignment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    pub name: String,
    pub ty: TypeExpr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntRange {
    pub min: i128,
    pub max: i128,
    pub extensible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedNumber {
    pub name: String,
    pub value: Option<i128>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefaultValue {
    Bool(bool),
    Int(i128),
    Ident(String),
    Str(String),
    HexBytes(Vec<u8>),
    BitString {
        bytes: Vec<u8>,
        bit_len: usize,
    },
    Null,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub ty: TypeExpr,
    pub optional: bool,
    pub default: Option<DefaultValue>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtItem {
    Single(Field),
    Group(Vec<Field>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyntaxToken {
    Literal(String),
    Field(String),
    Optional(Vec<SyntaxToken>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassField {
    /// Field name without leading `&`, e.g. `"id"` or `"Value"`.
    pub name: String,
    /// `Some(ty)` for a fixed-type value field; `None` for an open-type field.
    pub ty: Option<TypeExpr>,
    pub unique: bool,
    pub optional: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoObjectClass {
    pub name: String,
    pub fields: Vec<ClassField>,
    pub syntax: Vec<SyntaxToken>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObjectFieldVal {
    Int(i128),
    Bool(bool),
    Ident(String),
    Str(String),
    Type(TypeExpr),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoObject {
    pub name: String,
    pub class_name: String,
    /// Pairs of `(field_name_without_amp, value)`.
    pub values: Vec<(String, ObjectFieldVal)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObjectSetEntry {
    Ref(String),
    Inline(Vec<(String, ObjectFieldVal)>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoObjectSet {
    pub name: String,
    pub class_name: String,
    pub entries: Vec<ObjectSetEntry>,
    pub extensible: bool,
}

/// Full parsed ASN.1 specification including X.681 information object definitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    pub module: Module,
    pub classes: Vec<InfoObjectClass>,
    pub objects: Vec<InfoObject>,
    pub object_sets: Vec<InfoObjectSet>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeExpr {
    Boolean,
    Null,
    Integer {
        range: Option<IntRange>,
        named: Vec<NamedNumber>,
    },
    Enumerated {
        items: Vec<NamedNumber>,
        extensible: bool,
    },
    OctetString {
        size: Option<IntRange>,
    },
    BitString {
        size: Option<IntRange>,
        named: Vec<NamedNumber>,
    },
    Ia5String {
        size: Option<IntRange>,
        from: Option<Vec<u8>>,
    },
    Utf8String {
        size: Option<IntRange>,
    },
    VisibleString {
        size: Option<IntRange>,
        from: Option<Vec<u8>>,
    },
    PrintableString {
        size: Option<IntRange>,
        from: Option<Vec<u8>>,
    },
    NumericString {
        size: Option<IntRange>,
        from: Option<Vec<u8>>,
    },
    Sequence {
        fields: Vec<Field>,
        extensible: bool,
        extensions: Vec<ExtItem>,
    },
    Set {
        fields: Vec<Field>,
        extensible: bool,
        extensions: Vec<ExtItem>,
    },
    Choice {
        alternatives: Vec<Field>,
        extensible: bool,
        extensions: Vec<ExtItem>,
    },
    SequenceOf {
        size: Option<IntRange>,
        element: Box<TypeExpr>,
    },
    SetOf {
        size: Option<IntRange>,
        element: Box<TypeExpr>,
    },
    OpenType {
        class_name: String,
        /// Field name without leading `&`, e.g. `"id"` or `"Value"`.
        field_name: String,
        object_set: Option<String>,
        /// Relational constraint field name without leading `@`, e.g. `"id"`.
        at_field: Option<String>,
    },
    Containing {
        is_bit_string: bool,
        size: Option<IntRange>,
        inner: Box<TypeExpr>,
    },
    Reference(String),
}
