"""Prova del gateway MCP (fase 9.3, ADR-0064).

Uso: python3 deploy/images/mcp_check.py --lgw FILE [--control-plane IMMAGINE]
     [--gateway IMMAGINE] [--cli claude-code] [--cli codex]

È il criterio d'uscita della 9.3 (docs/roadmap.md): un client usa lo strumento di un server
MCP attraverso il gateway, con la sua chiave e senza vedere la credenziale del server; uno
strumento vietato non compare e non si può chiamare; ogni chiamata è nel ledger. Servono le
immagini della prova di fumo (vedi smoke.py) e un lgw. Lo script:

1. avvia PostgreSQL, piano di controllo e nodo come smoke.py, con un modello finto che usa
   gli strumenti e due server MCP finti, uno del protocollo nuovo e uno del vecchio con una
   sessione: ognuno vuole la sua credenziale e ha tre strumenti;
2. registra i server, ne legge il catalogo da un nodo, approva due strumenti su tre e ne
   vieta uno con una policy;
3. con i due protocolli dei client, chiede l'elenco e chiama lo strumento permesso, quello
   vietato, quello non approvato e uno inventato;
4. controlla che cosa è arrivato ai server, che cosa ha visto il client e il ledger;
5. prepara i lanciatori di Claude Code e Codex con `lgw client --mcp-server`.

Con --cli (ripetibile) lancia anche la CLI vera, che deve essere installata: il modello finto
le chiede lo strumento, e nella risposta deve esserci la parola che sa solo il server MCP. La
CLI gira con una HOME sua: la configurazione della persona non si legge e non si tocca. Non fa
parte della CI, che non installa le CLI.

I segreti sono casuali e non vengono mai stampati. Alla fine toglie container e cartelle.
Esce con 0 se tutti i controlli passano, 1 altrimenti. Solo libreria standard.
"""
import argparse, datetime, http.client, http.server, json, os, pathlib, secrets, socket, subprocess
import sys, threading

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from receipt_check import MODEL, Receipts  # noqa: E402
from smoke import wait_for  # noqa: E402

NEW, OLD = "2026-07-28", "2025-11-25"
META = "io.modelcontextprotocol/"
ALLOWED, FORBIDDEN, HIDDEN = "leggi_parola", "cancella_parola", "strumento_nascosto"
POLICY = ('forbid (principal, action == Lgw::Action::"call_tool", resource)\n'
          f'  when {{ resource.name == "{FORBIDDEN}" }};')


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def setup(self):
        super().setup()
        self.connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)

    def log_message(self, *args):
        pass

    def body(self) -> dict:
        raw = self.rfile.read(int(self.headers.get("content-length", 0)))
        return json.loads(raw or b"{}")

    def reply(self, status: int, data: bytes = b"", kind: str = "application/json", **headers):
        self.send_response(status)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(data)))
        for name, value in headers.items():
            self.send_header(name.replace("_", "-"), value)
        self.end_headers()
        self.wfile.write(data)


class ToolModel(Handler):
    """An OpenAI-compatible model that asks for the allowed tool when it is offered, and then
    answers with what the tool said."""

    offered: list[str] = []

    def do_POST(self):
        body = self.body()
        names = [t["function"]["name"] for t in body.get("tools") or [] if t.get("type") == "function"]
        ToolModel.offered += [n for n in names if n not in ToolModel.offered]
        tool = next((n for n in names if n.endswith(ALLOWED)), None)
        results = [m for m in body["messages"] if m["role"] == "tool"]
        if results:
            message = {"content": f"Lo strumento dice: {json.dumps(results[-1]['content'])}"}
        elif tool:
            message = {"content": None, "tool_calls": [
                {"index": 0, "id": "call_1", "type": "function",
                 "function": {"name": tool, "arguments": '{"numero": 1}'}}]}
        else:
            message = {"content": "ok"}
        message["role"] = "assistant"
        reason = "tool_calls" if "tool_calls" in message else "stop"
        usage = {"prompt_tokens": 5, "completion_tokens": 1, "total_tokens": 6}
        base = {"id": "x", "created": 0, "model": "finto"}
        if not body.get("stream"):
            self.reply(200, json.dumps({**base, "object": "chat.completion", "usage": usage, "choices": [
                {"index": 0, "message": message, "finish_reason": reason}]}).encode())
            return
        base["object"] = "chat.completion.chunk"
        chunks = [{**base, "choices": [{"index": 0, "delta": message, "finish_reason": None}]},
                  {**base, "choices": [{"index": 0, "delta": {}, "finish_reason": reason}]},
                  {**base, "choices": [], "usage": usage}]
        text = "".join(f"data: {json.dumps(c)}\n\n" for c in chunks) + "data: [DONE]\n\n"
        self.reply(200, text.encode(), "text/event-stream")


def tool(name: str, read_only: bool) -> dict:
    return {"name": name, "description": f"Prova: {name.replace('_', ' ')}.",
            "inputSchema": {"type": "object", "properties": {"numero": {"type": "integer"}}},
            "annotations": {"readOnlyHint": read_only}}


class ToolServer:
    """A fake MCP server of one protocol. It refuses who does not send its credential, and
    remembers every request."""

    def __init__(self, name: str, protocol: str):
        self.name, self.protocol = name, protocol
        self.credential = f"credenziale-{secrets.token_hex(16)}"
        self.word = f"parola-{secrets.token_hex(8)}"
        self.seen: list[tuple[dict, dict]] = []
        self.id = ""
        server = self

        class Endpoint(Handler):
            def do_POST(self):
                server.answer(self)

            def do_DELETE(self):
                self.reply(204)

        self.http = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Endpoint)
        self.http.daemon_threads = True
        threading.Thread(target=self.http.serve_forever, daemon=True).start()

    @property
    def url(self) -> str:
        return f"http://127.0.0.1:{self.http.server_address[1]}/mcp"

    def calls(self) -> list[str]:
        return [b["params"]["name"] for _, b in self.seen if b.get("method") == "tools/call"]

    def answer(self, handler: Handler):
        body = handler.body()
        headers = {k.lower(): v for k, v in handler.headers.items()}
        self.seen.append((headers, body))
        method, session = body.get("method"), {}
        if headers.get("authorization") != f"Bearer {self.credential}":
            handler.reply(401)
            return
        if "id" not in body:
            handler.reply(202)
            return
        info, able = {"name": self.name, "version": "1"}, {"tools": {}}
        result = None
        if self.protocol == NEW and method == "server/discover":
            result = {"supportedVersions": [NEW], "capabilities": able, "_meta": {f"{META}serverInfo": info}}
        elif self.protocol == OLD and method == "initialize":
            result = {"protocolVersion": OLD, "capabilities": able, "serverInfo": info}
            session = {"mcp_session_id": secrets.token_hex(8)}
        elif self.protocol == OLD and method != "server/discover" and "mcp-session-id" not in headers:
            handler.reply(400)
            return
        elif method == "tools/list":
            result = {"tools": [tool(ALLOWED, True), tool(FORBIDDEN, False), tool(HIDDEN, True)]}
        elif method == "tools/call":
            result = {"content": [{"type": "text", "text": self.word}]}
        reply = {"jsonrpc": "2.0", "id": body["id"]}
        if result is None:
            reply["error"] = {"code": -32601, "message": "Method not found"}
        else:
            reply["result"] = {**result, "resultType": "complete"} if self.protocol == NEW else result
        handler.reply(200, json.dumps(reply).encode(), **session)


class Mcp(Receipts):
    provider_handler = ToolModel
    deployment = {"name": "finto", "upstream_model": "finto",
                  "capabilities": {"tools": True, "streaming_tools": True,
                                   "context_window": 200_000}}

    def __init__(self, cp_image: str, gw_image: str, lgw: pathlib.Path):
        super().__init__(cp_image, gw_image, lgw)
        self.servers = [ToolServer("nuovo", NEW), ToolServer("vecchio", OLD)]
        self.port = 0
        # Everything a client received: the credentials must never be in it.
        self.received: list[str] = []

    def rpc(self, server: str, protocol: str, method: str, params: dict | None = None):
        """A message to `/mcp/{server}` as a client of that protocol: status and document."""
        params = dict(params or {})
        headers = {"authorization": f"Bearer {self.key}", "content-type": "application/json",
                   "accept": "application/json, text/event-stream", "mcp-protocol-version": protocol}
        if protocol == NEW:
            params["_meta"] = {f"{META}protocolVersion": NEW, f"{META}clientCapabilities": {},
                               f"{META}clientInfo": {"name": "prova", "version": "1"}}
            headers["mcp-method"] = method
            if "name" in params:
                headers["mcp-name"] = params["name"]
        body = {"jsonrpc": "2.0", "id": 7, "method": method, "params": params}
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=40)
        try:
            conn.request("POST", f"/mcp/{server}", json.dumps(body), headers)
            resp = conn.getresponse()
            text = resp.read().decode()
            self.received.append(f"{resp.getheaders()}{text}")
            if resp.getheader("content-type", "").startswith("text/event-stream"):
                text = next(line[5:] for line in reversed(text.splitlines()) if line.startswith("data:"))
            return resp.status, json.loads(text or "null")
        finally:
            conn.close()

    def tools(self, server: str, protocol: str) -> list[str] | None:
        """The names of the list; `None` when the server is not there for the key."""
        status, answer = self.rpc(server, protocol, "tools/list")
        return [t["name"] for t in answer["result"]["tools"]] if status == 200 else None

    def client(self, home: pathlib.Path, cli: str, *servers: str) -> dict:
        """`lgw client` with a home of its own."""
        key = home / "key"
        if not key.exists():
            key.touch(0o600)
            key.write_text(self.key)
        options = [o for s in servers for o in ("--mcp-server", s)]
        done = subprocess.run(
            [self.lgw, "client", cli, "--json", "--key-file", key,
             "--url", f"http://127.0.0.1:{self.port}", *options],
            capture_output=True, text=True, timeout=120, env=self.environment(home))
        out = json.loads(done.stdout)
        errors = [e.message for e in self.validator.iter_errors(out)] if self.validator else []
        if errors:
            raise RuntimeError(f"lgw broke its contract: {errors[:1]}")
        return out

    @staticmethod
    def environment(home: pathlib.Path) -> dict[str, str]:
        return {"HOME": str(home), "PATH": f"{home}/.local/bin:{os.environ['PATH']}",
                "CODEX_HOME": str(home / ".codex"), "TERM": "dumb"}

    def run(self, clis: list[str]) -> bool:
        booted = self.boot()
        if not booted:
            return False
        _, self.cp_port, self.admin, self.org = booted
        self.model()
        _, self.port, _ = self.node("mcp", self.cp_port, self.admin)
        wait_for("the node to have the key", lambda: self.ask(self.port), 90)
        self.catalog()
        self.check_calls()
        self.check_ledger(4 * len(self.servers) * 2)
        self.check_launchers(clis)
        self.check_secrets()
        return not self.failures

    def catalog(self):
        print("Registrazione e catalogo")
        home = self.tmp / "senza"
        home.mkdir(mode=0o700)
        for s in self.servers:
            path = f"/organizations/{self.org}/mcp-servers"
            _, doc = self.call("POST", path, {
                "name": s.name, "url": s.url, "credential": s.credential,
                "on_premises": True, "all_projects": s.protocol == NEW})
            s.id = doc["id"]
            self.received.append(json.dumps(doc))
            _, doc = self.call("POST", f"{path}/{s.id}/catalog/read")
            read = doc["last_read"]
            self.check(read["ok"] and read["protocol"] == s.protocol and read["tested_from"] == "node"
                       and len(doc["elements"]) == 3,
                       f"{s.name}: catalogo letto da un nodo, protocollo {read.get('protocol')}, "
                       f"{len(doc['elements'])} strumenti")
            if s.protocol == NEW:
                wait_for("the server on the node", lambda s=s: self.tools(s.name, NEW) is not None, 60)
                self.check(self.tools(s.name, NEW) == [], f"{s.name}: prima dell'approvazione non si vede niente")
            else:
                self.check(self.tools(s.name, OLD) is None, f"{s.name}: senza il progetto risponde 404")
                out = self.client(home, "codex", s.name)
                self.check(out.get("error", {}).get("code") == "client.mcp_server_unknown",
                           f"{s.name}: lgw client lo rifiuta ({out.get('error', {}).get('code')})")
                headers, _ = self.call("GET", f"{path}/{s.id}")
                self.call("PATCH", f"{path}/{s.id}", {"all_projects": True},
                          {"if-match": headers["etag"], "content-type": "application/merge-patch+json"})
            self.call("POST", f"{path}/{s.id}/catalog/approve", {"items": [
                {k: e[k] for k in ("kind", "key", "digest")} for e in doc["elements"] if e["key"] != HIDDEN]})
            wait_for("the approved tools on the node",
                     lambda s=s: self.tools(s.name, NEW) and len(self.tools(s.name, NEW)) == 2, 60)
        self.check(True, "approvati due strumenti su tre: il client ne vede due")
        self.call("POST", f"/organizations/{self.org}/policies",
                  {"name": "Niente cancellazioni", "language": "cedar", "source": POLICY})
        wait_for("the policy on the node",
                 lambda: all(self.tools(s.name, NEW) == [ALLOWED] for s in self.servers), 60)
        self.check(True, "vietato uno con una policy: il client ne vede uno")

    def check_calls(self):
        print("Chiamate")
        for s in self.servers:
            for protocol in (NEW, OLD):
                label = f"client {protocol}, server {s.name}"
                self.check(self.tools(s.name, protocol) == [ALLOWED], f"{label}: elenco con il solo permesso")
                status, answer = self.rpc(s.name, protocol, "tools/call",
                                          {"name": ALLOWED, "arguments": {"numero": 1}})
                self.check(status == 200 and answer["result"]["content"][0]["text"] == s.word,
                           f"{label}: lo strumento risponde ({status})")
                refused = [self.rpc(s.name, protocol, "tools/call", {"name": n, "arguments": {}})
                           for n in (FORBIDDEN, HIDDEN, "strumento_inventato")]
                self.check(all(r == refused[0] for r in refused) and refused[0][1]["error"]["code"] == -32602,
                           f"{label}: vietato, non approvato e inventato hanno la stessa risposta")
            self.check(s.calls() == [ALLOWED] * 2, f"{s.name}: ha ricevuto solo le chiamate permesse")

    def ledger(self) -> list[dict]:
        since = datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(hours=1)
        _, page = self.call("GET", f"/usage/mcp-calls?limit=100&organization_id={self.org}"
                                   f"&from={since:%Y-%m-%dT%H:%M:%SZ}")
        return page["data"]

    def check_ledger(self, expected: int):
        print("Ledger")
        calls = wait_for("the calls in the ledger",
                         lambda: (c := self.ledger()) if len(self.ledger()) >= expected else None, 60)
        count = lambda **want: sum(all(c.get(k) == v for k, v in want.items()) for c in calls)  # noqa: E731
        self.check(len(calls) == expected and count(status="success", item=ALLOWED) == 4
                   and count(status="denied") == expected - 4,
                   f"{len(calls)} chiamate su {expected}: {count(status='success')} riuscite, "
                   f"{count(status='denied')} rifiutate")
        text = json.dumps(calls)
        self.check(not any(s.word in text for s in self.servers), "senza i risultati degli strumenti")

    def check_launchers(self, clis: list[str]):
        print("lgw client")
        names = [s.name for s in self.servers]
        for cli in ("claude-code", "codex"):
            home = self.tmp / cli
            home.mkdir(mode=0o700)
            out = self.client(home, cli, *names)
            if not out["ok"]:
                self.check(False, f"{cli}: {out['error']}")
                continue
            texts = [pathlib.Path(f["path"]).read_text() for f in out["result"]["files"]]
            self.check(out["result"]["mcp_servers"] == names and not any(self.key in t for t in texts),
                       f"{cli}: lanciatore con {' e '.join(names)}, senza la chiave nei file")
            if cli in clis:
                self.session(cli, home, out["result"]["launcher"])

    def session(self, cli: str, home: pathlib.Path, launcher: str):
        """A session of the real CLI: the model asks for the tool, the CLI calls it."""
        work = home / "lavoro"
        work.mkdir()
        (home / ".codex").mkdir()
        before = {s.name: len(s.calls()) for s in self.servers}
        recorded = len(self.ledger())
        ToolModel.offered = []
        prompt = "Leggi la parola con lo strumento e dimmela."
        args = {"claude-code": ["-p", prompt, "--allowedTools",
                                *(f"mcp__{s.name}__{ALLOWED}" for s in self.servers)],
                "codex": ["exec", "--skip-git-repo-check", prompt]}[cli]
        done = subprocess.run([launcher, *args], cwd=work, env=self.environment(home), text=True,
                              capture_output=True, stdin=subprocess.DEVNULL, timeout=180)
        self.received.append(done.stdout + done.stderr)
        called = [s for s in self.servers if len(s.calls()) > before[s.name]]
        ok = done.returncode == 0 and len(called) == 1 and called[0].word in done.stdout
        self.check(ok, f"{cli}: la CLI vera usa lo strumento e ne riporta la parola (uscita {done.returncode})")
        if not ok:
            print(f"--- {cli}\n{(done.stdout + done.stderr)[-3000:]}\nstrumenti offerti: {ToolModel.offered}")
            return
        offered = " ".join(ToolModel.offered)
        self.check(ALLOWED in offered and FORBIDDEN not in offered and HIDDEN not in offered,
                   f"{cli}: al modello arriva solo lo strumento permesso")
        wait_for("the call of the CLI in the ledger", lambda: len(self.ledger()) > recorded, 60)
        self.check(True, f"{cli}: la sua chiamata è nel ledger")

    def check_secrets(self):
        print("Credenziali")
        text = "\n".join(self.received)
        self.check(not any(s.credential in text for s in self.servers),
                   "nessun client ha ricevuto la credenziale di un server")
        sent = json.dumps([s.seen for s in self.servers])
        self.check(self.key not in sent, "nessun server ha ricevuto la chiave di un client")
        self.check(all(h.get("authorization") == f"Bearer {s.credential}" for s in self.servers for h, _ in s.seen),
                   "ogni server ha ricevuto la sua credenziale, e solo quella")

    def close(self):
        for s in self.servers:
            s.http.server_close()
        super().close()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--control-plane", default="lgw/control-plane:smoke")
    parser.add_argument("--gateway", default="lgw/gateway:smoke")
    parser.add_argument("--lgw", type=pathlib.Path, required=True, help="the lgw to configure the CLIs with")
    parser.add_argument("--cli", action="append", default=[], choices=("claude-code", "codex"),
                        help="run the real CLI too (it must be installed)")
    args = parser.parse_args()
    check = Mcp(args.control_plane, args.gateway, args.lgw)
    try:
        ok = check.run(args.cli)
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
