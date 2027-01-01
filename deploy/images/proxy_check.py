"""Prova dell'uscita da un proxy aziendale (fase 10.2, ADR-0067).

Uso: python3 deploy/images/proxy_check.py --lgw FILE [--registry CONTAINER]

È il criterio d'uscita della 10.2 (docs/roadmap.md): su una rete senza uscita diretta,
un'installazione raggiunge un provider e l'identity provider solo attraverso il proxy, e le
destinazioni vietate restano vietate. Servono il lgw statico della prova del rilascio e il
registro locale da cui ha preso le immagini (publish.py), con il suo container. Lo script:

1. crea una rete interna, senza uscita, e ci mette un host di prova: un Docker dentro Docker,
   dove lgw installa come su un server. L'unica via verso l'esterno è un proxy con password
   (proxy_world.py), che registra ogni tentativo. Dietro il proxy ci sono un provider, Anthropic
   e un identity provider finti, con certificati di una CA di prova; il resto è Internet vero;
2. prova `lgw check` senza proxy, con una password sbagliata e con quella giusta;
3. installa: Docker scarica le immagini dal proxy, e Bifrost il suo catalogo;
4. usa il provider finto dal nodo, Anthropic da Bifrost e l'identity provider dal piano di
   controllo, e controlla che cosa è arrivato al proxy e ai server;
5. prova le destinazioni vietate: nessuna deve comparire nel registro del proxy;
6. cambia la password del proxy con `lgw upgrade`, e controlla che `install` e `reconfigure`
   rispettino il proxy registrato.

Nessuna uscita di lgw contiene i segreti. Serve Internet, e Docker con i container
privilegiati. Alla fine toglie container, volumi, rete, cartelle e le immagini che ha scaricato
lui. Esce con 0 se tutti i controlli passano, 1 altrimenti. Solo libreria standard, più
jsonschema facoltativo.
"""
import argparse, http.client, json, pathlib, secrets, shutil, subprocess, sys, tempfile
import urllib.parse

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from confine_check import PYTHON, present  # noqa: E402
from install_check import REGISTRY, docker, validator  # noqa: E402
from proxy_world import ANTHROPIC, IDP, PROVIDER, REFUSED  # noqa: E402
from smoke import wait_for  # noqa: E402

HERE = pathlib.Path(__file__).resolve().parent
# The host of the proof, pinned like every other image.
HOST_IMAGE = ("docker.io/library/docker:29-dind@sha256:"
              "2e5afaf0dca61bfd7da2939d4d446772b9fdcd2f9da0d18a4613d4a454dfb30c")
ADMIN = "admin@example.test"
DOMAIN = "example.test"
PORT = 8080
CATALOG = "getbifrost.ai"


class Proxy:
    def __init__(self, lgw: pathlib.Path, registry: str):
        self.lgw, self.release_registry = lgw.resolve(), registry
        run = secrets.token_hex(3)
        self.net = f"lgw-proxy-check-{run}"
        self.world, self.host, self.registry = (f"{self.net}-{n}" for n in ("world", "host", "registry"))
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="lgw-proxy-check-"))
        self.failures: list[str] = []
        self.outputs: list[str] = []
        self.secrets: list[str] = []
        self.validator = validator()
        self.images = [i for i in (PYTHON, HOST_IMAGE) if not present(i)]
        self.version = ""
        self.ip = self.org = self.key = ""

    def check(self, ok: bool, label: str):
        print(f"  {'ok ' if ok else 'NO '} {label}")
        if not ok:
            self.failures.append(label)

    # The host of the proof.

    def on_host(self, *args: str, data: str | None = None, timeout: int = 600):
        return subprocess.run(["docker", "exec", "-i", self.host, *args], input=data,
                              capture_output=True, text=True, timeout=timeout)

    def run_lgw(self, *args: str, data: str | None = None) -> dict:
        done = self.on_host("/lgw", "--json", "--timeout", "180", *args, data=data)
        self.outputs.append(done.stdout + done.stderr)
        for line in done.stderr.splitlines():
            if line.startswith("·"):
                print(f"       {line}")
        try:
            out = json.loads(done.stdout)
        except json.JSONDecodeError:
            raise RuntimeError(f"lgw {args[0]}: no JSON on stdout: {done.stderr.strip()[-1000:]}")
        errors = [e.message for e in self.validator.iter_errors(out)] if self.validator else []
        if errors or out["exit_code"] != done.returncode:
            raise RuntimeError(f"lgw {args[0]} broke its contract: {errors[:1]}")
        if not out["ok"]:
            print(f"       {out['error']['code']}: {out['error']['message']}")
        return out

    def api(self, method: str, path: str, body=None, *args: str) -> dict:
        """The output of `lgw api`."""
        if body is not None:
            self.on_host("sh", "-c", "cat > /tmp/body.json", data=json.dumps(body))
            args = ("--body-file", "/tmp/body.json", *args)
        return self.run_lgw("api", method, path, *args)

    def made(self, path: str, body: dict, *args: str) -> dict:
        out = self.api("POST", path, body, *args)
        if not out["ok"]:
            raise RuntimeError(f"POST {path}: {out['error']}")
        return out["result"]["body"]

    def request(self, method: str, path: str, body=None, headers=None):
        """A request to the gateway through Caddy, as a client: status, headers, document."""
        conn = http.client.HTTPConnection(self.ip, PORT, timeout=60)
        try:
            conn.request(method, path, json.dumps(body) if body is not None else None,
                         {"content-type": "application/json", **(headers or {})})
            resp = conn.getresponse()
            data = resp.read()
            try:
                document = json.loads(data or b"null")
            except json.JSONDecodeError:
                document = data.decode(errors="replace")
            return resp.status, {k.lower(): v for k, v in resp.getheaders()}, document
        finally:
            conn.close()

    # What the proxy and the servers behind it saw.

    def seen(self) -> list[dict]:
        lines = docker("logs", self.world).splitlines()
        return [json.loads(line) for line in lines if line.startswith("{")]

    def asked(self, since: int = 0) -> set[str]:
        return {e["proxy"] for e in self.seen()[since:] if "proxy" in e}

    def reached(self, host: str, since: int = 0) -> list[dict]:
        return [e for e in self.seen()[since:] if e.get("server") == host]

    def password(self, value: str):
        """The credentials the proxy wants from now on."""
        (self.tmp / "world/password").write_text(f"lgw:{value}")
        self.secrets.append(value)

    def given(self, name: str, value: str) -> str:
        """A file of the person on the host."""
        path = self.tmp / "input" / name
        path.write_text(value + "\n")
        path.chmod(0o600)
        return f"/input/{name}"

    def certificates(self):
        world = self.tmp / "world"

        def openssl(*args: str):
            subprocess.run(["openssl", *args], check=True, capture_output=True, cwd=world)
        curve = ("-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes")
        openssl("req", "-x509", *curve, "-days", "2", "-subj", "/CN=CA di prova",
                "-addext", "basicConstraints=critical,CA:TRUE", "-keyout", "ca.key", "-out", "ca.pem")
        openssl("req", *curve, "-subj", "/CN=server", "-keyout", "server.key", "-out", "server.csr")
        names = ",".join(f"DNS:{n}" for n in (PROVIDER, ANTHROPIC, IDP))
        (world / "names").write_text(f"subjectAltName={names}\nbasicConstraints=CA:FALSE\n")
        openssl("x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
                "-days", "2", "-extfile", "names", "-out", "server.pem")
        (world / "ca.key").unlink()
        shutil.copy(world / "ca.pem", self.tmp / "input/ca.pem")

    def start(self):
        print("Una rete senza uscita, con un proxy")
        for name in ("world", "input"):
            (self.tmp / name).mkdir(mode=0o700)
        self.certificates()
        first = secrets.token_hex(12) + "@:/$"
        self.password(first)
        docker("network", "create", "--internal", self.net)
        docker("run", "-d", "--name", self.world, "-v", f"{self.tmp / 'world'}:/world:ro",
               "-v", f"{HERE / 'proxy_world.py'}:/proxy_world.py:ro", PYTHON,
               "python3", "-u", "/proxy_world.py")
        docker("network", "connect", self.net, self.world)
        wait_for("the proxy", lambda: any(e.get("ready") for e in self.seen()), 30)
        address = docker("inspect", "--format",
                         f'{{{{(index .NetworkSettings.Networks "{self.net}").IPAddress}}}}', self.world)
        self.proxy = f"http://{address}:3128"
        login = f"lgw:{urllib.parse.quote(first, safe='')}"
        docker("run", "-d", "--privileged", "--name", self.host, "--network", self.net,
               "-v", f"{self.lgw}:/lgw:ro", "-v", f"{self.tmp / 'input'}:/input:ro",
               HOST_IMAGE, "dockerd", "--host=unix:///var/run/docker.sock",
               f"--https-proxy=http://{login}@{address}:3128")
        wait_for("Docker on the host", lambda: self.on_host("docker", "info").returncode == 0, 60)
        # The release registry, on the loopback of the host as lgw names it.
        docker("run", "-d", "--name", self.registry, "--network", f"container:{self.host}",
               "--volumes-from", self.release_registry, REGISTRY)
        self.ip = docker("inspect", "--format",
                         f'{{{{(index .NetworkSettings.Networks "{self.net}").IPAddress}}}}', self.host)
        names = self.on_host("nslookup", "-timeout=3", CATALOG).returncode
        direct = self.on_host("wget", "-q", "-T", "5", "-O", "/dev/null", "https://1.1.1.1/").returncode
        self.check(names != 0 and direct != 0, "l'host non esce direttamente e non conosce i nomi pubblici")

    def run(self) -> bool:
        self.start()
        base = ["--public-url", f"http://gateway.example.test:{PORT}", "--tls", "off"]
        right = self.given("proxy-auth", (self.tmp / "world/password").read_text())
        wrong = self.given("wrong", "lgw:sbagliata")
        through = ["--outbound-proxy", self.proxy, "--outbound-ca", "/input/ca.pem"]

        print("lgw check")
        out = self.run_lgw("check", *through, *base, "--outbound-proxy-auth-file", wrong)
        self.check(out.get("error", {}).get("code") == "outbound.proxy_refused",
                   "password sbagliata: outbound.proxy_refused")
        options = [*base, *through, "--outbound-proxy-auth-file", right]
        out = self.run_lgw("check", *options)
        self.check(out["ok"] and any(c["name"] == "proxy" and c["ok"] for c in out["result"]["checks"]),
                   "con il proxy e la password giusta l'host è pronto")

        print("Installazione")
        out = self.run_lgw("install", *options, "--admin-email", ADMIN)
        self.check(out["ok"] and out["result"]["setup_completed"], "lgw install")
        if not out["ok"]:
            return False
        self.version = out["result"]["version"]
        asked = self.asked()
        self.check(any("docker" in a for a in asked), "Docker ha scaricato le immagini dal proxy")
        self.check(f"{CATALOG}:443" in asked, "Bifrost ha scaricato il catalogo dal proxy")
        self.providers()
        self.identity_provider()
        self.forbidden()
        self.changes()

        leaks = [s for s in self.secrets for o in self.outputs if s in o]
        self.check(len(self.secrets) >= 5 and not leaks,
                   f"nessuno dei {len(self.secrets)} segreti nelle uscite di lgw")
        return not self.failures

    def model(self, name: str, provider: dict, upstream: str, *args: str) -> dict:
        made = self.made(f"/organizations/{self.org}/providers", provider, *args)
        deployment = self.made(f"/organizations/{self.org}/providers/{made['id']}/deployments",
                               {"name": name, "upstream_model": upstream})
        self.made(f"/organizations/{self.org}/models", {"name": name, "route": {
            "strategy": "priority", "targets": [{"deployment_id": deployment["id"], "priority": 0}]}})
        return made

    def ask(self, model: str) -> tuple[int, str]:
        """An answer of the gateway: the status and the whole document."""
        body = {"model": model, "max_tokens": 16, "messages": [{"role": "user", "content": "Ciao"}]}
        path = "/v1/messages" if model == "claude" else "/v1/chat/completions"
        status, _, document = self.request("POST", path, body, {"authorization": f"Bearer {self.key}"})
        return status, json.dumps(document, ensure_ascii=False)

    def answers(self, model: str, text: str) -> bool:
        def probe():
            status, document = self.ask(model)
            return status == 200 and text in document
        try:
            return bool(wait_for(f"an answer of {model}", probe, 60))
        except Exception:  # noqa: BLE001 - reported by the caller
            print(f"       {self.ask(model)}")
            return False

    def providers(self):
        print("I provider")
        self.org = self.api("GET", "/organizations")["result"]["body"]["data"][0]["id"]
        keys = {}
        for host in (PROVIDER, ANTHROPIC):
            # The fake servers know their own key by its beginning.
            keys[host] = f"{host}-{secrets.token_hex(16)}"
            self.secrets.append(keys[host])
        compatible = self.model(
            "finto", {"name": "Finto", "family": "openai_compatible", "on_premises": False,
                      "base_url": f"https://{PROVIDER}"}, "finto",
            "--secret-in", f"/credential={self.given('provider', keys[PROVIDER])}")
        self.model("claude", {"name": "Anthropic", "family": "anthropic"}, "claude-finto",
                   "--secret-in", f"/credential={self.given('anthropic', keys[ANTHROPIC])}")
        projects = self.api("GET", f"/organizations/{self.org}/projects")["result"]["body"]["data"]
        made = self.made(f"/organizations/{self.org}/projects/{projects[0]['id']}/keys", {"name": "prova"})
        self.key = self.on_host("cat", made["secret"]["saved_to"]).stdout.strip()
        self.secrets.append(self.key)

        for model, host, text, who in (("finto", PROVIDER, "dal provider", "nodo"),
                                       ("claude", ANTHROPIC, "da Anthropic", "Bifrost")):
            ok = self.answers(model, text)
            calls = [c for c in self.reached(host) if c["method"] == "POST"]
            self.check(ok and bool(calls) and all(c["own_key"] for c in calls)
                       and f"{host}:443" in self.asked(),
                       f"{who}: {host} risponde, dal proxy e con la sua credenziale")
        out = self.api("POST", f"/organizations/{self.org}/providers/{compatible['id']}/test")
        self.check(out["ok"] and out["result"]["body"].get("ok") is True,
                   "la prova di connessione passa dal proxy")

    def identity_provider(self):
        print("L'identity provider")
        secret = secrets.token_hex(16)
        self.secrets.append(secret)
        organization = self.api("GET", f"/organizations/{self.org}")
        out = self.api("PUT", f"/organizations/{self.org}/email-domains", {"allowed_email_domains": [DOMAIN]},
                       "--if-match", organization["result"]["etag"])
        if not out["ok"]:
            raise RuntimeError(f"email domains: {out['error']}")
        made = self.made(f"/organizations/{self.org}/identity-providers",
                         {"kind": "oidc", "display_name": "Azienda", "issuer": f"https://{IDP}",
                          "client_id": "lgw", "allowed_email_domains": [DOMAIN]},
                         "--secret-in", f"/client_secret={self.given('oidc', secret)}")
        status, headers, login = self.request("POST", "/admin/v1/auth/login",
                                              {"identity_provider_id": made["id"]})
        where = urllib.parse.urlsplit((login or {}).get("authorization_url") or "")
        self.check(status == 200 and where.netloc == IDP, "il login parte verso l'identity provider")
        state = urllib.parse.parse_qs(where.query).get("state", [""])[0]
        cookie = headers.get("set-cookie", "").split(";")[0]
        self.request("GET", "/admin/v1/auth/callback?" + urllib.parse.urlencode(
            {"code": "x", "state": state}), headers={"cookie": cookie})
        paths = {c["path"] for c in self.reached(IDP)}
        self.check({"/.well-known/openid-configuration", "/token"} <= paths and f"{IDP}:443" in self.asked(),
                   "il piano di controllo legge i metadati e scambia il codice dal proxy")

    def forbidden(self):
        print("Le destinazioni vietate")
        since = len(self.seen())
        for url in ("https://10.0.0.5", "https://127.0.0.1:8443", "https://169.254.169.254",
                    "https://metadata.google.internal", "https://intranet", f"http://{PROVIDER}"):
            out = self.api("POST", f"/organizations/{self.org}/providers",
                           {"name": url.split("//")[1], "family": "openai_compatible",
                            "on_premises": False, "base_url": url})
            problem = out.get("error", {}).get("details", {}).get("problem") or {}
            self.check("egress_denied" in json.dumps(problem), f"{url}: egress_denied")
        self.check(not self.asked(since), f"il proxy non ne ha vista nessuna {sorted(self.asked(since))}")

        made = self.model("rifiutato", {"name": "Rifiutato", "family": "openai_compatible",
                                        "on_premises": False, "base_url": f"https://{REFUSED}"}, "x")
        out = self.api("POST", f"/organizations/{self.org}/providers/{made['id']}/test")
        code = (out["result"]["body"].get("error") or {}).get("code")
        self.check(code == "proxy_refused", f"una destinazione che il proxy rifiuta: {code}")
        address = self.proxy.split("//")[1]

        def refused():
            status, document = self.ask("rifiutato")
            return (status, document) if status >= 500 else None
        status, document = wait_for("the refused model", refused, 60)
        self.check(address not in document and "proxy" not in document.lower(),
                   f"al client un errore del provider ({status}), senza il proxy")

    def changes(self):
        print("Cambiare la password del proxy")
        options = ["upgrade", "--to", self.version]
        second = secrets.token_hex(12)
        self.password(second)
        status, _ = self.ask("finto")
        self.check(status >= 500, f"con la password vecchia la richiesta fallisce ({status})")
        out = self.run_lgw(*options, "--outbound-proxy-auth-file", self.given("wrong", "lgw:sbagliata"))
        self.check(out.get("error", {}).get("code") == "outbound.proxy_refused" and not out["changed"],
                   "una password sbagliata non cambia nulla")
        out = self.run_lgw(*options, "--outbound-proxy-auth-file", self.given("second", f"lgw:{second}"))
        self.check(out["ok"] and out["changed"] and out["result"]["active_slot"] == "b",
                   "lgw upgrade alla stessa versione passa allo slot b")
        for model, text in (("finto", "dal provider"), ("claude", "da Anthropic")):
            self.check(self.answers(model, text), f"{model} risponde con la password nuova")
        since = len(self.seen())
        out = self.api("GET", "/auth/identity-providers")
        self.check(out["ok"], "il piano di controllo è tornato")
        self.request("POST", "/admin/v1/auth/login", {"email": ADMIN})
        self.check(bool(self.reached(IDP, since)), "anche il piano di controllo ha la password nuova")

        print("Il proxy registrato")
        out = self.run_lgw("install", "--public-url", f"http://gateway.example.test:{PORT}", "--tls", "off",
                           "--admin-email", ADMIN)
        self.check(out.get("error", {}).get("code") == "install.options_differ"
                   and "--outbound-proxy" in out["error"]["details"]["options"],
                   "install senza il proxy registrato: install.options_differ")
        out = self.run_lgw("--confirm", "reconfigure", "--public-url", f"http://altro.example.test:{PORT}")
        state = json.loads(self.on_host("cat", "/opt/lgw/state.json").stdout)
        self.check(out["ok"] and state["options"]["outbound"].get("proxy") == self.proxy,
                   "reconfigure conserva il proxy")
        self.check(self.answers("finto", "dal provider"), "e il provider risponde ancora")
        files = self.on_host("sh", "-c", "cat /opt/lgw/state.json /opt/lgw/compose.yaml "
                                         "/opt/lgw/bifrost-config.json").stdout
        self.check(bool(files) and not any(s in files for s in self.secrets),
                   "nessun segreto fuori da secrets/")

    def show_logs(self):
        for service in ("control-plane", "gateway", "bifrost"):
            done = self.on_host("/lgw", "logs", service, "--lines", "25")
            print(f"--- {service}\n{done.stdout[-4000:]}")
        print(f"--- proxy\n{docker('logs', '--tail', '25', self.world, check=False)}")

    def close(self):
        # Not the volume of the registry, which belongs to the one of the release.
        subprocess.run(["docker", "rm", "-f", self.registry], capture_output=True)
        # The images of the host are in its volume.
        subprocess.run(["docker", "rm", "-f", "-v", self.host, self.world], capture_output=True)
        subprocess.run(["docker", "network", "rm", self.net], capture_output=True)
        for image in self.images:
            subprocess.run(["docker", "rmi", image], capture_output=True)
        shutil.rmtree(self.tmp, ignore_errors=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--lgw", type=pathlib.Path, required=True)
    parser.add_argument("--registry", default="release-registry")
    args = parser.parse_args()
    check = Proxy(args.lgw, args.registry)
    try:
        ok = check.run()
        if not ok:
            check.show_logs()
    except Exception as e:  # noqa: BLE001 - whatever breaks, the host is cleaned below
        print(f"  NO  {e!r}")
        check.show_logs()
        ok = False
    finally:
        check.close()
    print("Tutto bene." if ok else f"Controlli falliti: {len(check.failures)}.")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
