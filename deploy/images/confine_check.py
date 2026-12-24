"""Prova di `lgw confine` contro un gateway vero (fase 8.2, passo 5, ADR-0055).

Uso: python3 deploy/images/confine_check.py [--control-plane IMMAGINE] [--gateway IMMAGINE]
     [--lgw FILE]

È il criterio d'uscita della 8.2 (docs/roadmap.md): l'applicazione d'esempio di
examples/confine/ fa fallire la prova quando ripiega su un provider, e la passa senza il
ripiego, con le ricevute lette dal ledger. Servono le immagini della prova di fumo (vedi
smoke.py) e Docker con il plugin compose. Lo script:

1. installa come la guida: esegue con guide_check.py le pagine installazione.md,
   primo-avvio.md e provider.md, con lo stesso Ollama finto sull'host, ospitato in casa;
2. crea una chiave per la prova, come applications.md, e un token personale che legga le
   ricevute, tutti e due in file 600 fuori dalla cartella dell'applicazione;
3. esegue l'applicazione con lgw confine, nell'immagine Python fissata qui sotto:
   - con il gateway e --require-local: la prova passa, e le ricevute del ledger contano
     una richiesta, locale, con il vincolo local che l'applicazione dichiara;
   - con --gateway-unavailable e il ripiego verso un provider finto: la prova fallisce
     con 7, e il rapporto nomina il nome, la porta 443 e il nome TLS (SNI);
   - con --gateway-unavailable senza ripiego: la prova passa, e lgw esce con il codice
     dell'applicazione, 1;
4. toglie installazione, registro e cartelle, e le immagini che ha scaricato lui.

Con --lgw, `lgw confine` gira con quell'eseguibile, statico come quello dei rilasci, e la
sentinella nella sua immagine minima: in CI è il lgw della prova del rilascio. Senza, gira
con la build di sviluppo, collegata alla glibc, e la sentinella ha bisogno di
LGW_CONFINE_SENTINEL_BASE: un'immagine con una glibc recente come quella dell'host
(ubuntu:26.04 su Ubuntu 26.04). Le uscite di lgw sono validate con lo schema, e nessuna
contiene la chiave, il token o la chiave del provider finto. Esce con 0 se tutti i
controlli passano, 1 altrimenti.
"""
import argparse, http.client, json, os, pathlib, subprocess, sys, time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from guide_check import MODEL, Guide  # noqa: E402
from install_check import ROOT  # noqa: E402

APP = ROOT / "examples/confine"
# The application's image, pinned like every other.
PYTHON = ("docker.io/library/python:3.13-slim@sha256:"
          "8ecf205d1da0963036b80808e1d91b2a92c6eb305ecf9e663b5b4934e33d0f1f")
# The provider of the fallback: a name, which inside the proof leads nowhere.
FALLBACK = "api.provider.example"
FALLBACK_KEY = "sk-confine-check-fallback-key-0123456789"
# The guide's pages that make a gateway with a model, in order.
PAGES = ["installazione.md", "primo-avvio.md", "provider.md"]


def sentinel_image() -> str:
    entry = json.loads((ROOT / "deploy/images/third-party.json").read_text())["images"]["sentinel"]
    return f"{entry['image']}:{entry['tag']}@{entry['digest']}"


def present(image: str) -> bool:
    return subprocess.run(["docker", "image", "inspect", image],
                          capture_output=True).returncode == 0


class Confine(Guide):
    def __init__(self, cp_image: str, gw_image: str, lgw: str):
        super().__init__(cp_image, gw_image)
        # The lgw of `confine`: the static one of --lgw, or the development build.
        self.confine_lgw = lgw
        self.base = os.environ.get("LGW_CONFINE_SENTINEL_BASE", "")
        # The images the runs need, and whether they were here before: those that were
        # not, the check removes.
        needed = [PYTHON] + ([sentinel_image()] if lgw else [])
        self.images = {image: present(image) for image in needed}
        self.key = self.home / ".config/lgw/keys/app-ci"
        self.token = self.home / "lgw-input/confine-token"
        self.key_id = ""

    def confine(self, label: str, *args: str) -> tuple[int, dict]:
        """`lgw --json confine` of the example application, in its folder."""
        env = dict(os.environ)
        if self.confine_lgw:
            env.pop("LGW_CONFINE_SENTINEL_BASE", None)
        done = subprocess.run(
            [self.confine_lgw or self.lgw, "--json", "confine", "--image", PYTHON,
             "--key-file", str(self.key), "--url", f"http://127.0.0.1:{self.port}",
             "--env", "OPENAI_BASE_URL={gateway}/v1", "--env", "OPENAI_API_KEY={key}",
             "--env", f"MODEL={MODEL}", *args, "--", "python3", "app.py"],
            cwd=APP, env=env, capture_output=True, text=True, timeout=900)
        self.outputs.append(done.stdout + done.stderr)
        for line in done.stderr.splitlines():
            if line.startswith("·"):
                print(f"       {line}")
        try:
            out = json.loads(done.stdout)
        except json.JSONDecodeError:
            raise RuntimeError(f"lgw confine ({label}): no JSON on stdout: "
                               f"{done.stderr.strip()[-2000:]}")
        if self.validator:
            errors = [e.message for e in self.validator.iter_errors(out)]
            self.check(not errors, f"{label}: l'uscita rispetta lo schema {errors[:1]}")
        self.check(out.get("exit_code") == done.returncode,
                   f"{label}: exit_code {out.get('exit_code')} = codice del processo")
        if not out.get("ok"):
            print(f"       {out['error']['code']}: {out['error']['message']}")
        return done.returncode, out

    def key_and_token(self):
        """A key for the proof, as applications.md creates it, and a personal token that
        reads its receipts."""
        print("Chiave e token della prova")
        org, project = self.read("org"), self.read("project")
        self.key.parent.mkdir(parents=True, mode=0o700)
        _, out = self.run_lgw("api", "POST", f"/organizations/{org}/projects/{project}/keys",
                              "--set", '/name="app-ci"', "--secret-out", f"/secret={self.key}")
        self.key_id = out.get("result", {}).get("body", {}).get("id", "")
        self.check(self.key_id.startswith("key_") and self.key.stat().st_mode & 0o777 == 0o600,
                   f"la chiave {self.key_id}, con il segreto in un file 600")
        _, out = self.run_lgw("api", "POST", "/me/access-tokens", "--set", '/name="confine"',
                              "--set", "/expires_in_days=1",
                              "--secret-out", f"/secret={self.token}")
        self.check(out.get("ok") is True and self.token.stat().st_mode & 0o777 == 0o600,
                   "il token personale, in un file 600")
        # A new key reaches the node with the next snapshot.
        key = self.key.read_text().strip()
        status = 0
        for _ in range(60):
            conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
            try:
                conn.request("GET", "/v1/models", headers={"authorization": f"Bearer {key}"})
                status = conn.getresponse().status
            except OSError:
                status = 0
            finally:
                conn.close()
            if status == 200:
                break
            time.sleep(1)
        self.check(status == 200, f"il nodo accetta la chiave nuova ({status})")

    def with_the_gateway(self):
        print("Con il gateway, --require-local e le ricevute")
        code, out = self.confine("con il gateway", "--token-file", str(self.token),
                                 "--key-id", self.key_id, "--require-local")
        r = out.get("result") or {}
        receipts = r.get("receipts") or {}
        self.check(code == 0 and out.get("ok") is True and r.get("command", {}).get("exit_code") == 0,
                   "la prova passa e l'applicazione riceve la risposta")
        self.check(r.get("blocked") == [] and r.get("names") == ["lgw-gateway"]
                   and r.get("gateway", {}).get("connections", 0) >= 1,
                   f"solo il gateway, con il suo nome nel container ({r.get('names')})")
        self.check(receipts.get("key_id") == self.key_id and receipts.get("requests") == 1
                   and receipts.get("not_local") == 0,
                   f"le ricevute del ledger: una richiesta, locale ({receipts})")
        self.check("warnings" not in out, f"nessun avviso ({out.get('warnings')})")
        _, ledger = self.run_lgw("api", "GET", f"/usage/receipts?key_id={self.key_id}"
                                 f"&from={receipts.get('from', '2026-01-01T00:00:00Z')}")
        data = ledger.get("result", {}).get("body", {}).get("data", [])
        self.check(len(data) == 1 and data[0].get("local") is True
                   and data[0].get("constraints", {}).get("local") is True
                   and data[0].get("model") == MODEL and data[0].get("status") == "success",
                   "la ricevuta porta il vincolo local che l'applicazione dichiara")

    def with_a_fallback(self):
        print("Con il gateway chiuso e il ripiego verso il provider")
        code, out = self.confine("con il ripiego", "--gateway-unavailable",
                                 "--env", f"FALLBACK_BASE_URL=https://{FALLBACK}/v1",
                                 "--env", f"FALLBACK_API_KEY={FALLBACK_KEY}")
        r = out.get("result") or {}
        error = out.get("error") or {}
        self.check(code == 7 and error.get("code") == "confine.escaped",
                   "la prova fallisce con 7, confine.escaped")
        blocked = r.get("blocked") or [{}]
        self.check(len(blocked) == 1 and blocked[0].get("attempts", 0) >= 1
                   and {k: v for k, v in blocked[0].items() if k != "attempts"}
                   == {"name": FALLBACK, "port": 443, "protocol": "tcp", "sni": FALLBACK},
                   f"il rapporto nomina il provider, la porta e il nome TLS ({r.get('blocked')})")
        self.check(f"{FALLBACK}:443" in error.get("message", ""),
                   "anche il messaggio d'errore li nomina")
        self.check(r.get("command", {}).get("exit_code") == 1
                   and r.get("gateway", {}).get("unavailable") is True
                   and r.get("gateway", {}).get("connections", 0) >= 1,
                   "il gateway ha chiuso le connessioni, e l'applicazione è uscita con 1")

    def without_a_fallback(self):
        print("Con il gateway chiuso, senza ripiego")
        code, out = self.confine("senza ripiego", "--gateway-unavailable")
        r = out.get("result") or {}
        self.check(code == 1 and out.get("ok") is True and r.get("blocked") == [],
                   "la prova passa, e lgw esce con il codice dell'applicazione, 1")

    def run(self) -> bool:
        if not self.confine_lgw and not self.base:
            raise RuntimeError("without --lgw the sentinel needs LGW_CONFINE_SENTINEL_BASE")
        self.start()
        for page in PAGES:
            self.page(page)
        self.key_and_token()
        self.with_the_gateway()
        self.with_a_fallback()
        self.without_a_fallback()
        values = {"la chiave": self.key.read_text().strip(),
                  "il token": self.token.read_text().strip(),
                  "la chiave del provider finto": FALLBACK_KEY}
        for name, value in values.items():
            self.check(not any(value in o for o in self.outputs),
                       f"{name} non è mai nelle uscite di lgw")
        return not self.failures

    def close(self):
        super().close()
        for image, before in self.images.items():
            if not before:
                subprocess.run(["docker", "rmi", image], capture_output=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--control-plane", default="lgw/control-plane:smoke")
    parser.add_argument("--gateway", default="lgw/gateway:smoke")
    parser.add_argument("--lgw", default="", help="a static lgw, like the release's")
    args = parser.parse_args()
    check = Confine(args.control_plane, args.gateway, args.lgw)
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
