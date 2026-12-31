//! The content rules (ADR-0063, docs/spec/guardrails.md).
//!
//! On a request, before its plan: every endpoint and the dry run come here through
//! [`crate::pipeline::route`], once the logical model is known and before any destination
//! is. The rules read the body as it arrived, which is what faithful mode sends.
//!
//! On a response, before the client has it: [`check`] leaves in the record the rules that
//! look at responses; a complete one goes through [`check_response`], a stream through the
//! interceptor its [`crate::pipeline::StreamMeter`] opens.
//!
//! On a call to an MCP server, [`check_mcp`]: its parameters before it leaves, its result
//! before the client has it.

use std::sync::LazyLock;

use bytes::Bytes;
use lgw_canonical::{
    CanonicalError, CanonicalRequest, CanonicalResponse, Dialect, EmbeddingRequest, ErrorCategory,
    Usage,
};
use lgw_config::ApiKey;
use lgw_guardrails::Guardrails;
use lgw_spi::{
    Filter, FilterRequest, FindingAction, FindingSide, Findings, RequestContext, RequestDecision,
    ResponseDecision, RouteRequest, StreamInterceptor,
};
use tokio::runtime::Handle;
use tokio::sync::Semaphore;

use crate::metering::UsageRecord;
use crate::pipeline::{Ctx, invalid, simple};
use crate::runtime::Runtime;

/// A body up to this size is read on the thread that serves the request; a larger one, for
/// which the patterns take milliseconds, on a thread of its own.
const INLINE_BYTES: usize = 64 * 1024;

/// Large bodies read at the same time: half of the cores. The rules come before the rate
/// limits, so without a bound a few clients could take every core from the others.
static LARGE: LazyLock<Semaphore> = LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    Semaphore::new((cores / 2).max(1))
});

/// The rules in force for a request that look at its response, and who asked.
#[derive(Debug, Clone)]
pub struct ResponseRules {
    rules: Guardrails,
    who: RequestContext,
}

impl ResponseRules {
    /// What looks at one stream.
    pub fn open(&self) -> Option<Box<dyn StreamInterceptor>> {
        self.rules.open_stream(&self.who)
    }
}

/// Runs `work` on this thread when `bytes`, what it reads, are few; otherwise on another.
async fn read<T: Send + 'static>(
    bytes: usize,
    work: impl Future<Output = T> + Send + 'static,
) -> Result<T, CanonicalError> {
    if bytes <= INLINE_BYTES {
        return Ok(work.await);
    }
    let failed = || simple(ErrorCategory::Internal, "the guardrails did not run", None);
    let permit = LARGE.acquire().await.map_err(|_| failed())?;
    let handle = Handle::current();
    // The permit goes with the work, which goes on if the client leaves.
    let work = move || {
        let _permit = permit;
        handle.block_on(work)
    };
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| failed())
}

/// The size of a response an adapter has read, from what the provider counted.
pub fn approximate_size(usage: &Usage) -> usize {
    usage.output_tokens.saturating_mul(4) as usize
}

/// Runs the rules on a complete response of about `bytes` bytes and gives it back. `Err`:
/// the client must not have it. What they found goes in the record.
pub async fn check_response(
    record: &mut UsageRecord,
    response: CanonicalResponse,
    bytes: usize,
) -> Result<CanonicalResponse, CanonicalError> {
    let Some(ResponseRules { rules, who }) = record.response_rules.clone() else {
        return Ok(response);
    };
    let work = async move {
        let (decision, findings) = rules.on_response(&who, &response).await;
        (decision, findings, response)
    };
    let (decision, findings, response) = read(bytes, work).await?;
    record.guardrails.matches.extend(findings.matches);
    match decision {
        ResponseDecision::Continue => Ok(response),
        ResponseDecision::Abort(e) => Err(e),
    }
}

/// Runs `check` on what goes to an MCP server or comes back, about `bytes` bytes, and gives
/// it back with what was found. Without a rule on the text of that side nobody reads it.
/// `Err`: the check could not be made, and the call must not go on.
pub async fn check_mcp<T: Send + 'static>(
    rules: &Guardrails,
    side: FindingSide,
    bytes: usize,
    value: T,
    check: fn(&Guardrails, &T) -> Findings,
) -> Result<(T, Findings), CanonicalError> {
    if !rules.reads_text(side) {
        return Ok((value, Findings::default()));
    }
    let rules = rules.clone();
    let work = async move {
        let findings = check(&rules, &value);
        (value, findings)
    };
    read(bytes, work).await
}

/// What the rules want for a request.
pub enum Verdict {
    Pass,
    /// Only destinations on premises; the error is for a plan that has none.
    KeepLocal(CanonicalError),
    Blocked(CanonicalError),
}

/// Runs the rules in force for the key and leaves what they found in the record. `Err` is
/// for a check that could not be made: the request must not go on.
pub async fn check(
    ctx: &Ctx<'_>,
    runtime: &Runtime,
    key: &ApiKey,
    request: RouteRequest<'_>,
    record: &mut UsageRecord,
) -> Result<Verdict, CanonicalError> {
    let rules = runtime
        .snapshot
        .guardrails(&key.organization_id, &key.project_id, Some(&key.id));
    let on_request = rules.looks_at(FindingSide::Request);
    let on_response = rules.looks_at(FindingSide::Response);
    if !on_request && !on_response {
        return Ok(Verdict::Pass);
    }
    let who = RequestContext {
        request_id: ctx.request_id.clone(),
        tenant: lgw_canonical::Tenant {
            organization_id: key.organization_id.clone(),
            project_id: key.project_id.clone(),
        },
        api_key_id: key.id.clone(),
    };
    if on_response {
        let (rules, who) = (rules.clone(), who.clone());
        record.response_rules = Some(ResponseRules { rules, who });
    }
    if !on_request {
        return Ok(Verdict::Pass);
    }
    let dialect = record.dialect;
    let (decision, findings) = if ctx.body.len() <= INLINE_BYTES {
        run(&rules, &who, request, dialect, &ctx.body).await?
    } else {
        let (request, body) = (Owned::from(request), ctx.body.clone());
        let work = async move { run(&rules, &who, request.as_route(), dialect, &body).await };
        read(ctx.body.len(), work).await??
    };
    record.guardrails = findings;
    match decision {
        RequestDecision::Continue => Ok(Verdict::Pass),
        RequestDecision::Reject(e) => Ok(Verdict::Blocked(e)),
        RequestDecision::KeepLocal => {
            let mut found = record.guardrails.matches.iter();
            let error = found
                .find(|f| f.action == FindingAction::Local)
                .map(lgw_guardrails::no_local_destination);
            Ok(Verdict::KeepLocal(error.unwrap_or_else(|| {
                simple(ErrorCategory::ContentFilter, "no local destination", None)
            })))
        }
        // No filter of this node answers in place of a provider.
        RequestDecision::Respond(_) => Err(simple(
            ErrorCategory::Internal,
            "a filter answered the request: not supported",
            None,
        )),
    }
}

async fn run(
    filter: &dyn Filter,
    who: &RequestContext,
    request: RouteRequest<'_>,
    dialect: Dialect,
    body: &Bytes,
) -> Result<(RequestDecision, Findings), CanonicalError> {
    let body = serde_json::from_slice(body).map_err(|_| invalid("the body is not valid JSON"))?;
    let request = FilterRequest {
        request,
        dialect,
        body: &body,
    };
    Ok(filter.on_request(who, request).await)
}

/// A request for another thread.
enum Owned {
    Chat(Box<CanonicalRequest>),
    Embeddings(Box<EmbeddingRequest>),
}

impl From<RouteRequest<'_>> for Owned {
    fn from(r: RouteRequest<'_>) -> Self {
        match r {
            RouteRequest::Chat(r) => Self::Chat(Box::new(r.clone())),
            RouteRequest::Embeddings(r) => Self::Embeddings(Box::new(r.clone())),
        }
    }
}

impl Owned {
    fn as_route(&self) -> RouteRequest<'_> {
        match self {
            Self::Chat(r) => RouteRequest::Chat(r),
            Self::Embeddings(r) => RouteRequest::Embeddings(r),
        }
    }
}
