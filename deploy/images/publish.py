#!/usr/bin/env python3
"""Pubblica le immagini di un rilascio e compila lgw con i loro digest (ADR-0045).

Uso: python3 deploy/images/publish.py --registry REGISTRO --version X.Y.Z --out CARTELLA

Le immagini REGISTRO/control-plane:X.Y.Z e REGISTRO/gateway:X.Y.Z devono essere già
costruite e provate (smoke.py). Lo script:
1. le spinge nel registro e chiede al registro con quale digest le serve;
2. compila lgw statico con quei riferimenti (il target lgw del Dockerfile);
3. controlla che lgw sia statico e che dica la versione e le immagini giuste;
4. scrive SHA256SUMS accanto a lgw, come lo legge `lgw upgrade`.

Il job del rilascio lo esegue dopo il login a GHCR. In locale va bene un registro
qualsiasi, per esempio quello di install_check.py su 127.0.0.1.
"""

import argparse
import hashlib
import json
import pathlib
import re
import struct
import subprocess
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[2]
OURS = ("control-plane", "gateway")
VERSION = re.compile(r"\d+\.\d+\.\d+")
DIGEST = re.compile(r"sha256:[0-9a-f]{64}")


def run(*args: str, capture: bool = True) -> str:
    done = subprocess.run(args, capture_output=capture, text=True)
    if done.returncode != 0:
        detail = (done.stderr or "").strip() if capture else ""
        raise SystemExit(f"{' '.join(args[:3])}...: uscita {done.returncode}\n{detail}")
    return done.stdout if capture else ""


def push(registry: str, name: str, version: str) -> str:
    """Pushes the image and returns its reference pinned to the digest the registry serves."""
    tagged = f"{registry}/{name}:{version}"
    done = subprocess.run(["docker", "push", "--quiet", tagged], capture_output=True, text=True)
    if done.returncode != 0:
        detail = done.stderr.strip()
        if "denied" in detail:
            # Seen at the first release: GHCR created the package and refused the push.
            detail += ("\nIl registro rifiuta il push. Su GHCR: nella pagina del pacchetto, "
                       "Package settings, Manage Actions access, aggiungi il repository con il "
                       "ruolo Write, poi rilancia il job (docs/development.md, «Rilasci»).")
        raise SystemExit(f"docker push {tagged}: uscita {done.returncode}\n{detail}")
    # The registry, not the local store, says what a pull of the tag gets.
    manifest = json.loads(run("docker", "buildx", "imagetools", "inspect", tagged,
                              "--format", "{{json .Manifest}}"))
    digest = manifest.get("digest", "")
    if not DIGEST.fullmatch(digest):
        raise SystemExit(f"{tagged}: il registro non riporta un digest sha256 ({digest!r})")
    return f"{tagged}@{digest}"


def is_static(path: pathlib.Path) -> bool:
    """An ELF executable without a PT_INTERP header needs no dynamic loader."""
    data = path.read_bytes()
    if data[:4] != b"\x7fELF" or data[4] != 2:  # 64-bit only: lgw is amd64
        return False
    phoff, = struct.unpack_from("<Q", data, 0x20)
    phentsize, phnum = struct.unpack_from("<HH", data, 0x36)
    types = (struct.unpack_from("<I", data, phoff + i * phentsize)[0] for i in range(phnum))
    return 3 not in types  # PT_INTERP


def build_lgw(refs: dict[str, str], out: pathlib.Path) -> pathlib.Path:
    run("docker", "build", "--quiet", "-f", str(ROOT / "deploy/images/Dockerfile"),
        "--target", "lgw", "--output", f"type=local,dest={out}",
        "--build-arg", f"LGW_CONTROL_PLANE_IMAGE={refs['control-plane']}",
        "--build-arg", f"LGW_GATEWAY_IMAGE={refs['gateway']}",
        str(ROOT))
    return out / "lgw"


def check_lgw(lgw: pathlib.Path, version: str, refs: dict[str, str]) -> None:
    if not is_static(lgw):
        raise SystemExit(f"{lgw}: non è un eseguibile statico")
    report = json.loads(run(str(lgw), "version", "--json"))
    said = report.get("result", {})
    if said.get("lgw") != version:
        raise SystemExit(f"lgw dice la versione {said.get('lgw')!r}, il rilascio è {version}: "
                         "la versione del workspace non è quella del rilascio")
    images = {i["name"]: i["ref"] for i in said.get("images", [])}
    for name, ref in refs.items():
        if images.get(name) != ref:
            raise SystemExit(f"lgw installerebbe {images.get(name)!r} per {name}, non {ref}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--registry", required=True,
                        help="per esempio ghcr.io/michelepolo/llmenterprisegateway")
    parser.add_argument("--version", required=True, help="X.Y.Z, senza la v del tag")
    parser.add_argument("--out", required=True, type=pathlib.Path,
                        help="cartella nuova o vuota per lgw e SHA256SUMS")
    args = parser.parse_args()
    if not VERSION.fullmatch(args.version):
        parser.error(f"--version {args.version!r} non è X.Y.Z")
    out: pathlib.Path = args.out.resolve()
    if out.exists() and any(out.iterdir()):
        parser.error(f"--out {out} non è vuota")
    # Before pushing anything: the release pull request bumps the workspace to the release.
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]
    if workspace["version"] != args.version:
        parser.error(f"il workspace è alla versione {workspace['version']}, non {args.version}")

    refs = {}
    for name in OURS:
        refs[name] = push(args.registry, name, args.version)
        print(f"pubblicata {refs[name]}")
    lgw = build_lgw(refs, out)
    check_lgw(lgw, args.version, refs)
    digest = hashlib.sha256(lgw.read_bytes()).hexdigest()
    # The format of sha256sum, which `lgw upgrade` and a person with sha256sum -c both read.
    (out / "SHA256SUMS").write_text(f"{digest}  lgw\n")
    print(f"lgw {args.version} statico, {lgw.stat().st_size // 1024} KiB, sha256 {digest}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
