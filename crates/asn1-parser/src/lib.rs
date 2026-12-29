//! Lexer, recursive-descent parser, and multi-file IMPORTS resolver for ITU-T X.680 / X.681 / X.682 / X.683 ASN.1.

use asn1_ast::{
    Assignment, ClassField, DefaultValue, ExtItem, Field, ImportGroup, InfoObject,
    InfoObjectClass, InfoObjectSet, IntRange, Module, NamedNumber, ObjectFieldVal,
    ObjectSetEntry, Spec, SyntaxToken, TaggingMode, TypeExpr,
};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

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
pub struct ResolveError {
    pub message: String,
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ResolveError {}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokenKind {
    Ident(String),
    Number(i128),
    Str(String),
    HexStr(String),
    BinStr(String),
    Assign,
    Colon,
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

#[derive(Debug, Clone)]
struct ParamTemplate {
    params: Vec<String>,
    body: Vec<Token>,
}

fn parse_hex_str_bytes(hex: &str) -> Vec<u8> {
    let digits = hex.as_bytes();
    let mut out = Vec::with_capacity((digits.len() + 1) / 2);
    let mut i = 0usize;
    while i < digits.len() {
        let hi = (digits[i] as char).to_digit(16).unwrap_or(0) as u8;
        let lo = if i + 1 < digits.len() {
            (digits[i + 1] as char).to_digit(16).unwrap_or(0) as u8
        } else {
            0
        };
        out.push((hi << 4) | lo);
        i += 2;
    }
    out
}

fn parse_bin_str_bits(bits: &str) -> (Vec<u8>, usize) {
    let bit_len = bits.len();
    let mut out = vec![0u8; (bit_len + 7) / 8];
    for (i, &b) in bits.as_bytes().iter().enumerate() {
        if b == b'1' {
            out[i / 8] |= 1u8 << (7 - (i % 8));
        }
    }
    (out, bit_len)
}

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

    fn skip_ws_and_comments(&mut self) -> Result<(), ParseError> {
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
            if self.peek() == Some(b'/') && self.peek_at(1) == Some(b'*') {
                self.bump(); self.bump();
                let mut depth = 1usize;
                while depth > 0 {
                    match (self.peek(), self.peek_at(1)) {
                        (Some(b'/'), Some(b'*')) => { self.bump(); self.bump(); depth += 1; }
                        (Some(b'*'), Some(b'/')) => { self.bump(); self.bump(); depth -= 1; }
                        (Some(_), _) => { self.bump(); }
                        (None, _) => return Err(self.err("unterminated block comment")),
                    }
                }
                continue;
            }
            break;
        }
        Ok(())
    }

    fn tokenize(mut self) -> Result<Vec<Token>, ParseError> {
        let mut tokens = Vec::new();
        loop {
            self.skip_ws_and_comments()?;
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
                b':' => { self.bump(); TokenKind::Colon }
                b'.' if self.peek_at(1) == Some(b'.') && self.peek_at(2) == Some(b'.') => {
                    self.bump(); self.bump(); self.bump(); TokenKind::Ellipsis
                }
                b'.' if self.peek_at(1) == Some(b'.') => { self.bump(); self.bump(); TokenKind::DotDot }
                b'.' => { self.bump(); TokenKind::Dot }
                b'\'' => {
                    self.bump();
                    let mut s = String::new();
                    loop {
                        match self.bump() {
                            Some(b'\'') => break,
                            Some(ch) if ch.is_ascii_whitespace() => {}
                            Some(ch) => s.push(ch as char),
                            None => return Err(self.err("unterminated bit/hex string literal")),
                        }
                    }
                    match self.bump() {
                        Some(b'H') | Some(b'h') => {
                            if !s.bytes().all(|c| c.is_ascii_hexdigit()) {
                                return Err(self.err("invalid hex digit in H-string literal"));
                            }
                            TokenKind::HexStr(s)
                        }
                        Some(b'B') | Some(b'b') => {
                            if !s.bytes().all(|c| c == b'0' || c == b'1') {
                                return Err(self.err("invalid binary digit in B-string literal"));
                            }
                            TokenKind::BinStr(s)
                        }
                        _ => return Err(self.err("expected 'H' or 'B' suffix after quoted bit/hex string")),
                    }
                }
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

const COMP_OF_PREFIX: &str = "__components_of__";

fn mangle_param_name(base: &str, args: &[Vec<Token>]) -> String {
    let mut out = base.to_owned();
    for arg in args {
        let mut part = String::new();
        for t in arg {
            match &t.kind {
                TokenKind::Ident(s) => {
                    if !part.is_empty() { part.push('_'); }
                    part.push_str(s);
                }
                TokenKind::Number(n) => {
                    if !part.is_empty() { part.push('_'); }
                    part.push_str(&n.to_string());
                }
                _ => {}
            }
        }
        if !part.is_empty() {
            out.push('-');
            out.push_str(&part);
        }
    }
    out
}

fn substitute_param_tokens(body: &[Token], params: &[String], args: &[Vec<Token>]) -> Vec<Token> {
    let mut map: HashMap<&str, &[Token]> = HashMap::new();
    for (p, a) in params.iter().zip(args.iter()) {
        let mut trimmed = a.as_slice();
        if trimmed.len() >= 2
            && trimmed.first().is_some_and(|t| t.kind == TokenKind::LBrace)
            && trimmed.last().is_some_and(|t| t.kind == TokenKind::RBrace)
        {
            trimmed = &trimmed[1..trimmed.len() - 1];
        }
        map.insert(p.as_str(), trimmed);
    }
    let mut out = Vec::with_capacity(body.len());
    for tok in body {
        if let TokenKind::Ident(s) = &tok.kind {
            if let Some(rep) = map.get(s.as_str()) {
                out.extend_from_slice(rep);
                continue;
            }
        }
        out.push(tok.clone());
    }
    out.push(Token { kind: TokenKind::Eof, line: 0, col: 0 });
    out
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    ext_classes: Vec<InfoObjectClass>,
    ext_constants: HashMap<String, i128>,
    local_constants: HashMap<String, i128>,
    param_templates: HashMap<String, ParamTemplate>,
    pending_insts: Vec<(String, String, Vec<Vec<Token>>)>,
    emitted_insts: HashSet<String>,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            pos: 0,
            ext_classes: Vec::new(),
            ext_constants: HashMap::new(),
            local_constants: HashMap::new(),
            param_templates: HashMap::new(),
            pending_insts: Vec::new(),
            emitted_insts: HashSet::new(),
        }
    }

    fn with_context(
        tokens: Vec<Token>,
        ext_classes: &[InfoObjectClass],
        ext_constants: &[(String, i128)],
        ext_templates: &HashMap<String, ParamTemplate>,
    ) -> Self {
        Self {
            tokens,
            pos: 0,
            ext_classes: ext_classes.to_vec(),
            ext_constants: ext_constants.iter().cloned().collect(),
            local_constants: HashMap::new(),
            param_templates: ext_templates.clone(),
            pending_insts: Vec::new(),
            emitted_insts: HashSet::new(),
        }
    }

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
    fn expect(&mut self, exp: TokenKind) -> Result<(), ParseError> {
        if self.peek().kind == exp { self.bump(); Ok(()) } else { Err(self.err(format!("expected {exp:?}, got {:?}", self.peek().kind))) }
    }

    fn lookup_constant(&self, name: &str) -> Option<i128> {
        self.local_constants.get(name).or_else(|| self.ext_constants.get(name)).copied()
    }

    fn parse_int_value(&mut self) -> Result<i128, ParseError> {
        match self.peek().kind.clone() {
            TokenKind::Number(n) => { self.bump(); Ok(n) }
            TokenKind::Ident(s) => {
                if let Some(v) = self.lookup_constant(&s) {
                    self.bump();
                    Ok(v)
                } else {
                    Err(self.err(format!("expected integer literal (unknown constant `{s}`)")))
                }
            }
            _ => Err(self.err("expected integer literal")),
        }
    }

    fn skip_balanced(&mut self, open: TokenKind, close: TokenKind) -> Result<(), ParseError> {
        self.expect(open.clone())?;
        let mut depth = 1usize;
        while depth > 0 && self.peek().kind != TokenKind::Eof {
            if self.peek().kind == open { depth += 1; }
            else if self.peek().kind == close { depth -= 1; }
            self.bump();
        }
        if depth != 0 { return Err(self.err(format!("unclosed {open:?}"))); }
        Ok(())
    }

    fn parse_param_formals(&mut self) -> Result<Vec<String>, ParseError> {
        self.expect(TokenKind::LBrace)?;
        let mut params = Vec::new();
        let mut cur_last_ident: Option<String> = None;
        let mut depth = 0usize;
        while self.peek().kind != TokenKind::Eof {
            match self.peek().kind.clone() {
                TokenKind::LBrace => { depth += 1; self.bump(); }
                TokenKind::RBrace if depth == 0 => {
                    self.bump();
                    if let Some(p) = cur_last_ident.take() { params.push(p); }
                    break;
                }
                TokenKind::RBrace => { depth -= 1; self.bump(); }
                TokenKind::Comma if depth == 0 => {
                    self.bump();
                    if let Some(p) = cur_last_ident.take() { params.push(p); }
                }
                TokenKind::Ident(s) if depth == 0 => {
                    cur_last_ident = Some(s);
                    self.bump();
                }
                _ => { self.bump(); }
            }
        }
        Ok(params)
    }

    fn parse_param_actuals(&mut self) -> Result<Vec<Vec<Token>>, ParseError> {
        self.expect(TokenKind::LBrace)?;
        let mut args = Vec::new();
        let mut cur = Vec::new();
        let mut depth = 0usize;
        while self.peek().kind != TokenKind::Eof {
            let t = self.bump();
            match t.kind {
                TokenKind::LBrace => { depth += 1; cur.push(t); }
                TokenKind::RBrace if depth == 0 => {
                    if !cur.is_empty() { args.push(cur); }
                    break;
                }
                TokenKind::RBrace => { depth -= 1; cur.push(t); }
                TokenKind::Comma if depth == 0 => {
                    if !cur.is_empty() { args.push(std::mem::take(&mut cur)); }
                }
                _ => cur.push(t),
            }
        }
        Ok(args)
    }

    fn skip_non_per_constraints(&mut self) -> Result<(), ParseError> {
        while self.peek().kind == TokenKind::LParen {
            if self.is_keyword_at(1, "WITH")
                || self.is_keyword_at(1, "CONSTRAINED")
                || self.is_keyword_at(1, "ALL")
                || self.is_keyword_at(1, "PATTERN")
                || (self.peek_at(1).kind == TokenKind::LParen && self.is_keyword_at(2, "WITH"))
            {
                self.skip_balanced(TokenKind::LParen, TokenKind::RParen)?;
            } else {
                break;
            }
        }
        Ok(())
    }

    fn skip_ref_constraints(&mut self) -> Result<(), ParseError> {
        while self.peek().kind == TokenKind::LParen {
            self.skip_balanced(TokenKind::LParen, TokenKind::RParen)?;
        }
        Ok(())
    }

    fn find_class<'a>(&'a self, local: &'a [InfoObjectClass], name: &str) -> Option<&'a InfoObjectClass> {
        local.iter().find(|c| c.name == name)
            .or_else(|| self.ext_classes.iter().find(|c| c.name == name))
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
                || self.is_keyword("DEFAULT")
            {
                None
            } else {
                Some(self.parse_type()?)
            };
            let (mut unique, mut optional) = (false, false);
            loop {
                if self.eat_keyword("UNIQUE") { unique = true; }
                else if self.eat_keyword("OPTIONAL") { optional = true; }
                else if self.eat_keyword("DEFAULT") { self.bump(); }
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
            TokenKind::HexStr(s) => { self.bump(); Ok(ObjectFieldVal::Str(format!("'{s}'H"))) }
            TokenKind::BinStr(s) => { self.bump(); Ok(ObjectFieldVal::Str(format!("'{s}'B"))) }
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

    fn parse_imports(&mut self) -> Result<Vec<ImportGroup>, ParseError> {
        let mut imports = Vec::new();
        while self.peek().kind != TokenKind::Semi && self.peek().kind != TokenKind::Eof {
            let mut symbols = Vec::new();
            loop {
                if self.peek().kind == TokenKind::Semi || self.peek().kind == TokenKind::Eof {
                    break;
                }
                let sym = self.expect_ident()?;
                if self.peek().kind == TokenKind::LBrace && self.peek_at(1).kind == TokenKind::RBrace {
                    self.bump();
                    self.bump();
                }
                symbols.push(sym);
                if self.peek().kind == TokenKind::Comma {
                    self.bump();
                    continue;
                }
                if self.eat_keyword("FROM") {
                    let from_module = self.expect_ident()?;
                    if self.peek().kind == TokenKind::LBrace {
                        self.skip_balanced(TokenKind::LBrace, TokenKind::RBrace)?;
                    }
                    if self.eat_keyword("WITH") {
                        let _ = self.eat_keyword("SUCCESSORS") || self.eat_keyword("DESCENDANTS");
                    }
                    imports.push(ImportGroup { symbols, from_module });
                    break;
                }
                return Err(self.err("expected `,` or `FROM` in IMPORTS"));
            }
        }
        self.expect(TokenKind::Semi)?;
        Ok(imports)
    }

    fn drain_pending_instantiations(&mut self, assignments: &mut Vec<Assignment>) -> Result<(), ParseError> {
        let mut guard = 0usize;
        while let Some((mangled, base_name, args)) = self.pending_insts.pop() {
            guard += 1;
            if guard > 256 { break; }
            let Some(tpl) = self.param_templates.get(&base_name).cloned() else {
                continue;
            };
            let sub_tokens = substitute_param_tokens(&tpl.body, &tpl.params, &args);
            let saved_tokens = std::mem::replace(&mut self.tokens, sub_tokens);
            let saved_pos = self.pos;
            self.pos = 0;
            let parsed_ty = self.parse_type();
            self.tokens = saved_tokens;
            self.pos = saved_pos;
            let ty = parsed_ty?;
            assignments.push(Assignment { name: mangled, ty });
        }
        Ok(())
    }

    fn parse_spec_inner(&mut self) -> Result<Spec, ParseError> {
        self.local_constants.clear();
        let name = self.expect_ident()?;
        if self.peek().kind == TokenKind::LBrace {
            self.skip_balanced(TokenKind::LBrace, TokenKind::RBrace)?;
        }
        self.expect_keyword("DEFINITIONS")?;
        let mut tagging = TaggingMode::Explicit;
        if self.eat_keyword("AUTOMATIC") { self.expect_keyword("TAGS")?; tagging = TaggingMode::Automatic; }
        else if self.eat_keyword("IMPLICIT") { self.expect_keyword("TAGS")?; tagging = TaggingMode::Implicit; }
        else if self.eat_keyword("EXPLICIT") { self.expect_keyword("TAGS")?; }
        let mut extensibility_implied = false;
        if self.eat_keyword("EXTENSIBILITY") { self.expect_keyword("IMPLIED")?; extensibility_implied = true; }
        self.expect(TokenKind::Assign)?;
        self.expect_keyword("BEGIN")?;
        if self.eat_keyword("EXPORTS") {
            while self.peek().kind != TokenKind::Semi && self.peek().kind != TokenKind::Eof { self.bump(); }
            self.expect(TokenKind::Semi)?;
        }
        let imports = if self.eat_keyword("IMPORTS") {
            self.parse_imports()?
        } else {
            Vec::new()
        };
        let mut assignments = Vec::new();
        let mut classes: Vec<InfoObjectClass> = Vec::new();
        let mut objects = Vec::new();
        let mut object_sets = Vec::new();
        while !self.is_keyword("END") && self.peek().kind != TokenKind::Eof {
            let item_name = self.expect_ident()?;
            if self.peek().kind == TokenKind::LBrace {
                let params = self.parse_param_formals()?;
                self.expect(TokenKind::Assign)?;
                let start_pos = self.pos;
                let _ = self.parse_type()?;
                let end_pos = self.pos;
                let body = self.tokens[start_pos..end_pos].to_vec();
                self.param_templates.insert(item_name, ParamTemplate { params, body });
            } else if self.peek().kind == TokenKind::Assign {
                self.bump();
                if self.eat_keyword("CLASS") {
                    classes.push(self.parse_class_def(item_name)?);
                } else {
                    assignments.push(Assignment { name: item_name, ty: self.parse_type()? });
                }
            } else if self.is_keyword("INTEGER") && self.peek_at(1).kind == TokenKind::Assign {
                self.bump();
                self.bump();
                let val = self.parse_int_value()?;
                self.local_constants.insert(item_name, val);
            } else {
                let class_name = self.expect_ident()?;
                self.expect(TokenKind::Assign)?;
                if matches!(self.peek().kind, TokenKind::Number(_)) {
                    let val = self.parse_int_value()?;
                    self.local_constants.insert(item_name, val);
                } else {
                    let cls = self.find_class(&classes, &class_name).cloned();
                    if self.is_object_set_body() {
                        object_sets.push(self.parse_object_set(item_name, class_name, cls.as_ref())?);
                    } else {
                        let values = self.parse_object_body(cls.as_ref())?;
                        objects.push(InfoObject { name: item_name, class_name, values });
                    }
                }
            }
        }
        self.expect_keyword("END")?;
        self.drain_pending_instantiations(&mut assignments)?;
        Ok(Spec {
            module: Module { name, tagging, extensibility_implied, imports, assignments },
            classes,
            objects,
            object_sets,
        })
    }

    fn parse_int_range_constraint_opt(&mut self) -> Result<Option<IntRange>, ParseError> {
        self.expect(TokenKind::LParen)?;
        let mut unbounded = false;
        let min = if self.eat_keyword("MIN") {
            unbounded = true;
            0
        } else {
            self.parse_int_value()?
        };
        let max = if self.peek().kind == TokenKind::DotDot {
            self.bump();
            if self.eat_keyword("MAX") {
                unbounded = true;
                min
            } else {
                self.parse_int_value()?
            }
        } else {
            min
        };
        let extensible = if self.peek().kind == TokenKind::Comma {
            self.bump();
            self.expect(TokenKind::Ellipsis)?;
            if self.peek().kind == TokenKind::Comma {
                self.bump();
                let mut depth = 0usize;
                while self.peek().kind != TokenKind::Eof {
                    if self.peek().kind == TokenKind::LParen {
                        depth += 1;
                    } else if self.peek().kind == TokenKind::RParen {
                        if depth == 0 {
                            break;
                        }
                        depth -= 1;
                    }
                    self.bump();
                }
            }
            true
        } else {
            false
        };
        self.expect(TokenKind::RParen)?;
        if unbounded {
            Ok(None)
        } else {
            Ok(Some(IntRange { min, max, extensible }))
        }
    }

    fn parse_size_constraint(&mut self) -> Result<Option<IntRange>, ParseError> {
        if self.eat_keyword("SIZE") {
            return self.parse_int_range_constraint_opt();
        }
        if self.peek().kind != TokenKind::LParen { return Ok(None); }
        self.bump(); self.expect_keyword("SIZE")?;
        let mut range = self.parse_int_range_constraint_opt()?;
        if self.peek().kind == TokenKind::Comma {
            self.bump();
            self.expect(TokenKind::Ellipsis)?;
            if self.peek().kind == TokenKind::Comma {
                self.bump();
                let mut depth = 0usize;
                while self.peek().kind != TokenKind::Eof {
                    if self.peek().kind == TokenKind::LParen {
                        depth += 1;
                    } else if self.peek().kind == TokenKind::RParen {
                        if depth == 0 {
                            break;
                        }
                        depth -= 1;
                    }
                    self.bump();
                }
            }
            if let Some(ref mut r) = range {
                r.extensible = true;
            }
        }
        self.expect(TokenKind::RParen)?;
        Ok(range)
    }

    fn parse_octet_or_bit_constraints(&mut self) -> Result<(Option<IntRange>, Option<Box<TypeExpr>>), ParseError> {
        let mut size = None;
        let mut containing = None;
        loop {
            if self.eat_keyword("SIZE") {
                size = self.parse_int_range_constraint_opt()?;
            } else if self.peek().kind == TokenKind::LParen {
                if self.is_keyword_at(1, "SIZE") {
                    size = self.parse_size_constraint()?;
                } else if self.is_keyword_at(1, "CONTAINING") {
                    self.bump();
                    self.bump();
                    containing = Some(Box::new(self.parse_type()?));
                    self.expect(TokenKind::RParen)?;
                } else if self.is_keyword_at(1, "ALL")
                    || self.is_keyword_at(1, "WITH")
                    || self.is_keyword_at(1, "CONSTRAINED")
                    || self.is_keyword_at(1, "PATTERN")
                {
                    self.skip_balanced(TokenKind::LParen, TokenKind::RParen)?;
                } else {
                    break;
                }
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
        loop {
            if self.eat_keyword("SIZE") {
                if size.is_some() { return Err(self.err("duplicate SIZE constraint")); }
                size = self.parse_int_range_constraint_opt()?;
            } else if self.is_keyword("FROM") {
                if from.is_some() { return Err(self.err("duplicate FROM constraint")); }
                from = Some(self.parse_from_constraint()?);
            } else if self.peek().kind == TokenKind::LParen {
                if self.is_keyword_at(1, "ALL")
                    || self.is_keyword_at(1, "WITH")
                    || self.is_keyword_at(1, "CONSTRAINED")
                    || self.is_keyword_at(1, "PATTERN")
                {
                    self.skip_balanced(TokenKind::LParen, TokenKind::RParen)?;
                    continue;
                }
                self.bump();
                loop {
                    if self.eat_keyword("SIZE") {
                        if size.is_some() { return Err(self.err("duplicate SIZE constraint")); }
                        size = self.parse_int_range_constraint_opt()?;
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
            } else {
                break;
            }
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
                    self.bump(); let v = self.parse_int_value()?; self.expect(TokenKind::RParen)?; Some(v)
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
            TokenKind::HexStr(s) => { self.bump(); Ok(DefaultValue::HexBytes(parse_hex_str_bytes(&s))) }
            TokenKind::BinStr(s) => {
                self.bump();
                let (bytes, bit_len) = parse_bin_str_bits(&s);
                Ok(DefaultValue::BitString { bytes, bit_len })
            }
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
            } else if self.eat_keyword("COMPONENTS") {
                self.expect_keyword("OF")?;
                let target = self.expect_ident()?;
                let f = Field {
                    name: format!("{COMP_OF_PREFIX}{target}"),
                    ty: TypeExpr::Reference(target),
                    optional: false,
                    default: None,
                };
                if in_ext {
                    extensions.push(ExtItem::Single(f));
                } else {
                    fields.push(f);
                }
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
        while self.peek().kind == TokenKind::LBracket {
            self.skip_balanced(TokenKind::LBracket, TokenKind::RBracket)?;
            let _ = self.eat_keyword("IMPLICIT") || self.eat_keyword("EXPLICIT");
        }
        if self.eat_keyword("BOOLEAN") { self.skip_non_per_constraints()?; return Ok(TypeExpr::Boolean); }
        if self.eat_keyword("NULL") { return Ok(TypeExpr::Null); }
        if self.eat_keyword("INTEGER") {
            let named = if self.peek().kind == TokenKind::LBrace { self.parse_named_numbers()?.0 } else { Vec::new() };
            let range = if self.peek().kind == TokenKind::LParen { self.parse_int_range_constraint_opt()? } else { None };
            self.skip_non_per_constraints()?;
            return Ok(TypeExpr::Integer { range, named });
        }
        if self.eat_keyword("ENUMERATED") {
            let (items, extensible) = self.parse_named_numbers()?;
            self.skip_non_per_constraints()?;
            return Ok(TypeExpr::Enumerated { items, extensible });
        }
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
        if self.eat_keyword("UTF8String") { let size = self.parse_size_constraint()?; self.skip_non_per_constraints()?; return Ok(TypeExpr::Utf8String { size }); }
        if self.eat_keyword("VisibleString") { let (size, from) = self.parse_string_constraints()?; return Ok(TypeExpr::VisibleString { size, from }); }
        if self.eat_keyword("PrintableString") { let (size, from) = self.parse_string_constraints()?; return Ok(TypeExpr::PrintableString { size, from }); }
        if self.eat_keyword("NumericString") { let (size, from) = self.parse_string_constraints()?; return Ok(TypeExpr::NumericString { size, from }); }
        if self.eat_keyword("CHOICE") {
            let (alternatives, extensible, extensions) = self.parse_field_list()?;
            self.skip_non_per_constraints()?;
            return Ok(TypeExpr::Choice { alternatives, extensible, extensions });
        }
        if self.eat_keyword("SEQUENCE") {
            let size = self.parse_size_constraint()?;
            if self.eat_keyword("OF") {
                let element = Box::new(self.parse_type()?);
                self.skip_non_per_constraints()?;
                return Ok(TypeExpr::SequenceOf { size, element });
            }
            if size.is_some() { return Err(self.err("expected `OF` after `SEQUENCE (SIZE ...)`")); }
            let (fields, extensible, extensions) = self.parse_field_list()?;
            self.skip_non_per_constraints()?;
            return Ok(TypeExpr::Sequence { fields, extensible, extensions });
        }
        if self.eat_keyword("SET") {
            let size = self.parse_size_constraint()?;
            if self.eat_keyword("OF") {
                let element = Box::new(self.parse_type()?);
                self.skip_non_per_constraints()?;
                return Ok(TypeExpr::SetOf { size, element });
            }
            if size.is_some() { return Err(self.err("expected `OF` after `SET (SIZE ...)`")); }
            let (fields, extensible, extensions) = self.parse_field_list()?;
            self.skip_non_per_constraints()?;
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
        if self.peek().kind == TokenKind::LBrace {
            let args = self.parse_param_actuals()?;
            let mangled = mangle_param_name(&name, &args);
            if self.emitted_insts.insert(mangled.clone()) {
                self.pending_insts.push((mangled.clone(), name, args));
            }
            self.skip_ref_constraints()?;
            return Ok(TypeExpr::Reference(mangled));
        }
        self.skip_ref_constraints()?;
        Ok(TypeExpr::Reference(name))
    }
}

fn resolve_seq_root_fields(lookup: &HashMap<String, TypeExpr>, name: &str) -> Option<Vec<Field>> {
    let mut cur = name;
    for _ in 0..16 {
        match lookup.get(cur)? {
            TypeExpr::Sequence { fields, .. } | TypeExpr::Set { fields, .. } => {
                return Some(fields.clone());
            }
            TypeExpr::Reference(next) => cur = next.as_str(),
            _ => return None,
        }
    }
    None
}

fn expand_fields_vec(fields: &mut Vec<Field>, lookup: &HashMap<String, TypeExpr>) -> bool {
    let mut changed = false;
    let mut out = Vec::with_capacity(fields.len());
    for mut f in fields.drain(..) {
        if let Some(target) = f.name.strip_prefix(COMP_OF_PREFIX) {
            if let Some(spliced) = resolve_seq_root_fields(lookup, target) {
                out.extend(spliced);
                changed = true;
                continue;
            }
        }
        changed |= expand_components_in_type(&mut f.ty, lookup);
        out.push(f);
    }
    *fields = out;
    changed
}

fn expand_components_in_type(ty: &mut TypeExpr, lookup: &HashMap<String, TypeExpr>) -> bool {
    match ty {
        TypeExpr::Sequence { fields, extensions, .. }
        | TypeExpr::Set { fields, extensions, .. } => {
            let mut changed = expand_fields_vec(fields, lookup);
            for ext in extensions {
                match ext {
                    ExtItem::Single(f) => {
                        changed |= expand_components_in_type(&mut f.ty, lookup);
                    }
                    ExtItem::Group(gf) => {
                        changed |= expand_fields_vec(gf, lookup);
                    }
                }
            }
            changed
        }
        TypeExpr::Choice { alternatives, extensions, .. } => {
            let mut changed = false;
            for f in alternatives {
                changed |= expand_components_in_type(&mut f.ty, lookup);
            }
            for ext in extensions {
                match ext {
                    ExtItem::Single(f) => {
                        changed |= expand_components_in_type(&mut f.ty, lookup);
                    }
                    ExtItem::Group(gf) => {
                        changed |= expand_fields_vec(gf, lookup);
                    }
                }
            }
            changed
        }
        TypeExpr::SequenceOf { element, .. }
        | TypeExpr::SetOf { element, .. } => expand_components_in_type(element, lookup),
        TypeExpr::Containing { inner, .. } => expand_components_in_type(inner, lookup),
        _ => false,
    }
}

fn expand_components_of_specs(specs: &mut [Spec]) {
    for _ in 0..16 {
        let mut lookup = HashMap::new();
        for s in specs.iter() {
            for a in &s.module.assignments {
                lookup.entry(a.name.clone()).or_insert_with(|| a.ty.clone());
            }
        }
        let mut changed = false;
        for s in specs.iter_mut() {
            for a in &mut s.module.assignments {
                changed |= expand_components_in_type(&mut a.ty, &lookup);
            }
        }
        if !changed {
            break;
        }
    }
}

fn expand_components_of_map(modules_map: &mut HashMap<String, Spec>) {
    for _ in 0..16 {
        let mut lookup = HashMap::new();
        for s in modules_map.values() {
            for a in &s.module.assignments {
                lookup.entry(a.name.clone()).or_insert_with(|| a.ty.clone());
            }
        }
        let mut changed = false;
        for s in modules_map.values_mut() {
            for a in &mut s.module.assignments {
                changed |= expand_components_in_type(&mut a.ty, &lookup);
            }
        }
        if !changed {
            break;
        }
    }
}

struct PreScanResult {
    classes: Vec<InfoObjectClass>,
    constants: Vec<(String, i128)>,
    const_names_by_module: HashMap<String, Vec<String>>,
    templates: HashMap<String, ParamTemplate>,
}

fn extract_module_headers(tokens: &[Token]) -> Vec<(String, Vec<ImportGroup>)> {
    let mut p = Parser::new(tokens.to_vec());
    let mut out = Vec::new();
    while p.peek().kind != TokenKind::Eof {
        let TokenKind::Ident(mod_name) = p.peek().kind.clone() else { p.bump(); continue; };
        let saved = p.pos;
        p.bump();
        if p.peek().kind == TokenKind::LBrace {
            if p.skip_balanced(TokenKind::LBrace, TokenKind::RBrace).is_err() { p.pos = saved + 1; continue; }
        }
        if !p.eat_keyword("DEFINITIONS") { p.pos = saved + 1; continue; }
        while !p.is_keyword("BEGIN") && p.peek().kind != TokenKind::Eof { p.bump(); }
        if !p.eat_keyword("BEGIN") { break; }
        if p.eat_keyword("EXPORTS") {
            while p.peek().kind != TokenKind::Semi && p.peek().kind != TokenKind::Eof { p.bump(); }
            let _ = p.expect(TokenKind::Semi);
        }
        let imports = if p.eat_keyword("IMPORTS") {
            p.parse_imports().unwrap_or_default()
        } else {
            Vec::new()
        };
        out.push((mod_name, imports));
        while !p.is_keyword("END") && p.peek().kind != TokenKind::Eof { p.bump(); }
        let _ = p.eat_keyword("END");
    }
    out
}

fn prescan_tokens(tokens: &[Token]) -> PreScanResult {
    let mut p = Parser::new(tokens.to_vec());
    let mut classes = Vec::new();
    let mut constants = Vec::new();
    let mut const_names_by_module: HashMap<String, Vec<String>> = HashMap::new();
    let mut templates: HashMap<String, ParamTemplate> = HashMap::new();
    while p.peek().kind != TokenKind::Eof {
        let TokenKind::Ident(mod_name) = p.peek().kind.clone() else { p.bump(); continue; };
        p.bump();
        if p.peek().kind == TokenKind::LBrace {
            let _ = p.skip_balanced(TokenKind::LBrace, TokenKind::RBrace);
        }
        if !p.eat_keyword("DEFINITIONS") { continue; }
        while !p.is_keyword("BEGIN") && p.peek().kind != TokenKind::Eof { p.bump(); }
        if !p.eat_keyword("BEGIN") { break; }
        if p.eat_keyword("EXPORTS") {
            while p.peek().kind != TokenKind::Semi && p.peek().kind != TokenKind::Eof { p.bump(); }
            let _ = p.expect(TokenKind::Semi);
        }
        if p.eat_keyword("IMPORTS") {
            while p.peek().kind != TokenKind::Semi && p.peek().kind != TokenKind::Eof { p.bump(); }
            let _ = p.expect(TokenKind::Semi);
        }
        let mod_consts = const_names_by_module.entry(mod_name).or_default();
        while !p.is_keyword("END") && p.peek().kind != TokenKind::Eof {
            match p.peek().kind.clone() {
                TokenKind::Ident(item_name) if p.peek_at(1).kind == TokenKind::Assign && p.is_keyword_at(2, "CLASS") => {
                    p.bump(); p.bump(); p.bump();
                    if let Ok(cls) = p.parse_class_def(item_name) {
                        classes.push(cls);
                    }
                }
                TokenKind::Ident(item_name) if p.peek_at(1).kind == TokenKind::LBrace => {
                    let saved = p.pos;
                    p.bump();
                    if let Ok(params) = p.parse_param_formals() {
                        if p.peek().kind == TokenKind::Assign {
                            p.bump();
                            let start_pos = p.pos;
                            if p.parse_type().is_ok() {
                                let body = p.tokens[start_pos..p.pos].to_vec();
                                templates.insert(item_name, ParamTemplate { params, body });
                                continue;
                            }
                        }
                    }
                    p.pos = saved + 1;
                }
                TokenKind::Ident(item_name) if p.is_keyword_at(1, "INTEGER") && p.peek_at(2).kind == TokenKind::Assign => {
                    if let TokenKind::Number(n) = p.peek_at(3).kind {
                        p.bump(); p.bump(); p.bump(); p.bump();
                        constants.push((item_name.clone(), n));
                        p.local_constants.insert(item_name.clone(), n);
                        mod_consts.push(item_name);
                    } else {
                        p.bump();
                    }
                }
                TokenKind::LBrace => {
                    if p.skip_balanced(TokenKind::LBrace, TokenKind::RBrace).is_err() { break; }
                }
                _ => { p.bump(); }
            }
        }
        let _ = p.eat_keyword("END");
    }
    PreScanResult { classes, constants, const_names_by_module, templates }
}

pub fn parse_specs_with_context(
    input: &str,
    ext_classes: &[InfoObjectClass],
    ext_constants: &[(String, i128)],
) -> Result<Vec<Spec>, ParseError> {
    let empty_tpl = HashMap::new();
    parse_specs_with_full_context(input, ext_classes, ext_constants, &empty_tpl)
}

fn parse_specs_with_full_context(
    input: &str,
    ext_classes: &[InfoObjectClass],
    ext_constants: &[(String, i128)],
    ext_templates: &HashMap<String, ParamTemplate>,
) -> Result<Vec<Spec>, ParseError> {
    let tokens = Lexer::new(input).tokenize()?;
    let pre = prescan_tokens(&tokens);
    let mut merged_classes = ext_classes.to_vec();
    merged_classes.extend(pre.classes);
    let mut merged_consts = ext_constants.to_vec();
    merged_consts.extend(pre.constants);
    let mut merged_tpls = ext_templates.clone();
    merged_tpls.extend(pre.templates);
    let mut parser = Parser::with_context(tokens, &merged_classes, &merged_consts, &merged_tpls);
    let mut specs = Vec::new();
    while parser.peek().kind != TokenKind::Eof {
        specs.push(parser.parse_spec_inner()?);
    }
    if specs.is_empty() {
        return Err(parser.err("empty ASN.1 input"));
    }
    expand_components_of_specs(&mut specs);
    Ok(specs)
}

pub fn parse_specs(input: &str) -> Result<Vec<Spec>, ParseError> {
    parse_specs_with_context(input, &[], &[])
}

pub fn parse_spec(input: &str) -> Result<Spec, ParseError> {
    let mut specs = parse_specs(input)?;
    Ok(specs.remove(0))
}

pub fn parse_module(input: &str) -> Result<Module, ParseError> {
    parse_spec(input).map(|s| s.module)
}

fn collect_type_refs(ty: &TypeExpr, types: &mut HashSet<String>, classes: &mut HashSet<String>, obj_sets: &mut HashSet<String>) {
    match ty {
        TypeExpr::Reference(r) => { types.insert(r.clone()); }
        TypeExpr::Sequence { fields, extensions, .. }
        | TypeExpr::Set { fields, extensions, .. }
        | TypeExpr::Choice { alternatives: fields, extensions, .. } => {
            for f in fields { collect_type_refs(&f.ty, types, classes, obj_sets); }
            for e in extensions {
                match e {
                    ExtItem::Single(f) => collect_type_refs(&f.ty, types, classes, obj_sets),
                    ExtItem::Group(gf) => for f in gf { collect_type_refs(&f.ty, types, classes, obj_sets); },
                }
            }
        }
        TypeExpr::SequenceOf { element, .. } | TypeExpr::SetOf { element, .. } => {
            collect_type_refs(element, types, classes, obj_sets);
        }
        TypeExpr::Containing { inner, .. } => {
            collect_type_refs(inner, types, classes, obj_sets);
        }
        TypeExpr::OpenType { class_name, object_set, .. } => {
            classes.insert(class_name.clone());
            if let Some(os) = object_set { obj_sets.insert(os.clone()); }
        }
        _ => {}
    }
}

fn module_exports_symbol(spec: &Spec, const_names: &[String], tpl_names: &HashSet<String>, sym: &str) -> bool {
    spec.module.assignments.iter().any(|a| a.name == sym)
        || spec.classes.iter().any(|c| c.name == sym)
        || spec.objects.iter().any(|o| o.name == sym)
        || spec.object_sets.iter().any(|os| os.name == sym)
        || const_names.iter().any(|c| c == sym)
        || tpl_names.contains(sym)
}

fn resolve_loaded_sources(
    explicit_sources: Vec<(String, String)>,
    candidate_files: &HashMap<String, (String, String)>,
    root_module: Option<&str>,
) -> Result<Spec, ResolveError> {
    let mut loaded_sources: Vec<(String, String)> = Vec::new();
    let mut loaded_labels: HashSet<String> = HashSet::new();
    let mut known_modules: HashSet<String> = HashSet::new();
    let mut all_tokens: Vec<(String, Vec<Token>)> = Vec::new();
    let mut queue: Vec<String> = Vec::new();
    let mut first_module: Option<String> = None;

    for (label, content) in explicit_sources {
        let tokens = Lexer::new(&content).tokenize().map_err(|e| ResolveError { message: format!("{label}: {e}") })?;
        let headers = extract_module_headers(&tokens);
        for (mname, imports) in headers {
            if first_module.is_none() { first_module = Some(mname.clone()); }
            known_modules.insert(mname);
            for ig in imports { queue.push(ig.from_module); }
        }
        loaded_labels.insert(label.clone());
        all_tokens.push((label.clone(), tokens));
        loaded_sources.push((label, content));
    }

    while let Some(needed) = queue.pop() {
        if known_modules.contains(&needed) { continue; }
        if let Some((label, content)) = candidate_files.get(&needed) {
            if loaded_labels.contains(label) { continue; }
            let tokens = Lexer::new(content).tokenize().map_err(|e| ResolveError { message: format!("{label}: {e}") })?;
            let headers = extract_module_headers(&tokens);
            for (mname, imports) in headers {
                known_modules.insert(mname);
                for ig in imports { queue.push(ig.from_module); }
            }
            loaded_labels.insert(label.clone());
            all_tokens.push((label.clone(), tokens));
            loaded_sources.push((label.clone(), content.clone()));
        }
    }

    let mut all_classes: Vec<InfoObjectClass> = Vec::new();
    let mut all_consts: Vec<(String, i128)> = Vec::new();
    let mut const_names_by_mod: HashMap<String, Vec<String>> = HashMap::new();
    let mut all_templates: HashMap<String, ParamTemplate> = HashMap::new();
    for (_, tokens) in &all_tokens {
        let pre = prescan_tokens(tokens);
        all_classes.extend(pre.classes);
        all_consts.extend(pre.constants);
        for (m, cs) in pre.const_names_by_module {
            const_names_by_mod.entry(m).or_default().extend(cs);
        }
        all_templates.extend(pre.templates);
    }
    let tpl_names: HashSet<String> = all_templates.keys().cloned().collect();

    let mut modules_map: HashMap<String, Spec> = HashMap::new();
    let mut module_order: Vec<String> = Vec::new();
    for (label, content) in &loaded_sources {
        let specs = parse_specs_with_full_context(content, &all_classes, &all_consts, &all_templates)
            .map_err(|e| ResolveError { message: format!("{label}: {e}") })?;
        for spec in specs {
            let mname = spec.module.name.clone();
            if modules_map.contains_key(&mname) {
                return Err(ResolveError { message: format!("duplicate module `{mname}` in {label}") });
            }
            module_order.push(mname.clone());
            modules_map.insert(mname, spec);
        }
    }

    expand_components_of_map(&mut modules_map);

    let root_name = match root_module {
        Some(rn) => {
            if !modules_map.contains_key(rn) {
                return Err(ResolveError { message: format!("root module `{rn}` not found") });
            }
            rn.to_owned()
        }
        None => first_module.ok_or_else(|| ResolveError { message: "no ASN.1 modules found".to_owned() })?,
    };

    // Validate IMPORTS transitively from root_name.
    let mut visited_mods: HashSet<String> = HashSet::new();
    let mut mod_queue: Vec<String> = vec![root_name.clone()];
    let mut dep_order: Vec<String> = Vec::new();
    while let Some(mname) = mod_queue.pop() {
        if !visited_mods.insert(mname.clone()) { continue; }
        let spec = modules_map.get(&mname).ok_or_else(|| ResolveError { message: format!("module `{mname}` not found") })?;
        for ig in &spec.module.imports {
            let Some(src_spec) = modules_map.get(&ig.from_module) else {
                return Err(ResolveError {
                    message: format!("module `{mname}` imports from unknown module `{}`", ig.from_module),
                });
            };
            let cnames = const_names_by_mod.get(&ig.from_module).map(Vec::as_slice).unwrap_or(&[]);
            for sym in &ig.symbols {
                if !module_exports_symbol(src_spec, cnames, &tpl_names, sym) {
                    return Err(ResolveError {
                        message: format!("module `{mname}` imports unknown symbol `{sym}` from `{}`", ig.from_module),
                    });
                }
            }
            mod_queue.push(ig.from_module.clone());
        }
        dep_order.push(mname);
    }

    // Global lookup across reachable modules for transitive closure of symbols.
    let mut assign_lookup: HashMap<String, Assignment> = HashMap::new();
    let mut class_lookup: HashMap<String, InfoObjectClass> = HashMap::new();
    let mut obj_lookup: HashMap<String, InfoObject> = HashMap::new();
    let mut os_lookup: HashMap<String, InfoObjectSet> = HashMap::new();
    for mname in &dep_order {
        let s = &modules_map[mname];
        for a in &s.module.assignments { assign_lookup.entry(a.name.clone()).or_insert_with(|| a.clone()); }
        for c in &s.classes { class_lookup.entry(c.name.clone()).or_insert_with(|| c.clone()); }
        for o in &s.objects { obj_lookup.entry(o.name.clone()).or_insert_with(|| o.clone()); }
        for os in &s.object_sets { os_lookup.entry(os.name.clone()).or_insert_with(|| os.clone()); }
    }

    let root_spec = modules_map[&root_name].clone();
    let mut need_types: HashSet<String> = HashSet::new();
    let mut need_classes: HashSet<String> = HashSet::new();
    let mut need_objs: HashSet<String> = HashSet::new();
    let mut need_os: HashSet<String> = HashSet::new();
    for a in &root_spec.module.assignments { need_types.insert(a.name.clone()); }
    for c in &root_spec.classes { need_classes.insert(c.name.clone()); }
    for o in &root_spec.objects { need_objs.insert(o.name.clone()); }
    for os in &root_spec.object_sets { need_os.insert(os.name.clone()); }
    for ig in &root_spec.module.imports {
        for sym in &ig.symbols {
            if assign_lookup.contains_key(sym) { need_types.insert(sym.clone()); }
            if class_lookup.contains_key(sym) { need_classes.insert(sym.clone()); }
            if obj_lookup.contains_key(sym) { need_objs.insert(sym.clone()); }
            if os_lookup.contains_key(sym) { need_os.insert(sym.clone()); }
        }
    }

    let (mut seen_t, mut seen_c, mut seen_o, mut seen_os) = (HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new());
    loop {
        let mut changed = false;
        let cur_t: Vec<String> = need_types.iter().filter(|n| !seen_t.contains(*n)).cloned().collect();
        for name in cur_t {
            seen_t.insert(name.clone());
            changed = true;
            if let Some(a) = assign_lookup.get(&name) {
                collect_type_refs(&a.ty, &mut need_types, &mut need_classes, &mut need_os);
            }
        }
        let cur_c: Vec<String> = need_classes.iter().filter(|n| !seen_c.contains(*n)).cloned().collect();
        for name in cur_c {
            seen_c.insert(name.clone());
            changed = true;
            if let Some(c) = class_lookup.get(&name) {
                for f in &c.fields {
                    if let Some(ty) = &f.ty { collect_type_refs(ty, &mut need_types, &mut need_classes, &mut need_os); }
                }
            }
        }
        let cur_os: Vec<String> = need_os.iter().filter(|n| !seen_os.contains(*n)).cloned().collect();
        for name in cur_os {
            seen_os.insert(name.clone());
            changed = true;
            if let Some(os) = os_lookup.get(&name) {
                need_classes.insert(os.class_name.clone());
                for entry in &os.entries {
                    match entry {
                        ObjectSetEntry::Ref(r) => { need_objs.insert(r.clone()); }
                        ObjectSetEntry::Inline(vs) => {
                            for (_, v) in vs {
                                if let ObjectFieldVal::Type(ty) = v {
                                    collect_type_refs(ty, &mut need_types, &mut need_classes, &mut need_os);
                                }
                            }
                        }
                    }
                }
            }
        }
        let cur_o: Vec<String> = need_objs.iter().filter(|n| !seen_o.contains(*n)).cloned().collect();
        for name in cur_o {
            seen_o.insert(name.clone());
            changed = true;
            if let Some(o) = obj_lookup.get(&name) {
                need_classes.insert(o.class_name.clone());
                for (_, v) in &o.values {
                    if let ObjectFieldVal::Type(ty) = v {
                        collect_type_refs(ty, &mut need_types, &mut need_classes, &mut need_os);
                    }
                }
            }
        }
        if !changed { break; }
    }

    // Preserve deterministic order: imported dependencies first, then root module.
    let mut ordered_mods: Vec<String> = module_order.into_iter().filter(|m| m != &root_name && visited_mods.contains(m)).collect();
    ordered_mods.push(root_name.clone());
    let mut assignments = Vec::new();
    let mut classes = Vec::new();
    let mut objects = Vec::new();
    let mut object_sets = Vec::new();
    let (mut added_a, mut added_c, mut added_o, mut added_os) = (HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new());
    for mname in &ordered_mods {
        let s = &modules_map[mname];
        for a in &s.module.assignments {
            if need_types.contains(&a.name) && added_a.insert(a.name.clone()) {
                assignments.push(a.clone());
            }
        }
        for c in &s.classes {
            if need_classes.contains(&c.name) && added_c.insert(c.name.clone()) {
                classes.push(c.clone());
            }
        }
        for o in &s.objects {
            if need_objs.contains(&o.name) && added_o.insert(o.name.clone()) {
                objects.push(o.clone());
            }
        }
        for os in &s.object_sets {
            if need_os.contains(&os.name) && added_os.insert(os.name.clone()) {
                object_sets.push(os.clone());
            }
        }
    }

    Ok(Spec {
        module: Module {
            name: root_spec.module.name,
            tagging: root_spec.module.tagging,
            extensibility_implied: root_spec.module.extensibility_implied,
            imports: Vec::new(),
            assignments,
        },
        classes,
        objects,
        object_sets,
    })
}

pub fn resolve_sources(sources: &[(&str, &str)], root_module: Option<&str>) -> Result<Spec, ResolveError> {
    let owned: Vec<(String, String)> = sources.iter().map(|(l, c)| ((*l).to_owned(), (*c).to_owned())).collect();
    resolve_loaded_sources(owned, &HashMap::new(), root_module)
}

fn read_asn1_lossy(path: &Path) -> std::io::Result<String> {
    fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

fn scan_include_dirs(include_dirs: &[PathBuf]) -> HashMap<String, (String, String)> {
    let mut map = HashMap::new();
    for dir in include_dirs {
        let Ok(rd) = fs::read_dir(dir) else { continue; };
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| {
            p.extension().and_then(|e| e.to_str()).is_some_and(|e| e == "asn" || e == "asn1")
        }).collect();
        entries.sort();
        for path in entries {
            let Ok(content) = read_asn1_lossy(&path) else { continue; };
            let Ok(tokens) = Lexer::new(&content).tokenize() else { continue; };
            let label = path.display().to_string();
            for (mname, _) in extract_module_headers(&tokens) {
                map.entry(mname).or_insert_with(|| (label.clone(), content.clone()));
            }
        }
    }
    map
}

pub fn resolve_files(paths: &[PathBuf], include_dirs: &[PathBuf], root_module: Option<&str>) -> Result<Spec, ResolveError> {
    if paths.is_empty() {
        return Err(ResolveError { message: "no input ASN.1 files specified".to_owned() });
    }
    let mut explicit = Vec::new();
    for p in paths {
        let content = read_asn1_lossy(p).map_err(|e| ResolveError { message: format!("failed to read {}: {e}", p.display()) })?;
        explicit.push((p.display().to_string(), content));
    }
    let candidates = if include_dirs.is_empty() { HashMap::new() } else { scan_include_dirs(include_dirs) };
    resolve_loaded_sources(explicit, &candidates, root_module)
}

pub fn is_asn1_file(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e == "asn" || e == "asn1")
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

    #[test]
    fn resolves_multifile_imports_reverse_order_with_class_and_comments() {
        let main_src = r#"
            /* outer /* nested */ block comment */
            Main-Mod { itu-t (0) identified-organization (4) 1 2 }
            DEFINITIONS AUTOMATIC TAGS EXTENSIBILITY IMPLIED ::=
            BEGIN
            EXPORTS ALL;
            IMPORTS
                CommonId, maxItems, EXT-IE
                FROM Common-Mod { itu-t (0) identified-organization (4) 1 1 };
            ie-One EXT-IE ::= { ID 1 TYPE CommonId }
            Items ::= EXT-IE ::= { ie-One }
            END
        "#;
        let main_fixed = main_src.replace("Items ::= EXT-IE ::=", "Items EXT-IE ::=");
        let common_src = r#"
            Common-Mod { itu-t (0) identified-organization (4) 1 1 }
            DEFINITIONS AUTOMATIC TAGS ::=
            BEGIN
            maxItems INTEGER ::= 8
            CommonId ::= INTEGER (0..maxItems)
            EXT-IE ::= CLASS {
                &id INTEGER (0..255) UNIQUE,
                &Type
            } WITH SYNTAX {
                ID &id
                TYPE &Type
            }
            UnusedType ::= BOOLEAN
            END
        "#;
        let spec = resolve_sources(&[("main.asn", &main_fixed), ("common.asn", common_src)], Some("Main-Mod"))
            .expect("resolve failed");
        assert_eq!(spec.module.name, "Main-Mod");
        assert!(spec.module.assignments.iter().any(|a| a.name == "CommonId"));
        assert!(!spec.module.assignments.iter().any(|a| a.name == "UnusedType"));
        assert_eq!(spec.classes.len(), 1);
        assert_eq!(spec.objects.len(), 1);
        assert_eq!(spec.object_sets.len(), 1);
    }

    #[test]
    fn rejects_missing_import_symbol_and_module() {
        let m1 = "A DEFINITIONS AUTOMATIC TAGS ::= BEGIN IMPORTS Missing FROM B; END";
        let b1 = "B DEFINITIONS AUTOMATIC TAGS ::= BEGIN Ok ::= BOOLEAN END";
        assert!(resolve_sources(&[("a.asn", m1), ("b.asn", b1)], Some("A")).is_err());
        let m2 = "A DEFINITIONS AUTOMATIC TAGS ::= BEGIN IMPORTS X FROM NoSuchMod; END";
        assert!(resolve_sources(&[("a.asn", m2)], Some("A")).is_err());
    }

    #[test]
    fn parses_multiple_modules_in_one_file() {
        let src = r#"
            ModA DEFINITIONS AUTOMATIC TAGS ::= BEGIN A ::= BOOLEAN END
            ModB DEFINITIONS AUTOMATIC TAGS ::= BEGIN IMPORTS A FROM ModA; B ::= SEQUENCE { a A } END
        "#;
        let specs = parse_specs(src).expect("parse_specs failed");
        assert_eq!(specs.len(), 2);
        let merged = resolve_sources(&[("all.asn", src)], Some("ModB")).expect("resolve failed");
        assert_eq!(merged.module.assignments.len(), 2);
    }

    #[test]
    fn parses_unparenthesized_size_and_hex_bin_defaults() {
        let src = "RealSyntax DEFINITIONS AUTOMATIC TAGS ::= BEGIN Path ::= SEQUENCE SIZE(1..40) OF BOOLEAN Raw ::= OCTET STRING SIZE(4) Rec ::= SEQUENCE { flags BIT STRING DEFAULT '00 01'H, mask BIT STRING DEFAULT '1010'B } END";
        let m = parse_module(src).expect("parse failed");
        assert!(matches!(&m.assignments[0].ty, TypeExpr::SequenceOf { size: Some(r), .. } if r.min == 1 && r.max == 40));
        assert!(matches!(&m.assignments[1].ty, TypeExpr::OctetString { size: Some(r) } if r.min == 4 && r.max == 4));
        match &m.assignments[2].ty {
            TypeExpr::Sequence { fields, .. } => {
                assert_eq!(fields[0].default, Some(DefaultValue::HexBytes(vec![0x00, 0x01])));
                assert_eq!(fields[1].default, Some(DefaultValue::BitString { bytes: vec![0xA0], bit_len: 4 }));
            }
            other => panic!("expected Sequence, got {other:?}"),
        }
    }

    #[test]
    fn parses_with_components_and_ref_constraints() {
        let src = "Wc DEFINITIONS AUTOMATIC TAGS ::= BEGIN Uint8 ::= INTEGER (0..255) Payload ::= SEQUENCE { ver Uint8(3), data BOOLEAN OPTIONAL, extra BOOLEAN OPTIONAL, ... } (WITH COMPONENTS { ..., data PRESENT } | WITH COMPONENTS { ..., extra PRESENT }) END";
        let m = parse_module(src).expect("parse failed");
        assert_eq!(m.assignments.len(), 2);
    }

    #[test]
    fn parses_bit_string_all_except_constraint() {
        let src = "Ae DEFINITIONS AUTOMATIC TAGS ::= BEGIN EndEntityType ::= BIT STRING { app (0), enrol (1) } (SIZE (8)) (ALL EXCEPT {}) END";
        let m = parse_module(src).expect("parse failed");
        assert!(matches!(&m.assignments[0].ty, TypeExpr::BitString { size: Some(r), named } if r.min == 8 && r.max == 8 && named.len() == 2));
    }

    #[test]
    fn parses_min_max_range_constraints() {
        let src = "Mm DEFINITIONS AUTOMATIC TAGS ::= BEGIN Poly ::= SEQUENCE SIZE(3..MAX) OF BOOLEAN Unb ::= INTEGER (0..MAX) END";
        let m = parse_module(src).expect("parse failed");
        assert!(matches!(&m.assignments[0].ty, TypeExpr::SequenceOf { size: None, .. }));
        assert!(matches!(&m.assignments[1].ty, TypeExpr::Integer { range: None, .. }));
    }

    #[test]
    fn parses_with_successors_and_int_range_ext_values() {
        let dep = "Cdd { 0 4 0 5 1 1 } DEFINITIONS AUTOMATIC TAGS ::= BEGIN IviId ::= INTEGER(1..32767,..., 8388607) END";
        let main = "Cam { 0 4 0 5 1 2 } DEFINITIONS AUTOMATIC TAGS ::= BEGIN IMPORTS IviId FROM Cdd { 0 4 0 5 1 1 } WITH SUCCESSORS; Wrap ::= SEQUENCE { id IviId } END";
        let spec = resolve_sources(&[("cam.asn", main), ("cdd.asn", dep)], Some("Cam")).expect("resolve failed");
        assert!(spec.module.assignments.iter().any(|a| a.name == "IviId"));
        match &spec.module.assignments.iter().find(|a| a.name == "IviId").unwrap().ty {
            TypeExpr::Integer { range: Some(r), .. } => {
                assert_eq!(r.min, 1);
                assert_eq!(r.max, 32767);
                assert!(r.extensible);
            }
            other => panic!("expected Integer, got {other:?}"),
        }
    }

    #[test]
    fn parses_outer_extensible_size_and_typed_int_const() {
        let src = "R2 DEFINITIONS AUTOMATIC TAGS ::= BEGIN ExtId ::= INTEGER (0..255) c1 ExtId ::= 1 Zones ::= SEQUENCE (SIZE(1..16), ...) OF BOOLEAN END";
        let m = parse_module(src).expect("parse failed");
        assert_eq!(m.assignments.len(), 2);
        assert!(matches!(&m.assignments[1].ty, TypeExpr::SequenceOf { size: Some(r), .. } if r.min == 1 && r.max == 16 && r.extensible));
    }

    #[test]
    fn expands_components_of_root_fields() {
        let src = "Co DEFINITIONS AUTOMATIC TAGS ::= BEGIN Base ::= SEQUENCE { a BOOLEAN, b INTEGER (0..7), ..., extOnly BOOLEAN } Child ::= SEQUENCE { COMPONENTS OF Base, c BOOLEAN, ... } END";
        let m = parse_module(src).expect("parse failed");
        match &m.assignments[1].ty {
            TypeExpr::Sequence { fields, extensible, .. } => {
                assert!(*extensible);
                assert_eq!(fields.len(), 3);
                assert_eq!(fields[0].name, "a");
                assert_eq!(fields[1].name, "b");
                assert_eq!(fields[2].name, "c");
            }
            other => panic!("expected Sequence, got {other:?}"),
        }
    }

    #[test]
    fn parses_and_monomorphizes_parameterized_types() {
        let src = r#"
            ParamDemo DEFINITIONS AUTOMATIC TAGS ::= BEGIN
            EXT-TYPE ::= CLASS {
                &extId INTEGER (0..255) UNIQUE,
                &ExtContent
            } WITH SYNTAX {
                &ExtContent IDENTIFIED BY &extId
            }
            MyExts EXT-TYPE ::= { { BOOLEAN IDENTIFIED BY 1 } }
            Extension {EXT-TYPE : ExtensionTypes} ::= SEQUENCE {
                id      EXT-TYPE.&extId({ExtensionTypes}),
                content EXT-TYPE.&ExtContent({ExtensionTypes}{@.id})
            }
            Wrapper ::= SEQUENCE {
                ext Extension{{MyExts}}
            }
            END
        "#;
        let spec = parse_spec(src).expect("parse_spec failed");
        let inst = spec.module.assignments.iter().find(|a| a.name == "Extension-MyExts").expect("missing monomorphized Extension-MyExts");
        match &inst.ty {
            TypeExpr::Sequence { fields, .. } => {
                assert_eq!(fields.len(), 2);
                assert!(matches!(&fields[0].ty, TypeExpr::OpenType { object_set: Some(os), .. } if os == "MyExts"));
                assert!(matches!(&fields[1].ty, TypeExpr::OpenType { object_set: Some(os), at_field: Some(at), .. } if os == "MyExts" && at == "id"));
            }
            other => panic!("expected Sequence, got {other:?}"),
        }
    }
}
