//! Attribute paths and filters of SCIM (RFC 7644, 3.4.2.2 and 3.5.2): the subset of
//! docs/spec/scim.md. Names are case-insensitive, and kept in lowercase here.

/// `attr`, `attr.sub`, `attr[filter]` or `attr[filter].sub`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path {
    pub attr: String,
    pub filter: Vec<Condition>,
    pub sub: Option<String>,
}

/// `path eq value`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    pub path: Path,
    pub value: String,
}

const CORE: [&str; 2] = [
    "urn:ietf:params:scim:schemas:core:2.0:user:",
    "urn:ietf:params:scim:schemas:core:2.0:group:",
];

/// `None` for what is not a path. An attribute of an extension comes back whole, as an
/// attribute that nobody knows.
pub fn parse_path(text: &str) -> Option<Path> {
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    let text = CORE
        .iter()
        .find(|c| lower.starts_with(**c))
        .map_or(text, |c| &text[c.len()..]);
    if text.to_ascii_lowercase().starts_with("urn:") {
        return Some(Path {
            attr: text.to_ascii_lowercase(),
            filter: Vec::new(),
            sub: None,
        });
    }
    let (attr, filter, rest) = match text.find('[') {
        Some(open) => {
            let close = closing_bracket(text, open)?;
            (
                &text[..open],
                parse_filter(&text[open + 1..close])?,
                &text[close + 1..],
            )
        }
        None => {
            let end = text.find('.').unwrap_or(text.len());
            (&text[..end], Vec::new(), &text[end..])
        }
    };
    let sub = match rest {
        "" => None,
        _ => Some(name(rest.strip_prefix('.')?)?),
    };
    Some(Path {
        attr: name(attr)?,
        filter,
        sub,
    })
}

fn name(s: &str) -> Option<String> {
    let ok = s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '$')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '$'));
    ok.then(|| s.to_ascii_lowercase())
}

/// The bracket that closes the one at `open`, past quoted strings.
fn closing_bracket(text: &str, open: usize) -> Option<usize> {
    let (mut quoted, mut escaped) = (false, false);
    for (i, c) in text[open + 1..].char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ']' if !quoted => return Some(open + 1 + i),
            _ => {}
        }
    }
    None
}

/// One or more `path eq value` joined by `and`; `None` for anything else, never a filter
/// that means less than what was asked.
pub fn parse_filter(text: &str) -> Option<Vec<Condition>> {
    let mut rest = text.trim();
    let mut conditions = Vec::new();
    loop {
        let (path, after) = take_path(rest)?;
        let (op, after) = take_word(after)?;
        if !op.eq_ignore_ascii_case("eq") {
            return None;
        }
        let (value, after) = take_value(after)?;
        conditions.push(Condition {
            path: parse_path(path)?,
            value,
        });
        if after.is_empty() {
            return Some(conditions);
        }
        let (and, after) = take_word(after)?;
        if !and.eq_ignore_ascii_case("and") {
            return None;
        }
        rest = after;
    }
}

fn take_word(s: &str) -> Option<(&str, &str)> {
    let end = s.find(char::is_whitespace).unwrap_or(s.len());
    (end > 0).then(|| (&s[..end], s[end..].trim_start()))
}

/// A path ends at the first space outside its brackets.
fn take_path(s: &str) -> Option<(&str, &str)> {
    match (s.find('['), s.find(char::is_whitespace)) {
        (Some(open), Some(space)) if open < space => {
            let close = closing_bracket(s, open)?;
            let end = s[close..]
                .find(char::is_whitespace)
                .map_or(s.len(), |i| close + i);
            Some((&s[..end], s[end..].trim_start()))
        }
        _ => take_word(s),
    }
}

/// A JSON string, or a bare word: a boolean, or a string that forgot its quotes.
fn take_value(s: &str) -> Option<(String, &str)> {
    if !s.starts_with('"') {
        let (word, rest) = take_word(s)?;
        let plain = !word.contains(['"', '(', ')', '[', ']']);
        return plain.then(|| (word.to_string(), rest));
    }
    let mut escaped = false;
    for (i, c) in s.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => {
                let rest = &s[i + 1..];
                let separated = rest.is_empty() || rest.starts_with(char::is_whitespace);
                let value = serde_json::from_str(&s[..=i]).ok()?;
                return separated.then(|| (value, rest.trim_start()));
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(s: &str) -> (String, Vec<(String, String)>, Option<String>) {
        let p = parse_path(s).unwrap_or_else(|| panic!("{s}"));
        let filter = p
            .filter
            .into_iter()
            .map(|c| (c.path.attr, c.value))
            .collect();
        (p.attr, filter, p.sub)
    }

    #[test]
    fn paths_of_entra_and_okta() {
        assert_eq!(path("active"), ("active".into(), vec![], None));
        assert_eq!(
            path("name.familyName"),
            ("name".into(), vec![], Some("familyname".into()))
        );
        assert_eq!(
            path("emails[type eq \"work\"].value"),
            (
                "emails".into(),
                vec![("type".into(), "work".into())],
                Some("value".into())
            )
        );
        assert_eq!(
            path("members[value eq \"a]b\"]"),
            ("members".into(), vec![("value".into(), "a]b".into())], None)
        );
        assert_eq!(
            path("urn:ietf:params:scim:schemas:core:2.0:User:userName").0,
            "username"
        );
        let extension = "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User:department";
        assert_eq!(path(extension).0, extension.to_ascii_lowercase());
        for bad in [
            "",
            "a b",
            "emails[type eq \"work\"",
            "emails[type]",
            "a.",
            ".a",
            "emails[type eq \"w\"]x",
        ] {
            assert_eq!(parse_path(bad), None, "{bad}");
        }
    }

    #[test]
    fn filters_are_equalities_joined_by_and() {
        let f = parse_filter("userName eq \"o\\\"k and co\" AND externalId Eq jyoung").unwrap();
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].path.attr, "username");
        assert_eq!(f[0].value, "o\"k and co");
        assert_eq!(f[1].value, "jyoung");
        let f = parse_filter("emails[type eq \"work\"].value eq \"a@example.com\"").unwrap();
        assert_eq!(f[0].path.filter[0].value, "work");
        for bad in [
            "",
            "userName",
            "userName eq",
            "userName sw \"a\"",
            "userName eq \"a",
            "userName eq \"a\"and id eq \"b\"",
            "userName eq \"a\" or id eq \"b\"",
            "userName eq \"a\" and",
            "not (userName eq \"a\")",
            "(userName eq \"a\")",
            "userName eq a)",
        ] {
            assert_eq!(parse_filter(bad), None, "{bad}");
        }
    }
}
