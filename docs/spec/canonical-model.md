# Specifica: modello canonico (v0.2)

**Stato: v0.2 (`0.2.3`) in uso** (la 0.2 aggiunge gli [embedding](#embedding), la 0.2.1 i
vincoli della richiesta e i campi sconosciuti, la 0.2.2 quello che torna per i
[campi inoltrati](#extensions), dalla fase 8.5; la 0.2.3, con la fase 9.2, il codice
d'errore dei [guardrail](guardrails.md)). Con
[JSON Schema](../../spec/schemas/canonical/0.2/) e
[casi di andata e ritorno](../../spec/fixtures/canonical/0.2/README.md). Questo documento
definisce entità, campi e regole del formato interno del gateway. Le tabelle campo per
campo verso i dialetti esterni sono in [canonical-mappings.md](canonical-mappings.md). I
tipi Rust stanno nel crate `lgw-canonical`, scritti a mano: i test li confrontano con lo
schema su ogni caso.

Il modello canonico è il contratto da cui dipendono Inference API, adattatori, metering e
suite di conformità, ed è ciò che rende Bifrost sostituibile
([ADR-0001](../adr/0001-piano-dati-ibrido-bifrost.md)).

Analogia: è il formato interno delle righe nei blocchi Oracle. I client parlano SQL*Net o
JDBC, i datafile stanno su ASM o su filesystem, ma dentro il motore esiste un solo formato.
Con N dialetti di ingresso e M provider servono N + M traduttori invece di N × M.

## Requisiti

1. **Nostro e versionato.** Nessun tipo di Bifrost, OpenAI o Anthropic compare nel modello.
2. **Superset senza perdite** di Chat Completions, Anthropic Messages e Responses senza
   stato ([ADR-0003](../adr/0003-api-esterne-chat-e-messages.md),
   [ADR-0008](../adr/0008-client-cli-coding-e-responses.md)), e dalla 0.2 degli embedding di
   OpenAI: richiesta tradotta in canonico e ritradotta nello stesso dialetto = richiesta
   equivalente (round-trip).
3. **Streaming di prima classe.** Gli eventi di stream fanno parte del modello.
4. **Estendibile senza rotture.** Campi sconosciuti viaggiano in un'area di estensione.
5. **Usage dettagliato e normalizzato** per un metering indipendente dal provider.
6. **Neutrale rispetto al trasporto:** HTTP, test di conformità, replay da log.
7. **Contenuti opachi:** ragionamento cifrato e firme tornano intatti al provider d'origine.
8. **Inoltro fedele:** quando dialetto e provider coincidono, il corpo originale resta
   disponibile per essere inoltrato senza ricostruzione ([clients.md](../clients.md)).

## Scelte di fondo

Tutte confermate con Michele tra l'11 e il 12 dicembre 2026.

| Scelta | Decisione | Motivo |
| --- | --- | --- |
| Forma della conversazione | Lista di **messaggi**, ciascuno con una lista di **blocchi** tipizzati | È la forma più granulare (Anthropic); gli elementi di Responses diventano blocchi senza perdita |
| Istruzioni di sistema | Campo separato `system`, lista di blocchi | Messages le tiene separate; Chat e Responses le mettono tra i messaggi con ruolo `system`/`developer`, e si estraggono |
| Ruoli | `user`, `assistant`, `tool` | `tool` contiene solo risultati di strumenti; si fonde in `user` verso Anthropic e si espande in un messaggio per risultato verso Chat |
| Argomenti degli strumenti | Conservati come **testo grezzo** più valore JSON letto quando valido | Responses e Chat li trasmettono come stringa; riserializzare cambierebbe i byte e romperebbe le cache dei prompt |
| Più risposte (`n > 1`) | Supportato **solo in modo nativo**, sui deployment che dichiarano la capacità `supports_n` e sui modelli logici dove l'admin lo abilita; mai simulato con più chiamate. Altrove errore `unsupported_feature` | Lo offrono solo alcuni backend (OpenAI, vLLM); simularlo moltiplicherebbe chiamate, costi e complessità degli stream. Vedi [Più risposte](#più-risposte-n--1) |
| Parametri non supportati da un deployment | Parametri di campionamento (temperatura, top-p, seed...) **scartati con avviso**; funzioni che cambiano il significato (strumenti, output strutturato, immagini) **errore** | Un'approssimazione silenziosa su una funzione è peggio di un errore chiaro |
| Versione | Versione semantica dello schema (`0.2.0`) scritta **solo dove il dato esce dalla memoria**: vedi [Versionamento](#versionamento) | In memoria il binario conosce già il proprio formato; servono versioni solo sulle copie che sopravvivono alla richiesta |
| Strumenti a testo libero verso provider che non li supportano | Evitati a monte con la capacità `supports_freeform_tools`; altrimenti "traduci" (default) o "rifiuta" per modello logico: vedi [Strumenti a testo libero](#strumenti-a-testo-libero-verso-provider-che-non-li-supportano) | I casi buoni restano nativi, un fallback non rompe la sessione |
| Fallback degli embedding (2026-12-16) | Solo tra deployment con **lo stesso modello del provider** del primo bersaglio di embedding nella rotta; gli altri non si usano: vedi [Embedding](#embedding) | Vettori di modelli diversi stanno in spazi diversi: un cambio silenzioso rovinerebbe il database vettoriale del client |
| Payload degli embedding (2026-12-16) | Con la registrazione attiva si salvano i testi in ingresso e, della risposta, quanti vettori e di quante dimensioni; mai i vettori | Sono grandi e, poiché da un vettore si ricostruisce in parte il testo, sensibili quanto l'ingresso |

## Entità

### `CanonicalRequest`

| Campo | Tipo | Obbligatorio | Note |
| --- | --- | --- | --- |
| `id` | stringa | sì | Id della richiesta generato dal gateway, uguale a `x-gateway-request-id` |
| `model` | stringa | sì | Modello logico richiesto dal client |
| `system` | lista di `ContentBlock` | no | Solo blocchi `text`, con eventuale marcatore di cache |
| `messages` | lista di `Message` | sì | Almeno uno |
| `tools` | lista di `ToolDefinition` | no | |
| `tool_choice` | `ToolChoice` | no | `auto` se assente |
| `parallel_tool_calls` | booleano | no | |
| `generation` | `GenerationParams` | no | |
| `reasoning` | `ReasoningParams` | no | |
| `output_format` | `OutputFormat` | no | Testo, JSON libero o JSON con schema |
| `stream` | booleano | sì | |
| `cache` | `CacheParams` | no | Chiave di cache e durata, quando il dialetto le esprime a livello di richiesta |
| `client` | `ClientContext` | sì | Vedi sotto |
| `ext` | `Extensions` | no | Area di estensione |

### `ClientContext`

Informazioni sul chiamante che non sono contenuto, usate da policy, metering, audit e
inoltro fedele.

| Campo | Tipo | Note |
| --- | --- | --- |
| `dialect` | enum `chat_completions`, `messages`, `responses`, `embeddings` (dalla 0.2) | Dialetto di ingresso: decide il formato di risposta e di errore |
| `api_key_id` | stringa | Chiave risolta dal PEP; mai la chiave in chiaro |
| `tenant` | org, progetto | Dallo snapshot |
| `user_agent` | stringa | Per riconoscere le CLI nei cruscotti |
| `session_hint` | stringa | Da header come `x-claude-code-session-id` o `session_id` di Codex; solo correlazione |
| `forwardable_headers` | mappa | Header da inoltrare al provider in modalità fedele (`anthropic-beta`, `anthropic-version`) |
| `raw_body` | riferimento | Corpo originale, tenuto in memoria solo per la durata della richiesta, per l'inoltro fedele |
| `metadata` | mappa stringa → stringa | `metadata` / `client_metadata` del client; mai usati per decisioni di sicurezza |
| `constraints` | `RequestConstraints`, facoltativo (dalla 0.2.1) | Vincoli dichiarati dall'applicazione nell'header `x-gateway-constraints`, già letti e normalizzati: `local`, `families`, `fallback`, `mode`. Assente vuol dire nessun vincolo. Possono solo togliere destinazioni dal piano ([regole](inference-api.md#vincoli-della-richiesta), [ADR-0054](../adr/0054-vincoli-della-richiesta-e-ricevuta.md)) |
| `unknown_fields` | lista di stringhe, facoltativa (dalla 0.2.1) | Campi di primo livello del corpo che il gateway non conosce: al più 16 nomi in ordine alfabetico, poi `*` per i nomi che non sono identificatori semplici e per quelli oltre il sedicesimo. Assente se non ce ne sono. Verso le destinazioni che non ricevono il corpo originale diventano avvisi `parameter_dropped` ([regole](inference-api.md#campi-sconosciuti)) |

### `Message`

| Campo | Tipo | Note |
| --- | --- | --- |
| `role` | enum `user`, `assistant`, `tool` | |
| `content` | lista di `ContentBlock` | Almeno un blocco |
| `phase` | stringa opzionale | Fase dichiarata dal provider (es. commento, risposta finale); conservata e restituita |

### `ContentBlock`

Variante tipizzata da un campo `type`. Ogni blocco può portare `cache` (marcatore di cache
del prompt con durata) ed `ext`.

| `type` | Campi | Ruoli ammessi | Note |
| --- | --- | --- | --- |
| `text` | `text`, `citations` opzionali | tutti | |
| `image` | `source`: url, base64 con media type, o riferimento a file | `user`, `tool` | |
| `document` | `source`, `title` opzionale | `user`, `tool` | PDF e testo |
| `tool_use` | `call_id`, `name`, `namespace` opzionale, `input`: `ToolInput` | `assistant` | Chiamata a uno strumento definito dal client |
| `tool_result` | `call_id`, `content`: lista di blocchi `text`/`image`/`document`, `is_error` | `tool` | |
| `reasoning` | `text` opzionale, `summary`: lista di testi, `opaque`: `OpaqueReasoning` opzionale | `assistant` | Unifica `thinking` di Anthropic e `reasoning` di Responses |
| `redacted_reasoning` | `opaque`: `OpaqueReasoning` | `assistant` | `redacted_thinking` di Anthropic |
| `hosted_tool_call` | `call_id`, `tool`, `payload` grezzo | `assistant` | Strumenti eseguiti dal provider (ricerca web, esecuzione di codice); passano solo verso la stessa famiglia di provider |
| `hosted_tool_result` | `call_id`, `tool`, `payload` grezzo | `assistant`, `user` | Come sopra |
| `refusal` | `text` | `assistant` | Rifiuto esplicito del modello (Chat e Responses) |

### `ToolInput`

| Campo | Tipo | Note |
| --- | --- | --- |
| `kind` | enum `json`, `text` | `json` per funzioni, `text` per strumenti a testo libero |
| `raw` | stringa | Byte esatti ricevuti; è ciò che si restituisce al provider d'origine |
| `value` | JSON opzionale | Valore letto da `raw` quando `kind = json` ed è valido; usato da filtri e policy |

### `OpaqueReasoning`

Contenuto che solo il provider d'origine sa interpretare.

| Campo | Tipo | Note |
| --- | --- | --- |
| `origin` | famiglia di provider e deployment | Chi l'ha prodotto |
| `signature` | stringa opzionale | `signature` dei blocchi `thinking` di Anthropic |
| `encrypted` | stringa opzionale | `encrypted_content` di Responses, `data` di `redacted_thinking` |
| `item_id` | stringa opzionale | Id dell'elemento lato provider |

**Regola:** un blocco con `opaque` si inoltra solo a un deployment della stessa famiglia e
dello stesso modello di `origin`. Altrimenti si scarta la parte opaca e si conserva solo il
testo o il riassunto, se presente. È lo stesso comportamento che Codex si aspetta quando
cambia modello.

### `ToolDefinition`

| Campo | Tipo | Note |
| --- | --- | --- |
| `kind` | enum `function`, `freeform`, `hosted` | |
| `name` | stringa | |
| `namespace` | stringa opzionale | Raggruppamento (es. un server MCP); verso dialetti senza namespace si appiattisce in `namespace__name` |
| `description` | stringa | |
| `parameters` | JSON Schema | Solo `function` |
| `strict` | booleano | Solo `function` |
| `format` | `{syntax, definition}` | Solo `freeform`: grammatica (es. Lark) o testo libero |
| `hosted` | `{tool, config}` | Solo `hosted`: nome dello strumento del provider e configurazione grezza |
| `defer_loading` | booleano | Caricamento differito degli strumenti (Claude Code e Codex) |
| `cache` | marcatore | Marcatore di cache sull'ultimo strumento (Anthropic) |

#### Strumenti a testo libero verso provider che non li supportano

Codex invia strumenti `freeform` (come `apply_patch`) solo a modelli che riconosce come
OpenAI o che un catalogo dichiara capaci; con un modello sconosciuto modifica i file via
shell. Il caso reale è quindi un modello logico con nome da GPT instradato, anche per
fallback, verso un deployment senza supporto.

1. **Capacità `supports_freeform_tools`** per deployment nel catalogo (sì per OpenAI, no per
   gli altri come valore iniziale, modificabile dall'admin).
2. **Routing:** una richiesta che contiene strumenti `freeform` preferisce i deployment con
   la capacità, fallback compreso.
3. **Se nessun deployment capace è disponibile**, decide l'impostazione del modello logico
   `freeform_fallback`:
   - `translate` (default): lo strumento diventa una funzione con un solo parametro stringa
     `input`, la grammatica va nella descrizione, la chiamata di ritorno torna `freeform`.
     La risposta porta un avviso (`warnings`, che il client legge nella
     [ricevuta](inference-api.md#ricevuta)) e si incrementa una metrica. In modalità
     `strict` la traduzione conta come avviso: la destinazione esce dal piano.
   - `reject`: errore `unsupported_feature`.
4. **Più avanti:** un catalogo modelli compatibile con Codex, pubblicato dal gateway, dirà a
   Codex per ogni modello logico se offrire `apply_patch` o usare la shell, evitando il
   problema alla radice.

### `ToolChoice`

`auto`, `none`, `required` (almeno uno strumento), oppure `{tool: name}`.

### `GenerationParams`

| Campo | Note |
| --- | --- |
| `max_output_tokens` | Obbligatorio verso Anthropic: se il client non lo indica, si usa il default del deployment dal catalogo |
| `temperature`, `top_p`, `top_k` | |
| `stop` | Lista di sequenze |
| `seed` | |
| `n` | Numero di risposte alternative, default 1. Valori maggiori solo alle condizioni di [Più risposte](#più-risposte-n--1) |
| `presence_penalty`, `frequency_penalty` | Solo dialetti OpenAI |
| `verbosity` | Responses (`text.verbosity`) |
| `service_tier` | Livello di servizio richiesto; soggetto a policy |

### `ReasoningParams`

| Campo | Note |
| --- | --- |
| `mode` | `off`, `budget` (con `budget_tokens`), `adaptive`, `effort` |
| `effort` | `minimal`, `low`, `medium`, `high`, `max` (scala unificata, mappata per dialetto) |
| `budget_tokens` | Per `mode = budget` |
| `summary` | Livello di riassunto richiesto (`auto`, `concise`, `detailed`) |
| `include_opaque` | Il client vuole ricevere il ragionamento cifrato (Codex lo chiede sempre) |

### `OutputFormat`

`text` (default), `json_object`, oppure `json_schema` con `name`, `schema` e `strict`.

### `CanonicalResponse`

| Campo | Note |
| --- | --- |
| `id` | Id generato dal gateway |
| `provider_response_id` | Id restituito dal provider, per audit |
| `model` | Modello logico richiesto |
| `deployment` | Deployment effettivo; esposto al client solo se la policy lo consente |
| `choices` | Lista di `Choice`; esattamente una quando `n = 1` |
| `usage` | `Usage` complessivo di tutte le scelte |
| `warnings` | Parametri scartati o funzioni approssimate. Al client arrivano nella [ricevuta](inference-api.md#ricevuta) (`x-gateway-receipt`) e nell'evento di consumo |

### `Choice`

| Campo | Note |
| --- | --- |
| `index` | Da 0 a `n - 1` |
| `output` | Un `Message` con ruolo `assistant` |
| `stop_reason` | `StopReason` di questa scelta |
| `ext` | `Extensions` della scelta, dalla 0.2.2: quello che il provider restituisce per un campo inoltrato ([sotto](#extensions)) |

### `StopReason`

| Valore | Significato |
| --- | --- |
| `end_turn` | Fine naturale |
| `max_tokens` | Raggiunto `max_output_tokens` |
| `stop_sequence` | Raggiunta una sequenza di stop |
| `tool_use` | Il modello attende il risultato di uno strumento |
| `pause` | Il provider ha sospeso un turno lungo (`pause_turn` di Anthropic) |
| `refusal` | Rifiuto del modello |
| `content_filter` | Bloccato da un filtro del provider o del gateway |
| `context_exceeded` | Superata la finestra di contesto |

### `Usage`

Normalizzato: i campi di input non si sovrappongono e la loro somma dà l'input totale.

| Campo | Note |
| --- | --- |
| `input_tokens` | Input **non** letto né scritto in cache |
| `cache_read_tokens` | Input letto dalla cache |
| `cache_write_tokens` | Input scritto in cache, con durata se nota |
| `output_tokens` | Output totale, ragionamento compreso |
| `reasoning_tokens` | Parte dell'output dedicata al ragionamento, se nota |
| `units` | Unità non testuali (immagini, secondi audio, ricerche web) |
| `source` | `provider` (riportato) o `estimated` (calcolato dal gateway) |

Attenzione: Anthropic esclude i token in cache da `input_tokens`, OpenAI li include in
`prompt_tokens` / `input_tokens`. La normalizzazione avviene nell'adattatore; i dettagli
sono in [canonical-mappings.md](canonical-mappings.md#usage).

### `StreamEvent`

Lo stream canonico è una sequenza di eventi con un ordine garantito. Ogni blocco ha un
indice; i delta di un blocco arrivano tra il suo inizio e la sua fine. Tutti gli eventi di
blocco portano anche `choice` (default 0): con `n > 1` gli eventi di scelte diverse possono
alternarsi, ma dentro ogni scelta valgono le stesse regole d'ordine.

| Evento | Campi | Note |
| --- | --- | --- |
| `response_start` | `id`, `model`, `deployment` | Sempre primo |
| `block_start` | `index`, blocco senza contenuto (tipo, `call_id`, `name`...) | |
| `text_delta` | `index`, `text` | |
| `tool_input_delta` | `index`, `raw` parziale | Per funzioni (JSON parziale) e strumenti a testo libero |
| `reasoning_delta` | `index`, `text` | Testo del ragionamento |
| `reasoning_summary_delta` | `index`, `summary_index`, `text` | |
| `opaque_delta` | `index`, `signature` o `encrypted` | Arriva prima della fine del blocco |
| `block_end` | `index`, **blocco completo** | Obbligatorio: serve a Codex (`output_item.done`) e ai filtri |
| `usage` | `Usage` parziale o finale | |
| `keepalive` | | Si traduce nei `ping` di Anthropic; non va mai filtrato |
| `extension` | `choice`, `ext` | Dalla 0.2.2: valori di `Extensions` di una scelta. Arriva subito prima dei delta dello stesso pezzo del provider, dopo un eventuale `block_start`; il dialetto li rimette nel pezzo che rende per quella scelta ([sotto](#extensions)) |
| `choice_end` | `choice`, `stop_reason` | Fine di una scelta |
| `response_end` | `usage` finale | Sempre ultimo in caso di successo, dopo tutti i `choice_end` |
| `error` | `CanonicalError` | Ultimo in caso di errore durante lo stream |

Invarianti verificate dalla suite di conformità:

- `response_start` è il primo evento, `response_end` o `error` l'ultimo, una volta sola.
- Ogni `block_start` ha il suo `block_end`; dentro ogni scelta gli indici crescono senza buchi.
- Ogni scelta da 0 a `n - 1` ha esattamente un `choice_end`.
- `block_end` contiene il blocco ricostruito per intero, uguale alla concatenazione dei delta.
- Nessun evento viene trattenuto oltre il tempo di elaborazione dei filtri: niente buffering.

### `CanonicalError`

| Campo | Note |
| --- | --- |
| `category` | `authentication`, `permission`, `not_found`, `invalid_request`, `unsupported_feature`, `rate_limited`, `quota_exceeded`, `context_exceeded`, `provider_error`, `provider_overloaded`, `timeout`, `content_filter`, `internal` |
| `retryable` | Il router può passare al deployment successivo (solo prima del primo evento inviato al client) |
| `retry_after` | Secondi, se noti |
| `message` | Messaggio per il client |
| `code` | Facoltativo (dalla 0.2.1): il codice `error.code` del gateway quando non è quello della categoria. Oggi `constraints_invalid` e `constraints_unsatisfiable`, entrambi in `invalid_request`, e, dalla 0.2.3 (fase 9.2), `guardrail_blocked` in `content_filter` ([mappature](canonical-mappings.md#errori)) |
| `provider` | Codice, stato HTTP e corpo originale del provider, per l'inoltro fedele e l'audit. Se il provider non è stato raggiunto il codice lo mette il gateway: `connect_error` (connessione fallita), `egress_denied` (destinazione rifiutata dalle regole di uscita, [ADR-0038](../adr/0038-controlli-di-rete-a-ogni-connessione.md)), `proxy_unreachable` e `proxy_refused` (il proxy d'uscita non risponde o rifiuta, [ADR-0067](../adr/0067-proxy-aziendale-in-uscita.md)), `provider_not_configured` (il nodo non legge la credenziale). `egress_denied` e i due del proxy contano come `connect_error` per `fallback_on` |

### Più risposte (`n > 1`)

Il parametro esiste solo in Chat Completions; Messages e Responses non lo prevedono.

| Livello | Cosa si configura | Dove |
| --- | --- | --- |
| Deployment | Capacità `supports_n`, con valore iniziale per famiglia di provider (sì per OpenAI e vLLM, no per Anthropic, da verificare per gli altri) modificabile dall'admin | Catalogo, area "Modelli e rotte" della dashboard |
| Modello logico | Interruttore "consenti più risposte" e limite massimo `max_n` | Rotta del modello logico |
| Organizzazione, progetto, chiave | Eventuale limite più basso, con la stessa ereditarietà a tetto delle quote | Policy |

Comportamento:

1. Con `n = 1` nulla cambia.
2. Con `n > 1`, se il modello logico non lo consente o `n` supera `max_n`: errore
   `unsupported_feature` con il motivo.
3. Altrimenti il router considera **solo** i deployment della rotta con la capacità
   `supports_n`; il fallback resta dentro questo sottoinsieme. Se nessuno è
   disponibile: errore, mai ripiego su un deployment che ignorerebbe `n`.
4. Il parametro arriva al provider così com'è: niente simulazione con chiamate parallele.
5. **Quote e budget:** la verifica preventiva stima l'output come `max_output_tokens × n`;
   il consumo effettivo è l'usage riportato dal provider, che somma i token di output di
   tutte le scelte (l'input si paga una volta).
6. **Logging dei payload:** se abilitato, registra tutte le scelte.

### Embedding

Dalla 0.2. Richiesta e risposta proprie, perché non c'è una conversazione: un vettore per
ogni ingresso. Un solo dialetto le esprime (OpenAI, `POST /v1/embeddings`) e lo parlano
tutti i provider previsti: OpenAI tramite Bifrost, Ollama e vLLM. Le mappature sono in
[canonical-mappings.md](canonical-mappings.md#embedding).

#### `EmbeddingRequest`

| Campo | Tipo | Obbligatorio | Note |
| --- | --- | --- | --- |
| `id` | stringa | sì | Come in `CanonicalRequest` |
| `model` | stringa | sì | Modello logico richiesto |
| `inputs` | lista di `EmbeddingInput` | sì | Almeno uno; un vettore per elemento, nello stesso ordine |
| `dimensions` | intero | no | Lunghezza dei vettori chiesta dal client |
| `encoding` | `float` o `base64` | no | Come il client vuole ricevere i vettori; assente vale `float` |
| `client` | `ClientContext` | sì | Con `dialect: embeddings` |
| `ext` | `Extensions` | no | |

`EmbeddingInput` è un testo (`text`) o una lista di token già calcolati dal client
(`tokens`). I token hanno senso solo con il tokenizer del modello di destinazione: il
gateway li passa come sono e non li converte, e un server che non li accetta risponde con il
suo errore (Ollama li rifiuta).

#### `EmbeddingResponse`

| Campo | Note |
| --- | --- |
| `id` | Id generato dal gateway |
| `model` | Modello logico richiesto |
| `deployment` | Deployment effettivo; esposto al client solo se la policy lo consente |
| `embeddings` | Lista di `{index, vector}`; `vector` è una lista di numeri float32 |
| `usage` | `Usage` con i soli token di ingresso: `output_tokens` vale 0 |
| `warnings` | Come in `CanonicalResponse` |

Regole:

1. **Bersagli.** Il router considera solo i bersagli della rotta il cui deployment ha la
   capacità `embeddings`; se non ce n'è nessuno, errore `unsupported_feature` sul campo
   `model`. Allo stesso modo Chat Completions, Messages e Responses saltano i deployment con
   `chat: no`.
2. **Un solo spazio vettoriale.** Il modello di riferimento è il modello del provider del
   primo bersaglio di embedding nell'ordine della rotta (priorità, poi peso): lo fissa la
   configurazione, non lo stato di salute. Il router usa, come primo tentativo e come
   fallback, solo i bersagli con quello stesso modello del provider; gli altri non servono
   mai una richiesta di embedding. Il gateway confronta i nomi: lo stesso modello con nomi
   diversi su due server (per esempio `nomic-embed-text` su Ollama e
   `nomic-ai/nomic-embed-text-v1.5` su vLLM) conta come due modelli. Scelta di Michele del
   2026-12-16. Analogia: si può leggere da una replica dello stesso indice, non da un indice
   costruito con un'altra funzione.
3. **Dimensioni.** `dimensions` arriva al provider così com'è. Se un vettore restituito ha
   un'altra lunghezza, la risposta diventa un errore `unsupported_feature` non ritentabile:
   lo stesso modello altrove farebbe lo stesso.
4. **Vettori.** Dentro il gateway sono numeri float32. L'adattatore chiede base64 al
   provider (circa un terzo dei byte, senza perdite) e accetta anche i numeri; il dialetto
   li scrive come li ha chiesti il client, e il base64 è float32 little-endian come quello
   di OpenAI.
5. **Né streaming né lotti rifatti.** Il gateway non divide e non unisce le richieste: un
   lotto troppo grande per il provider torna con l'errore del provider.
6. **Usage e costo.** I token di ingresso vengono dal provider; se mancano si stimano (circa
   quattro caratteri per token, `source: estimated`). Il costo usa il prezzo di ingresso del
   listino, e la verifica preventiva di quote e budget stima solo l'ingresso.
7. **Payload.** Con la registrazione attiva si salva la richiesta intera e la risposta senza
   vettori: ogni elemento di `data` tiene `index` e porta `dimensions`, e il corpo dichiara
   `omitted: ["vectors"]`. Scelta di Michele del 2026-12-16.
8. **Policy.** Le policy Cedar vedono `context.dialect == "embeddings"`, con `tools` e
   `images` falsi.

### Versionamento

Il modello canonico ha una versione semantica (`MAJOR.MINOR.PATCH`, ora `0.2.3`; la 0.2
aggiunge gli embedding e il dialetto `embeddings`, la 0.2.1 `ClientContext.constraints`, `ClientContext.unknown_fields` e `CanonicalError.code`, la 0.2.2 `Choice.ext` e l'evento `extension`, la 0.2.3 il codice `guardrail_blocked`). Gli
oggetti in memoria non la portano. La versione si scrive solo dove il dato esce dalla
memoria, sempre attraverso un'unica funzione di serializzazione verificata dai test:

| Punto di uscita | Dove sta la versione |
| --- | --- |
| Payload store | Intestazione di ogni record |
| Eventi di consumo | Attributo `dataschema` di CloudEvents |
| Sessioni registrate e casi di test | Intestazione del file |
| Plugin SPI | Versione del modello che il plugin dichiara di supportare; oggi i plugin sono compilati nel binario, quindi la verifica la fa il compilatore |

Regole:

- **Versione minore:** solo campi o tipi aggiunti. Chi legge ignora ciò che non conosce, quindi
  i dati salvati restano leggibili senza conversioni.
- **Versione maggiore:** cambio incompatibile. Si accompagna a un convertitore per i record
  salvati, come una migrazione di schema, e a un nuovo ADR.

Analogia: una riga nel buffer cache non porta versione; un dump di `expdp` e l'header di un
datafile sì.

### `Extensions`

Mappa con chiavi per dialetto o provider (`openai`, `anthropic`, `xai`, `google`...) e
valori JSON grezzi. Contiene i campi che il modello non rappresenta ancora. Un adattatore
legge solo la propria chiave e ignora le altre; un campo che passa stabilmente in
un'estensione è candidato a entrare nel modello nella versione successiva.

Il primo uso è quello dei [campi inoltrati](inference-api.md#campi-inoltrati) di Chat
Completions ([ADR-0058](../adr/0058-elenco-dei-campi-inoltrati-su-chat-completions.md)),
con la chiave `chat_completions`:

- **Richiesta.** `CanonicalRequest.ext.chat_completions` porta i campi dell'elenco con il
  loro valore, già controllato, per esempio `{"logprobs": true, "top_logprobs": 2}`.
  L'adattatore li scrive nel corpo solo verso le destinazioni che li ricevono.
- **Risposta.** `Choice.ext.chat_completions` porta quello che il provider restituisce per
  quei campi, così come l'ha scritto: `{"logprobs": {...}}`. L'adattatore copia solo i campi
  dichiarati dall'elenco, e solo se ha inoltrato il campo che li chiede.
- **Stream.** Un evento `extension` porta gli stessi valori di un pezzo del provider, con
  l'indice della scelta. Arriva subito prima dei delta dello stesso pezzo, dopo un
  eventuale `block_start`: il dialetto Chat lo tiene finché rende il pezzo successivo di
  quella scelta, nello stesso giro, e lo mette in `choices[].logprobs`. Se la risposta
  finisce prima, il dialetto rende un pezzo con il solo `logprobs`.

## Esempio (illustrativo)

Una richiesta Codex con una chiamata di strumento a testo libero già avvenuta, in forma
canonica:

```json
{
  "id": "req_01H...",
  "model": "coding-top",
  "system": [{ "type": "text", "text": "You are a coding agent..." }],
  "messages": [
    { "role": "user", "content": [{ "type": "text", "text": "Rinomina la funzione foo" }] },
    { "role": "assistant", "content": [
      { "type": "reasoning", "summary": ["Cerco le occorrenze"],
        "opaque": { "origin": { "family": "openai", "deployment": "gpt-x" }, "encrypted": "gAAA..." } },
      { "type": "tool_use", "call_id": "call_1", "name": "apply_patch",
        "input": { "kind": "text", "raw": "*** Begin Patch\n..." } }
    ]},
    { "role": "tool", "content": [
      { "type": "tool_result", "call_id": "call_1", "content": [{ "type": "text", "text": "Done" }] }
    ]}
  ],
  "tools": [{ "kind": "freeform", "name": "apply_patch", "description": "...",
              "format": { "syntax": "lark", "definition": "start: ..." } }],
  "reasoning": { "mode": "effort", "effort": "medium", "summary": "auto", "include_opaque": true },
  "stream": true,
  "client": { "dialect": "responses", "api_key_id": "key_..." }
}
```

## Deliverable successivi

1. ~~Revisione della bozza e chiusura delle domande aperte.~~ Fatto.
2. ~~JSON Schema~~ in [spec/schemas/canonical/0.2/](../../spec/schemas/canonical/0.2/). Fatto.
   ~~Tipi Rust~~ nel crate `lgw-canonical`. Fatto.
3. ~~Casi di andata e ritorno per ciascun dialetto~~ in
   [spec/fixtures/canonical/0.2/](../../spec/fixtures/canonical/0.2/README.md). Fatto.
   Sessioni registrate di Claude Code e Codex: non ancora catturate; la 5b si è chiusa con
   prove manuali ([clients.md](../clients.md#criteri-di-accettazione)).
4. ~~Mappatura verso il formato di Bifrost.~~ Non serve un formato Bifrost: per Anthropic e
   OpenAI l'adattatore usa le rotte passthrough con le mappature verso i formati nativi
   ([spec/bifrost.md](bifrost.md)).

## Domande aperte

Tracciate in [open-questions.md](../open-questions.md#modello-canonico).
