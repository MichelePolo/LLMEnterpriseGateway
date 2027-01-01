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
| [schemas/snapshot/0.13/](schemas/snapshot/0.13/snapshot.schema.json), [fixtures/snapshot/0.13/](fixtures/snapshot/0.13/example.json) | La 0.12 più i server MCP e la metrica `mcp_calls`, facoltativi ([ADR-0064](../docs/adr/0064-gateway-mcp.md)). È la versione in uso |
| [schemas/snapshot/0.12/](schemas/snapshot/0.12/snapshot.schema.json), [fixtures/snapshot/0.12/](fixtures/snapshot/0.12/example.json) | La 0.11 più i guardrail, facoltativi ([ADR-0063](../docs/adr/0063-guardrail-sul-contenuto.md)). |
| [schemas/snapshot/0.11/](schemas/snapshot/0.11/snapshot.schema.json) | La 0.10 più la capacità facoltativa `logprobs` dei deployment ([ADR-0058](../docs/adr/0058-elenco-dei-campi-inoltrati-su-chat-completions.md)), che assente vale falso: la versione che nodo e piano di controllo usano |
| [schemas/snapshot/0.10/](schemas/snapshot/0.10/snapshot.schema.json) | La 0.9 più la capacità facoltativa `streaming_tools` dei deployment ([ADR-0056](../docs/adr/0056-prove-di-capacita.md)), che assente vale come `tools`: il nodo la legge ancora dalla propria copia su disco ([ADR-0031](../docs/adr/0031-compatibilita-snapshot-ed-eta-massima.md)) |
| [schemas/snapshot/0.9/](schemas/snapshot/0.9/snapshot.schema.json) | JSON Schema dello snapshot di configurazione dei nodi ([prosa](../docs/spec/configuration.md#snapshot)), con la chat della console dalla 0.8 ([ADR-0036](../docs/adr/0036-chat-nella-console.md)) e dalla 0.9 la lista di uscita dell'installazione ([ADR-0038](../docs/adr/0038-controlli-di-rete-a-ogni-connessione.md)), `on_premises` dei provider e `remote_execution` dei deployment ([ADR-0039](../docs/adr/0039-modelli-ospitati-in-casa.md)), e del contenuto di `secrets` ([secrets.schema.json](schemas/snapshot/0.9/secrets.schema.json)) |
| [schemas/configuration/0.1/](schemas/configuration/0.1/configuration.schema.json), [fixtures/configuration/0.1/](fixtures/configuration/0.1/export.json) | Documento della configurazione di un'organizzazione a una versione, senza segreti, un'esportazione d'esempio e i casi di prova del confronto ([diff-vectors.json](fixtures/configuration/0.1/diff-vectors.json)), che `validate_documents.py` e il piano di controllo leggono tutti e due ([prosa](../docs/spec/configuration.md#documento-di-una-versione), [ADR-0066](../docs/adr/0066-versioni-confronto-e-rollback.md)) |
| [schemas/chat/0.1/](schemas/chat/0.1/token.schema.json), [fixtures/chat/0.1/](fixtures/chat/0.1/tokens.json) | Header e claims del token della chat della console, e i casi di prova della verifica sul nodo, uno per ogni motivo di rifiuto ([prosa](../docs/spec/inference-api.md#token-della-chat)) |
| [schemas/events/0.1/](schemas/events/0.1/usage.schema.json) | JSON Schema dell'evento di consumo `lgw.usage.recorded` ([prosa](../docs/observability.md#eventi-di-consumo)) e del payload registrato `lgw.payload.captured` ([payload.schema.json](schemas/events/0.1/payload.schema.json), [prosa](../docs/observability.md#payload-store)) |
| [schemas/distribution/0.1/](schemas/distribution/0.1/provider-test-request.schema.json), [fixtures/distribution/0.1/](fixtures/distribution/0.1/) | Contenuto in chiaro della prova di connessione cifrata per un nodo, ed esempi cifrati per un nodo d'esempio ([prosa](../docs/spec/configuration.md#prove-di-connessione-dai-nodi), [ADR-0035](../docs/adr/0035-prova-di-connessione-eseguita-da-un-nodo.md)); un lavoro e un risultato d'esempio di una prova di capacità (`capability-test-*.json`, [prosa](../docs/spec/configuration.md#prove-di-capacità-dai-nodi)) |
| [schemas/capability-tests/0.1/](schemas/capability-tests/0.1/result.schema.json), [fixtures/capability-tests/0.1/](fixtures/capability-tests/0.1/suite.json) | La suite 0.1 delle prove di capacità, con prompt, schemi, immagini e stime dei token, i casi di valutazione e i vettori della stima e del tetto, e `ProbeResult`, l'esito di una prova, di cui Admin API e distribuzione portano una copia ([prosa](../docs/spec/capability-tests.md), [ADR-0056](../docs/adr/0056-prove-di-capacita.md)) |
| [tools/capability_tests.py](tools/capability_tests.py) | Implementazione di riferimento delle prove di capacità: le richieste canoniche della suite, la valutazione delle osservazioni, la stima del costo e il tetto. Legge i documenti come JSON stretto (niente `NaN`); il crate `lgw-capability-tests` ripete gli stessi casi |
| [fixtures/snapshot/0.11/](fixtures/snapshot/0.11/example.json), [fixtures/snapshot/0.10/](fixtures/snapshot/0.10/example.json), [fixtures/snapshot/0.9/](fixtures/snapshot/0.9/example.json), [fixtures/events/0.1/](fixtures/events/0.1/) | Esempi validi degli schemi. L'esempio 0.11 è il 0.10 con `logprobs` su un deployment; l'esempio 0.10 è il 0.9 con `streaming_tools` su un deployment. L'esempio 0.10 serve a controllare che la minore precedente sia ancora valida ([ADR-0031](../docs/adr/0031-compatibilita-snapshot-ed-eta-massima.md)) e ai test del nodo, che la legge dalla copia su disco; l'esempio 0.9 controlla la stessa regola per la 0.10; [fixtures/snapshot/0.8/](fixtures/snapshot/0.8/example.json) controlla la stessa regola per la 0.9, e i test lo leggono per le regole dei campi che non ha. [fixtures/snapshot/0.6/](fixtures/snapshot/0.6/example.json) e [0.7](fixtures/snapshot/0.7/example.json) sono solo le sorgenti dei generatori: `snapshot_secrets.py` ne ricava l'esempio 0.7, `chat_token.py` dal 0.7 quello 0.8. L'esempio 0.9 è il 0.8 con i soli campi della 0.9, scritti a mano |
| [tools/check_security.py](tools/check_security.py) | Controlla che ogni test nominato nella tabella delle minacce di [security.md](../docs/security.md) esista ancora e che ogni azione della CI sia fissata a un commit |
| [schemas/lgw/0.1/](schemas/lgw/0.1/output.schema.json), [fixtures/lgw/0.1/](fixtures/lgw/0.1/) | Uscita di `lgw --json`, con esempi dei casi più comuni ([prosa](../docs/spec/lgw.md), [ADR-0044](../docs/adr/0044-comando-lgw.md)) |
| [tools/validate_documents.py](tools/validate_documents.py) | Valida snapshot ed eventi di consumo, compresi gli eventi attesi dei casi canonici, apre `secrets` degli esempi, rifà la verifica dei casi di prova dei token della chat e delle ricevute firmate, controlla che gli esempi di `lgw` usino solo codici della sua specifica, ripete i casi delle prove di capacità e confronta le copie delle definizioni condivise |
| [tools/chat_token.py](tools/chat_token.py) | Implementazione di riferimento del token della chat (JWT EdDSA): firma, verifica con i motivi di rifiuto, e genera l'esempio dello snapshot 0.8 e i casi di prova con chiavi derivate da stringhe pubbliche, che non sono segreti |
| [tools/snapshot_secrets.py](tools/snapshot_secrets.py) | Implementazione di riferimento di `secrets` (JWE per nodo, [ADR-0032](../docs/adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md)): genera l'esempio 0.7 con i token finti dei nodi d'esempio |
| [schemas/constraints/0.1/](schemas/constraints/0.1/vectors.schema.json), [fixtures/constraints/0.1/](fixtures/constraints/0.1/vectors.json) | Vettori di prova dell'header `x-gateway-constraints`, accettati con i vincoli normalizzati o rifiutati con il motivo, e `RequestConstraints`, la definizione di cui modello canonico, evento di consumo, anteprima e Admin API portano una copia ([prosa](../docs/spec/inference-api.md#vincoli-della-richiesta), fase 8.1) |
| [tools/constraints.py](tools/constraints.py) | Lettore di riferimento dell'header `x-gateway-constraints`: la grammatica completa di RFC 9651, poi le regole del gateway, più strette della RFC |
| [schemas/guardrails/0.1/](schemas/guardrails/0.1/vectors.schema.json), [fixtures/guardrails/0.1/](fixtures/guardrails/0.1/vectors.json) | Definizioni di riferimento dei guardrail, copiate in snapshot, evento, anteprima e Admin API, e i casi di prova su richieste, stream e chiamate MCP ([prosa](../docs/spec/guardrails.md)) |
| [tools/guardrails.py](tools/guardrails.py) | Valutatore di riferimento dei guardrail: che testo si legge, riconoscitori, strumenti, stream, chiamate MCP, etichette della ricevuta |
| [schemas/mcp/0.1/](schemas/mcp/0.1/vectors.schema.json), [fixtures/mcp/0.1/](fixtures/mcp/0.1/vectors.json) | Definizioni di riferimento dei server MCP e dei loro elementi, copiate nello snapshot, e i casi di prova: definizioni approvabili, indirizzi ammessi da un modello, header, risposte del nodo, richieste verso il server ([prosa](../docs/spec/mcp.md), [ADR-0064](../docs/adr/0064-gateway-mcp.md)) |
| [tools/mcp.py](tools/mcp.py) | Implementazione di riferimento del gateway MCP: quello che il nodo decide e risponde senza chiamare il server, quello che gli manda e che cosa della risposta arriva al client |
| [schemas/events/0.1/mcp-call.schema.json](schemas/events/0.1/mcp-call.schema.json) | JSON Schema dell'evento `lgw.mcp.called`, una chiamata a un server MCP ([prosa](../docs/spec/mcp.md#che-cosa-resta-scritto)) |
| [schemas/distribution/0.1/mcp-read-request.schema.json](schemas/distribution/0.1/mcp-read-request.schema.json) | Contenuto in chiaro della lettura di un catalogo MCP, cifrata per un nodo, con un lavoro e un risultato d'esempio (`mcp-read-*.json`) ([prosa](../docs/spec/configuration.md#lettura-dei-cataloghi-mcp-dai-nodi)) |
| [schemas/receipt/0.1/](schemas/receipt/0.1/receipt.schema.json), [fixtures/receipt/0.1/](fixtures/receipt/0.1/receipts.json) | Header e claims della ricevuta firmata, l'elenco delle chiavi pubbliche e la prova con cui un nodo registra la sua; i casi di prova della verifica, uno o più per ogni motivo di rifiuto ([prosa](../docs/spec/inference-api.md#ricevuta-firmata), [ADR-0061](../docs/adr/0061-ricevute-firmate.md), fase 9.1) |
| [tools/receipt.py](tools/receipt.py) | Implementazione di riferimento della ricevuta firmata: firma, verifica con i motivi di rifiuto, anche da riga di comando, e registrazione della chiave. Genera i casi di prova con chiavi derivate da stringhe pubbliche, che non sono segreti |
| [schemas/plan/0.1/](schemas/plan/0.1/plan.schema.json), [fixtures/plan/0.1/](fixtures/plan/0.1/) | Documento dell'anteprima (`x-gateway-dry-run`), con un esempio a deployment nascosti e uno a deployment mostrati ([prosa](../docs/spec/inference-api.md#anteprima), fase 8.1) |

## Schemi del modello canonico

| File | Valida |
| --- | --- |
| `canonical.schema.json` | Tutte le definizioni condivise (`$defs`) |
| `request.schema.json` | `CanonicalRequest` |
| `response.schema.json` | `CanonicalResponse` |
| `stream-event.schema.json` | Un singolo `StreamEvent` |
| `stream.schema.json` | Una sequenza di eventi |
| `error.schema.json` | `CanonicalError` |
| `embedding-request.schema.json` | `EmbeddingRequest` |
| `embedding-response.schema.json` | `EmbeddingResponse` |

La versione dello schema è nel percorso (`0.2`). Una nuova versione minore sposta la
cartella: una minore aggiunge soltanto, quindi i dati della precedente restano validi (i
casi della 0.1 lo sono nella 0.2)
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
`operationId`, parametri di percorso, chiavi YAML duplicate, presenza di `x-required-role`,
`x-secret` su ogni campo stringa chiamato `secret` o `token` e solo su quelli, e valida i file dei dialetti dei casi contro gli schemi
dell'API. In CI gira insieme a Redocly, che non fa questi controlli.

Linter standard (configurazione in [redocly.yaml](../redocly.yaml)):

```bash
npx @redocly/cli@2 lint spec/openapi/inference.yaml spec/openapi/admin.yaml spec/openapi/distribution.yaml
```

## Client TypeScript

Il client della console si genera dall'Admin API e dall'Inference API con
`npm run gen:api` in `console/`, che scrive `src/api/admin.d.ts` e `src/api/inference.d.ts`;
lo lanciano anche `npm run build` e `npm run typecheck`. I file generati non sono nel
repository.

```bash
cd console && npm run gen:api
```

`--default-non-nullable=false` è necessario: senza, i campi con un valore di default
diventano obbligatori anche nei corpi delle richieste. I tipi si usano con `openapi-fetch`.

Gli script girano in CI e sono i comandi di verifica di [AGENTS.md](../AGENTS.md); gli
stessi casi li ricontrollano i test di `lgw-canonical` e dei crate dei dialetti.
