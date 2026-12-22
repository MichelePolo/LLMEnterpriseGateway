"""Il pacchetto della guida d'installazione per un rilascio (ADR-0030, ADR-0045).

Uso: python3 deploy/images/guide_bundle.py --version X.Y.Z --repo PROPRIETARIO/NOME --out CARTELLA

Mette INSTALL.md e docs/install/ in CARTELLA/guida.tar.gz, sotto guida-X.Y.Z/, e aggiunge
la sua riga a CARTELLA/SHA256SUMS (la crea se manca, sostituisce la riga se c'è già).

I rimandi fra le pagine della guida restano relativi. Quelli verso il resto del repository
diventano indirizzi GitHub fissati al tag vX.Y.Z: la guida della X rimanda ai documenti
della X. Prima di scrivere controlla che ogni rimando relativo arrivi a un file che esiste,
e a un titolo che esiste quando ha un'ancora; se no esce con 1 e non scrive nulla.

Controlla anche le versioni d'esempio, che release-please aggiorna nei blocchi
`x-release-please-start-version` ... `x-release-please-end`: dentro un blocco ogni X.Y.Z
deve essere la versione della guida, e fuori non deve esserci un `LGW_VERSION=` o un
indirizzo di rilascio con una versione scritta.

L'archivio è riproducibile: stessi file allo stesso commit, stessi byte. Data dei file:
quella del commit, o SOURCE_DATE_EPOCH se c'è.
"""
import argparse, gzip, hashlib, io, os, pathlib, re, subprocess, sys, tarfile

ROOT = pathlib.Path(__file__).resolve().parents[2]
NAME = "guida.tar.gz"
LINK = re.compile(r"(\]\()([^)\s]+)(\))")
VERSION = re.compile(r"\d+\.\d+\.\d+")
PINNED = re.compile(r"LGW_VERSION=\d|releases/(tag|download)/v\d")


def guide_files() -> list[pathlib.Path]:
    return [ROOT / "INSTALL.md", *sorted((ROOT / "docs/install").glob("*.md"))]


def slug(heading: str) -> str:
    """The anchor GitHub gives a heading."""
    text = re.sub(r"[`*_]", "", heading.strip().lower())
    return "".join(c for c in text if c.isalnum() or c in " -").replace(" ", "-")


def anchors(path: pathlib.Path) -> set[str]:
    return {slug(line.lstrip("#")) for line in path.read_text().splitlines()
            if line.startswith("#")}


def rewrite(path: pathlib.Path, text: str, inside: set[pathlib.Path], repo: str, tag: str,
            errors: list[str]) -> str:
    """The page with the links outside the guide pinned to the tag."""
    def one(m: re.Match) -> str:
        target = m.group(2)
        if re.match(r"[a-z]+:", target):
            return m.group(0)
        file, _, anchor = target.partition("#")
        resolved = (path.parent / file).resolve() if file else path
        where = f"{path.relative_to(ROOT)}: {target}"
        if not resolved.exists() or not resolved.is_relative_to(ROOT):
            errors.append(f"{where}: il file non c'è")
            return m.group(0)
        if anchor and resolved.suffix == ".md" and anchor not in anchors(resolved):
            errors.append(f"{where}: il titolo non c'è")
        if resolved in inside or resolved == ROOT / "docs/install":
            return m.group(0)
        kind = "tree" if resolved.is_dir() else "blob"
        url = f"https://github.com/{repo}/{kind}/{tag}/{resolved.relative_to(ROOT).as_posix()}"
        return f"{m.group(1)}{url}{'#' + anchor if anchor else ''}{m.group(3)}"
    return LINK.sub(one, text)


def stale_versions(path: pathlib.Path, text: str, version: str) -> list[str]:
    """The version examples release-please would not keep up to date."""
    errors, inside = [], False
    for n, line in enumerate(text.splitlines(), 1):
        where = f"{path.relative_to(ROOT)}:{n}"
        if "x-release-please-start-version" in line:
            inside = True
        elif "x-release-please-end" in line:
            inside = False
        elif inside:
            errors += [f"{where}: {v} invece di {version}"
                       for v in VERSION.findall(line) if v != version]
        elif PINNED.search(line):
            errors.append(f"{where}: una versione scritta fuori dai blocchi di release-please")
    if inside:
        errors.append(f"{path.relative_to(ROOT)}: un blocco di release-please senza la fine")
    return errors


def commit_time() -> int:
    if "SOURCE_DATE_EPOCH" in os.environ:
        return int(os.environ["SOURCE_DATE_EPOCH"])
    done = subprocess.run(["git", "log", "-1", "--format=%ct"], cwd=ROOT,
                          capture_output=True, text=True)
    return int(done.stdout.strip()) if done.returncode == 0 and done.stdout.strip() else 0


def bundle(version: str, repo: str) -> tuple[bytes, list[str]]:
    """The archive and the errors in the links and in the versions of the guide."""
    files = guide_files()
    top, mtime, errors = f"guida-{version}", commit_time(), []
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.PAX_FORMAT) as tar:
        def entry(name: str, mode: int, kind: bytes = tarfile.REGTYPE) -> tarfile.TarInfo:
            info = tarfile.TarInfo(name)
            info.mode, info.mtime, info.type = mode, mtime, kind
            info.uid = info.gid = 0
            info.uname = info.gname = ""
            return info
        for folder in (top, f"{top}/docs", f"{top}/docs/install"):
            tar.addfile(entry(folder, 0o755, tarfile.DIRTYPE))
        for path in files:
            errors += stale_versions(path, path.read_text(), version)
            data = rewrite(path, path.read_text(), set(files), repo, f"v{version}",
                           errors).encode()
            info = entry(f"{top}/{path.relative_to(ROOT).as_posix()}", 0o644)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    return gzip.compress(raw.getvalue(), compresslevel=9, mtime=0), errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--version", required=True, help="X.Y.Z, senza la v del tag")
    parser.add_argument("--repo", required=True, help="PROPRIETARIO/NOME su GitHub")
    parser.add_argument("--out", required=True, type=pathlib.Path)
    args = parser.parse_args()
    if not re.fullmatch(r"\d+\.\d+\.\d+", args.version):
        parser.error(f"--version {args.version}: serve X.Y.Z")
    data, errors = bundle(args.version, args.repo)
    if errors:
        print("Errori nella guida (rimandi o versioni d'esempio):", file=sys.stderr)
        for e in errors:
            print(f"  {e}", file=sys.stderr)
        return 1
    args.out.mkdir(parents=True, exist_ok=True)
    (args.out / NAME).write_bytes(data)
    sums = args.out / "SHA256SUMS"
    lines = [line for line in (sums.read_text().splitlines() if sums.exists() else [])
             if not line.endswith(f"  {NAME}")]
    lines.append(f"{hashlib.sha256(data).hexdigest()}  {NAME}")
    sums.write_text("\n".join(lines) + "\n")
    print(f"{args.out / NAME}: {len(data)} byte, {len(guide_files())} file")
    return 0


if __name__ == "__main__":
    sys.exit(main())
