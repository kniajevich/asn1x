//! Lexer and recursive-descent parser for ITU-T X.680 / X.681 / X.682 ASN.1.

use asn1_ast::{
    Assignment, ClassField, DefaultValue, ExtItem, Field, InfoObject, InfoObjectClass,
    InfoObjectSet, IntRange, Module, NamedNumber, ObjectFieldVal, ObjectSetEntry, Spec,
    SyntaxToken, TaggingMode, TypeExpr,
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
    LBracket,
    RBracket,
    Comma,
    Semi,
    Pipe,
    Caret,
    Amp,
    At,
    Dot,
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
                b'[' => { self.bump(); TokenKind::LBracket }
                b']' => { self.bump(); TokenKind::RBracket }
                b',' => { self.bump(); TokenKind::Comma }
                b';' => { self.bump(); TokenKind::Semi }
                b'|' => { self.bump(); TokenKind::Pipe }
                b'^' => { self.bump(); TokenKind::Caret }
                b'&' => { self.bump(); TokenKind::Amp }
                b'@' => { self.bump(); TokenKind::At }
                b':' if self.peek_at(1) == Some(b':') && self.peek_at(2) == Some(b'=') => {
                    self.bump(); self.bump(); self.bump(); TokenKind::Assign
                }
                b'.' if self.peek_at(1) == Some(b'.') && self.peek_at(2) == Some(b'.') => {
                    self.bump(); self.bump(); self.bump(); TokenKind::Ellipsis
                }
                b'.' if self.peek_at(1) == Some(b'.') => { self.bump(); self.bump(); TokenKind::DotDot }
                b'.' => { self.bump(); TokenKind::Dot }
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
    fn peek_at(&self, offset: usize) -> &Token { self.tokens.get(self.pos + offset).unwrap_or_else(|| self.tokens.last().unwrap()) }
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
    fn is_keyword_at(&self, offset: usize, kw: &str) -> bool { matches!(&self.peek_at(offset).kind, TokenKind::Ident(s) if s == kw) }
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

    fn parse_syntax_tokens(&mut self, end: &TokenKind) -> Result<Vec<SyntaxToken>, ParseError> {
        let mut out = Vec::new();
        while self.peek().kind != *end && self.peek().kind != TokenKind::Eof {
            match self.peek().kind.clone() {
                TokenKind::LBracket => {
                    self.bump();
                    let sub = self.parse_syntax_tokens(&TokenKind::RBracket)?;
                    self.expect(TokenKind::RBracket)?;
                    out.push(SyntaxToken::Optional(sub));
                }
                TokenKind::Amp => {
                    self.bump();
                    out.push(SyntaxToken::Field(self.expect_ident()?));
                }
                TokenKind::Ident(s) => { self.bump(); out.push(SyntaxToken::Literal(s)); }
                TokenKind::Comma => { self.bump(); }
                other => return Err(self.err(format!("unexpected token in WITH SYNTAX: {other:?}"))),
            }
        }
        Ok(out)
    }

    fn parse_class_def(&mut self, name: String) -> Result<InfoObjectClass, ParseError> {
        self.expect(TokenKind::LBrace)?;
        let mut fields = Vec::new();
        while self.peek().kind != TokenKind::RBrace && self.peek().kind != TokenKind::Eof {
            self.expect(TokenKind::Amp)?;
            let fname = self.expect_ident()?;
            let ty = if matches!(self.peek().kind, TokenKind::Comma | TokenKind::RBrace)
                || self.is_keyword("UNIQUE")
                || self.is_keyword("OPTIONAL")
            {
                None
            } else {
                Some(self.parse_type()?)
            };
            let (mut unique, mut optional) = (false, false);
            loop {
                if self.eat_keyword("UNIQUE") { unique = true; }
                else if self.eat_keyword("OPTIONAL") { optional = true; }
                else { break; }
            }
            fields.push(ClassField { name: fname, ty, unique, optional });
            if self.peek().kind == TokenKind::Comma { self.bump(); } else { break; }
        }
        self.expect(TokenKind::RBrace)?;
        let syntax = if self.eat_keyword("WITH") {
            self.expect_keyword("SYNTAX")?;
            self.expect(TokenKind::LBrace)?;
            let s = self.parse_syntax_tokens(&TokenKind::RBrace)?;
            self.expect(TokenKind::RBrace)?;
            s
        } else {
            Vec::new()
        };
        Ok(InfoObjectClass { name, fields, syntax })
    }

    fn is_object_set_body(&self) -> bool {
        if self.peek().kind != TokenKind::LBrace { return false; }
        match self.peek_at(1).kind {
            TokenKind::RBrace | TokenKind::Ellipsis | TokenKind::LBrace => return true,
            TokenKind::Amp => return false,
            _ => {}
        }
        if matches!(self.peek_at(1).kind, TokenKind::Ident(_)) && self.peek_at(2).kind == TokenKind::RBrace {
            return true;
        }
        let mut depth = 0usize;
        let mut i = 1usize;
        loop {
            match &self.peek_at(i).kind {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace if depth == 0 => return false,
                TokenKind::RBrace => depth -= 1,
                TokenKind::Pipe | TokenKind::Ellipsis if depth == 0 => return true,
                TokenKind::Eof => return false,
                _ => {}
            }
            i += 1;
        }
    }

    fn parse_object_field_val(&mut self, is_type: bool) -> Result<ObjectFieldVal, ParseError> {
        if is_type { return Ok(ObjectFieldVal::Type(self.parse_type()?)); }
        if self.eat_keyword("TRUE") { return Ok(ObjectFieldVal::Bool(true)); }
        if self.eat_keyword("FALSE") { return Ok(ObjectFieldVal::Bool(false)); }
        match self.peek().kind.clone() {
            TokenKind::Number(n) => { self.bump(); Ok(ObjectFieldVal::Int(n)) }
            TokenKind::Str(s) => { self.bump(); Ok(ObjectFieldVal::Str(s)) }
            TokenKind::Ident(s) => { self.bump(); Ok(ObjectFieldVal::Ident(s)) }
            other => Err(self.err(format!("expected object field value, got {other:?}"))),
        }
    }

    fn syntax_starts_here(&self, tokens: &[SyntaxToken]) -> bool {
        match tokens.first() {
            Some(SyntaxToken::Literal(kw)) => self.is_keyword(kw),
            Some(SyntaxToken::Optional(sub)) => self.syntax_starts_here(sub),
            Some(SyntaxToken::Field(_)) => !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Pipe | TokenKind::Comma | TokenKind::Eof),
            None => false,
        }
    }

    fn match_syntax_tokens(
        &mut self,
        tokens: &[SyntaxToken],
        cls: &InfoObjectClass,
        values: &mut Vec<(String, ObjectFieldVal)>,
    ) -> Result<(), ParseError> {
        for tok in tokens {
            match tok {
                SyntaxToken::Literal(kw) => self.expect_keyword(kw)?,
                SyntaxToken::Field(fname) => {
                    let is_type = cls.fields.iter().find(|f| f.name == *fname).is_some_and(|f| f.ty.is_none());
                    let val = self.parse_object_field_val(is_type)?;
                    values.push((fname.clone(), val));
                }
                SyntaxToken::Optional(sub) => {
                    if self.syntax_starts_here(sub) {
                        self.match_syntax_tokens(sub, cls, values)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn parse_object_body(&mut self, cls: Option<&InfoObjectClass>) -> Result<Vec<(String, ObjectFieldVal)>, ParseError> {
        self.expect(TokenKind::LBrace)?;
        let mut values = Vec::new();
        let use_syntax = cls.is_some_and(|c| !c.syntax.is_empty()) && self.peek().kind != TokenKind::Amp;
        if use_syntax {
            self.match_syntax_tokens(&cls.unwrap().syntax, cls.unwrap(), &mut values)?;
        } else {
            while self.peek().kind != TokenKind::RBrace && self.peek().kind != TokenKind::Eof {
                self.expect(TokenKind::Amp)?;
                let fname = self.expect_ident()?;
                let is_type = cls
                    .and_then(|c| c.fields.iter().find(|f| f.name == fname))
                    .map(|f| f.ty.is_none())
                    .unwrap_or_else(|| fname.chars().next().is_some_and(|ch| ch.is_ascii_uppercase()));
                let val = self.parse_object_field_val(is_type)?;
                values.push((fname, val));
                if self.peek().kind == TokenKind::Comma { self.bump(); } else { break; }
            }
        }
        self.expect(TokenKind::RBrace)?;
        Ok(values)
    }

    fn parse_object_set(
        &mut self,
        name: String,
        class_name: String,
        cls: Option<&InfoObjectClass>,
    ) -> Result<InfoObjectSet, ParseError> {
        self.expect(TokenKind::LBrace)?;
        let (mut entries, mut extensible) = (Vec::new(), false);
        while self.peek().kind != TokenKind::RBrace && self.peek().kind != TokenKind::Eof {
            if self.peek().kind == TokenKind::Ellipsis {
                self.bump();
                extensible = true;
            } else if self.peek().kind == TokenKind::LBrace {
                entries.push(ObjectSetEntry::Inline(self.parse_object_body(cls)?));
            } else {
                entries.push(ObjectSetEntry::Ref(self.expect_ident()?));
            }
            if matches!(self.peek().kind, TokenKind::Pipe | TokenKind::Comma) {
                self.bump();
            } else {
                break;
            }
        }
        self.expect(TokenKind::RBrace)?;
        Ok(InfoObjectSet { name, class_name, entries, extensible })
    }

    fn parse_spec_inner(&mut self) -> Result<Spec, ParseError> {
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
        let mut classes: Vec<InfoObjectClass> = Vec::new();
        let mut objects = Vec::new();
        let mut object_sets = Vec::new();
        while !self.is_keyword("END") && self.peek().kind != TokenKind::Eof {
            let item_name = self.expect_ident()?;
            if self.peek().kind == TokenKind::Assign {
                self.bump();
                if self.eat_keyword("CLASS") {
                    classes.push(self.parse_class_def(item_name)?);
                } else {
                    assignments.push(Assignment { name: item_name, ty: self.parse_type()? });
                }
            } else {
                let class_name = self.expect_ident()?;
                self.expect(TokenKind::Assign)?;
                let cls = classes.iter().find(|c| c.name == class_name).cloned();
                if self.is_object_set_body() {
                    object_sets.push(self.parse_object_set(item_name, class_name, cls.as_ref())?);
                } else {
                    let values = self.parse_object_body(cls.as_ref())?;
                    objects.push(InfoObject { name: item_name, class_name, values });
                }
            }
        }
        self.expect_keyword("END")?;
        Ok(Spec {
            module: Module { name, tagging, extensibility_implied, assignments },
            classes,
            objects,
            object_sets,
        })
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

    fn parse_octet_or_bit_constraints(&mut self) -> Result<(Option<IntRange>, Option<Box<TypeExpr>>), ParseError> {
        let mut size = None;
        let mut containing = None;
        while self.peek().kind == TokenKind::LParen {
            if self.is_keyword_at(1, "SIZE") {
                size = self.parse_size_constraint()?;
            } else if self.is_keyword_at(1, "CONTAINING") {
                self.bump();
                self.bump();
                containing = Some(Box::new(self.parse_type()?));
                self.expect(TokenKind::RParen)?;
            } else {
                break;
            }
        }
        Ok((size, containing))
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
        if self.eat_keyword("OCTET") {
            self.expect_keyword("STRING")?;
            let (size, containing) = self.parse_octet_or_bit_constraints()?;
            return Ok(match containing {
                Some(inner) => TypeExpr::Containing { is_bit_string: false, size, inner },
                None => TypeExpr::OctetString { size },
            });
        }
        if self.eat_keyword("BIT") {
            self.expect_keyword("STRING")?;
            let named = if self.peek().kind == TokenKind::LBrace { self.parse_named_numbers()?.0 } else { Vec::new() };
            let (size, containing) = self.parse_octet_or_bit_constraints()?;
            return Ok(match containing {
                Some(inner) => TypeExpr::Containing { is_bit_string: true, size, inner },
                None => TypeExpr::BitString { size, named },
            });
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
        let name = self.expect_ident()?;
        if self.peek().kind == TokenKind::Dot && self.peek_at(1).kind == TokenKind::Amp {
            self.bump();
            self.bump();
            let field_name = self.expect_ident()?;
            let (mut object_set, mut at_field) = (None, None);
            if self.peek().kind == TokenKind::LParen {
                self.bump();
                if self.peek().kind == TokenKind::LBrace {
                    self.bump();
                    object_set = Some(self.expect_ident()?);
                    self.expect(TokenKind::RBrace)?;
                }
                if self.peek().kind == TokenKind::LBrace {
                    self.bump();
                    self.expect(TokenKind::At)?;
                    if self.peek().kind == TokenKind::Dot { self.bump(); }
                    at_field = Some(self.expect_ident()?);
                    self.expect(TokenKind::RBrace)?;
                }
                self.expect(TokenKind::RParen)?;
            }
            return Ok(TypeExpr::OpenType { class_name: name, field_name, object_set, at_field });
        }
        Ok(TypeExpr::Reference(name))
    }
}

pub fn parse_spec(input: &str) -> Result<Spec, ParseError> {
    Parser::new(Lexer::new(input).tokenize()?).parse_spec_inner()
}

pub fn parse_module(input: &str) -> Result<Module, ParseError> {
    parse_spec(input).map(|s| s.module)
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

    #[test]
    fn parses_class_object_set_open_type_and_containing() {
        let src = r#"
            Demo10 DEFINITIONS AUTOMATIC TAGS ::= BEGIN
            MY-IE ::= CLASS {
                &id INTEGER (0..65535) UNIQUE,
                &Value
            } WITH SYNTAX {
                ID &id
                TYPE &Value
            }
            ie-Count MY-IE ::= { ID 1 TYPE INTEGER (0..255) }
            MyIEs MY-IE ::= {
                ie-Count |
                { ID 2 TYPE BOOLEAN } |
                { &id 3, &Value NULL },
                ...
            }
            ProtocolIE ::= SEQUENCE {
                id MY-IE.&id ({MyIEs}),
                value MY-IE.&Value ({MyIEs}{@id})
            }
            WrapOct ::= OCTET STRING (CONTAINING ProtocolIE)
            WrapBit ::= BIT STRING (CONTAINING ProtocolIE)
            END
        "#;
        let spec = parse_spec(src).expect("parse_spec failed");
        assert_eq!(spec.classes.len(), 1);
        assert_eq!(spec.classes[0].fields.len(), 2);
        assert!(spec.classes[0].fields[0].unique);
        assert_eq!(spec.objects.len(), 1);
        assert_eq!(spec.object_sets.len(), 1);
        assert_eq!(spec.object_sets[0].entries.len(), 3);
        assert!(spec.object_sets[0].extensible);
        assert!(matches!(&spec.module.assignments[1].ty, TypeExpr::Containing { is_bit_string: false, .. }));
        assert!(matches!(&spec.module.assignments[2].ty, TypeExpr::Containing { is_bit_string: true, .. }));
        match &spec.module.assignments[0].ty {
            TypeExpr::Sequence { fields, .. } => {
                assert!(matches!(&fields[0].ty, TypeExpr::OpenType { class_name, field_name, object_set: Some(os), at_field: None } if class_name == "MY-IE" && field_name == "id" && os == "MyIEs"));
                assert!(matches!(&fields[1].ty, TypeExpr::OpenType { class_name, field_name, object_set: Some(os), at_field: Some(at) } if class_name == "MY-IE" && field_name == "Value" && os == "MyIEs" && at == "id"));
            }
            other => panic!("expected Sequence, got {other:?}"),
        }
    }
}
