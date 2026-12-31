//! The text of a request body, and the content that is not text
//! (docs/spec/guardrails.md#la-richiesta).
//!
//! It walks the body as the client sent it, not the canonical request: in faithful mode
//! that body reaches the provider, with the fields the gateway does not know.

use std::borrow::Cow;
use std::collections::BTreeSet;

use lgw_canonical::Dialect;
use lgw_spi::Unread;
use serde_json::{Map, Value};

#[derive(Debug, Default)]
pub(crate) struct Texts<'a> {
    /// Every string and whole number, each on its own.
    pub found: Vec<Text<'a>>,
    pub unread: BTreeSet<Unread>,
}

/// A tool often gives JSON inside a string: a text with a backslash is read as it is and
/// with the escapes decoded, and the higher count of matches is the one that holds.
#[derive(Debug)]
pub(crate) struct Text<'a> {
    pub raw: Cow<'a, str>,
    decoded: Option<String>,
}

impl<'a> Text<'a> {
    fn new(raw: impl Into<Cow<'a, str>>) -> Self {
        let raw = raw.into();
        let decoded = raw.contains('\\').then(|| Unescape::whole(&raw));
        Self { raw, decoded }
    }

    /// The matches `count` finds in the text.
    pub fn matches(&self, count: impl Fn(&str) -> usize) -> u64 {
        let decoded = self.decoded.as_deref().map_or(0, &count);
        count(&self.raw).max(decoded) as u64
    }
}

/// The texts of what a tool of the provider got or gave back.
pub(crate) fn of_payload(payload: &Value) -> Vec<Text<'_>> {
    let mut texts = Texts::default();
    texts.walk(payload);
    texts.found
}

/// The texts of what goes to an MCP server: data, whatever its fields are called.
pub(crate) fn of_params(params: &Map<String, Value>) -> Vec<Text<'_>> {
    let mut texts = Texts::default();
    params.values().for_each(|v| texts.data(v));
    texts.found
}

/// Reads a result of an MCP server, its error or a notification
/// (docs/spec/mcp.md#guardrail).
pub(crate) fn of_mcp_result(result: &Map<String, Value>) -> Texts<'_> {
    let mut texts = Texts::default();
    for (name, value) in result {
        match (name.as_str(), value) {
            // Words of the gateway: a rule on "private" must not stop every resource.
            ("resultType" | "cacheScope", _) => {}
            ("content" | "contents", Value::Array(blocks)) => {
                blocks.iter().for_each(|b| texts.mcp_content(b));
            }
            ("messages", Value::Array(messages)) => {
                messages.iter().for_each(|m| texts.mcp_message(m));
            }
            (_, value) => texts.data(value),
        }
    }
    texts
}

/// Reads a body. The names of the fields are not text.
pub(crate) fn read(dialect: Dialect, body: &Value) -> Texts<'_> {
    let mut texts = Texts::default();
    let tokens = dialect == Dialect::Embeddings && has_tokens(body);
    if tokens {
        texts.unread.insert(Unread::Tokens);
    }
    let Some(fields) = body.as_object() else {
        return texts;
    };
    // The input of a body holds messages, or the texts of an embedding: not data of a tool.
    texts.fields(fields, &["input"]);
    if let Some(input) = fields.get("input").filter(|_| !tokens) {
        texts.walk(input);
    }
    texts
}

/// Embedding input the client already turned into tokens.
fn has_tokens(body: &Value) -> bool {
    body["input"]
        .as_array()
        .is_some_and(|a| a.iter().any(|v| v.is_number() || v.is_array()))
}

/// The kind of a block that carries the bytes of a file, or a pointer to them.
fn media(node: &Map<String, Value>) -> Option<Unread> {
    let kind = match node.get("type")?.as_str()? {
        // Without a source these are ordinary values, for example in a JSON Schema.
        "image" if node.contains_key("source") => Unread::Image,
        "document" if node.contains_key("source") => Unread::Document,
        "image_url" | "input_image" => Unread::Image,
        "file" | "input_file" => Unread::Document,
        _ => return None,
    };
    // A document whose source is text or blocks of text is read like any other text. In the
    // other blocks a source means nothing to the provider.
    let source = node.get("source").and_then(|s| s["type"].as_str());
    let of_text = node["type"] == "document" && matches!(source, Some("text" | "content"));
    (!of_text).then_some(kind)
}

/// JSON text with the escapes of its strings decoded, so that `\nIT60...` does not hide an
/// IBAN behind the letter of the escape. Fragments of a stream go through one decoder: an
/// escape cut between two of them waits for its end.
#[derive(Debug, Default)]
pub(crate) struct Unescape {
    /// The start of an escape: `\` and up to three digits after `\u`.
    cut: String,
}

impl Unescape {
    /// A text that is all there: an escape cut at its end is read as it is.
    fn whole(raw: &str) -> String {
        let mut unescape = Self::default();
        let mut out = unescape.decode(raw);
        let cut = unescape.cut.as_str();
        out.push_str(cut.strip_prefix("\\u").map_or(cut, |_| &cut[1..]));
        out
    }

    pub fn decode(&mut self, raw: &str) -> String {
        let mut out = String::with_capacity(raw.len());
        for c in raw.chars() {
            if self.cut.is_empty() {
                match c {
                    '\\' => self.cut.push(c),
                    c => out.push(c),
                }
                continue;
            }
            let in_code_point = self.cut.len() > 1;
            if (in_code_point && c.is_ascii_hexdigit()) || (!in_code_point && c == 'u') {
                self.cut.push(c);
                if self.cut.len() == 6 {
                    let code = u32::from_str_radix(&self.cut[2..], 16).unwrap_or_default();
                    // Half of a surrogate pair: no rule looks for what the pair means.
                    out.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
                    self.cut.clear();
                }
                continue;
            }
            if in_code_point {
                // Not JSON: nothing is hidden, the characters are read as they are.
                out.push_str(&std::mem::take(&mut self.cut)[1..]);
                match c {
                    '\\' => self.cut.push(c),
                    c => out.push(c),
                }
                continue;
            }
            self.cut.clear();
            out.push(match c {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                'b' => '\u{8}',
                'f' => '\u{c}',
                c => c,
            });
        }
        out
    }
}

/// A field that is a string.
fn text_field<'a>(node: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    node.get(key).and_then(Value::as_str)
}

impl<'a> Texts<'a> {
    /// Data of a tool: what it gets or declares, whatever its fields are called.
    fn data(&mut self, node: &'a Value) {
        match node {
            Value::Array(a) => a.iter().for_each(|v| self.data(v)),
            Value::Object(o) => o.values().for_each(|v| self.data(v)),
            v => self.walk(v),
        }
    }

    /// A block of content, or the contents of a resource: the bytes are declared, not read.
    fn mcp_content(&mut self, node: &'a Value) {
        let Value::Object(fields) = node else {
            return self.data(node);
        };
        let binary = match text_field(fields, "type") {
            Some("image") => Some(Unread::Image),
            Some("audio") => Some(Unread::Document),
            _ => None,
        };
        for (name, value) in fields {
            match (name.as_str(), value, binary) {
                ("data", Value::String(_), Some(kind)) => {
                    self.unread.insert(kind);
                }
                ("blob", Value::String(_), _) => {
                    self.unread.insert(Unread::Document);
                }
                ("resource", value, _) => self.mcp_content(value),
                (_, value, _) => self.data(value),
            }
        }
    }

    /// A message of a prompt.
    fn mcp_message(&mut self, node: &'a Value) {
        let Value::Object(fields) = node else {
            return self.data(node);
        };
        for (name, value) in fields {
            match (name.as_str(), value) {
                ("content", Value::Array(blocks)) => {
                    blocks.iter().for_each(|b| self.mcp_content(b));
                }
                ("content", block) => self.mcp_content(block),
                (_, value) => self.data(value),
            }
        }
    }

    fn walk(&mut self, node: &'a Value) {
        match node {
            Value::String(s) => self.found.push(Text::new(s.as_str())),
            Value::Number(n) if !n.is_f64() => self.found.push(Text::new(n.to_string())),
            Value::Array(a) => a.iter().for_each(|v| self.walk(v)),
            Value::Object(o) => self.object(o),
            _ => {}
        }
    }

    fn object(&mut self, node: &'a Map<String, Value>) {
        if let Some(kind) = media(node) {
            self.unread.insert(kind);
            return self.file(node);
        }
        match node.get("type").and_then(Value::as_str) {
            Some("redacted_thinking") => self.encrypted(node, "data"),
            // The signature of a thinking block carries the whole reasoning, encrypted.
            Some("thinking") => self.encrypted(node, "signature"),
            _ => self.encrypted(node, "encrypted_content"),
        }
    }

    /// Reads an object except the field the provider encrypted, when it is a string.
    fn encrypted(&mut self, node: &'a Map<String, Value>, field: &str) {
        match text_field(node, field) {
            Some(value) => {
                if !value.is_empty() {
                    self.unread.insert(Unread::Encrypted);
                }
                self.fields(node, &[field]);
            }
            None => self.fields(node, &[]),
        }
    }

    /// Reads what surrounds the bytes of a file: title, name, address.
    fn file(&mut self, node: &'a Map<String, Value>) {
        const NESTED: [&str; 3] = ["source", "file", "image_url"];
        const OPAQUE: [&str; 4] = ["data", "file_data", "image_url", "url"];
        let nested = |k: &&str| node.get(*k).is_some_and(Value::is_object);
        let nested: Vec<&str> = NESTED.into_iter().filter(nested).collect();
        let inner = nested.iter().filter_map(|k| node[*k].as_object());
        for (depth, holder) in std::iter::once(node).chain(inner).enumerate() {
            let is_text = |k: &&str| text_field(holder, k).is_some();
            let mut skip: Vec<&str> = OPAQUE.into_iter().filter(is_text).collect();
            if depth == 0 {
                skip.extend(&nested);
            }
            self.fields(holder, &skip);
            for key in ["url", "image_url"] {
                if let Some(address) = text_field(holder, key)
                    && !address.starts_with("data:")
                {
                    self.found.push(Text::new(address));
                }
            }
        }
    }

    fn fields(&mut self, node: &'a Map<String, Value>, skip: &[&str]) {
        for (key, value) in node {
            match (key.as_str(), value) {
                (k, _) if skip.contains(&k) => {}
                ("input" | "tools", v) => self.data(v),
                (_, v) => self.walk(v),
            }
        }
    }
}
