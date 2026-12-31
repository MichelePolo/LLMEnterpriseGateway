//! What every inference endpoint shares, whatever the client's dialect: the usage record,
//! admission (model, key permissions, routing plan), provider spans and the stream meter.

use std::time::Instant;

use axum::http::{HeaderMap, HeaderValue};
use axum::response::Response;
use bytes::Bytes;
use lgw_canonical::{
    CanonicalError, CanonicalRequest, Dialect, EmbeddingRequest, ErrorCategory, StopReason,
    StreamEvent, Usage,
};
use lgw_config::{ApiKey, FallbackOn, LogicalModel};
use lgw_spi::{ResponseDecision, RouteRequest, StreamInterceptor};
use tracing::{Span, field};

use crate::capture::Capture;
use crate::guardrails::{self, ResponseRules, Verdict};
use crate::metering::{Attempt, Metering, Status, UsageRecord, estimated_usage};
use crate::receipt::{self, Receipt};
use crate::runtime::{Gate, Routed, Runtime, Target};
use crate::{AppState, DEPLOYMENT_HEADER};

pub fn category_name(c: ErrorCategory) -> String {
    wire_name(c)
}

/// Name of an enum value on the wire (`snake_case`).
pub(crate) fn wire_name<T: serde::Serialize>(v: T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

pub fn simple(
    category: ErrorCategory,
    message: impl Into<String>,
    field: Option<&str>,
) -> CanonicalError {
    CanonicalError {
        category,
        retryable: false,
        retry_after: None,
        message: message.into(),
        field: field.map(str::to_string),
        provider: None,
        code: None,
    }
}

pub fn invalid(message: &str) -> CanonicalError {
    simple(ErrorCategory::InvalidRequest, message, None)
}

pub fn no_snapshot() -> CanonicalError {
    CanonicalError {
        retryable: true,
        retry_after: Some(5),
        ..simple(
            ErrorCategory::ProviderOverloaded,
            "the node has no configuration snapshot yet",
            None,
        )
    }
}

/// The node has had no contact with the control plane for longer than the installation
/// allows (ADR-0031): it stops serving until the contact is back.
pub fn config_expired(limit: std::time::Duration) -> CanonicalError {
    CanonicalError {
        retryable: true,
        retry_after: Some(30),
        ..simple(
            ErrorCategory::ProviderOverloaded,
            format!(
                "the node has had no contact with the control plane for more than {} s \
                 (node_max_disconnected_seconds): it serves again when the contact is back",
                limit.as_secs()
            ),
            None,
        )
    }
}

/// Renders an error in the client's dialect.
pub type Render = fn(&str, &CanonicalError) -> Response;

/// One request on its way through the node.
pub struct Ctx<'a> {
    pub state: &'a AppState,
    pub request_id: String,
    pub started: Instant,
    pub dialect: Dialect,
    pub render: Render,
    /// The body as it arrived: the signed receipt carries its salted hash.
    pub body: Bytes,
}

impl Ctx<'_> {
    /// The receipt headers of the answer about to leave: the receipt and, when this node has
    /// a registered key, the signed one, which stays in the record for the usage event. None
    /// before the plan. Call it once per answer, after noting the last attempt.
    pub fn receipts(&self, record: &mut UsageRecord, count_tokens: bool) -> HeaderMap {
        let mut h = HeaderMap::new();
        if let Some(v) = receipt::header(record) {
            h.insert(receipt::HEADER, v);
        }
        if let Some(key) = self.state.receipt_keys.signing()
            && let Some((jws, salt)) = receipt::signed(record, &self.body, count_tokens, &key)
            && let (Ok(j), Ok(s)) = (HeaderValue::from_str(&jws), HeaderValue::from_str(&salt))
        {
            h.insert(receipt::SIGNED_HEADER, j);
            h.insert(receipt::SALT_HEADER, s);
            if let Some(r) = record.receipt.as_mut() {
                r.signed = Some(jws);
            }
        }
        h
    }

    /// Notes that `t` answered. Returns the gateway's headers of the response: the receipts,
    /// and the deployment when the organization discloses it.
    pub fn answered(&self, record: &mut UsageRecord, t: &Target, span: &Span) -> HeaderMap {
        record_success(record, t, span);
        let mut h = self.receipts(record, false);
        if record.receipt.as_ref().is_some_and(|r| r.disclose)
            && let Ok(v) = HeaderValue::from_str(&t.deployment.id)
        {
            h.insert(DEPLOYMENT_HEADER, v);
        }
        h
    }

    /// Refuses a request that has no usage record yet (no snapshot, key, body): it is
    /// counted in the metrics but not in the ledger, which needs a tenant.
    pub fn reject(&self, err: &CanonicalError) -> Response {
        crate::metrics::get().rejected(self.dialect, err);
        (self.render)(&self.request_id, err)
    }

    /// `t` answered, and the content rules keep its answer from the client: they get `err`,
    /// without a fallback. The provider did its work, so the usage and the cost already in
    /// the record count.
    pub fn withheld(
        &self,
        mut record: UsageRecord,
        t: &Target,
        span: &Span,
        err: &CanonicalError,
    ) -> Response {
        record_success(&mut record, t, span);
        self.fail(record, err)
    }

    /// Records the failure and renders it.
    pub fn fail(&self, mut record: UsageRecord, err: &CanonicalError) -> Response {
        tracing::info!(request_id = %self.request_id, category = %category_name(err.category), message = %err.message, "request failed");
        let mut resp = (self.render)(&self.request_id, err);
        resp.headers_mut().extend(self.receipts(&mut record, false));
        record.error_category = Some(category_name(err.category));
        record.http_status = Some(resp.status().as_u16());
        record.duration_ms = self.started.elapsed().as_millis() as u64;
        self.state.metering.record(&mut record);
        resp
    }
}

/// A usage record for a request that has not reached a provider yet.
pub fn new_record(
    runtime: &Runtime,
    key: &ApiKey,
    request: &CanonicalRequest,
    dialect: Dialect,
) -> UsageRecord {
    let mut record = blank_record(
        runtime,
        key,
        &request.id,
        &request.model,
        dialect,
        request.stream,
    );
    record.constraints = request.client.constraints.clone();
    record
}

/// The same for an embedding request, which never streams.
pub fn new_embedding_record(
    runtime: &Runtime,
    key: &ApiKey,
    request: &EmbeddingRequest,
) -> UsageRecord {
    let mut record = blank_record(
        runtime,
        key,
        &request.id,
        &request.model,
        Dialect::Embeddings,
        false,
    );
    record.constraints = request.client.constraints.clone();
    record
}

fn blank_record(
    runtime: &Runtime,
    key: &ApiKey,
    request_id: &str,
    model: &str,
    dialect: Dialect,
    stream: bool,
) -> UsageRecord {
    UsageRecord {
        request_id: request_id.to_string(),
        config_version: runtime.snapshot.version(),
        organization_id: key.organization_id.clone(),
        project_id: key.project_id.clone(),
        api_key_id: key.id.clone(),
        user_id: key.user_id.clone(),
        model: model.to_string(),
        deployment: None,
        dialect,
        stream,
        translated: false,
        usage: None,
        status: Status::Error,
        stop_reason: None,
        error_category: None,
        http_status: None,
        attempts: vec![],
        time_to_first_token_ms: None,
        duration_ms: 0,
        price: None,
        admission: None,
        capture: None,
        denied_by: vec![],
        logical_model: None,
        attempt_started: None,
        first_chunk: None,
        constraints: None,
        warnings: Default::default(),
        receipt: None,
        guardrails: Default::default(),
        response_rules: None,
        capability_test: None,
    }
}

/// What the access policies can read about a request (the Cedar `context`).
pub fn policy_context(request: &CanonicalRequest, dialect: Dialect) -> lgw_policy::RequestContext {
    let images = request.messages.iter().any(|m| {
        m.content
            .iter()
            .any(|b| matches!(b, lgw_canonical::ContentBlock::Image { .. }))
    });
    lgw_policy::RequestContext {
        dialect: wire_name(dialect),
        stream: request.stream,
        tools: request.tools.as_ref().is_some_and(|t| !t.is_empty()),
        images,
        max_output_tokens: request
            .generation
            .as_ref()
            .and_then(|g| g.max_output_tokens),
        extra_fields: lgw_dialect_chat::forwarded::requested(request)
            .into_iter()
            .map(str::to_string)
            .collect(),
        ..Default::default()
    }
    .at_unix(crate::unix_now_i64())
}

/// Model lookup, key permission, content rules, access policies and routing plan: the
/// targets to try, best first, and when to move on to the next one. A request that the
/// policies refuse leaves their ids in the record, and what the content rules found stays
/// there in any case. The policies see an embedding request as the `embeddings` dialect,
/// with no tools, images or output tokens.
pub async fn admit(
    ctx: &Ctx<'_>,
    runtime: &Runtime,
    key: &ApiKey,
    request: RouteRequest<'_>,
    record: &mut UsageRecord,
) -> Result<(Vec<Target>, Vec<FallbackOn>), CanonicalError> {
    let (model, routed) = route(ctx, runtime, key, request, record).await?;
    record.denied_by = routed.denied_by;
    match routed.error {
        Some(e) => Err(e),
        None => Ok((routed.targets, model.route.fallback_on.clone())),
    }
}

/// The logical model and the plan with how it came about: [`admit`] takes the targets, the
/// dry run shows the rest.
pub async fn route<'r>(
    ctx: &Ctx<'_>,
    runtime: &'r Runtime,
    key: &ApiKey,
    request: RouteRequest<'_>,
    record: &mut UsageRecord,
) -> Result<(&'r LogicalModel, Routed), CanonicalError> {
    let (model, mut gate) = resolve(runtime, key, request, record)?;
    match guardrails::check(ctx, runtime, key, request, record).await? {
        Verdict::Pass => {}
        Verdict::KeepLocal(none_left) => gate.keep_local = Some(none_left),
        Verdict::Blocked(e) => return Ok((model, Routed::refused(e))),
    }
    Ok((model, runtime.route(model, request, &gate)?))
}

/// The logical model the key may use, and what the access policies see of the request.
/// From here on every response carries a receipt (docs/spec/inference-api.md#ricevuta).
fn resolve<'r, 'k>(
    runtime: &'r Runtime,
    key: &'k ApiKey,
    request: RouteRequest<'_>,
    record: &mut UsageRecord,
) -> Result<(&'r LogicalModel, Gate<'k>), CanonicalError> {
    let (model_name, constraints, context) = match request {
        RouteRequest::Chat(r) => (
            &r.model,
            r.client.constraints.as_ref(),
            policy_context(r, record.dialect),
        ),
        RouteRequest::Embeddings(r) => (
            &r.model,
            r.client.constraints.as_ref(),
            lgw_policy::RequestContext {
                dialect: wire_name(Dialect::Embeddings),
                ..Default::default()
            }
            .at_unix(crate::unix_now_i64()),
        ),
    };
    let model = runtime
        .snapshot
        .model(&key.organization_id, model_name)
        .filter(|m| m.visible_to(&key.project_id))
        .ok_or_else(|| {
            simple(
                ErrorCategory::NotFound,
                format!("Il modello {model_name} non esiste"),
                Some("model"),
            )
        })?;
    record.logical_model = Some(model.name.clone());
    if !key.allows(&model.name) {
        return Err(simple(
            ErrorCategory::Permission,
            format!("La chiave non può usare il modello {}", model.name),
            Some("model"),
        ));
    }
    let gate = Gate {
        who: lgw_policy::Principal {
            organization_id: &key.organization_id,
            project_id: &key.project_id,
            api_key_id: &key.id,
        },
        context,
        keep_local: None,
    };
    record.receipt = Some(Receipt {
        mode: constraints.map(|c| c.mode).unwrap_or_default(),
        disclose: runtime.snapshot.discloses_deployment(&key.organization_id),
        issuer: runtime.snapshot.chat().map(|c| c.issuer.clone()),
        ..Receipt::default()
    });
    Ok((model, gate))
}

/// Budgets and rate limits of the key's chain: refuses the request with 429 when a level
/// has no room left, otherwise ties the admission to the record and starts the payload
/// capture if the key's logging policy records this request.
pub async fn limit(
    state: &AppState,
    runtime: &Runtime,
    key: &ApiKey,
    record: &mut UsageRecord,
    body: &Bytes,
) -> Result<(), CanonicalError> {
    let admission = state
        .limiter
        .admit(&runtime.snapshot, key, crate::unix_now_i64())
        .await;
    // An admission refusal comes before the plan for the client: no receipt.
    record.admission = Some(admission.inspect_err(|_| record.receipt = None)?);
    record.capture = Capture::decide(key.logging.as_ref(), body);
    Ok(())
}

/// Starts the clock of an attempt on `t`, and notes for the receipt whether it translates
/// and what it loses; call it right before the call.
///
/// The warnings born on the request come from the adapter's translation, computed once
/// more without the call: the response brings them only at the end of a stream, after the
/// headers. In `strict` and `native` the plan already checked that there are none.
pub fn begin_attempt(record: &mut UsageRecord, t: &Target, request: RouteRequest<'_>) {
    record.attempt_started = Some(Instant::now());
    record.first_chunk = None;
    let dialect = record.dialect;
    let Some(r) = record.receipt.as_mut() else {
        return;
    };
    r.translated = !t.speaks(dialect);
    r.warnings = if r.mode.lossless() {
        Default::default()
    } else {
        t.request_warnings(request).iter().flatten().collect()
    };
}

// Read the actual attempt span, not the current task (a stream can outlive it).
fn sampled_trace_id(span: &Span) -> Option<String> {
    use opentelemetry::trace::TraceContextExt;
    use tracing_opentelemetry::OpenTelemetrySpanExt;

    let context = span.context();
    let active = context.span();
    let sc = active.span_context();
    (sc.is_valid() && sc.is_sampled()).then(|| sc.trace_id().to_string())
}

fn attempt(
    record: &UsageRecord,
    t: &Target,
    span: &Span,
    error_category: Option<String>,
) -> Attempt {
    Attempt {
        trace_id: sampled_trace_id(span),
        deployment_id: t.deployment.id.clone(),
        provider: crate::metrics::provider_name(t.provider_family),
        upstream_model: t.deployment.upstream_model.clone(),
        // A failed attempt ends here; the one that answers ends with the request.
        duration: if error_category.is_some() {
            record.attempt_started.map(|s| s.elapsed())
        } else {
            None
        },
        error_category,
        local: t.local,
    }
}

/// Notes a successful attempt and the deployment that answered.
pub fn record_success(record: &mut UsageRecord, t: &Target, span: &Span) {
    record.attempts.push(attempt(record, t, span, None));
    record.deployment = Some((
        t.deployment.id.clone(),
        t.provider_family.as_str().into(),
        t.deployment.upstream_model.clone(),
    ));
    record.price = t.price.clone();
}

/// Notes a failed attempt.
pub fn record_failure(record: &mut UsageRecord, t: &Target, span: &Span, err: &CanonicalError) {
    let a = attempt(record, t, span, Some(category_name(err.category)));
    record.attempts.push(a);
}

/// Span of one call to a provider, named and tagged after the OpenTelemetry GenAI
/// conventions.
pub fn provider_span(t: &Target, req: &CanonicalRequest) -> Span {
    let g = req.generation.as_ref();
    tracing::info_span!(
        "chat",
        otel.name = %format!("chat {}", t.deployment.upstream_model),
        otel.kind = "client",
        otel.status_code = field::Empty,
        gen_ai.operation.name = "chat",
        gen_ai.provider.name = crate::metrics::provider_name(t.provider_family),
        gen_ai.request.model = %t.deployment.upstream_model,
        gen_ai.request.max_tokens = g.and_then(|g| g.max_output_tokens),
        gen_ai.request.temperature = g.and_then(|g| g.temperature),
        gen_ai.response.id = field::Empty,
        gen_ai.response.model = field::Empty,
        gen_ai.response.finish_reasons = field::Empty,
        gen_ai.usage.input_tokens = field::Empty,
        gen_ai.usage.output_tokens = field::Empty,
        error.type = field::Empty,
        lgw.request.id = %req.id,
        lgw.deployment.id = %t.deployment.id,
        lgw.model = %req.model,
        lgw.faithful = field::Empty,
        lgw.attempt.local = t.local,
    )
}

/// Span of one embedding call to a provider (GenAI operation `embeddings`).
pub fn embedding_span(t: &Target, req: &EmbeddingRequest) -> Span {
    tracing::info_span!(
        "embeddings",
        otel.name = %format!("embeddings {}", t.deployment.upstream_model),
        otel.kind = "client",
        otel.status_code = field::Empty,
        gen_ai.operation.name = "embeddings",
        gen_ai.provider.name = crate::metrics::provider_name(t.provider_family),
        gen_ai.request.model = %t.deployment.upstream_model,
        gen_ai.embeddings.dimension.count = req.dimensions,
        gen_ai.response.model = field::Empty,
        gen_ai.usage.input_tokens = field::Empty,
        error.type = field::Empty,
        lgw.request.id = %req.id,
        lgw.deployment.id = %t.deployment.id,
        lgw.model = %req.model,
        lgw.attempt.local = t.local,
    )
}

pub fn span_success(span: &Span, upstream_model: &str, usage: &Usage, stop: Option<StopReason>) {
    span.record("gen_ai.response.model", upstream_model);
    span.record(
        "gen_ai.usage.input_tokens",
        usage.input_tokens
            + usage.cache_read_tokens.unwrap_or(0)
            + usage.cache_write_tokens.unwrap_or(0),
    );
    span.record("gen_ai.usage.output_tokens", usage.output_tokens);
    if let Some(s) = stop {
        span.record(
            "gen_ai.response.finish_reasons",
            lgw_dialect_chat::finish_reason(s),
        );
    }
}

pub fn span_error(span: &Span, err: &CanonicalError) {
    span.record("otel.status_code", "ERROR");
    span.record("error.type", category_name(err.category).as_str());
}

/// Follows a stream towards the client and records its usage event exactly once: at the
/// end of the response, on an error, or (if it is dropped first because the client went
/// away) as `client_aborted` with estimated numbers.
pub struct StreamMeter {
    record: Option<UsageRecord>,
    metering: Metering,
    span: Span,
    upstream_model: String,
    started: Instant,
    input_chars: usize,
    output_chars: usize,
    /// The content rules that look at this stream.
    watch: Option<Box<dyn StreamInterceptor>>,
}

impl StreamMeter {
    pub fn new(
        record: UsageRecord,
        metering: Metering,
        span: Span,
        upstream_model: String,
        started: Instant,
        input_chars: usize,
    ) -> Self {
        Self {
            watch: record.response_rules.as_ref().and_then(ResponseRules::open),
            record: Some(record),
            metering,
            span,
            upstream_model,
            started,
            input_chars,
            output_chars: 0,
        }
    }

    /// True until the usage event has been recorded.
    pub fn is_open(&self) -> bool {
        self.record.is_some()
    }

    /// True when content rules look at this stream: nothing may go to the client before
    /// [`Self::check`] has seen it.
    pub fn is_watched(&self) -> bool {
        self.watch.is_some()
    }

    /// Runs the content rules on an event before it goes to the client. With an error, the
    /// event stays here, the client gets the error in its place and the stream ends.
    pub fn check(&mut self, ev: &StreamEvent) -> Option<CanonicalError> {
        match self.watch.as_mut()?.on_event(ev) {
            ResponseDecision::Continue => None,
            ResponseDecision::Abort(e) => {
                // The provider wrote it all the same.
                self.output_chars += written(ev);
                Some(e)
            }
        }
    }

    fn finish(&mut self, status: Status, usage: Usage, error: Option<&CanonicalError>) {
        let Some(mut record) = self.record.take() else {
            return;
        };
        if let Some(w) = &self.watch {
            record.guardrails.matches.extend(w.findings().matches);
        }
        match error {
            Some(e) => {
                span_error(&self.span, e);
                record.error_category = Some(category_name(e.category));
            }
            None => span_success(&self.span, &self.upstream_model, &usage, record.stop_reason),
        }
        record.status = status;
        record.usage = Some(usage);
        record.http_status = Some(200);
        record.duration_ms = self.started.elapsed().as_millis() as u64;
        self.metering.record(&mut record);
    }

    /// The client receives `logprobs` in this stream: the capture must not keep them.
    pub fn omit_logprobs(&mut self) {
        if let Some(c) = self.record.as_mut().and_then(|r| r.capture.as_mut()) {
            c.omit_logprobs();
        }
    }

    /// Bytes sent to the client, for the payload capture. Call it before [`Self::observe`]
    /// with the event that produced them, so the last bytes are kept too.
    pub fn capture(&mut self, bytes: &[u8]) {
        if let Some(c) = self.record.as_mut().and_then(|r| r.capture.as_mut()) {
            c.push_response(bytes);
        }
    }

    pub fn observe(&mut self, ev: &StreamEvent) {
        let Some(record) = self.record.as_mut() else {
            return;
        };
        let elapsed = self.started.elapsed().as_millis() as u64;
        match ev {
            StreamEvent::TextDelta { .. }
            | StreamEvent::ReasoningDelta { .. }
            | StreamEvent::ToolInputDelta { .. } => {
                self.output_chars += written(ev);
                record.time_to_first_token_ms.get_or_insert(elapsed);
                record.first_chunk.get_or_insert_with(Instant::now);
            }
            StreamEvent::ChoiceEnd { stop_reason, .. } => {
                record.stop_reason.get_or_insert(*stop_reason);
            }
            StreamEvent::ResponseEnd { usage, warnings } => {
                if let Some(w) = warnings {
                    tracing::info!(request_id = %record.request_id, warnings = ?w, "translation warnings");
                    record.warnings.extend(w);
                }
                let usage = usage.clone();
                self.finish(Status::Success, usage, None);
            }
            StreamEvent::Error { error } => {
                let usage = estimated_usage(self.input_chars, self.output_chars);
                let error = error.clone();
                self.finish(Status::Error, usage, Some(&error));
            }
            _ => {}
        }
    }
}

/// Characters of the output an event carries, for the estimate of a stream cut short.
fn written(ev: &StreamEvent) -> usize {
    match ev {
        StreamEvent::TextDelta { text, .. } | StreamEvent::ReasoningDelta { text, .. } => {
            text.len()
        }
        StreamEvent::ToolInputDelta { raw, .. } => raw.len(),
        _ => 0,
    }
}

impl Drop for StreamMeter {
    fn drop(&mut self) {
        if self.record.is_some() {
            let usage = estimated_usage(self.input_chars, self.output_chars);
            self.finish(Status::ClientAborted, usage, None);
        }
    }
}

#[cfg(test)]
mod trace_tests {
    use opentelemetry::trace::TracerProvider as _;
    use opentelemetry_sdk::trace::{InMemorySpanExporter, Sampler, SdkTracerProvider};
    use tracing_subscriber::layer::SubscriberExt;

    #[test]
    fn attempt_ids_match_exported_spans() {
        assert_eq!(super::sampled_trace_id(&tracing::Span::none()), None);
        let exporter = InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_sampler(Sampler::AlwaysOn)
            .with_simple_exporter(exporter.clone())
            .build();
        let layer = tracing_opentelemetry::layer().with_tracer(provider.tracer("test"));
        let ids =
            tracing::subscriber::with_default(tracing_subscriber::registry().with(layer), || {
                [
                    super::sampled_trace_id(&tracing::info_span!("first")),
                    super::sampled_trace_id(&tracing::info_span!("fallback")),
                ]
            });
        let spans = exporter.get_finished_spans().unwrap();
        assert_eq!(spans.len(), 2);
        assert_ne!(ids[0], ids[1]);
        for span in spans {
            let index = usize::from(span.name == "fallback");
            assert_eq!(ids[index], Some(span.span_context.trace_id().to_string()));
        }
    }
}
