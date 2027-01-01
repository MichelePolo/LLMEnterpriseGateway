//! Users and groups as SCIM sends them, and the partial changes to them. Only what the
//! gateway keeps is read (docs/spec/scim.md): the rest is ignored, `password` included.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::ScimError;
use super::path::{Path, parse_path};
use crate::api::setup::valid_email;

const TEXT_MAX: usize = 500;
const EMAILS_MAX: usize = 20;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct User {
    pub user_name: String,
    pub external_id: Option<String>,
    pub display_name: Option<String>,
    pub name: Name,
    pub emails: Vec<Email>,
    pub active: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Name {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formatted: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub given_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub family_name: Option<String>,
}

impl Name {
    fn field(&mut self, sub: &str) -> Option<&mut Option<String>> {
        match sub {
            "formatted" => Some(&mut self.formatted),
            "givenname" => Some(&mut self.given_name),
            "familyname" => Some(&mut self.family_name),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Email {
    pub value: String,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default)]
    pub primary: bool,
}

impl Email {
    fn is(&self, kind: &str) -> bool {
        self.kind
            .as_deref()
            .is_some_and(|k| k.eq_ignore_ascii_case(kind))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Add,
    Replace,
    Remove,
}

fn invalid(detail: impl Into<String>) -> ScimError {
    ScimError::bad("invalidValue", detail)
}

/// A text, or nothing for `null` and the empty string.
fn text(attr: &str, v: &Value) -> Result<Option<String>, ScimError> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if s.chars().count() > TEXT_MAX => {
            Err(invalid(format!("{attr}: at most {TEXT_MAX} characters")))
        }
        Value::String(s) => Ok(Some(s.trim().to_string()).filter(|s| !s.is_empty())),
        _ => Err(invalid(format!("{attr}: expected a string"))),
    }
}

fn required(attr: &str, v: &Value) -> Result<String, ScimError> {
    text(attr, v)?.ok_or_else(|| invalid(format!("{attr} is required")))
}

/// Entra sends the text "False" unless told otherwise. What is not a boolean is refused,
/// never ignored: behind it there may be somebody who left.
pub fn boolean(attr: &str, v: &Value) -> Result<bool, ScimError> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::String(s) if s.eq_ignore_ascii_case("true") => Ok(true),
        Value::String(s) if s.eq_ignore_ascii_case("false") => Ok(false),
        _ => Err(invalid(format!("{attr}: expected a boolean"))),
    }
}

/// A value, a list of them, or nothing.
fn list(v: &Value) -> &[Value] {
    match v {
        Value::Null => &[],
        Value::Array(a) => a,
        one => std::slice::from_ref(one),
    }
}

fn get<'a>(o: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    o.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
}

fn email(v: &Value) -> Result<Option<Email>, ScimError> {
    let Value::Object(o) = v else {
        return Ok(text("emails", v)?.map(|value| Email {
            value,
            ..Email::default()
        }));
    };
    // Entra maps every type, also those without an address.
    let Some(value) = text("emails.value", get(o, "value").unwrap_or(&Value::Null))? else {
        return Ok(None);
    };
    Ok(Some(Email {
        value,
        kind: text("emails.type", get(o, "type").unwrap_or(&Value::Null))?,
        primary: match get(o, "primary") {
            None | Some(Value::Null) => false,
            Some(p) => boolean("emails.primary", p)?,
        },
    }))
}

impl User {
    /// The email of the person: the primary one, the work one, the first, or `userName`.
    pub fn email(&self) -> Option<String> {
        let chosen = self
            .emails
            .iter()
            .find(|e| e.primary)
            .or_else(|| self.emails.iter().find(|e| e.is("work")))
            .or_else(|| self.emails.first())
            .map_or(&self.user_name, |e| &e.value);
        let email = chosen.trim().to_lowercase();
        valid_email(&email).then_some(email)
    }

    /// The name to show in the console.
    pub fn shown_name(&self) -> String {
        let n = &self.name;
        let joined = [n.given_name.as_deref(), n.family_name.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
        [self.display_name.clone(), n.formatted.clone(), Some(joined)]
            .into_iter()
            .flatten()
            .map(|s| {
                s.chars()
                    .filter(|c| !crate::http::hidden_char(*c))
                    .take(200)
                    .collect::<String>()
            })
            .find(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.user_name.chars().take(200).collect())
    }

    /// A whole user: `before` gives what a `PUT` may leave out.
    pub fn parse(body: &Value, before: Option<&User>) -> Result<Self, ScimError> {
        let o = object(body)?;
        let mut user = User {
            active: before.is_none_or(|b| b.active),
            external_id: before.and_then(|b| b.external_id.clone()),
            ..User::default()
        };
        for (key, value) in o {
            // `null` is an attribute without a value, as if it were not there.
            if let (Some(path), false) = (parse_path(key), value.is_null()) {
                user.change(Op::Replace, &path, value)?;
            }
        }
        if user.user_name.is_empty() {
            return Err(invalid("userName is required"));
        }
        Ok(user)
    }

    pub fn patch(&mut self, body: &Value) -> Result<(), ScimError> {
        each_operation(body, |op, path, value| self.change(op, path, value))
    }

    fn change(&mut self, op: Op, path: &Path, value: &Value) -> Result<(), ScimError> {
        let removed = op == Op::Remove;
        let value = if removed && path.attr != "emails" {
            &Value::Null
        } else {
            value
        };
        match (path.attr.as_str(), path.sub.as_deref()) {
            ("active", _) => self.active = boolean("active", value)?,
            ("username", _) => self.user_name = required("userName", value)?,
            ("externalid", _) => self.external_id = text("externalId", value)?,
            ("displayname", _) => self.display_name = text("displayName", value)?,
            ("name", Some(sub)) => {
                if let Some(field) = self.name.field(sub) {
                    *field = text("name", value)?;
                }
            }
            ("name", None) => {
                if op != Op::Add {
                    self.name = Name::default();
                }
                for (k, v) in value.as_object().into_iter().flatten() {
                    if let Some(field) = self.name.field(&k.to_ascii_lowercase()) {
                        *field = text("name", v)?;
                    }
                }
            }
            ("emails", sub) => self.change_emails(op, path, sub, value)?,
            _ => {}
        }
        Ok(())
    }

    fn change_emails(
        &mut self,
        op: Op,
        path: &Path,
        sub: Option<&str>,
        value: &Value,
    ) -> Result<(), ScimError> {
        let chosen = |e: &Email| {
            path.filter.iter().all(|c| match c.path.attr.as_str() {
                "type" => e.is(&c.value),
                "value" => e.value.eq_ignore_ascii_case(&c.value),
                "primary" => e.primary.to_string() == c.value.to_ascii_lowercase(),
                _ => false,
            })
        };
        if op == Op::Remove {
            let values: Vec<Email> = list(value)
                .iter()
                .filter_map(|v| email(v).transpose())
                .collect::<Result<_, _>>()?;
            self.emails.retain(|e| {
                !(chosen(e)
                    && (values.is_empty()
                        || values
                            .iter()
                            .any(|v| v.value.eq_ignore_ascii_case(&e.value))))
            });
            return Ok(());
        }
        if path.filter.is_empty() && sub.is_none() {
            if op == Op::Replace {
                self.emails.clear();
            }
            for v in list(value) {
                if let Some(e) = email(v)? {
                    self.put_email(e);
                }
            }
        } else {
            let at = self.emails.iter().position(chosen);
            let mut e = at.map_or_else(
                || Email {
                    kind: path
                        .filter
                        .iter()
                        .find(|c| c.path.attr == "type")
                        .map(|c| c.value.clone()),
                    ..Email::default()
                },
                |i| self.emails[i].clone(),
            );
            match sub {
                Some("value") => match text("emails.value", value)? {
                    Some(v) => e.value = v,
                    // Without an address there is no email.
                    None => e.value.clear(),
                },
                Some("type") => e.kind = text("emails.type", value)?,
                Some("primary") => e.primary = boolean("emails.primary", value)?,
                Some(_) => return Ok(()),
                None => {
                    if let Some(new) = email(value)? {
                        e = Email {
                            kind: new.kind.or(e.kind),
                            ..new
                        };
                    }
                }
            }
            if let Some(i) = at {
                self.emails.remove(i);
            }
            if !e.value.is_empty() {
                self.put_email(e);
                // Back in its place: the same value sent again is not a change.
                if let Some(i) = at {
                    let last = self.emails.len() - 1;
                    self.emails[i.min(last)..].rotate_right(1);
                }
            }
        }
        if self.emails.len() > EMAILS_MAX {
            return Err(invalid(format!("at most {EMAILS_MAX} emails")));
        }
        Ok(())
    }

    /// One primary email, and no address twice with the same type.
    fn put_email(&mut self, e: Email) {
        if e.primary {
            self.emails.iter_mut().for_each(|o| o.primary = false);
        }
        self.emails
            .retain(|o| !(o.value.eq_ignore_ascii_case(&e.value) && o.kind == e.kind));
        self.emails.push(e);
    }

    pub fn json(&self, id: &str, meta: Value) -> Value {
        let mut v = json!({
            "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
            "id": id,
            "userName": self.user_name,
            "active": self.active,
            "emails": self.emails,
            "meta": meta,
        });
        if let Some(e) = &self.external_id {
            v["externalId"] = json!(e);
        }
        if let Some(d) = &self.display_name {
            v["displayName"] = json!(d);
        }
        if self.name != Name::default() {
            v["name"] = json!(self.name);
        }
        v
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Group {
    pub display_name: String,
    pub external_id: Option<String>,
    /// Ids of users.
    pub members: BTreeSet<String>,
}

fn member_ids(value: &Value) -> Result<Vec<String>, ScimError> {
    list(value)
        .iter()
        .map(|v| {
            let id = v.as_object().map_or(Some(v), |o| get(o, "value"));
            required("members.value", id.unwrap_or(&Value::Null))
        })
        .collect()
}

impl Group {
    pub fn parse(body: &Value, before: Option<&Group>) -> Result<Self, ScimError> {
        let o = object(body)?;
        let mut group = Group {
            display_name: String::new(),
            ..before.cloned().unwrap_or_default()
        };
        for (key, value) in o {
            if let (Some(path), false) = (parse_path(key), value.is_null()) {
                group.change(Op::Replace, &path, value)?;
            }
        }
        if group.display_name.is_empty() {
            return Err(invalid("displayName is required"));
        }
        Ok(group)
    }

    pub fn patch(&mut self, body: &Value) -> Result<(), ScimError> {
        each_operation(body, |op, path, value| self.change(op, path, value))
    }

    fn change(&mut self, op: Op, path: &Path, value: &Value) -> Result<(), ScimError> {
        match path.attr.as_str() {
            "displayname" if op == Op::Remove => Err(invalid("displayName is required")),
            "displayname" => {
                self.display_name = required("displayName", value)?;
                Ok(())
            }
            "externalid" if op == Op::Remove => {
                self.external_id = None;
                Ok(())
            }
            "externalid" => {
                self.external_id = text("externalId", value)?;
                Ok(())
            }
            "members" => self.change_members(op, path, value),
            _ => Ok(()),
        }
    }

    fn change_members(&mut self, op: Op, path: &Path, value: &Value) -> Result<(), ScimError> {
        if !path.filter.is_empty() {
            // `members[value eq "..."]` only says whom to remove.
            let [only] = path.filter.as_slice() else {
                return Err(ScimError::bad(
                    "invalidPath",
                    "members: one value at a time",
                ));
            };
            if op != Op::Remove || only.path.attr != "value" || path.sub.is_some() {
                return Err(ScimError::bad(
                    "invalidPath",
                    "members[value eq \"...\"] is supported only by remove",
                ));
            }
            self.members.remove(&only.value);
            return Ok(());
        }
        let ids = member_ids(value)?;
        match op {
            Op::Add => self.members.extend(ids),
            Op::Replace => self.members = ids.into_iter().collect(),
            // An empty list removes nobody; no list at all empties the group.
            Op::Remove if value.is_null() => self.members.clear(),
            Op::Remove => {
                for id in &ids {
                    self.members.remove(id);
                }
            }
        }
        Ok(())
    }
}

fn object(body: &Value) -> Result<&Map<String, Value>, ScimError> {
    body.as_object()
        .ok_or_else(|| ScimError::bad("invalidSyntax", "expected a JSON object"))
}

/// Runs the operations of a PATCH in order. Without `path` the value is an object, whose
/// keys may be paths themselves.
fn each_operation(
    body: &Value,
    mut change: impl FnMut(Op, &Path, &Value) -> Result<(), ScimError>,
) -> Result<(), ScimError> {
    let operations = get(object(body)?, "Operations")
        .and_then(Value::as_array)
        .filter(|o| !o.is_empty())
        .ok_or_else(|| ScimError::bad("invalidSyntax", "Operations: expected a list"))?;
    for operation in operations {
        let o = object(operation)?;
        let op = match get(o, "op").and_then(Value::as_str) {
            Some(s) if s.eq_ignore_ascii_case("add") => Op::Add,
            Some(s) if s.eq_ignore_ascii_case("replace") => Op::Replace,
            Some(s) if s.eq_ignore_ascii_case("remove") => Op::Remove,
            _ => {
                return Err(ScimError::bad(
                    "invalidSyntax",
                    "op: expected add, replace or remove",
                ));
            }
        };
        let value = get(o, "value").unwrap_or(&Value::Null);
        match get(o, "path") {
            None | Some(Value::Null) => {
                if op == Op::Remove {
                    return Err(ScimError::bad("noTarget", "remove needs a path"));
                }
                for (key, v) in object(value)? {
                    if let Some(path) = parse_path(key) {
                        change(op, &path, v)?;
                    }
                }
            }
            Some(p) => {
                let path = p
                    .as_str()
                    .and_then(parse_path)
                    .ok_or_else(|| ScimError::bad("invalidPath", format!("path: {p}")))?;
                change(op, &path, value)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ada() -> User {
        User::parse(
            &json!({
                "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
                "userName": "ada@example.com", "externalId": "x1", "password": "t1meMa$heen",
                "name": {"givenName": "Ada", "familyName": "Byron"}, "roles": [],
                "emails": [{"primary": true, "type": "work", "value": "Ada@Example.com"}],
                "addresses": null, "active": true
            }),
            None,
        )
        .unwrap()
    }

    fn patched(operations: Value) -> Result<User, ScimError> {
        let mut u = ada();
        u.patch(&json!({"Operations": operations})).map(|()| u)
    }

    #[test]
    fn a_user_keeps_only_what_is_used() {
        let u = ada();
        assert_eq!(u.email().as_deref(), Some("ada@example.com"));
        assert_eq!(u.shown_name(), "Ada Byron");
        let shown = u.json("usr_1", json!({})).to_string();
        assert!(!shown.contains("t1meMa$heen") && !shown.contains("roles"));
    }

    #[test]
    fn every_way_to_say_inactive_is_understood() {
        for operation in [
            json!({"op": "Replace", "path": "active", "value": "False"}),
            json!({"op": "replace", "path": "active", "value": false}),
            json!({"op": "Add", "path": "Active", "value": "false"}),
            json!({"op": "replace", "value": {"active": false}}),
            json!({"op": "replace", "value": {"ACTIVE": "False", "x": 1}}),
            json!({"op": "replace", "path": "urn:ietf:params:scim:schemas:core:2.0:User:active", "value": false}),
        ] {
            assert!(!patched(json!([operation])).unwrap().active, "{operation}");
        }
        for value in [json!("no"), json!(0), json!(null), json!([false])] {
            let e = patched(json!([{"op": "replace", "path": "active", "value": value}]));
            assert_eq!(e.unwrap_err().scim_type, Some("invalidValue"), "{value}");
        }
        assert!(patched(json!([{"op": "remove", "path": "active"}])).is_err());
    }

    #[test]
    fn profiles_change_one_attribute_or_many_at_a_time() {
        let u = patched(json!([
            {"op": "Replace", "path": "emails[type eq \"work\"].value", "value": "a.byron@example.com"},
            {"op": "Add", "path": "emails[type eq \"home\"].value", "value": "ada@home.example"},
            {"op": "Replace", "path": "name.familyName", "value": "King"},
            {"op": "replace", "value": {"displayName": "Ada K.", "name.givenName": "Augusta",
                "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User:department": "R&D"}},
            {"op": "remove", "path": "externalId"}
        ]))
        .unwrap();
        assert_eq!(u.email().as_deref(), Some("a.byron@example.com"));
        assert_eq!(u.emails.len(), 2);
        assert_eq!(u.name.given_name.as_deref(), Some("Augusta"));
        assert_eq!(u.name.family_name.as_deref(), Some("King"));
        assert_eq!(u.display_name.as_deref(), Some("Ada K."));
        assert_eq!(u.external_id, None);
        let mut again = u.clone();
        let same = json!([{"op": "Replace", "path": "emails[type eq \"work\"].value",
            "value": "a.byron@example.com"}]);
        again.patch(&json!({"Operations": same})).unwrap();
        assert_eq!(again, u, "the same value is not a change");
        let u = patched(json!([{"op": "remove", "path": "emails[type eq \"work\"]"}])).unwrap();
        assert_eq!(u.emails, []);
        assert_eq!(u.email().as_deref(), Some("ada@example.com"), "userName");
        for bad in [
            json!([]),
            json!([{"op": "move", "path": "a"}]),
            json!([{"op": "remove"}]),
            json!([{"op": "replace", "path": "a b", "value": 1}]),
            json!([{"op": "replace", "path": "userName", "value": ""}]),
        ] {
            assert!(patched(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_put_without_active_does_not_bring_anybody_back() {
        let gone = User {
            active: false,
            ..ada()
        };
        let put = User::parse(&json!({"userName": "ada@example.com"}), Some(&gone)).unwrap();
        assert!(!put.active);
        assert_eq!(put.external_id.as_deref(), Some("x1"));
        assert_eq!(put.emails, []);
    }

    #[test]
    fn members_come_and_go_in_the_forms_of_both() {
        let mut g = Group::parse(
            &json!({"displayName": "Dev", "members": [{"value": "a", "display": "A"}]}),
            None,
        )
        .unwrap();
        let mut run = |op: Value| {
            g.patch(&json!({"Operations": [op]})).unwrap();
            g.members.iter().cloned().collect::<Vec<_>>().join(",")
        };
        assert_eq!(
            run(json!({"op": "Add", "path": "members", "value": [{"$ref": null, "value": "b"}]})),
            "a,b"
        );
        assert_eq!(
            run(json!({"op": "remove", "path": "members[value eq \"a\"]"})),
            "b"
        );
        assert_eq!(
            run(
                json!({"op": "replace", "path": "members", "value": [{"value": "c"}, {"value": "d"}]})
            ),
            "c,d"
        );
        assert_eq!(
            run(json!({"op": "Remove", "path": "members", "value": []})),
            "c,d"
        );
        assert_eq!(
            run(
                json!({"op": "Remove", "path": "members", "value": [{"value": "c"}, {"value": "z"}]})
            ),
            "d"
        );
        assert_eq!(
            run(json!({"op": "replace", "value": {"id": "g", "displayName": "Devs"}})),
            "d"
        );
        assert_eq!(run(json!({"op": "remove", "path": "members"})), "");
        assert_eq!(g.display_name, "Devs");
        g.members.insert("k".into());
        let put = Group::parse(&json!({"displayName": "Devs"}), Some(&g)).unwrap();
        assert_eq!(put.members.len(), 1, "members left out stay");
    }
}
