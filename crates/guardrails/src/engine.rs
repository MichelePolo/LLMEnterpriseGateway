//! Evaluation of the rules in force for a key or for a project
//! (docs/spec/guardrails.md; reference evaluator: `spec/tools/guardrails.py`).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use lgw_canonical::{
    BlockKind, CanonicalError, CanonicalRequest, CanonicalResponse, ContentBlock, ErrorCategory,
    GatewayCode, InputKind, StreamEvent,
};
use lgw_spi::{
    Filter, FilterRequest, Finding, FindingAction, FindingLevel, FindingSide, Findings,
    RequestContext, RequestDecision, ResponseDecision, RouteRequest, StreamInterceptor,
};
use regex::Regex;
use serde_json::{Map, Value};

use crate::rule::{self, Check, MAX_RULES, Reason, Rule, RuleError};
use crate::{Detector, detectors, text};

/// How much of each text of a stream a rule keeps, in characters, to find a match that
/// spans events.
const TAIL_CHARS: usize = 4096;

/// A check ready to run.
#[derive(Debug)]
enum Compiled {
    Detectors(Vec<Detector>),
    Pattern(Regex),
    Allow(Vec<String>),
    Deny(Vec<String>),
}

#[derive(Debug)]
struct CompiledRule {
    name: String,
    check: Compiled,
    on: Vec<FindingSide>,
    action: FindingAction,
}

/// Compiled patterns by their text.
#[derive(Debug, Default)]
pub struct Patterns(HashMap<String, Regex>);

impl Patterns {
    fn get(&mut self, pattern: &str) -> Result<Regex, Reason> {
        if let Some(re) = self.0.get(pattern) {
            return Ok(re.clone());
        }
        let re = rule::compile(pattern)?;
        self.0.insert(pattern.to_string(), re.clone());
        Ok(re)
    }
}

/// The rules of one level, compiled once for every key they apply to.
#[derive(Debug)]
pub struct Level {
    level: FindingLevel,
    rules: Vec<CompiledRule>,
}

impl Level {
    /// Compiles and checks the rules of a level. The Admin API calls it before saving and
    /// the node when it loads a snapshot, so both accept the same rules.
    ///
    /// `patterns` keeps the patterns already compiled: a snapshot passes the same one for
    /// all its levels, so that equal patterns share the memory.
    pub fn compile(
        level: FindingLevel,
        rules: &[Rule],
        patterns: &mut Patterns,
    ) -> Result<Self, RuleError> {
        let mut compiled: Vec<CompiledRule> = Vec::with_capacity(rules.len());
        for (i, r) in rules.iter().enumerate() {
            let error = |reason| RuleError { rule: i, reason };
            if i >= MAX_RULES {
                return Err(error(Reason::TooManyRules));
            }
            r.check_shape().map_err(error)?;
            if compiled.iter().any(|c| c.name == r.name) {
                return Err(error(Reason::DuplicateName));
            }
            let check = match &r.check {
                Check::Detectors { detectors } => Compiled::Detectors(detectors.clone()),
                Check::Pattern { pattern } => {
                    Compiled::Pattern(patterns.get(pattern).map_err(error)?)
                }
                Check::Tools { allow: Some(l), .. } => Compiled::Allow(l.clone()),
                Check::Tools { deny, .. } => Compiled::Deny(deny.clone().unwrap_or_default()),
            };
            compiled.push(CompiledRule {
                name: r.name.clone(),
                check,
                on: r.on.clone(),
                action: r.action,
            });
        }
        Ok(Self {
            level,
            rules: compiled,
        })
    }
}

/// Every rule in force for a key, or for a project in the console chat: organization,
/// project and key together.
#[derive(Debug, Clone, Default)]
pub struct Guardrails {
    levels: Vec<Arc<Level>>,
}

impl Guardrails {
    pub fn new(mut levels: Vec<Arc<Level>>) -> Self {
        levels.sort_by_key(|l| l.level);
        Self { levels }
    }

    fn rules(&self, side: FindingSide) -> impl Iterator<Item = (FindingLevel, &CompiledRule)> {
        self.levels.iter().flat_map(move |l| {
            l.rules
                .iter()
                .filter(move |r| r.on.contains(&side))
                .map(move |r| (l.level, r))
        })
    }

    /// Whether a rule looks at requests, or at responses. Without one the node does not
    /// need to read them.
    pub fn looks_at(&self, side: FindingSide) -> bool {
        self.rules(side).next().is_some()
    }

    /// Whether a rule looks for something in the text of a side.
    pub fn reads_text(&self, side: FindingSide) -> bool {
        self.rules(side).any(|(_, r)| r.check.reads_text())
    }

    /// What the rules on tools say of a tool of an MCP server, whatever their `on`: the
    /// gateway runs the call. `name` is the flattened one, `mcp__server__tool`.
    pub fn check_mcp_tool(&self, name: &str) -> Vec<Finding> {
        let tool = Tool::new(name, None, None);
        let every = self.levels.iter();
        let every = every.flat_map(|l| l.rules.iter().map(|r| (l.level, r)));
        every
            .filter(|(_, rule)| tool.forbidden(&rule.check))
            .map(|(level, rule)| rule.finding(level, FindingSide::Request, 1))
            .collect()
    }

    /// What the rules on requests find in the `params` for an MCP server: names and addresses
    /// as they are, so the caller decodes the address.
    pub fn check_mcp_request(&self, params: &Map<String, Value>) -> Vec<Finding> {
        if !self.reads_text(FindingSide::Request) {
            return Vec::new();
        }
        self.count_texts(FindingSide::Request, &text::of_params(params))
    }

    /// What the rules on responses find in a result of an MCP server, in its error or in a
    /// notification of progress.
    pub fn check_mcp_result(&self, result: &Map<String, Value>) -> Findings {
        if !self.reads_text(FindingSide::Response) {
            return Findings::default();
        }
        let texts = text::of_mcp_result(result);
        Findings {
            matches: self.count_texts(FindingSide::Response, &texts.found),
            unread: texts.unread.into_iter().collect(),
        }
    }

    /// The findings of the rules on text of a side.
    fn count_texts(&self, side: FindingSide, texts: &[text::Text<'_>]) -> Vec<Finding> {
        let mut counter = Counter::new(texts);
        let mut findings = Vec::new();
        for (level, rule) in self.rules(side) {
            let n = counter.count(&rule.check);
            if n > 0 {
                findings.push(rule.finding(level, side, n));
            }
        }
        findings
    }

    /// What the rules on requests find.
    pub fn check_request(&self, request: FilterRequest<'_>) -> Findings {
        let texts = if self.reads_text(FindingSide::Request) {
            text::read(request.dialect, request.body)
        } else {
            text::Texts::default()
        };
        let tools = match request.request {
            RouteRequest::Chat(r) => declared_tools(r),
            RouteRequest::Embeddings(_) => Vec::new(),
        };
        let mut counter = Counter::new(&texts.found);
        let mut matches = Vec::new();
        for (level, rule) in self.rules(FindingSide::Request) {
            let n = match &rule.check {
                check if check.reads_text() => counter.count(check),
                check => tools.iter().filter(|t| t.forbidden(check)).count() as u64,
            };
            if n > 0 {
                matches.push(rule.finding(level, FindingSide::Request, n));
            }
        }
        Findings {
            matches,
            unread: texts.unread.into_iter().collect(),
        }
    }

    /// What the rules on responses find in a whole response.
    pub fn check_response(&self, response: &CanonicalResponse) -> (ResponseDecision, Findings) {
        let mut stream = GuardrailStream::new(self);
        for choice in &response.choices {
            for (index, content) in (0..).zip(&choice.output.content) {
                for (part, read) in parts(content) {
                    stream.read((choice.index, index, part), read);
                }
            }
        }
        (stream.decision(), stream.findings())
    }

    /// The rules on responses for one stream, or `None` when there is none.
    pub fn stream(&self) -> Option<GuardrailStream> {
        self.looks_at(FindingSide::Response)
            .then(|| GuardrailStream::new(self))
    }
}

/// Counts the matches in some texts. Two levels often ask for the same detector: it runs
/// once.
struct Counter<'t> {
    texts: &'t [text::Text<'t>],
    detected: HashMap<Detector, u64>,
}

impl<'t> Counter<'t> {
    fn new(texts: &'t [text::Text<'t>]) -> Self {
        let detected = HashMap::new();
        Self { texts, detected }
    }

    /// None for a check on tools, which does not look at the text.
    fn count(&mut self, check: &Compiled) -> u64 {
        let texts = self.texts;
        let mut detect = |d: &Detector| {
            *self.detected.entry(*d).or_insert_with(|| {
                let count = |t: &str| detectors::of(*d).map(|s| s.find(t).len()).sum();
                texts.iter().map(|t| t.matches(count)).sum()
            })
        };
        match check {
            Compiled::Detectors(list) => list.iter().map(&mut detect).sum(),
            Compiled::Pattern(re) => {
                let count = |t: &str| re.find_iter(t).count();
                texts.iter().map(|t| t.matches(count)).sum()
            }
            Compiled::Allow(_) | Compiled::Deny(_) => 0,
        }
    }
}

/// The finding that stops a call to an MCP server, the most severe first: a `block`, or a
/// `local` when the server is not on premises.
pub fn stops(findings: &[Finding], on_premises: bool) -> Option<&Finding> {
    worst(findings).filter(|f| f.action == FindingAction::Block || !on_premises)
}

/// The error of a blocked request or response. It names the rule, never the text.
pub fn blocked(finding: &Finding) -> CanonicalError {
    error(format!("blocked by the guardrail {}", label(finding)))
}

/// The error when a rule wants a destination on premises and the model has none.
pub fn no_local_destination(finding: &Finding) -> CanonicalError {
    error(format!(
        "the guardrail {} keeps this request on premises, and no destination of this model is",
        label(finding)
    ))
}

fn error(message: String) -> CanonicalError {
    CanonicalError {
        category: ErrorCategory::ContentFilter,
        retryable: false,
        retry_after: None,
        message,
        field: None,
        code: Some(GatewayCode::GuardrailBlocked),
        provider: None,
    }
}

/// Level and name of a rule, as errors and receipts show them.
pub fn label(finding: &Finding) -> String {
    let level = match finding.level {
        FindingLevel::Organization => "org",
        FindingLevel::Project => "project",
        FindingLevel::Key => "key",
    };
    format!("{level}/{}", finding.rule)
}

/// The first finding with the most severe action.
fn worst(findings: &[Finding]) -> Option<&Finding> {
    findings
        .iter()
        .rev()
        .max_by_key(|f| f.action)
        .filter(|f| f.action > FindingAction::Flag)
}

impl Compiled {
    fn reads_text(&self) -> bool {
        matches!(self, Self::Detectors(_) | Self::Pattern(_))
    }
}

impl CompiledRule {
    fn finding(&self, level: FindingLevel, on: FindingSide, matches: u64) -> Finding {
        Finding {
            level,
            rule: self.name.clone(),
            action: self.action,
            on,
            matches,
        }
    }
}

/// A tool declared in a request or called in a response.
struct Tool<'a> {
    /// The flattened name: `namespace__name` for a tool in a namespace.
    name: String,
    /// The type of a tool the provider runs.
    kind: Option<&'a str>,
}

/// The type of a remote MCP server in Responses.
const REMOTE_SERVER: &str = "mcp";

impl<'a> Tool<'a> {
    fn new(name: &str, namespace: Option<&str>, kind: Option<&'a str>) -> Self {
        let name = match namespace {
            Some(ns) => format!("{ns}__{name}"),
            None => name.to_string(),
        };
        Self { name, kind }
    }

    /// A deny list looks at name and type, and an entry covers the versions of a type. An
    /// allow list trusts the name only when it is the type without its date
    /// (`web_search_20260318`): the client writes the name, the type decides what the
    /// provider does.
    ///
    /// The name of a remote MCP server is the prefix of its tools: a deny list takes it if
    /// one of them may be denied. The client writes that label too, so only the type
    /// allows it.
    fn forbidden(&self, check: &Compiled) -> bool {
        match (check, self.kind) {
            (Compiled::Deny(list), None) => listed(list, &self.name),
            (Compiled::Deny(list), Some(kind)) => {
                let one_of_its_tools =
                    |e: &String| kind == REMOTE_SERVER && e.starts_with(&self.name);
                listed(list, &self.name)
                    || listed(list, kind)
                    || list
                        .iter()
                        .any(|e| version(kind, e).is_some() || one_of_its_tools(e))
            }
            (Compiled::Allow(list), None) => !listed(list, &self.name),
            (Compiled::Allow(list), Some(kind)) => {
                let dated = version(kind, &self.name).is_some_and(is_date);
                !(listed(list, kind) || (dated && listed(list, &self.name)))
            }
            _ => false,
        }
    }
}

/// `20260318` and `preview` are versions of `web_search`, in the types
/// `web_search_20260318` and `web_search_preview`.
fn version<'a>(kind: &'a str, name: &str) -> Option<&'a str> {
    kind.strip_prefix(name)?.strip_prefix('_')
}

fn is_date(version: &str) -> bool {
    version.starts_with(|c: char| c.is_ascii_digit())
        && version.bytes().all(|b| b.is_ascii_digit() || b == b'_')
}

fn listed(entries: &[String], identifier: &str) -> bool {
    entries.iter().any(|e| match e.strip_suffix('*') {
        Some(prefix) => identifier.starts_with(prefix),
        None => e == identifier,
    })
}

fn declared_tools(request: &CanonicalRequest) -> Vec<Tool<'_>> {
    let tools = request.tools.iter().flatten();
    tools
        .map(|t| {
            let kind = t.hosted.as_ref().map(|h| h.tool.as_str());
            if kind == Some(REMOTE_SERVER) {
                let config = t.hosted.as_ref().and_then(|h| h.config.as_ref());
                let label = config.and_then(|c| c.get("server_label")?.as_str());
                let name = format!("mcp__{}__", label.unwrap_or_default());
                return Tool::new(&name, None, kind);
            }
            Tool::new(&t.name, t.namespace.as_deref(), kind)
        })
        .collect()
}

/// A text that goes on from event to event: choice, block, and part of the block. Part 0 is
/// its text, the others the parts of a reasoning summary: they are separate texts.
type Place = (u32, u32, u32);

/// What the rules on responses read of a block.
enum Part<'a> {
    Text(Cow<'a, str>),
    /// JSON as the provider writes it: a fragment of it in a stream.
    Arguments(&'a str),
    Call(Tool<'a>),
}

/// Free text for a tool is read as it is, arguments with their escapes decoded.
fn tool_input(kind: InputKind, raw: &str) -> Part<'_> {
    match kind {
        InputKind::Json => Part::Arguments(raw),
        InputKind::Text => Part::Text(raw.into()),
    }
}

/// What a tool of the provider got or gave back. Part 0 is for the arguments of a call that
/// come in fragments.
fn payload_parts(payload: &Value) -> impl Iterator<Item = (u32, Part<'_>)> {
    let texts = text::of_payload(payload).into_iter();
    (1..).zip(texts.map(|t| Part::Text(t.raw)))
}

/// The parts of a block, each with its position in the block.
fn parts(block: &ContentBlock) -> Vec<(u32, Part<'_>)> {
    match block {
        ContentBlock::Text { text, .. } | ContentBlock::Refusal { text, .. } => {
            vec![(0, Part::Text(text.into()))]
        }
        ContentBlock::Reasoning { text, summary, .. } => {
            let text = text.iter().map(|t| (0, Part::Text(t.into())));
            let summary = summary.iter().flatten().map(|t| Part::Text(t.into()));
            text.chain((1..).zip(summary)).collect()
        }
        ContentBlock::ToolUse {
            name,
            namespace,
            input,
            ..
        } => vec![
            (0, Part::Call(Tool::new(name, namespace.as_deref(), None))),
            (0, tool_input(input.kind, &input.raw)),
        ],
        ContentBlock::HostedToolCall { tool, payload, .. } => {
            let call = (0, Part::Call(Tool::new(tool, None, None)));
            std::iter::once(call)
                .chain(payload_parts(payload))
                .collect()
        }
        ContentBlock::HostedToolResult { payload, .. } => payload_parts(payload).collect(),
        _ => Vec::new(),
    }
}

/// A rule on responses while a stream goes by.
struct Watch {
    level: FindingLevel,
    /// The rule is `rules[index]` of its level.
    source: Arc<Level>,
    index: usize,
    matches: u64,
    /// The last characters of each text, since the last match.
    tails: HashMap<Place, String>,
}

/// State of the rules on responses for one stream.
pub struct GuardrailStream {
    watches: Vec<Watch>,
    blocked: bool,
    /// The tools that get free text instead of JSON.
    free_text: HashSet<Place>,
    /// The open texts.
    texts: HashMap<Place, OpenText>,
}

#[derive(Default)]
struct OpenText {
    /// Bytes that came so far, as the provider wrote them.
    bytes: usize,
    unescape: text::Unescape,
}

impl GuardrailStream {
    fn new(guardrails: &Guardrails) -> Self {
        let watches = guardrails.levels.iter().flat_map(|l| {
            let on_response =
                |(_, r): &(usize, &CompiledRule)| r.on.contains(&FindingSide::Response);
            l.rules
                .iter()
                .enumerate()
                .filter(on_response)
                .map(|(index, _)| Watch {
                    level: l.level,
                    source: l.clone(),
                    index,
                    matches: 0,
                    tails: HashMap::new(),
                })
        });
        Self {
            watches: watches.collect(),
            blocked: false,
            free_text: HashSet::new(),
            texts: HashMap::new(),
        }
    }

    fn read(&mut self, place: Place, part: Part<'_>) {
        let part = match part {
            Part::Arguments(raw) => {
                let open = self.texts.entry(place).or_default();
                open.bytes += raw.len();
                let decoded = open.unescape.decode(raw);
                Part::Text(decoded.into())
            }
            Part::Text(text) => {
                self.texts.entry(place).or_default().bytes += text.len();
                Part::Text(text)
            }
            part => part,
        };
        for w in &mut self.watches {
            let rule = &w.source.rules[w.index];
            let hits = match (&part, &rule.check) {
                (Part::Text(text), Compiled::Detectors(_) | Compiled::Pattern(_)) => {
                    let tail = w.tails.entry(place).or_default();
                    tail.push_str(text);
                    scan_tail(&rule.check, tail)
                }
                (Part::Call(tool), check) => u64::from(tool.forbidden(check)),
                _ => 0,
            };
            w.matches += hits;
            self.blocked |= hits > 0 && rule.action == FindingAction::Block;
        }
    }

    /// The end of a block repeats it whole. Some providers send a part of it only here, or
    /// in the event that opens the block: a text that is not the one of its deltas is read
    /// from the start. The name of a tool always comes in the header.
    fn end(&mut self, (choice, index): (u32, u32), block: &ContentBlock) {
        let hosted = matches!(block, ContentBlock::HostedToolCall { .. });
        let streamed = self.texts.contains_key(&(choice, index, 0));
        for (part, read) in parts(block) {
            let place = (choice, index, part);
            let len = match &read {
                Part::Text(text) => text.len(),
                Part::Arguments(raw) => raw.len(),
                Part::Call(_) => continue,
            };
            // The payload of a call repeats the arguments already read in fragments.
            if hosted && streamed {
                continue;
            }
            if self.texts.get(&place).map_or(0, |t| t.bytes) != len {
                self.forget(|p| *p == place);
                self.read(place, read);
            }
        }
        self.forget(|p| (p.0, p.1) == (choice, index));
    }

    /// Drops the state of the texts that are over.
    fn forget(&mut self, over: impl Fn(&Place) -> bool) {
        self.texts.retain(|p, _| !over(p));
        for w in &mut self.watches {
            w.tails.retain(|p, _| !over(p));
        }
    }

    fn decision(&self) -> ResponseDecision {
        match worst(&self.findings().matches) {
            Some(f) if self.blocked => ResponseDecision::Abort(blocked(f)),
            _ => ResponseDecision::Continue,
        }
    }
}

/// Matches in the tail of a text. After one, the tail starts again from its end: a match
/// that grows with the next event counts once.
fn scan_tail(check: &Compiled, tail: &mut String) -> u64 {
    let ends: Vec<usize> = match check {
        Compiled::Detectors(list) => list
            .iter()
            .flat_map(|d| detectors::of(*d))
            .flat_map(|s| s.find(tail))
            .map(|(_, end)| end)
            .collect(),
        Compiled::Pattern(re) => re.find_iter(tail).map(|m| m.end()).collect(),
        _ => Vec::new(),
    };
    let keep = match ends.iter().max() {
        Some(end) => *end,
        // Byte length first: it is cheap, and an upper bound of the characters.
        None if tail.len() > TAIL_CHARS => tail
            .char_indices()
            .rev()
            .nth(TAIL_CHARS - 1)
            .map_or(0, |(i, _)| i),
        None => 0,
    };
    tail.drain(..keep);
    ends.len() as u64
}

impl StreamInterceptor for GuardrailStream {
    fn on_event(&mut self, event: &StreamEvent) -> ResponseDecision {
        let at = |choice: &Option<u32>, index: &u32| (choice.unwrap_or(0), *index, 0);
        match event {
            StreamEvent::BlockStart {
                choice,
                index,
                block,
            } => {
                let call = match block.kind {
                    BlockKind::ToolUse => block.name.as_deref(),
                    BlockKind::HostedToolCall => block.tool.as_deref(),
                    _ => None,
                };
                if block.input_kind == Some(InputKind::Text) {
                    self.free_text.insert(at(choice, index));
                }
                if let Some(name) = call {
                    let tool = Tool::new(name, block.namespace.as_deref(), None);
                    self.read(at(choice, index), Part::Call(tool));
                }
            }
            StreamEvent::TextDelta {
                choice,
                index,
                text,
            }
            | StreamEvent::ReasoningDelta {
                choice,
                index,
                text,
            } => self.read(at(choice, index), Part::Text(text.into())),
            StreamEvent::ReasoningSummaryDelta {
                choice,
                index,
                summary_index,
                text,
            } => {
                let (choice, block, _) = at(choice, index);
                self.read((choice, block, summary_index + 1), Part::Text(text.into()));
            }
            StreamEvent::ToolInputDelta { choice, index, raw } => {
                let place = at(choice, index);
                let kind = match self.free_text.contains(&place) {
                    true => InputKind::Text,
                    false => InputKind::Json,
                };
                self.read(place, tool_input(kind, raw));
            }
            StreamEvent::BlockEnd {
                choice,
                index,
                block,
            } => self.end((choice.unwrap_or(0), *index), block),
            _ => return ResponseDecision::Continue,
        }
        self.decision()
    }

    fn findings(&self) -> Findings {
        let found =
            self.watches.iter().filter(|w| w.matches > 0).map(|w| {
                w.source.rules[w.index].finding(w.level, FindingSide::Response, w.matches)
            });
        Findings {
            matches: found.collect(),
            unread: Vec::new(),
        }
    }
}

#[async_trait]
impl Filter for Guardrails {
    fn name(&self) -> &str {
        "guardrails"
    }

    async fn on_request(
        &self,
        _ctx: &RequestContext,
        request: FilterRequest<'_>,
    ) -> (RequestDecision, Findings) {
        let findings = self.check_request(request);
        let decision = match worst(&findings.matches) {
            Some(f) if f.action == FindingAction::Block => RequestDecision::Reject(blocked(f)),
            Some(_) => RequestDecision::KeepLocal,
            None => RequestDecision::Continue,
        };
        (decision, findings)
    }

    async fn on_response(
        &self,
        _ctx: &RequestContext,
        response: &CanonicalResponse,
    ) -> (ResponseDecision, Findings) {
        self.check_response(response)
    }

    fn open_stream(&self, _ctx: &RequestContext) -> Option<Box<dyn StreamInterceptor>> {
        self.stream()
            .map(|s| Box::new(s) as Box<dyn StreamInterceptor>)
    }
}

/// How many entries a receipt lists.
const MAX_LABELS: usize = 8;

/// The `guardrails` member of a receipt: what was found in the request, the most severe
/// first, at most eight entries, and how many were left out.
pub fn receipt_labels(findings: &Findings) -> (Vec<String>, usize) {
    let of = |action: FindingAction, name: &'static str| {
        findings
            .matches
            .iter()
            .filter(move |f| f.action == action && f.on == FindingSide::Request)
            .map(move |f| format!("{name}:{}", label(f)))
    };
    let unread = findings.unread.iter().map(|u| {
        let kind = match u {
            lgw_spi::Unread::Document => "document",
            lgw_spi::Unread::Encrypted => "encrypted",
            lgw_spi::Unread::Image => "image",
            lgw_spi::Unread::Tokens => "tokens",
        };
        format!("unread:{kind}")
    });
    let mut labels: Vec<String> = of(FindingAction::Block, "block")
        .chain(of(FindingAction::Local, "local"))
        .chain(unread)
        .chain(of(FindingAction::Flag, "flag"))
        .collect();
    let omitted = labels.len().saturating_sub(MAX_LABELS);
    labels.truncate(MAX_LABELS);
    (labels, omitted)
}
