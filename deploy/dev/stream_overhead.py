"""Overhead del nodo, con e senza streaming (fase 7.6).

Uso: python3 deploy/dev/stream_overhead.py [--gateway PATH] [--no-build] [--json FILE]

Lo script avvia un provider finto OpenAI-compatibile in un processo suo e un nodo del
gateway (build di release) con uno snapshot locale che lo usa tramite l'adattatore nativo.
Poi manda le stesse richieste per due strade, alternandole: direttamente al provider e
attraverso il nodo. La differenza fra le due è l'overhead del nodo.

- **Senza streaming**: tempo della richiesta intera, in sequenza sulla stessa connessione.
- **Streaming cadenzato**: il provider manda un frammento ogni `--interval-ms`. Ogni
  frammento porta l'istante in cui il provider l'ha scritto (CLOCK_MONOTONIC, lo stesso
  per tutti i processi della macchina): il client misura quanto ci mette ad arrivare, e il
  tempo al primo frammento.
- **Streaming a raffica**: il provider manda `--burst-chunks` frammenti senza pause; il
  client conta i frammenti al secondo.

Il provider finto e il client sono in Python: con la raffica, il limite è il loro. Il nodo
gira senza esportatore OpenTelemetry e senza store dei contatori. Tutto vive in una
cartella temporanea, cancellata alla fine. Solo libreria standard.
"""
import argparse, datetime, hashlib, http.client, json, os, pathlib, secrets, shutil
import socket, statistics, subprocess, sys, tempfile, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent
MODELS = ("plain", "paced", "burst")


# --- The fake provider, in its own process --------------------------------------------

def serve_provider(paced_chunks: int, interval: float, burst_chunks: int) -> None:
    """OpenAI-compatible: `plain` answers at once, `paced` and `burst` stream timestamps."""

    connections = {"count": 0}

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def setup(self):
            super().setup()
            self.connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            connections["count"] += 1

        def do_GET(self):
            """How many connections the provider has accepted so far."""
            answer = str(connections["count"]).encode()
            self.send_response(200)
            self.send_header("content-length", str(len(answer)))
            self.end_headers()
            self.wfile.write(answer)

        def log_message(self, *args):
            pass

        def event(self, data: bytes) -> None:
            data = b"data: " + data + b"\n\n"
            self.wfile.write(b"%x\r\n%s\r\n" % (len(data), data))

        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers.get("content-length", 0))))
            model = body.get("model", "plain")
            usage = {"prompt_tokens": 5, "completion_tokens": 1, "total_tokens": 6}
            if not body.get("stream"):
                answer = json.dumps({
                    "id": "chatcmpl-fake", "object": "chat.completion", "created": int(time.time()),
                    "model": model,
                    "choices": [{"index": 0, "message": {"role": "assistant", "content": "ok"},
                                 "finish_reason": "stop"}],
                    "usage": usage,
                }).encode()
                self.send_response(200)
                self.send_header("content-type", "application/json")
                self.send_header("content-length", str(len(answer)))
                self.end_headers()
                self.wfile.write(answer)
                return
            self.send_response(200)
            self.send_header("content-type", "text/event-stream")
            self.send_header("transfer-encoding", "chunked")
            self.end_headers()
            count = paced_chunks if model == "paced" else burst_chunks

            def chunk(delta: dict, finish=None) -> bytes:
                return json.dumps({
                    "id": "chatcmpl-fake", "object": "chat.completion.chunk", "created": 0,
                    "model": model,
                    "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
                }).encode()

            for i in range(count):
                if model == "paced" and i:
                    time.sleep(interval)
                delta = {"content": f"{time.monotonic_ns()} "}
                if i == 0:
                    delta["role"] = "assistant"
                self.event(chunk(delta))
            self.event(chunk({}, "stop"))
            self.event(json.dumps({"id": "chatcmpl-fake", "object": "chat.completion.chunk",
                                   "created": 0, "model": model, "choices": [],
                                   "usage": {**usage, "completion_tokens": count}}).encode())
            self.event(b"[DONE]")
            self.wfile.write(b"0\r\n\r\n")

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    print(server.server_address[1], flush=True)
    server.serve_forever()


# --- Snapshot and node ----------------------------------------------------------------

def snapshot(provider_port: int) -> tuple[dict, str]:
    """The example snapshot with only the fake provider, its three models and one key."""
    doc = json.loads((ROOT / "spec/fixtures/snapshot/0.12/example.json").read_text())
    doc.pop("secrets", None)
    doc.pop("guardrails", None)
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
        {**base, "id": f"dep_fake{name}01", "upstream_model": name} for name in MODELS
    ]
    route = doc["models"][0]["route"]
    doc["models"] = [
        {"name": name, "organization_id": provider["organization_id"],
         "route": {**route, "fallback_on": [], "max_attempts": 1,
                   "targets": [{"deployment_id": f"dep_fake{name}01", "priority": 0, "weight": 1}]}}
        for name in MODELS
    ]
    value = "lgw_measure_" + secrets.token_urlsafe(24)
    doc["keys"] = [{**doc["keys"][0], "id": "key_measure01",
                    "hash": "sha256:" + hashlib.sha256(value.encode()).hexdigest()}]
    doc["prices"] = []
    doc["limits"] = []
    return doc, value


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait_ready(proc: subprocess.Popen, port: int, seconds: float = 20) -> None:
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if proc.poll() is not None:
            raise RuntimeError(f"il nodo è uscito con {proc.returncode}")
        try:
            c = http.client.HTTPConnection("127.0.0.1", port, timeout=1)
            c.request("GET", "/readyz")
            if c.getresponse().status == 200:
                return
        except OSError:
            pass
        time.sleep(0.2)
    raise RuntimeError(f"il nodo non è pronto dopo {seconds} secondi")


# --- The client -------------------------------------------------------------------------

class Client:
    """One keep-alive connection, the same for every request of a path."""

    def __init__(self, port: int, key: str | None):
        self.conn = http.client.HTTPConnection("127.0.0.1", port, timeout=60)
        self.headers = {"content-type": "application/json"}
        if key:
            self.headers["authorization"] = f"Bearer {key}"

    def plain(self) -> int:
        body = json.dumps({"model": "plain", "max_tokens": 5,
                           "messages": [{"role": "user", "content": "ping"}]})
        start = time.monotonic_ns()
        self.conn.request("POST", "/v1/chat/completions", body, self.headers)
        response = self.conn.getresponse()
        response.read()
        if response.status != 200:
            raise RuntimeError(f"risposta {response.status}")
        return time.monotonic_ns() - start

    def stream(self, model: str) -> dict:
        body = json.dumps({"model": model, "max_tokens": 5000, "stream": True,
                           "stream_options": {"include_usage": True},
                           "messages": [{"role": "user", "content": "ping"}]})
        start = time.monotonic_ns()
        self.conn.request("POST", "/v1/chat/completions", body, self.headers)
        response = self.conn.getresponse()
        if response.status != 200:
            raise RuntimeError(f"risposta {response.status}: {response.read()[:200]!r}")
        delays, arrivals, events = [], [], 0
        while line := response.readline():
            if not line.startswith(b"data: "):
                continue
            payload = line[6:].strip()
            if payload == b"[DONE]":
                continue
            now = time.monotonic_ns()
            for choice in json.loads(payload).get("choices", []):
                stamps = (choice.get("delta") or {}).get("content") or ""
                if stamps:
                    events += 1
                    arrivals.append(now)
                    delays.extend(now - int(stamp) for stamp in stamps.split())
        return {"first": arrivals[0] - start, "delays": delays, "events": events,
                "span": arrivals[-1] - arrivals[0]}


# --- Statistics -------------------------------------------------------------------------

def pct(values: list, p: float) -> float:
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, int(round(p / 100 * (len(ordered) - 1))))]


def summary(values_ns: list) -> dict:
    ms = [v / 1e6 for v in values_ns]
    return {"p50": pct(ms, 50), "p95": pct(ms, 95), "p99": pct(ms, 99), "n": len(ms)}


def line(label: str, direct: dict, gateway: dict, unit: str = "ms") -> str:
    return (f"  {label:<32} diretto p50 {direct['p50']:8.3f}  p95 {direct['p95']:8.3f}   "
            f"nodo p50 {gateway['p50']:8.3f}  p95 {gateway['p95']:8.3f} {unit}   "
            f"in più p50 {gateway['p50'] - direct['p50']:+.3f}  p95 {gateway['p95'] - direct['p95']:+.3f}")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--provider", action="store_true", help=argparse.SUPPRESS)
    ap.add_argument("--gateway", default=str(ROOT / "target/release/gateway"),
                    help="binario del nodo (default: la build di release, rifatta se serve)")
    ap.add_argument("--no-build", action="store_true", help="non lanciare cargo build")
    ap.add_argument("--requests", type=int, default=500, help="richieste senza streaming per strada")
    ap.add_argument("--streams", type=int, default=40, help="richieste in streaming per strada e modo")
    ap.add_argument("--paced-chunks", type=int, default=50)
    ap.add_argument("--interval-ms", type=float, default=5.0)
    ap.add_argument("--burst-chunks", type=int, default=2000)
    ap.add_argument("--json", help="scrive qui i risultati")
    args = ap.parse_args()

    if args.provider:
        serve_provider(args.paced_chunks, args.interval_ms / 1000, args.burst_chunks)
        return 0

    if not args.no_build and args.gateway == str(ROOT / "target/release/gateway"):
        subprocess.run(["cargo", "build", "-q", "--release", "-p", "lgw-gateway", "--bin", "gateway"],
                       cwd=ROOT, check=True)

    workdir = pathlib.Path(tempfile.mkdtemp(prefix="lgw-overhead-"))
    provider = subprocess.Popen(
        [sys.executable, __file__, "--provider", "--paced-chunks", str(args.paced_chunks),
         "--interval-ms", str(args.interval_ms), "--burst-chunks", str(args.burst_chunks)],
        stdout=subprocess.PIPE, text=True)
    node = None
    try:
        provider_port = int(provider.stdout.readline())
        doc, key = snapshot(provider_port)
        (workdir / "snapshot.json").write_text(json.dumps(doc))
        port = free_port()
        log = open(workdir / "node.log", "wb")
        node = subprocess.Popen([args.gateway], cwd=workdir, stdout=log, stderr=subprocess.STDOUT, env={
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            "GATEWAY_LISTEN": f"127.0.0.1:{port}",
            "GATEWAY_SNAPSHOT_PATH": str(workdir / "snapshot.json"),
            "GATEWAY_SPOOL_DIR": str(workdir / "events"),
            "GATEWAY_SHUTDOWN_DELAY_SECONDS": "0",
            "RUST_LOG": "info",
        })
        wait_ready(node, port)
        direct, through = Client(provider_port, None), Client(port, key)
        paths = (("diretto", direct), ("nodo", through))
        print(f"Provider finto su {provider_port}, nodo su {port}. Riscaldamento...")
        for i in range(50):
            for _, client in paths:
                client.plain()
                if i < 5:
                    client.stream("paced")
                    client.stream("burst")
        results = {}

        times = {name: [] for name, _ in paths}
        for _ in range(args.requests):
            for name, client in paths:
                times[name].append(client.plain())
        results["plain"] = {name: summary(v) for name, v in times.items()}

        for model in ("paced", "burst"):
            runs = {name: [] for name, _ in paths}
            for _ in range(args.streams):
                for name, client in paths:
                    runs[name].append(client.stream(model))
            results[model] = {
                name: {
                    "first_chunk": summary([r["first"] for r in rs]),
                    "chunk_delay": summary([d for r in rs for d in r["delays"]]),
                    "chunks_per_second": statistics.median(
                        (len(r["delays"]) - 1) / (r["span"] / 1e9) for r in rs if r["span"]),
                    "events_per_request": statistics.median(r["events"] for r in rs),
                }
                for name, rs in runs.items()
            }

        p = results["plain"]
        print(f"\nSenza streaming, {args.requests} richieste per strada:")
        print(line("richiesta intera", p["diretto"], p["nodo"]))
        s = results["paced"]
        print(f"\nStreaming cadenzato, {args.streams} richieste per strada, "
              f"{args.paced_chunks} frammenti ogni {args.interval_ms:g} ms:")
        print(line("tempo al primo frammento", s["diretto"]["first_chunk"], s["nodo"]["first_chunk"]))
        print(line("ritardo di ogni frammento", s["diretto"]["chunk_delay"], s["nodo"]["chunk_delay"]))
        b = results["burst"]
        print(f"\nStreaming a raffica, {args.streams} richieste per strada, {args.burst_chunks} frammenti:")
        print(line("tempo al primo frammento", b["diretto"]["first_chunk"], b["nodo"]["first_chunk"]))
        for name in ("diretto", "nodo"):
            print(f"  {name:<8} {b[name]['chunks_per_second']:10.0f} frammenti al secondo, "
                  f"{b[name]['events_per_request']:.0f} eventi SSE per richiesta")
        # One for the direct path, the rest are the node's: it reuses them, streams included.
        probe = http.client.HTTPConnection("127.0.0.1", provider_port, timeout=5)
        probe.request("GET", "/")
        results["provider_connections"] = int(probe.getresponse().read()) - 1
        print(f"\nConnessioni ricevute dal provider: {results['provider_connections']} "
              "(una per la strada diretta, le altre del nodo)")
        if args.json:
            pathlib.Path(args.json).write_text(json.dumps(results, indent=2) + "\n")
        return 0
    finally:
        if node is not None and node.poll() is None:
            node.terminate()
            node.wait(timeout=10)
        provider.terminate()
        provider.wait(timeout=10)
        shutil.rmtree(workdir, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
