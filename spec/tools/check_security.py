"""Controlla che docs/security.md e la CI dicano il vero sulla sicurezza.

Uso: python3 spec/tools/check_security.py

Cinque controlli, senza dipendenze oltre la libreria standard. Esce con codice 1 se trova errori.

1. La tabella «Minacce principali» di docs/security.md ha per ogni minaccia la contromisura e
   il test che la prova. Ogni test nominato come `file::nome` deve esistere ancora: per un
   file Rust una funzione con quel nome marcata `#[test]` o `#[tokio::test]`, per un file
   della console un test con quel titolo. Un test rinominato o tolto ferma la CI finché la
   tabella non torna vera.

2. Ogni azione dei workflow in .github/workflows è fissata a un commit (40 cifre
   esadecimali), non a un tag o a un ramo, che si possono spostare su altro codice.

3. Ogni immagine da cui partono le nostre (i `FROM` dei Dockerfile in deploy/) e ogni
   immagine di terzi di un'installazione (deploy/images/third-party.json) è fissata a un
   digest `sha256:`, per la stessa ragione (ADR-0045). Allo stesso modo un file che un
   Dockerfile scarica con `ADD` da un URL, come cargo-about, ha il suo `--checksum=sha256:`.

4. Solo il workflow del rilascio (release.yml) chiede permessi di scrittura, e non parte da
   eventi che chiunque può creare, come una pull request: il codice di una pull request
   non gira mai con il permesso di pubblicare (ADR-0045).

5. Le licenze ammesse per le crate sono le stesse in deny.toml, che le controlla, e in
   about.toml, che scrive le note di terze parti (ADR-0051).
"""
import json, pathlib, re, sys, tomllib

ROOT = pathlib.Path(__file__).resolve().parents[2]
DOC = ROOT / "docs/security.md"
TABLE = "## Minacce principali"
CITATION = re.compile(r"`((?:crates|console)/[^`:]+)::([^`]+)`")
RUST_TEST = re.compile(r"#\[(?:tokio::)?test[^\]]*\]\s*(?:pub )?(?:async )?fn ([a-z0-9_]+)\(")
RELEASE = ROOT / ".github/workflows/release.yml"
WRITE = re.compile(r"^\s*([\w-]+):\s*write\b|\bwrite-all\b", re.M)
OUTSIDE_TRIGGER = re.compile(r"^\s*(pull_request(?:_target)?|workflow_run|issue_comment)\s*:", re.M)
USES = re.compile(r"^\s*(?:-\s*)?uses:\s*(\S+)", re.M)
DIGEST = re.compile(r"sha256:[0-9a-f]{64}")
ARG = re.compile(r"^ARG\s+(\w+)=(\S+)", re.M | re.I)
FROM = re.compile(r"^FROM\s+(?:--\S+\s+)*(\S+)(?:\s+AS\s+(\S+))?", re.M | re.I)
SYNTAX = re.compile(r"^#\s*syntax\s*=\s*(\S+)", re.I)
THIRD_PARTY = ROOT / "deploy/images/third-party.json"
ADD_URL = re.compile(r"^ADD\s+((?:--\S+\s+|\\\n\s*)*)(https?://\S+)", re.M | re.I)
CHECKSUM = re.compile(r"--checksum=(\S+)")


def threats():
    """Le righe della tabella delle minacce: (minaccia, contromisura, test)."""
    text = DOC.read_text()
    section = text[text.index(TABLE):]
    rows = []
    for line in section.split("\n"):
        if not line.startswith("| ") or line.startswith(("| Minaccia", "| ---")):
            continue
        rows.append([c.strip() for c in line.strip().strip("|").split(" | ")])
    return rows


def cited_tests():
    errors, checked = [], 0
    rows = threats()
    if not rows:
        errors.append("docs/security.md: la tabella delle minacce è vuota")
    for cells in rows:
        if len(cells) != 3 or not all(cells):
            errors.append(f"docs/security.md: «{cells[0][:60]}» non ha minaccia, contromisura e test")
            continue
        for path, name in CITATION.findall(cells[2]):
            checked += 1
            file = ROOT / path
            if not file.is_file():
                errors.append(f"docs/security.md: {path} non esiste (citato per «{cells[0][:40]}»)")
            elif path.endswith(".rs"):
                if name not in RUST_TEST.findall(file.read_text()):
                    errors.append(f"docs/security.md: {path} non ha il test {name}")
            elif name not in file.read_text():
                errors.append(f"docs/security.md: {path} non ha un test «{name}»")
    return checked, errors


def pinned_actions():
    errors, checked = [], 0
    for workflow in sorted((ROOT / ".github/workflows").glob("*.y*ml")):
        for action in USES.findall(workflow.read_text()):
            checked += 1
            # A local action (./path) is the code of this repository at this commit.
            if action.startswith("./"):
                continue
            ref = action.rpartition("@")[2]
            if not re.fullmatch(r"[0-9a-f]{40}", ref):
                errors.append(f"{workflow.relative_to(ROOT)}: {action} non è fissata a un commit")
    return checked, errors


def pinned_images():
    errors, checked = [], 0
    for dockerfile in sorted((ROOT / "deploy").rglob("Dockerfile*")):
        name = dockerfile.relative_to(ROOT)
        text = dockerfile.read_text()
        # A parser directive downloads a frontend image before anything else.
        syntax = SYNTAX.match(text)
        if syntax and not DIGEST.search(syntax.group(1).rpartition("@")[2]):
            errors.append(f"{name}: la direttiva syntax={syntax.group(1)} non è fissata a un digest")
        args = dict(ARG.findall(text))
        stages = set()
        for image, stage in FROM.findall(text):
            if image.lower() in stages or image == "scratch":
                continue
            checked += 1
            ref = re.sub(r"\$\{?(\w+)\}?", lambda m: args.get(m.group(1), m.group(0)), image)
            if not DIGEST.fullmatch(ref.rpartition("@")[2]):
                errors.append(f"{name}: FROM {image} ({ref}) non è fissata a un digest")
            if stage:
                stages.add(stage.lower())
        for flags, url in ADD_URL.findall(text):
            checked += 1
            checksum = CHECKSUM.search(flags)
            value = re.sub(r"\$\{?(\w+)\}?", lambda m: args.get(m.group(1), m.group(0)),
                           checksum.group(1)) if checksum else ""
            if not DIGEST.fullmatch(value):
                errors.append(f"{name}: ADD {url} non ha un --checksum=sha256:")
    images = json.loads(THIRD_PARTY.read_text())["images"]
    for key, image in sorted(images.items()):
        checked += 1
        if not DIGEST.fullmatch(image.get("digest", "")):
            errors.append(f"{THIRD_PARTY.relative_to(ROOT)}: {key} non è fissata a un digest")
    return checked, errors


def write_permissions():
    errors, checked = [], 0
    for workflow in sorted((ROOT / ".github/workflows").glob("*.y*ml")):
        checked += 1
        name = workflow.relative_to(ROOT)
        text = workflow.read_text()
        writes = [m.group(1) or "write-all" for m in WRITE.finditer(text)]
        if workflow != RELEASE and writes:
            errors.append(f"{name}: permessi di scrittura ({', '.join(writes)}) fuori da release.yml")
        trigger = OUTSIDE_TRIGGER.search(text)
        if workflow == RELEASE and trigger:
            errors.append(f"{name}: parte anche da {trigger.group(1)}, con i permessi di pubblicare")
    return checked, errors


def same_licences():
    deny = tomllib.loads((ROOT / "deny.toml").read_text())["licenses"]["allow"]
    about = tomllib.loads((ROOT / "about.toml").read_text())["accepted"]
    if sorted(deny) == sorted(about):
        return []
    return [f"about.toml e deny.toml ammettono licenze diverse: solo in deny.toml "
            f"{sorted(set(deny) - set(about))}, solo in about.toml {sorted(set(about) - set(deny))}"]


def main():
    tests, test_errors = cited_tests()
    actions, action_errors = pinned_actions()
    images, image_errors = pinned_images()
    workflows, write_errors = write_permissions()
    licence_errors = same_licences()
    all_errors = test_errors + action_errors + image_errors + write_errors + licence_errors
    for e in all_errors:
        print(e)
    print(f"{tests} test citati, {actions} azioni, {images} immagini e {workflows} workflow "
          f"controllati, {len(all_errors)} errori")
    sys.exit(1 if all_errors or not tests or not actions or not images else 0)


if __name__ == "__main__":
    main()
