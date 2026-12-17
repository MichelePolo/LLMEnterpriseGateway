"""Valida snapshot ed eventi di consumo contro i loro JSON Schema.

Uso: python3 spec/tools/validate_documents.py

Controlla gli esempi dello snapshot contro il loro schema (spec/fixtures/snapshot/0.6 e
0.7: la 0.6 resta finché il nodo non legge la 0.7), ogni evento
di consumo (spec/fixtures/events/0.1/usage-*.json e gli expected-usage-event.json dei casi
del modello canonico) contro lo schema degli eventi di consumo e ogni payload registrato
(spec/fixtures/events/0.1/payload-*.json) contro il suo schema. Esce con codice 1 se trova
errori.

Controlla anche la regola delle versioni minori (ADR-0031): gli esempi della minore
precedente (spec/fixtures/snapshot/0.6) devono essere validi per lo schema corrente una
volta sostituita `schema_version`, cioè la nuova minore ha solo aggiunto campi facoltativi.

Infine apre `secrets` degli esempi 0.7 con i token finti dei nodi d'esempio e valida il
contenuto contro secrets.schema.json (ADR-0032). Richiede `cryptography`.
"""
import json, pathlib, sys

from jsonschema import Draft202012Validator

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from snapshot_secrets import FIXTURE_NODES, open_secrets  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parents[2]
SETS = [
    ("spec/schemas/snapshot/0.6/snapshot.schema.json", ["spec/fixtures/snapshot/0.6/*.json"]),
    ("spec/schemas/snapshot/0.7/snapshot.schema.json", ["spec/fixtures/snapshot/0.7/*.json"]),
    ("spec/schemas/events/0.1/usage.schema.json", ["spec/fixtures/events/0.1/usage-*.json", "spec/fixtures/canonical/0.2/*/expected-usage-event.json"]),
    ("spec/schemas/events/0.1/payload.schema.json", ["spec/fixtures/events/0.1/payload-*.json"]),
]

# Schema corrente dello snapshot, esempi della minore precedente e la versione che li
# sostituisce nella prova.
SNAPSHOT_PREVIOUS_MINOR = (
    "spec/schemas/snapshot/0.7/snapshot.schema.json",
    "spec/fixtures/snapshot/0.6/*.json",
    "0.7.0",
)
SECRETS = ("spec/schemas/snapshot/0.7/secrets.schema.json", "spec/fixtures/snapshot/0.7/*.json")


def previous_minor():
    """Errori degli esempi della minore precedente letti con lo schema corrente."""
    schema_path, pattern, current = SNAPSHOT_PREVIOUS_MINOR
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
    schema_path, pattern = SECRETS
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
    for c, e in (previous_minor(), secrets()):
        checked += c
        errors += e
    print(f"{checked} documenti controllati, {errors} errori")
    sys.exit(1 if errors or not checked else 0)


if __name__ == "__main__":
    main()
