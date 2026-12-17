"""Verifies Bifrost direct keys (ADR-0032) without real keys: a throwaway Bifrost of the dev
compose version, configured from a file only, in front of a fake upstream that records the
credential it receives.

Usage: python3 spec/tools/probe_bifrost_direct_keys.py   (needs Docker, Linux host network)

Bifrost holds stored keys `stored-<family>`; requests carry direct keys `direct-<family>`
with `x-bf-direct-key: true`. Fails if a route does not use the direct key, if an `x-bf-*`
header reaches the upstream, or if `x-bifrost-routing-info-key` on the inference routes
stops telling the truth (`header-provided` exactly when the direct key arrived): the adapter
relies on it, streams included (the header comes before the first event). The model listing
does not send that header (v2.9.1): the probe checks it stays that way, so a change shows up.

Model listings (rule 10): with a direct key Bifrost's own `/v1/models?provider=` reaches the
provider with that key but answers an empty list, while the passthroughs give the provider's
native list, query string included, and do say `header-provided`. The probe checks both, so a
fix in Bifrost shows up too.
"""
import json, pathlib, re, socket, subprocess, sys, tempfile, threading, time, urllib.error, urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ROOT = pathlib.Path(__file__).resolve().parents[2]
FAMILIES = ("openai", "anthropic", "xai", "gemini")
SEEN = []


class Upstream(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def _reply(self, body, status=200):
        raw = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def _stream(self, events):
        raw = "".join((f"event: {e}\n" if e else "") + f"data: {json.dumps(d) if not isinstance(d, str) else d}\n\n"
                      for e, d in events).encode()
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("content-length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def _any(self):
        h = {k.lower(): v for k, v in self.headers.items()}
        body = {}
        if int(h.get("content-length", 0) or 0):
            body = json.loads(self.rfile.read(int(h["content-length"])) or b"{}")
        cred = next((f"{n}: {h[n]}" for n in ("authorization", "x-api-key", "x-goog-api-key") if h.get(n)), "none")
        SEEN.append({"path": self.path, "cred": cred, "x_bf": [k for k in h if k.startswith("x-bf")]})
        p, now = self.path.split("?")[0], int(time.time())
        if body.get("stream") or ":streamGenerateContent" in p:
            return self._stream(stream_events(p, now))
        if p.endswith("/chat/completions"):
            return self._reply({"id": "c", "object": "chat.completion", "created": now, "model": "m",
                                "choices": [{"index": 0, "message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}],
                                "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}})
        if p.endswith("/responses"):
            return self._reply({"id": "resp_1", "object": "response", "created_at": now, "status": "completed", "model": "m",
                                "output": [{"type": "message", "id": "m1", "role": "assistant", "status": "completed",
                                            "content": [{"type": "output_text", "text": "ok", "annotations": []}]}],
                                "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}})
        if p.endswith("/embeddings"):
            return self._reply({"object": "list", "model": "m", "data": [{"object": "embedding", "index": 0, "embedding": [0.1]}],
                                "usage": {"prompt_tokens": 1, "total_tokens": 1}})
        if p.endswith("/messages"):
            return self._reply({"id": "msg_1", "type": "message", "role": "assistant", "model": "m",
                                "content": [{"type": "text", "text": "ok"}], "stop_reason": "end_turn",
                                "stop_sequence": None, "usage": {"input_tokens": 1, "output_tokens": 1}})
        if ":generateContent" in p:
            return self._reply({"candidates": [{"content": {"role": "model", "parts": [{"text": "ok"}]}, "finishReason": "STOP", "index": 0}],
                                "usageMetadata": {"promptTokenCount": 1, "candidatesTokenCount": 1, "totalTokenCount": 2}})
        if p.endswith("/models"):
            if "anthropic-version" in h:
                return self._reply({"data": [{"id": "claude-x", "type": "model", "display_name": "x",
                                              "created_at": "2026-01-01T00:00:00Z", "max_input_tokens": 1000000,
                                              "max_tokens": 128000}], "has_more": False})
            if "x-goog-api-key" in h:
                return self._reply({"models": [{"name": "models/gemini-x", "inputTokenLimit": 1048576,
                                                "outputTokenLimit": 65536, "supportedGenerationMethods": ["generateContent"]}]})
            return self._reply({"object": "list", "data": [{"id": "model-x", "object": "model", "created": now, "owned_by": "x"}]})
        return self._reply({"error": {"message": f"unknown path {p}"}}, 404)

    do_GET = do_POST = _any


def stream_events(p, now):
    """A minimal stream in the provider's format, for the route Bifrost called."""
    if p.endswith("/chat/completions"):
        chunk = lambda delta, finish: {"id": "c", "object": "chat.completion.chunk", "created": now, "model": "m",
                                       "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}
        return [(None, chunk({"role": "assistant", "content": "ok"}, None)), (None, chunk({}, "stop")), (None, "[DONE]")]
    if p.endswith("/responses"):
        resp = {"id": "resp_1", "object": "response", "created_at": now, "status": "completed", "model": "m", "output": [],
                "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}}
        return [("response.created", {"type": "response.created", "sequence_number": 0, "response": {**resp, "status": "in_progress"}}),
                ("response.completed", {"type": "response.completed", "sequence_number": 1, "response": resp})]
    if p.endswith("/messages"):
        return [("message_start", {"type": "message_start", "message": {"id": "msg_1", "type": "message", "role": "assistant", "model": "m",
                                   "content": [], "stop_reason": None, "stop_sequence": None, "usage": {"input_tokens": 1, "output_tokens": 0}}}),
                ("content_block_start", {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
                ("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "ok"}}),
                ("content_block_stop", {"type": "content_block_stop", "index": 0}),
                ("message_delta", {"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": None}, "usage": {"output_tokens": 1}}),
                ("message_stop", {"type": "message_stop"})]
    return [(None, {"candidates": [{"content": {"role": "model", "parts": [{"text": "ok"}]}, "finishReason": "STOP", "index": 0}],
                    "usageMetadata": {"promptTokenCount": 1, "candidatesTokenCount": 1, "totalTokenCount": 2}})]


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def bifrost_image():
    m = re.search(r"image:\s*(maximhq/bifrost:\S+)", (ROOT / "deploy/dev/compose.yaml").read_text())
    return m.group(1)


DK = {"x-bf-direct-key": "true"}
MSG = [{"role": "user", "content": "hi"}]
# name, method, path, body, headers, family of the expected direct key
INFERENCE = [
    ("openai passthrough chat", "POST", "/openai_passthrough/v1/chat/completions", {"model": "gpt-x", "messages": MSG}, {"authorization": "Bearer direct-openai"}, "openai"),
    ("openai passthrough responses", "POST", "/openai_passthrough/v1/responses", {"model": "gpt-x", "input": "hi"}, {"authorization": "Bearer direct-openai"}, "openai"),
    ("openai passthrough embeddings", "POST", "/openai_passthrough/v1/embeddings", {"model": "emb-x", "input": "hi"}, {"authorization": "Bearer direct-openai"}, "openai"),
    ("anthropic passthrough messages", "POST", "/anthropic_passthrough/v1/messages", {"model": "claude-x", "max_tokens": 10, "messages": MSG}, {"x-api-key": "direct-anthropic", "anthropic-version": "2023-06-01"}, "anthropic"),
    ("unified openai", "POST", "/v1/chat/completions", {"model": "openai/gpt-x", "messages": MSG}, {"authorization": "Bearer direct-openai"}, "openai"),
    ("unified xai", "POST", "/v1/chat/completions", {"model": "xai/grok-x", "messages": MSG}, {"authorization": "Bearer direct-xai"}, "xai"),
    ("unified gemini", "POST", "/v1/chat/completions", {"model": "gemini/gemini-x", "messages": MSG}, {"x-goog-api-key": "direct-gemini"}, "gemini"),
]
ROUTES = INFERENCE + [
    (f"{name} stream", method, path, {**body, "stream": True}, headers, fam)
    for name, method, path, body, headers, fam in INFERENCE if "embeddings" not in path
] + [
    (f"models {f}", "GET", f"/v1/models?provider={f}", None,
     {"anthropic": {"x-api-key": "direct-anthropic"}, "gemini": {"x-goog-api-key": "direct-gemini"}}.get(f, {"authorization": f"Bearer direct-{f}"}), f)
    for f in FAMILIES
] + [
    ("models passthrough anthropic", "GET", "/anthropic_passthrough/v1/models?limit=1000", None,
     {"x-api-key": "direct-anthropic", "anthropic-version": "2023-06-01"}, "anthropic"),
    ("models passthrough openai", "GET", "/openai_passthrough/v1/models", None, {"authorization": "Bearer direct-openai"}, "openai"),
    ("models passthrough gemini", "GET", "/genai_passthrough/v1beta/models?pageSize=1000", None, {"x-goog-api-key": "direct-gemini"}, "gemini"),
]


def listed(raw):
    """The model names in a listing, Bifrost's or a provider's native one."""
    try:
        body = json.loads(raw or b"{}")
    except ValueError:
        return None
    items = body.get("data") if isinstance(body.get("data"), list) else body.get("models")
    return [m.get("id") or m.get("name") for m in items] if isinstance(items, list) else None


def call(base, method, path, body, headers):
    req = urllib.request.Request(base + path, method=method, data=json.dumps(body).encode() if body else None,
                                 headers={"content-type": "application/json", **headers})
    try:
        with urllib.request.urlopen(req, timeout=20) as r:
            return r.status, dict((k.lower(), v) for k, v in r.headers.items()), r.read()
    except urllib.error.HTTPError as e:
        return e.code, dict((k.lower(), v) for k, v in e.headers.items()), e.read()


def run_bifrost(tmp, name, allow, stored, upstream_port):
    port = free_port()
    d = pathlib.Path(tmp) / name
    d.mkdir()
    keys = lambda f: [{"name": f"stored-{f}", "value": f"stored-{f}", "models": ["*"], "weight": 1.0}] if stored else []
    (d / "config.json").write_text(json.dumps({
        "client": {"allow_direct_keys": allow},
        "providers": {f: {"keys": keys(f), "network_config": {"base_url": f"http://127.0.0.1:{upstream_port}"}} for f in FAMILIES},
        "config_store": {"enabled": False},
    }))
    d.chmod(0o777)
    (d / "config.json").chmod(0o666)
    container = f"lgw-probe-direct-keys-{name}-{port}"
    subprocess.run(["docker", "run", "-d", "--rm", "--name", container, "--network", "host", "-e", "APP_HOST=127.0.0.1",
                    "-e", f"APP_PORT={port}", "-v", f"{d}:/app/data", bifrost_image()], check=True, capture_output=True)
    base = f"http://127.0.0.1:{port}"
    for _ in range(60):
        try:
            urllib.request.urlopen(base + "/health", timeout=2)
            break
        except OSError:
            time.sleep(0.5)
    return container, base


def check(base, name, method, path, body, headers):
    SEEN.clear()
    status, h, raw = call(base, method, path, body, headers)
    seen = SEEN[0] if SEEN else {"cred": "none", "x_bf": []}
    return status, h.get("x-bifrost-routing-info-key", ""), seen, raw


def main():
    up_port = free_port()
    server = ThreadingHTTPServer(("127.0.0.1", up_port), Upstream)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    failures = []

    def expect(cond, what):
        print(("ok   " if cond else "FAIL ") + what)
        if not cond:
            failures.append(what)

    def truthful(routing_key, seen, what):
        # The adapter relies on this: header-provided exactly when the direct key arrived.
        direct = "direct-" in seen["cred"]
        expect((routing_key == "header-provided") == direct, f"{what}: routing-info-key {routing_key!r} with {seen['cred']!r}")

    with tempfile.TemporaryDirectory() as tmp:
        for name, allow, stored in (("allow-stored", True, True), ("allow-empty", True, False), ("deny-stored", False, True)):
            print(f"== Bifrost {bifrost_image()}: allow_direct_keys={allow}, chiavi memorizzate={stored}")
            container, base = run_bifrost(tmp, name, allow, stored, up_port)
            try:
                if allow:
                    for rname, method, path, body, headers, fam in ROUTES:
                        status, rk, seen, raw = check(base, rname, method, path, body, {**DK, **headers})
                        expect(status == 200 and f"direct-{fam}" in seen["cred"] and not seen["x_bf"],
                               f"{rname}: HTTP {status}, upstream {seen['cred']!r}, x-bf {seen['x_bf']}")
                        if method == "GET":
                            names = listed(raw)
                            if "_passthrough/" in path:
                                truthful(rk, seen, rname)
                                query = path.partition("?")[2]
                                expect(bool(names) and seen.get("path", "").partition("?")[2] == query,
                                       f"{rname}: elenco nativo {names}, arrivato come {seen.get('path')!r}")
                            else:
                                expect(rk == "", f"{rname}: nessun routing-info-key sull'elenco di Bifrost (trovato {rk!r})")
                                expect(names == [], f"{rname}: con la chiave diretta Bifrost svuota il suo elenco "
                                                    f"(trovati {names}, arrivato come {seen.get('path')!r})")
                        else:
                            truthful(rk, seen, rname)
                status, rk, seen, raw = check(base, "no flag", "POST", ROUTES[0][2], ROUTES[0][3], ROUTES[0][4])
                if stored:
                    truthful(rk, seen, "senza x-bf-direct-key")
                    status, _, seen, raw = check(base, "models stored", "GET", "/v1/models?provider=anthropic", None, {})
                    expect(status == 200 and bool(listed(raw)) and "stored-" in seen["cred"],
                           f"elenco con le chiavi memorizzate: HTTP {status}, {listed(raw)}, upstream {seen['cred']!r}")
                else:
                    expect(status == 400 and b"no_key_supports_model" in raw, f"senza x-bf-direct-key e senza chiavi: HTTP {status}")
                if not allow:
                    for rname, method, path, body, headers, fam in ROUTES:
                        if method == "POST" or "_passthrough/" in path:
                            status, rk, seen, _ = check(base, rname, method, path, body, {**DK, **headers})
                            truthful(rk, seen, f"chiavi dirette spente, {rname}")
            finally:
                subprocess.run(["docker", "stop", container], capture_output=True)
    server.shutdown()
    print(f"{len(failures)} controlli falliti")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
