//! Addresses of resources and the templates that admit them.

use regex::Regex;

/// Longest address accepted, in characters.
const MAX_URI: usize = 2048;

/// One segment: no `/`, `?`, `#`, not even encoded. The address was already checked, so `%`
/// always opens a pair of hexadecimal digits.
const SEGMENT: &str = r"(?:[^/?#%]|%(?:[013-9A-Fa-f][0-9A-Fa-f]|2[0-9A-Ea-e]))+";
/// The value of a path is captured, to look at its segments.
const PATH: &str = r"([^?#]+)";
/// The same two after a `?`: a value adds no parameter of its own, and `+` is not a second
/// way to write a space. Encoded, these characters are plain text.
const QUERY_SEGMENT: &str = r"(?:[^/?#%&;=+]|%(?:[013-9A-Fa-f][0-9A-Fa-f]|2[0-9A-Ea-e]))+";
const QUERY_PATH: &str = r"([^?#&;=+]+)";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Literal(String),
    Segment,
    Path,
}

/// A URI template with the only two operators the gateway admits: `{x}` and `{+x}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template(Vec<Part>);

impl Template {
    /// `None` when the template is not supported: another operator, two adjacent or equal
    /// variables, no variable, or a scheme that is not written out.
    pub fn parse(template: &str) -> Option<Self> {
        let mut parts = Vec::new();
        let mut names: Vec<&str> = Vec::new();
        let mut rest = template;
        while !rest.is_empty() {
            let Some(open) = rest.find(['{', '}']) else {
                parts.push(Part::Literal(rest.into()));
                break;
            };
            if open > 0 {
                parts.push(Part::Literal(rest[..open].into()));
            }
            let inner = rest[open..].strip_prefix('{')?;
            let close = inner.find('}')?;
            let (part, name) = match inner[..close].strip_prefix('+') {
                Some(name) => (Part::Path, name),
                None => (Part::Segment, &inner[..close]),
            };
            let plain =
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
            if !plain
                || names.contains(&name)
                || matches!(parts.last(), Some(Part::Segment | Part::Path))
            {
                return None;
            }
            names.push(name);
            parts.push(part);
            rest = &inner[close + 1..];
        }
        match parts.first() {
            Some(Part::Literal(start)) if has_scheme(start) && !names.is_empty() => {
                Some(Self(parts))
            }
            _ => None,
        }
    }

    pub fn matches(&self, uri: &str) -> bool {
        if !well_formed(uri) || !unambiguous(uri) {
            return false;
        }
        let mut pattern = String::from(r"\A");
        // For each path, whether only a bare `scheme://` comes before it.
        let mut rooted = Vec::new();
        let mut query = false;
        for (at, part) in self.0.iter().enumerate() {
            match part {
                Part::Literal(text) => {
                    pattern.push_str(&regex::escape(text));
                    query |= text.contains('?');
                }
                Part::Segment => pattern.push_str(if query { QUERY_SEGMENT } else { SEGMENT }),
                Part::Path => {
                    pattern.push_str(if query { QUERY_PATH } else { PATH });
                    rooted.push(matches!(
                        &self.0[at - 1],
                        Part::Literal(text) if after_scheme(text) == Some("")
                    ));
                }
            }
        }
        pattern.push_str(r"\z");
        // The host is free of variables only when the first literal goes past it.
        let written = matches!(
            &self.0[0],
            Part::Literal(text) if after_scheme(text).is_some_and(|rest| rest.contains(['/', '?', '#']))
        );
        if !written && !readable(uri).is_some_and(|text| one_host(&text)) {
            return false;
        }
        // A template too large to compile admits nothing.
        let Ok(regex) = Regex::new(&pattern) else {
            return false;
        };
        regex.captures(uri).is_some_and(|values| {
            values
                .iter()
                .skip(1)
                .flatten()
                .zip(rooted)
                .all(|(value, rooted)| solid(value.as_str(), rooted))
        })
    }
}

/// Whether a template, as written in the catalog, admits an address.
pub fn admits(template: &str, uri: &str) -> bool {
    Template::parse(template).is_some_and(|t| t.matches(uri))
}

/// Starts with a URI scheme and its colon.
pub(crate) fn has_scheme(text: &str) -> bool {
    text.split_once(':').is_some_and(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-'))
    })
}

pub(crate) fn well_formed(uri: &str) -> bool {
    !uri.is_empty()
        && uri.chars().count() <= MAX_URI
        && !uri
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
}

/// What follows `scheme://` at the start of a text.
fn after_scheme(text: &str) -> Option<&str> {
    let (scheme, rest) = text.split_once("://")?;
    (!scheme.contains(':') && has_scheme(text)).then_some(rest)
}

/// No empty segment: `a//b`, `/a` and `a/` are other writings of `a/b` and `a`, and joining
/// `/a` to a folder leaves the folder. A value may start with its own `scheme://`, and with
/// `/` when `rooted`.
fn solid(value: &str, rooted: bool) -> bool {
    let Some(text) = readable(value) else {
        return false;
    };
    if !one_host(&text) {
        return false;
    }
    let path = after_scheme(&text).unwrap_or(&text);
    let path = path.strip_prefix('/').filter(|_| rooted).unwrap_or(path);
    path.split('/').all(|segment| !segment.is_empty())
}

/// Whether the host of a decoded address has a single writing. `file://localhost/a` is
/// `file:///a`, and `HTTPS://X.example.com:443` is `https://x.example.com`: a rule on one would
/// miss the other. Schemes that do not name a host are the server's own, and pass.
fn one_host(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once(':') else {
        return true;
    };
    let lower = scheme.to_ascii_lowercase();
    if !matches!(
        lower.as_str(),
        "file" | "http" | "https" | "ws" | "wss" | "ftp"
    ) {
        return true;
    }
    let Some(rest) = rest.strip_prefix("//").filter(|_| scheme == lower) else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if lower == "file" {
        return host.is_empty();
    }
    let named = host.split('.').all(|label| {
        !label.is_empty()
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    });
    // A last label that starts with a digit is read as an IPv4 address, `127.1` included.
    let numeric = host
        .rsplit('.')
        .next()
        .is_some_and(|label| label.starts_with(|c: char| c.is_ascii_digit()));
    named && (!numeric || host.parse::<std::net::Ipv4Addr>().is_ok())
}

/// Whether every reader finds the same segments in the address, none of them `.` or `..`.
fn unambiguous(uri: &str) -> bool {
    let Some(text) = readable(uri) else {
        return false;
    };
    // `?` and `#` may only be separators: encoded, a server could read them either way.
    let separators = |text: &str| text.matches(['?', '#']).count();
    separators(&text) == separators(uri)
        && !text.chars().any(|c| c.is_control() || c == '\\')
        && !text.split(['/', '?', '#']).any(|s| s == "." || s == "..")
}

/// The address decoded once. `None` when it has no single reading: a `%` that opens no pair,
/// bytes that are not UTF-8, or pairs that are still there after decoding.
pub(crate) fn readable(uri: &str) -> Option<String> {
    let bytes = uri.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            out.push(pair(bytes, at)?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    let encoded_twice = (0..out.len()).any(|at| out[at] == b'%' && pair(&out, at).is_some());
    if encoded_twice {
        return None;
    }
    String::from_utf8(out).ok()
}

/// The byte written by the pair after the `%` at a position.
fn pair(bytes: &[u8], at: usize) -> Option<u8> {
    let digit = |offset: usize| {
        let byte = *bytes.get(at + offset)?;
        u8::try_from(char::from(byte).to_digit(16)?).ok()
    };
    Some(digit(1)? * 16 + digit(2)?)
}
