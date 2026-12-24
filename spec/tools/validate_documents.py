"""Valida snapshot ed eventi di consumo contro i loro JSON Schema.

Uso: python3 spec/tools/validate_documents.py

Controlla gli esempi dello snapshot contro il loro schema (spec/fixtures/snapshot/0.9), ogni evento
di consumo (spec/fixtures/events/0.1/usage-*.json e gli expected-usage-event.json dei casi
del modello canonico) contro lo schema degli eventi di consumo e ogni payload registrato
(spec/fixtures/events/0.1/payload-*.json) contro il suo schema. Esce con codice 1 se trova
errori.

Controlla anche la regola delle versioni minori (ADR-0031): gli esempi della minore
precedente (spec/fixtures/snapshot/0.8) devono essere validi per lo
schema della minore successiva una volta sostituita `schema_version`, cioè la nuova minore ha
solo aggiunto campi facoltativi.

Infine apre `secrets` degli esempi 0.8 e 0.9 con i token finti dei nodi d'esempio e valida il
contenuto contro secrets.schema.json (ADR-0032), e fa lo stesso con la richiesta cifrata delle
prove di connessione per un nodo (spec/fixtures/distribution/0.1, ADR-0035), che deve portare
`typ` lgw-provider-test, e la prova stessa contro ProviderTestJob di distribution.yaml.

Valida gli esempi dell'uscita di `lgw --json` (spec/fixtures/lgw/0.1) e confronta i loro
codici con le tabelle di docs/spec/lgw.md: ogni codice d'errore e d'avviso usato è in
tabella, e il codice d'uscita è quello della sua riga.

Ripete i vettori di prova del token della chat (spec/fixtures/chat/0.1/tokens.json, ADR-0036)
con l'implementazione di riferimento spec/tools/chat_token.py: ognuno deve essere accettato o
rifiutato con il motivo scritto nel vettore.

Ripete allo stesso modo i vettori dell'header x-gateway-constraints
(spec/fixtures/constraints/0.1/vectors.json, ADR-0054) con spec/tools/constraints.py, valida
gli esempi dell'anteprima (spec/fixtures/plan/0.1) e controlla che le copie di
RequestConstraints nel modello canonico, nell'evento di consumo e nell'anteprima siano
identiche a quella dei vettori, e quella dell'Admin API a meno delle descrizioni.
Richiede `cryptography` e PyYAML.
"""
import json, pathlib, re, sys

import yaml
from jsonschema import Draft202012Validator

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from snapshot_secrets import FIXTURE_NODES, PROVIDER_TEST_TYP, open_secrets  # noqa: E402
import chat_token  # noqa: E402
import constraints  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parents[2]
SETS = [
    ("spec/schemas/snapshot/0.9/snapshot.schema.json", ["spec/fixtures/snapshot/0.9/*.json"]),
    ("spec/schemas/events/0.1/usage.schema.json", ["spec/fixtures/events/0.1/usage-*.json", "spec/fixtures/canonical/0.2/*/expected-usage-event.json"]),
    ("spec/schemas/events/0.1/payload.schema.json", ["spec/fixtures/events/0.1/payload-*.json"]),
    ("spec/schemas/lgw/0.1/output.schema.json", ["spec/fixtures/lgw/0.1/*.json"]),
    ("spec/schemas/plan/0.1/plan.schema.json", ["spec/fixtures/plan/0.1/*.json"]),
    ("spec/schemas/constraints/0.1/vectors.schema.json", ["spec/fixtures/constraints/0.1/vectors.json"]),
]

# Schema di una minore, esempi della minore precedente e la versione che li sostituisce
# nella prova.
SNAPSHOT_PREVIOUS_MINOR = [
    ("spec/schemas/snapshot/0.9/snapshot.schema.json", "spec/fixtures/snapshot/0.8/*.json", "0.9.0"),
]
SECRETS = [
    ("spec/schemas/snapshot/0.9/secrets.schema.json", "spec/fixtures/snapshot/0.8/*.json"),
    ("spec/schemas/snapshot/0.9/secrets.schema.json", "spec/fixtures/snapshot/0.9/*.json"),
]
CHAT_TOKENS = "spec/fixtures/chat/0.1/tokens.json"
CONSTRAINT_VECTORS = "spec/fixtures/constraints/0.1/vectors.json"
# The reference RequestConstraints and the schemas that carry an identical copy of it.
CONSTRAINTS_REFERENCE = "spec/schemas/constraints/0.1/vectors.schema.json"
CONSTRAINTS_COPIES = [
    "spec/schemas/canonical/0.2/canonical.schema.json",
    "spec/schemas/events/0.1/usage.schema.json",
    "spec/schemas/plan/0.1/plan.schema.json",
]
# The OpenAPI copy has English descriptions: it is compared without them.
CONSTRAINTS_OPENAPI_COPY = "spec/openapi/admin.yaml"
LGW_SPEC = "docs/spec/lgw.md"
LGW_FIXTURES = "spec/fixtures/lgw/0.1/*.json"
PROVIDER_TESTS = ("spec/schemas/distribution/0.1/provider-test-request.schema.json",
                  "spec/fixtures/distribution/0.1/provider-test-*.json")


def previous_minor():
    """Errori degli esempi della minore precedente letti con lo schema della successiva."""
    checked = errors = 0
    for schema_path, pattern, current in SNAPSHOT_PREVIOUS_MINOR:
        c, e = previous_minor_of(schema_path, pattern, current)
        checked += c
        errors += e
    return checked, errors


def previous_minor_of(schema_path, pattern, current):
    validator = Draft202012Validator(json.loads((ROOT / schema_path).read_text()))
    checked = errors = 0
    for f in sorted(ROOT.glob(pattern)):
        checked += 1
        doc = json.loads(f.read_text())
        doc["schema_version"] = current
        for e in validator.iter_errors(doc):
            errors += 1
            print(f"{f.relative_to(ROOT)} (minore precedente): {'/'.join(map(str, e.absolute_path))}: {e.message}")
    if not checked:
        errors += 1
        print(f"nessun esempio della minore precedente in {pattern}")
    return checked, errors


def secrets():
    """Errori del contenuto di `secrets` aperto da ogni nodo destinatario degli esempi."""
    checked = errors = 0
    for schema_path, pattern in SECRETS:
        c, e = secrets_of(schema_path, pattern)
        checked += c
        errors += e
    return checked, errors


def secrets_of(schema_path, pattern):
    validator = Draft202012Validator(json.loads((ROOT / schema_path).read_text()))
    checked = errors = 0
    for f in sorted(ROOT.glob(pattern)):
        jwe = json.loads(f.read_text()).get("secrets")
        if jwe is None:
            continue
        for r in jwe["recipients"]:
            node_id = r["header"]["kid"]
            checked += 1
            token = FIXTURE_NODES.get(node_id)
            if token is None:
                errors += 1
                print(f"{f.relative_to(ROOT)}: destinatario {node_id} senza token d'esempio")
                continue
            try:
                kid, content = open_secrets(jwe, token)
            except Exception as e:  # any failure to open is a broken fixture
                errors += 1
                print(f"{f.relative_to(ROOT)}: {node_id} non apre secrets: {e!r}")
                continue
            if kid != node_id:
                errors += 1
                print(f"{f.relative_to(ROOT)}: il token di {node_id} apre la voce di {kid}")
                continue
            for e in validator.iter_errors(content):
                errors += 1
                print(f"{f.relative_to(ROOT)} (secrets per {node_id}): {'/'.join(map(str, e.absolute_path))}: {e.message}")
    return checked, errors


def provider_tests():
    """Errori delle prove di connessione d'esempio: id, scadenza e richiesta aperta dal nodo."""
    schema_path, pattern = PROVIDER_TESTS
    schema = json.loads((ROOT / schema_path).read_text())
    Draft202012Validator.check_schema(schema)
    validator = Draft202012Validator(schema, format_checker=Draft202012Validator.FORMAT_CHECKER)
    contract = yaml.safe_load((ROOT / "spec/openapi/distribution.yaml").read_text())
    job_validator = Draft202012Validator(contract["components"]["schemas"]["ProviderTestJob"],
                                         format_checker=Draft202012Validator.FORMAT_CHECKER)
    checked = errors = 0
    for f in sorted(ROOT.glob(pattern)):
        checked += 1
        job = json.loads(f.read_text())
        where = f.relative_to(ROOT)
        for e in job_validator.iter_errors(job):
            errors += 1
            print(f"{where} (ProviderTestJob): {'/'.join(map(str, e.absolute_path))}: {e.message}")
        recipients = job.get("request", {}).get("recipients", [])
        if len(recipients) != 1:
            errors += 1
            print(f"{where}: la richiesta va cifrata per un solo nodo, non {len(recipients)}")
            continue
        node_id = recipients[0]["header"]["kid"]
        token = FIXTURE_NODES.get(node_id)
        if token is None:
            errors += 1
            print(f"{where}: destinatario {node_id} senza token d'esempio")
            continue
        try:
            _, content = open_secrets(job["request"], token, PROVIDER_TEST_TYP)
        except Exception as e:  # any failure to open is a broken fixture
            errors += 1
            print(f"{where}: {node_id} non apre la richiesta: {e!r}")
            continue
        for e in validator.iter_errors(content):
            errors += 1
            print(f"{where} (richiesta per {node_id}): {'/'.join(map(str, e.absolute_path))}: {e.message}")
    if not checked:
        errors += 1
        print(f"nessuna prova d'esempio in {pattern}")
    return checked, errors


def chat_tokens():
    """Errori dei vettori del token della chat: esito e motivo come li scrive il vettore."""
    Draft202012Validator.check_schema(json.loads(chat_token.SCHEMA.read_text()))
    doc = json.loads((ROOT / CHAT_TOKENS).read_text())
    snapshot = json.loads((ROOT / doc["snapshot"]).read_text())
    checked = errors = 0
    for v in doc["vectors"]:
        checked += 1
        _, reason = chat_token.verify(v["token"], snapshot, doc["now"])
        expected = None if v["accepted"] else v.get("reason")
        if reason != expected or (not v["accepted"] and expected is None):
            errors += 1
            print(f"{CHAT_TOKENS}: «{v['name']}»: il nodo di riferimento dice {reason!r}, il vettore {expected!r}")
    if not any(v["accepted"] for v in doc["vectors"]):
        errors += 1
        print(f"{CHAT_TOKENS}: nessun vettore accettato")
    return checked, errors


def constraint_vectors():
    """Errori dei vettori dei vincoli: esito, vincoli normalizzati e motivo come li scrive il vettore."""
    doc = json.loads((ROOT / CONSTRAINT_VECTORS).read_text())
    checked = errors = 0
    for v in doc["vectors"]:
        checked += 1
        got, reason = constraints.read(v["headers"])
        if v["accepted"] != (reason is None) or (got if reason is None else reason) != (
                v.get("constraints") if v["accepted"] else v.get("reason")):
            errors += 1
            print(f"{CONSTRAINT_VECTORS}: «{v['name']}»: il lettore di riferimento dice "
                  f"{got if reason is None else reason!r}, il vettore {v.get('constraints') or v.get('reason')!r}")
    for accepted in (True, False):
        if not any(v["accepted"] is accepted for v in doc["vectors"]):
            errors += 1
            print(f"{CONSTRAINT_VECTORS}: nessun vettore {'accettato' if accepted else 'rifiutato'}")
    return checked, errors


def without_descriptions(node):
    if isinstance(node, dict):
        return {k: without_descriptions(v) for k, v in node.items() if k != "description"}
    if isinstance(node, list):
        return [without_descriptions(v) for v in node]
    return node


def constraint_definitions():
    """Le copie di RequestConstraints devono restare identiche alla definizione dei vettori."""
    reference = json.loads((ROOT / CONSTRAINTS_REFERENCE).read_text())["$defs"]["RequestConstraints"]
    errors = 0
    for path in CONSTRAINTS_COPIES:
        copy = json.loads((ROOT / path).read_text()).get("$defs", {}).get("RequestConstraints")
        if copy != reference:
            errors += 1
            print(f"{path}: RequestConstraints diversa da quella di {CONSTRAINTS_REFERENCE}")
    openapi = yaml.safe_load((ROOT / CONSTRAINTS_OPENAPI_COPY).read_text())
    copy = openapi.get("components", {}).get("schemas", {}).get("RequestConstraints")
    if without_descriptions(copy) != without_descriptions(reference):
        errors += 1
        print(f"{CONSTRAINTS_OPENAPI_COPY}: RequestConstraints diversa da quella di {CONSTRAINTS_REFERENCE}")
    return len(CONSTRAINTS_COPIES) + 1, errors


def lgw_tables():
    """Le tabelle di docs/spec/lgw.md: uscite, errori con la loro uscita, avvisi."""
    sections, current = {}, None
    for line in (ROOT / LGW_SPEC).read_text().splitlines():
        if line.startswith("## "):
            current = line[3:].strip()
            sections[current] = []
        elif current and line.startswith("| `"):
            sections[current].append([c.strip() for c in line.strip("|").split("|")])
    exits = {int(r[0].strip("`")) for r in sections.get("Codici d'uscita", [])}
    errors = {r[0].strip("`"): int(r[1]) for r in sections.get("Codici d'errore", [])}
    warnings = {r[0].strip("`") for r in sections.get("Codici degli avvisi", [])}
    return exits, errors, warnings


def lgw_codes():
    """Errori dei codici di lgw: tabelle coerenti, esempi che usano solo codici in tabella."""
    exits, codes, warnings = lgw_tables()
    checked = errors = 0
    pattern = re.compile(r"^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$")
    if exits != set(range(8)):
        errors += 1
        print(f"{LGW_SPEC}: i codici d'uscita devono essere 0-7, non {sorted(exits)}")
    if not codes or not warnings:
        errors += 1
        print(f"{LGW_SPEC}: tabella dei codici d'errore o degli avvisi non trovata")
    for code, exit_code in codes.items():
        if not pattern.match(code) or exit_code not in exits - {0}:
            errors += 1
            print(f"{LGW_SPEC}: «{code}» con uscita {exit_code} non valido")
    for f in sorted(ROOT.glob(LGW_FIXTURES)):
        checked += 1
        doc = json.loads(f.read_text())
        where = f.relative_to(ROOT)
        used = [(doc["error"]["code"], doc["exit_code"])] if "error" in doc else []
        used += [(c["code"], None) for c in doc.get("result", {}).get("checks", []) if "code" in c]
        for code, exit_code in used:
            if code not in codes:
                errors += 1
                print(f"{where}: codice d'errore «{code}» assente da {LGW_SPEC}")
            elif exit_code is not None and codes[code] != exit_code:
                errors += 1
                print(f"{where}: «{code}» esce con {codes[code]} secondo {LGW_SPEC}, non {exit_code}")
        for w in doc.get("warnings", []):
            if w["code"] not in warnings:
                errors += 1
                print(f"{where}: avviso «{w['code']}» assente da {LGW_SPEC}")
    return checked, errors


def main():
    errors = checked = 0
    for schema_path, patterns in SETS:
        schema = json.loads((ROOT / schema_path).read_text())
        Draft202012Validator.check_schema(schema)
        validator = Draft202012Validator(schema)
        for pattern in patterns:
            for f in sorted(ROOT.glob(pattern)):
                checked += 1
                for e in validator.iter_errors(json.loads(f.read_text())):
                    errors += 1
                    print(f"{f.relative_to(ROOT)}: {'/'.join(map(str, e.absolute_path))}: {e.message}")
    for c, e in (previous_minor(), secrets(), provider_tests(), chat_tokens(), constraint_vectors(),
                 constraint_definitions(), lgw_codes()):
        checked += c
        errors += e
    print(f"{checked} documenti controllati, {errors} errori")
    sys.exit(1 if errors or not checked else 0)


if __name__ == "__main__":
    main()
