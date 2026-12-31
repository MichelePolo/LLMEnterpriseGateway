# Specifica: SPI di estensione

**Stato: SPI 0.7.0** in [`crates/spi`](../../crates/spi/src/lib.rs).

- `ProviderAdapter`: due implementazioni, `bifrost` e `openai-compatible`.
- `RoutingStrategy`: solo `priority`.
- `EventSink`: `spool` e `stdout`.
- `Filter`: un'implementazione, i [guardrail](guardrails.md) in
  [`crates/guardrails`](../../crates/guardrails/src/lib.rs); il nucleo la chiama sulle
  richieste, sulle risposte intere e su ogni evento di uno stream.

Manca la suite di conformità per ciascuna interfaccia.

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
| Salute | Sonda leggera per l'health checker; oggi nessuno la chiama, perché il router non usa lo stato di salute ([ADR-0028](../adr/0028-salute-dei-provider-dal-ledger.md)) |
| Avvisi prima della chiamata | Opzionale (dalla 0.5.0, [ADR-0054](../adr/0054-vincoli-della-richiesta-e-ricevuta.md)): `request_warnings(deployment, richiesta)` calcola la traduzione verso il deployment senza chiamarlo e restituisce gli avvisi che la richiesta riceverebbe; vuoto se la traduzione è senza perdite. Serve alle modalità `strict` e `native` e all'anteprima. Default: `None`, «non lo so», e la modalità `strict` toglie il deployment dal piano. Una traduzione che fallisce vale `None`: la chiamata fallirebbe comunque |
| Inoltro fedele | Opzionale ([ADR-0008](../adr/0008-client-cli-coding-e-responses.md)): `can_forward(deployment, dialetto)` dice se il deployment accetta il corpo del client senza traduzione; `forward` lo inoltra e restituisce il corpo del provider, intero o come flusso di byte. Default: non supportato |
| Campi inoltrati | Opzionale (dalla 0.6.0, [ADR-0058](../adr/0058-elenco-dei-campi-inoltrati-su-chat-completions.md)): `extra_fields(deployment, richiesta)` dice quali [campi inoltrati](inference-api.md#campi-inoltrati) presenti in `ext.chat_completions` porterà il corpo verso quel deployment. Li porta solo un corpo Chat Completions, solo con la capacità che la riga dell'elenco chiede; gli altri diventano avvisi `parameter_dropped`, calcolati dal nucleo. L'adattatore che li porta copia nella risposta (`Choice.ext`, eventi `extension`) solo i campi che l'elenco dichiara. Default: nessuno |

Versione dell'SPI: 0.7.0 (la 0.2 aggiunge l'inoltro fedele, con default che non rompono gli
adattatori esistenti). La 0.3.0, con la 6.5e, aggiunge `embed`, anch'esso con un default, e passa alla
`RoutingStrategy` una richiesta di chat o di embedding (`RouteRequest`) invece della sola
richiesta canonica di chat: l'unico cambio non compatibile, accettabile finché i plugin
sono compilati nel binario. La 0.4.0, con la 7.2, aggiunge al `Deployment` la credenziale
del provider (`credential`, mai serializzata e mai stampata) e i suoi header statici
(`extra_headers`), presi dallo snapshot
([ADR-0032](../adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md)): ogni adattatore
la manda nella forma che il suo provider vuole, e un plugin compilato contro la 0.3 va
ricompilato. La 0.5.0, con la 8.1, aggiunge `request_warnings`, con un default che non
rompe gli adattatori esistenti: un adattatore che non lo implementa resta escluso solo dalle
richieste in modalità `strict` o `native`. Lo implementano `bifrost` e `openai-compatible`,
per tutte le loro famiglie. La 0.6.0, con la 8.5, aggiunge `extra_fields`, anche questo con
un default che non rompe niente: un adattatore che non lo implementa non riceve i campi
inoltrati, e la richiesta riceve gli avvisi. Aggiunge anche la capacità `logprobs` ai
`DeploymentHints`, presa dallo snapshot 0.11. Lo implementano `openai-compatible` (i server
in casa) e `bifrost` (OpenAI sulla rotta Chat Completions). La 0.7.0, con la 9.2, cambia solo
[`Filter`](#filter), che nessuno implementava: gli adattatori restano come sono.
Implementano `embed`: `bifrost` per OpenAI e `openai-compatible` per Ollama, vLLM e LM
Studio.

Implementate:

- `bifrost` per Anthropic: completamento e inoltro fedele di Messages, sulla rotta
  passthrough ([ADR-0018](../adr/0018-bifrost-rotte-passthrough.md));
- `bifrost` per OpenAI: completamento su Chat Completions o Responses, inoltro fedele di
  Responses ed embedding, sulle rotte passthrough;
- `bifrost` per xAI e Google: completamento sulla rotta unificata di Bifrost
  ([regole](bifrost.md#regole-per-ladattatore-bifrost));
- `openai-compatible` nativo per Ollama, vLLM e LM Studio, embedding compresi.

Previste: `anthropic` nativo, `litellm` (eventuale, condizioni
nell'[ADR-0027](../adr/0027-litellm-secondo-adattatore.md)). Il nucleo passa all'adattatore
un `Deployment` già risolto dallo snapshot (famiglia, modello del provider, URL, timeout, capacità utili alla traduzione,
credenziale e header statici).

## `Filter`

Interceptor della pipeline, configurabili per tenant. I [guardrail](guardrails.md) della fase
9.2 sono i primi, e con loro l'interfaccia è cambiata
([ADR-0063](../adr/0063-guardrail-sul-contenuto.md)): la 0.7.0 è incompatibile con la 0.6, che
nessuno implementava. Il nucleo chiama `on_request`; la risposta è il passo dopo della 9.2.

| Fase | Quando | Può |
| --- | --- | --- |
| `on_request` | Prima del routing. Riceve la richiesta canonica, di chat o di embedding, e il corpo come è arrivato | Proseguire, tenere la richiesta in casa, rifiutarla, rispondere direttamente (cache) |
| `on_response` | Dopo una risposta non in streaming | Proseguire o bloccare la risposta |
| `open_stream`, poi `StreamInterceptor::on_event` | All'apertura dello stream, poi per ogni evento | Proseguire o interrompere lo stream |

Ogni decisione porta con sé le regole scattate, per ricevuta ed evento di consumo. Un filtro
non modifica né trattiene niente: nell'inoltro fedele parte il corpo del client, quindi una
modifica varrebbe solo per le richieste tradotte.

Esempi: guardrail, cache esatta, cache semantica.

## `RoutingStrategy`

Dato un modello logico, la richiesta e lo stato di salute (oggi sempre «sano»), restituisce
una lista ordinata di deployment candidati. Per gli embedding il nucleo filtra i candidati prima della strategia:
solo i deployment con la capacità `embeddings` e lo stesso modello del provider del primo
([regola 2](canonical-model.md#embedding)), così nessuna strategia può cambiare lo spazio
vettoriale.

Strategie del primo rilascio: solo priorità con fallback (implementata nella fase 5:
priorità crescente, poi peso decrescente; i bersagli non sani vanno in fondo invece di
sparire). Il peso ordina i bersagli che hanno la stessa priorità. Dopo: pesata, costo,
latenza misurata, A/B test, qualità misurata.

## `EventSink`

Riceve gli eventi CloudEvents del metering del nodo e li consegna a un sistema esterno.
Requisiti: consegna almeno una volta, idempotenza tramite id dell'evento, backpressure.

Esempi: ledger colonnare, SIEM, fatturazione, data lake. Il nodo ne ha due: `spool`, il
buffer su disco da cui consumi e payload partono a lotti verso il piano di controllo
([ADR-0013](../adr/0013-eventi-senza-broker.md)), e `stdout` (una riga JSON per evento),
usato solo senza piano di controllo. L'audit non passa da qui: lo scrive il piano di
controllo nel database.

## Caricamento dei plugin

Nel primo rilascio i plugin sono crate Rust compilati nel binario, sempre presenti e
attivati dallo snapshot; WebAssembly è la strada dichiarata per i plugin di terze
parti ([ADR-0016](../adr/0016-plugin-compilati-nel-binario.md)).

## Suite di conformità

Per ogni interfaccia, un insieme di casi eseguibili contro qualunque implementazione.
Per `ProviderAdapter` include: risposta semplice, streaming lungo, tool call in streaming,
thinking, errori ritentabili e non, cancellazione a metà stream, conteggio usage.
