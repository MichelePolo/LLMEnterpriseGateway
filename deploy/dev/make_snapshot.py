"""Genera lo snapshot di configurazione per il gateway di sviluppo.

Uso: python3 deploy/dev/make_snapshot.py [--ollama-model nimble:latest] [--claude-model claude-haiku-4-5]
     [--openai-model gpt-5.4-nano] [--anthropic-key-file FILE] [--openai-key-file FILE]

Scrive deploy/dev/snapshot.local.json (schema spec/schemas/snapshot/0.12) e, solo alla
prima esecuzione, una chiave casuale in deploy/dev/gateway-key.local: entrambi i file sono
ignorati da git. Nel repository resta solo l'hash della chiave di esempio, mai una chiave.

Finché il piano di controllo non distribuisce gli snapshot (ADR-0014) questo file fa le
veci dello stato desiderato: `local-chat` (Ollama, con fallback su Claude), `claude-fast`
(Claude tramite Bifrost), `codex-fast` (OpenAI tramite Bifrost, per il dialetto Responses) e
due alias con il nome del modello del provider, per Claude Code e per Codex.

Bifrost non tiene chiavi (ADR-0034): Claude e OpenAI rispondono solo se le loro chiavi
arrivano con `--anthropic-key-file` e `--openai-key-file`. Lo script le cifra nello
snapshot (`secrets`, ADR-0032) per un nodo di sviluppo, il cui token scrive alla prima
esecuzione in deploy/dev/snapshot-node-token.local, ignorato da git: il nodo lo riceve in
GATEWAY_NODE_TOKEN. Le chiavi non finiscono mai in chiaro nello snapshot. Ollama non ne
chiede. Serve `cryptography`, come per gli script dei contratti.
"""
import argparse, datetime, hashlib, json, os, pathlib, secrets, sys

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent


def secret_file(path: pathlib.Path, value: str) -> None:
    """Writes `value` to a new file readable only by its owner."""
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w") as f:
        f.write(value + "\n")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--ollama-model", default="nimble:latest")
    ap.add_argument("--ollama-url", default="http://127.0.0.1:11434")
    ap.add_argument("--claude-model", default="claude-haiku-4-5")
    ap.add_argument("--openai-model", default="gpt-5.4-nano")
    ap.add_argument("--bifrost-url", default="http://127.0.0.1:8090")
    ap.add_argument("--anthropic-key-file", help="file with the Anthropic API key, sealed in the snapshot")
    ap.add_argument("--openai-key-file", help="file with the OpenAI API key, sealed in the snapshot")
    args = ap.parse_args()

    key_file = HERE / "gateway-key.local"
    if not key_file.exists():
        secret_file(key_file, "lgw_dev_" + secrets.token_urlsafe(32))
        print(f"nuova chiave scritta in {key_file}")
    key = key_file.read_text().strip()

    template = json.loads((ROOT / "spec/fixtures/snapshot/0.12/example.json").read_text())
    # The example's credentials open only with the fixture's fake node tokens.
    template.pop("secrets", None)
    # The example's content rules would block the prompts of the tests.
    template.pop("guardrails", None)
    # Nor the console chat: the example's token key is derived from a public string, and a
    # development node has no control plane to issue tokens anyway.
    template["installation"].pop("chat", None)
    # Nor the egress rules: Ollama may be anywhere on the developer's network, and without
    # the list the node does not check (ADR-0038).
    template["installation"].pop("egress_allowlist", None)
    for p in template["providers"]:
        p.pop("has_credential", None)
        p.pop("extra_headers", None)
    template["generated_at"] = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    template["sidecars"]["bifrost"]["base_url"] = args.bifrost_url
    for p in template["providers"]:
        if p["adapter"] == "openai_compatible":
            p["base_url"] = args.ollama_url
    for d in template["deployments"]:
        if d["id"] == "dep_ollamanimble":
            d["upstream_model"] = args.ollama_model
        if d["id"] == "dep_claudehaiku":
            d["upstream_model"] = args.claude_model
    # Claude Code picks request parameters from the model name: with a name it does not
    # know (claude-fast) it sends those of the newest models (adaptive thinking, effort),
    # which older models refuse. A logical model named after the Claude model avoids that
    # (docs/clients.md#claude-code).
    fast = next(m for m in template["models"] if m["name"] == "claude-fast")
    template["models"].append({**fast, "name": args.claude_model, "display_name": "Claude per Claude Code"})
    # OpenAI through Bifrost's passthrough route: the Responses dialect (Codex CLI).
    anthropic = next(p for p in template["providers"] if p["family"] == "anthropic")
    template["providers"].append({**anthropic, "id": "prv_openai0001", "family": "openai"})
    haiku = next(d for d in template["deployments"] if d["id"] == "dep_claudehaiku")
    template["deployments"].append({**haiku, "id": "dep_openaimain", "provider_id": "prv_openai0001", "upstream_model": args.openai_model})
    codex = {**fast, "name": "codex-fast", "display_name": "OpenAI per Codex",
             "route": {**fast["route"], "targets": [{"deployment_id": "dep_openaimain", "priority": 0, "weight": 1}]}}
    template["models"] += [codex, {**codex, "name": args.openai_model}]
    template["keys"][0].update(id="key_devlocal01", hash="sha256:" + hashlib.sha256(key.encode()).hexdigest())
    seal_credentials(template, {"prv_anthropic01": args.anthropic_key_file, "prv_openai0001": args.openai_key_file})

    out = HERE / "snapshot.local.json"
    out.write_text(json.dumps(template, indent=2) + "\n")
    print(f"snapshot scritto in {out}")


def seal_credentials(snapshot: dict, key_files: dict) -> None:
    """Seals the keys read from `key_files` ({provider id: file or None}) for the dev node,
    as the control plane does for its nodes."""
    credentials = {pid: {"credential": pathlib.Path(f).read_text().strip()} for pid, f in key_files.items() if f}
    if not credentials:
        print("nessuna chiave: Claude e OpenAI rispondono provider_not_configured, Ollama sì")
        return
    sys.path.insert(0, str(ROOT / "spec/tools"))
    from snapshot_secrets import node_key, seal

    token_file = HERE / "snapshot-node-token.local"
    if not token_file.exists():
        secret_file(token_file, "lgw_node_dev_" + secrets.token_urlsafe(32))
        print(f"nuovo token del nodo scritto in {token_file}")
    token = token_file.read_text().strip()
    for p in snapshot["providers"]:
        if p["id"] in credentials:
            p["has_credential"] = True
    snapshot["secrets"] = seal({"providers": credentials}, {"node_devlocal01": node_key(token)})
    print(f"chiavi cifrate per il nodo di sviluppo: {', '.join(sorted(credentials))}")


if __name__ == "__main__":
    main()
