"""Verifica che cosa Bifrost lascia passare intatto verso Anthropic e OpenAI.

Uso: python3 spec/tools/probe_bifrost.py --anthropic-key-file FILE --openai-key-file FILE
     [--base http://127.0.0.1:8090] [--ollama-model nimble:latest]
     [--google-model gemini-3-flash-preview --google-key-file FILE]
     [--xai-model grok-4.3 --xai-key-file FILE] [--skip-passthrough]

Richiede il Bifrost locale di deploy/dev/compose.yaml, che come quello dell'installazione
non tiene chiavi (ADR-0034): ogni richiesta porta la chiave della sua famiglia come chiave
diretta, nello stesso modo del nodo (ADR-0032). Le chiavi si leggono dai file indicati e
non si stampano mai. Ogni controllo gira sulla rotta di integrazione e su quella
passthrough di Bifrost. Costo: una ventina di chiamate a modelli piccoli, pochi centesimi.

Il risultato atteso per un inoltro fedele è che il provider veda la richiesta come l'ha
scritta il client: i controlli "negativi" (firma alterata, campo sconosciuto, beta
inesistente) devono quindi tornare con l'errore del provider, non con 200.

Google e xAI non hanno una rotta passthrough: i loro controlli guardano la rotta unificata e
confermano ciò su cui conta l'adattatore (docs/spec/bifrost.md, regole 2 e 12). Un controllo
con atteso "info" stampa il risultato senza giudicarlo.
"""
import argparse, copy, json, sys, urllib.error, urllib.request

ANTHROPIC_MODEL = "claude-haiku-4-5"
OPENAI_REASONING_MODEL = "gpt-5.4-nano"
OPENAI_CHAT_MODEL = "gpt-4o-mini"
AH = {"anthropic-version": "2023-06-01"}
# Direct key headers per family, filled from the key files: Bifrost holds no keys.
KEYS = {}


def direct_key_headers(family, key):
    """The headers that carry `key` to Bifrost for `family`, as the adapter sends them."""
    if family == "anthropic":
        header = ("x-api-key", key)
    elif family == "gemini":
        header = ("x-goog-api-key", key)
    else:
        header = ("authorization", f"Bearer {key}")
    return dict([("x-bf-direct-key", "true"), header])


def family_of(path, body):
    """The provider a request goes to: the route for the passthroughs and the integration
    routes, the prefix of the model name for the unified route."""
    route = path.strip("/").split("/")[0].removesuffix("_passthrough")
    if route in ("anthropic", "openai"):
        return route
    return str(body.get("model", "")).split("/")[0]


def post(base, path, body, headers=None):
    h = {"content-type": "application/json", **KEYS.get(family_of(path, body), {}), **(headers or {})}
    req = urllib.request.Request(base + path, data=json.dumps(body).encode(), headers=h, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=120) as r:
            status, raw = r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        status, raw = e.code, e.read().decode()
    try:
        return status, json.loads(raw)
    except ValueError:
        return status, raw


def sse_types(raw):
    out = []
    for line in raw.splitlines():
        if line.startswith("data: ") and line[6:] != "[DONE]":
            d = json.loads(line[6:])
            t = d.get("type", "")
            if t == "content_block_delta":
                t += ":" + d["delta"]["type"]
            if not out or out[-1] != t:
                out.append(t)
    return out


def tamper(s, at=40):
    return s[:at] + ("A" if s[at] != "A" else "B") + s[at + 1:]


def anthropic_checks(base, route):
    p = f"/{route}/v1/messages"
    small = {"model": ANTHROPIC_MODEL, "max_tokens": 4, "messages": [{"role": "user", "content": "hi"}]}
    tool = {"name": "get_weather", "description": "Weather for a city",
            "input_schema": {"type": "object", "properties": {"city": {"type": "string"}}, "required": ["city"]}}
    first = {"model": ANTHROPIC_MODEL, "max_tokens": 1500, "thinking": {"type": "enabled", "budget_tokens": 1024},
             "tools": [tool], "messages": [{"role": "user", "content": "Weather in Rome? Use the tool."}]}
    st, r1 = post(base, p, first, AH)
    content = r1["content"]
    tu = next(b for b in content if b["type"] == "tool_use")

    def turn2(c):
        return {**first, "messages": first["messages"] + [
            {"role": "assistant", "content": c},
            {"role": "user", "content": [{"type": "tool_result", "tool_use_id": tu["id"], "content": "18 C"}]}]}

    bad = copy.deepcopy(content)
    nosig = copy.deepcopy(content)
    for b in bad:
        if b["type"] == "thinking":
            b["signature"] = tamper(b["signature"])
    for b in nosig:
        b.pop("signature", None)
    st_stream, raw = post(base, p, {**small, "max_tokens": 1200, "stream": True,
                                    "thinking": {"type": "enabled", "budget_tokens": 1024}}, AH)
    events = sse_types(raw) if isinstance(raw, str) else []
    cache = {**small, "system": [{"type": "text", "text": "Gateway notes. " * 2800,
                                  "cache_control": {"type": "ephemeral"}}]}
    post(base, p, cache, AH)
    _, rc = post(base, p, cache, AH)
    return [
        ("A1 thinking + signature in response", any(b["type"] == "thinking" and b.get("signature") for b in content), True),
        ("A2 signed thinking accepted on tool loop", post(base, p, turn2(content), AH)[0], 200),
        ("A3 tampered signature rejected", post(base, p, turn2(bad), AH)[0], 400),
        ("A4 missing signature rejected", post(base, p, turn2(nosig), AH)[0], 400),
        ("A5 unknown body field rejected", post(base, p, {**small, "bogus_top": 1}, AH)[0], 400),
        ("A6 anthropic-beta header forwarded (bogus beta rejected)",
         post(base, p, small, {**AH, "anthropic-beta": "not-a-real-beta-2099-01-01"})[0], 400),
        ("A7 stream has thinking_delta and signature_delta",
         {"content_block_delta:thinking_delta", "content_block_delta:signature_delta"} <= set(events), True),
        ("A8 cache_control honoured (cache read on 2nd call)",
         (rc.get("usage", {}).get("cache_read_input_tokens") or 0) > 0 if isinstance(rc, dict) else False, True),
    ]


def openai_checks(base, route):
    p = f"/{route}/v1/responses"
    base_req = {"model": OPENAI_REASONING_MODEL, "store": False, "include": ["reasoning.encrypted_content"],
                "reasoning": {"effort": "low"}, "max_output_tokens": 600,
                "input": [{"role": "user", "content": "Is 391 prime? Five words."}]}
    _, r = post(base, p, base_req)
    out = r.get("output", []) if isinstance(r, dict) else []
    bad = copy.deepcopy(out)
    for o in bad:
        if o.get("encrypted_content"):
            o["encrypted_content"] = tamper(o["encrypted_content"], 50)
    follow = lambda items: {**base_req, "input": base_req["input"] + items + [{"role": "user", "content": "And 397?"}]}
    custom = {"model": OPENAI_REASONING_MODEL, "store": False, "reasoning": {"effort": "low"}, "max_output_tokens": 300,
              "tools": [{"type": "custom", "name": "shout", "description": "Raw text in capitals."}],
              "tool_choice": "required", "input": [{"role": "user", "content": "Shout hello with the tool."}]}
    _, rcu = post(base, p, custom)
    chat = f"/{route}/v1/chat/completions"
    chat_req = {"model": OPENAI_CHAT_MODEL, "max_tokens": 8, "messages": [{"role": "user", "content": "A color?"}]}
    _, rn = post(base, chat, {**chat_req, "n": 2})
    return [
        ("O1 encrypted reasoning in response", any(o.get("encrypted_content") for o in out), True),
        ("O2 encrypted reasoning accepted when replayed", post(base, p, follow(out))[0], 200),
        ("O3 tampered encrypted reasoning rejected", post(base, p, follow(bad))[0], 400),
        ("O4 custom (freeform) tool call returned",
         any(o.get("type") == "custom_tool_call" for o in rcu.get("output", [])) if isinstance(rcu, dict) else False, True),
        ("O5 unknown body field rejected", post(base, p, {**base_req, "bogus_top": 1})[0], 400),
        ("O6 chat completions n=2 returns two choices", len(rn.get("choices", [])) if isinstance(rn, dict) else 0, 2),
    ]


def ollama_checks(base, model):
    """Ollama has no passthrough route in Bifrost: only the unified routes are checked."""
    m = f"ollama/{model}"
    chat = {"model": m, "max_tokens": 300, "messages": [{"role": "user", "content": "Say ok."}]}
    _, r = post(base, "/v1/chat/completions", chat)
    msg = r["choices"][0]["message"] if isinstance(r, dict) and r.get("choices") else {}
    _, rn = post(base, "/v1/chat/completions", {**chat, "n": 2})
    tool = {"type": "function", "function": {"name": "get_weather", "parameters": {
        "type": "object", "properties": {"city": {"type": "string"}}, "required": ["city"]}}}
    _, rt = post(base, "/v1/chat/completions", {**chat, "max_tokens": 600, "tools": [tool],
                                                "messages": [{"role": "user", "content": "Weather in Rome? Use the tool."}]})
    _, rp = post(base, "/openai_passthrough/v1/chat/completions", {**chat, "max_tokens": 5})
    return [
        ("L1 chat completions answers", bool(msg), True),
        ("L2 reasoning returned as text", any(msg.get(k) for k in ("reasoning", "reasoning_content")), True),
        ("L3 function tool call", bool(rt.get("choices", [{}])[0].get("message", {}).get("tool_calls")) if isinstance(rt, dict) else False, True),
        ("L4 n=2 (Ollama returns one choice)", len(rn.get("choices", [])) if isinstance(rn, dict) else 0, 1),
        ("L5 openai_passthrough does not reach Ollama", isinstance(rp, dict) and "choices" not in rp, True),
    ]


WEATHER = {"type": "function", "function": {"name": "get_weather", "description": "Weather for a city",
           "parameters": {"type": "object", "properties": {"city": {"type": "string"}}, "required": ["city"]}}}


def choice(r):
    return r["choices"][0] if isinstance(r, dict) and r.get("choices") else {}


def last_usage(raw):
    usage = None
    for line in raw.splitlines() if isinstance(raw, str) else []:
        if line.startswith("data: ") and line[6:] != "[DONE]":
            usage = json.loads(line[6:]).get("usage") or usage
    return usage


def google_checks(base, model):
    """Gemini behind Bifrost's unified route: reasoning text, signature in the call id."""
    m = f"gemini/{model}"
    ask = [{"role": "user", "content": "Weather in Rome? Use the tool."}]
    first = {"model": m, "max_tokens": 1500, "reasoning_effort": "low", "tools": [WEATHER], "messages": ask}
    _, r1 = post(base, "/v1/chat/completions", first)
    msg = choice(r1).get("message", {})
    call = (msg.get("tool_calls") or [{}])[0]
    cid = call.get("id", "")

    def turn2(call_id):
        return {**first, "messages": ask + [
            {"role": "assistant", "content": None, "tool_calls": [{**call, "id": call_id}]},
            {"role": "tool", "tool_call_id": call_id, "content": "18 C, sunny"}]}

    sig_at = cid.find("_ts_") + 4
    tampered = tamper(cid, sig_at + 10) if "_ts_" in cid and len(cid) > sig_at + 11 else cid
    _, rs = post(base, "/v1/chat/completions", {**first, "stream": True, "stream_options": {"include_usage": True},
                                                "tools": None, "messages": [{"role": "user", "content": "Say ok."}]})
    _, rn = post(base, "/v1/chat/completions", {"model": m, "max_tokens": 50, "n": 2,
                                                "messages": [{"role": "user", "content": "A color?"}]})
    return [
        ("G1 function tool call", bool(call), True),
        ("G2 reasoning text only in reasoning_details",
         any(d.get("type") == "reasoning.text" for d in msg.get("reasoning_details") or []), "info"),
        ("G3 thought signature carried in the call id (_ts_)", "_ts_" in cid, True),
        ("G4 tool loop with the call id replayed (standard fields)", post(base, "/v1/chat/completions", turn2(cid))[0], 200),
        ("G5 tool loop with a tampered signature in the id", post(base, "/v1/chat/completions", turn2(tampered))[0], "info"),
        ("G6 stream with usage in the last chunk", last_usage(rs) is not None, True),
        # Gemini 3.5 refuses it (400); a server that answers gets one choice back from Bifrost.
        ("G7 n=2 never gives two choices (the adapter refuses n > 1)",
         len(rn.get("choices", [])) if isinstance(rn, dict) else 0, "info"),
    ]


def xai_checks(base, model):
    """Grok behind Bifrost's unified route: what the adapter drops must really be refused."""
    m = f"xai/{model}"
    chat = {"model": m, "max_completion_tokens": 600, "messages": [{"role": "user", "content": "Say ok."}]}
    _, r = post(base, "/v1/chat/completions", chat)
    msg = choice(r).get("message", {})
    _, rt = post(base, "/v1/chat/completions", {**chat, "tools": [WEATHER],
                                                "messages": [{"role": "user", "content": "Weather in Rome? Use the tool."}]})
    _, rs = post(base, "/v1/chat/completions", {**chat, "stream": True, "stream_options": {"include_usage": True}})
    return [
        ("X1 chat completions answers", bool(msg.get("content")), True),
        ("X2 reasoning returned as text", bool(msg.get("reasoning_content")), "info"),
        ("X3 function tool call", bool(choice(rt).get("message", {}).get("tool_calls")), True),
        ("X4 stream with usage in the last chunk", last_usage(rs) is not None, True),
        ("X5 presence_penalty refused (adapter drops it)",
         post(base, "/v1/chat/completions", {**chat, "presence_penalty": 0.5})[0], 400),
        ("X6 stop on a reasoning model refused (adapter drops it)",
         post(base, "/v1/chat/completions", {**chat, "stop": ["END"]})[0], "info"),
        ("X7 reasoning_effort minimal (the adapter sends low)",
         post(base, "/v1/chat/completions", {**chat, "reasoning_effort": "minimal"})[0], "info"),
    ]


def report(title, checks):
    failures = 0
    print(f"\n{title:10} | {'check (unified route)':58} | result")
    for name, got, expected in checks:
        ok = expected == "info" or got == expected
        failures += 0 if ok else 1
        mark = "info" if expected == "info" else ("ok" if ok else "NO")
        print(f"{'':10} | {name:58} | {mark} ({got})")
    return failures


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8090")
    ap.add_argument("--ollama-model", help="also check a local Ollama model added in Bifrost's UI (compose.ollama.yaml)")
    ap.add_argument("--google-model", help="also check a Gemini model (Bifrost provider gemini)")
    ap.add_argument("--xai-model", help="also check a Grok model (Bifrost provider xai)")
    ap.add_argument("--skip-passthrough", action="store_true", help="skip the Anthropic and OpenAI checks")
    for family in ("anthropic", "openai", "google", "xai"):
        ap.add_argument(f"--{family}-key-file", help=f"file with the {family} API key, sent as a direct key")
    args = ap.parse_args()
    needed = {"anthropic": not args.skip_passthrough, "openai": not args.skip_passthrough,
              "google": bool(args.google_model), "xai": bool(args.xai_model)}
    missing = [f"--{f}-key-file" for f, need in needed.items() if need and not getattr(args, f"{f}_key_file")]
    if missing:
        ap.error("Bifrost holds no keys: these checks need " + ", ".join(missing))
    for family, bifrost_name in (("anthropic", "anthropic"), ("openai", "openai"), ("google", "gemini"), ("xai", "xai")):
        key_file = getattr(args, f"{family}_key_file")
        if key_file:
            KEYS[bifrost_name] = direct_key_headers(bifrost_name, open(key_file).read().strip())
    failures = 0
    families = () if args.skip_passthrough else (
        ("anthropic", anthropic_checks, ("anthropic", "anthropic_passthrough")),
        ("openai", openai_checks, ("openai", "openai_passthrough")))
    for family, fn, routes in families:
        results = {route: fn(args.base, route) for route in routes}
        print(f"\n{family:10} | {'check':58} | " + " | ".join(f"{r:22}" for r in routes))
        for i, (name, _, expected) in enumerate(results[routes[0]]):
            cells = []
            for route in routes:
                got = results[route][i][1]
                ok = got == expected
                cells.append(f"{'ok' if ok else 'NO'} ({got})".ljust(22))
                failures += 0 if ok or route != routes[1] else 1
            print(f"{'':10} | {name:58} | " + " | ".join(cells))
    if args.ollama_model:
        failures += report("ollama", ollama_checks(args.base, args.ollama_model))
    if args.google_model:
        failures += report("google", google_checks(args.base, args.google_model))
    if args.xai_model:
        failures += report("xai", xai_checks(args.base, args.xai_model))
    print(f"\nfailures: {failures}")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
