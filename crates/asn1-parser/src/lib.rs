//! Lexer and recursive-descent parser for a core subset of ITU-T X.680 ASN.1.

use asn1_ast::{
    Assignment, Field, IntRange, Module, NamedNumber, TaggingMode, TypeExpr,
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
    Assign,      // ::=
    LBrace,      // {
    RBrace,      // }
    LParen,      // (
    RParen,      // )
    Comma,       // ,
    Semi,        // ;
    DotDot,      // ..
    Ellipsis,    // ...
    Eof,
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokenKind,
    line: usize,
    col: usize,
}

struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
    line: usize,
    col: usize,
}

impl<'a> Lexer<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            src: input.as_bytes(),
            pos: 0,
            line: 1,
            col: 1,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.src.get(self.pos + offset).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        if b == b'\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(b)
    }

    fn err(&self, msg: impl Into<String>) -> ParseError {
        ParseError {
            message: msg.into(),
            line: self.line,
            col: self.col,
        }
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            while let Some(b) = self.peek() {
                if b.is_ascii_whitespace() {
                    self.bump();
                } else {
                    break;
                }
            }
            // ASN.1 comments begin with `--` and end at `--` or end-of-line.
            if self.peek() == Some(b'-') && self.peek_at(1) == Some(b'-') {
                self.bump();
                self.bump();
                while let Some(b) = self.bump() {
                    if b == b'\n' {
                        break;
                    }
                    if b == b'-' && self.peek() == Some(b'-') {
                        self.bump();
                        break;
                    }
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
            let line = self.line;
            let col = self.col;
            let Some(b) = self.peek() else {
                tokens.push(Token {
                    kind: TokenKind::Eof,
                    line,
                    col,
                });
                return Ok(tokens);
            };

            let kind = match b {
                b'{' => {
                    self.bump();
                    TokenKind::LBrace
                }
                b'}' => {
                    self.bump();
                    TokenKind::RBrace
                }
                b'(' => {
                    self.bump();
                    TokenKind::LParen
                }
                b')' => {
                    self.bump();
                    TokenKind::RParen
                }
                b',' => {
                    self.bump();
                    TokenKind::Comma
                }
                b';' => {
                    self.bump();
                    TokenKind::Semi
                }
                b':' if self.peek_at(1) == Some(b':') && self.peek_at(2) == Some(b'=') => {
                    self.bump();
                    self.bump();
                    self.bump();
                    TokenKind::Assign
                }
                b'.' if self.peek_at(1) == Some(b'.') && self.peek_at(2) == Some(b'.') => {
                    self.bump();
                    self.bump();
                    self.bump();
                    TokenKind::Ellipsis
                }
                b'.' if self.peek_at(1) == Some(b'.') => {
                    self.bump();
                    self.bump();
                    TokenKind::DotDot
                }
                b'-' if self.peek_at(1).is_some_and(|n| n.is_ascii_digit()) => {
                    let start = self.pos;
                    self.bump();
                    while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                        self.bump();
                    }
                    let s = std::str::from_utf8(&self.src[start..self.pos]).unwrap();
                    let num = s.parse::<i128>().map_err(|_| self.err("integer literal overflow"))?;
                    TokenKind::Number(num)
                }
                c if c.is_ascii_digit() => {
                    let start = self.pos;
                    while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                        self.bump();
                    }
                    let s = std::str::from_utf8(&self.src[start..self.pos]).unwrap();
                    let num = s.parse::<i128>().map_err(|_| self.err("integer literal overflow"))?;
                    TokenKind::Number(num)
                }
                c if c.is_ascii_alphabetic() => {
                    let start = self.pos;
                    self.bump();
                    while let Some(ch) = self.peek() {
                        if ch == b'-' && self.peek_at(1) == Some(b'-') {
                            break;
                        }
                        if ch.is_ascii_alphanumeric() || ch == b'-' || ch == b'_' {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    let s = std::str::from_utf8(&self.src[start..self.pos]).unwrap().to_owned();
                    TokenKind::Ident(s)
                }
                other => {
                    return Err(self.err(format!("unexpected character '{}'", other as char)));
                }
            };
            tokens.push(Token { kind, line, col });
        }
    }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("EOF token missing"))
    }

    fn bump(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn err(&self, msg: impl Into<String>) -> ParseError {
        let tok = self.peek();
        ParseError {
            message: msg.into(),
            line: tok.line,
            col: tok.col,
        }
    }

    fn is_keyword(&self, kw: &str) -> bool {
        matches!(&self.peek().kind, TokenKind::Ident(s) if s == kw)
    }

    fn eat_keyword(&mut self, kw: &str) -> bool {
        if self.is_keyword(kw) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect_keyword(&mut self, kw: &str) -> Result<(), ParseError> {
        if self.eat_keyword(kw) {
            Ok(())
        } else {
            Err(self.err(format!("expected keyword `{kw}`")))
        }
    }

    fn expect_ident(&mut self) -> Result<String, ParseError> {
        match self.peek().kind.clone() {
            TokenKind::Ident(s) => {
                self.bump();
                Ok(s)
            }
            _ => Err(self.err("expected identifier")),
        }
    }

    fn expect_number(&mut self) -> Result<i128, ParseError> {
        match self.peek().kind {
            TokenKind::Number(n) => {
                self.bump();
                Ok(n)
            }
            _ => Err(self.err("expected integer literal")),
        }
    }

    fn expect(&mut self, expected: TokenKind) -> Result<(), ParseError> {
        if self.peek().kind == expected {
            self.bump();
            Ok(())
        } else {
            Err(self.err(format!("expected {expected:?}, got {:?}", self.peek().kind)))
        }
    }

    fn parse_module(&mut self) -> Result<Module, ParseError> {
        let name = self.expect_ident()?;
        self.expect_keyword("DEFINITIONS")?;

        let mut tagging = TaggingMode::Explicit;
        if self.eat_keyword("AUTOMATIC") {
            self.expect_keyword("TAGS")?;
            tagging = TaggingMode::Automatic;
        } else if self.eat_keyword("IMPLICIT") {
            self.expect_keyword("TAGS")?;
            tagging = TaggingMode::Implicit;
        } else if self.eat_keyword("EXPLICIT") {
            self.expect_keyword("TAGS")?;
        }

        let mut extensibility_implied = false;
        if self.eat_keyword("EXTENSIBILITY") {
            self.expect_keyword("IMPLIED")?;
            extensibility_implied = true;
        }

        self.expect(TokenKind::Assign)?;
        self.expect_keyword("BEGIN")?;

        if self.eat_keyword("IMPORTS") {
            while self.peek().kind != TokenKind::Semi && self.peek().kind != TokenKind::Eof {
                self.bump();
            }
            self.expect(TokenKind::Semi)?;
        }

        let mut assignments = Vec::new();
        while !self.is_keyword("END") && self.peek().kind != TokenKind::Eof {
            let type_name = self.expect_ident()?;
            self.expect(TokenKind::Assign)?;
            let ty = self.parse_type()?;
            assignments.push(Assignment { name: type_name, ty });
        }
        self.expect_keyword("END")?;

        Ok(Module {
            name,
            tagging,
            extensibility_implied,
            assignments,
        })
    }

    fn parse_int_range_constraint(&mut self) -> Result<IntRange, ParseError> {
        self.expect(TokenKind::LParen)?;
        let min = self.expect_number()?;
        let max = if self.peek().kind == TokenKind::DotDot {
            self.bump();
            self.expect_number()?
        } else {
            min
        };
        let extensible = if self.peek().kind == TokenKind::Comma {
            self.bump();
            self.expect(TokenKind::Ellipsis)?;
            true
        } else {
            false
        };
        self.expect(TokenKind::RParen)?;
        Ok(IntRange {
            min,
            max,
            extensible,
        })
    }

    fn parse_size_constraint(&mut self) -> Result<Option<IntRange>, ParseError> {
        if self.peek().kind != TokenKind::LParen {
            return Ok(None);
        }
        self.bump();
        self.expect_keyword("SIZE")?;
        let range = self.parse_int_range_constraint()?;
        self.expect(TokenKind::RParen)?;
        Ok(Some(range))
    }

    fn parse_named_numbers(&mut self) -> Result<(Vec<NamedNumber>, bool), ParseError> {
        self.expect(TokenKind::LBrace)?;
        let mut items = Vec::new();
        let mut extensible = false;
        while self.peek().kind != TokenKind::RBrace && self.peek().kind != TokenKind::Eof {
            if self.peek().kind == TokenKind::Ellipsis {
                self.bump();
                extensible = true;
            } else {
                let name = self.expect_ident()?;
                let value = if self.peek().kind == TokenKind::LParen {
                    self.bump();
                    let v = self.expect_number()?;
                    self.expect(TokenKind::RParen)?;
                    Some(v)
                } else {
                    None
                };
                items.push(NamedNumber { name, value });
            }
            if self.peek().kind == TokenKind::Comma {
                self.bump();
            } else {
                break;
            }
        }
        self.expect(TokenKind::RBrace)?;
        Ok((items, extensible))
    }

    fn parse_field_list(&mut self) -> Result<(Vec<Field>, bool), ParseError> {
        self.expect(TokenKind::LBrace)?;
        let mut fields = Vec::new();
        let mut extensible = false;
        while self.peek().kind != TokenKind::RBrace && self.peek().kind != TokenKind::Eof {
            if self.peek().kind == TokenKind::Ellipsis {
                self.bump();
                extensible = true;
            } else {
                let name = self.expect_ident()?;
                let ty = self.parse_type()?;
                let optional = self.eat_keyword("OPTIONAL");
                fields.push(Field { name, ty, optional });
            }
            if self.peek().kind == TokenKind::Comma {
                self.bump();
            } else {
                break;
            }
        }
        self.expect(TokenKind::RBrace)?;
        Ok((fields, extensible))
    }

    fn parse_type(&mut self) -> Result<TypeExpr, ParseError> {
        if self.eat_keyword("BOOLEAN") {
            return Ok(TypeExpr::Boolean);
        }
        if self.eat_keyword("NULL") {
            return Ok(TypeExpr::Null);
        }
        if self.eat_keyword("INTEGER") {
            let named = if self.peek().kind == TokenKind::LBrace {
                self.parse_named_numbers()?.0
            } else {
                Vec::new()
            };
            let range = if self.peek().kind == TokenKind::LParen {
                Some(self.parse_int_range_constraint()?)
            } else {
                None
            };
            return Ok(TypeExpr::Integer { range, named });
        }
        if self.eat_keyword("ENUMERATED") {
            let (items, extensible) = self.parse_named_numbers()?;
            return Ok(TypeExpr::Enumerated { items, extensible });
        }
        if self.eat_keyword("OCTET") {
            self.expect_keyword("STRING")?;
            let size = self.parse_size_constraint()?;
            return Ok(TypeExpr::OctetString { size });
        }
        if self.eat_keyword("BIT") {
            self.expect_keyword("STRING")?;
            let size = self.parse_size_constraint()?;
            return Ok(TypeExpr::BitString { size });
        }
        if self.eat_keyword("CHOICE") {
            let (alternatives, extensible) = self.parse_field_list()?;
            return Ok(TypeExpr::Choice {
                alternatives,
                extensible,
            });
        }
        if self.eat_keyword("SEQUENCE") {
            let size = self.parse_size_constraint()?;
            if self.eat_keyword("OF") {
                let element = Box::new(self.parse_type()?);
                return Ok(TypeExpr::SequenceOf { size, element });
            }
            if size.is_some() {
                return Err(self.err("expected `OF` after `SEQUENCE (SIZE ...)`"));
            }
            let (fields, extensible) = self.parse_field_list()?;
            return Ok(TypeExpr::Sequence { fields, extensible });
        }

        let ident = self.expect_ident()?;
        Ok(TypeExpr::Reference(ident))
    }
}

pub fn parse_module(input: &str) -> Result<Module, ParseError> {
    let tokens = Lexer::new(input).tokenize()?;
    Parser::new(tokens).parse_module()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_v2x_style_module() {
        let src = r#"
            -- Sample V2X-like ASN.1 schema
            SampleITS DEFINITIONS AUTOMATIC TAGS ::= BEGIN

            Speed ::= INTEGER (-1000..16383)

            StationType ::= ENUMERATED {
                unknown(0),
                passengerCar(5),
                ...
            }

            VehicleAlert ::= SEQUENCE {
                stationId   INTEGER (0..65535),
                stationType StationType,
                speed       Speed OPTIONAL,
                payload     OCTET STRING (SIZE (1..64)),
                ...
            }

            AlertChoice ::= CHOICE {
                alert VehicleAlert,
                empty NULL,
                ...
            }

            AlertList ::= SEQUENCE (SIZE (1..16)) OF VehicleAlert

            END
        "#;

        let module = parse_module(src).expect("should parse cleanly");
        assert_eq!(module.name, "SampleITS");
        assert_eq!(module.tagging, TaggingMode::Automatic);
        assert_eq!(module.assignments.len(), 5);
        match &module.assignments[2].ty {
            TypeExpr::Sequence { fields, extensible } => {
                assert!(*extensible);
                assert_eq!(fields.len(), 4);
                assert!(fields[2].optional);
            }
            other => panic!("expected SEQUENCE, got {other:?}"),
        }
    }
}
