//! Cedar access policies of the gateway (ADR-0015, ADR-0026).
//!
//! Policies can only restrict: the engine adds an implicit base `permit` and accepts only
//! `forbid` rules. An inference request is checked once per target of the model's route;
//! the targets a rule forbids leave the routing plan. An element of an MCP server (ADR-0064)
//! is checked when it is listed and when it is called.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::str::FromStr;
use std::sync::LazyLock;

use cedar_policy::{
    ActionConstraint, Authorizer, Context, Decision, Effect, Entities, Entity, EntityUid, PolicyId,
    PolicySet, Request, ResourceConstraint, RestrictedExpression, Schema, SchemaFragment,
    ValidationMode, ValidationResult, ValidationWarning, Validator,
};
use lgw_config::{Policy, ProviderFamily};
use serde::Serialize;

/// The gateway Cedar schema, a versioned contract kept in `spec/cedar/`: tenants and models.
pub const SCHEMA_SOURCE: &str = include_str!("../../../spec/cedar/gateway.cedarschema");
/// The part of the MCP servers, which adds to [`SCHEMA_SOURCE`].
pub const MCP_SCHEMA_SOURCE: &str = include_str!("../../../spec/cedar/mcp.cedarschema");

/// Most rules a single policy may hold.
pub const MAX_RULES: usize = 100;
/// Longest policy source accepted, in bytes.
pub const MAX_SOURCE: usize = 64 * 1024;

static SCHEMA: LazyLock<Schema> = LazyLock::new(|| parse(&[SCHEMA_SOURCE, MCP_SCHEMA_SOURCE]));
static WHOLE: LazyLock<Validator> = LazyLock::new(|| Validator::new(schema().clone()));
static MODELS_ONLY: LazyLock<Validator> = LazyLock::new(|| Validator::new(parse(&[SCHEMA_SOURCE])));

static INFER: LazyLock<EntityUid> = LazyLock::new(|| uid("Action", "infer"));

fn parse(parts: &[&str]) -> Schema {
    let parts = parts.iter().map(|part| {
        SchemaFragment::from_cedarschema_str(part)
            .map(|(fragment, _)| fragment)
            .expect("the gateway Cedar schema is valid")
    });
    Schema::from_schema_fragments(parts).expect("the gateway Cedar schema is valid")
}

/// The whole gateway schema, parsed.
pub fn schema() -> &'static Schema {
    &SCHEMA
}

/// What a rule can forbid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Models,
    Mcp,
}

/// The rules of one or more policies, by what they can forbid. A rule may be in both sets.
#[derive(Debug, Clone, Default)]
pub struct Rules {
    models: PolicySet,
    mcp: PolicySet,
}

impl Rules {
    fn set(&self, scope: Scope) -> &PolicySet {
        match scope {
            Scope::Models => &self.models,
            Scope::Mcp => &self.mcp,
        }
    }

    /// Number of distinct rules.
    pub fn len(&self) -> usize {
        let mut ids: HashSet<_> = self.models.policies().map(|p| p.id()).collect();
        ids.extend(self.mcp.policies().map(|p| p.id()));
        ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty() && self.mcp.is_empty()
    }

    pub fn applies_to(&self) -> Vec<Scope> {
        [Scope::Models, Scope::Mcp]
            .into_iter()
            .filter(|scope| !self.set(*scope).is_empty())
            .collect()
    }

    /// Adds the rules of another policy.
    fn add(&mut self, other: &Self) -> Result<(), Box<cedar_policy::PolicySetError>> {
        for (to, from) in [
            (&mut self.models, &other.models),
            (&mut self.mcp, &other.mcp),
        ] {
            for rule in from.policies() {
                to.add(rule.clone())?;
            }
        }
        Ok(())
    }

    /// The rules without those of a policy.
    fn without(&self, id: &str) -> Self {
        let prefix = format!("{id}#");
        let keep = |set: &PolicySet| {
            let kept = set
                .policies()
                .filter(|r| !r.id().to_string().starts_with(&prefix))
                .cloned();
            PolicySet::from_policies(kept).expect("ids stay distinct")
        };
        Self {
            models: keep(&self.models),
            mcp: keep(&self.mcp),
        }
    }
}

/// One problem found in a policy source, with its position when known (1-based).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
}

impl Diagnostic {
    fn plain(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            line: None,
            column: None,
        }
    }

    fn at(source: &str, message: String, offset: Option<usize>) -> Self {
        let (line, column) = match offset {
            Some(o) => {
                let o = o.min(source.len());
                let before = &source[..o];
                let line = before.matches('\n').count() + 1;
                let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
                (Some(line as u32), Some(column as u32))
            }
            None => (None, None),
        };
        Self {
            message,
            line,
            column,
        }
    }

    fn from_miette(source: &str, d: &dyn miette::Diagnostic, message: String) -> Self {
        let offset = d.labels().and_then(|mut l| l.next()).map(|l| l.offset());
        // Cedar names the rule (`for policy `pol_x#0`, ...`): the editor shows one policy
        // and the position, so the internal name only adds noise.
        let mut message = match message.strip_prefix("for policy `") {
            Some(rest) => rest
                .split_once("`, ")
                .map_or(message.clone(), |(_, m)| m.to_string()),
            None => message,
        };
        if let Some(help) = d.help() {
            message = format!("{message} ({help})");
        }
        Self::at(source, message, offset)
    }
}

/// Parses a policy source into its rules, named `{id}#{n}`, and checks it against the
/// gateway schema: only `forbid` rules, no templates, at most [`MAX_RULES`].
///
/// A rule is checked against the whole schema and then, when it does not pass, against the
/// part of the models alone: `resource.provider == "openai"` without an action is valid there,
/// and applies only to them.
pub fn compile(id: &str, source: &str) -> Result<Rules, Vec<Diagnostic>> {
    if source.len() > MAX_SOURCE {
        return Err(vec![Diagnostic::plain(format!(
            "La policy supera {} KiB",
            MAX_SOURCE / 1024
        ))]);
    }
    let parsed = PolicySet::from_str(source).map_err(|errs| {
        errs.iter()
            .map(|e| Diagnostic::from_miette(source, e, e.to_string()))
            .collect::<Vec<_>>()
    })?;
    if parsed.templates().next().is_some() {
        return Err(vec![Diagnostic::plain(
            "I template (?principal, ?resource) non sono ammessi: scrivi regole complete",
        )]);
    }
    let mut problems = Vec::new();
    let mut out = Rules::default();
    let mut rules: Vec<_> = parsed.policies().collect();
    // Cedar names the rules policy0, policy1... in the order of the source: keep it, so
    // that the names follow the text.
    rules.sort_by_key(|p| {
        p.id()
            .to_string()
            .trim_start_matches("policy")
            .parse::<usize>()
            .unwrap_or(usize::MAX)
    });
    let starts = rule_starts(source);
    if rules.is_empty() {
        problems.push(Diagnostic::plain("La policy non contiene regole"));
    }
    if rules.len() > MAX_RULES {
        problems.push(Diagnostic::plain(format!(
            "La policy contiene più di {MAX_RULES} regole"
        )));
    }
    for (n, rule) in rules.into_iter().enumerate() {
        if rule.effect() == Effect::Permit {
            problems.push(Diagnostic::at(
                source,
                "Sono ammesse solo regole forbid: il permesso di base è già implicito".into(),
                starts.get(n).copied(),
            ));
            continue;
        }
        let start = starts.get(n).copied();
        let end = starts.get(n + 1).copied().unwrap_or(source.len());
        let rule = rule.new_id(PolicyId::new(format!("{id}#{n}")));
        match scopes(source, start.unwrap_or(0)..end, &rule) {
            Err(found) => problems.extend(found),
            Ok(scopes) if scopes.is_empty() => problems.push(Diagnostic::at(
                source,
                "La regola non vale per nessuna richiesta: l'azione e la risorsa non vanno insieme"
                    .into(),
                start,
            )),
            Ok(scopes) => {
                for scope in scopes {
                    let set = match scope {
                        Scope::Models => &mut out.models,
                        Scope::Mcp => &mut out.mcp,
                    };
                    if let Err(e) = set.add(rule.clone()) {
                        problems.push(Diagnostic::plain(e.to_string()));
                    }
                }
            }
        }
    }
    if problems.is_empty() {
        Ok(out)
    } else {
        Err(problems)
    }
}

/// What a rule can forbid, nothing when it can never match, or why it is not valid.
fn scopes(
    source: &str,
    at: Range<usize>,
    rule: &cedar_policy::Policy,
) -> Result<Vec<Scope>, Vec<Diagnostic>> {
    let set = PolicySet::from_policies([rule.clone()]).expect("one rule");
    let errors = |result: &ValidationResult| -> Vec<_> {
        result
            .validation_errors()
            .map(|e| Diagnostic::from_miette(source, e, e.to_string()))
            .collect()
    };
    let result = WHOLE.validate(&set, ValidationMode::Strict);
    let whole = errors(&result);
    if !whole.is_empty() {
        let models = errors(&MODELS_ONLY.validate(&set, ValidationMode::Strict));
        if models.is_empty() {
            return Ok(vec![Scope::Models]);
        }
        // Without an MCP action the author is writing about models: say what is wrong there.
        return Err(if reaches(rule, Scope::Models) {
            models
        } else {
            whole
        });
    }
    let found: Vec<_> = [Scope::Models, Scope::Mcp]
        .into_iter()
        .filter(|scope| reaches(rule, *scope))
        .collect();
    // A rule for models that can never match stays valid, as it was before the MCP part.
    let impossible = result
        .validation_warnings()
        .any(|w| matches!(w, ValidationWarning::ImpossiblePolicy(_)));
    if impossible && !found.contains(&Scope::Models) {
        return Ok(Vec::new());
    }
    let text = &source[at.clone()];
    if found.contains(&Scope::Mcp)
        && (text.contains("uri") || text.contains("McpResource"))
        && let Some(offset) = encoded_pair(text)
    {
        return Err(vec![Diagnostic::at(
            source,
            "Gli indirizzi si confrontano decodificati: scrivi `a b.md`, non `a%20b.md`".into(),
            Some(at.start + offset),
        )]);
    }
    Ok(found)
}

/// Whether the head of a rule admits a request of a scope.
fn reaches(rule: &cedar_policy::Policy, scope: Scope) -> bool {
    let models = scope == Scope::Models;
    let action = |uid: &EntityUid| (*uid == *INFER) == models;
    let resource = |kind: &str| (kind == "Deployment") == models;
    let by_action = match rule.action_constraint() {
        ActionConstraint::Any => true,
        ActionConstraint::Eq(uid) => action(&uid),
        ActionConstraint::In(uids) => uids.iter().any(action),
    };
    let by_resource = match rule.resource_constraint() {
        ResourceConstraint::Any => true,
        ResourceConstraint::Eq(uid) | ResourceConstraint::In(uid) => {
            resource(uid.type_name().basename())
        }
        ResourceConstraint::Is(kind) | ResourceConstraint::IsIn(kind, _) => {
            resource(kind.basename())
        }
    };
    by_action && by_resource
}

/// Offset of the first `%20`-like pair inside a string literal, comments skipped.
fn encoded_pair(text: &str) -> Option<usize> {
    let b = text.as_bytes();
    let (mut i, mut inside) = (0, false);
    while i < b.len() {
        match b[i] {
            b'"' => inside = !inside,
            b'\\' if inside => i += 1,
            b'/' if !inside && b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'%' if inside && b.get(i + 1..i + 3)?.iter().all(u8::is_ascii_hexdigit) => {
                return Some(i);
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Offsets where the rules of a source start (`permit` or `forbid`, maybe after
/// annotations), skipping comments and strings: only used to place diagnostics.
fn rule_starts(source: &str) -> Vec<usize> {
    let b = source.as_bytes();
    let mut out = Vec::new();
    let (mut i, mut depth) = (0, 0usize);
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'(' | b'{' | b'[' => depth += 1,
            b')' | b'}' | b']' => depth = depth.saturating_sub(1),
            _ if depth == 0
                && (source[i..].starts_with("permit") || source[i..].starts_with("forbid"))
                && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_')) =>
            {
                out.push(i);
                i += 6;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// Checks a policy source.
pub fn validate(source: &str) -> Result<Rules, Vec<Diagnostic>> {
    compile("draft", source)
}

/// The request attributes the rules can read (the `context` of the schema).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestContext {
    pub dialect: String,
    pub stream: bool,
    pub tools: bool,
    pub images: bool,
    /// Hour in UTC, 0-23.
    pub hour: u8,
    /// ISO weekday in UTC, 1 (Monday) - 7 (Sunday).
    pub weekday: u8,
    pub max_output_tokens: Option<u32>,
    /// The forwarded fields of Chat Completions in the request (ADR-0058), also those a
    /// target then does not receive.
    pub extra_fields: Vec<String>,
}

impl RequestContext {
    /// Fills hour and weekday from a Unix time in seconds.
    pub fn at_unix(mut self, unix: i64) -> Self {
        (self.hour, self.weekday) = hour_and_weekday(unix);
        self
    }

    fn to_cedar(&self) -> Context {
        let mut pairs = vec![
            (
                "dialect".to_string(),
                RestrictedExpression::new_string(self.dialect.clone()),
            ),
            ("stream".into(), RestrictedExpression::new_bool(self.stream)),
            ("tools".into(), RestrictedExpression::new_bool(self.tools)),
            ("images".into(), RestrictedExpression::new_bool(self.images)),
            (
                "hour".into(),
                RestrictedExpression::new_long(self.hour.into()),
            ),
            (
                "weekday".into(),
                RestrictedExpression::new_long(self.weekday.into()),
            ),
        ];
        pairs.push((
            "extra_fields".into(),
            RestrictedExpression::new_set(
                self.extra_fields
                    .iter()
                    .map(|f| RestrictedExpression::new_string(f.clone())),
            ),
        ));
        if let Some(m) = self.max_output_tokens {
            pairs.push((
                "max_output_tokens".into(),
                RestrictedExpression::new_long(m.into()),
            ));
        }
        Context::from_pairs(pairs).expect("context attributes are distinct")
    }
}

/// Hour (0-23) and ISO weekday (1-7) in UTC of a Unix time in seconds.
fn hour_and_weekday(unix: i64) -> (u8, u8) {
    let days = unix.div_euclid(86_400);
    let hour = (unix.rem_euclid(86_400) / 3600) as u8;
    // 1970-01-01 was a Thursday (ISO 4).
    let weekday = ((days + 3).rem_euclid(7) + 1) as u8;
    (hour, weekday)
}

/// The key that sends the request.
#[derive(Debug, Clone, Copy)]
pub struct Principal<'a> {
    pub organization_id: &'a str,
    pub project_id: &'a str,
    pub api_key_id: &'a str,
}

/// One target of the route.
#[derive(Debug, Clone, Copy)]
pub struct Target<'a> {
    pub deployment_id: &'a str,
    pub model: &'a str,
    pub family: ProviderFamily,
    pub upstream_model: &'a str,
    /// `resource.local`: the provider is hosted in house and the deployment runs there
    /// (ADR-0039, [`lgw_config::is_local`]).
    pub local: bool,
}

/// An element of an MCP server.
#[derive(Debug, Clone, Copy)]
pub struct McpTarget<'a> {
    pub server_id: &'a str,
    /// The registered name, `/mcp/{name}`.
    pub server: &'a str,
    /// `resource.local`: the server is hosted in house.
    pub local: bool,
    pub element: McpElement<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpElement<'a> {
    Tool(&'a str),
    Prompt(&'a str),
    /// The decoded address, or the template when templates are listed.
    Resource(&'a str),
}

/// Outcome for one target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Verdict {
    pub allowed: bool,
    /// Ids of the policies (not of single rules) that forbid the target.
    pub policy_ids: Vec<String>,
    /// Rules that could not be evaluated (for example a missing optional attribute):
    /// Cedar skips them, so they forbid nothing.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
}

impl Default for Verdict {
    /// What nothing forbids is allowed.
    fn default() -> Self {
        Self {
            allowed: true,
            policy_ids: Vec::new(),
            errors: Vec::new(),
        }
    }
}

fn uid(kind: &str, id: &str) -> EntityUid {
    EntityUid::from_type_name_and_id(
        format!("Lgw::{kind}").parse().expect("valid entity type"),
        cedar_policy::EntityId::new(id),
    )
}

/// The enabled policies of every organization, ready to evaluate.
#[derive(Default)]
pub struct Engine {
    by_org: HashMap<String, Rules>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("organizations", &self.by_org.len())
            .finish()
    }
}

/// A policy of the snapshot that does not compile on this node.
#[derive(Debug, thiserror::Error)]
#[error("policy {id}: {detail}")]
pub struct EngineError {
    pub id: String,
    pub detail: String,
}

impl Engine {
    /// Compiles the policies of a snapshot. The control plane validated them already, so a
    /// failure means a schema mismatch between the two and the snapshot must be refused.
    pub fn build(policies: &[Policy]) -> Result<Self, EngineError> {
        let mut by_org: HashMap<String, Rules> = HashMap::new();
        for p in policies {
            let rules = compile(&p.id, &p.source).map_err(|d| EngineError {
                id: p.id.clone(),
                detail: d
                    .into_iter()
                    .map(|d| d.message)
                    .collect::<Vec<_>>()
                    .join("; "),
            })?;
            let org = by_org.entry(p.organization_id.clone()).or_default();
            org.add(&rules).map_err(|e| EngineError {
                id: p.id.clone(),
                detail: e.to_string(),
            })?;
        }
        Ok(Self { by_org })
    }

    /// Adds or replaces one policy, for the console test of a draft.
    pub fn with_draft(
        mut self,
        org: &str,
        id: &str,
        source: &str,
    ) -> Result<Self, Vec<Diagnostic>> {
        let draft = compile(id, source)?;
        let old = self.by_org.remove(org).unwrap_or_default();
        let mut rules = old.without(id);
        rules.add(&draft).expect("ids stay distinct");
        self.by_org.insert(org.to_string(), rules);
        Ok(self)
    }

    /// Removes one policy, for the console test of a disabled draft.
    pub fn without(mut self, org: &str, id: &str) -> Self {
        if let Some(rules) = self.by_org.get_mut(org) {
            *rules = rules.without(id);
        }
        self
    }

    /// True if the organization has rules to evaluate for a scope.
    pub fn applies_to(&self, org: &str, scope: Scope) -> bool {
        self.rules_of(org, scope).is_some()
    }

    fn rules_of(&self, org: &str, scope: Scope) -> Option<&PolicySet> {
        self.by_org
            .get(org)
            .map(|rules| rules.set(scope))
            .filter(|set| !set.is_empty())
    }

    /// Number of rules across all organizations.
    pub fn rules(&self) -> usize {
        self.by_org.values().map(Rules::len).sum()
    }

    /// Checks one target. Without rules for the organization, everything is allowed.
    pub fn check(&self, who: Principal<'_>, target: Target<'_>, ctx: &RequestContext) -> Verdict {
        let Some(set) = self.rules_of(who.organization_id, Scope::Models) else {
            return Verdict::default();
        };
        let resource = uid("Deployment", target.deployment_id);
        let attrs = HashMap::from([
            (
                "model".to_string(),
                RestrictedExpression::new_string(target.model.into()),
            ),
            (
                "provider".into(),
                RestrictedExpression::new_string(target.family.as_str().into()),
            ),
            ("local".into(), RestrictedExpression::new_bool(target.local)),
            (
                "upstream_model".into(),
                RestrictedExpression::new_string(target.upstream_model.into()),
            ),
        ]);
        let resource = Entity::new(resource, attrs, HashSet::new()).expect("valid attributes");
        decide(set, who, INFER.clone(), vec![resource], ctx.to_cedar())
    }

    /// Checks one element of an MCP server, at a Unix time in seconds.
    pub fn check_mcp(&self, who: Principal<'_>, target: McpTarget<'_>, unix: i64) -> Verdict {
        let Some(set) = self.rules_of(who.organization_id, Scope::Mcp) else {
            return Verdict::default();
        };
        let (action, kind, attribute, name) = match target.element {
            McpElement::Tool(name) => ("call_tool", "McpTool", "name", name),
            McpElement::Prompt(name) => ("get_prompt", "McpPrompt", "name", name),
            McpElement::Resource(uri) => ("read_resource", "McpResource", "uri", uri),
        };
        let server = uid("McpServer", target.server_id);
        let attrs = HashMap::from([
            (
                "server".to_string(),
                RestrictedExpression::new_string(target.server.into()),
            ),
            (
                attribute.into(),
                RestrictedExpression::new_string(name.into()),
            ),
            ("local".into(), RestrictedExpression::new_bool(target.local)),
        ]);
        let resource = Entity::new(
            uid(kind, &format!("{}/{name}", target.server_id)),
            attrs,
            HashSet::from([server.clone()]),
        )
        .expect("valid attributes");
        let (hour, weekday) = hour_and_weekday(unix);
        let context = Context::from_pairs([
            (
                "hour".to_string(),
                RestrictedExpression::new_long(hour.into()),
            ),
            (
                "weekday".into(),
                RestrictedExpression::new_long(weekday.into()),
            ),
        ])
        .expect("context attributes are distinct");
        let resources = vec![resource, Entity::new_no_attrs(server, HashSet::new())];
        decide(set, who, uid("Action", action), resources, context)
    }
}

/// Evaluates the rules on the first of the resources; the others are its parents.
fn decide(
    set: &PolicySet,
    who: Principal<'_>,
    action: EntityUid,
    resources: Vec<Entity>,
    context: Context,
) -> Verdict {
    let org = uid("Organization", who.organization_id);
    let project = uid("Project", who.project_id);
    let key = uid("ApiKey", who.api_key_id);
    let resource = resources[0].uid();
    let tenants = [
        Entity::new_no_attrs(org.clone(), HashSet::new()),
        Entity::new_no_attrs(project.clone(), HashSet::from([org])),
        Entity::new_no_attrs(key.clone(), HashSet::from([project])),
    ];
    let entities = Entities::from_entities(tenants.into_iter().chain(resources), Some(schema()))
        .expect("entities follow the schema");
    let request = Request::new(key, action, resource, context, Some(schema()))
        .expect("request follows the schema");
    // The base permit is implicit: allowed unless a forbid matches.
    let response = Authorizer::new().is_authorized(&request, set, &entities);
    let mut policy_ids: Vec<String> = response
        .diagnostics()
        .reason()
        .map(|id| {
            let id = id.to_string();
            id.rsplit_once('#')
                .map_or(id.clone(), |(p, _)| p.to_string())
        })
        .collect();
    policy_ids.sort();
    policy_ids.dedup();
    let errors = response
        .diagnostics()
        .errors()
        .map(|e| e.to_string())
        .collect();
    Verdict {
        allowed: policy_ids.is_empty() || response.decision() == Decision::Allow,
        policy_ids,
        errors,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who() -> Principal<'static> {
        Principal {
            organization_id: "org_1",
            project_id: "prj_1",
            api_key_id: "key_1",
        }
    }

    fn target(family: ProviderFamily) -> Target<'static> {
        Target {
            deployment_id: "dep_1",
            model: "coding",
            family,
            upstream_model: "m",
            local: family.self_hosted(),
        }
    }

    fn engine(source: &str) -> Engine {
        Engine::build(&[Policy {
            id: "pol_1".into(),
            organization_id: "org_1".into(),
            name: None,
            source: source.into(),
        }])
        .unwrap()
    }

    #[test]
    fn schema_parses() {
        let _ = schema();
    }

    #[test]
    fn only_local_models_for_a_project() {
        let e = engine(
            r#"forbid (principal in Lgw::Project::"prj_1", action == Lgw::Action::"infer", resource)
               when { !resource.local };"#,
        );
        let ctx = RequestContext {
            dialect: "chat_completions".into(),
            ..Default::default()
        };
        let remote = e.check(who(), target(ProviderFamily::Anthropic), &ctx);
        assert!(!remote.allowed);
        assert_eq!(remote.policy_ids, ["pol_1"]);
        assert!(e.check(who(), target(ProviderFamily::Ollama), &ctx).allowed);
        // A cloud model behind the Ollama in house is not local.
        let cloud = Target {
            local: false,
            ..target(ProviderFamily::Ollama)
        };
        assert!(!e.check(who(), cloud, &ctx).allowed);
        // Another project of the same organization is not touched.
        let other = Principal {
            project_id: "prj_2",
            ..who()
        };
        assert!(
            e.check(other, target(ProviderFamily::Anthropic), &ctx)
                .allowed
        );
        // Nor another organization.
        let stranger = Principal {
            organization_id: "org_2",
            ..who()
        };
        assert!(
            e.check(stranger, target(ProviderFamily::Anthropic), &ctx)
                .allowed
        );
    }

    #[test]
    fn context_attributes() {
        let e = engine(
            r#"forbid (principal, action, resource) when { context.stream && context.hour >= 20 };
               forbid (principal, action, resource)
               when { context has max_output_tokens && context.max_output_tokens > 4096 };"#,
        );
        let base = RequestContext {
            dialect: "messages".into(),
            ..Default::default()
        };
        let t = target(ProviderFamily::Openai);
        assert!(e.check(who(), t, &base).allowed);
        let late = RequestContext {
            stream: true,
            ..base.clone()
        }
        .at_unix(20 * 3600);
        assert!(!e.check(who(), t, &late).allowed);
        let big = RequestContext {
            max_output_tokens: Some(8000),
            ..base
        };
        assert!(!e.check(who(), t, &big).allowed);
    }

    #[test]
    fn forwarded_fields_only_toward_local_models() {
        // The example of docs/spec/inference-api.md#campi-inoltrati.
        let e = engine(
            r#"forbid (principal, action == Lgw::Action::"infer", resource)
               when { context.extra_fields.contains("logprobs") && !resource.local };"#,
        );
        let asks = RequestContext {
            dialect: "chat_completions".into(),
            extra_fields: vec!["logprobs".into(), "top_logprobs".into()],
            ..Default::default()
        };
        assert!(
            !e.check(who(), target(ProviderFamily::Openai), &asks)
                .allowed
        );
        assert!(e.check(who(), target(ProviderFamily::Vllm), &asks).allowed);
        let plain = RequestContext {
            extra_fields: Vec::new(),
            ..asks
        };
        assert!(
            e.check(who(), target(ProviderFamily::Openai), &plain)
                .allowed
        );
    }

    #[test]
    fn weekday_and_hour_in_utc() {
        // 2026-12-13 is a Sunday.
        let c = RequestContext::default().at_unix(1_797_120_000 + 5 * 3600);
        assert_eq!(c.weekday, 7);
        assert_eq!(c.hour, 5);
    }

    #[test]
    fn validation_rejects_permit_templates_and_schema_errors() {
        assert_eq!(
            validate(r#"forbid (principal, action, resource);"#)
                .unwrap()
                .len(),
            1
        );
        let permit = validate(r#"permit (principal, action, resource);"#).unwrap_err();
        assert!(permit[0].message.contains("forbid"), "{permit:?}");
        assert_eq!(permit[0].line, Some(1));
        assert!(validate(r#"forbid (principal == ?principal, action, resource);"#).is_err());
        let typo = validate("forbid (principal, action, resource)\n  when { resource.lokal };")
            .unwrap_err();
        assert_eq!(typo[0].line, Some(2), "{typo:?}");
        let syntax = validate("forbid (principal, action resource);").unwrap_err();
        assert_eq!(syntax[0].line, Some(1), "{syntax:?}");
        assert!(validate("").is_err());
    }

    #[test]
    fn drafts_replace_saved_policies() {
        let e = engine(r#"forbid (principal, action, resource) when { !resource.local };"#);
        let ctx = RequestContext::default();
        let t = target(ProviderFamily::Openai);
        assert!(!e.check(who(), t, &ctx).allowed);
        let e = e
            .with_draft(
                "org_1",
                "pol_1",
                r#"forbid (principal, action, resource) when { context.tools };"#,
            )
            .unwrap();
        assert!(e.check(who(), t, &ctx).allowed);
        let e = e.without("org_1", "pol_1");
        assert!(!e.applies_to("org_1", Scope::Models));
    }

    fn scopes_of(source: &str) -> Result<Vec<Scope>, String> {
        validate(source)
            .map(|rules| rules.applies_to())
            .map_err(|d| d[0].message.clone())
    }

    #[test]
    fn rules_apply_to_what_they_can_read() {
        use Scope::{Mcp, Models};
        for (source, expected) in [
            // Valid before the MCP part existed: they stay valid, for the models only.
            (
                r#"forbid (principal, action, resource) when { resource.provider == "openai" };"#,
                vec![Models],
            ),
            (
                "forbid (principal, action, resource) when { context.images };",
                vec![Models],
            ),
            (
                r#"forbid (principal, action == Lgw::Action::"infer", resource);"#,
                vec![Models],
            ),
            // What both have applies to both.
            (
                "forbid (principal, action, resource) when { !resource.local };",
                vec![Models, Mcp],
            ),
            (
                r#"forbid (principal, action == Lgw::Action::"call_tool", resource)
                   when { resource.server == "github" };"#,
                vec![Mcp],
            ),
            (
                r#"forbid (principal, action, resource is Lgw::McpTool)
                   when { resource.name like "delete_*" };"#,
                vec![Mcp],
            ),
            (
                r#"forbid (principal, action, resource in Lgw::McpServer::"mcp_1");"#,
                vec![Mcp],
            ),
            (
                r#"forbid (principal, action in [Lgw::Action::"infer", Lgw::Action::"call_tool"], resource)
                   when { context.hour > 20 };"#,
                vec![Models, Mcp],
            ),
            // One rule for each side.
            (
                r#"forbid (principal, action, resource) when { context.images };
                   forbid (principal, action == Lgw::Action::"get_prompt", resource);"#,
                vec![Models, Mcp],
            ),
        ] {
            assert_eq!(scopes_of(source), Ok(expected), "{source}");
        }
    }

    #[test]
    fn rules_that_would_forbid_nothing_are_not_valid() {
        for impossible in [
            r#"forbid (principal, action == Lgw::Action::"infer", resource is Lgw::McpTool);"#,
            r#"forbid (principal, action == Lgw::Action::"call_tool", resource is Lgw::McpPrompt);"#,
        ] {
            assert!(scopes_of(impossible).unwrap_err().contains("nessuna"));
        }

        let encoded = "forbid (principal, action == Lgw::Action::\"read_resource\", resource)\n  \
                       when { resource.uri == \"file:///a%20b.md\" };";
        let found = validate(encoded).unwrap_err();
        assert!(found[0].message.contains("decodificati"), "{found:?}");
        assert_eq!(found[0].line, Some(2));
        // A comment, or a percentage that opens no pair, is fine.
        let plain = r#"// file:///a%20b.md
            forbid (principal, action == Lgw::Action::"read_resource", resource) // a%20b
            when { resource.uri like "file:///100%/*" };"#;
        assert_eq!(scopes_of(plain), Ok(vec![Scope::Mcp]));

        // The diagnosis is about what the rule names.
        let tool = r#"forbid (principal, action == Lgw::Action::"call_tool", resource)
                      when { resource.uri == "x" };"#;
        assert!(scopes_of(tool).unwrap_err().contains("McpTool"));
        let model = "forbid (principal, action, resource) when { resource.providr == \"x\" };";
        assert!(scopes_of(model).unwrap_err().contains("Deployment"));
    }

    #[test]
    fn elements_of_mcp_servers() {
        let e = engine(
            r#"forbid (principal, action == Lgw::Action::"call_tool", resource)
               when { resource.server == "github" && resource.name like "delete_*" };
               forbid (principal in Lgw::Project::"prj_1", action, resource in Lgw::McpServer::"mcp_2");
               forbid (principal, action == Lgw::Action::"read_resource", resource)
               when { resource.uri like "file:///private/*" };
               forbid (principal, action, resource) when { !resource.local && context.hour >= 20 };
               forbid (principal, action, resource) when { resource.provider == "openai" };"#,
        );
        assert_eq!(e.rules(), 5);
        let on = |server_id, server, local, element, unix| {
            let target = McpTarget {
                server_id,
                server,
                local,
                element,
            };
            e.check_mcp(who(), target, unix).allowed
        };
        use McpElement::{Prompt, Resource, Tool};
        assert!(on("mcp_1", "github", true, Tool("search"), 0));
        assert!(!on("mcp_1", "github", true, Tool("delete_repo"), 0));
        // Another server, and a prompt with the same name.
        assert!(on("mcp_3", "wiki", true, Tool("delete_repo"), 0));
        assert!(on("mcp_1", "github", true, Prompt("delete_repo"), 0));
        assert!(!on("mcp_2", "x", true, Prompt("p"), 0));
        assert!(!on(
            "mcp_1",
            "github",
            true,
            Resource("file:///private/a"),
            0
        ));
        assert!(on("mcp_1", "github", true, Resource("file:///public/a"), 0));
        // The rule both sides read.
        assert!(!on("mcp_1", "github", false, Tool("search"), 21 * 3600));
        assert!(on("mcp_1", "github", false, Tool("search"), 0));
        let ctx = RequestContext::default().at_unix(21 * 3600);
        assert!(
            !e.check(who(), target(ProviderFamily::Anthropic), &ctx)
                .allowed
        );
        assert!(e.check(who(), target(ProviderFamily::Ollama), &ctx).allowed);
    }
}
