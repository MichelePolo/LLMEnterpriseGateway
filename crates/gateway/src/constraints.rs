//! The `x-gateway-constraints` request header (ADR-0054,
//! docs/spec/inference-api.md#vincoli-della-richiesta): an RFC 9651 Dictionary, read more
//! strictly than the RFC where a lax reading could drop a constraint.
//!
//! This is a port of the reference reader `spec/tools/constraints.py`, rule by rule and in
//! the same order; the test replays its vectors (`spec/fixtures/constraints/0.1`). The
//! parser covers the whole RFC 9651 grammar, so that a value of another type (a Date, a
//! Byte Sequence) is a `type` error and not a `syntax` one, as in the reference.

use axum::http::HeaderMap;
use lgw_canonical::{
    CanonicalError, ConstraintMode, DeploymentFamily, ErrorCategory, GatewayCode,
    RequestConstraints,
};

pub const HEADER: &str = "x-gateway-constraints";

/// Longest combined field value, in bytes.
const MAX_BYTES: usize = 1024;

/// Why the header is refused: the `reason` of the vectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    TooLong,
    Empty,
    Syntax,
    DuplicateKey,
    UnknownKey,
    Parameters,
    Type,
    UnknownMode,
    EmptyFamilies,
    UnknownFamily,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TooLong => "too_long",
            Self::Empty => "empty",
            Self::Syntax => "syntax",
            Self::DuplicateKey => "duplicate_key",
            Self::UnknownKey => "unknown_key",
            Self::Parameters => "parameters",
            Self::Type => "type",
            Self::UnknownMode => "unknown_mode",
            Self::EmptyFamilies => "empty_families",
            Self::UnknownFamily => "unknown_family",
        }
    }

    fn explain(self) -> &'static str {
        match self {
            Self::TooLong => "più di 1024 byte",
            Self::Empty => "valore vuoto",
            Self::Syntax => "non è un dizionario RFC 9651",
            Self::DuplicateKey => "una chiave ripetuta",
            Self::UnknownKey => "chiavi ammesse: local, families, fallback, mode",
            Self::Parameters => "parametri non ammessi",
            Self::Type => {
                "local e fallback sono Boolean, mode un Token, families una Inner List di Token"
            }
            Self::UnknownMode => "mode è compatible, strict o native",
            Self::EmptyFamilies => "families vuoto",
            Self::UnknownFamily => {
                "famiglie ammesse: anthropic, openai, xai, google, openai_compatible, ollama, \
                 vllm, lmstudio"
            }
        }
    }
}

/// The constraints of a request: `Ok(None)` without the header, `400 constraints_invalid`
/// with the reason in the message when it cannot be read. Several field lines count as one.
pub fn from_headers(headers: &HeaderMap) -> Result<Option<RequestConstraints>, CanonicalError> {
    let mut lines = headers.get_all(HEADER).iter().peekable();
    if lines.peek().is_none() {
        return Ok(None);
    }
    read(lines.map(|v| v.as_bytes()))
        .map(Some)
        .map_err(|r| CanonicalError {
            category: ErrorCategory::InvalidRequest,
            retryable: false,
            retry_after: None,
            message: format!(
                "L'header {HEADER} non si legge: {} ({})",
                r.as_str(),
                r.explain()
            ),
            field: Some(HEADER.into()),
            code: Some(GatewayCode::ConstraintsInvalid),
            provider: None,
        })
}

/// Reads the header from its field lines, combined with `", "`.
pub fn read<'a>(lines: impl IntoIterator<Item = &'a [u8]>) -> Result<RequestConstraints, Reason> {
    let value = lines.into_iter().collect::<Vec<_>>().join(&b", "[..]);
    if value.len() > MAX_BYTES {
        return Err(Reason::TooLong);
    }
    if value.iter().all(|b| matches!(b, b' ' | b'\t')) {
        return Err(Reason::Empty);
    }
    let members = parse_dictionary(&value).map_err(|_| Reason::Syntax)?;
    for (i, (key, _)) in members.iter().enumerate() {
        if members[..i].iter().any(|(k, _)| k == key) {
            return Err(Reason::DuplicateKey);
        }
    }
    let mut out = RequestConstraints::default();
    for (key, member) in members {
        if !matches!(key.as_str(), "local" | "families" | "fallback" | "mode") {
            return Err(Reason::UnknownKey);
        }
        let has_parameters = match &member {
            Member::Item(item) => item.parameters,
            Member::Inner(items, parameters) => *parameters || items.iter().any(|i| i.parameters),
        };
        if has_parameters {
            return Err(Reason::Parameters);
        }
        match (key.as_str(), member) {
            (
                "local" | "fallback",
                Member::Item(Item {
                    bare: Bare::Boolean(b),
                    ..
                }),
            ) => {
                if key == "local" {
                    out.local = b;
                } else {
                    out.fallback = b;
                }
            }
            (
                "mode",
                Member::Item(Item {
                    bare: Bare::Token(t),
                    ..
                }),
            ) => {
                out.mode = match t.as_str() {
                    "compatible" => ConstraintMode::Compatible,
                    "strict" => ConstraintMode::Strict,
                    "native" => ConstraintMode::Native,
                    _ => return Err(Reason::UnknownMode),
                };
            }
            ("families", Member::Inner(items, _)) => {
                let mut names = Vec::with_capacity(items.len());
                for item in items {
                    let Bare::Token(t) = item.bare else {
                        return Err(Reason::Type);
                    };
                    names.push(t);
                }
                if names.is_empty() {
                    return Err(Reason::EmptyFamilies);
                }
                let mut families = names
                    .iter()
                    .map(|n| DeploymentFamily::from_name(n))
                    .collect::<Option<Vec<_>>>()
                    .ok_or(Reason::UnknownFamily)?;
                families.sort_by_key(|f| f.as_str());
                families.dedup();
                out.families = Some(families);
            }
            _ => return Err(Reason::Type),
        }
    }
    Ok(out)
}

/// A bare item; only the values the rules look at are kept.
enum Bare {
    Number,
    String,
    Token(String),
    Bytes,
    Boolean(bool),
    Date,
    DisplayString,
}

struct Item {
    bare: Bare,
    parameters: bool,
}

enum Member {
    Item(Item),
    /// The items and whether the list itself has parameters.
    Inner(Vec<Item>, bool),
}

/// Any parse failure: the reader only needs to know that it failed.
struct Invalid;

type Parsed<T> = Result<T, Invalid>;

struct Input<'a> {
    s: &'a [u8],
    pos: usize,
}

impl Input<'_> {
    fn is_empty(&self) -> bool {
        self.pos >= self.s.len()
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.pos).copied()
    }

    fn take(&mut self) -> Parsed<u8> {
        let c = self.peek().ok_or(Invalid)?;
        self.pos += 1;
        Ok(c)
    }

    fn skip(&mut self, chars: &[u8]) {
        while self.peek().is_some_and(|c| chars.contains(&c)) {
            self.pos += 1;
        }
    }

    fn take_while(&mut self, accept: impl Fn(u8) -> bool) {
        while self.peek().is_some_and(&accept) {
            self.pos += 1;
        }
    }
}

fn is_tchar(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c)
}

fn is_key_char(c: u8) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || b"_-.*".contains(&c)
}

fn is_base64_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"+/=".contains(&c)
}

/// RFC 9651 section 4.2.2, keeping repeated keys.
fn parse_dictionary(s: &[u8]) -> Parsed<Vec<(String, Member)>> {
    if !s.is_ascii() {
        return Err(Invalid);
    }
    let mut inp = Input { s, pos: 0 };
    inp.skip(b" ");
    let mut members = Vec::new();
    while !inp.is_empty() {
        let key = parse_key(&mut inp)?;
        let member = if inp.peek() == Some(b'=') {
            inp.pos += 1;
            parse_item_or_inner_list(&mut inp)?
        } else {
            Member::Item(Item {
                bare: Bare::Boolean(true),
                parameters: parse_parameters(&mut inp)?,
            })
        };
        members.push((key, member));
        inp.skip(b" \t");
        if inp.is_empty() {
            break;
        }
        if inp.take()? != b',' {
            return Err(Invalid);
        }
        inp.skip(b" \t");
        if inp.is_empty() {
            return Err(Invalid);
        }
    }
    Ok(members)
}

fn parse_item_or_inner_list(inp: &mut Input<'_>) -> Parsed<Member> {
    if inp.peek() == Some(b'(') {
        parse_inner_list(inp)
    } else {
        parse_item(inp).map(Member::Item)
    }
}

fn parse_inner_list(inp: &mut Input<'_>) -> Parsed<Member> {
    inp.pos += 1;
    let mut items = Vec::new();
    while !inp.is_empty() {
        inp.skip(b" ");
        if inp.peek() == Some(b')') {
            inp.pos += 1;
            return Ok(Member::Inner(items, parse_parameters(inp)?));
        }
        items.push(parse_item(inp)?);
        if !matches!(inp.peek(), Some(b' ' | b')')) {
            return Err(Invalid);
        }
    }
    Err(Invalid)
}

fn parse_item(inp: &mut Input<'_>) -> Parsed<Item> {
    Ok(Item {
        bare: parse_bare_item(inp)?,
        parameters: parse_parameters(inp)?,
    })
}

fn parse_bare_item(inp: &mut Input<'_>) -> Parsed<Bare> {
    match inp.peek().ok_or(Invalid)? {
        b'-' | b'0'..=b'9' => parse_number(inp).map(|_| Bare::Number),
        b'"' => parse_string(inp),
        c if c.is_ascii_alphabetic() || c == b'*' => Ok(parse_token(inp)),
        b':' => parse_bytes(inp),
        b'?' => parse_boolean(inp),
        b'@' => parse_date(inp),
        b'%' => parse_display_string(inp),
        _ => Err(Invalid),
    }
}

/// True if there is at least one parameter.
fn parse_parameters(inp: &mut Input<'_>) -> Parsed<bool> {
    let mut any = false;
    while inp.peek() == Some(b';') {
        inp.pos += 1;
        inp.skip(b" ");
        parse_key(inp)?;
        if inp.peek() == Some(b'=') {
            inp.pos += 1;
            parse_bare_item(inp)?;
        }
        any = true;
    }
    Ok(any)
}

fn parse_key(inp: &mut Input<'_>) -> Parsed<String> {
    if !inp
        .peek()
        .is_some_and(|c| c.is_ascii_lowercase() || c == b'*')
    {
        return Err(Invalid);
    }
    let start = inp.pos;
    inp.take_while(is_key_char);
    Ok(String::from_utf8_lossy(&inp.s[start..inp.pos]).into_owned())
}

/// RFC 9651 section 4.2.4. True for an Integer, false for a Decimal.
fn parse_number(inp: &mut Input<'_>) -> Parsed<bool> {
    if inp.peek() == Some(b'-') {
        inp.pos += 1;
    }
    if !inp.peek().is_some_and(|c| c.is_ascii_digit()) {
        return Err(Invalid);
    }
    let (mut len, mut decimal, mut fraction) = (0usize, false, 0usize);
    while let Some(c) = inp.peek() {
        if c.is_ascii_digit() {
            len += 1;
            if decimal {
                fraction += 1;
            }
        } else if !decimal && c == b'.' {
            if len > 12 {
                return Err(Invalid);
            }
            len += 1;
            decimal = true;
        } else {
            break;
        }
        inp.pos += 1;
        if (!decimal && len > 15) || (decimal && len > 16) {
            return Err(Invalid);
        }
    }
    if decimal && (fraction == 0 || fraction > 3) {
        return Err(Invalid);
    }
    Ok(!decimal)
}

fn parse_string(inp: &mut Input<'_>) -> Parsed<Bare> {
    inp.pos += 1;
    loop {
        match inp.take()? {
            b'\\' => {
                if !matches!(inp.take()?, b'"' | b'\\') {
                    return Err(Invalid);
                }
            }
            b'"' => return Ok(Bare::String),
            c if !(0x20..=0x7e).contains(&c) => return Err(Invalid),
            _ => {}
        }
    }
}

fn parse_token(inp: &mut Input<'_>) -> Bare {
    let start = inp.pos;
    inp.pos += 1;
    inp.take_while(|c| is_tchar(c) || c == b':' || c == b'/');
    Bare::Token(String::from_utf8_lossy(&inp.s[start..inp.pos]).into_owned())
}

/// RFC 9651 section 4.2.7, with the base64 rule of the reference reader: "=" only at the
/// end and never more than the last group needs, no lone character in the last group.
fn parse_bytes(inp: &mut Input<'_>) -> Parsed<Bare> {
    inp.pos += 1;
    let rest = &inp.s[inp.pos..];
    let end = rest.iter().position(|c| *c == b':').ok_or(Invalid)?;
    let chunk = &rest[..end];
    if !chunk.iter().all(|c| is_base64_char(*c)) {
        return Err(Invalid);
    }
    let data_len = chunk.len() - chunk.iter().rev().take_while(|c| **c == b'=').count();
    let missing = (4 - data_len % 4) % 4;
    if chunk[..data_len].contains(&b'=') || data_len % 4 == 1 || chunk.len() - data_len > missing {
        return Err(Invalid);
    }
    inp.pos += end + 1;
    Ok(Bare::Bytes)
}

fn parse_boolean(inp: &mut Input<'_>) -> Parsed<Bare> {
    inp.pos += 1;
    match inp.take()? {
        b'1' => Ok(Bare::Boolean(true)),
        b'0' => Ok(Bare::Boolean(false)),
        _ => Err(Invalid),
    }
}

fn parse_date(inp: &mut Input<'_>) -> Parsed<Bare> {
    inp.pos += 1;
    if parse_number(inp)? {
        Ok(Bare::Date)
    } else {
        Err(Invalid)
    }
}

fn parse_display_string(inp: &mut Input<'_>) -> Parsed<Bare> {
    inp.pos += 1;
    if inp.take()? != b'"' {
        return Err(Invalid);
    }
    let mut raw = Vec::new();
    loop {
        match inp.take()? {
            b'%' => {
                let pair = [inp.take()?, inp.take()?];
                let hex = |c: u8| match c {
                    b'0'..=b'9' => Some(c - b'0'),
                    b'a'..=b'f' => Some(c - b'a' + 10),
                    _ => None,
                };
                let (Some(hi), Some(lo)) = (hex(pair[0]), hex(pair[1])) else {
                    return Err(Invalid);
                };
                raw.push(hi << 4 | lo);
            }
            b'"' => {
                return String::from_utf8(raw)
                    .map(|_| Bare::DisplayString)
                    .map_err(|_| Invalid);
            }
            c if !(0x20..=0x7e).contains(&c) => return Err(Invalid),
            c => raw.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use serde_json::Value;

    /// The reader gives the reference's answer for every vector. `LGW_CONSTRAINT_VECTORS`
    /// points to another file in the same format, for example vectors generated at random
    /// and answered by `spec/tools/constraints.py`.
    #[test]
    fn vectors() {
        let path = std::env::var("LGW_CONSTRAINT_VECTORS").unwrap_or_else(|_| {
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../spec/fixtures/constraints/0.1/vectors.json"
            )
            .to_string()
        });
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let vectors = doc["vectors"].as_array().unwrap();
        assert!(vectors.len() > 40);
        for v in vectors {
            let name = v["name"].as_str().unwrap();
            let lines: Vec<&str> = v["headers"]
                .as_array()
                .unwrap()
                .iter()
                .map(|h| h.as_str().unwrap())
                .collect();
            let got = read(lines.iter().map(|l| l.as_bytes()));
            if v["accepted"].as_bool().unwrap() {
                let c = got.unwrap_or_else(|r| panic!("{name}: refused with {}", r.as_str()));
                assert_eq!(serde_json::to_value(c).unwrap(), v["constraints"], "{name}");
            } else {
                let reason = got.err().map(Reason::as_str);
                assert_eq!(reason, v["reason"].as_str(), "{name}");
            }
        }
    }

    #[test]
    fn absent_header_means_no_constraints() {
        assert_eq!(from_headers(&HeaderMap::new()).unwrap(), None);
    }

    #[test]
    fn several_field_lines_are_one_header() {
        let mut h = HeaderMap::new();
        h.append(HEADER, HeaderValue::from_static("local"));
        h.append(HEADER, HeaderValue::from_static("fallback=?0"));
        let c = from_headers(&h).unwrap().unwrap();
        assert!(c.local && !c.fallback);
    }

    #[test]
    fn a_refusal_names_the_reason_and_the_code() {
        let mut h = HeaderMap::new();
        h.insert(HEADER, HeaderValue::from_static("local, local=?0"));
        let e = from_headers(&h).unwrap_err();
        assert_eq!(e.category, ErrorCategory::InvalidRequest);
        assert_eq!(e.code, Some(GatewayCode::ConstraintsInvalid));
        assert!(e.message.contains("duplicate_key"), "{}", e.message);
    }

    /// Bytes outside ASCII, which a header can carry as obs-text, are a syntax error.
    #[test]
    fn obs_text_is_a_syntax_error() {
        assert_eq!(read([&b"local=?1, mode=\xe9"[..]]), Err(Reason::Syntax));
    }
}
