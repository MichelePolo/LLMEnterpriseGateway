"""Valida snapshot ed eventi di consumo contro i loro JSON Schema.

Uso: python3 spec/tools/validate_documents.py

Controlla gli esempi dello snapshot contro il loro schema (spec/fixtures/snapshot, dalla 0.9 alla 0.13), ogni evento
di consumo (spec/fixtures/events/0.1/usage-*.json e gli expected-usage-event.json dei casi
del modello canonico) contro lo schema degli eventi di consumo e ogni payload registrato
(spec/fixtures/events/0.1/payload-*.json) e ogni chiamata MCP (mcp-call-*.json) contro il suo schema. Esce con codice 1 se trova
errori.

Controlla anche la regola delle versioni minori (ADR-0031): gli esempi della minore
precedente (spec/fixtures/snapshot/0.8 per la 0.9, 0.9 per la 0.10, 0.10 per la 0.11, 0.11 per la 0.12, 0.12 per la 0.13) devono essere validi per
lo schema della minore successiva una volta sostituita `schema_version`, cioè la nuova minore ha
solo aggiunto campi facoltativi.

Infine apre `secrets` degli esempi dalla 0.8 alla 0.13 con i token finti dei nodi d'esempio e valida il
contenuto contro secrets.schema.json (ADR-0032), e fa lo stesso con la richiesta cifrata delle
prove di connessione per un nodo (spec/fixtures/distribution/0.1, ADR-0035), che deve portare
`typ` lgw-provider-test, e la prova stessa contro ProviderTestJob di distribution.yaml.

Valida gli esempi dell'uscita di `lgw --json` (spec/fixtures/lgw/0.1) e confronta i loro
codici con le tabelle di docs/spec/lgw.md: ogni codice d'errore e d'avviso usato è in
tabella, e il codice d'uscita è quello della sua riga.

Ripete i vettori di prova del token della chat (spec/fixtures/chat/0.1/tokens.json, ADR-0036)
con l'implementazione di riferimento spec/tools/chat_token.py: ognuno deve essere accettato o
rifiutato con il motivo scritto nel vettore.

Fa lo stesso con la ricevuta firmata (spec/fixtures/receipt/0.1, ADR-0061) e
spec/tools/receipt.py: le ricevute, con almeno un vettore per ogni motivo di rifiuto, e le
prove di possesso con cui un nodo registra la sua chiave. Controlla l'impronta delle chiavi con
l'esempio della RFC 8037, che la ricevuta dell'evento d'esempio dica le stesse cose
dell'evento, e che la copia di KeySet in admin.yaml sia quella dello schema.

Ripete allo stesso modo i vettori dell'header x-gateway-constraints
(spec/fixtures/constraints/0.1/vectors.json, ADR-0054) con spec/tools/constraints.py, valida
gli esempi dell'anteprima (spec/fixtures/plan/0.1) e controlla che le copie di
RequestConstraints nel modello canonico, nell'evento di consumo e nell'anteprima siano
identiche a quella dei vettori, e quella dell'Admin API a meno delle descrizioni.

Fa lo stesso con i vettori dei guardrail (spec/fixtures/guardrails/0.1/vectors.json, ADR-0063)
e spec/tools/guardrails.py, confronta le copie delle definizioni in snapshot, evento,
anteprima e Admin API, e controlla che nella ricevuta d'esempio ci siano le etichette che
l'evento prevede.

Controlla la suite delle prove di capacità e ne ripete i casi con spec/tools/capability_tests.py
(ADR-0056), e confronta le copie di ProbeResult nell'Admin API e nella distribuzione con
quella della suite, a meno delle descrizioni. Valida il lavoro e il risultato d'esempio di una
prova di capacità (spec/fixtures/distribution/0.1/capability-test-*.json) contro
CapabilityTestJob e CapabilityTestOutcome di distribution.yaml, e li confronta: le stesse
prove, ciascuna una volta, gli id delle richieste quante le richieste, il costo entro
l'importo confermato, e l'evento di consumo della prova d'esempio tra le sue richieste.

Ripete i casi del gateway MCP (spec/fixtures/mcp/0.1, ADR-0064) con l'implementazione di
riferimento spec/tools/mcp.py, confronta le copie delle definizioni nello snapshot e apre la
richiesta cifrata con cui un nodo legge un catalogo.

Ripete i confronti fra due documenti di configurazione (spec/fixtures/configuration/0.1,
ADR-0066): i documenti sono validi, la JSON Patch porta dal primo al secondo, le modifiche per
risorsa dicono la stessa cosa e lo schema rifiuta un documento con una credenziale.
Richiede `cryptography` e PyYAML.
"""
import copy, json, pathlib, re, sys
from decimal import Decimal

import yaml
from jsonschema import Draft202012Validator
from referencing import Registry, Resource
from referencing.jsonschema import DRAFT202012

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from snapshot_secrets import FIXTURE_NODES, MCP_READ_TYP, PROVIDER_TEST_TYP, open_secrets  # noqa: E402
import chat_token  # noqa: E402
import constraints  # noqa: E402
import guardrails  # noqa: E402
import mcp  # noqa: E402
import receipt  # noqa: E402
import capability_tests  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parents[2]
SETS = [
    ("spec/schemas/snapshot/0.9/snapshot.schema.json", ["spec/fixtures/snapshot/0.9/*.json"]),
    ("spec/schemas/snapshot/0.10/snapshot.schema.json", ["spec/fixtures/snapshot/0.10/*.json"]),
    ("spec/schemas/snapshot/0.11/snapshot.schema.json", ["spec/fixtures/snapshot/0.11/*.json"]),
    ("spec/schemas/snapshot/0.12/snapshot.schema.json", ["spec/fixtures/snapshot/0.12/*.json"]),
    ("spec/schemas/snapshot/0.13/snapshot.schema.json", ["spec/fixtures/snapshot/0.13/*.json"]),
    ("spec/schemas/events/0.1/usage.schema.json", ["spec/fixtures/events/0.1/usage-*.json", "spec/fixtures/canonical/0.2/*/expected-usage-event.json"]),
    ("spec/schemas/events/0.1/payload.schema.json", ["spec/fixtures/events/0.1/payload-*.json"]),
    ("spec/schemas/events/0.1/mcp-call.schema.json", ["spec/fixtures/events/0.1/mcp-call-*.json"]),
    ("spec/schemas/mcp/0.1/vectors.schema.json", ["spec/fixtures/mcp/0.1/vectors.json"]),
    ("spec/schemas/lgw/0.1/output.schema.json", ["spec/fixtures/lgw/0.1/*.json"]),
    ("spec/schemas/plan/0.1/plan.schema.json", ["spec/fixtures/plan/0.1/*.json"]),
    ("spec/schemas/constraints/0.1/vectors.schema.json", ["spec/fixtures/constraints/0.1/vectors.json"]),
    ("spec/schemas/guardrails/0.1/vectors.schema.json", ["spec/fixtures/guardrails/0.1/vectors.json"]),
    ("spec/schemas/configuration/0.1/configuration.schema.json", ["spec/fixtures/configuration/0.1/export.json"]),
]

# Schema di una minore, esempi della minore precedente e la versione che li sostituisce
# nella prova.
SNAPSHOT_PREVIOUS_MINOR = [
    ("spec/schemas/snapshot/0.9/snapshot.schema.json", "spec/fixtures/snapshot/0.8/*.json", "0.9.0"),
    ("spec/schemas/snapshot/0.10/snapshot.schema.json", "spec/fixtures/snapshot/0.9/*.json", "0.10.0"),
    ("spec/schemas/snapshot/0.11/snapshot.schema.json", "spec/fixtures/snapshot/0.10/*.json", "0.11.0"),
    ("spec/schemas/snapshot/0.12/snapshot.schema.json", "spec/fixtures/snapshot/0.11/*.json", "0.12.0"),
    ("spec/schemas/snapshot/0.13/snapshot.schema.json", "spec/fixtures/snapshot/0.12/*.json", "0.13.0"),
]
SECRETS = [
    ("spec/schemas/snapshot/0.9/secrets.schema.json", "spec/fixtures/snapshot/0.8/*.json"),
    ("spec/schemas/snapshot/0.9/secrets.schema.json", "spec/fixtures/snapshot/0.9/*.json"),
    ("spec/schemas/snapshot/0.10/secrets.schema.json", "spec/fixtures/snapshot/0.10/*.json"),
    ("spec/schemas/snapshot/0.11/secrets.schema.json", "spec/fixtures/snapshot/0.11/*.json"),
    ("spec/schemas/snapshot/0.12/secrets.schema.json", "spec/fixtures/snapshot/0.12/*.json"),
    ("spec/schemas/snapshot/0.13/secrets.schema.json", "spec/fixtures/snapshot/0.13/*.json"),
]
CHAT_TOKENS = "spec/fixtures/chat/0.1/tokens.json"
RECEIPT_VECTORS = "spec/fixtures/receipt/0.1/receipts.json"
RECEIPT_REGISTRATIONS = "spec/fixtures/receipt/0.1/registrations.json"
RECEIPT_EVENT = "spec/fixtures/events/0.1/usage-signed-receipt.json"
RECEIPT_LGW = "spec/fixtures/lgw/0.1/receipt-verify*.json"
# The public key of RFC 8037, A.2, and its thumbprint, A.3.
RFC8037_KEY = {"kty": "OKP", "crv": "Ed25519", "x": "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo"}
RFC8037_THUMBPRINT = "kPrK_qmxVWaYVA9wwBF6Iuo3vVzz7TxHCTwXBygrS4k"
CONSTRAINT_VECTORS = "spec/fixtures/constraints/0.1/vectors.json"
# The reference RequestConstraints and the schemas that carry an identical copy of it.
CONSTRAINTS_REFERENCE = "spec/schemas/constraints/0.1/vectors.schema.json"
CONSTRAINTS_COPIES = [
    "spec/schemas/canonical/0.2/canonical.schema.json",
    "spec/schemas/events/0.1/usage.schema.json",
    "spec/schemas/plan/0.1/plan.schema.json",
    "spec/schemas/receipt/0.1/receipt.schema.json",
]
# The OpenAPI copy has English descriptions: it is compared without them.
CONSTRAINTS_OPENAPI_COPY = "spec/openapi/admin.yaml"
GUARDRAIL_VECTORS = "spec/fixtures/guardrails/0.1/vectors.json"
# The reference definitions of the guardrails and the schemas that carry identical copies.
GUARDRAIL_REFERENCE = "spec/schemas/guardrails/0.1/vectors.schema.json"
GUARDRAIL_REPORT = ("GuardrailReport", "GuardrailMatch", "GuardrailUnread")
GUARDRAIL_COPIES = {
    "spec/schemas/snapshot/0.12/snapshot.schema.json": ("GuardrailRule", "GuardrailCheck"),
    "spec/schemas/snapshot/0.13/snapshot.schema.json": ("GuardrailRule", "GuardrailCheck"),
    "spec/schemas/events/0.1/usage.schema.json": GUARDRAIL_REPORT,
    "spec/schemas/events/0.1/mcp-call.schema.json": GUARDRAIL_REPORT,
    "spec/schemas/plan/0.1/plan.schema.json": GUARDRAIL_REPORT,
    "spec/schemas/configuration/0.1/configuration.schema.json": ("GuardrailRule", "GuardrailCheck"),
}
CONFIGURATION_SCHEMA = "spec/schemas/configuration/0.1/configuration.schema.json"
CONFIGURATION_DIFFS = "spec/fixtures/configuration/0.1/diff-vectors.json"
MCP_VECTORS = "spec/fixtures/mcp/0.1/vectors.json"
# The reference definitions of MCP servers and their elements, copied into the snapshot.
MCP_REFERENCE = "spec/schemas/mcp/0.1/vectors.schema.json"
MCP_SNAPSHOT = "spec/schemas/snapshot/0.13/snapshot.schema.json"
MCP_DEFINITIONS = ("McpServerName", "McpServer", "McpTool", "McpResource", "McpResourceTemplate", "McpPrompt")
MCP_READ_REQUEST = "spec/schemas/distribution/0.1/mcp-read-request.schema.json"
MCP_READ_JOB = "spec/fixtures/distribution/0.1/mcp-read-job.json"
MCP_READ_OUTCOME = "spec/fixtures/distribution/0.1/mcp-read-outcome.json"
LGW_SPEC = "docs/spec/lgw.md"
LGW_FIXTURES = "spec/fixtures/lgw/0.1/*.json"
# The reference ProbeResult and the OpenAPI schemas that carry a copy of it, compared without
# descriptions.
PROBE_RESULT_REFERENCE = "spec/schemas/capability-tests/0.1/result.schema.json"
PROBE_RESULT_COPIES = ["spec/openapi/admin.yaml", "spec/openapi/distribution.yaml"]
CAPABILITY_JOB = "spec/fixtures/distribution/0.1/capability-test-job.json"
CAPABILITY_OUTCOME = "spec/fixtures/distribution/0.1/capability-test-outcome.json"
CAPABILITY_EVENT = "spec/fixtures/events/0.1/usage-capability-test.json"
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


def capability_test_documents():
    """Errori del lavoro e del risultato d'esempio di una prova di capacità, e della loro coerenza."""
    contract = yaml.safe_load((ROOT / "spec/openapi/distribution.yaml").read_text())
    uri = "urn:lgw:distribution"
    registry = Registry().with_resource(uri, Resource.from_contents(contract, default_specification=DRAFT202012))

    def problems(name, doc):
        validator = Draft202012Validator({"$ref": f"{uri}#/components/schemas/{name}"}, registry=registry,
                                         format_checker=Draft202012Validator.FORMAT_CHECKER)
        return [f"({name}) {'/'.join(map(str, e.absolute_path))}: {e.message}" for e in validator.iter_errors(doc)]

    job = json.loads((ROOT / CAPABILITY_JOB).read_text())
    outcome = json.loads((ROOT / CAPABILITY_OUTCOME).read_text())
    event = json.loads((ROOT / CAPABILITY_EVENT).read_text())["data"]
    found = [f"{CAPABILITY_JOB} {m}" for m in problems("CapabilityTestJob", job)]
    found += [f"{CAPABILITY_OUTCOME} {m}" for m in problems("CapabilityTestOutcome", outcome)]
    names = [r["name"] for r in outcome["probes"]]
    if sorted(names) != sorted(job["probes"]) or len(set(names)) != len(names):
        found.append(f"{CAPABILITY_OUTCOME}: prove {names}, il lavoro chiede {job['probes']}")
    if outcome["suite_version"] != job["suite_version"] or outcome["snapshot_version"] < job["snapshot_version"]:
        found.append(f"{CAPABILITY_OUTCOME}: suite o snapshot diversi da quelli del lavoro")
    spent = Decimal(0)
    for r in outcome["probes"]:
        if len(r.get("request_ids", [])) != r["requests"]:
            found.append(f"{CAPABILITY_OUTCOME}: {r['name']} ha {r['requests']} richieste e {len(r.get('request_ids', []))} id")
        if "cost" in r:
            if "max_cost" in job and r["cost"]["currency"] != job["max_cost"]["currency"]:
                found.append(f"{CAPABILITY_OUTCOME}: {r['name']} costa in {r['cost']['currency']}")
            spent += Decimal(r["cost"]["amount"])
    if "max_cost" in job and spent > Decimal(job["max_cost"]["amount"]):
        found.append(f"{CAPABILITY_OUTCOME}: spesa {spent} oltre l'importo confermato {job['max_cost']['amount']}")
    mark = event.get("capability_test", {})
    ids = {i for r in outcome["probes"] if r["name"] == mark.get("probe") for i in r.get("request_ids", [])}
    if mark.get("test_id") != job["id"] or event["request_id"] not in ids \
            or event["tenant"]["api_key_id"] != "cpt_" + job["id"].removeprefix("ctest_") \
            or event["tenant"]["user_id"] != job["user_id"] or event["tenant"]["project_id"] != job["project_id"]:
        found.append(f"{CAPABILITY_EVENT}: non corrisponde alla prova d'esempio {job['id']}")
    for m in found:
        print(m)
    return 3, len(found)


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


def signed_receipts():
    """Errori della ricevuta firmata: vettori, registrazioni, evento d'esempio, copie dello schema."""
    schema = json.loads(receipt.SCHEMA.read_text())
    Draft202012Validator.check_schema(schema)
    found, checked = [], 0
    if receipt.thumbprint(RFC8037_KEY) != RFC8037_THUMBPRINT:
        found.append("receipt.py: l'impronta non è quella dell'esempio della RFC 8037")

    doc = json.loads((ROOT / RECEIPT_VECTORS).read_text())
    keys = receipt.read_keys(json.loads((ROOT / doc["keys"]).read_text()))
    header_value = receipt.definition("Compact")
    for v in doc["vectors"]:
        checked += 1
        _, reason = receipt.check(v["receipt"], keys, v.get("conditions", {}))
        if v["accepted"] != (reason is None) or reason != v.get("reason"):
            found.append(f"{RECEIPT_VECTORS}: «{v['name']}»: il verificatore di riferimento dice {reason!r}, il vettore {v.get('reason')!r}")
        if v["accepted"] and not header_value.is_valid(v["receipt"]):
            found.append(f"{RECEIPT_VECTORS}: «{v['name']}» non sta nell'header")
    registrations = json.loads((ROOT / RECEIPT_REGISTRATIONS).read_text())
    if registrations["node_token"] not in FIXTURE_NODES.values():
        found.append(f"{RECEIPT_REGISTRATIONS}: node_token non è quello di un nodo d'esempio")
    for v in registrations["vectors"]:
        checked += 1
        jwk, reason = receipt.verify_registration(v["proof"], registrations["node_token"])
        if v["accepted"] != (reason is None) or reason != v.get("reason"):
            found.append(f"{RECEIPT_REGISTRATIONS}: «{v['name']}»: il riferimento dice {reason!r}, il vettore {v.get('reason')!r}")
        elif jwk and receipt.thumbprint(jwk) != v["kid"]:
            found.append(f"{RECEIPT_REGISTRATIONS}: «{v['name']}»: kid diverso dall'impronta")
    for path, vectors, reasons in ((RECEIPT_VECTORS, doc["vectors"], receipt.REASONS),
                                   (RECEIPT_REGISTRATIONS, registrations["vectors"], receipt.REGISTRATION_REASONS)):
        missing = {None, *reasons} - {v.get("reason") for v in vectors}
        if missing:
            found.append(f"{path}: nessun vettore per {sorted(map(str, missing))}")

    checked += 1
    event = json.loads((ROOT / RECEIPT_EVENT).read_text())["data"]
    claims, reason = receipt.verify(event["signed_receipt"], keys)
    if reason is not None:
        found.append(f"{RECEIPT_EVENT}: signed_receipt non valida ({reason})")
    else:
        labels = {w["code"] + (f":{w['field']}" if "field" in w else "") for w in event.get("warnings", [])}
        same = {
            "jti": event["request_id"], "org": event["tenant"]["organization_id"], "prj": event["tenant"]["project_id"],
            "key": event["tenant"]["api_key_id"], "model": event["model"], "dialect": event["dialect"],
            "attempts": len(event["attempts"]), "local": all(a["local"] for a in event["attempts"]),
            "translated": event.get("translated", False), "config": event["config_version"],
            "constraints": event["constraints"], "mode": event["constraints"]["mode"],
        }
        found += [f"{RECEIPT_EVENT}: {k} è {claims.get(k)!r} nella ricevuta e {v!r} nell'evento"
                  for k, v in same.items() if claims.get(k) != v]
        report = event.get("guardrails", {})
        if claims.get("guardrails", []) != guardrails.labels(report.get("matches", []), report.get("unread", []))[0]:
            found.append(f"{RECEIPT_EVENT}: le etichette dei guardrail non sono quelle dell'evento")
        if not set(claims["warnings"]) <= labels:
            found.append(f"{RECEIPT_EVENT}: la ricevuta ha avvisi che l'evento non ha")
    for f in sorted(ROOT.glob(RECEIPT_LGW)):
        result = json.loads(f.read_text()).get("result")
        for e in receipt.definition("Claims").iter_errors(result["claims"]) if result else ():
            found.append(f"{f.relative_to(ROOT)} (claims): {'/'.join(map(str, e.absolute_path))}: {e.message}")

    event_schema = json.loads((ROOT / "spec/schemas/events/0.1/usage.schema.json").read_text())
    in_event = event_schema["$defs"]["UsageRecord"]["properties"]["signed_receipt"]
    if without_descriptions(in_event) != without_descriptions(schema["$defs"]["Compact"]):
        found.append("usage.schema.json: signed_receipt diverso da Compact di receipt.schema.json")
    copy = yaml.safe_load((ROOT / "spec/openapi/admin.yaml").read_text())["components"]["schemas"]["ReceiptKeySet"]
    if without_descriptions(copy) != without_descriptions(schema["$defs"]["KeySet"]):
        found.append("admin.yaml: ReceiptKeySet diverso da KeySet di receipt.schema.json")
    for m in found:
        print(m)
    return checked, len(found)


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


def guardrail_vectors():
    """Errori dei vettori dei guardrail: corrispondenze, contenuto non letto, etichette, evento fermato."""
    doc = json.loads((ROOT / GUARDRAIL_VECTORS).read_text())
    checked = errors = 0

    def compare(name, got, expected):
        nonlocal checked, errors
        checked += 1
        if got != expected:
            errors += 1
            print(f"{GUARDRAIL_VECTORS}: «{name}»: il valutatore di riferimento dice {got!r}, il vettore {expected!r}")

    for v in doc["requests"]:
        matches, unread = guardrails.request(v["dialect"], v["body"], v["levels"])
        compare(v["name"], (matches, unread, guardrails.outcome(matches), *guardrails.labels(matches, unread)),
                (v["matches"], v["unread"], v["outcome"], v["labels"], v["labels_omitted"]))
    for v in doc["streams"]:
        compare(v["name"], guardrails.stream(v["events"], v["levels"]), (v["matches"], v["stopped_at"]))
    for v in doc["mcp_requests"]:
        got = guardrails.mcp_request(v["server"], v["on_premises"], v.get("tool"), v["params"], v["levels"])
        compare(v["name"], got, (v["matches"], v["stopped_by"], v["listed"]))
    for v in doc["mcp_results"]:
        compare(v["name"], guardrails.mcp_result(v["result"], v["levels"]), (v["matches"], v["unread"], v["stopped_by"]))
    missing = {"flag", "local", "block", None} - {v["outcome"] for v in doc["requests"]}
    if missing:
        errors += 1
        print(f"{GUARDRAIL_VECTORS}: nessun vettore con esito {sorted(map(str, missing))}")
    return checked, errors


def guardrail_definitions():
    """Le copie delle definizioni dei guardrail devono restare identiche a quelle dei vettori."""
    reference = json.loads((ROOT / GUARDRAIL_REFERENCE).read_text())["$defs"]
    openapi = yaml.safe_load((ROOT / "spec/openapi/admin.yaml").read_text())["components"]["schemas"]
    checked = errors = 0
    for path, names in GUARDRAIL_COPIES.items():
        copies = json.loads((ROOT / path).read_text())["$defs"]
        for name in names:
            checked += 1
            if copies.get(name) != reference[name]:
                errors += 1
                print(f"{path}: {name} diversa da quella di {GUARDRAIL_REFERENCE}")
    for name in ("GuardrailRule", "GuardrailCheck", *GUARDRAIL_REPORT):
        checked += 1
        copy = json.loads(json.dumps(openapi.get(name)).replace("#/components/schemas/", "#/$defs/"))
        if without_descriptions(copy) != without_descriptions(reference[name]):
            errors += 1
            print(f"admin.yaml: {name} diversa da quella di {GUARDRAIL_REFERENCE}")
    return checked, errors


def mcp_contracts():
    """Errori del gateway MCP: casi di prova, copie delle definizioni, lettura d'esempio di un catalogo."""
    document = json.loads((ROOT / MCP_VECTORS).read_text())
    found = [f"{MCP_VECTORS}: {m}" for m in mcp.replay(document)]
    checked = sum(len(v) for k, v in document.items() if k != "servers")

    reference = json.loads((ROOT / MCP_REFERENCE).read_text())["$defs"]
    snapshot = json.loads((ROOT / MCP_SNAPSHOT).read_text())["$defs"]
    for name in MCP_DEFINITIONS:
        checked += 1
        if snapshot.get(name) != reference[name]:
            found.append(f"{MCP_SNAPSHOT}: {name} diversa da quella di {MCP_REFERENCE}")

    contract = yaml.safe_load((ROOT / "spec/openapi/distribution.yaml").read_text())
    uri = "urn:lgw:distribution"
    registry = Registry().with_resource(uri, Resource.from_contents(contract, default_specification=DRAFT202012))
    job = json.loads((ROOT / MCP_READ_JOB).read_text())
    outcome = json.loads((ROOT / MCP_READ_OUTCOME).read_text())
    node_id = job["request"]["recipients"][0]["header"]["kid"]
    _, content = open_secrets(job["request"], FIXTURE_NODES[node_id], MCP_READ_TYP)
    request_schema = json.loads((ROOT / MCP_READ_REQUEST).read_text())
    Draft202012Validator.check_schema(request_schema)
    for where, schema, doc in ((MCP_READ_JOB, {"$ref": f"{uri}#/components/schemas/McpReadJob"}, job),
                               (MCP_READ_OUTCOME, {"$ref": f"{uri}#/components/schemas/McpReadOutcome"}, outcome),
                               (f"{MCP_READ_JOB} (richiesta per {node_id})", request_schema, content)):
        checked += 1
        validator = Draft202012Validator(schema, registry=registry, format_checker=Draft202012Validator.FORMAT_CHECKER)
        found += [f"{where}: {'/'.join(map(str, e.absolute_path))}: {e.message}" for e in validator.iter_errors(doc)]
    for m in found:
        print(m)
    return checked, len(found)


def pointer(path):
    return [p.replace("~1", "/").replace("~0", "~") for p in path.split("/")[1:]]


def patched(doc, operations):
    """Applica una JSON Patch (RFC 6902) fatta di add, remove e replace su oggetti."""
    doc = copy.deepcopy(doc)
    for o in operations:
        *parents, last = pointer(o["path"])
        target = doc
        for p in parents:
            target = target[p]
        if (last in target) != (o["op"] != "add"):
            raise ValueError(f"{o['op']} {o['path']}")
        if o["op"] == "remove":
            del target[last]
        else:
            target[last] = o["value"]
    return doc


def configuration_diffs():
    """Errori nei confronti d'esempio fra due documenti di configurazione."""
    schema = json.loads((ROOT / CONFIGURATION_SCHEMA).read_text())
    openapi = yaml.safe_load((ROOT / "spec/openapi/admin.yaml").read_text())["components"]["schemas"]
    change = openapi["ConfigChange"]["properties"]
    validator = Draft202012Validator(schema)
    errors = checked = 0
    for case in json.loads((ROOT / CONFIGURATION_DIFFS).read_text())["cases"]:
        checked += 1
        found = [e.message for side in ("from", "to") for e in validator.iter_errors(case[side])]
        if patched(case["from"], case["patch"]) != case["to"]:
            found.append("la patch non porta da from a to")
        # The same operations, told by resource: as many, unless a resource comes or goes.
        for c in case["changes"]:
            if c["action"] not in change["action"]["enum"] or c["resource_type"] not in change["resource_type"]["enum"]:
                found.append(f"azione o tipo fuori dal contratto: {c['action']} {c['resource_type']}")
        operations = sum(len(c["fields"]) if c["action"] == "updated" else 1 for c in case["changes"])
        if operations != len(case["patch"]):
            found.append(f"{len(case['patch'])} operazioni nella patch, {operations} nelle modifiche")
        for message in found:
            errors += 1
            print(f"{CONFIGURATION_DIFFS}: {case['name']}: {message}")
        for field in ("credential", "credential_enc", "last_four"):
            secret = copy.deepcopy(case["from"])
            next(iter(secret["resources"]["providers"].values()))[field] = "x"
            checked += 1
            if validator.is_valid(secret):
                errors += 1
                print(f"{CONFIGURATION_SCHEMA}: accetta {field} in un provider")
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


def probe_result_definitions():
    """Le copie di ProbeResult nei file OpenAPI devono restare identiche a quella della suite."""
    reference = json.loads((ROOT / PROBE_RESULT_REFERENCE).read_text())["$defs"]["ProbeResult"]
    errors = 0
    for path in PROBE_RESULT_COPIES:
        copy = yaml.safe_load((ROOT / path).read_text()).get("components", {}).get("schemas", {}).get("ProbeResult")
        if without_descriptions(copy) != without_descriptions(reference):
            errors += 1
            print(f"{path}: ProbeResult diversa da quella di {PROBE_RESULT_REFERENCE}")
    return len(PROBE_RESULT_COPIES), errors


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
    if exits != set(range(10)):
        errors += 1
        print(f"{LGW_SPEC}: i codici d'uscita devono essere 0-9, non {sorted(exits)}")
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
    for c, e in (previous_minor(), secrets(), provider_tests(), capability_test_documents(), chat_tokens(), signed_receipts(), constraint_vectors(),
                 guardrail_vectors(), guardrail_definitions(), mcp_contracts(), configuration_diffs(),
                 constraint_definitions(), lgw_codes(), capability_tests.check(), probe_result_definitions()):
        checked += c
        errors += e
    print(f"{checked} documenti controllati, {errors} errori")
    sys.exit(1 if errors or not checked else 0)


if __name__ == "__main__":
    main()
