//! Which generation of the protocol a server speaks, and the handshake of the older one.

use std::time::Duration;

use lgw_mcp::{Protocol, initialize, own_request};
use serde_json::{Map, Value, json};

use crate::VERSION;
use crate::transport::{Failure, Reply, SESSION, Upstream, unexpected};

const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) const UNSUPPORTED_VERSION: i64 = -32022;
/// The other errors that only a server of the new protocol gives.
pub(crate) const NEW_ERRORS: [i64; 2] = [-32020, -32021];

/// What `server/discover` says of the server.
#[derive(Debug, PartialEq)]
pub(crate) enum Found {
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
pub(crate) fn found(reply: Result<Reply, Failure>) -> Result<Found, Failure> {
    let older = |versions: &[&str]| {
        let mut known = versions.iter().filter_map(|v| Protocol::parse(v));
        match known.any(Protocol::is_legacy) {
            true => Ok(Found::Older),
            false => Err(unexpected("no protocol version in common")),
        }
    };
    let result = match reply {
        Ok(reply) => reply.result,
        Err(Failure::Status(_) | Failure::Broken | Failure::Unexpected(_)) => {
            return Ok(Found::Older);
        }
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

/// Asks the server which protocol it speaks. The reply is for [`found`].
pub(crate) async fn discover(server: &Upstream, max: usize) -> Result<Reply, Failure> {
    let own = own_request("server/discover", Map::new(), VERSION);
    server.request(&own.headers, &own.body, max, false).await
}

/// What the handshake with a server of the older protocol agreed.
#[derive(Debug, Clone, Default)]
pub(crate) struct Legacy {
    pub version: Option<Protocol>,
    pub session: Option<String>,
}

impl Legacy {
    /// The handshake. The session is known as soon as the server assigns it, so that it can
    /// be closed even when the rest fails.
    pub async fn open(
        &mut self,
        server: &Upstream,
        max: usize,
    ) -> Result<Map<String, Value>, Failure> {
        let reply = server.request(&[], &initialize(VERSION), max, true).await?;
        self.session = reply.session;
        let hello = reply
            .result
            .map_err(|e| unexpected(&format!("error {} to initialize", e.code)))?;
        let version = hello.get("protocolVersion").and_then(Value::as_str);
        let version = version
            .and_then(Protocol::parse)
            .filter(|p| p.is_legacy())
            .ok_or_else(|| unexpected("a protocol version the gateway does not speak"))?;
        self.version = Some(version);
        let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        server.post(&self.headers(), &ready, max).await?;
        Ok(hello)
    }

    /// The headers of every message after the handshake.
    pub fn headers(&self) -> Vec<(String, String)> {
        let version = self
            .version
            .map(|v| ("mcp-protocol-version".to_string(), v.as_str().to_string()));
        let session = self.session.clone().map(|s| (SESSION.to_string(), s));
        version.into_iter().chain(session).collect()
    }

    /// Closes the session, if there is one.
    pub async fn close(&self, server: &Upstream) {
        if self.session.is_some() {
            let headers = self.headers();
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, server.close(&headers)).await;
        }
    }
}
