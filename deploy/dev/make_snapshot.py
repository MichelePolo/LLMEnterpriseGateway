"""Genera lo snapshot di configurazione per il gateway di sviluppo.

Uso: python3 deploy/dev/make_snapshot.py [--ollama-model nimble:latest] [--claude-model claude-haiku-4-5]
     [--openai-model gpt-5.4-nano]

Scrive deploy/dev/snapshot.local.json (schema spec/schemas/snapshot/0.7) e, solo alla
prima esecuzione, una chiave casuale in deploy/dev/gateway-key.local: entrambi i file sono
ignorati da git. Nel repository resta solo l'hash della chiave di esempio, mai una chiave.

Finché il piano di controllo non distribuisce gli snapshot (ADR-0014) questo file fa le
veci dello stato desiderato: `local-chat` (Ollama, con fallback su Claude), `claude-fast`
(Claude tramite Bifrost), `codex-fast` (OpenAI tramite Bifrost, per il dialetto Responses) e
due alias con il nome del modello del provider, per Claude Code e per Codex.

Lo snapshot non porta credenziali (`secrets`, ADR-0032): i provider passano dalle chiavi
salvate in Bifrost e Ollama non ne chiede.
"""
import argparse, datetime, hashlib, json, os, pathlib, secrets

HERE = pathlib.Path(__file__).resolve().parent


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--ollama-model", default="nimble:latest")
    ap.add_argument("--ollama-url", default="http://127.0.0.1:11434")
    ap.add_argument("--claude-model", default="claude-haiku-4-5")
    ap.add_argument("--openai-model", default="gpt-5.4-nano")
    ap.add_argument("--bifrost-url", default="http://127.0.0.1:8090")
    args = ap.parse_args()

    key_file = HERE / "gateway-key.local"
    if not key_file.exists():
        key_file.write_text("lgw_dev_" + secrets.token_urlsafe(32) + "\n")
        os.chmod(key_file, 0o600)
        print(f"nuova chiave scritta in {key_file}")
    key = key_file.read_text().strip()

    template = json.loads((HERE.parent.parent / "spec/fixtures/snapshot/0.7/example.json").read_text())
    # The example's credentials open only with the fixture's fake node tokens.
    template.pop("secrets", None)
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

    out = HERE / "snapshot.local.json"
    out.write_text(json.dumps(template, indent=2) + "\n")
    print(f"snapshot scritto in {out}")


if __name__ == "__main__":
    main()
