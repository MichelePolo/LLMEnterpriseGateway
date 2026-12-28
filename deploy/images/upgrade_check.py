"""Prova di `lgw upgrade` e `lgw rollback` su questo host (fase 7.5, ADR-0043 e ADR-0044).

Uso: python3 deploy/images/upgrade_check.py [--control-plane IMMAGINE] [--gateway IMMAGINE]

Servono le immagini della prova di fumo (vedi smoke.py) e Docker con il plugin compose.
Lo script:

1. carica in un registro locale due versioni delle immagini, con digest diversi: la
   seconda aggiunge solo un'etichetta;
2. compila due lgw dagli stessi sorgenti, 0.90.0 e 0.91.0, ognuno con le sue immagini e
   con i rilasci su un server finto con la forma dell'API di GitHub, che chiede il token
   dei rilasci;
3. installa la 0.90.0 con i due token, del registro e dei rilasci (ADR-0046), dopo aver
   visto rifiutare un token dei rilasci sbagliato prima di toccare l'host; poi prova gli
   errori di upgrade: versione più vecchia, rilascio che non c'è, checksum sbagliato;
4. aggiorna alla 0.91.0 con il lgw della 0.90.0, che scarica quello della 0.91.0 e gli
   passa il comando; il file arriva da un rinvio verso un altro host, che non deve
   ricevere il token. Il token del registro non arriva mai al server dei rilasci, né quello
   dei rilasci al registro. Intanto chiede /v1 attraverso Caddy ogni 50 ms: nessuna richiesta
   deve andare persa. Poi controlla versione, slot, immagini, bin/lgw e che ripetere non
   cambi nulla;
5. simula una migrazione del piano di controllo nuovo e torna indietro con rollback: il
   database torna dal backup, e il piano di controllo della 0.90.0 riparte. Poi
   riaggiorna e toglie tutto.

Ogni uscita JSON di lgw è validata con lo schema, se c'è il modulo jsonschema. Alla fine
lo script toglie container, volumi, registro e cartella, anche se un controllo fallisce.
Esce con 0 se tutti i controlli passano, 1 altrimenti.
"""
import argparse, base64, hashlib, http.server, json, os, pathlib, shutil, subprocess, sys
import threading, time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from install_check import ADMIN, REGISTRY, ROOT, Check, docker, free_port, get  # noqa: E402

OLD, NEW, BROKEN = "0.90.0", "0.91.0", "0.92.0"
# Two read tokens, each for its own service (ADR-0046).
REGISTRY_TOKEN = "lgw-upgrade-check-registry-0123456789"
RELEASES_TOKEN = "lgw-upgrade-check-releases-0123456789"
# A migration the control plane of 0.90.0 does not know: it refuses to start on it.
FAKE_MIGRATION = ("INSERT INTO _sqlx_migrations (version, description, success, checksum,"
                  " execution_time) VALUES (99990101000000, 'upgrade check', true, '\\x00', 0)")


class Releases(http.server.ThreadingHTTPServer):
    """The releases API of GitHub, as far as lgw reads it: a release by tag, its assets
    by API URL with Accept application/octet-stream, a redirect to the file."""

    def __init__(self):
        super().__init__(("127.0.0.1", 0), ReleaseHandler)
        self.files: dict[str, bytes] = {}
        self.tags: dict[str, list[str]] = {}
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
        if self.path.startswith("/download/"):
            name = self.path.removeprefix("/download/")
            return self.send(200, server.files[name]) if name in server.files else self.send(404)
        auth = self.headers.get("Authorization")
        if auth is None:
            return self.send(404)  # what GitHub says of a private repository
        if auth != f"Bearer {RELEASES_TOKEN}":
            return self.send(401)  # bad credentials
        prefix = "/repos/o/r/releases/tags/"
        if self.path.startswith(prefix):
            tag = self.path.removeprefix(prefix)
            if tag not in server.tags:
                return self.send(404)
            assets = [{"name": name.split("/")[-1], "url": f"{server.base}/assets/{name}"}
                      for name in server.tags[tag]]
            return self.send(200, json.dumps({"tag_name": tag, "assets": assets}).encode(),
                             {"Content-Type": "application/json"})
        if self.path.startswith("/assets/"):
            if self.headers.get("Accept") != "application/octet-stream":
                return self.send(415)
            name = self.path.removeprefix("/assets/")
            # Another host, like the storage of GitHub: the token must not follow.
            other = server.base.replace("127.0.0.1", "localhost")
            return self.send(302, headers={"Location": f"{other}/download/{name}"})
        self.send(404)


class Upgrade(Check):
    def __init__(self, cp_image: str, gw_image: str):
        super().__init__(cp_image, gw_image)
        self.releases = Releases()
        threading.Thread(target=self.releases.serve_forever, daemon=True).start()
        self.binaries: dict[str, str] = {}

    def prepare(self):
        print("Registro locale, due versioni delle immagini")
        port = free_port()
        docker("run", "-d", "--name", self.registry, "-p", f"127.0.0.1:{port}:5000", REGISTRY)
        refs: dict[str, dict[str, str]] = {OLD: {}, NEW: {}}
        for version in (OLD, NEW):
            for name, source in self.sources.items():
                target = f"127.0.0.1:{port}/lgw/{name}:{version}"
                # The new version differs only by a label: another digest, same code.
                dockerfile = f"FROM {source}\nLABEL lgw.check.version={version}\n"
                subprocess.run(["docker", "build", "--quiet", "-t", target, "-"],
                               input=dockerfile, text=True, capture_output=True, check=True)
                for _ in range(20):
                    if subprocess.run(["docker", "push", "--quiet", target],
                                      capture_output=True).returncode == 0:
                        break
                    time.sleep(0.5)
                digests = json.loads(docker("image", "inspect", "--format",
                                            "{{json .RepoDigests}}", target))
                pinned = next(d for d in digests if d.startswith(f"127.0.0.1:{port}/"))
                refs[version][name] = f"{target}@{pinned.split('@')[1]}"
                docker("rmi", target, check=False)
                docker("rmi", pinned, check=False)
                self.pushed.append(target)
        self.refs = refs
        self.check(refs[OLD]["control-plane"] != refs[NEW]["control-plane"],
                   "due versioni, con digest diversi")

        print("Due lgw dagli stessi sorgenti")
        target_dir = ROOT / "target/upgrade-check"
        for version in (OLD, NEW):
            env = dict(os.environ, LGW_BUILD_VERSION=version,
                       LGW_CONTROL_PLANE_IMAGE=refs[version]["control-plane"],
                       LGW_GATEWAY_IMAGE=refs[version]["gateway"],
                       LGW_RELEASES_URL=f"{self.releases.base}/repos/o/r/releases",
                       CARGO_TARGET_DIR=str(target_dir))
            subprocess.run(["cargo", "build", "--quiet", "-p", "lgw-cli"], cwd=ROOT, env=env,
                           check=True)
            binary = self.tmp / f"lgw-{version}"
            shutil.copy2(target_dir / "debug/lgw", binary)
            self.binaries[version] = str(binary)
        self.lgw = self.binaries[OLD]

        new = pathlib.Path(self.binaries[NEW]).read_bytes()
        files = self.releases.files
        files[f"v{NEW}/lgw"] = new
        files[f"v{NEW}/SHA256SUMS"] = f"{hashlib.sha256(new).hexdigest()}  lgw\n".encode()
        files[f"v{BROKEN}/lgw"] = new + b"tampered"
        files[f"v{BROKEN}/SHA256SUMS"] = files[f"v{NEW}/SHA256SUMS"]
        for version in (NEW, BROKEN):
            self.releases.tags[f"v{version}"] = [f"v{version}/lgw", f"v{version}/SHA256SUMS"]
        # The release of the installed lgw, which `install` reads to check the token.
        self.releases.tags[f"v{OLD}"] = []

    def state(self) -> dict:
        return json.loads((self.dir / "state.json").read_text())

    def token_in_docker_config(self, token: str) -> bool:
        """Whether `token` is in the docker config of the installation, also as the
        base64 of user:token that docker login writes."""
        config = self.dir / "secrets/docker/config.json"
        if not config.is_file():
            return False
        text = config.read_text()
        decoded = [base64.b64decode(entry.get("auth", "")).decode(errors="replace")
                   for entry in json.loads(text).get("auths", {}).values()]
        return token in text or any(token in d for d in decoded)

    def services(self) -> dict:
        code, out = self.run_lgw("status")
        return {s["name"]: (s["state"], s.get("ready")) for s in out["result"]["services"]}

    def image_of(self, service: str) -> str:
        """The image reference the running container of `service` was created with."""
        project = self.state()["project"]
        ids = docker("ps", "-q", "--filter", f"label=com.docker.compose.project={project}",
                     "--filter", f"label=com.docker.compose.service={service}").split()
        return docker("inspect", "--format", "{{.Config.Image}}", ids[0]) if ids else ""

    def psql(self, sql: str) -> str:
        project = self.state()["project"]
        return subprocess.run(
            ["docker", "compose", "-p", project, "--profile", "slot-a", "--profile", "slot-b",
             "-f", str(self.dir / "compose.yaml"), "exec", "-T", "postgres",
             "psql", "-U", "gateway", "-d", "gateway", "-tAc", sql],
            capture_output=True, text=True, check=True).stdout.strip()

    def run(self) -> bool:
        self.prepare()
        port = free_port()
        tokens = {"registry": REGISTRY_TOKEN, "releases": RELEASES_TOKEN,
                  "wrong": "lgw-upgrade-check-wrong-0123456789"}
        for name, value in tokens.items():
            (self.tmp / f"{name}-token").write_text(value + "\n")
        endpoint = "https://collector.invalid:4318/v1/traces"
        options = ["--otel-traces-endpoint", endpoint,
                   "--public-url", f"http://127.0.0.1:{port}", "--tls", "off",
                   "--admin-email", ADMIN,
                   "--registry-token-file", str(self.tmp / "registry-token")]

        print(f"Installazione della {OLD}")
        code, out = self.run_lgw("install", *options,
                                 "--releases-token-file", str(self.tmp / "wrong-token"))
        self.check(code == 4 and out.get("error", {}).get("code") == "release.unauthorized"
                   and not (self.dir / "state.json").exists(),
                   "un token dei rilasci rifiutato: release.unauthorized, l'host non cambia")
        code, out = self.run_lgw("--timeout", "180", "install", *options,
                                 "--releases-token-file", str(self.tmp / "releases-token"))
        self.check(code == 0 and out["result"]["version"] == OLD, f"install della {OLD}")
        if code != 0:
            return False
        self.check_traces(endpoint)
        bin_lgw = self.dir / "bin/lgw"
        self.check(os.readlink(bin_lgw) == f"lgw-{OLD}", f"bin/lgw punta al lgw della {OLD}")
        for name, label, value in (("registry", "del registro", REGISTRY_TOKEN),
                                   ("releases", "dei rilasci", RELEASES_TOKEN)):
            kept = self.dir / f"secrets/{name}-token"
            self.check(kept.read_text() == value and kept.stat().st_mode & 0o777 == 0o600,
                       f"il token {label} è tenuto in secrets/{name}-token, con permessi 600")
        self.check(not self.token_in_docker_config(RELEASES_TOKEN),
                   "il token dei rilasci non arriva alla configurazione di docker")
        self.lgw = str(bin_lgw)

        print("Errori di upgrade")
        code, out = self.run_lgw("upgrade", "--to", "0.89.0")
        self.check(code == 6 and out["error"]["code"] == "upgrade.older_version",
                   "una versione più vecchia: upgrade.older_version")
        code, out = self.run_lgw("upgrade", "--to", "0.99.0")
        self.check(code == 2 and out["error"]["code"] == "release.not_found",
                   "un rilascio che non c'è: release.not_found")
        code, out = self.run_lgw("upgrade", "--to", BROKEN)
        self.check(code == 4 and out["error"]["code"] == "release.checksum_mismatch"
                   and not (self.dir / f"bin/lgw-{BROKEN}").exists(),
                   "un lgw che non corrisponde al checksum: scartato")
        self.check(self.state()["version"] == OLD, "dopo gli errori nulla è cambiato")

        print(f"Aggiornamento alla {NEW}")
        statuses: list[int] = []
        stop = threading.Event()

        def traffic():
            while not stop.is_set():
                try:
                    statuses.append(get(port, "/v1/models")[0])
                except OSError:
                    statuses.append(0)
                time.sleep(0.05)

        poller = threading.Thread(target=traffic)
        poller.start()
        started = time.monotonic()
        try:
            code, out = self.run_lgw("--timeout", "180", "upgrade", "--to", NEW)
        finally:
            time.sleep(1)
            stop.set()
            poller.join()
        result = out.get("result", {})
        self.check(code == 0 and out["lgw_version"] == NEW and result.get("from") == OLD
                   and result.get("to") == NEW,
                   f"upgrade riesce in {time.monotonic() - started:.0f} s, eseguito dal lgw "
                   f"della {NEW}")
        self.check(any(path.startswith("/repos/") and auth == f"Bearer {RELEASES_TOKEN}"
                       for path, auth in self.releases.seen),
                   "il rilascio è chiesto con il token dei rilasci tenuto")
        self.check(not any(REGISTRY_TOKEN in auth for _, auth in self.releases.seen),
                   "il token del registro non arriva mai al server dei rilasci")
        self.check(not self.token_in_docker_config(RELEASES_TOKEN),
                   "il token dei rilasci non arriva alla configurazione di docker")
        downloads = [auth for path, auth in self.releases.seen if path.startswith("/download/")]
        self.check(downloads and not any(downloads),
                   f"il rinvio verso un altro host non porta il token ({len(downloads)} file)")
        lost = [s for s in statuses if s != 401]
        self.check(len(statuses) > 20 and not lost,
                   f"nessuna richiesta persa durante l'aggiornamento ({len(statuses)} richieste, "
                   f"{len(lost)} senza risposta del nodo: {sorted(set(lost))})")
        self.check([w["code"] for w in out.get("warnings", [])]
                   == ["limits.per_node_during_upgrade"],
                   "avviso limits.per_node_during_upgrade, senza Valkey")
        backup = pathlib.Path(result.get("backup", "/missing"))
        self.check(backup.is_file() and backup.read_bytes()[:5] == b"PGDMP",
                   "backup del database prima dell'aggiornamento")
        state = self.state()
        self.check(state["version"] == NEW and state["active_slot"] == "b"
                   and state["previous"]["version"] == OLD,
                   "state.json: versione nuova, slot b, versione di prima ricordata")
        services = self.services()
        self.check(services["gateway-b"] == ("running", True)
                   and services["gateway-a"][0] == "stopped"
                   and services["control-plane"] == ("running", True),
                   "piano di controllo e slot b pronti, slot a fermo")
        self.check(self.image_of("control-plane") == self.refs[NEW]["control-plane"]
                   and self.image_of("gateway-b") == self.refs[NEW]["gateway"],
                   "piano di controllo e nodo con le immagini nuove")
        self.check(os.readlink(bin_lgw) == f"lgw-{NEW}", f"bin/lgw punta al lgw della {NEW}")
        code, out = self.run_lgw("logs", "gateway-b", "--since", "5m")
        self.check(code == 0 and not any("refused snapshot" in l for l in out["result"]["lines"]),
                   "il nodo nuovo accetta gli snapshot")
        code, out = self.run_lgw("upgrade", "--to", NEW)
        self.check(code == 0 and not out["changed"], "upgrade ripetuto: nulla cambia")

        self.check_traces(endpoint)

        print("Ritorno indietro")
        self.psql(FAKE_MIGRATION)
        code, out = self.run_lgw("rollback")
        plan = out["error"]["details"]["plan"] if code == 3 else []
        self.check(code == 3 and any("ripristina il database" in step for step in plan),
                   "rollback senza --confirm: il piano dice che ripristina il database")
        started = time.monotonic()
        code, out = self.run_lgw("--confirm", "--timeout", "180", "rollback")
        result = out.get("result", {})
        self.check(code == 0 and result.get("to") == OLD and result.get("database_restored")
                   and result.get("active_slot") == "a",
                   f"rollback riesce in {time.monotonic() - started:.0f} s, con il database "
                   "ripristinato")
        services = self.services()
        self.check(services["control-plane"] == ("running", True)
                   and services["gateway-a"] == ("running", True)
                   and services["gateway-b"][0] == "stopped",
                   f"il piano di controllo della {OLD} riparte: la migrazione nuova non c'è più")
        self.check(self.psql("SELECT count(*) FROM _sqlx_migrations WHERE version = 99990101000000")
                   == "0", "la riga della migrazione simulata è sparita")
        self.check(self.image_of("control-plane") == self.refs[OLD]["control-plane"]
                   and self.image_of("gateway-a") == self.refs[OLD]["gateway"],
                   "piano di controllo e nodo con le immagini di prima")
        self.check("previous" not in self.state() and os.readlink(bin_lgw) == f"lgw-{OLD}",
                   f"nessuna versione di prima; bin/lgw torna al lgw della {OLD}")
        code, out = self.run_lgw("--confirm", "rollback")
        self.check(code == 6 and out["error"]["code"] == "rollback.no_previous",
                   "un secondo rollback: rollback.no_previous")

        self.check_traces(endpoint)

        print("Di nuovo avanti")
        replacement = "https://second.invalid/v1/traces"
        code, out = self.run_lgw("--timeout", "180", "upgrade", "--to", NEW,
                                 "--otel-traces-endpoint", replacement)
        self.check(code == 0 and out["result"]["active_slot"] == "b",
                   f"upgrade alla {NEW} di nuovo, con il lgw già scaricato")
        self.check_traces(replacement)
        code, out = self.run_lgw("upgrade", "--to", NEW, "--no-otel-traces")
        self.check(code == 0 and out["changed"] and self.state()["active_slot"] == "a",
                   "spegnere le tracce alla stessa versione cambia slot")
        self.check_traces()
        code, out = self.run_lgw("upgrade", "--to", NEW, "--no-otel-traces")
        self.check(code == 0 and not out["changed"], "tracce già spente, nessun cambio")
        self.no_secret_outside("dopo aggiornamenti e ritorno")
        code, out = self.run_lgw("--confirm", "uninstall", "--purge-data")
        self.check(code == 0 and not any(self.dir.iterdir()), "uninstall --purge-data")
        return not self.failures

    def close(self):
        self.releases.shutdown()
        super().close()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--control-plane", default="lgw/control-plane:smoke")
    parser.add_argument("--gateway", default="lgw/gateway:smoke")
    args = parser.parse_args()
    check = Upgrade(args.control_plane, args.gateway)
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
