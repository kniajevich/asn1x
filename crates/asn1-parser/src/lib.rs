//! Lexer and recursive-descent parser for ITU-T X.680 ASN.1.

use asn1_ast::{
    Assignment, DefaultValue, ExtItem, Field, IntRange, Module, NamedNumber, TaggingMode, TypeExpr,
};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
    pub line: usize,
    pub col: usize,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.line, self.col, self.message)
    }
}

impl std::error::Error for ParseError {}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokenKind {
    Ident(String),
    Number(i128),
    Str(String),
    Assign,
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket2,
    RBracket2,
    Comma,
    Semi,
    Pipe,
    Caret,
    DotDot,
    Ellipsis,
    Eof,
}

#[derive(Debug, Clone)]
struct Token { kind: TokenKind, line: usize, col: usize }

struct Lexer<'a> { src: &'a [u8], pos: usize, line: usize, col: usize }

impl<'a> Lexer<'a> {
    fn new(input: &'a str) -> Self { Self { src: input.as_bytes(), pos: 0, line: 1, col: 1 } }
    fn peek(&self) -> Option<u8> { self.src.get(self.pos).copied() }
    fn peek_at(&self, offset: usize) -> Option<u8> { self.src.get(self.pos + offset).copied() }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        if b == b'\n' { self.line += 1; self.col = 1; } else { self.col += 1; }
        Some(b)
    }

    fn err(&self, msg: impl Into<String>) -> ParseError {
        ParseError { message: msg.into(), line: self.line, col: self.col }
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            while self.peek().is_some_and(|b| b.is_ascii_whitespace()) { self.bump(); }
            if self.peek() == Some(b'-') && self.peek_at(1) == Some(b'-') {
                self.bump(); self.bump();
                while let Some(b) = self.bump() {
                    if b == b'\n' { break; }
                    if b == b'-' && self.peek() == Some(b'-') { self.bump(); break; }
                }
                continue;
            }
            break;
        }
    }

    fn tokenize(mut self) -> Result<Vec<Token>, ParseError> {
        let mut tokens = Vec::new();
        loop {
            self.skip_ws_and_comments();
            let (line, col) = (self.line, self.col);
            let Some(b) = self.peek() else {
                tokens.push(Token { kind: TokenKind::Eof, line, col });
                return Ok(tokens);
            };
            let kind = match b {
                b'{' => { self.bump(); TokenKind::LBrace }
                b'}' => { self.bump(); TokenKind::RBrace }
                b'(' => { self.bump(); TokenKind::LParen }
                b')' => { self.bump(); TokenKind::RParen }
                b'[' if self.peek_at(1) == Some(b'[') => { self.bump(); self.bump(); TokenKind::LBracket2 }
                b']' if self.peek_at(1) == Some(b']') => { self.bump(); self.bump(); TokenKind::RBracket2 }
                b',' => { self.bump(); TokenKind::Comma }
                b';' => { self.bump(); TokenKind::Semi }
                b'|' => { self.bump(); TokenKind::Pipe }
                b'^' => { self.bump(); TokenKind::Caret }
                b':' if self.peek_at(1) == Some(b':') && self.peek_at(2) == Some(b'=') => {
                    self.bump(); self.bump(); self.bump(); TokenKind::Assign
                }
                b'.' if self.peek_at(1) == Some(b'.') && self.peek_at(2) == Some(b'.') => {
                    self.bump(); self.bump(); self.bump(); TokenKind::Ellipsis
                }
                b'.' if self.peek_at(1) == Some(b'.') => { self.bump(); self.bump(); TokenKind::DotDot }
                b'"' => {
                    self.bump();
                    let mut bytes = Vec::new();
                    loop {
                        match self.bump() {
                            Some(b'"') => {
                                if self.peek() == Some(b'"') {
                                    self.bump();
                                    bytes.push(b'"');
                                } else {
                                    break;
                                }
                            }
                            Some(ch) => bytes.push(ch),
                            None => return Err(self.err("unterminated string literal")),
                        }
                    }
                    let s = String::from_utf8(bytes)
                        .map_err(|_| self.err("invalid UTF-8 in string literal"))?;
                    TokenKind::Str(s)
                }
                b'-' if self.peek_at(1).is_some_and(|n| n.is_ascii_digit()) => {
                    let start = self.pos; self.bump();
                    while self.peek().is_some_and(|c| c.is_ascii_digit()) { self.bump(); }
                    let s = std::str::from_utf8(&self.src[start..self.pos]).unwrap();
                    TokenKind::Number(s.parse::<i128>().map_err(|_| self.err("integer overflow"))?)
                }
                c if c.is_ascii_digit() => {
                    let start = self.pos;
                    while self.peek().is_some_and(|ch| ch.is_ascii_digit()) { self.bump(); }
                    let s = std::str::from_utf8(&self.src[start..self.pos]).unwrap();
                    TokenKind::Number(s.parse::<i128>().map_err(|_| self.err("integer overflow"))?)
                }
                c if c.is_ascii_alphabetic() => {
                    let start = self.pos; self.bump();
                    while let Some(ch) = self.peek() {
                        if ch == b'-' && self.peek_at(1) == Some(b'-') { break; }
                        if ch.is_ascii_alphanumeric() || ch == b'-' || ch == b'_' { self.bump(); } else { break; }
                    }
                    TokenKind::Ident(std::str::from_utf8(&self.src[start..self.pos]).unwrap().to_owned())
                }
                other => return Err(self.err(format!("unexpected character '{}'", other as char))),
            };
            tokens.push(Token { kind, line, col });
        }
    }
}

struct Parser { tokens: Vec<Token>, pos: usize }

impl Parser {
    fn new(tokens: Vec<Token>) -> Self { Self { tokens, pos: 0 } }
    fn peek(&self) -> &Token { self.tokens.get(self.pos).unwrap_or_else(|| self.tokens.last().unwrap()) }
    fn bump(&mut self) -> Token {
        let t = self.peek().clone();
        if self.pos + 1 < self.tokens.len() { self.pos += 1; }
        t
    }
    fn err(&self, msg: impl Into<String>) -> ParseError {
        let t = self.peek();
        ParseError { message: msg.into(), line: t.line, col: t.col }
    }
    fn is_keyword(&self, kw: &str) -> bool { matches!(&self.peek().kind, TokenKind::Ident(s) if s == kw) }
    fn eat_keyword(&mut self, kw: &str) -> bool { if self.is_keyword(kw) { self.bump(); true } else { false } }
    fn expect_keyword(&mut self, kw: &str) -> Result<(), ParseError> {
        if self.eat_keyword(kw) { Ok(()) } else { Err(self.err(format!("expected `{kw}`"))) }
    }
    fn expect_ident(&mut self) -> Result<String, ParseError> {
        match self.peek().kind.clone() { TokenKind::Ident(s) => { self.bump(); Ok(s) }, _ => Err(self.err("expected identifier")) }
    }
    fn expect_number(&mut self) -> Result<i128, ParseError> {
        match self.peek().kind { TokenKind::Number(n) => { self.bump(); Ok(n) }, _ => Err(self.err("expected integer literal")) }
    }
    fn expect(&mut self, exp: TokenKind) -> Result<(), ParseError> {
        if self.peek().kind == exp { self.bump(); Ok(()) } else { Err(self.err(format!("expected {exp:?}, got {:?}", self.peek().kind))) }
    }

    fn parse_module(&mut self) -> Result<Module, ParseError> {
        let name = self.expect_ident()?;
        self.expect_keyword("DEFINITIONS")?;
        let mut tagging = TaggingMode::Explicit;
        if self.eat_keyword("AUTOMATIC") { self.expect_keyword("TAGS")?; tagging = TaggingMode::Automatic; }
        else if self.eat_keyword("IMPLICIT") { self.expect_keyword("TAGS")?; tagging = TaggingMode::Implicit; }
        else if self.eat_keyword("EXPLICIT") { self.expect_keyword("TAGS")?; }
        let mut extensibility_implied = false;
        if self.eat_keyword("EXTENSIBILITY") { self.expect_keyword("IMPLIED")?; extensibility_implied = true; }
        self.expect(TokenKind::Assign)?;
        self.expect_keyword("BEGIN")?;
        if self.eat_keyword("IMPORTS") {
            while self.peek().kind != TokenKind::Semi && self.peek().kind != TokenKind::Eof { self.bump(); }
            self.expect(TokenKind::Semi)?;
        }
        let mut assignments = Vec::new();
        while !self.is_keyword("END") && self.peek().kind != TokenKind::Eof {
            let type_name = self.expect_ident()?;
            self.expect(TokenKind::Assign)?;
            assignments.push(Assignment { name: type_name, ty: self.parse_type()? });
        }
        self.expect_keyword("END")?;
        Ok(Module { name, tagging, extensibility_implied, assignments })
    }

    fn parse_int_range_constraint(&mut self) -> Result<IntRange, ParseError> {
        self.expect(TokenKind::LParen)?;
        let min = self.expect_number()?;
        let max = if self.peek().kind == TokenKind::DotDot { self.bump(); self.expect_number()? } else { min };
        let extensible = if self.peek().kind == TokenKind::Comma { self.bump(); self.expect(TokenKind::Ellipsis)?; true } else { false };
        self.expect(TokenKind::RParen)?;
        Ok(IntRange { min, max, extensible })
    }

    fn parse_size_constraint(&mut self) -> Result<Option<IntRange>, ParseError> {
        if self.peek().kind != TokenKind::LParen { return Ok(None); }
        self.bump(); self.expect_keyword("SIZE")?;
        let range = self.parse_int_range_constraint()?;
        self.expect(TokenKind::RParen)?;
        Ok(Some(range))
    }

    fn parse_from_constraint(&mut self) -> Result<Vec<u8>, ParseError> {
        self.expect_keyword("FROM")?;
        self.expect(TokenKind::LParen)?;
        let mut chars = Vec::new();
        loop {
            let s = match self.peek().kind.clone() {
                TokenKind::Str(s) => { self.bump(); s }
                _ => return Err(self.err("expected string literal in FROM constraint")),
            };
            if self.peek().kind == TokenKind::DotDot {
                self.bump();
                let end_s = match self.peek().kind.clone() {
                    TokenKind::Str(s) => { self.bump(); s }
                    _ => return Err(self.err("expected end string literal in FROM range")),
                };
                let start_b = s.as_bytes();
                let end_b = end_s.as_bytes();
                if start_b.len() != 1 || end_b.len() != 1 {
                    return Err(self.err("FROM range bounds must be single ASCII characters"));
                }
                let (lo, hi) = (start_b[0], end_b[0]);
                if lo > hi || hi > 127 {
                    return Err(self.err("invalid ASCII character range in FROM constraint"));
                }
                for ch in lo..=hi { chars.push(ch); }
            } else {
                for &b in s.as_bytes() {
                    if b > 127 { return Err(self.err("non-ASCII character in FROM constraint")); }
                    chars.push(b);
                }
            }
            if self.peek().kind == TokenKind::Pipe || self.is_keyword("UNION") {
                self.bump();
            } else {
                break;
            }
        }
        self.expect(TokenKind::RParen)?;
        if chars.is_empty() { return Err(self.err("empty FROM alphabet constraint")); }
        chars.sort_unstable();
        chars.dedup();
        Ok(chars)
    }

    fn parse_string_constraints(&mut self) -> Result<(Option<IntRange>, Option<Vec<u8>>), ParseError> {
        let mut size = None;
        let mut from = None;
        while self.peek().kind == TokenKind::LParen {
            self.bump();
            loop {
                if self.eat_keyword("SIZE") {
                    if size.is_some() { return Err(self.err("duplicate SIZE constraint")); }
                    size = Some(self.parse_int_range_constraint()?);
                } else if self.is_keyword("FROM") {
                    if from.is_some() { return Err(self.err("duplicate FROM constraint")); }
                    from = Some(self.parse_from_constraint()?);
                } else {
                    return Err(self.err("expected `SIZE` or `FROM` constraint"));
                }
                if self.peek().kind == TokenKind::Caret || self.is_keyword("INTERSECTION") {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect(TokenKind::RParen)?;
        }
        Ok((size, from))
    }

    fn parse_named_numbers(&mut self) -> Result<(Vec<NamedNumber>, bool), ParseError> {
        self.expect(TokenKind::LBrace)?;
        let (mut items, mut ext) = (Vec::new(), false);
        while self.peek().kind != TokenKind::RBrace && self.peek().kind != TokenKind::Eof {
            if self.peek().kind == TokenKind::Ellipsis { self.bump(); ext = true; }
            else {
                let name = self.expect_ident()?;
                let value = if self.peek().kind == TokenKind::LParen {
                    self.bump(); let v = self.expect_number()?; self.expect(TokenKind::RParen)?; Some(v)
                } else { None };
                items.push(NamedNumber { name, value });
            }
            if self.peek().kind == TokenKind::Comma { self.bump(); } else { break; }
        }
        self.expect(TokenKind::RBrace)?;
        Ok((items, ext))
    }

    fn parse_default_value(&mut self) -> Result<DefaultValue, ParseError> {
        if self.eat_keyword("TRUE") { return Ok(DefaultValue::Bool(true)); }
        if self.eat_keyword("FALSE") { return Ok(DefaultValue::Bool(false)); }
        if self.eat_keyword("NULL") { return Ok(DefaultValue::Null); }
        match self.peek().kind.clone() {
            TokenKind::Number(n) => { self.bump(); Ok(DefaultValue::Int(n)) }
            TokenKind::Str(s) => { self.bump(); Ok(DefaultValue::Str(s)) }
            TokenKind::Ident(s) => { self.bump(); Ok(DefaultValue::Ident(s)) }
            _ => Err(self.err("expected DEFAULT value literal")),
        }
    }

    fn parse_field(&mut self) -> Result<Field, ParseError> {
        let name = self.expect_ident()?;
        let ty = self.parse_type()?;
        let (optional, default) = if self.eat_keyword("OPTIONAL") {
            (true, None)
        } else if self.eat_keyword("DEFAULT") {
            (false, Some(self.parse_default_value()?))
        } else {
            (false, None)
        };
        Ok(Field { name, ty, optional, default })
    }

    fn parse_field_list(&mut self) -> Result<(Vec<Field>, bool, Vec<ExtItem>), ParseError> {
        self.expect(TokenKind::LBrace)?;
        let (mut fields, mut ext, mut extensions) = (Vec::new(), false, Vec::new());
        let mut in_ext = false;
        while self.peek().kind != TokenKind::RBrace && self.peek().kind != TokenKind::Eof {
            if self.peek().kind == TokenKind::Ellipsis {
                self.bump(); ext = true; in_ext = true;
            } else if in_ext && self.peek().kind == TokenKind::LBracket2 {
                self.bump();
                let mut group = Vec::new();
                while self.peek().kind != TokenKind::RBracket2 && self.peek().kind != TokenKind::Eof {
                    group.push(self.parse_field()?);
                    if self.peek().kind == TokenKind::Comma { self.bump(); } else { break; }
                }
                self.expect(TokenKind::RBracket2)?;
                extensions.push(ExtItem::Group(group));
            } else if in_ext {
                extensions.push(ExtItem::Single(self.parse_field()?));
            } else {
                fields.push(self.parse_field()?);
            }
            if self.peek().kind == TokenKind::Comma { self.bump(); } else { break; }
        }
        self.expect(TokenKind::RBrace)?;
        Ok((fields, ext, extensions))
    }

    fn parse_type(&mut self) -> Result<TypeExpr, ParseError> {
        if self.eat_keyword("BOOLEAN") { return Ok(TypeExpr::Boolean); }
        if self.eat_keyword("NULL") { return Ok(TypeExpr::Null); }
        if self.eat_keyword("INTEGER") {
            let named = if self.peek().kind == TokenKind::LBrace { self.parse_named_numbers()?.0 } else { Vec::new() };
            let range = if self.peek().kind == TokenKind::LParen { Some(self.parse_int_range_constraint()?) } else { None };
            return Ok(TypeExpr::Integer { range, named });
        }
        if self.eat_keyword("ENUMERATED") { let (items, extensible) = self.parse_named_numbers()?; return Ok(TypeExpr::Enumerated { items, extensible }); }
        if self.eat_keyword("OCTET") { self.expect_keyword("STRING")?; return Ok(TypeExpr::OctetString { size: self.parse_size_constraint()? }); }
        if self.eat_keyword("BIT") {
            self.expect_keyword("STRING")?;
            let named = if self.peek().kind == TokenKind::LBrace { self.parse_named_numbers()?.0 } else { Vec::new() };
            return Ok(TypeExpr::BitString { size: self.parse_size_constraint()?, named });
        }
        if self.eat_keyword("IA5String") { let (size, from) = self.parse_string_constraints()?; return Ok(TypeExpr::Ia5String { size, from }); }
        if self.eat_keyword("UTF8String") { return Ok(TypeExpr::Utf8String { size: self.parse_size_constraint()? }); }
        if self.eat_keyword("VisibleString") { let (size, from) = self.parse_string_constraints()?; return Ok(TypeExpr::VisibleString { size, from }); }
        if self.eat_keyword("PrintableString") { let (size, from) = self.parse_string_constraints()?; return Ok(TypeExpr::PrintableString { size, from }); }
        if self.eat_keyword("NumericString") { let (size, from) = self.parse_string_constraints()?; return Ok(TypeExpr::NumericString { size, from }); }
        if self.eat_keyword("CHOICE") { let (alternatives, extensible, extensions) = self.parse_field_list()?; return Ok(TypeExpr::Choice { alternatives, extensible, extensions }); }
        if self.eat_keyword("SEQUENCE") {
            let size = self.parse_size_constraint()?;
            if self.eat_keyword("OF") { return Ok(TypeExpr::SequenceOf { size, element: Box::new(self.parse_type()?) }); }
            if size.is_some() { return Err(self.err("expected `OF` after `SEQUENCE (SIZE ...)`")); }
            let (fields, extensible, extensions) = self.parse_field_list()?;
            return Ok(TypeExpr::Sequence { fields, extensible, extensions });
        }
        if self.eat_keyword("SET") {
            let size = self.parse_size_constraint()?;
            if self.eat_keyword("OF") { return Ok(TypeExpr::SetOf { size, element: Box::new(self.parse_type()?) }); }
            if size.is_some() { return Err(self.err("expected `OF` after `SET (SIZE ...)`")); }
            let (fields, extensible, extensions) = self.parse_field_list()?;
            return Ok(TypeExpr::Set { fields, extensible, extensions });
        }
        Ok(TypeExpr::Reference(self.expect_ident()?))
    }
}

pub fn parse_module(input: &str) -> Result<Module, ParseError> {
    Parser::new(Lexer::new(input).tokenize()?).parse_module()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_extension_additions_and_groups() {
        let src = r#"
            ExtDemo DEFINITIONS AUTOMATIC TAGS ::= BEGIN
            Msg ::= SEQUENCE {
                id INTEGER (0..255),
                ...,
                v2Tag INTEGER (0..15) OPTIONAL,
                [[ gA BOOLEAN, gB IA5String (SIZE (1..8)) OPTIONAL ]],
                ...
            }
            END
        "#;
        let m = parse_module(src).expect("parse failed");
        match &m.assignments[0].ty {
            TypeExpr::Sequence { fields, extensible, extensions } => {
                assert!(*extensible);
                assert_eq!(fields.len(), 1);
                assert_eq!(extensions.len(), 2);
                assert!(matches!(&extensions[0], ExtItem::Single(f) if f.name == "v2Tag" && f.optional));
                assert!(matches!(&extensions[1], ExtItem::Group(g) if g.len() == 2));
            }
            other => panic!("expected Sequence, got {other:?}"),
        }
    }

    #[test]
    fn parses_defaults_strings_and_choice_extensions() {
        let src = r#"
            Demo8 DEFINITIONS AUTOMATIC TAGS ::= BEGIN
            Mode ::= ENUMERATED { low, high }
            Msg ::= SEQUENCE {
                flag BOOLEAN DEFAULT TRUE,
                count INTEGER (0..255) DEFAULT 42,
                mode Mode DEFAULT low,
                label VisibleString (SIZE (1..16)) DEFAULT "ok",
                code PrintableString (SIZE (1..8)) DEFAULT "ABC",
                quote UTF8String DEFAULT "hi""!",
                marker NULL DEFAULT NULL
            }
            Pick ::= CHOICE {
                a INTEGER (0..255),
                ...,
                b BOOLEAN,
                [[ c IA5String (SIZE (1..8)), d NULL ]],
                ...
            }
            END
        "#;
        let m = parse_module(src).expect("parse failed");
        match &m.assignments[1].ty {
            TypeExpr::Sequence { fields, .. } => {
                assert_eq!(fields.len(), 7);
                assert_eq!(fields[0].default, Some(DefaultValue::Bool(true)));
                assert_eq!(fields[1].default, Some(DefaultValue::Int(42)));
                assert_eq!(fields[2].default, Some(DefaultValue::Ident("low".to_owned())));
                assert_eq!(fields[3].default, Some(DefaultValue::Str("ok".to_owned())));
                assert_eq!(fields[4].default, Some(DefaultValue::Str("ABC".to_owned())));
                assert_eq!(fields[5].default, Some(DefaultValue::Str("hi\"!".to_owned())));
                assert_eq!(fields[6].default, Some(DefaultValue::Null));
                assert!(matches!(fields[3].ty, TypeExpr::VisibleString { .. }));
                assert!(matches!(fields[4].ty, TypeExpr::PrintableString { .. }));
            }
            other => panic!("expected Sequence, got {other:?}"),
        }
        match &m.assignments[2].ty {
            TypeExpr::Choice { alternatives, extensible, extensions } => {
                assert!(*extensible);
                assert_eq!(alternatives.len(), 1);
                assert_eq!(extensions.len(), 2);
                assert!(matches!(&extensions[0], ExtItem::Single(f) if f.name == "b"));
                assert!(matches!(&extensions[1], ExtItem::Group(g) if g.len() == 2));
            }
            other => panic!("expected Choice, got {other:?}"),
        }
    }

    #[test]
    fn parses_numeric_from_and_set() {
        let src = r#"
            Demo9 DEFINITIONS AUTOMATIC TAGS ::= BEGIN
            Pin ::= NumericString (SIZE (1..12))
            HexCode ::= IA5String (FROM ("0".."9" | "A".."F")) (SIZE (2..8))
            Short ::= VisibleString (SIZE (1..4)) (FROM ("a".."c"))
            Tag ::= PrintableString (FROM ("X" | "Y" | "Z") ^ SIZE (1..3))
            BoxSet ::= SET {
                a BOOLEAN,
                b INTEGER (0..7),
                ...
            }
            FlagSet ::= SET (SIZE (1..4)) OF BOOLEAN
            END
        "#;
        let m = parse_module(src).expect("parse failed");
        assert!(matches!(&m.assignments[0].ty, TypeExpr::NumericString { size: Some(r), from: None } if r.min == 1 && r.max == 12));
        assert!(matches!(&m.assignments[1].ty, TypeExpr::Ia5String { size: Some(r), from: Some(a) } if r.min == 2 && r.max == 8 && a == b"0123456789ABCDEF"));
        assert!(matches!(&m.assignments[2].ty, TypeExpr::VisibleString { size: Some(r), from: Some(a) } if r.min == 1 && r.max == 4 && a == b"abc"));
        assert!(matches!(&m.assignments[3].ty, TypeExpr::PrintableString { size: Some(r), from: Some(a) } if r.min == 1 && r.max == 3 && a == b"XYZ"));
        assert!(matches!(&m.assignments[4].ty, TypeExpr::Set { fields, extensible: true, .. } if fields.len() == 2));
        assert!(matches!(&m.assignments[5].ty, TypeExpr::SetOf { size: Some(r), .. } if r.min == 1 && r.max == 4));
    }
}
