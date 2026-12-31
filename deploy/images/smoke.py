"""Prova delle immagini (fase 7.5, ADR-0045).

Uso: python3 deploy/images/smoke.py [--control-plane IMMAGINE] [--gateway IMMAGINE]

Costruire prima le immagini, dalla radice del repository:
    docker build -f deploy/images/Dockerfile --target control-plane -t lgw/control-plane:smoke .
    docker build -f deploy/images/Dockerfile --target gateway -t lgw/gateway:smoke .

Lo script avvia PostgreSQL (l'immagine fissata in third-party.json), il piano di controllo
e un nodo, tutti in container, e controlla che:

1. le due immagini girino con un utente che non è root, e portino in /usr/share/doc/lgw/
   la nostra LICENSE e le note di terze parti, con le crate e i pacchetti della console;
2. il piano di controllo risponda, serva la console con la sua Content-Security-Policy e
   scriva il token di setup nel file di GATEWAY_SETUP_TOKEN_FILE, leggibile solo dal suo
   utente (il container gira con l'utente di chi lancia lo script, come farà lgw);
3. il setup con quel token riesca, e con il token dell'amministratore si registri un nodo;
4. il nodo, con il suo token e la chiave degli snapshot, scarichi lo snapshot e sia pronto;
5. una prova di capacità vada da capo a fondo (fase 8.3, criterio d'uscita): un Ollama
   finto, in questo processo, risponde come un modello capace ma sbaglia sempre il colore
   delle immagini; il deployment dichiara le immagini, il nodo prende la prova dal piano di
   controllo, la esegue attraverso il suo adattatore e restituisce gli esiti, e l'Admin API
   mostra le immagini smentite (`failed`, `wrong_color`) e le altre capacità confermate;
   «Applica» le toglie dal deployment;
6. `docker stop` fermi entrambi con codice 0: il processo, che nel container è il PID 1,
   riceve SIGTERM e si ritira in ordine.

I segreti (password del database, chiave master, token) sono casuali, vivono in file
temporanei con permessi 600 e non vengono mai stampati. Alla fine lo script rimuove
container, volumi e cartella temporanea. Esce con 0 se tutti i controlli passano, 1
altrimenti. Solo libreria standard.
"""
import argparse, http.client, http.server, json, os, pathlib, secrets, shutil, socket, stat
import subprocess, sys, tempfile, threading, time

HERE = pathlib.Path(__file__).resolve().parent
SUITE = json.loads((HERE.parent.parent / "spec/fixtures/capability-tests/0.1/suite.json").read_text())
NON_ROOT = "65532:65532"


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def docker(*args: str, check: bool = True) -> str:
    done = subprocess.run(["docker", *args], capture_output=True, text=True)
    if check and done.returncode != 0:
        raise RuntimeError(f"docker {args[0]} failed: {done.stderr.strip()}")
    return done.stdout.strip()


def logs(name: str) -> str:
    """What the container wrote, on both streams."""
    done = subprocess.run(["docker", "logs", name], capture_output=True, text=True)
    return done.stdout + done.stderr


def request(port: int, method: str, path: str, token: str | None = None,
            body: dict | None = None, extra: dict[str, str] | None = None,
            ) -> tuple[int, dict[str, str], bytes]:
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=40)
    headers = {"accept": "application/json"}
    if token:
        headers["authorization"] = f"Bearer {token}"
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        headers["content-type"] = "application/json"
    headers.update(extra or {})
    try:
        conn.request(method, path, body=data, headers=headers)
        resp = conn.getresponse()
        return resp.status, {k.lower(): v for k, v in resp.getheaders()}, resp.read()
    finally:
        conn.close()


def wait_for(what: str, probe, seconds: float = 60.0):
    """Calls `probe` until it returns something truthy; fails after `seconds`."""
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        try:
            result = probe()
            if result:
                return result
        except OSError:
            pass
        time.sleep(0.5)
    raise RuntimeError(f"timed out waiting for {what}")


class FakeOllama(http.server.BaseHTTPRequestHandler):
    """The OpenAI-compatible endpoint of an Ollama that answers every probe of the suite as
    a capable model would, except images: it finds the color by comparing the image with
    the suite's, then names another one. Counts the requests it answers."""

    answered = 0
    USAGE = {"prompt_tokens": 100, "completion_tokens": 10, "total_tokens": 110}

    def log_message(self, *args):
        pass

    def reply(self, content_type: str, data: bytes):
        self.send_response(200)
        self.send_header("content-type", content_type)
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
        FakeOllama.answered += 1

    def do_POST(self):
        if self.path != "/v1/chat/completions":
            self.send_error(404)
            return
        body = json.loads(self.rfile.read(int(self.headers.get("content-length", 0))))
        tools = bool(body.get("tools"))
        if tools and body.get("stream"):
            call = {"index": 0, "id": "call_1", "type": "function",
                    "function": {"name": "record_number", "arguments": '{"n":'}}
            chunks = [
                {"choices": [{"index": 0, "delta": {"role": "assistant", "tool_calls": [call]}}]},
                {"choices": [{"index": 0, "delta": {"tool_calls": [
                    {"index": 0, "function": {"arguments": "7}"}}]}, "finish_reason": "tool_calls"}]},
                {"choices": [], "usage": self.USAGE},
            ]
            sse = "".join(f"data: {json.dumps(c)}\n\n" for c in chunks) + "data: [DONE]\n\n"
            self.reply("text/event-stream", sse.encode())
            return
        if tools:
            message = {"role": "assistant", "content": None, "tool_calls": [
                {"id": "call_1", "type": "function",
                 "function": {"name": "record_number", "arguments": '{"n": 7}'}}]}
        elif "response_format" in body:
            message = {"role": "assistant", "content": '{"color":"blue"}'}
        elif "reasoning_effort" in body:
            message = {"role": "assistant", "content": "95",
                       "reasoning": "From 9:40 to 11:15 is 95 minutes."}
        else:
            text = json.dumps(body)
            color = next((n for n, c in SUITE["colors"].items() if c["png_base64"] in text), None)
            wrong = next(n for n in SUITE["colors"] if n != color)
            message = {"role": "assistant", "content": f"The image is {wrong.upper()}."}
        answer = {"id": "x", "object": "chat.completion", "usage": self.USAGE, "choices": [
            {"index": 0, "message": message, "finish_reason": "tool_calls" if tools else "stop"}]}
        self.reply("application/json", json.dumps(answer).encode())


def env_file(path: pathlib.Path, values: dict[str, str]):
    """Startup parameters in a file only we can read, not on the docker command line."""
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w") as f:
        f.writelines(f"{k}={v}\n" for k, v in values.items())


class Smoke:
    def __init__(self, cp_image: str, gw_image: str):
        self.cp_image, self.gw_image = cp_image, gw_image
        self.run_id = secrets.token_hex(4)
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="lgw-smoke-"))
        self.containers: list[str] = []
        self.failures: list[str] = []

    def check(self, ok: bool, label: str):
        print(f"  {'ok ' if ok else 'NO '} {label}")
        if not ok:
            self.failures.append(label)

    def start(self, name: str, *args: str) -> str:
        full = f"lgw-smoke-{name}-{self.run_id}"
        self.containers.append(full)
        docker("run", "-d", "--name", full, *args)
        return full

    def postgres(self) -> tuple[int, str]:
        pinned = json.loads((HERE / "third-party.json").read_text())["images"]["postgres"]
        port, password = free_port(), secrets.token_urlsafe(24)
        env_file(self.tmp / "postgres.env", {"POSTGRES_PASSWORD": password, "POSTGRES_DB": "lgw"})
        name = self.start("postgres", "--env-file", str(self.tmp / "postgres.env"),
                          "-p", f"127.0.0.1:{port}:5432",
                          f"{pinned['image']}:{pinned['tag']}@{pinned['digest']}")
        # Over TCP: during its first start the image runs a temporary server on the socket only.
        wait_for("PostgreSQL", lambda: subprocess.run(
            ["docker", "exec", name, "pg_isready", "-h", "127.0.0.1", "-U", "postgres", "-d", "lgw"],
            capture_output=True).returncode == 0)
        return port, f"postgres://postgres:{password}@127.0.0.1:{port}/lgw"

    def run(self) -> bool:
        print("Immagini")
        for image in (self.cp_image, self.gw_image):
            user = docker("image", "inspect", "-f", "{{.Config.User}}", image)
            self.check(user == NON_ROOT, f"{image} gira come {user or 'root'} (atteso {NON_ROOT})")
            # A container created and never started: only to copy the documents out.
            box = f"lgw-smoke-docs-{secrets.token_hex(3)}"
            docker("create", "--name", box, image)
            docs = self.tmp / box
            try:
                docker("cp", f"{box}:/usr/share/doc/lgw", str(docs))
            finally:
                docker("rm", "-v", box, check=False)
            licence, notices = docs / "LICENSE", docs / "THIRD-PARTY-NOTICES.txt"
            self.check(licence.is_file() and "Apache License" in licence.read_text()
                       and notices.is_file()
                       and all(part in notices.read_text() for part in
                               ("Crate Rust", "Pacchetti npm della console", "tokio ", "react ")),
                       f"{image} porta LICENSE e le note di terze parti in /usr/share/doc/lgw")

        booted = self.boot()
        if not booted:
            return False
        cp, cp_port, admin, org = booted
        gw, _, _ = self.node("smoke", cp_port, admin)

        print("Prova di capacità")
        self.capability_test(cp_port, admin, org)

        print("Arresto")
        for name, label in ((gw, "nodo"), (cp, "piano di controllo")):
            started = time.monotonic()
            docker("stop", "-t", "30", name)
            code = docker("inspect", "-f", "{{.State.ExitCode}}", name)
            self.check(code == "0", f"{label}: docker stop esce con {code} "
                                    f"in {time.monotonic() - started:.1f} s")
        self.check("stopped" in logs(gw), "il nodo scrive di essersi fermato")
        return not self.failures

    def boot(self) -> tuple[str, int, str, str] | None:
        """PostgreSQL and the control plane, set up: container, port, administrator's token
        and organization. `receipt_check.py` starts from here too."""
        print("Piano di controllo")
        _, database_url = self.postgres()
        cp_port = free_port()
        run_dir = self.tmp / "run"
        run_dir.mkdir(mode=0o700)
        token_file = run_dir / "setup-token"
        env_file(self.tmp / "control-plane.env", {
            "GATEWAY_DATABASE_URL": database_url,
            "GATEWAY_MASTER_KEY": secrets.token_urlsafe(48),
            "GATEWAY_PUBLIC_URL": f"http://127.0.0.1:{cp_port}",
            "GATEWAY_ADMIN_LISTEN": f"127.0.0.1:{cp_port}",
            "GATEWAY_SETUP_TOKEN_FILE": "/run/lgw/setup-token",
        })
        cp = self.start("control-plane", "--network", "host",
                        "--user", f"{os.getuid()}:{os.getgid()}",
                        "--env-file", str(self.tmp / "control-plane.env"),
                        "-v", f"{run_dir}:/run/lgw", self.cp_image)
        wait_for("/healthz of the control plane",
                 lambda: request(cp_port, "GET", "/healthz")[0] == 200)
        self.check(True, "/healthz risponde 200")

        status, headers, body = request(cp_port, "GET", "/")
        self.check(status == 200 and b"<html" in body.lower()
                   and "content-security-policy" in headers,
                   f"la console risponde su / ({status}) con la Content-Security-Policy")

        wait_for("the setup token file", token_file.exists, 10)
        info = token_file.stat()
        self.check(stat.S_IMODE(info.st_mode) == 0o600 and info.st_uid == os.getuid(),
                   f"il token di setup è nel file, permessi {oct(stat.S_IMODE(info.st_mode))}")
        setup_token = token_file.read_text().strip()
        self.check(setup_token not in logs(cp), "il token di setup non è nel log")

        status, _, body = request(cp_port, "POST", "/admin/v1/setup", setup_token,
                                  {"administrator": {"email": "admin@example.com"}})
        self.check(status == 201, f"setup con il token del file ({status})")
        if status != 201:
            return None
        setup = json.loads(body)
        return cp, cp_port, setup["access_token"]["secret"], setup["organization_id"]

    def node(self, name: str, cp_port: int, admin: str) -> tuple[str, int, str]:
        """Registers a node and starts it: container, port and id."""
        print("Nodo")
        status, _, body = request(cp_port, "POST", "/admin/v1/installation/nodes", admin,
                                  {"name": name})
        self.check(status == 201, f"nodo registrato ({status})")
        node = json.loads(body)
        status, _, body = request(cp_port, "GET", "/admin/v1/installation/snapshot-signing-key", admin)
        self.check(status == 200, f"chiave degli snapshot ({status})")
        gw_port = free_port()
        env_file(self.tmp / f"gateway-{name}.env", {
            "GATEWAY_CONTROL_PLANE_URL": f"http://127.0.0.1:{cp_port}",
            "GATEWAY_LISTEN": f"127.0.0.1:{gw_port}",
            "GATEWAY_NODE_TOKEN": node["token"],
            "GATEWAY_SNAPSHOT_PUBLIC_KEY": json.loads(body)["public_key"],
        })
        # The image's own user and state directory, without mounts.
        gw = self.start(f"gateway-{name}", "--network", "host",
                        "--env-file", str(self.tmp / f"gateway-{name}.env"), self.gw_image)
        wait_for("/readyz of the node",
                 lambda: request(gw_port, "GET", "/readyz")[0] == 200)
        self.check(True, "/readyz risponde 200: lo snapshot firmato è arrivato")
        return gw, gw_port, node["id"]

    def capability_test(self, cp_port: int, admin: str, org: str):
        """A capability test from the Admin API to the node and back, against a fake Ollama
        that gets the images wrong: the console shows that as a contradicted capability."""
        fake = http.server.ThreadingHTTPServer(("127.0.0.1", 0), FakeOllama)
        threading.Thread(target=fake.serve_forever, daemon=True).start()
        try:
            self._capability_test(cp_port, admin, org, fake.server_address[1])
        finally:
            fake.shutdown()

    def _capability_test(self, cp_port: int, admin: str, org: str, ollama_port: int):
        call = lambda method, path, body=None, extra=None: request(  # noqa: E731
            cp_port, method, "/admin/v1" + path, admin, body, extra)
        # The fake listens on the loopback: a private address the egress rules must allow.
        _, headers, _ = call("GET", "/installation/settings")
        status, _, _ = call("PUT", "/installation/settings",
                            {"egress_allowlist": [{"cidr_or_host": "127.0.0.1/32"}]},
                            {"if-match": headers.get("etag", "")})
        self.check(status == 200, f"regole d'uscita per l'Ollama finto ({status})")
        status, _, body = call("POST", f"/organizations/{org}/providers",
                               {"name": "Ollama finto", "family": "ollama",
                                "base_url": f"http://127.0.0.1:{ollama_port}"})
        self.check(status == 201, f"provider Ollama ({status})")
        provider = json.loads(body)["id"]
        declared = {"tools": True, "streaming_tools": True, "structured_output": True,
                    "vision": True, "reasoning": True}
        status, _, body = call("POST", f"/organizations/{org}/providers/{provider}/deployments",
                               {"name": "qwen", "upstream_model": "qwen4:35b",
                                "capabilities": declared})
        self.check(status == 201, f"deployment che dichiara anche le immagini ({status})")
        deployment = json.loads(body)["id"]
        if self.failures:
            return

        # The node asks for work on its own; the launch waits for the new snapshot and for
        # a node that declares the suite. A local deployment needs no cost confirmation.
        def launch():
            status, _, body = call("POST", f"/organizations/{org}/capability-tests",
                                   {"deployment_ids": [deployment]})
            if status == 202:
                return json.loads(body)["data"][0]["id"]
            if status != 409:
                raise RuntimeError(f"launch answered {status}: {body[:200]!r}")
            return None
        test_id = wait_for("a node to take capability tests", launch, 60)
        self.check(True, "prova lanciata: un nodo dichiara la suite")

        def finished():
            _, _, body = call("GET", f"/organizations/{org}/capability-tests/{test_id}")
            test = json.loads(body)
            return test if test["state"] in ("completed", "expired") else None
        test = wait_for("the capability test to end", finished, 120)
        outcomes = {r["name"]: (r["outcome"], r["code"]) for r in test.get("results", [])}
        self.check(test["state"] == "completed",
                   f"il nodo ha restituito gli esiti ({test['state']}, {outcomes})")
        sent = sum(r["requests"] for r in test.get("results", []))
        self.check(sent > 0 and FakeOllama.answered == sent,
                   f"le richieste sono arrivate all'Ollama finto ({FakeOllama.answered} di {sent})")

        path = f"/organizations/{org}/providers/{provider}/deployments/{deployment}"
        _, headers, body = call("GET", path)
        dep = json.loads(body)
        observed = {k: (v["outcome"], v["code"]) for k, v in dep["observed_capabilities"].items()}
        self.check(observed.get("vision") == ("failed", "wrong_color")
                   and dep["capabilities"]["vision"] is True,
                   f"le immagini dichiarate sono smentite ({observed.get('vision')})")
        self.check(all(observed.get(c) == ("passed", "ok") for c in declared if c != "vision"),
                   f"le altre capacità sono confermate ({observed})")
        status, _, body = call("POST", path + "/observed-capabilities/apply", {},
                               {"if-match": headers.get("etag", "")})
        applied = json.loads(body) if status == 200 else {}
        self.check(status == 200 and applied["capabilities"]["vision"] is False,
                   f"«Applica» toglie le immagini al deployment ({status})")

    def show_logs(self):
        for name in self.containers:
            if "postgres" in name:
                continue
            print(f"--- {name}\n" + "\n".join(logs(name).splitlines()[-40:]))

    def close(self):
        for name in self.containers:
            subprocess.run(["docker", "rm", "-f", "-v", name], capture_output=True)
        shutil.rmtree(self.tmp, ignore_errors=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--control-plane", default="lgw/control-plane:smoke")
    parser.add_argument("--gateway", default="lgw/gateway:smoke")
    args = parser.parse_args()
    smoke = Smoke(args.control_plane, args.gateway)
    try:
        ok = smoke.run()
    except (RuntimeError, KeyError, ValueError) as e:
        smoke.failures.append(str(e))
        print(f"  NO  {e}")
        ok = False
    if not ok:
        smoke.show_logs()
    smoke.close()
    print("Tutto bene." if ok else f"Controlli falliti: {len(smoke.failures)}.")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
