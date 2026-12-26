//! Core ITU-T X.680 abstract syntax tree for `asn1x`.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaggingMode {
    Explicit,
    Implicit,
    Automatic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    pub name: String,
    pub tagging: TaggingMode,
    pub extensibility_implied: bool,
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
    Reference(String),
}
