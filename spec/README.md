# Contratti eseguibili

Questa cartella contiene i contratti in forma leggibile dalle macchine. La specifica in
prosa sta in [docs/spec/](../docs/spec/): se i due divergono, si corregge prima la prosa e
poi questi file, nello stesso commit.

| Percorso | Contenuto |
| --- | --- |
| [schemas/canonical/0.2/](schemas/canonical/0.2/) | JSON Schema (draft 2020-12) del modello canonico v0.2 (la 0.2 aggiunge gli embedding) |
| [fixtures/canonical/0.2/](fixtures/canonical/0.2/README.md) | Casi di andata e ritorno tra i dialetti e il modello canonico |
| [tools/validate_canonical.py](tools/validate_canonical.py) | Valida i casi contro lo schema e controlla le invarianti degli stream |
| [tools/probe_bifrost.py](tools/probe_bifrost.py) | Verifica con chiavi reali che cosa Bifrost lascia passare intatto ([dettagli](../docs/spec/bifrost.md)) |
| [tools/probe_bifrost_direct_keys.py](tools/probe_bifrost_direct_keys.py) | Verifica senza chiavi reali, con un server finto, le chiavi dirette di Bifrost su tutte le rotte del gateway ([dettagli](../docs/spec/bifrost.md#chiavi-dirette)) |
| [../crates/canonical/tests/fixtures.rs](../crates/canonical/tests/fixtures.rs) | Stessi controlli in Rust, più l'andata e ritorno dei casi attraverso i tipi del gateway (`cargo test -p lgw-canonical`) |
| [openapi/inference.yaml](openapi/inference.yaml) | OpenAPI 3.1 dell'API di inferenza ([prosa](../docs/spec/inference-api.md)) |
| [openapi/admin.yaml](openapi/admin.yaml) | OpenAPI 3.1 dell'Admin API ([prosa](../docs/spec/admin-api.md)) |
| [openapi/distribution.yaml](openapi/distribution.yaml) | OpenAPI 3.1 della distribuzione degli snapshot ai nodi ([prosa](../docs/spec/configuration.md#protocollo-di-distribuzione)) |
| [tools/check_openapi.py](tools/check_openapi.py) | Controllo strutturale dei file OpenAPI e dei casi dei dialetti contro i loro schemi |
| [schemas/snapshot/0.7/](schemas/snapshot/0.7/snapshot.schema.json) | JSON Schema dello snapshot di configurazione dei nodi ([prosa](../docs/spec/configuration.md#snapshot)) e del contenuto di `secrets` ([secrets.schema.json](schemas/snapshot/0.7/secrets.schema.json)) |
| [schemas/snapshot/0.8/](schemas/snapshot/0.8/snapshot.schema.json) | Lo snapshot 0.8, con la chat della console ([ADR-0036](../docs/adr/0036-chat-nella-console.md)): scritto prima del codice, sostituirà la 0.7 quando il nodo lo leggerà |
| [schemas/chat/0.1/](schemas/chat/0.1/token.schema.json), [fixtures/chat/0.1/](fixtures/chat/0.1/tokens.json) | Header e claims del token della chat della console, e i casi di prova della verifica sul nodo, uno per ogni motivo di rifiuto ([prosa](../docs/spec/inference-api.md#token-della-chat)) |
| [schemas/events/0.1/](schemas/events/0.1/usage.schema.json) | JSON Schema dell'evento di consumo `lgw.usage.recorded` ([prosa](../docs/observability.md#eventi-di-consumo)) |
| [schemas/distribution/0.1/](schemas/distribution/0.1/provider-test-request.schema.json), [fixtures/distribution/0.1/](fixtures/distribution/0.1/) | Contenuto in chiaro della prova di connessione cifrata per un nodo, ed esempi cifrati per un nodo d'esempio ([prosa](../docs/spec/configuration.md#prove-di-connessione-dai-nodi), [ADR-0035](../docs/adr/0035-prova-di-connessione-eseguita-da-un-nodo.md)) |
| [fixtures/snapshot/0.7/](fixtures/snapshot/0.7/example.json), [fixtures/snapshot/0.8/](fixtures/snapshot/0.8/example.json), [fixtures/events/0.1/](fixtures/events/0.1/) | Esempi validi degli schemi; [fixtures/snapshot/0.6/](fixtures/snapshot/0.6/example.json) e l'esempio 0.7 servono a controllare che la minore precedente sia ancora valida ([ADR-0031](../docs/adr/0031-compatibilita-snapshot-ed-eta-massima.md)) e ai test del nodo, che la legge dalla copia su disco |
| [tools/validate_documents.py](tools/validate_documents.py) | Valida snapshot ed eventi di consumo, compresi gli eventi attesi dei casi canonici, apre `secrets` degli esempi e rifà la verifica dei casi di prova dei token della chat |
| [tools/chat_token.py](tools/chat_token.py) | Implementazione di riferimento del token della chat (JWT EdDSA): firma, verifica con i motivi di rifiuto, e genera l'esempio dello snapshot 0.8 e i casi di prova con chiavi derivate da stringhe pubbliche, che non sono segreti |
| [tools/snapshot_secrets.py](tools/snapshot_secrets.py) | Implementazione di riferimento di `secrets` (JWE per nodo, [ADR-0032](../docs/adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md)): genera l'esempio 0.7 con i token finti dei nodi d'esempio |

## Schemi del modello canonico

| File | Valida |
| --- | --- |
| `canonical.schema.json` | Tutte le definizioni condivise (`$defs`) |
| `request.schema.json` | `CanonicalRequest` |
| `response.schema.json` | `CanonicalResponse` |
| `stream-event.schema.json` | Un singolo `StreamEvent` |
| `stream.schema.json` | Una sequenza di eventi |
| `error.schema.json` | `CanonicalError` |

La versione dello schema è nel percorso (`0.1`). Una nuova versione minore aggiunge una
cartella e lascia intatta la precedente, così i dati salvati restano verificabili
([versionamento](../docs/spec/canonical-model.md#versionamento)).

Le invarianti d'ordine degli stream (primo e ultimo evento, coppie di inizio e fine blocco,
blocco finale uguale alla somma dei delta) non si possono esprimere in JSON Schema: le
controlla lo script di validazione.

## Validare

```bash
pip install "jsonschema>=4.18" pyyaml cryptography
python3 spec/tools/validate_canonical.py spec/schemas/canonical/0.2 spec/fixtures/canonical/0.2
python3 spec/tools/check_openapi.py spec/openapi/inference.yaml --fixtures spec/fixtures/canonical/0.2
python3 spec/tools/check_openapi.py spec/openapi/admin.yaml
python3 spec/tools/check_openapi.py spec/openapi/distribution.yaml
python3 spec/tools/validate_documents.py
```

`check_openapi.py` (richiede anche PyYAML) non è un validatore OpenAPI completo: controlla
versione, riferimenti interni, validità di ogni schema come JSON Schema 2020-12, unicità degli
`operationId`, parametri di percorso, chiavi YAML duplicate, presenza di `x-required-role`, e valida i file dei dialetti dei casi contro gli schemi
dell'API. Un linter standard (ad esempio Redocly o Spectral) lo sostituirà in CI.

Linter standard (configurazione in [redocly.yaml](../redocly.yaml)):

```bash
npx @redocly/cli@2 lint spec/openapi/inference.yaml spec/openapi/admin.yaml spec/openapi/distribution.yaml
```

## Client TypeScript

Il client della console si genera dall'Admin API. Il codice generato non sta nel repository
finché non esiste l'app React (fase 4).

```bash
npx openapi-typescript@7 spec/openapi/admin.yaml -o admin.d.ts --default-non-nullable=false
```

`--default-non-nullable=false` è necessario: senza, i campi con un valore di default
diventano obbligatori anche nei corpi delle richieste. I tipi si usano con `openapi-fetch`.

Gli script sono strumenti temporanei della fase di specifica. Con lo scheletro del
repository la stessa verifica passerà ai test Rust del crate `canonical` e alla CI.
