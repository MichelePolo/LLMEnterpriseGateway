"""Prova delle ricevute firmate (fase 9.1, ADR-0061).

Uso: python3 deploy/images/receipt_check.py --lgw FILE [--control-plane IMMAGINE]
     [--gateway IMMAGINE] [--measure]

È il criterio d'uscita della 9.1 (docs/roadmap.md): la ricevuta di una risposta vera si
verifica con la sola chiave pubblica e senza rete, un campo cambiato la rende non valida, e
una ricevuta firmata prima di una rotazione resta valida. Servono le immagini della prova di
fumo (vedi smoke.py) e un lgw statico, come quello dei rilasci. Lo script:

1. avvia PostgreSQL, piano di controllo e nodo come smoke.py, con un provider finto
   ospitato in casa, un modello e una chiave;
2. manda una richiesta e conserva quello che conserverebbe un'applicazione: la ricevuta, il
   sale e i byte del corpo; poi scarica l'elenco pubblico delle chiavi, senza login;
3. verifica con `lgw receipt verify` in un container senza rete, dove ci sono solo lgw e quei
   file: autentica, di questa installazione, di quel corpo, rimasta in casa;
4. cambia i claims uno per volta, tutti, e ognuno la rende non valida; con un altro corpo è
   autentica ma parla d'altro;
5. chiede una rotazione: la ricevuta di prima e quella nuova valgono tutte e due, con chiavi
   diverse; poi revoca la chiave nuova: la sua ricevuta non vale più, quella di prima sì.

Con --measure, invece dei punti 3-5, misura quanto costa la firma: due nodi uguali, uno con
la chiave revocata, che quindi non firma, e le stesse richieste alternate fra i due, con
corpi di tre misure. La differenza è la firma, con l'impronta del corpo. Non fa parte della
CI: su un runner condiviso i tempi non dicono nulla.

Le uscite di lgw sono validate con lo schema, se c'è jsonschema. I segreti sono casuali e non
vengono mai stampati. Alla fine toglie container, cartelle e l'immagine che ha scaricato lui.
Esce con 0 se tutti i controlli passano, 1 altrimenti. Solo libreria standard.
"""
import argparse, base64, http.client, http.server, json, os, pathlib, socket, subprocess, sys
import threading, time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from confine_check import present, sentinel_image  # noqa: E402
from install_check import validator  # noqa: E402
from smoke import Smoke, request, wait_for  # noqa: E402

MODEL = "modello-di-prova"
RECEIPT, SALT = "x-gateway-receipt-jws", "x-gateway-receipt-salt"
# The exact bytes matter: accents, two spaces and a final line break, as no library writes them.
BODY = ('{"model": "%s",  "messages": [{"role": "user", "content": "Perché?"}]}\n' % MODEL).encode()
# Body sizes of the measure, and how many requests of each go to each node.
SIZES = ((200, 1500), (100_000, 600), (1_000_000, 150))


class Provider(http.server.BaseHTTPRequestHandler):
    """An OpenAI-compatible endpoint that answers at once, whatever the prompt."""

    protocol_version = "HTTP/1.1"
    ANSWER = json.dumps({
        "id": "x", "object": "chat.completion", "created": 0, "model": "finto",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "ok"},
                     "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 5, "completion_tokens": 1, "total_tokens": 6},
    }).encode()

    def setup(self):
        super().setup()
        self.connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)

    def log_message(self, *args):
        pass

    def do_POST(self):
        self.rfile.read(int(self.headers.get("content-length", 0)))
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(self.ANSWER)))
        self.end_headers()
        self.wfile.write(self.ANSWER)


def part(token: str, index: int) -> dict:
    """The header (0) or the claims (1) of a JWT, not verified."""
    text = token.split(".")[index]
    return json.loads(base64.urlsafe_b64decode(text + "=" * (-len(text) % 4)))


def compact(value) -> bytes:
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode()


def changed(token: str, claim: str = "") -> str:
    """The receipt with another value for one claim, and the signature it had. Without a claim
    it comes back as it was, byte for byte: what breaks it is the value, not the rewriting."""
    claims = part(token, 1)
    value = claims.get(claim)
    if not claim:
        pass
    elif isinstance(value, bool):
        claims[claim] = not value
    elif isinstance(value, int):
        claims[claim] = value + 1
    elif isinstance(value, str):
        claims[claim] = value + "x"
    elif isinstance(value, list):
        claims[claim] = [*value, "parameter_dropped:x"]
    else:
        claims[claim] = {**value, "hash": "A" * 43}
    text = base64.urlsafe_b64encode(compact(claims)).rstrip(b"=").decode()
    header, _, signature = token.split(".")
    return f"{header}.{text}.{signature}"


def failed(out: dict) -> str:
    return "" if out["ok"] else f" ({out['error']})"


class Receipts(Smoke):
    # `mcp_check.py` starts from here too, with its own model.
    provider_handler = Provider
    deployment = {"name": "finto", "upstream_model": "finto"}

    def __init__(self, cp_image: str, gw_image: str, lgw: pathlib.Path):
        super().__init__(cp_image, gw_image)
        self.lgw = lgw.resolve()
        self.validator = validator()
        # Any image will do for a static binary: the one of the sentinel has nothing in it.
        self.image, self.image_was_here = sentinel_image(), present(sentinel_image())
        self.proof = self.tmp / "proof"
        self.proof.mkdir(mode=0o700)
        self.cp_port = 0
        self.admin = self.org = self.key = ""
        self.provider = http.server.ThreadingHTTPServer(("127.0.0.1", 0), self.provider_handler)
        self.provider.daemon_threads = True

    def call(self, method: str, path: str, body=None, extra=None, token=True):
        """A request to the Admin API that must succeed: headers and document."""
        status, headers, data = request(self.cp_port, method, "/admin/v1" + path,
                                        self.admin if token else None, body, extra)
        if status >= 300:
            raise RuntimeError(f"{method} {path} answered {status}: {data[:300]!r}")
        return headers, json.loads(data or b"null")

    def model(self):
        """A model on the fake provider, hosted on premises, and a key that uses it."""
        port, org = self.provider.server_address[1], self.org
        threading.Thread(target=self.provider.serve_forever, daemon=True).start()
        headers, _ = self.call("GET", "/installation/settings")
        self.call("PUT", "/installation/settings",
                  {"egress_allowlist": [{"cidr_or_host": "127.0.0.1/32"}]},
                  {"if-match": headers["etag"]})
        _, provider = self.call("POST", f"/organizations/{org}/providers",
                                {"name": "Provider finto", "family": "ollama",
                                 "base_url": f"http://127.0.0.1:{port}"})
        _, deployment = self.call(
            "POST", f"/organizations/{org}/providers/{provider['id']}/deployments",
            self.deployment)
        self.call("POST", f"/organizations/{org}/models", {"name": MODEL, "route": {
            "strategy": "priority", "targets": [{"deployment_id": deployment["id"], "priority": 0}]}})
        _, projects = self.call("GET", f"/organizations/{org}/projects")
        _, key = self.call("POST", f"/organizations/{org}/projects/{projects['data'][0]['id']}/keys",
                           {"name": "ricevute"})
        self.key = key["secret"]

    def ask(self, port: int, body: bytes = BODY) -> dict[str, str]:
        """The headers of an answer; without them until the node has the model and the key."""
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
        try:
            conn.request("POST", "/v1/chat/completions", body,
                         {"authorization": f"Bearer {self.key}", "content-type": "application/json"})
            resp = conn.getresponse()
            resp.read()
            return {k.lower(): v for k, v in resp.getheaders()} if resp.status == 200 else {}
        finally:
            conn.close()

    def signed(self, port: int, not_by: str = "") -> dict[str, str]:
        """The headers of an answer with a signed receipt, by another key than `not_by`."""
        def probe():
            headers = self.ask(port)
            token = headers.get(RECEIPT)
            return headers if token and part(token, 0)["kid"] != not_by else None
        return wait_for("a signed receipt", probe, 90)

    def keys(self):
        """The public list, as whoever verifies downloads it: without login."""
        _, document = self.call("GET", "/receipt-keys", token=False)
        (self.proof / "chiavi.json").write_text(json.dumps(document))
        return document["keys"]

    def verify(self, receipt: str, *options: str) -> dict:
        """`lgw receipt verify` in a container with no network, no capabilities and nothing
        but lgw and the files of the proof."""
        (self.proof / "ricevuta.jws").write_text(receipt)
        done = subprocess.run(
            ["docker", "run", "--rm", "--network", "none", "--read-only", "--cap-drop", "ALL",
             "--user", f"{os.getuid()}:{os.getgid()}",
             "-v", f"{self.lgw}:/lgw:ro", "-v", f"{self.proof}:/proof:ro", "-w", "/proof",
             self.image, "/lgw", "--json", "receipt", "verify", "ricevuta.jws",
             "--keys", "chiavi.json", *options],
            capture_output=True, text=True, timeout=300)
        try:
            out = json.loads(done.stdout)
        except json.JSONDecodeError:
            raise RuntimeError(f"lgw: no JSON on stdout: {done.stderr.strip()[-1000:]}")
        errors = [e.message for e in self.validator.iter_errors(out)] if self.validator else []
        if errors or out["exit_code"] != done.returncode:
            raise RuntimeError(f"lgw broke its contract: {errors[:1]}, exit {done.returncode}")
        return out

    def run(self, measure: bool = False) -> bool:
        booted = self.boot()
        if not booted:
            return False
        _, self.cp_port, self.admin, self.org = booted
        self.model()
        _, port, node = self.node("firma", self.cp_port, self.admin)
        if measure:
            self.measure(port)
        else:
            self.check_receipts(port, node)
        return not self.failures

    def check_receipts(self, port: int, node: str):
        print("Una risposta vera")
        first = self.signed(port)
        receipt = first[RECEIPT]
        (self.proof / "richiesta.json").write_bytes(BODY)
        every = ["--issuer", f"http://127.0.0.1:{self.cp_port}", "--body", "richiesta.json",
                 "--salt", first[SALT], "--require-local"]
        self.keys()
        out = self.verify(receipt, *every)
        claims = out.get("result", {}).get("claims", {})
        self.check(out["ok"] and [c["met"] for c in out["result"]["conditions"]] == [True] * 3,
                   "senza rete e con la sola chiave pubblica: autentica, di questa installazione, "
                   f"di questo corpo, rimasta in casa{failed(out)}")
        self.check(claims.get("jti") == first["x-gateway-request-id"] and claims.get("model") == MODEL
                   and claims.get("attempts") == 1,
                   "parla della richiesta mandata: id, modello e una destinazione")

        print("Una ricevuta cambiata")
        reasons = {c: self.verify(changed(receipt, c), *every).get("error", {}).get("details", {}).get("reason")
                   for c in claims}
        self.check(changed(receipt) == receipt, "riscritta senza cambiare niente è la stessa")
        self.check(len(reasons) >= 13 and set(reasons.values()) == {"signature"},
                   f"ognuno dei {len(reasons)} claims, cambiato, la rende non valida "
                   f"({', '.join(sorted(reasons))}: {', '.join(sorted(map(str, set(reasons.values()))))})")
        (self.proof / "richiesta.json").write_bytes(BODY.strip())
        out = self.verify(receipt, *every)
        self.check(out.get("error", {}).get("details") == {"conditions": ["body"]},
                   "con un corpo senza l'a capo finale: autentica, ma di un altro corpo")
        (self.proof / "richiesta.json").write_bytes(BODY)

        print("Una rotazione")
        started = time.monotonic()
        self.call("POST", f"/installation/nodes/{node}/receipt-key/rotate")
        second = self.signed(port, not_by=part(receipt, 0)["kid"])
        self.check(True, f"il nodo firma con una chiave nuova dopo {time.monotonic() - started:.0f} s")
        self.check(len(self.keys()) == 2, "l'elenco pubblico ha tutte e due le chiavi")
        old, new = self.verify(receipt, *every), self.verify(second[RECEIPT])
        self.check(old["ok"] and old["result"]["key_status"] == "retired",
                   f"la ricevuta di prima della rotazione resta valida{failed(old)}")
        self.check(new["ok"] and new["result"]["key_status"] == "active",
                   f"vale anche quella nuova{failed(new)}")

        print("Una revoca")
        self.call("POST", f"/installation/receipt-keys/{part(second[RECEIPT], 0)['kid']}/revoke",
                  {"reason": "unspecified"})
        self.keys()
        out = self.verify(second[RECEIPT])
        self.check(out.get("error", {}).get("details") == {"reason": "revoked_key"},
                   "la ricevuta della chiave revocata non vale più")
        self.check(self.verify(receipt, *every)["ok"], "quella dell'altra chiave sì")

    def measure(self, signing: int):
        self.signed(signing)
        _, silent, _ = self.node("muto", self.cp_port, self.admin)
        kid = part(self.signed(silent)[RECEIPT], 0)["kid"]
        self.call("POST", f"/installation/receipt-keys/{kid}/revoke", {"reason": "unspecified"})
        wait_for("the node to stop signing", lambda: RECEIPT not in self.ask(silent), 60)

        print("Quanto costa la firma, richiesta intera")
        nodes = {"firma": signing, "muto": silent}
        conns = {n: http.client.HTTPConnection("127.0.0.1", p, timeout=60) for n, p in nodes.items()}
        headers = {"authorization": f"Bearer {self.key}", "content-type": "application/json"}

        def once(name: str, body: bytes) -> float:
            start = time.perf_counter_ns()
            conns[name].request("POST", "/v1/chat/completions", body, headers)
            resp = conns[name].getresponse()
            resp.read()
            elapsed = (time.perf_counter_ns() - start) / 1e6
            if resp.status != 200 or (resp.getheader(RECEIPT) is not None) != (name == "firma"):
                raise RuntimeError(f"the node {name} answered {resp.status}, or signed when it must not")
            return elapsed

        for size, count in SIZES:
            text = "a" * (size - 100)
            body = json.dumps({"model": MODEL, "messages": [{"role": "user", "content": text}]}).encode()
            times = {n: [] for n in nodes}
            for i in range(count + 50):
                # Who goes first changes every time: the second finds warmer caches.
                for name in (tuple(nodes) if i % 2 else tuple(nodes)[::-1]):
                    elapsed = once(name, body)
                    if i >= 50:
                        times[name].append(elapsed)
            at = {n: [sorted(v)[int(len(v) * p)] for p in (0.5, 0.95)] for n, v in times.items()}
            print(f"  corpo di {len(body):>9} byte, {count} richieste per nodo: "
                  f"p50 {at['muto'][0]:.3f} -> {at['firma'][0]:.3f} ms ({at['firma'][0] - at['muto'][0]:+.3f}), "
                  f"p95 {at['muto'][1]:.3f} -> {at['firma'][1]:.3f} ms ({at['firma'][1] - at['muto'][1]:+.3f})")

    def close(self):
        self.provider.server_close()
        super().close()
        if not self.image_was_here:
            subprocess.run(["docker", "rmi", self.image], capture_output=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--control-plane", default="lgw/control-plane:smoke")
    parser.add_argument("--gateway", default="lgw/gateway:smoke")
    parser.add_argument("--lgw", type=pathlib.Path, required=True, help="a static lgw, like the release's")
    parser.add_argument("--measure", action="store_true", help="measure the cost of signing instead")
    args = parser.parse_args()
    check = Receipts(args.control_plane, args.gateway, args.lgw)
    try:
        ok = check.run(args.measure)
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
