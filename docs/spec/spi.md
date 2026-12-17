# Specifica: SPI di estensione

**Stato: trait v0.1 in bozza** in [`crates/spi`](../../crates/spi/src/lib.rs). Manca la
suite di conformità per ciascuna interfaccia.

Quattro interfacce permettono di estendere il nucleo senza modificarlo. Il meccanismo è
quello dei driver JDBC: il nucleo parla con l'interfaccia, il driver concreto si sceglie
in configurazione.

## `ProviderAdapter`

Traduce dal [modello canonico](canonical-model.md) a un provider (o a un proxy) e ritorno.

| Capacità richiesta | Descrizione |
| --- | --- |
| Descrizione | Dichiara le famiglie di provider e le capacità supportate per deployment |
| Completamento | Riceve una richiesta canonica, restituisce una risposta canonica |
| Streaming | Restituisce un flusso di eventi di stream canonici, con cancellazione se il client chiude |
| Embedding | Opzionale: `embed` riceve una `EmbeddingRequest` canonica e restituisce una `EmbeddingResponse` ([modello canonico](canonical-model.md#embedding)). Default: errore `unsupported_feature` |
| Errori | Restituisce sempre un errore canonico con flag di ritentabilità |
| Salute | Sonda leggera usata dall'health checker |

| Inoltro fedele | Opzionale ([ADR-0008](../adr/0008-client-cli-coding-e-responses.md)): `can_forward(deployment, dialetto)` dice se il deployment accetta il corpo del client senza traduzione; `forward` lo inoltra e restituisce il corpo del provider, intero o come flusso di byte. Default: non supportato |

Versione dell'SPI: 0.4.0 (la 0.2 aggiunge l'inoltro fedele, con default che non rompono gli
adattatori esistenti). La 0.3.0, con la 6.5e, aggiunge `embed`, anch'esso con un default, e passa alla
`RoutingStrategy` una richiesta di chat o di embedding (`RouteRequest`) invece della sola
richiesta canonica di chat: l'unico cambio non compatibile, accettabile finché i plugin
sono compilati nel binario. La 0.4.0, con la 7.2, aggiunge al `Deployment` la credenziale
del provider (`credential`, mai serializzata e mai stampata) e i suoi header statici
(`extra_headers`), presi dallo snapshot
([ADR-0032](../adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md)): ogni adattatore
la manda nella forma che il suo provider vuole, e un plugin compilato contro la 0.3 va
ricompilato.
Gli adattatori che la implementano: `bifrost` per OpenAI e `openai-compatible` per Ollama,
vLLM e LM Studio.

Implementate: `bifrost`, solo sulle rotte passthrough
([ADR-0018](../adr/0018-bifrost-rotte-passthrough.md)): Anthropic per completamento e inoltro
fedele di Messages, OpenAI per l'inoltro fedele di Responses; `openai-compatible` nativo per
Ollama, vLLM e LM Studio. Previste: completamento canonico verso OpenAI, `anthropic`
nativo, `litellm` (eventuale, condizioni nell'[ADR-0027](../adr/0027-litellm-secondo-adattatore.md)). Il nucleo passa all'adattatore un `Deployment` già risolto dallo
snapshot (famiglia, modello del provider, URL, timeout, capacità utili alla traduzione,
credenziale e header statici).

## `Filter`

Interceptor della pipeline, ordinati per priorità e configurabili per tenant.

| Fase | Quando | Può |
| --- | --- | --- |
| `on_request` | Prima del routing | Modificare la richiesta, rifiutarla, rispondere direttamente (cache) |
| `on_response` | Dopo una risposta non in streaming | Modificare o bloccare la risposta |
| `on_stream_chunk` | Per ogni evento di stream | Modificare, trattenere o interrompere lo stream |

Esempi: redazione PII, guardrail, template di prompt, cache esatta, cache semantica.

## `RoutingStrategy`

Dato un modello logico, la richiesta e lo stato di salute, restituisce una lista ordinata di
deployment candidati. Per gli embedding il nucleo filtra i candidati prima della strategia:
solo i deployment con la capacità `embeddings` e lo stesso modello del provider del primo
([regola 2](canonical-model.md#embedding)), così nessuna strategia può cambiare lo spazio
vettoriale.

Strategie del primo rilascio: priorità con fallback (implementata nella fase 5: priorità
crescente, poi peso decrescente; i bersagli non sani vanno in fondo invece di sparire),
pesata. Dopo: costo, latenza
misurata, A/B test, qualità misurata.

## `EventSink`

Riceve eventi CloudEvents (consumo, audit) dal bus e li consegna a un sistema esterno.
Requisiti: consegna almeno una volta, idempotenza tramite id dell'evento, backpressure.

Esempi: ledger colonnare, SIEM, fatturazione, data lake. Il nodo della fase 5 ha un sink
`stdout` (una riga JSON per evento).

## Caricamento dei plugin

Nel primo rilascio i plugin sono crate Rust compilati nel binario, scelti con le feature di
Cargo e attivati dallo snapshot; WebAssembly è la strada dichiarata per i plugin di terze
parti ([ADR-0016](../adr/0016-plugin-compilati-nel-binario.md)).

## Suite di conformità

Per ogni interfaccia, un insieme di casi eseguibili contro qualunque implementazione.
Per `ProviderAdapter` include: risposta semplice, streaming lungo, tool call in streaming,
thinking, errori ritentabili e non, cancellazione a metà stream, conteggio usage.
