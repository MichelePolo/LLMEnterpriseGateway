#!/usr/bin/env python3
"""Configures a fresh development control plane through the Admin API only (phase 6.1).

Same models as make_snapshot.py: claude-fast, local-chat (Ollama with Claude as fallback),
codex-fast and the aliases claude-haiku-4-5 and gpt-5.4-nano. The secrets it receives
(access token, client key, node token) go to gitignored files in deploy/dev, never to
stdout. Bifrost holds no vendor keys (ADR-0034): pass them with --anthropic-key-file and
--openai-key-file and they are saved in the providers, which the node sends as direct keys.

    python3 deploy/dev/bootstrap_control_plane.py --setup-token-file <file with lgw_setup_...> \
        [--anthropic-key-file FILE] [--openai-key-file FILE]
"""
import argparse
import json
import os
import pathlib
import urllib.error
import urllib.parse
import urllib.request

HERE = pathlib.Path(__file__).resolve().parent


def secret_file(name: str, value: str) -> None:
    path = HERE / name
    path.write_text(value + "\n")
    os.chmod(path, 0o600)
    print(f"scritto {path}")


class Admin:
    def __init__(self, base: str, token: str):
        self.base, self.token = base.rstrip("/") + "/admin/v1", token

    def call(self, method, path, body=None, headers=None):
        req = urllib.request.Request(self.base + path, method=method,
                                     data=None if body is None else json.dumps(body).encode())
        req.add_header("authorization", f"Bearer {self.token}")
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


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--control-plane", default="http://127.0.0.1:8081")
    ap.add_argument("--setup-token-file", required=True, help="file holding the token printed in the control plane log")
    ap.add_argument("--email", default="admin@example.com")
    ap.add_argument("--ollama-url", default="http://127.0.0.1:11434")
    ap.add_argument("--ollama-model", default="nimble:latest")
    ap.add_argument("--claude-model", default="claude-haiku-4-5")
    ap.add_argument("--openai-model", default="gpt-5.4-nano")
    ap.add_argument("--anthropic-key-file", help="file with the Anthropic API key, saved in the provider")
    ap.add_argument("--openai-key-file", help="file with the OpenAI API key, saved in the provider")
    args = ap.parse_args()

    setup = Admin(args.control_plane, pathlib.Path(args.setup_token_file).read_text().strip())
    done = setup.post("/setup", {"administrator": {"email": args.email}})
    admin = Admin(args.control_plane, done["access_token"]["secret"])
    secret_file("admin-token.local", admin.token)
    org, project = done["organization_id"], done["project_id"]

    ollama = urllib.parse.urlsplit(args.ollama_url)
    _, h, _ = admin.call("GET", "/installation/settings")
    admin.call("PUT", "/installation/settings",
               {"egress_allowlist": [{"cidr_or_host": ollama.hostname, "ports": [ollama.port or 80],
                                      "note": "Ollama di sviluppo"}]},
               {"if-match": h["etag"]})

    def provider(name, family, key_file=None, **extra):
        if key_file:
            extra["credential"] = pathlib.Path(key_file).read_text().strip()
        return admin.post(f"/organizations/{org}/providers", {"name": name, "family": family, **extra})["id"]

    def deployment(prv, name, model, caps):
        return admin.post(f"/organizations/{org}/providers/{prv}/deployments",
                          {"name": name, "upstream_model": model, "capabilities": caps})["id"]

    def model(name, targets, **extra):
        admin.post(f"/organizations/{org}/models", {"name": name, "route": {
            "strategy": "priority",
            "targets": [{"deployment_id": d, "priority": i} for i, d in enumerate(targets)],
            **extra.pop("route", {})}, **extra})

    p_ollama = provider("Ollama", "ollama", base_url=args.ollama_url,
                        timeouts={"connect_ms": 2000, "first_byte_ms": 120000})
    p_claude = provider("Anthropic", "anthropic", args.anthropic_key_file)
    p_openai = provider("OpenAI", "openai", args.openai_key_file)
    claude_caps = {"tools": True, "parallel_tool_calls": True, "vision": True, "reasoning": True,
                   "opaque_reasoning": True, "prompt_caching": True, "max_output_tokens": 64000}
    d_ollama = deployment(p_ollama, "ollama", args.ollama_model, {"tools": True, "reasoning": True})
    d_claude = deployment(p_claude, "claude", args.claude_model, claude_caps)
    d_openai = deployment(p_openai, "openai", args.openai_model, claude_caps)
    model("claude-fast", [d_claude])
    model("local-chat", [d_ollama, d_claude], route={"fallback_on": ["connect_error", "timeout"], "max_attempts": 2})
    # Claude Code and Codex pick request parameters from the model name (docs/clients.md).
    model(args.claude_model, [d_claude], display_name="Claude per Claude Code")
    model("codex-fast", [d_openai], display_name="OpenAI per Codex")
    model(args.openai_model, [d_openai], display_name="OpenAI per Codex")

    secret_file("control-plane-key.local", admin.post(f"/organizations/{org}/projects/{project}/keys", {"name": "dev"})["secret"])
    secret_file("node-token.local", admin.post("/installation/nodes", {"name": "dev-node"})["token"])
    secret_file("snapshot-public-key.local", admin.call("GET", "/installation/snapshot-signing-key")[2]["public_key"])
    print("configurazione creata: 3 provider, 3 deployment, 5 modelli, 1 chiave, 1 nodo")


if __name__ == "__main__":
    main()
