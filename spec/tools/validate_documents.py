"""Valida snapshot ed eventi di consumo contro i loro JSON Schema.

Uso: python3 spec/tools/validate_documents.py

Controlla spec/fixtures/snapshot/0.3/*.json contro lo schema dello snapshot, ogni evento
di consumo (spec/fixtures/events/0.1/usage-*.json e gli expected-usage-event.json dei casi
del modello canonico) contro lo schema degli eventi di consumo e ogni payload registrato
(spec/fixtures/events/0.1/payload-*.json) contro il suo schema. Esce con codice 1 se trova
errori.
"""
import json, pathlib, sys

from jsonschema import Draft202012Validator

ROOT = pathlib.Path(__file__).resolve().parents[2]
SETS = [
    ("spec/schemas/snapshot/0.3/snapshot.schema.json", ["spec/fixtures/snapshot/0.3/*.json"]),
    ("spec/schemas/events/0.1/usage.schema.json", ["spec/fixtures/events/0.1/usage-*.json", "spec/fixtures/canonical/0.1/*/expected-usage-event.json"]),
    ("spec/schemas/events/0.1/payload.schema.json", ["spec/fixtures/events/0.1/payload-*.json"]),
]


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
    print(f"{checked} documenti controllati, {errors} errori")
    sys.exit(1 if errors or not checked else 0)


if __name__ == "__main__":
    main()
