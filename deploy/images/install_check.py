"""Prova di `lgw install` su questo host (fase 7.5, ADR-0043 e ADR-0044).

Uso: python3 deploy/images/install_check.py [--control-plane IMMAGINE] [--gateway IMMAGINE]

Servono le immagini della prova di fumo (vedi smoke.py, che spiega come costruirle) e
Docker con il plugin compose. Lo script:

1. avvia un registro locale su 127.0.0.1 e ci carica le due immagini, così hanno un
   digest come quelle di un rilascio; poi toglie i riferimenti locali, e lgw le scarica;
2. compila lgw con quei digest (LGW_CONTROL_PLANE_IMAGE, LGW_GATEWAY_IMAGE);
3. installa in una cartella temporanea con --tls off su una porta libera, e controlla
   servizi, Caddy davanti a piano di controllo e nodo, log, Admin API e segreti: nessuna
   uscita di lgw e nessun file fuori da secrets/ contiene un segreto;
   Installa anche Valkey, che il nodo usa con la password del suo file. lgw reload, con
   una richiesta in corso attraverso Caddy, la lascia arrivare in fondo;
4. reinstalla (nulla cambia) e prova opzioni diverse (rifiutate);
5. fa un backup e cambia un'impostazione che arriva ai nodi. Un backup troncato non cambia
   nulla; quello vero, ripristinato due volte, porta il nodo allo slot b e poi di nuovo
   allo slot a, ogni volta senza la copia dello snapshot, e la modifica sparisce;
6. disinstalla tenendo i dati, occupa la porta del piano di controllo (install si ferma
   senza mandare token), reinstalla (tutto torna, senza un nuovo primo avvio), poi
   disinstalla con --purge-data, prima senza e poi con --confirm;
7. installa con --tls files e un certificato fatto con openssl, lo rinnova per rinomina e
   lo fa usare a Caddy con lgw reload, con una richiesta in corso; poi una chiave che non
   combacia: tls.files_invalid, e Caddy tiene il certificato di prima. Con quella chiave
   lgw reconfigure verso un'altra porta è rifiutato da Caddy e rimette tutto com'era; con
   la chiave giusta sposta Caddy, piano di controllo e gateway_url sull'URL nuovo. Serve la
   porta 80 libera; in CI la prova non si salta.

Ogni uscita JSON di lgw è validata con lo schema, se c'è il modulo jsonschema. Alla fine
lo script toglie container, volumi, registro e cartella, anche se un controllo fallisce.
Esce con 0 se tutti i controlli passano, 1 altrimenti. Solo libreria standard, più
jsonschema facoltativo.
"""
import argparse, http.client, json, os, pathlib, secrets, shutil, socket, ssl, stat, subprocess
import sys, tempfile, threading, time

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent
SCHEMA = ROOT / "spec/schemas/lgw/0.1/output.schema.json"
# A registry for the test only, pinned like every other image.
REGISTRY = ("docker.io/library/registry:2@sha256:"
            "a3d8aaa63ed8681a604f1dea0aa03f100d5895b6a58ace528858a7b332415373")
ADMIN = "admin@example.test"
COMMANDS = ("check", "install", "status", "reload", "reconfigure", "logs", "api", "backup",
            "restore", "upgrade", "rollback", "uninstall", "diagnose", "verify")


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def docker(*args: str, check: bool = True) -> str:
    done = subprocess.run(["docker", *args], capture_output=True, text=True)
    if check and done.returncode != 0:
        raise RuntimeError(f"docker {args[0]} failed: {done.stderr.strip()}")
    return done.stdout.strip()


def get(port: int, path: str) -> tuple[int, bytes]:
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
    try:
        conn.request("GET", path, headers={"accept": "application/json"})
        resp = conn.getresponse()
        return resp.status, resp.read()
    finally:
        conn.close()


def env_value(path: pathlib.Path, name: str) -> str:
    """A value of an env file of the installation, for a header: never printed."""
    for line in path.read_text().splitlines():
        if line.startswith(f"{name}="):
            return line.split("=", 1)[1].strip("'\"")
    raise RuntimeError(f"{name} not in {path.name}")


def self_signed(cert: pathlib.Path, key: pathlib.Path, name: str):
    """A certificate for 127.0.0.1 with its key, as an authority would give."""
    subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt",
                    "ec_paramgen_curve:prime256v1", "-nodes", "-days", "2", "-subj", f"/CN={name}",
                    "-addext", "subjectAltName=IP:127.0.0.1", "-keyout", str(key), "-out", str(cert)],
                   check=True, capture_output=True)


def port_open(port: int) -> bool:
    with socket.socket() as s:
        s.settimeout(2)
        return s.connect_ex(("127.0.0.1", port)) == 0


def served(port: int) -> bytes:
    """The certificate Caddy shows on `port`, in DER."""
    return ssl.PEM_cert_to_DER_cert(ssl.get_server_certificate(("127.0.0.1", port)))


def der(cert: pathlib.Path) -> bytes:
    return ssl.PEM_cert_to_DER_cert(cert.read_text())


def validator():
    try:
        import jsonschema
    except ImportError:
        print("  (jsonschema non c'è: le uscite non sono validate con lo schema)")
        return None
    schema = json.loads(SCHEMA.read_text())
    return jsonschema.Draft202012Validator(schema, format_checker=jsonschema.FormatChecker())


class Check:
    def __init__(self, cp_image: str, gw_image: str):
        self.sources = {"control-plane": cp_image, "gateway": gw_image}
        self.run_id = secrets.token_hex(3)
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="lgw-install-check-"))
        self.dir = self.tmp / f"lgw-check-{self.run_id}"
        self.registry = f"lgw-install-check-registry-{self.run_id}"
        self.pushed: list[str] = []
        self.failures: list[str] = []
        self.outputs: list[str] = []
        self.validator = validator()
        self.lgw = ""
        # For the checks that build lgw differently, like guide_check.py.
        self.build_env: dict[str, str] = {}
        self.target = "install-check"

    def check(self, ok: bool, label: str):
        print(f"  {'ok ' if ok else 'NO '} {label}")
        if not ok:
            self.failures.append(label)

    def run_lgw(self, *args: str, timeout: int = 600, binary: str = "") -> tuple[int, dict]:
        """Runs lgw, or `binary`, with --json; returns the exit code and the output object."""
        done = subprocess.run([binary or self.lgw, "--json", "--dir", str(self.dir), *args],
                              capture_output=True, text=True, timeout=timeout)
        self.outputs.append(done.stdout + done.stderr)
        command = next(a for a in args if a in COMMANDS)
        for line in done.stderr.splitlines():
            if line.startswith("·"):
                print(f"       {line}")
        try:
            out = json.loads(done.stdout)
        except json.JSONDecodeError:
            raise RuntimeError(f"lgw {command}: no JSON on stdout: {done.stderr.strip()}")
        if self.validator:
            errors = [e.message for e in self.validator.iter_errors(out)]
            self.check(not errors, f"lgw {command}: l'uscita rispetta lo schema {errors[:1]}")
        self.check(out.get("exit_code") == done.returncode,
                   f"lgw {command}: exit_code {out.get('exit_code')} = codice del processo")
        if not out.get("ok"):
            print(f"       {out['error']['code']}: {out['error']['message']}")
        return done.returncode, out

    def prepare(self):
        print("Registro locale e immagini")
        port = free_port()
        docker("run", "-d", "--name", self.registry, "-p", f"127.0.0.1:{port}:5000", REGISTRY)
        refs = {}
        for name, source in self.sources.items():
            target = f"127.0.0.1:{port}/lgw/{name}:check"
            docker("tag", source, target)
            for attempt in range(20):
                if subprocess.run(["docker", "push", "--quiet", target],
                                  capture_output=True).returncode == 0:
                    break
                time.sleep(0.5)
            digests = json.loads(docker("image", "inspect", "--format",
                                        "{{json .RepoDigests}}", target))
            pinned = next(d for d in digests if d.startswith(f"127.0.0.1:{port}/"))
            refs[name] = f"{target}@{pinned.split('@')[1]}"
            # lgw must pull it, as on a new host.
            docker("rmi", target, check=False)
            docker("rmi", pinned, check=False)
            self.pushed.append(target)
        self.check(True, f"immagini nel registro: {', '.join(refs.values())}")

        print("Compilazione di lgw con i digest")
        env = dict(os.environ, LGW_CONTROL_PLANE_IMAGE=refs["control-plane"],
                   LGW_GATEWAY_IMAGE=refs["gateway"],
                   CARGO_TARGET_DIR=str(ROOT / "target" / self.target), **self.build_env)
        subprocess.run(["cargo", "build", "--quiet", "-p", "lgw-cli"], cwd=ROOT, env=env,
                       check=True)
        self.lgw = str(ROOT / "target" / self.target / "debug/lgw")

    def secrets_now(self) -> list[str]:
        """The values in secrets/, to look for them elsewhere. Never printed."""
        values = []
        for path in (self.dir / "secrets").rglob("*"):
            if path.is_file() and path.suffix not in (".env", ".conf", ".json"):
                values.append(path.read_text().strip())
        return [v for v in values if len(v) >= 16]

    def no_secret_outside(self, label: str):
        values = self.secrets_now()
        leaks = []
        for path in self.dir.rglob("*"):
            if path.is_file() and "secrets" not in path.relative_to(self.dir).parts:
                try:
                    text = path.read_text()
                except (UnicodeDecodeError, PermissionError):
                    continue
                leaks += [str(path) for v in values if v in text]
        leaks += ["uscita di lgw" for out in self.outputs for v in values if v in out]
        self.check(bool(values) and not leaks,
                   f"{label}: {len(values)} segreti, nessuno fuori da secrets/ o nelle uscite"
                   + (f" (trovati in {sorted(set(leaks))})" if leaks else ""))

    def check_traces(self, endpoint=None):
        """Check the rendered files without printing an env file or sending a trace."""
        base = (ROOT / "deploy/local/bifrost-config.json").read_bytes()
        raw = (self.dir / "bifrost-config.json").read_bytes()
        config = json.loads(raw)
        plugins = config.pop("plugins", [])
        state = json.loads((self.dir / "state.json").read_text())
        self.check(state["options"].get("otel_traces_endpoint") == endpoint
                   and config == json.loads(base), "collector registrato, base di Bifrost intatta")
        if endpoint:
            profile = plugins[0]["config"]
            self.check(len(plugins) == 1 and plugins[0]["name"] == "otel"
                       and plugins[0]["enabled"] and profile["collector_url"] == endpoint
                       and profile["disable_content_logging"] and not profile["export_raw_payloads"]
                       and not profile["metrics_enabled"] and not profile["insecure"],
                       "Bifrost con un solo plugin otel, senza contenuti")
        else:
            self.check(raw == base, "Bifrost senza plugin, file originale")
        for slot in ("a", "b"):
            env = (self.dir / f"secrets/gateway-{slot}.env").read_text()
            lines = [line for line in env.splitlines() if line.startswith("OTEL_")]
            wanted = [f"OTEL_EXPORTER_OTLP_TRACES_ENDPOINT='{endpoint}'"] if endpoint else []
            self.check(lines == wanted, f"tracce del nodo nello slot {slot}")

    def run(self) -> bool:
        self.prepare()
        port = free_port()
        url = f"http://127.0.0.1:{port}"
        options = ["--public-url", url, "--tls", "off", "--valkey"]

        print("Prerequisiti")
        code, out = self.run_lgw("check", *options)
        self.check(code == 0, "check passa")

        print("Installazione")
        started = time.monotonic()
        code, out = self.run_lgw("--timeout", "180", "install", *options, "--admin-email", ADMIN)
        self.check(code == 0 and out["changed"], f"install riesce in {time.monotonic() - started:.0f} s")
        if code != 0:
            return False
        self.check([w["code"] for w in out.get("warnings", [])] == ["tls.off"], "avviso tls.off")
        self.check(out["result"]["setup_completed"], "primo avvio completato")
        self.check_traces()

        mode = lambda p: stat.S_IMODE(p.stat().st_mode)
        sec = self.dir / "secrets"
        self.check(mode(sec) == 0o700, "secrets/ ha permessi 700")
        tight = [p.name for p in sec.iterdir() if p.is_file() and p.name != "valkey.conf"
                 and mode(p) != 0o600]
        self.check(not tight, f"ogni segreto ha permessi 600 {tight}")
        self.check(not (self.dir / "run/setup-token").exists(), "il token di setup è cancellato")

        want = {"caddy": "running", "control-plane": "running", "gateway-a": "running",
                "bifrost-a": "running", "gateway-b": "missing", "bifrost-b": "missing",
                "postgres": "running", "valkey": "running"}
        # PostgreSQL and Bifrost are "starting" until their Docker health check passes.
        deadline = time.monotonic() + 60
        while True:
            code, out = self.run_lgw("status")
            services = {s["name"]: s for s in out["result"]["services"]}
            states = {n: s["state"] for n, s in services.items()}
            if states == want or time.monotonic() > deadline:
                break
            time.sleep(2)
        self.check(states == want,
                   "status: " + ", ".join(f"{n} {s}" for n, s in states.items()))
        self.check(services["control-plane"].get("ready") and services["gateway-a"].get("ready"),
                   "piano di controllo e nodo pronti")

        print("Caddy davanti")
        status, _ = get(port, "/healthz")
        self.check(status == 200, f"{url}/healthz arriva al piano di controllo ({status})")
        status, body = get(port, "/")
        self.check(status == 200 and b"<html" in body.lower(), f"{url}/ serve la console ({status})")
        status, body = get(port, "/v1/models")
        self.check(status == 401, f"{url}/v1/models arriva al nodo, che chiede una chiave ({status})")

        print("Log e Admin API")
        code, out = self.run_lgw("logs", "control-plane", "--lines", "50")
        self.check(code == 0 and len(out["result"]["lines"]) > 0,
                   f"logs control-plane: {len(out['result']['lines'])} righe")
        code, out = self.run_lgw("logs", "gateway", "--since", "10m")
        self.check(code == 0 and out["result"]["service"] == "gateway", "logs gateway (slot attivo)")
        self.check(any("shared through the counter store" in l for l in out["result"]["lines"]),
                   "il nodo usa Valkey, con la password del file")
        time.sleep(5)
        code, out = self.run_lgw("logs", "caddy", "--since", "5s")
        lines = out["result"]["lines"] if code == 0 else ["(logs failed)"]
        self.check(len(lines) == 0, f"Caddy non riempie il log mentre lo slot b è spento "
                                    f"({len(lines)} righe in 5 s)")
        for line in lines[:3]:
            print(f"       {line[:200]}")
        code, out = self.run_lgw("api", "GET", "/installation/settings")
        body = out.get("result", {}).get("body", {})
        self.check(code == 0 and body.get("gateway_url") == url
                   and "127.0.0.1/32" in body.get("trusted_proxies", [])
                   and out["result"].get("etag"),
                   "impostazioni: gateway_url, Caddy fra i proxy fidati, etag")
        self.client_address(port)
        self.reload_in_flight(lambda: http.client.HTTPConnection("127.0.0.1", port, timeout=20))
        self.no_secret_outside("dopo l'installazione")

        print("Rieseguibile")
        code, out = self.run_lgw("install", *options, "--admin-email", ADMIN)
        self.check(code == 0 and not out["changed"], "install di nuovo: nulla cambia")
        code, out = self.run_lgw("install", *options, "--admin-email", "other@example.test")
        self.check(code == 6 and out["error"]["code"] == "install.options_differ"
                   and out["error"]["details"]["options"] == ["--admin-email"],
                   "install con un'altra email: install.options_differ")
        self.backup_and_restore(port)
        code, out = self.run_lgw("uninstall")
        self.check(code == 0 and out["changed"] and not out["result"]["data_removed"],
                   "uninstall toglie i container e tiene i dati")
        code, out = self.run_lgw("status")
        self.check(all(s["state"] == "missing" for s in out["result"]["services"]),
                   "dopo uninstall nessun servizio")
        cp_port = json.loads((self.dir / "state.json").read_text())["ports"]["control_plane"]
        with socket.socket() as squatter:
            # Someone takes the port of the stopped control plane, to get its tokens.
            # The connections lgw made to it may still be in TIME_WAIT.
            squatter.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            squatter.bind(("127.0.0.1", cp_port))
            squatter.listen()
            code, out = self.run_lgw("install", *options, "--admin-email", ADMIN)
            self.check(code == 4 and out["error"]["code"] == "port.in_use"
                       and out["error"]["details"]["port"] == cp_port,
                       "porta del piano di controllo presa da altri: install si ferma, port.in_use")
        code, out = self.run_lgw("--timeout", "180", "install", *options, "--admin-email", ADMIN)
        self.check(code == 0 and out["changed"], "install riporta tutto")
        code, out = self.run_lgw("api", "GET", "/installation/settings")
        self.check(code == 0, "lo stesso token di amministrazione funziona: dati tenuti")
        self.no_secret_outside("dopo la reinstallazione")

        print("Disinstallazione completa")
        code, out = self.run_lgw("uninstall", "--purge-data")
        self.check(code == 3 and out["error"]["code"] == "confirmation.required"
                   and out["error"]["details"]["plan"],
                   "senza --confirm: confirmation.required con il piano")
        self.check((self.dir / "state.json").exists(), "senza --confirm nulla è cancellato")
        project = json.loads((self.dir / "state.json").read_text())["project"]
        code, out = self.run_lgw("--confirm", "uninstall", "--purge-data")
        self.check(code == 0 and out["result"]["data_removed"], "con --confirm toglie tutto")
        self.check(not any(self.dir.iterdir()), "la cartella è vuota")
        volumes = docker("volume", "ls", "-q", "--filter", f"label=com.docker.compose.project={project}")
        self.check(volumes == "", "nessun volume del progetto")
        self.files_certificate()
        return not self.failures

    def long_poll(self, connect) -> tuple[threading.Thread, dict]:
        """A request in progress through Caddy: the long poll of the node of slot a, with
        its token and the current etag, which the control plane holds for 8 seconds."""
        token = env_value(self.dir / "secrets/gateway-a.env", "GATEWAY_NODE_TOKEN")
        auth = {"authorization": f"Bearer {token}"}
        conn = connect()
        conn.request("GET", "/distribution/v1/snapshot?wait=0", headers=auth)
        first = conn.getresponse()
        first.read()
        etag = first.getheader("etag") or ""
        conn.close()
        outcome: dict = {}

        def wait():
            started = time.monotonic()
            try:
                c = connect()
                c.request("GET", "/distribution/v1/snapshot?wait=8",
                          headers={**auth, "if-none-match": etag})
                outcome["status"] = c.getresponse().status
            except Exception as e:  # noqa: BLE001 - the outcome is the check
                outcome["error"] = type(e).__name__
            outcome["seconds"] = time.monotonic() - started

        thread = threading.Thread(target=wait)
        thread.start()
        time.sleep(1)
        return thread, outcome

    def reload_in_flight(self, connect):
        """ADR-0048: lgw reload while a request is in progress. Nothing changed here, so
        Caddy reads the same configuration, and the request ends as it would have."""
        print("Ricarica di Caddy")
        thread, outcome = self.long_poll(connect)
        code, out = self.run_lgw("reload")
        self.check(code == 0 and not out["changed"]
                   and out["result"] == {"certificate_changed": False},
                   "reload senza nulla di nuovo: changed false")
        thread.join(30)
        self.check(outcome.get("status") == 304 and outcome.get("seconds", 0) > 7,
                   f"una richiesta in corso arriva in fondo durante la ricarica ({outcome})")

    def files_certificate(self):
        """ADR-0048 with --tls files: a certificate renewed by rename, as certbot does,
        reaches Caddy with lgw reload, without interrupting a request in progress; a pair
        that does not match is refused, and the certificate of before stays. Then
        reconfigure to another port: refused by Caddy with that pair, everything as it was;
        with the right key, Caddy, control plane and gateway_url on the new URL."""
        print("Il certificato con files")
        if subprocess.run(["ss", "-ltnH", "sport = :80"], capture_output=True,
                          text=True).stdout.strip():
            # Caddy also takes port 80 with TLS, for the redirect to HTTPS. A runner of the
            # CI has it free: there the check is not optional.
            self.check(not os.environ.get("CI"), "porta 80 libera per Caddy")
            print("       porta 80 occupata: prova saltata")
            return
        person = self.tmp / "certificati"
        person.mkdir()
        cert, key = person / "cert.pem", person / "key.pem"
        self_signed(cert, key, "prova-a")
        first = der(cert)
        port = free_port()
        options = ["--public-url", f"https://127.0.0.1:{port}", "--tls", "files",
                   "--tls-cert", str(cert), "--tls-key", str(key)]
        code, out = self.run_lgw("--timeout", "180", "install", *options, "--admin-email", ADMIN)
        self.check(code == 0 and out["changed"], "install con --tls files")
        if code != 0:
            return
        copies = self.dir / "secrets/tls"
        mode = lambda p: stat.S_IMODE(p.stat().st_mode)
        self.check(mode(copies / "key.pem") == 0o600 and (copies / "cert.pem").read_bytes()
                   == cert.read_bytes(), "certificato e chiave copiati in secrets/tls (chiave 600)")
        self.check(served(port) == first, "Caddy usa il certificato indicato")

        # The renewal writes new files and renames them over the old ones: new inodes.
        new_cert, new_key = person / "new-cert.pem", person / "new-key.pem"
        self_signed(new_cert, new_key, "prova-b")
        renewed = der(new_cert)
        old_key = key.read_bytes()
        os.replace(new_cert, cert)
        os.replace(new_key, key)
        context = ssl._create_unverified_context()
        thread, outcome = self.long_poll(
            lambda: http.client.HTTPSConnection("127.0.0.1", port, timeout=20, context=context))
        code, out = self.run_lgw("reload")
        self.check(code == 0 and out["changed"] and out["result"]["certificate_changed"],
                   "reload dopo il rinnovo: certificate_changed")
        self.check(served(port) == renewed, "Caddy usa il certificato rinnovato")
        thread.join(30)
        self.check(outcome.get("status") == 304 and outcome.get("seconds", 0) > 7,
                   f"la richiesta in corso arriva in fondo ({outcome})")
        code, out = self.run_lgw("reload")
        self.check(code == 0 and not out["changed"], "reload ripetuto: changed false")

        # A key that is not the one of the certificate: the check of the form passes, Caddy
        # refuses it, and keeps the certificate it has.
        renewed_key = key.read_bytes()
        key.write_bytes(old_key)
        code, out = self.run_lgw("reload")
        self.check(code == 4 and out["error"]["code"] == "tls.files_invalid",
                   "chiave che non combacia: tls.files_invalid")
        self.check(served(port) == renewed, "Caddy tiene il certificato di prima")
        self.check(der(copies / "cert.pem") == renewed, "le copie tornano quelle di prima")
        self.reconfigure(port, key, renewed_key, renewed)
        self.no_secret_outside("con --tls files")
        code, out = self.run_lgw("--confirm", "uninstall", "--purge-data")
        self.check(code == 0 and not any(self.dir.iterdir()), "disinstallazione completa")

    def reconfigure(self, port: int, key: pathlib.Path, right_key: bytes, renewed: bytes):
        """ADR-0048: lgw reconfigure to another port, first with the key that does not
        match, which Caddy refuses, then with the right one."""
        old_url = f"https://127.0.0.1:{port}"
        new_port = free_port()
        new_url = f"https://127.0.0.1:{new_port}"
        env = self.dir / "secrets/control-plane.env"
        code, out = self.run_lgw("reconfigure", "--public-url", new_url)
        self.check(code == 3 and out["error"]["code"] == "confirmation.required"
                   and json.loads((self.dir / "state.json").read_text())["options"]["public_url"]
                   == old_url, "reconfigure senza conferma: il piano, e nulla cambia")

        code, out = self.run_lgw("--confirm", "reconfigure", "--public-url", new_url)
        self.check(code == 4 and out["error"]["code"] == "tls.files_invalid",
                   "reconfigure con la chiave che non combacia: tls.files_invalid")
        state = json.loads((self.dir / "state.json").read_text())
        self.check(state["options"]["public_url"] == old_url
                   and env_value(env, "GATEWAY_PUBLIC_URL") == old_url
                   and served(port) == renewed and not port_open(new_port),
                   "rifiutato da Caddy: URL, piano di controllo e Caddy restano com'erano")

        key.write_bytes(right_key)
        code, out = self.run_lgw("--confirm", "reconfigure", "--public-url", new_url)
        self.check(code == 0 and out["changed"] and out["result"]["public_ports"] == [80, new_port]
                   and out["result"]["gateway_url_updated"],
                   f"reconfigure con la chiave giusta ({out.get('error') or out.get('result')})")
        self.check(served(new_port) == renewed and not port_open(port),
                   "Caddy sull'URL nuovo, con lo stesso certificato, e la porta vecchia libera")
        _, settings = self.run_lgw("api", "GET", "/installation/settings")
        self.check(env_value(env, "GATEWAY_PUBLIC_URL") == new_url
                   and settings["result"]["body"]["gateway_url"] == new_url,
                   "il piano di controllo e gateway_url sull'URL nuovo")
        code, out = self.run_lgw("--confirm", "reconfigure", "--public-url", new_url)
        self.check(code == 0 and not out["changed"], "reconfigure ripetuto: changed false")

    def client_address(self, port: int):
        """ADR-0047: through Caddy the control plane sees who connects, and believes what
        a proxy writes only if the installation trusts that proxy. Each settings change
        goes through Caddy from an address of the host outside 127.0.0.0/8, with headers
        that claim other addresses; the audit says which address counted. The change
        counts with the settings of before, so each step checks the previous one."""
        print("L'indirizzo del client attraverso Caddy")
        host = next((a for a in subprocess.run(["hostname", "-I"], capture_output=True,
                                               text=True).stdout.split()
                     if ":" not in a and not a.startswith("127.")), None)
        self.check(host is not None, f"un indirizzo dell'host fuori da 127.0.0.0/8 ({host})")
        if host is None:
            return
        token = (self.dir / "secrets" / "admin-token").read_text().strip()
        claims = {"X-Forwarded-For": "203.0.113.7", "Forwarded": "for=198.51.100.9"}

        def change(**fields) -> str:
            _, out = self.run_lgw("api", "GET", "/installation/settings")
            body = {**out["result"]["body"], **fields}
            conn = http.client.HTTPConnection(host, port, timeout=30)
            conn.request("PUT", "/admin/v1/installation/settings", json.dumps(body),
                         {"Authorization": f"Bearer {token}", "If-Match": out["result"]["etag"],
                          "Content-Type": "application/json", **claims})
            status = conn.getresponse().status
            conn.close()
            self.check(status == 200, f"impostazioni cambiate attraverso Caddy ({status})")
            _, out = self.run_lgw("api", "GET",
                                  "/audit-events?action=installation.settings_updated&limit=1")
            return out["result"]["body"]["data"][0]["source_ip"] or ""

        _, out = self.run_lgw("api", "GET", "/installation/settings")
        proxies = out["result"]["body"]["trusted_proxies"]
        caller = change(client_address_header="forwarded")
        self.check(caller not in ("", "127.0.0.1", "203.0.113.7", "198.51.100.9"),
                   f"X-Forwarded-For scritto dal client non conta: conta chi si collega ({caller})")
        seen = change(trusted_proxies=[*proxies, f"{caller}/32"])
        self.check(seen == caller, f"Forwarded scritto dal client non conta ({seen})")
        seen = change(client_address_header="x-forwarded-for")
        self.check(seen == "198.51.100.9", f"da un proxy fidato vale il suo Forwarded ({seen})")
        seen = change(trusted_proxies=proxies)
        self.check(seen == "203.0.113.7",
                   f"da un proxy fidato vale il suo X-Forwarded-For ({seen})")

    def backup_and_restore(self, port: int):
        print("Backup e ripristino")
        mode = lambda p: stat.S_IMODE(p.stat().st_mode)
        code, out = self.run_lgw("backup")
        dump = pathlib.Path(out["result"]["file"]) if code == 0 else self.dir / "missing"
        self.check(code == 0 and dump.parent == self.dir / "backups" and mode(dump) == 0o600
                   and dump.read_bytes()[:5] == b"PGDMP"
                   and out["result"]["bytes"] == dump.stat().st_size,
                   "backup: un dump di pg_dump in backups/, con permessi 600")
        code, out = self.run_lgw("backup", "--out", str(dump))
        self.check(code == 2 and out["error"]["code"] == "usage.invalid",
                   "backup non sovrascrive un file")

        # A change after the backup, which the restore takes away. It reaches the nodes:
        # the node of slot a gets a snapshot newer than the ones of the restored control
        # plane, which it would refuse if it kept its disk copy.
        code, out = self.run_lgw("api", "GET", "/installation/settings")
        before = out["result"]["body"]
        # --field and --set, as the guide uses them: read, change a part, write back.
        def field(pointer: str) -> str:
            return subprocess.run([self.lgw, "--dir", str(self.dir), "api", "GET",
                                   "/installation/settings", "--field", pointer],
                                  capture_output=True, text=True).stdout
        etag = field("/etag")
        self.check(etag == out["result"]["etag"] + "\n", "lgw api --field /etag stampa solo l'etag")
        body = self.dir.parent / "settings.json"
        body.write_text(field("/body"))
        self.check(json.loads(body.read_text()) == before,
                   "lgw api --field /body stampa il corpo, in JSON")
        limit = before.get("node_max_disconnected_seconds")
        code, out = self.run_lgw("api", "PUT", "/installation/settings", "--body-file",
                                 str(body), "--set",
                                 f"/node_max_disconnected_seconds={(limit or 86400) + 1}",
                                 "--if-match", etag.strip())
        body.unlink()
        self.check(code == 0, "una modifica dopo il backup")

        # A dump cut in half: pg_restore stops, psql gets no COMMIT, nothing changes.
        broken = self.dir / "backups" / "broken.dump"
        whole = dump.read_bytes()
        broken.write_bytes(whole[: len(whole) // 2])
        code, out = self.run_lgw("--confirm", "--timeout", "180", "restore", str(broken))
        broken.unlink()
        self.check(code == 1 and out["error"]["code"] == "internal.error",
                   "un backup troncato: restore fallisce")
        code, out = self.run_lgw("api", "GET", "/installation/settings")
        self.check(code == 0 and out["result"]["body"].get("node_max_disconnected_seconds")
                   == (limit or 86400) + 1,
                   "il database è rimasto com'era, e il piano di controllo risponde")
        active = json.loads((self.dir / "state.json").read_text())["active_slot"]
        self.check(active == "a", "lo slot attivo non cambia")

        code, out = self.run_lgw("restore", str(dump))
        self.check(code == 3 and out["error"]["code"] == "confirmation.required"
                   and len(out["error"]["details"]["plan"]) == 5,
                   "restore senza --confirm: solo il piano")
        for back_to in ("b", "a"):
            started = time.monotonic()
            code, out = self.run_lgw("--confirm", "--timeout", "180", "restore", str(dump))
            safety = pathlib.Path(out.get("result", {}).get("safety_backup", "/missing"))
            self.check(code == 0 and safety.exists() and mode(safety) == 0o600
                       and safety != dump,
                       f"restore riesce in {time.monotonic() - started:.0f} s, "
                       "con una copia di sicurezza")
            active = json.loads((self.dir / "state.json").read_text())["active_slot"]
            self.check(active == back_to, f"nodo nuovo in servizio nello slot {back_to}")
            code, out = self.run_lgw("status")
            states = {s["name"]: (s["state"], s.get("ready")) for s in out["result"]["services"]}
            old = "a" if back_to == "b" else "b"
            self.check(states[f"gateway-{back_to}"] == ("running", True)
                       and states[f"gateway-{old}"][0] == "stopped"
                       and states[f"bifrost-{old}"][0] == "stopped",
                       f"slot {back_to} pronto, slot {old} fermo")
            code, out = self.run_lgw("api", "GET", "/installation/settings")
            self.check(code == 0
                       and out["result"]["body"].get("node_max_disconnected_seconds") == limit,
                       "la modifica fatta dopo il backup non c'è più")
            status, _ = get(port, "/v1/models")
            self.check(status == 401, f"Caddy manda /v1 al nodo dello slot {back_to} ({status})")
            code, out = self.run_lgw("logs", f"gateway-{back_to}", "--since", "5m")
            refused = [l for l in out["result"]["lines"] if "refused snapshot" in l]
            self.check(code == 0 and not refused,
                       f"il nodo dello slot {back_to} accetta gli snapshot del piano di controllo")
            for line in refused[:2]:
                print(f"       {line[:200]}")
        self.no_secret_outside("dopo il ripristino")

    def show_logs(self):
        if not (self.dir / "state.json").exists() or not self.lgw:
            return
        for service in ("control-plane", "gateway", "caddy"):
            done = subprocess.run([self.lgw, "--dir", str(self.dir), "logs", service,
                                   "--lines", "30"], capture_output=True, text=True)
            print(f"--- {service}\n{done.stdout}")

    def close(self):
        state = self.dir / "state.json"
        if state.exists():
            project = json.loads(state.read_text())["project"]
            subprocess.run(["docker", "compose", "-p", project, "--profile", "slot-a",
                            "--profile", "slot-b", "-f", str(self.dir / "compose.yaml"),
                            "down", "--volumes", "--remove-orphans"], capture_output=True)
        subprocess.run(["docker", "rm", "-f", "-v", self.registry], capture_output=True)
        # Also the images lgw pulled by digest from the local registry, which have no tag.
        repos = {target.rsplit(":", 1)[0] for target in self.pushed}
        listed = subprocess.run(["docker", "images", "--digests", "--format",
                                 "{{.Repository}}@{{.Digest}}"],
                                capture_output=True, text=True).stdout.split()
        for target in self.pushed + [r for r in listed if r.split("@")[0] in repos]:
            subprocess.run(["docker", "rmi", target], capture_output=True)
        shutil.rmtree(self.tmp, ignore_errors=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--control-plane", default="lgw/control-plane:smoke")
    parser.add_argument("--gateway", default="lgw/gateway:smoke")
    args = parser.parse_args()
    check = Check(args.control_plane, args.gateway)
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
