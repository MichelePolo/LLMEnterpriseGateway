"""Prova dei limiti con due nodi e Valkey (fase 7.4, ADR-0042).

Uso: python3 deploy/dev/multinode_check.py [--store redis://127.0.0.1:6379] [--gateway PATH]

Serve il Valkey del profilo multinode:
    docker compose -f deploy/dev/compose.yaml --profile multinode up -d valkey

Lo script avvia un provider finto (un modello `fast` che risponde subito e uno `slow` che
tiene la richiesta aperta), scrive uno snapshot con due chiavi nuove e avvia due nodi su
quello snapshot, collegati allo stesso store. Poi controlla:

1. una raffica di 12 richieste contemporanee, 6 per nodo, su una chiave con 6 richieste
   al minuto: ne passano 6, anche se per entrambi i nodi è la prima richiesta della chiave;
2. 3 richieste lente, 2 sul primo nodo e 1 sul secondo, su una chiave con 3 richieste
   contemporanee: una quarta è rifiutata su tutti e due i nodi;
3. il primo nodo si spegne di colpo (SIGKILL): i suoi posti restano occupati finché i suoi
   lease non scadono, poi tornano liberi, entro 15 secondi.

Tutto vive in una cartella temporanea che lo script cancella alla fine; le chiavi dello
store scadono da sole. Le chiavi del gateway sono nuove a ogni esecuzione e restano in
memoria. Esce con 0 se tutti i controlli passano, 1 altrimenti.
Solo libreria standard.
"""
import argparse, datetime, hashlib, http.client, json, os, pathlib, secrets, shutil, signal
import socket, subprocess, sys, tempfile, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent

RATE_LIMIT = 6          # requests per minute of the first key
CONCURRENT_LIMIT = 3    # concurrent requests of the second key
LEASE_TTL = 15.0        # seconds, LEASE_TTL_MS of crates/gateway/src/counters.rs


class FakeProvider:
    """OpenAI-compatible provider: `fast` answers at once, `slow` after `slow_seconds`."""

    def __init__(self, slow_seconds: float):
        self.slow_seconds = slow_seconds
        self.stop = threading.Event()
        self.lock = threading.Lock()
        self.received = {"fast": 0, "slow": 0}
        provider = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers.get("content-length", 0))) or b"{}")
                model = body.get("model", "fast")
                with provider.lock:
                    provider.received[model] = provider.received.get(model, 0) + 1
                if model == "slow":
                    provider.stop.wait(provider.slow_seconds)
                answer = json.dumps({
                    "id": "chatcmpl-fake", "object": "chat.completion", "created": int(time.time()),
                    "model": model,
                    "choices": [{"index": 0, "message": {"role": "assistant", "content": "ok"},
                                 "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 5, "completion_tokens": 1, "total_tokens": 6},
                }).encode()
                try:
                    self.send_response(200)
                    self.send_header("content-type", "application/json")
                    self.send_header("content-length", str(len(answer)))
                    self.end_headers()
                    self.wfile.write(answer)
                except OSError:
                    pass  # the node that asked is gone

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def count(self, model: str) -> int:
        with self.lock:
            return self.received.get(model, 0)

    def close(self):
        self.stop.set()
        self.server.shutdown()


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def store_answers(url: str) -> bool:
    """PING on a redis:// URL without a password, enough for the development Valkey."""
    rest = url.split("://", 1)[1].split("/", 1)[0]
    host, _, port = rest.rpartition(":")
    try:
        with socket.create_connection((host or "127.0.0.1", int(port or 6379)), timeout=2) as s:
            s.sendall(b"*1\r\n$4\r\nPING\r\n")
            return s.recv(16).startswith(b"+PONG")
    except OSError:
        return False


def snapshot(provider_port: int, rate_key: str, conc_key: str) -> tuple[dict, str, str]:
    """The example snapshot with a fake provider, two models and two keys with limits."""
    doc = json.loads((ROOT / "spec/fixtures/snapshot/0.12/example.json").read_text())
    for field in ("secrets", "guardrails"):
        doc.pop(field, None)
    doc["installation"].pop("chat", None)
    doc["installation"].pop("egress_allowlist", None)
    doc["generated_at"] = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    provider = next(p for p in doc["providers"] if p["adapter"] == "openai_compatible")
    provider.pop("has_credential", None)
    provider.pop("extra_headers", None)
    provider["base_url"] = f"http://127.0.0.1:{provider_port}"
    doc["providers"] = [provider]
    base = next(d for d in doc["deployments"] if d["provider_id"] == provider["id"])
    doc["deployments"] = [
        {**base, "id": f"dep_fake{name}01", "upstream_model": name} for name in ("fast", "slow")
    ]
    route = doc["models"][0]["route"]
    doc["models"] = [
        {"name": name, "organization_id": provider["organization_id"],
         "route": {**route, "fallback_on": [], "max_attempts": 1,
                   "targets": [{"deployment_id": f"dep_fake{name}01", "priority": 0, "weight": 1}]}}
        for name in ("fast", "slow")
    ]
    template = doc["keys"][0]
    secrets_by_id = {}
    keys = []
    for key_id in (rate_key, conc_key):
        value = "lgw_check_" + secrets.token_urlsafe(24)
        secrets_by_id[key_id] = value
        keys.append({**template, "id": key_id,
                     "hash": "sha256:" + hashlib.sha256(value.encode()).hexdigest()})
    doc["keys"] = keys
    doc["prices"] = []
    org = template["organization_id"]
    doc["limits"] = [
        {"level": "key", "id": rate_key, "organization_id": org,
         "rate_limits": [{"metric": "requests", "limit": RATE_LIMIT, "window_seconds": 60}]},
        {"level": "key", "id": conc_key, "organization_id": org,
         "rate_limits": [{"metric": "concurrent_requests", "limit": CONCURRENT_LIMIT,
                          "window_seconds": 1}]},
    ]
    return doc, secrets_by_id[rate_key], secrets_by_id[conc_key]


class Node:
    def __init__(self, name: str, gateway: str, workdir: pathlib.Path, doc: dict, store: str):
        self.name = name
        self.port = free_port()
        home = workdir / name
        home.mkdir()
        (home / "snapshot.json").write_text(json.dumps(doc))
        self.log = open(home / "node.log", "wb")
        env = {
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            "GATEWAY_LISTEN": f"127.0.0.1:{self.port}",
            "GATEWAY_SNAPSHOT_PATH": str(home / "snapshot.json"),
            "GATEWAY_SPOOL_DIR": str(home / "events"),
            "GATEWAY_COUNTER_STORE_URL": store,
            # No proxy in front of these nodes: they stop at once.
            "GATEWAY_SHUTDOWN_DELAY_SECONDS": "0",
            "RUST_LOG": "info",
        }
        self.proc = subprocess.Popen([gateway], env=env, cwd=home, stdout=self.log,
                                     stderr=subprocess.STDOUT)

    def wait_ready(self, seconds: float = 20):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if self.proc.poll() is not None:
                raise RuntimeError(f"{self.name} è uscito con {self.proc.returncode}")
            try:
                c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=1)
                c.request("GET", "/readyz")
                if c.getresponse().status == 200:
                    return
            except OSError:
                pass
            time.sleep(0.2)
        raise RuntimeError(f"{self.name} non è pronto dopo {seconds} secondi")

    def chat(self, key: str, model: str, timeout: float = 120) -> int:
        """Status of one chat completion; 0 if the connection broke."""
        body = json.dumps({"model": model, "max_tokens": 5,
                           "messages": [{"role": "user", "content": "ping"}]})
        try:
            c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=timeout)
            c.request("POST", "/v1/chat/completions", body,
                      {"authorization": f"Bearer {key}", "content-type": "application/json"})
            r = c.getresponse()
            r.read()
            return r.status
        except OSError:
            return 0

    def kill(self):
        if self.proc.poll() is None:
            self.proc.send_signal(signal.SIGKILL)
            self.proc.wait()

    def stop(self):
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.kill()
        self.log.close()


class Report:
    def __init__(self):
        self.failed = 0

    def check(self, ok: bool, text: str):
        print(f"  [{'OK' if ok else 'NO'}] {text}")
        if not ok:
            self.failed += 1


def burst(nodes: list, key: str, per_node: int) -> list[tuple[str, int]]:
    """`per_node` requests on every node, all released at the same instant."""
    gate = threading.Barrier(len(nodes) * per_node)
    results = []
    lock = threading.Lock()

    def one(node):
        gate.wait()
        status = node.chat(key, "fast", timeout=30)
        with lock:
            results.append((node.name, status))

    threads = [threading.Thread(target=one, args=(n,)) for n in nodes for _ in range(per_node)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    return results


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--store", default="redis://127.0.0.1:6379")
    ap.add_argument("--gateway", default=str(ROOT / "target/debug/gateway"),
                    help="binario del nodo (default: la build di debug, rifatta se serve)")
    ap.add_argument("--no-build", action="store_true", help="non lanciare cargo build")
    ap.add_argument("--keep", action="store_true", help="tiene la cartella temporanea con i log")
    args = ap.parse_args()

    if not store_answers(args.store):
        print(f"Lo store {args.store} non risponde. Avvialo con:\n"
              "  docker compose -f deploy/dev/compose.yaml --profile multinode up -d valkey")
        return 1
    if not args.no_build and args.gateway == str(ROOT / "target/debug/gateway"):
        subprocess.run(["cargo", "build", "-q", "-p", "lgw-gateway", "--bin", "gateway"],
                       cwd=ROOT, check=True)

    run = secrets.token_hex(4)
    rate_key, conc_key = f"key_checkrate{run}", f"key_checkconc{run}"
    workdir = pathlib.Path(tempfile.mkdtemp(prefix="lgw-multinode-"))
    provider = FakeProvider(slow_seconds=90)
    nodes: list[Node] = []
    report = Report()
    try:
        doc, rate_secret, conc_secret = snapshot(provider.port, rate_key, conc_key)
        nodes = [Node(name, args.gateway, workdir, doc, args.store) for name in ("nodo-1", "nodo-2")]
        for n in nodes:
            n.wait_ready()
        n1, n2 = nodes
        print(f"Due nodi su {n1.port} e {n2.port}, store {args.store}, chiavi *{run}.")

        # A window must not end in the middle of the burst.
        second = time.time() % 60
        if second > 50:
            time.sleep(61 - second)

        print(f"\n1. Raffica: 12 richieste insieme, 6 per nodo, limite {RATE_LIMIT} al minuto")
        results = burst(nodes, rate_secret, per_node=6)
        admitted = [name for name, status in results if status == 200]
        refused = sum(1 for _, status in results if status == 429)
        other = [status for _, status in results if status not in (200, 429)]
        print(f"     passate {len(admitted)} (nodo-1 {admitted.count('nodo-1')}, "
              f"nodo-2 {admitted.count('nodo-2')}), rifiutate {refused}")
        report.check(len(admitted) == RATE_LIMIT, f"ne passano esattamente {RATE_LIMIT}")
        report.check(refused == 12 - RATE_LIMIT and not other, "le altre ricevono 429")
        report.check(provider.count("fast") == RATE_LIMIT, "al provider arrivano solo quelle passate")
        report.check(n2.chat(rate_secret, "fast") == 429 and n1.chat(rate_secret, "fast") == 429,
                     "dopo la raffica la finestra resta piena su tutti e due i nodi")

        print(f"\n2. Richieste contemporanee: limite {CONCURRENT_LIMIT} sulla somma dei nodi")
        slow = []
        for node in (n1, n1, n2):
            t = threading.Thread(target=node.chat, args=(conc_secret, "slow"), daemon=True)
            t.start()
            slow.append(t)
        end = time.monotonic() + 10
        while provider.count("slow") < 3 and time.monotonic() < end:
            time.sleep(0.05)
        report.check(provider.count("slow") == 3, "3 richieste lente in corso: 2 su nodo-1, 1 su nodo-2")
        report.check(n2.chat(conc_secret, "fast") == 429, "una quarta su nodo-2 riceve 429")
        report.check(n1.chat(conc_secret, "fast") == 429, "una quarta su nodo-1 riceve 429")

        print("\n3. nodo-1 si spegne di colpo con 2 richieste in corso")
        n1.kill()
        killed = time.monotonic()
        report.check(n2.chat(conc_secret, "fast") == 429,
                     "subito dopo i posti di nodo-1 sono ancora occupati dai suoi lease")
        freed = None
        while time.monotonic() - killed < LEASE_TTL + 10:
            if n2.chat(conc_secret, "fast") == 200:
                freed = time.monotonic() - killed
                break
            time.sleep(0.5)
        if freed is None:
            report.check(False, f"i posti tornano liberi entro {LEASE_TTL:.0f} secondi (mai tornati)")
        else:
            print(f"     liberi dopo {freed:.1f} secondi")
            report.check(freed <= LEASE_TTL + 1, f"i posti tornano liberi entro {LEASE_TTL:.0f} secondi")
        report.check(n2.proc.poll() is None, "nodo-2 è rimasto in piedi")
    finally:
        provider.close()
        for n in nodes:
            n.stop()
        if args.keep:
            print(f"\nLog e snapshot in {workdir}")
        else:
            shutil.rmtree(workdir, ignore_errors=True)

    print(f"\n{'Tutti i controlli passano.' if not report.failed else f'{report.failed} controlli non passano.'}")
    return 0 if not report.failed else 1


if __name__ == "__main__":
    sys.exit(main())
