//! Cedar access policies of the gateway (ADR-0015, ADR-0026).
//!
//! Policies can only restrict: the engine adds an implicit base `permit` and accepts only
//! `forbid` rules. An inference request is checked once per target of the model's route;
//! the targets a rule forbids leave the routing plan.

use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use std::sync::LazyLock;

use cedar_policy::{
    Authorizer, Context, Decision, Effect, Entities, Entity, EntityUid, PolicyId, PolicySet,
    Request, RestrictedExpression, Schema, ValidationMode, Validator,
};
use lgw_config::{Policy, ProviderFamily};
use serde::Serialize;

/// The gateway Cedar schema, a versioned contract kept in `spec/cedar/`.
pub const SCHEMA_SOURCE: &str = include_str!("../../../spec/cedar/gateway.cedarschema");

/// Most rules a single policy may hold.
pub const MAX_RULES: usize = 100;
/// Longest policy source accepted, in bytes.
pub const MAX_SOURCE: usize = 64 * 1024;

static SCHEMA: LazyLock<Schema> = LazyLock::new(|| {
    Schema::from_cedarschema_str(SCHEMA_SOURCE)
        .map(|(s, _)| s)
        .expect("the gateway Cedar schema is valid")
});

static INFER: LazyLock<EntityUid> =
    LazyLock::new(|| EntityUid::from_str(r#"Lgw::Action::"infer""#).expect("valid action"));

/// The gateway schema, parsed.
pub fn schema() -> &'static Schema {
    &SCHEMA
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
pub fn compile(id: &str, source: &str) -> Result<PolicySet, Vec<Diagnostic>> {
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
    let mut set = PolicySet::new();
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
        let renamed = rule.new_id(PolicyId::new(format!("{id}#{n}")));
        if let Err(e) = set.add(renamed) {
            problems.push(Diagnostic::plain(e.to_string()));
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    let result = Validator::new(schema().clone()).validate(&set, ValidationMode::Strict);
    let errors: Vec<_> = result
        .validation_errors()
        .map(|e| Diagnostic::from_miette(source, e, e.to_string()))
        .collect();
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(set)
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

/// Checks a policy source; returns the number of rules.
pub fn validate(source: &str) -> Result<usize, Vec<Diagnostic>> {
    compile("draft", source).map(|s| s.policies().count())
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
        let days = unix.div_euclid(86_400);
        self.hour = (unix.rem_euclid(86_400) / 3600) as u8;
        // 1970-01-01 was a Thursday (ISO 4).
        self.weekday = ((days + 3).rem_euclid(7) + 1) as u8;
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

fn uid(kind: &str, id: &str) -> EntityUid {
    EntityUid::from_type_name_and_id(
        format!("Lgw::{kind}").parse().expect("valid entity type"),
        cedar_policy::EntityId::new(id),
    )
}

/// The enabled policies of every organization, ready to evaluate.
#[derive(Default)]
pub struct Engine {
    by_org: HashMap<String, PolicySet>,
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
        let mut by_org: HashMap<String, PolicySet> = HashMap::new();
        for p in policies {
            let set = compile(&p.id, &p.source).map_err(|d| EngineError {
                id: p.id.clone(),
                detail: d
                    .into_iter()
                    .map(|d| d.message)
                    .collect::<Vec<_>>()
                    .join("; "),
            })?;
            let org = by_org.entry(p.organization_id.clone()).or_default();
            for rule in set.policies() {
                org.add(rule.clone()).map_err(|e| EngineError {
                    id: p.id.clone(),
                    detail: e.to_string(),
                })?;
            }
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
        let prefix = format!("{id}#");
        let old = self.by_org.remove(org).unwrap_or_default();
        let mut set = PolicySet::new();
        for rule in old
            .policies()
            .filter(|r| !r.id().to_string().starts_with(&prefix))
        {
            set.add(rule.clone()).expect("ids stay distinct");
        }
        for rule in draft.policies() {
            set.add(rule.clone()).expect("ids stay distinct");
        }
        self.by_org.insert(org.to_string(), set);
        Ok(self)
    }

    /// Removes one policy, for the console test of a disabled draft.
    pub fn without(mut self, org: &str, id: &str) -> Self {
        if let Some(old) = self.by_org.remove(org) {
            let prefix = format!("{id}#");
            let mut set = PolicySet::new();
            for rule in old
                .policies()
                .filter(|r| !r.id().to_string().starts_with(&prefix))
            {
                set.add(rule.clone()).expect("ids stay distinct");
            }
            self.by_org.insert(org.to_string(), set);
        }
        self
    }

    /// True if the organization has rules to evaluate.
    pub fn applies_to(&self, org: &str) -> bool {
        self.by_org.get(org).is_some_and(|s| !s.is_empty())
    }

    /// Number of rules across all organizations.
    pub fn rules(&self) -> usize {
        self.by_org.values().map(|s| s.policies().count()).sum()
    }

    /// Checks one target. Without rules for the organization, everything is allowed.
    pub fn check(&self, who: Principal<'_>, target: Target<'_>, ctx: &RequestContext) -> Verdict {
        let Some(set) = self
            .by_org
            .get(who.organization_id)
            .filter(|s| !s.is_empty())
        else {
            return Verdict {
                allowed: true,
                policy_ids: vec![],
                errors: vec![],
            };
        };
        let org = uid("Organization", who.organization_id);
        let project = uid("Project", who.project_id);
        let key = uid("ApiKey", who.api_key_id);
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
        let entities = [
            Entity::new_no_attrs(org.clone(), HashSet::new()),
            Entity::new_no_attrs(project.clone(), HashSet::from([org])),
            Entity::new_no_attrs(key.clone(), HashSet::from([project])),
            Entity::new(resource.clone(), attrs, HashSet::new()).expect("valid attributes"),
        ];
        let entities =
            Entities::from_entities(entities, Some(schema())).expect("entities follow the schema");
        let request = Request::new(key, INFER.clone(), resource, ctx.to_cedar(), Some(schema()))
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
        assert_eq!(validate(r#"forbid (principal, action, resource);"#), Ok(1));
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
        assert!(!e.applies_to("org_1"));
    }
}
