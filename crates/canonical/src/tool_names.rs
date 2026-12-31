//! Tool names for the dialects without namespaces (docs/spec/canonical-mappings.md).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use crate::{CanonicalRequest, ToolDefinitionKind};

/// The tools of a translated request by the name the provider sees, to read its calls back:
/// which ones are free-form, and which name and namespace the client gave them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolNames {
    freeform: HashSet<String>,
    /// Flattened name to namespace and name.
    grouped: HashMap<String, (String, String)>,
}

impl ToolNames {
    /// The name for a dialect without namespaces: `namespace__name`.
    pub fn flat<'a>(name: &'a str, namespace: Option<&str>) -> Cow<'a, str> {
        match namespace {
            Some(ns) => Cow::Owned(format!("{ns}__{name}")),
            None => Cow::Borrowed(name),
        }
    }

    /// The tools the client runs. A hosted tool is called by the provider, never by name.
    pub fn of(req: &CanonicalRequest) -> Self {
        let mut names = Self::default();
        for t in req.tools.iter().flatten() {
            let flat = Self::flat(&t.name, t.namespace.as_deref()).into_owned();
            match t.kind {
                ToolDefinitionKind::Hosted => continue,
                ToolDefinitionKind::Freeform => {
                    names.freeform.insert(flat.clone());
                }
                ToolDefinitionKind::Function => {}
            }
            if let Some(ns) = &t.namespace {
                names.grouped.insert(flat, (ns.clone(), t.name.clone()));
            }
        }
        names
    }

    /// Whether the tool the provider calls `flat` takes free text.
    pub fn is_freeform(&self, flat: &str) -> bool {
        self.freeform.contains(flat)
    }

    /// Name and namespace the client gave to the tool the provider calls `flat`. A name the
    /// request did not declare stays as it is.
    pub fn original(&self, flat: String) -> (String, Option<String>) {
        match self.grouped.get(&flat) {
            Some((ns, name)) => (name.clone(), Some(ns.clone())),
            None => (flat, None),
        }
    }
}
