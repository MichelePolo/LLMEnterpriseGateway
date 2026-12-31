//! The reading of the catalog of a server (docs/spec/mcp.md, «Il catalogo»): it finds the
//! protocol, then reads every page of the lists. Only the members an administrator sees are
//! kept. Nothing here decides what can be approved: the control plane does.

use std::time::{Duration, Instant};

use lgw_egress::{AllowEntry, Refusal};
use lgw_mcp::{Kind, META, Protocol, initialize, keep, own_request};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::VERSION;
use crate::request::ReadRequest;
use crate::transport::{Failure, Reply, SESSION, Upstream, unexpected};

/// Most elements of a reading, and the most their definitions weigh.
pub const MAX_ELEMENTS: usize = 1000;
const MAX_BYTES: usize = 4 << 20;
/// Largest answer of the server: a page over the limits above can still be cut.
const MAX_ANSWER: usize = 8 << 20;
/// Characters kept of the instructions, and of the name and version of a server.
const MAX_INSTRUCTIONS: usize = 65_536;
const MAX_INFO: usize = 200;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Timeout of one message, and of the whole reading.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(30);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

const METHOD_NOT_FOUND: i64 = -32601;
const UNSUPPORTED_VERSION: i64 = -32022;
/// The other errors that only a server of the new protocol gives.
const NEW_ERRORS: [i64; 2] = [-32020, -32021];

/// Failure codes of `McpReadOutcome.error.code`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Unreachable,
    DnsError,
    TlsError,
    Unauthorized,
    NotFound,
    Timeout,
    EgressDenied,
    UnexpectedResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutcomeError {
    pub code: ErrorCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// What a server says of itself: shown only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// `McpReadOutcome` of distribution.yaml. Anything else a node sends is dropped.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<Protocol>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_info: Option<ServerInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resource_templates: Vec<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompts: Vec<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<OutcomeError>,
}

impl Outcome {
    /// A reading that gave nothing, in our own words.
    pub fn failed(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            error: Some(OutcomeError {
                code,
                message: Some(message.into()),
            }),
            ..Self::default()
        }
    }

    fn list(&mut self, kind: Kind) -> &mut Vec<Map<String, Value>> {
        match kind {
            Kind::Tool => &mut self.tools,
            Kind::Resource => &mut self.resources,
            Kind::ResourceTemplate => &mut self.resource_templates,
            Kind::Prompt => &mut self.prompts,
        }
    }

    fn elements(&self) -> usize {
        self.tools.len() + self.resources.len() + self.resource_templates.len() + self.prompts.len()
    }

    /// The limits of the contract that serde does not check: the JSON pointer of the first
    /// field outside them.
    pub fn check(&self) -> Result<(), &'static str> {
        let longer = |text: Option<&str>, max: usize| text.is_some_and(|t| t.chars().count() > max);
        let info = self.server_info.as_ref();
        let message = self.error.as_ref().and_then(|e| e.message.as_deref());
        let checks = [
            (self.ok != self.protocol.is_some(), "/protocol"),
            (self.ok == self.error.is_some(), "/error"),
            (longer(message, 500), "/error/message"),
            (
                longer(self.instructions.as_deref(), MAX_INSTRUCTIONS),
                "/instructions",
            ),
            (
                longer(info.and_then(|i| i.name.as_deref()), MAX_INFO),
                "/server_info/name",
            ),
            (
                longer(info.and_then(|i| i.version.as_deref()), MAX_INFO),
                "/server_info/version",
            ),
            (self.elements() > MAX_ELEMENTS, ""),
        ];
        match checks.into_iter().find(|(wrong, _)| *wrong) {
            Some((_, pointer)) => Err(pointer),
            None => Ok(()),
        }
    }
}

fn explain(failure: Failure, credential: bool) -> OutcomeError {
    let (code, message) = match failure {
        Failure::Unreachable => (
            ErrorCode::Unreachable,
            "The server does not accept connections.".into(),
        ),
        Failure::Dns => (
            ErrorCode::DnsError,
            "The host name does not resolve.".into(),
        ),
        Failure::Tls => (ErrorCode::TlsError, "The TLS handshake failed.".into()),
        Failure::Timeout => (
            ErrorCode::Timeout,
            "The server did not answer in time.".into(),
        ),
        Failure::Unauthorized if credential => (
            ErrorCode::Unauthorized,
            "The server refused the credential.".into(),
        ),
        Failure::Unauthorized => (
            ErrorCode::Unauthorized,
            "The server asks for a credential.".into(),
        ),
        Failure::Egress(why) => (ErrorCode::EgressDenied, why),
        Failure::Status(404) => (
            ErrorCode::NotFound,
            "There is no MCP server at this address.".into(),
        ),
        Failure::Status(status) => (
            ErrorCode::UnexpectedResponse,
            format!("Unexpected response: HTTP status {status}."),
        ),
        Failure::TooLarge => (
            ErrorCode::UnexpectedResponse,
            "Unexpected response: larger than 8 MiB.".into(),
        ),
        Failure::Unexpected(what) => (
            ErrorCode::UnexpectedResponse,
            format!("Unexpected response: {what}."),
        ),
    };
    OutcomeError {
        code,
        message: Some(message),
    }
}

impl ReadRequest {
    /// Reads the catalog, within 30 seconds.
    pub async fn run(&self) -> Outcome {
        let mut reader = match self.reader().await {
            Ok(reader) => reader,
            Err(failure) => {
                return Outcome {
                    error: Some(explain(failure, self.credential.is_some())),
                    ..Outcome::default()
                };
            }
        };
        let read = tokio::time::timeout(TOTAL_TIMEOUT, reader.read()).await;
        if reader.session.is_some() {
            let headers = reader.legacy_headers();
            let close = reader.server.close(&headers);
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, close).await;
        }
        let mut outcome = match read.unwrap_or(Err(Failure::Timeout)) {
            Ok(()) => Outcome {
                ok: true,
                ..reader.outcome
            },
            Err(failure) => Outcome {
                error: Some(explain(failure, reader.server.has_credential())),
                ..Outcome::default()
            },
        };
        outcome.latency_ms = reader.latency_ms;
        outcome
    }

    async fn reader(&self) -> Result<Reader, Failure> {
        let allowlist: Vec<AllowEntry> = self.egress_allowlist.iter().map(Into::into).collect();
        let (host, addresses) = lgw_egress::resolve(&allowlist, &self.organization_id, &self.url)
            .await
            .map_err(|refusal| match refusal {
                Refusal::Unresolved(_) => Failure::Dns,
                Refusal::Denied(why) => Failure::Egress(why),
                Refusal::Invalid(_) => unexpected("the address is not a valid URL"),
            })?;
        // The checked addresses are the ones it connects to: no second resolution.
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .resolve_to_addrs(&host, &addresses)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(CALL_TIMEOUT)
            .build()
            .map_err(|_| unexpected("the HTTP client could not start"))?;
        let header = self.credential_header.as_deref();
        Ok(Reader {
            server: Upstream::new(client, &self.url, header, self.credential.as_deref())?,
            legacy: None,
            session: None,
            latency_ms: None,
            outcome: Outcome::default(),
            bytes: 0,
        })
    }
}

struct Reader {
    server: Upstream,
    /// The version agreed with a server of the older protocol.
    legacy: Option<Protocol>,
    session: Option<String>,
    /// Time of the first answer.
    latency_ms: Option<u64>,
    outcome: Outcome,
    /// Weight of the definitions kept.
    bytes: usize,
}

/// What `server/discover` says of the server.
#[derive(Debug, PartialEq)]
enum Found {
    New(Map<String, Value>),
    /// Of the older protocol, as far as one can tell: `initialize` decides.
    Older,
}

fn versions(list: Option<&Value>) -> Option<Vec<&str>> {
    let list = list?.as_array()?;
    Some(list.iter().filter_map(Value::as_str).collect())
}

/// A server that names its versions is believed; one that fails otherwise than as the new
/// protocol says is an older one.
fn found(reply: Result<Reply, Failure>) -> Result<Found, Failure> {
    let older = |versions: &[&str]| {
        let mut known = versions.iter().filter_map(|v| Protocol::parse(v));
        match known.any(Protocol::is_legacy) {
            true => Ok(Found::Older),
            false => Err(unexpected("no protocol version in common")),
        }
    };
    let result = match reply {
        Ok(reply) => reply.result,
        Err(Failure::Status(_) | Failure::Unexpected(_)) => return Ok(Found::Older),
        Err(failure) => return Err(failure),
    };
    match result {
        Ok(result) => match versions(result.get("supportedVersions")) {
            Some(v) if v.contains(&Protocol::V2026_07_28.as_str()) => Ok(Found::New(result)),
            Some(v) => older(&v),
            None => Ok(Found::Older),
        },
        Err(error) if error.code == UNSUPPORTED_VERSION => {
            let supported = error.data.as_ref().and_then(|d| d.get("supported"));
            older(&versions(supported).unwrap_or_default())
        }
        Err(error) if NEW_ERRORS.contains(&error.code) => Err(unexpected(&format!(
            "error {} to server/discover",
            error.code
        ))),
        Err(_) => Ok(Found::Older),
    }
}

fn cut(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

impl Reader {
    async fn read(&mut self) -> Result<(), Failure> {
        let started = Instant::now();
        let discover = own_request("server/discover", Map::new(), VERSION);
        let reply = self
            .server
            .request(&discover.headers, &discover.body, MAX_ANSWER, false)
            .await;
        if !matches!(&reply, Err(Failure::Timeout | Failure::Unreachable)) {
            self.latency_ms = Some(started.elapsed().as_millis() as u64);
        }
        let (hello, info) = match found(reply)? {
            Found::New(hello) => {
                self.outcome.protocol = Some(Protocol::V2026_07_28);
                let info = hello
                    .get("_meta")
                    .and_then(|m| m.get(format!("{META}serverInfo")));
                let info = info.cloned();
                (hello, info)
            }
            Found::Older => {
                let hello = self.initialize().await?;
                let info = hello.get("serverInfo").cloned();
                (hello, info)
            }
        };
        self.outcome.session = Some(self.session.is_some());
        let text = |name: &str| {
            let value = info.as_ref()?.get(name)?.as_str()?;
            Some(cut(value, MAX_INFO))
        };
        self.outcome.server_info = Some(ServerInfo {
            name: text("name"),
            version: text("version"),
        })
        .filter(|i| *i != ServerInfo::default());
        let instructions = hello.get("instructions").and_then(Value::as_str);
        self.outcome.instructions = instructions
            .filter(|i| !i.trim().is_empty())
            .map(|i| cut(i, MAX_INSTRUCTIONS));

        let offers = |name: &str| {
            hello
                .get("capabilities")
                .and_then(|c| c.get(name))
                .is_some()
        };
        let mut complete = true;
        for (capability, method, member, kind) in [
            ("tools", "tools/list", "tools", Kind::Tool),
            ("resources", "resources/list", "resources", Kind::Resource),
            (
                "resources",
                "resources/templates/list",
                "resourceTemplates",
                Kind::ResourceTemplate,
            ),
            ("prompts", "prompts/list", "prompts", Kind::Prompt),
        ] {
            if complete && offers(capability) {
                complete = self.list(method, member, kind).await?;
            }
        }
        self.outcome.truncated = Some(!complete);
        Ok(())
    }

    /// The handshake of the older protocol.
    async fn initialize(&mut self) -> Result<Map<String, Value>, Failure> {
        let reply = self
            .server
            .request(&[], &initialize(VERSION), MAX_ANSWER, true)
            .await?;
        self.session = reply.session;
        let hello = reply
            .result
            .map_err(|e| unexpected(&format!("error {} to initialize", e.code)))?;
        let version = hello.get("protocolVersion").and_then(Value::as_str);
        let version = version
            .and_then(Protocol::parse)
            .filter(|p| p.is_legacy())
            .ok_or_else(|| unexpected("a protocol version the gateway does not speak"))?;
        self.legacy = Some(version);
        self.outcome.protocol = Some(version);
        let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        self.server
            .post(&self.legacy_headers(), &ready, MAX_ANSWER)
            .await?;
        Ok(hello)
    }

    fn legacy_headers(&self) -> Vec<(String, String)> {
        let version = self
            .legacy
            .map(|v| ("mcp-protocol-version".to_string(), v.as_str().to_string()));
        let session = self.session.clone().map(|s| (SESSION.to_string(), s));
        version.into_iter().chain(session).collect()
    }

    /// Reads every page of a list; false when a limit stopped it.
    async fn list(&mut self, method: &str, member: &str, kind: Kind) -> Result<bool, Failure> {
        let mut cursor: Option<Value> = None;
        loop {
            let params: Map<String, Value> = cursor
                .iter()
                .map(|c| ("cursor".into(), c.clone()))
                .collect();
            let (headers, body) = match self.legacy {
                None => {
                    let own = own_request(method, params, VERSION);
                    (own.headers, own.body)
                }
                Some(_) => (
                    self.legacy_headers(),
                    json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}),
                ),
            };
            let legacy = self.legacy.is_some();
            let reply = self
                .server
                .request(&headers, &body, MAX_ANSWER, legacy)
                .await?;
            let page = match reply.result {
                Ok(page) => page,
                // Many servers with resources have no templates.
                Err(e) if e.code == METHOD_NOT_FOUND => return Ok(true),
                Err(e) => return Err(unexpected(&format!("error {} to {method}", e.code))),
            };
            let declared = page.get(member).and_then(Value::as_array);
            let declared = declared.ok_or_else(|| unexpected(&format!("no list in {method}")))?;
            for element in declared.iter().filter_map(Value::as_object) {
                let kept = keep(kind, element);
                self.bytes += Value::Object(kept.clone()).to_string().len();
                if self.outcome.elements() == MAX_ELEMENTS || self.bytes > MAX_BYTES {
                    return Ok(false);
                }
                self.outcome.list(kind).push(kept);
            }
            match page.get("nextCursor") {
                Some(Value::String(next)) if !next.is_empty() => cursor = Some(json!(next)),
                _ => return Ok(true),
            }
        }
    }
}
