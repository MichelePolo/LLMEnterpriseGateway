#!/usr/bin/env python3
"""First configuration of the daily-use gateway, through the Admin API only.

Run by `lgw-local install` once, right after the control plane prints its setup token.
It creates the administrator (whose email must match the Google account used to log in),
sets the address clients call (shown by the console, ADR-0033), the Anthropic, OpenAI and
Ollama providers (with the vendor keys when given as files), logical models named after the provider
models (Claude Code and Codex pick request parameters from the model name), the USD
price list of the Claude models, a monthly budget, one key per client and the node token.

Every secret it receives goes to a file readable only by the user under --out, never to
stdout. Vendor keys are read from files and saved in the providers through the Admin API:
nodes send them with every request, Bifrost holds none (ADR-0032, ADR-0034).
"""
import argparse
import datetime
import json
import os
import pathlib
import urllib.error
import urllib.parse
import urllib.request

REASON = "configurazione iniziale (lgw-local)"

# Anthropic first-party prices in USD per million tokens, checked on 2026-12-14. The
# cache write price is the 5-minute one (1.25x input). Claude Haiku 5.5 costs five times
# as much above 100K prompt tokens: a price list has one price per deployment, so its
# long prompts are under-counted (docs/daily-use.md).
CLAUDE_MODELS = {
    "claude-opus-5-5": ("Claude Opus 5.5", {"input": "4", "cached": "0.20", "write": "5", "output": "20"}),
    "claude-sonnet-5-5": ("Claude Sonnet 5.5", {"input": "2", "cached": "0.10", "write": "2.50", "output": "10"}),
    "claude-haiku-5-5": ("Claude Haiku 5.5", {"input": "0.10", "cached": "0.01", "write": "0.125", "output": "0.50"}),
}
CLAUDE_CAPS = {"tools": True, "parallel_tool_calls": True, "vision": True, "reasoning": True,
               "opaque_reasoning": True, "prompt_caching": True, "max_output_tokens": 128000}
CLIENTS = ("claude-code", "codex", "aider")


def write_secret(path: pathlib.Path, value: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        f.write(value + "\n")
    print(f"scritto {path}")


class Admin:
    def __init__(self, base: str, token: str):
        self.base, self.token = base.rstrip("/") + "/admin/v1", token

    def call(self, method, path, body=None, headers=None):
        req = urllib.request.Request(self.base + path, method=method,
                                     data=None if body is None else json.dumps(body).encode())
        req.add_header("authorization", f"Bearer {self.token}")
        req.add_header("x-gateway-change-reason", REASON)
        if body is not None:
            req.add_header("content-type", "application/json")
        for k, v in (headers or {}).items():
            req.add_header(k, v)
        try:
            with urllib.request.urlopen(req) as r:
                return r.status, {k.lower(): v for k, v in r.headers.items()}, json.loads(r.read() or b"null")
        except urllib.error.HTTPError as e:
            raise SystemExit(f"{method} {path}: {e.code} {e.read().decode()}") from None

    def post(self, path, body):
        return self.call("POST", path, body)[2]

    def replace(self, path, body, etag_of=None):
        """PUT with If-Match, taking the ETag from `etag_of` (default: the same path)."""
        _, h, _ = self.call("GET", etag_of or path)
        return self.call("PUT", path, body, {"if-match": h["etag"]})[2]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--control-plane", default="http://127.0.0.1:9081")
    ap.add_argument("--gateway-url", default="http://127.0.0.1:9088", help="the node, as clients call it")
    ap.add_argument("--setup-token-file", required=True)
    ap.add_argument("--email", required=True, help="administrator, the same email as the Google account")
    ap.add_argument("--out", default=str(pathlib.Path.home() / ".config/lgw"))
    ap.add_argument("--ollama-url", default="http://127.0.0.1:11434")
    ap.add_argument("--ollama-model", default="gemma4-coding:12b")
    ap.add_argument("--openai-model", default="gpt-5.4-nano")
    ap.add_argument("--monthly-budget", default="50", help="USD per calendar month, blocking")
    ap.add_argument("--anthropic-key-file", help="file with the Anthropic API key, saved in the provider")
    ap.add_argument("--openai-key-file", help="file with the OpenAI API key, saved in the provider")
    ap.add_argument("--google-client-id")
    ap.add_argument("--google-client-secret-file")
    args = ap.parse_args()
    out = pathlib.Path(args.out)
    email = args.email.strip().lower()
    domain = email.rsplit("@", 1)[1]

    setup = Admin(args.control_plane, pathlib.Path(args.setup_token_file).read_text().strip())
    done = setup.post("/setup", {"administrator": {"email": email}})
    admin = Admin(args.control_plane, done["access_token"]["secret"])
    write_secret(out / "admin-token", admin.token)
    org, project = done["organization_id"], done["project_id"]

    # Google logs in only emails of a domain owned by the organization; nobody else gets
    # in without an invitation, even with a verified email of the same domain.
    admin.replace(f"/organizations/{org}/email-domains", {"allowed_email_domains": [domain]},
                  etag_of=f"/organizations/{org}")

    ollama = urllib.parse.urlsplit(args.ollama_url)
    admin.replace("/installation/settings", {"gateway_url": args.gateway_url, "egress_allowlist": [
        {"cidr_or_host": ollama.hostname, "ports": [ollama.port or 80], "note": "Ollama sul PC"}]})

    def provider(name, family, key_file=None, **extra):
        if key_file:
            extra["credential"] = pathlib.Path(key_file).read_text().strip()
        return admin.post(f"/organizations/{org}/providers", {"name": name, "family": family, **extra})["id"]

    def deployment(prv, name, model, caps):
        return admin.post(f"/organizations/{org}/providers/{prv}/deployments",
                          {"name": name, "upstream_model": model, "capabilities": caps})["id"]

    def model(name, targets, display_name, route=None):
        admin.post(f"/organizations/{org}/models", {"name": name, "display_name": display_name, "route": {
            "strategy": "priority",
            "targets": [{"deployment_id": d, "priority": i} for i, d in enumerate(targets)],
            **(route or {})}})

    p_claude = provider("Anthropic", "anthropic", args.anthropic_key_file)
    p_openai = provider("OpenAI", "openai", args.openai_key_file)
    p_ollama = provider("Ollama", "ollama", base_url=args.ollama_url,
                        timeouts={"connect_ms": 2000, "first_byte_ms": 120000})

    entries = []
    claude = {}
    for name, (label, price) in CLAUDE_MODELS.items():
        claude[name] = deployment(p_claude, name, name, CLAUDE_CAPS)
        model(name, [claude[name]], label)
        entries.append({"deployment_id": claude[name], "currency": "USD",
                        "input_per_mtok": price["input"], "cached_input_per_mtok": price["cached"],
                        "cache_write_per_mtok": price["write"], "output_per_mtok": price["output"]})

    d_openai = deployment(p_openai, args.openai_model, args.openai_model, CLAUDE_CAPS)
    model(args.openai_model, [d_openai], "OpenAI per Codex")

    d_ollama = deployment(p_ollama, "ollama", args.ollama_model, {"tools": True, "reasoning": True})
    # Local first; Claude Haiku answers only when Ollama is down or does not answer in time.
    model("local-chat", [d_ollama, claude["claude-haiku-5-5"]], "Locale (Ollama, ripiego Haiku)",
          route={"fallback_on": ["connect_error", "timeout"], "max_attempts": 2})
    entries.append({"deployment_id": d_ollama, "currency": "USD", "input_per_mtok": "0", "output_per_mtok": "0"})

    now = datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0)
    admin.post(f"/organizations/{org}/price-lists", {
        "name": f"Anthropic {now:%Y-%m}", "effective_from": now.isoformat().replace("+00:00", "Z"),
        "entries": entries})
    admin.replace(f"/organizations/{org}/limits", {"budget": {
        "amount": {"amount": args.monthly_budget, "currency": "USD"}, "period": "month",
        "on_exhausted": "block", "alert_thresholds": [50, 80, 100]}, "rate_limits": []})

    for client in CLIENTS:
        key = admin.post(f"/organizations/{org}/projects/{project}/keys", {"name": client})
        write_secret(out / "keys" / client, key["secret"])
    write_secret(out / "node-token", admin.post("/installation/nodes", {"name": "pc-locale"})["token"])
    write_secret(out / "snapshot-public-key",
                 admin.call("GET", "/installation/snapshot-signing-key")[2]["public_key"])

    if args.google_client_id and args.google_client_secret_file:
        admin.post(f"/organizations/{org}/identity-providers", {
            "kind": "google", "display_name": "Google", "client_id": args.google_client_id,
            "client_secret": pathlib.Path(args.google_client_secret_file).read_text().strip(),
            "allowed_email_domains": [domain]})
        print("login Google configurato")

    print(f"configurazione creata: 3 provider, 5 modelli, listino USD, budget mensile "
          f"{args.monthly_budget} USD, chiavi {', '.join(CLIENTS)}")


if __name__ == "__main__":
    main()
