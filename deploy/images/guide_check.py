"""Prova della guida d'installazione su questo host (fase 7.5, passo 7, ADR-0030).

Uso: python3 deploy/images/guide_check.py [--control-plane IMMAGINE] [--gateway IMMAGINE]

Servono le immagini della prova di fumo (vedi smoke.py) e Docker con il plugin compose.
La guida è di prima classe: i suoi comandi devono girare così come sono scritti. Lo script:

1. prepara registro locale e immagini come install_check.py, e compila lgw con i rilasci
   su un server finto con la forma di GitHub: i link diretti della guida e l'API di lgw,
   che rinviano i file a un altro host, come GitHub. Rilasci e immagini sono pubblici
   (ADR-0050): il server annota ogni richiesta, e nessuna deve portare un token;
2. crea una HOME temporanea con i file che la persona scrive in ~/lgw-input/;
3. esegue nell'ordine i blocchi `sh` delle pagine di PAGES, ognuno in una bash nuova,
   come un agente che non conserva la shell fra un comando e l'altro. Cambia solo
   l'indirizzo di GitHub. Un blocco preceduto da `<!-- prova: <nome> -->`:
   - con un nome di REPLACED, è sostituito dai valori dello script (le risposte della
     persona ai punti di sosta);
   - con `conferma`, deve uscire con 3 e `confirmation.required`: è il piano di un
     punto di sosta H5, e il blocco dopo lo esegue con --confirm;
   - con `salta`, non gira: la prova lo copre altrove (upgrade_check.py), o chiede una
     CLI di coding installata, che qui non c'è (la prova con un agente, development.md);
   - con un altro nome, gira così com'è, e i controlli ne leggono l'uscita per nome;
4. controlla i risultati che ogni pagina promette. La disinstallazione, per ultima,
   toglie tutto: i controlli sull'installazione vengono prima.

Il provider è un Ollama finto sull'host, con la sua API e quella di OpenAI, che passa
dalle regole di rete come l'Ollama della persona (in-locale.md, ADR-0053). Il suo catalogo
ha un modello con gli strumenti e il contesto fissato dal file del modello, e uno senza,
caricato con il contesto predefinito del server: provider.md deve portare le capacità del
primo nel deployment, e il contesto predefinito nel provider. Le cartelle sono temporanee: lo script non tocca mai
/opt/lgw. Alla fine toglie container, volumi, registro e cartelle, anche se un controllo
fallisce. Esce con 0 se tutti i controlli passano, 1 altrimenti.
"""
import argparse, hashlib, http.server, json, os, pathlib, re, socket, subprocess, sys, threading, time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from guide_bundle import NAME as GUIDE, bundle  # noqa: E402
from install_check import ADMIN, ROOT, Check, free_port  # noqa: E402

REPO = "MichelePolo/LLMEnterpriseGateway"
PROVIDER_KEY = "lgw-guide-check-provider-key-0123456789"
OIDC_SECRET = "lgw-guide-check-oidc-client-secret-0123456789"
MCP_KEY = "lgw-guide-check-mcp-credential-0123456789"
MODEL = "guide-model"
# A model without tools and without its own context, loaded with the server default.
CHAT_MODEL = "guide-chat"
MODEL_CONTEXT = 65536
DEFAULT_CONTEXT = 32768
# What in-locale.md has the person set with OLLAMA_CONTEXT_LENGTH.
RAISED_CONTEXT = 65536
MAX_CONTEXT = 131072
# The pages run in this order: a new installation, then the work of the days after.
# in-locale.md comes after provider.md: its check of Ollama runs whenever, its context goes
# to the provider.
PAGES = ["installazione.md", "primo-avvio.md", "provider.md", "in-locale.md",
         "chiavi-e-client.md", "cli.md", "accesso.md", "listini-e-budget.md", "guardrail.md",
         "versioni.md", "mcp.md", "url-pubblico-e-tls.md", "aggiornamento.md", "diagnosi.md", "backup-e-ripristino.md", "disinstallazione.md"]
# The markers whose block the script replaces with its own values.
REPLACED = {"scelte", "ollama", "provider", "prezzi", "versione", "nuove-scelte", "cli",
            "mcp", "approvati"}


class Releases(http.server.ThreadingHTTPServer):
    """The releases of a public repository on GitHub: the direct link of a file, which the
    guide uses, and the API that lgw uses (the release by tag as indented JSON, an asset
    by its API URL). Both redirect to another host for the file. Nothing needs a token."""

    def __init__(self):
        super().__init__(("127.0.0.1", 0), ReleaseHandler)
        self.files: dict[str, bytes] = {}
        self.seen: list[tuple[str, str]] = []

    @property
    def base(self) -> str:
        return f"http://127.0.0.1:{self.server_address[1]}"


class ReleaseHandler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send(self, status: int, body: bytes = b"", headers: dict | None = None):
        self.send_response(status)
        for key, value in (headers or {}).items():
            self.send_header(key, value)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        server: Releases = self.server  # type: ignore[assignment]
        server.seen.append((self.path, self.headers.get("Authorization", "")))
        names = sorted(server.files)
        other = server.base.replace("127.0.0.1", "localhost")
        if self.path.startswith("/download/"):
            name = self.path.removeprefix("/download/")
            return self.send(200, server.files[name]) if name in server.files else self.send(404)
        direct = f"/{REPO}/releases/download/v"
        if self.path.startswith(direct):
            name = self.path.removeprefix(direct).partition("/")[2]
            if name not in server.files:
                return self.send(404)
            return self.send(302, headers={"Location": f"{other}/download/{name}"})
        prefix = f"/repos/{REPO}/releases/"
        if self.path.startswith(prefix + "tags/v"):
            assets = [{"url": f"{server.base}{prefix}assets/{100 + i}", "id": 100 + i,
                       "name": name, "label": None, "uploader": {"login": "bot"},
                       "browser_download_url": f"https://example.test/{name}"}
                      for i, name in enumerate(names)]
            release = {"url": f"{server.base}{prefix}1", "id": 1, "name": "release",
                       "tag_name": self.path.removeprefix(prefix + "tags/"), "assets": assets}
            return self.send(200, json.dumps(release, indent=2).encode(),
                             {"Content-Type": "application/json"})
        if self.path.startswith(prefix + "assets/"):
            if self.headers.get("Accept") != "application/octet-stream":
                return self.send(415)
            name = names[int(self.path.removeprefix(prefix + "assets/")) - 100]
            return self.send(302, headers={"Location": f"{other}/download/{name}"})
        self.send(404)


class Provider(http.server.ThreadingHTTPServer):
    """An Ollama server: its own API, which the provider test reads, and the OpenAI one,
    which the nodes use for chat, answering "ok"."""

    def __init__(self):
        super().__init__(("127.0.0.1", 0), ProviderHandler)
        self.daemon_threads = True
        self.keys: list[str] = []


# What `/api/show` says of each model: capabilities, the model file, the trained maximum.
SHOW = {
    MODEL: {"capabilities": ["completion", "tools"], "parameters": f"num_ctx {MODEL_CONTEXT}",
            "model_info": {"llama.context_length": MAX_CONTEXT}},
    CHAT_MODEL: {"capabilities": ["completion"], "parameters": "",
                 "model_info": {"llama.context_length": MAX_CONTEXT}},
}


class ProviderHandler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def answer(self, body: dict, status: int = 200):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self.server.keys.append(self.headers.get("Authorization", ""))  # type: ignore[attr-defined]
        if self.path == "/api/version":
            return self.answer({"version": "0.40.22"})
        if self.path == "/api/tags":
            return self.answer({"models": [
                {"name": name, "model": name,
                 "details": {"parameter_size": "7B", "quantization_level": "Q4_K_M"}}
                for name in SHOW]})
        if self.path == "/api/ps":
            return self.answer({"models": [{"name": CHAT_MODEL, "model": CHAT_MODEL,
                                            "context_length": DEFAULT_CONTEXT}]})
        if self.path == "/v1/models":
            return self.answer({"object": "list",
                                "data": [{"id": name, "object": "model"} for name in SHOW]})
        self.answer({"error": "not found"}, 404)

    def do_POST(self):
        self.server.keys.append(self.headers.get("Authorization", ""))  # type: ignore[attr-defined]
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        if self.path == "/api/show":
            name = json.loads(body or b"{}").get("model")
            return self.answer(SHOW[name]) if name in SHOW else self.answer({"error": "not found"}, 404)
        self.answer({"id": "chatcmpl-guide", "object": "chat.completion", "created": 0,
                     "model": MODEL, "choices": [{"index": 0, "finish_reason": "stop",
                     "message": {"role": "assistant", "content": "ok"}}],
                     "usage": {"prompt_tokens": 5, "completion_tokens": 1, "total_tokens": 6}})


class McpHandler(ProviderHandler):
    """An MCP server of the 2026-07-28 protocol with two tools; it wants its credential."""

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"{}")
        self.server.seen.append(body.get("method"))  # type: ignore[attr-defined]
        if self.headers.get("Authorization") != f"Bearer {MCP_KEY}":
            return self.answer({"error": "unauthorized"}, 401)
        result = {
            "server/discover": {"supportedVersions": ["2026-07-28"], "capabilities": {"tools": {}}},
            "tools/list": {"tools": [
                {"name": name, "description": f"Prova: {name}.", "inputSchema": {"type": "object"},
                 "annotations": {"readOnlyHint": name == "leggi"}} for name in ("cancella", "leggi")]},
        }.get(body.get("method"))
        reply = {"jsonrpc": "2.0", "id": body.get("id")}
        if result is None:
            return self.answer({**reply, "error": {"code": -32601, "message": "Method not found"}}, 404)
        self.answer({**reply, "result": {**result, "resultType": "complete"}})


def blocks(page: pathlib.Path) -> list[tuple[str | None, str]]:
    """The `sh` blocks of a page, each with the name of its `<!-- prova: ... -->` marker."""
    found, marker, lines, inside = [], None, [], False
    for line in page.read_text().splitlines():
        if inside:
            if line.startswith("```"):
                found.append((marker, "\n".join(lines) + "\n"))
                marker, lines, inside = None, [], False
            else:
                lines.append(line)
        elif line.startswith("```sh"):
            inside = True
        elif m := re.fullmatch(r"<!-- prova: ([a-z-]+) -->", line.strip()):
            marker = m.group(1)
        elif line.strip():
            marker = None
    return found


class Guide(Check):
    def __init__(self, cp_image: str, gw_image: str):
        super().__init__(cp_image, gw_image)
        self.releases = Releases()
        self.provider = Provider()
        self.mcp = http.server.ThreadingHTTPServer(("127.0.0.1", 0), McpHandler)
        self.mcp.seen = []  # type: ignore[attr-defined]
        for server in (self.releases, self.provider, self.mcp):
            threading.Thread(target=server.serve_forever, daemon=True).start()
        self.home = self.tmp / "home"
        self.target = "guide-check"
        self.build_env = {"LGW_RELEASES_URL": f"{self.releases.base}/repos/{REPO}/releases"}
        self.version = ""
        self.port = 0
        # The port of the public URL after reconfigure (url-pubblico-e-tls.md).
        self.new_port = 0
        self.named: dict[str, str] = {}

    def replacement(self, marker: str) -> str:
        """The answers of the person at the stop points, in place of the examples."""
        if marker == "scelte":
            return ("mkdir -p ~/lgw-guida ~/lgw-input\nchmod 700 ~/lgw-input\n"
                    "cat > ~/lgw-guida/scelte.env <<'EOF'\n"
                    f"LGW_VERSION={self.version}\nLGW_DIR={self.dir}\n"
                    f"LGW_URL=http://127.0.0.1:{self.port}\nLGW_TLS=off\n"
                    f"LGW_ADMIN_EMAIL={ADMIN}\nLGW_EXTRA=\nEOF\n")
        if marker == "ollama":
            port = self.provider.server_address[1]
            return ("mkdir -p ~/lgw-guida\ncat > ~/lgw-guida/ollama.env <<'EOF'\n"
                    f'OLLAMA_URL="http://127.0.0.1:{port}"\nEOF\n')
        if marker == "cli":
            # Pi needs nothing installed for lgw client to write its launcher.
            return "cat > ~/lgw-guida/cli.env <<'EOF'\nCLI=\"pi\"\nEOF\n"
        if marker == "provider":
            port = self.provider.server_address[1]
            return ("cat > ~/lgw-guida/provider.env <<'EOF'\n"
                    'PROVIDER="finto"\nFAMILY="ollama"\nNAME="Ollama finto"\n'
                    f'BASE_URL="http://127.0.0.1:{port}"\nON_PREMISES=""\n'
                    f'ALLOW_HOST="127.0.0.1"\nALLOW_PORT="{port}"\nMODELS="{MODEL}"\nEOF\n')
        if marker == "mcp":
            port = self.mcp.server_address[1]
            return ("cat > ~/lgw-guida/mcp.env <<'EOF'\n"
                    f'MCP_NAME="attrezzi"\nMCP_URL="http://127.0.0.1:{port}/mcp"\n'
                    f'MCP_ON_PREMISES="true"\nMCP_ALLOW_HOST="127.0.0.1"\nMCP_ALLOW_PORT="{port}"\nEOF\n')
        if marker == "approvati":
            return "echo 'tool leggi' > ~/lgw-guida/mcp-approvati.txt\n"
        if marker == "prezzi":
            return f"cat > ~/lgw-guida/prezzi.txt <<'EOF'\n{MODEL}  1.5  6\nEOF\n"
        if marker == "nuove-scelte":
            # Another port, still without TLS: Caddy moves there with a reload.
            return ("cat > ~/lgw-guida/nuove-scelte.env <<'EOF'\n"
                    f'NEW_URL=http://127.0.0.1:{self.new_port}\nNEW_TLS=off\n'
                    'NEW_TLS_EXTRA=""\nEOF\n')
        if marker == "versione":
            # The same version: upgrade runs, finds the node up to date, and does nothing.
            return (f"sed -i 's/^LGW_VERSION=.*/LGW_VERSION={self.version}/' "
                    "~/lgw-guida/scelte.env\n")
        raise RuntimeError(f"no replacement for the marker {marker!r}")

    def run_block(self, page: str, number: int, marker: str | None, script: str) -> str:
        label = f"{page}, blocco {number}{f' ({marker})' if marker else ''}"
        if marker == "salta":
            print(f"  --  {label}: saltato")
            return ""
        if marker in REPLACED:
            script = self.replacement(marker)
        # The only change to a block: GitHub is the fake one.
        script = script.replace("https://github.com/", f"{self.releases.base}/")
        env = {"HOME": str(self.home), "PATH": os.environ["PATH"], "LANG": "C.UTF-8"}
        done = subprocess.run(["bash", "-euo", "pipefail", "-c", script], env=env,
                              cwd=self.home, capture_output=True, text=True, timeout=900)
        self.outputs.append(done.stdout + done.stderr)
        if marker:
            self.named[marker] = done.stdout
        if marker == "conferma":
            ok = done.returncode == 3 and '"confirmation.required"' in done.stdout
            self.check(ok, f"{label}: esce con 3, confirmation.required, e non fa nulla")
        else:
            ok = done.returncode == 0
            self.check(ok, f"{label}: esce con 0")
        if not ok:
            print("\n".join(f"       | {line}" for line in
                            (done.stdout + done.stderr).strip().splitlines()[-25:]))
            raise RuntimeError(f"{page}, block {number} failed")
        return done.stdout

    def read(self, name: str) -> str:
        return (self.home / "lgw-guida" / name).read_text().strip()

    def propagated(self):
        """What provider.md says of the propagation: two nodes registered, one per slot,
        but only the running one is active, and it applies the configuration within
        seconds."""
        path = f"/organizations/{self.read('org')}/config/propagation"
        body: dict = {}
        for _ in range(30):
            _, report = self.run_lgw("api", "GET", path)
            body = report.get("result", {}).get("body", {})
            if body.get("nodes_applied", 0) >= 1:
                break
            time.sleep(1)
        self.check(body.get("nodes_total") == 1 and body.get("nodes_applied") == 1,
                   f"propagazione: 1 nodo attivo su 1, quello acceso ({body})")

    def reconfigured(self, page: list[str]):
        """What url-pubblico-e-tls.md promises of reconfigure: the plan first, then the
        new URL served by Caddy, the control plane on it, gateway_url along, the warning
        for the identity provider of accesso.md, and scelte.env following. `page` holds
        the outputs of its blocks: other pages have plans too."""
        new_url = f"http://127.0.0.1:{self.new_port}"
        plan = json.loads(next((o for o in page if '"command":"reconfigure"' in o
                                and '"confirmation.required"' in o), "{}"))
        lines = plan.get("error", {}).get("details", {}).get("plan", [])
        self.check(any(f"→ {new_url}" in line for line in lines)
                   and any(f"{self.port} → {self.new_port}" in line for line in lines),
                   "reconfigure senza conferma: il piano dice URL e porte prima e dopo")
        done = json.loads(self.named.get("riconfigura") or "{}")
        if self.validator:
            errors = [e.message for e in self.validator.iter_errors(done)]
            self.check(not errors, f"lgw reconfigure: l'uscita rispetta lo schema {errors[:1]}")
        redirect = f"{new_url}/admin/v1/auth/callback"
        self.check(done.get("ok") is True and done.get("changed") is True
                   and done.get("result") == {
                       "public_url": new_url, "tls": "off", "public_ports": [self.new_port],
                       "gateway_url_updated": True, "oidc_redirect_uri": redirect},
                   f"reconfigure con la conferma: URL e porta nuovi, gateway_url dietro ({done.get('result')})")
        warnings = {w["code"]: w["message"] for w in done.get("warnings", [])}
        self.check(redirect in warnings.get("oidc.redirect_uri_changed", ""),
                   "l'avviso per l'identity provider, con il redirect URI nuovo")
        state = json.loads((self.dir / "state.json").read_text())
        self.check(state["options"]["public_url"] == new_url
                   and state["ports"]["public"] == [self.new_port],
                   "state.json registra URL e porta nuovi")
        _, idps = self.run_lgw("api", "GET", f"/organizations/{self.read('org')}/identity-providers")
        data = idps.get("result", {}).get("body", {}).get("data", [])
        self.check(bool(data) and all(i.get("redirect_uri") == redirect for i in data),
                   "il piano di controllo è ripartito con l'URL nuovo")
        with socket.socket() as s:
            s.settimeout(2)
            old_closed = s.connect_ex(("127.0.0.1", self.port)) != 0
        self.check(old_closed and page[-1].strip() == "200",
                   "Caddy lascia la porta vecchia e la console risponde sull'URL nuovo")
        choices = (self.home / "lgw-guida" / "scelte.env").read_text()
        self.check(f"LGW_URL={new_url}\n" in choices
                   and not (self.home / "lgw-guida" / "nuove-scelte.env").exists(),
                   "scelte.env segue l'installazione")

    def diagnosed(self):
        """What diagnosi.md promises of lgw diagnose, after the requests of the pages
        before: the Admin API read, the node of the active slot just seen, the
        configuration applied, the requests of the last hour, and nothing to look at."""
        report = json.loads(self.named.get("diagnosi") or "{}")
        self.check(report.get("ok") is True, "diagnosi.md: lgw diagnose risponde")
        # As for status: a service just restarted can stay `starting` for half a minute,
        # and a configuration just changed takes seconds to reach the node.
        for _ in range(45):
            if not report.get("warnings"):
                break
            time.sleep(1)
            _, report = self.run_lgw("diagnose")
        result = report.get("result") or {}
        orgs = result.get("organizations") or []
        active = [n for n in result.get("nodes") or [] if n.get("active_slot")]
        # Seen 0 seconds ago is the freshest: not a missing value.
        seen = active[0].get("seconds_since_seen") if len(active) == 1 else None
        self.check(report.get("ok") is True and result.get("admin_api") == "available"
                   and seen is not None and seen <= 90
                   # The node of the slot just stopped counts for 90 seconds after it
                   # was last seen (ConfigPropagation): one or two nodes, all applied.
                   and any(o["config"]["nodes_applied"] == o["config"]["nodes_total"] >= 1
                           for o in orgs)
                   and any(u["requests"] > 0 for o in orgs for u in o["usage"])
                   and not report.get("warnings"),
                   f"diagnosi.md: lo stato in un documento, senza avvisi ({report.get('warnings')}, "
                   f"nodi attivi {active}, configurazione {[o['config'] for o in orgs]}, "
                   f"consumi {[o['usage'] for o in orgs]})")
        if self.validator:
            errors = [e.message for e in self.validator.iter_errors(report)]
            self.check(not errors, f"lgw diagnose: l'uscita rispetta lo schema {errors[:1]}")

    def verified(self):
        """What aggiornamento.md promises of lgw verify, before and after the upgrade:
        every model answers on the premises, with its receipt; the first outcome is
        saved with mode 600, and the second has it as reference and is the same."""
        before = json.loads(self.named.get("verifica-prima") or "{}")
        after = json.loads(self.named.get("verifica-dopo") or "{}")
        first, second = before.get("result") or {}, after.get("result") or {}

        def codes(report: dict) -> list[str]:
            return [w["code"] for w in report.get("warnings") or []]

        models = first.get("models") or []
        self.check(before.get("ok") is True and codes(before) == ["verify.no_baseline"]
                   and len(models) > 0
                   and all(m["request"]["status"] == "success"
                           and (m["receipt"] or {}).get("local") is True for m in models),
                   f"aggiornamento.md: lgw verify prima, ogni modello risponde in casa, "
                   f"con la ricevuta ({codes(before)}, {[m['request'] for m in models]})")
        saved = pathlib.Path(first.get("saved_to") or "/nonexistent")
        self.check(saved.is_relative_to(self.dir / "verify") and saved.exists()
                   and saved.stat().st_mode & 0o777 == 0o600,
                   "l'esito della verifica salvato in verify/, con permessi 600")
        compared = [m["comparison"]["status"] for m in second.get("models") or []]
        self.check(after.get("ok") is True and not after.get("warnings")
                   and (second.get("baseline") or {}).get("file") == first.get("saved_to")
                   and len(compared) == len(models) and set(compared) == {"same"},
                   f"aggiornamento.md: lgw verify dopo, uguale al riferimento "
                   f"({codes(after)}, {compared})")
        if self.validator:
            for report in (before, after):
                errors = [e.message for e in self.validator.iter_errors(report)]
                self.check(not errors, f"lgw verify: l'uscita rispetta lo schema {errors[:1]}")

    def installed(self, out: dict[str, list[str]]):
        """What the pages before the uninstallation promise, while the installation is
        there."""
        print("Quello che le pagine promettono")
        seen = self.releases.seen
        direct = {path.rsplit("/", 1)[1] for path, _ in seen
                  if path.startswith(f"/{REPO}/releases/download/")}
        stored = {path.removeprefix("/download/") for path, _ in seen
                  if path.startswith("/download/")}
        self.check(direct == stored == set(self.releases.files) and not any(a for _, a in seen),
                   "lgw e la guida dai link diretti del rilascio, con il rinvio, senza token")
        unpacked = self.home / "lgw-guida" / f"guida-{self.version}"
        self.check("guida.tar.gz: OK" in "".join(out["installazione.md"])
                   and (unpacked / "INSTALL.md").exists()
                   and len(list((unpacked / "docs/install").glob("*.md")))
                   == len(list((ROOT / "docs/install").glob("*.md"))),
                   "la guida della versione scaricata con lgw, verificata ed estratta")
        state = json.loads((self.dir / "state.json").read_text())
        self.check(state["version"] == self.version and state["setup_completed"],
                   f"installata la {self.version}, primo avvio fatto")
        self.check(self.read("org").startswith("org_") and self.read("project").startswith("prj_"),
                   "ID di organizzazione e progetto nei file della guida")
        self.check(f"Bearer {PROVIDER_KEY}" in self.provider.keys,
                   "la chiave del provider arriva al provider dal file della persona")
        self.check('"ok":true' in "".join(out["provider.md"]), "la prova di connessione riesce")
        catalog = "".join(out["provider.md"])
        self.check(f"{MODEL}  strumenti=true immagini=false ragionamento=false contesto={MODEL_CONTEXT} massimo={MAX_CONTEXT} dimensione=7B fuori=-" in catalog
                   and f"{CHAT_MODEL}  strumenti=false" in catalog
                   and f"contesto predefinito del server: {DEFAULT_CONTEXT}" in catalog,
                   "il catalogo della prova, un modello per riga, con il contesto predefinito")
        org, provider = self.read("org"), self.read("provider-finto")
        _, dep = self.run_lgw("api", "GET", f"/organizations/{org}/providers/{provider}"
                              f"/deployments/{self.read(f'deployment-{MODEL}')}")
        caps = dep.get("result", {}).get("body", {}).get("capabilities", {})
        self.check(caps.get("tools") is True and caps.get("context_window") == MODEL_CONTEXT
                   and caps.get("max_context_window") == MAX_CONTEXT,
                   f"il deployment ha le capacità del catalogo ({caps})")
        self.check(out["provider.md"][-2].strip() == str(DEFAULT_CONTEXT),
                   "provider.md porta nel provider il contesto predefinito che la prova ha visto")
        local = "".join(out["in-locale.md"])
        self.check(re.search(r'"version": *"0\.40\.22"', local) is not None
                   and re.search(rf'"name": *"{MODEL}"', local) is not None,
                   "in-locale.md trova Ollama e i suoi modelli all'indirizzo di ollama.env")
        _, prov = self.run_lgw("api", "GET", f"/organizations/{org}/providers/{provider}")
        default = prov.get("result", {}).get("body", {}).get("default_context_window")
        self.check(default == RAISED_CONTEXT,
                   f"in-locale.md porta nel provider il contesto alzato dalla persona ({default})")
        client = json.loads(self.named.get("lanciatore") or "{}")
        result = client.get("result", {})
        launcher = pathlib.Path(result.get("launcher", "/nonexistent"))
        self.check(client.get("ok") is True and result.get("cli") == "pi"
                   and [m["name"] for m in result.get("models", [])] == [MODEL]
                   and launcher.is_relative_to(self.home) and launcher.exists()
                   and launcher.stat().st_mode & 0o777 == 0o700,
                   f"cli.md: il lanciatore di Pi, con il solo modello con gli strumenti ({result.get('models')})")
        if self.validator:
            errors = [e.message for e in self.validator.iter_errors(client)]
            self.check(not errors, f"lgw client: l'uscita rispetta lo schema {errors[:1]}")
        answer = "".join(out["chiavi-e-client.md"])
        self.check("HTTP 200" in answer and '"content":"ok"' in answer,
                   "la prima richiesta attraverso l'URL pubblico riceve la risposta")
        if "HTTP 200" not in answer:
            print("\n".join(f"       | {line}" for line in answer.strip().splitlines()[-6:]))
        self.check('"Google"' in out["accesso.md"][-1],
                   "l'identity provider è sulla pagina di accesso")
        prices = out["listini-e-budget.md"][-1].replace(" ", "")
        deployment = self.read(f"deployment-{MODEL}")
        self.check(f'"deployment_id":"{deployment}"' in prices
                   and '"input_per_mtok":"1.5"' in prices
                   and re.search(r'"amount":"50(\.0+)?","currency":"EUR"', prices) is not None,
                   "listino del modello in EUR e budget dell'organizzazione")
        blocked, preview = out["guardrail.md"][-2:]
        self.check("HTTP 400" in blocked and '"guardrail_blocked"' in blocked
                   and "org/segreti" in blocked,
                   "guardrail.md: la richiesta con un segreto si ferma, e dice quale regola")
        self.check([m["rule"] for m in json.loads(preview)["guardrails"]["matches"]]
                   == ["iban-e-carte"],
                   "guardrail.md: l'anteprima mostra la regola che scatta")
        # The last change is the guardrails of the page before: back without them, then again with.
        self.check('"action":"created"' in self.named.get("confronto", "")
                   and '"resource_type":"guardrails"' in self.named.get("confronto", ""),
                   "versioni.md: il confronto mostra i guardrail appena messi")
        plan = json.loads(self.named.get("piano") or "{}")
        self.check(plan.get("valid") is True and plan.get("new_version") is None
                   and [(p["action"], p["resource_type"]) for p in plan.get("protections", [])]
                   == [("deleted", "guardrails")],
                   "versioni.md: il piano mette i guardrail tolti fra le protezioni")
        back, again = (self.named.get(n, "").strip() for n in ("ritorno", "annulla"))
        self.check(back == str(plan.get("current_version", 0) + 1) and again == str(int(back or 0) + 1),
                   f"versioni.md: il ritorno e il suo annullamento sono versioni nuove ({back}, {again})")
        catalog = self.named.get("catalogo", "")
        self.check('"ok":true' in catalog and "tool leggi (new)" in catalog
                   and "tool cancella (new)" in catalog and '"readOnlyHint":true' in catalog,
                   "mcp.md: il catalogo del server, con la definizione di ogni strumento")
        listed, _, status = self.named.get("strumenti", "").strip().rpartition("\n")
        names = [t["name"] for t in json.loads(listed)["result"]["tools"]] if status == "HTTP 200" else []
        self.check(names == ["leggi"] and "tools/call" not in self.mcp.seen,
                   f"mcp.md: dall'URL pubblico si vede solo lo strumento approvato ({status}, {names})")
        reload = json.loads(self.named.get("ricarica") or "{}")
        self.check(reload.get("ok") is True
                   and reload.get("result") == {"certificate_changed": False},
                   "lgw reload fa rileggere la configurazione a Caddy, senza certificati")
        self.reconfigured(out["url-pubblico-e-tls.md"])
        self.check(self.named.get("proxy", "").strip() == "200",
                   "l'indirizzo del gateway si cambia con le impostazioni")
        upgrade = json.loads(out["aggiornamento.md"][2])
        self.check(upgrade["ok"] and not upgrade["changed"],
                   "upgrade alla versione installata non fa nulla")
        self.verified()
        self.diagnosed()
        kept = self.home / "lgw-guida" / "backup"
        self.check(kept.exists() and pathlib.Path(kept.read_text().strip()).stat().st_mode
                   & 0o777 == 0o600, "il backup della guida, con permessi 600, ricordato")
        restored = json.loads(out["backup-e-ripristino.md"][3])
        self.check(restored["ok"] and restored["result"]["file"] == kept.read_text().strip()
                   and "safety_backup" in restored["result"],
                   "ripristinato il backup della guida, con la copia di sicurezza")
        # Bifrost checks its own health every 30 seconds: `starting` until then, as
        # INSTALL.md says.
        for _ in range(45):
            _, status = self.run_lgw("status")
            off = "b" if status["result"]["active_slot"] == "a" else "a"
            states = {s["name"]: s["state"] for s in status["result"]["services"]}
            ok = all(state in (("missing", "stopped") if name.endswith(f"-{off}")
                               else ("running",)) for name, state in states.items())
            if ok or "starting" not in states.values():
                break
            time.sleep(1)
        self.check(ok, f"status: i servizi running, tranne lo slot spento ({states})")
        self.no_secret_outside("prima di disinstallare")

    def start(self):
        """Registry, images, lgw and the fake GitHub, ports, and the files the person
        writes in ~/lgw-input/: what the pages need before the first one."""
        self.version = subprocess.run(
            ["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=ROOT,
            capture_output=True, text=True, check=True)
        self.version = next(p["version"] for p in json.loads(self.version.stdout)["packages"]
                            if p["name"] == "lgw-cli")
        self.prepare()
        binary = pathlib.Path(self.lgw).read_bytes()
        guide, errors = bundle(self.version, REPO)
        self.check(not errors, f"il pacchetto della guida si costruisce {errors[:1]}")
        self.releases.files = {
            "lgw": binary, GUIDE: guide,
            "SHA256SUMS": (f"{hashlib.sha256(binary).hexdigest()}  lgw\n"
                           f"{hashlib.sha256(guide).hexdigest()}  {GUIDE}\n").encode()}
        self.port = free_port()
        self.new_port = free_port()
        while self.new_port == self.port:
            self.new_port = free_port()
        (self.home / "lgw-input").mkdir(parents=True, mode=0o700)
        for name, value in (("finto-key", PROVIDER_KEY), ("mcp-attrezzi-key", MCP_KEY),
                            ("oidc-client-secret", OIDC_SECRET)):
            path = self.home / "lgw-input" / name
            path.write_text(value + "\n")
            path.chmod(0o600)

    def page(self, page: str) -> list[str]:
        """Runs the blocks of `page` in order; returns their outputs."""
        print(f"Pagina {page}")
        found = blocks(ROOT / "docs/install" / page)
        self.check(bool(found), f"{page} ha dei blocchi sh")
        out = [self.run_block(page, i + 1, marker, script)
               for i, (marker, script) in enumerate(found)]
        if page == "provider.md":
            self.propagated()
        return out

    def run(self) -> bool:
        self.start()
        out: dict[str, list[str]] = {}
        for page in PAGES:
            if page == "disinstallazione.md":
                self.installed(out)
            out[page] = self.page(page)

        print("Dopo la disinstallazione")
        kept, purged = (json.loads(o) for o in (out["disinstallazione.md"][0],
                                                 out["disinstallazione.md"][2]))
        self.check(kept["result"]["data_removed"] is False and purged["result"]["data_removed"],
                   "prima i dati restano, poi la conferma toglie tutto")
        self.check(self.dir.is_dir() and not any(self.dir.iterdir()),
                   "la cartella dell'installazione resta, vuota")
        for name, value in (("del provider", PROVIDER_KEY), ("del client OIDC", OIDC_SECRET),
                            ("del server MCP", MCP_KEY)):
            self.check(not any(value in o for o in self.outputs),
                       f"il segreto {name} non è mai nelle uscite dei comandi della guida")
        return not self.failures

    def close(self):
        self.releases.shutdown()
        self.provider.shutdown()
        self.mcp.shutdown()
        super().close()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--control-plane", default="lgw/control-plane:smoke")
    parser.add_argument("--gateway", default="lgw/gateway:smoke")
    args = parser.parse_args()
    check = Guide(args.control_plane, args.gateway)
    try:
        ok = check.run()
    except Exception as e:  # noqa: BLE001 - whatever breaks, the host is cleaned below
        check.failures.append(repr(e))
        print(f"  NO  {e!r}")
        ok = False
    try:
        if not ok:
            check.show_logs()
    finally:
        check.close()
    print("Tutto bene." if ok else f"Controlli falliti: {len(check.failures)}.")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
