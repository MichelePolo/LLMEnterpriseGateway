//! The content rules on a request, before its plan (ADR-0063, docs/spec/guardrails.md).
//!
//! Every endpoint and the dry run come here through [`crate::pipeline::route`], once the
//! logical model is known and before any destination is. The rules read the body as it
//! arrived, which is what faithful mode sends.

use std::sync::LazyLock;

use bytes::Bytes;
use lgw_canonical::{CanonicalError, CanonicalRequest, Dialect, EmbeddingRequest, ErrorCategory};
use lgw_config::ApiKey;
use lgw_spi::{
    Filter, FilterRequest, FindingAction, FindingSide, Findings, RequestContext, RequestDecision,
    RouteRequest,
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
    if !rules.looks_at(FindingSide::Request) {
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
    let dialect = record.dialect;
    let (decision, findings) = if ctx.body.len() <= INLINE_BYTES {
        run(&rules, &who, request, dialect, &ctx.body).await?
    } else {
        let internal = |_| simple(ErrorCategory::Internal, "the guardrails did not run", None);
        let permit = LARGE.acquire().await.map_err(|_| internal(()))?;
        let (request, body) = (Owned::from(request), ctx.body.clone());
        let handle = Handle::current();
        // The permit goes with the work, which goes on if the client leaves.
        let work = move || {
            let _permit = permit;
            handle.block_on(run(&rules, &who, request.as_route(), dialect, &body))
        };
        tokio::task::spawn_blocking(work)
            .await
            .map_err(|_| internal(()))??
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
