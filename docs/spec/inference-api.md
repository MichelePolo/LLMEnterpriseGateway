# Specifica: Inference API (front door)

**Stato: v0.1.** Contratto: [spec/openapi/inference.yaml](../../spec/openapi/inference.yaml)
(OpenAPI 3.1). La matrice di compatibilità è in fondo.

L'API pubblica che usano i software esterni. Obiettivo: un client OpenAI o Anthropic
esistente funziona cambiando solo URL base e chiave.

## Come è fatto il contratto

I corpi delle richieste e delle risposte appartengono ai dialetti esterni (OpenAI, Anthropic).
Il file OpenAPI **non copia** gli schemi ufficiali: descrive solo i campi che il gateway legge,
impone o modifica, e lascia aperto tutto il resto (`additionalProperties: true`).

- **Perché non copiarli.** OpenAI pubblica una specifica OpenAPI ufficiale, Anthropic no. Una
  copia andrebbe rincorsa a ogni rilascio, e uno schema chiuso rifiuterebbe i campi nuovi che
  Claude Code invia insieme agli header `anthropic-beta`, rompendo l'inoltro fedele.
- **Chi decide se un campo è supportato.** Il router, dopo aver scelto il deployment, in base
  alle sue capacità: se manca, errore `unsupported_feature`. Lo schema non rifiuta mai un
  campo sconosciuto.
- **Analogia.** È come un listener che controlla l'intestazione del pacchetto (chi sei, quale
  servizio, quanto è grande) e lascia il contenuto al server di destinazione.
- **Verifica.** Il controllo strutturale valida anche i file dei dialetti dei
  [casi del modello canonico](../../spec/fixtures/canonical/0.2/README.md) contro questi
  schemi, così le due specifiche non possono divergere senza che ce ne accorgiamo.

Il contratto aggiunge anche `GET /v1/models/{model}`, che gli SDK OpenAI usano per leggere un
singolo modello.

## Endpoint del primo rilascio

| Metodo e percorso | Dialetto | Streaming | Note |
| --- | --- | --- | --- |
| `POST /v1/chat/completions` | OpenAI Chat Completions | SSE | |
| `POST /v1/messages` | Anthropic Messages | SSE | Inoltro fedele verso i deployment Anthropic (Claude Code); traduzione verso le altre famiglie ([regole](canonical-mappings.md#messages-servito-da-unaltra-famiglia)) |
| `POST /v1/messages/count_tokens` | Anthropic | No | Usato da Claude Code per il conteggio del contesto |
| `POST /v1/responses` | OpenAI Responses | SSE | Solo senza stato (`store=false`); necessario per Codex CLI ([ADR-0008](../adr/0008-client-cli-coding-e-responses.md)). Inoltro fedele verso i deployment OpenAI; traduzione verso le altre famiglie ([regole](canonical-mappings.md#responses-servito-da-unaltra-famiglia)) |
| `GET /v1/models` | OpenAI e Anthropic | No | Elenca i modelli logici visibili alla chiave; un solo corpo valido per entrambi i dialetti (vedi sotto) |
| `GET /v1/models/{model}` | OpenAI e Anthropic | No | Un singolo modello logico |
| `POST /v1/embeddings` | OpenAI | No | Solo verso i deployment con la capacità `embeddings`; fallback solo sullo stesso modello del provider ([regole](canonical-model.md#embedding)) |

Dopo: funzioni con stato di Responses (`store=true`, `previous_response_id` su risposte
salvate, `GET`/`DELETE /v1/responses/{id}`), endpoint audio, immagini, rerank.

Requisiti dei singoli client (header da inoltrare, streaming, alias): [clients.md](../clients.md).

## Autenticazione

- `Authorization: Bearer <chiave>` (stile OpenAI) e `x-api-key: <chiave>` (stile
  Anthropic), entrambi accettati su tutti gli endpoint.
- Il routing guarda solo il percorso: query string come `?beta=true` (inviata da Claude
  Code) non cambiano l'endpoint.
- Formato della chiave, prefisso e hashing: vedi [security.md](../security.md).

## Elenco dei modelli

Un solo corpo serve entrambi i dialetti: contiene i campi della lista OpenAI (`object`,
`created`, `owned_by`) e di quella Anthropic (`type`, `display_name`, `created_at`,
`has_more`, `first_id`, `last_id`). Ogni SDK legge i suoi campi e ignora gli altri, quindi il
gateway non deve indovinare il dialetto dagli header. La scoperta dei modelli di Claude Code
legge solo `id`, `display_name` e `description`, invia `limit=1000` e scarta gli id che non
contengono `claude` o `anthropic`: un modello logico destinato a Claude Code deve quindi
avere un nome che li contenga. Paginazione non necessaria nel primo rilascio:
`has_more` è sempre `false`.

## Conteggio dei token

`/v1/messages/count_tokens` segue il primo deployment della rotta. Se è Anthropic la
richiesta è inoltrata fedelmente; altrimenti il gateway restituisce una stima del metering
(circa quattro caratteri per token, sul corpo della richiesta) e lo dichiara con l'header
`x-gateway-token-count: estimated`.

## Il campo `model`

Il client indica un **modello logico** (es. `coding-top`), mai un deployment fisico.
Il router lo risolve secondo la rotta. Un modello logico **può avere lo stesso nome di un
modello del provider** (es. `claude-haiku-4-5`), anche se la rotta porta altrove: Claude
Code e Codex scelgono i parametri della richiesta dal nome del modello, e con un nome
sconosciuto Claude Code manda parametri che i modelli più vecchi rifiutano
([clients.md](../clients.md#claude-code), verificato nella fase 5b). Non serve un
interruttore: il nome lo sceglie l'admin dell'organizzazione, lo stesso che dovrebbe
attivarlo (scelta di Michele, 2026-12-13). Chi vuole sapere quale deployment ha risposto usa
`x-gateway-deployment`.

## Errori

Gli errori seguono il formato del dialetto chiamato (oggetto `error` di OpenAI o di
Anthropic), con codici HTTP coerenti:

| Situazione | HTTP | Note |
| --- | --- | --- |
| Chiave mancante o non valida | 401 | |
| Modello non consentito alla chiave | 403 | |
| Modello logico inesistente | 404 | |
| Corpo non valido | 400 | |
| Funzione non supportata dal deployment o non abilitata (es. `n > 1`) | 400 | Codice `unsupported_feature` |
| Nessun bersaglio adatto all'endpoint: nessun deployment di embedding su `/v1/embeddings`, nessun deployment di chat sugli altri | 400 | `unsupported_feature` sul campo `model` |
| Vettori di una lunghezza diversa da `dimensions` | 400 | `unsupported_feature`: il deployment non rispetta il parametro |
| Quota o rate limit superati | 429 | Con `Retry-After` |
| Tutti i deployment della rotta falliti | 502 o 503 | |
| Timeout verso il provider | 504 | |
| Provider sovraccarico (dialetto Anthropic) | 529 | Come Anthropic |
| `store: true` o `previous_response_id` su `/v1/responses` | 400 | `unsupported_feature`, solo senza stato nel primo rilascio |

Il codice del gateway (`unsupported_feature`, `model_not_found`...) sta in `error.code`: nel
dialetto OpenAI è il campo standard; nel dialetto Anthropic è un campo in più, aggiunto solo
agli errori generati dal gateway, mai a quelli inoltrati dal provider. `Retry-After` è sempre
un numero intero di secondi, mai una data, come richiesto da Claude Code.

## Header di risposta

| Header | Quando | Contenuto |
| --- | --- | --- |
| `x-gateway-request-id` | Sempre | Id della richiesta, lo stesso di tracce, audit ed eventi di consumo |
| `x-gateway-deployment` | Se l'organizzazione lo abilita (`disclose_deployment_header`, spento di default); Chat Completions, Messages, Responses ed Embeddings | Id del deployment che ha servito la richiesta, dopo un eventuale fallback |
| `x-gateway-translated` | Messages e Responses serviti da un deployment che non parla il dialetto del client ([regole](canonical-mappings.md#messages-servito-da-unaltra-famiglia)) | `true`: la risposta è una traduzione, quindi un'approssimazione del dialetto. Il valore non dice quale famiglia ha risposto, per chi tiene nascosto il deployment |
| `request-id` | Dialetto Anthropic | Quello del provider in inoltro fedele, altrimenti uguale a `x-gateway-request-id` |
| `retry-after`, `x-should-retry` | Errori ritentabili | Secondi interi; `x-should-retry` del provider inoltrato invariato |
| `x-ratelimit-*` | Dialetto OpenAI, 429 | Dalla quota della chiave nel gateway |
| `anthropic-ratelimit-*` | Dialetto Anthropic in inoltro fedele | Inoltrati invariati dal provider |

## Matrice di compatibilità

Stato: v0.1, dicembre 2026. È il punto di partenza delle **capacità per famiglia di
provider** che l'Admin API assegna ai nuovi deployment (`Capabilities` in
[admin.yaml](../../spec/openapi/admin.yaml)); l'admin le può sovrascrivere per singolo
deployment. Le celle "?" vanno verificate con la suite di conformità (fase 4) prima di
dichiararle; fino ad allora valgono come "non supportato".

Legenda: **N** nativo · **T** tradotto o approssimato dal gateway · **✗** non supportato
(parametro scartato con avviso o errore `unsupported_feature`, secondo le regole del
[modello canonico](canonical-model.md)) · **?** da verificare.

### Per famiglia di provider

| Funzione | Anthropic | OpenAI | xAI | Google | vLLM | Ollama | LM Studio |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Strumenti (function calling) | N | N | N | N | N (con parser del modello) | N | N |
| Strumenti in streaming | N | N | N | N | N | ? | ? |
| Strumenti a testo libero con grammatica | T | N (Responses) | T | T | T | T | T |
| Ragionamento cifrato o firmato | N (firma) | N (`encrypted_content`) | ✗ (`encrypted_content` solo in Responses) | N (thought signature, nell'id della chiamata) | ✗ | ✗ | ✗ |
| Ragionamento esteso (thinking) | N | N (solo riassunto) | N | N | N (testo in chiaro, se il modello lo produce) | N (idem) | ? |
| Immagini in ingresso | N | N | N | N | N (modelli multimodali) | N (idem) | N (idem) |
| Documenti PDF | N | N | ? | N | ✗ | ✗ | ✗ |
| Prompt caching esplicito (`cache_control`) | N | T (cache automatica, `prompt_cache_key`) | T (cache automatica, `prompt_cache_key`) | T (cache implicita) | T (cache dei prefissi automatica) | ✗ | ✗ |
| Output strutturato con schema JSON | N | N | N | N | N (decodifica guidata) | N | N |
| Logprobs | ✗ | N (modelli non di ragionamento) | ? | ? | N | ✗ | ? |
| Più risposte (`n > 1`) | ✗ | N (solo Chat Completions) | ? | ✗ (rifiutato da Gemini 3.5; Bifrost ne restituirebbe una) | N | ✗ | ? |
| Seed | ✗ | N (Chat Completions, senza garanzia) | N (senza garanzia) | ✗ (Bifrost lo perde) | N | N | ? |
| Embedding (`/v1/embeddings`) | ✗ | N | ? | ? | N (modelli di pooling) | N | ? |

Note:

- "Strumenti a testo libero" **T** significa traduzione in funzione con un parametro stringa,
  oppure rifiuto se il modello logico ha `freeform_fallback: reject`.
- "Ragionamento cifrato" torna solo allo stesso provider e modello; verso altri si scarta
  con avviso (caso 07 dei [test del modello canonico](../../spec/fixtures/canonical/0.2/README.md)).
- "Prompt caching" **T**: i marcatori `cache_control` non hanno equivalente e vengono tolti;
  la cache del provider lavora comunque sui prefissi, e il consumo di token in cache si legge
  dall'`usage` normalizzato.
- "Embedding": nella 6.5e il gateway li serve da OpenAI tramite Bifrost e dai server
  OpenAI-compatibili (Ollama verificato, vLLM e LM Studio da verificare); xAI e Google
  restano fuori.
- Verso Google Bifrost parla l'API nativa di Gemini, non quella OpenAI-compatibile che
  ignora in silenzio i parametri che non conosce. Ciò che Bifrost stesso perde (`seed`,
  `parallel_tool_calls`) e ciò che xAI rifiuta (penalità, `stop` sui modelli di
  ragionamento) il gateway lo toglie prima, con un avviso
  ([regola 12 di Bifrost](bifrost.md#regole-per-ladattatore-bifrost)).

### Valori di partenza delle capacità

Ciò che un deployment prende per le capacità lasciate su «Predefinito». L'Admin API li
mostra nel provider (`capability_defaults`) e il compilatore dello snapshot li applica;
cambiarli qui cambia, allo snapshot successivo, anche i deployment esistenti che non hanno
un valore proprio.

Regola: **sì** dove la matrice sopra dice **N** per la famiglia; **no** per **T**, **✗** e
**?**. Per le famiglie ospitate in casa valgono solo le funzioni del server, non quelle che
dipendono dal modello caricato (strumenti, immagini, ragionamento): quelle le compila la
[prova di connessione](admin-api.md#operazioni-speciali) quando si sceglie il modello.

| Capacità | Anthropic | OpenAI | xAI | Google | OpenAI-compatibile | Ollama | vLLM | LM Studio |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `chat` | sì | sì | sì | sì | sì | sì | sì | sì |
| `tools`, `parallel_tool_calls` | sì | sì | sì | sì | no | no | no | no |
| `vision` | sì | sì | sì | sì | no | no | no | no |
| `documents` | sì | sì | no | sì | no | no | no | no |
| `reasoning` | sì | sì | sì | sì | no | no | no | no |
| `opaque_reasoning` | sì | sì | no | sì | no | no | no | no |
| `prompt_caching` (marcatori espliciti) | sì | no | no | no | no | no | no | no |
| `structured_output` | sì | sì | sì | sì | no | sì | sì | sì |
| `logprobs` | no | sì | no | no | no | no | sì | no |
| `supports_n` | no | sì | no | no | no | no | sì | no |
| `supports_freeform_tools` | no | sì | no | no | no | no | no | no |
| `embeddings` | no | no | no | no | no | no | no | no |

`hosted_tools`, `context_window` e `max_output_tokens` non hanno un valore di partenza:
dipendono dal modello. Un deployment di embedding dichiara `embeddings: sì` e di solito
`chat: no`; per Ollama la prova di connessione le compila dalle capacità del modello
(`embedding`, `completion`). I valori di xAI e Google vengono dalla documentazione dei due fornitori e dalla
verifica di Bifrost della fase 6.5d ([bifrost.md](bifrost.md#xai-e-google)): Google provato
anche con la chiave vera, xAI solo con un provider finto.

### Finestra di contesto

`context_window` è il contesto con cui il server serve davvero il modello, non quello che
il modello saprebbe gestire: Ollama tronca in silenzio un prompt più lungo di quanto
serve. Le fonti, in ordine:

1. Il valore proprio del deployment. La console lo propone dalla prova di connessione:
   Bifrost e vLLM lo dicono per ogni modello; Ollama solo quando il file del modello fissa
   `num_ctx`, limitato al massimo del modello.
2. Altrimenti il contesto predefinito del server, impostato sul provider
   (`default_context_window`, solo famiglie self-hosted), mai oltre il massimo del modello
   (`max_context_window` del deployment, letto da Ollama). Il predefinito resta sul
   provider e non si copia nei deployment: se cambia sul server, si aggiorna in un posto e
   tutti i deployment senza valore proprio lo seguono.
3. Altrimenti è sconosciuto: lo snapshot non lo porta e il nodo non fa controlli.

Il predefinito di Ollama è `OLLAMA_CONTEXT_LENGTH` o, se non è impostato, un valore che
sceglie in base alla memoria; la sua API non lo espone. La prova di connessione lo
deduce dai modelli caricati (`/api/ps`): un modello senza `num_ctx` caricato sotto il suo
massimo mostra proprio il predefinito.

### Per dialetto di ingresso

Alcune funzioni si possono esprimere solo in certi dialetti: un client non può chiedere ciò
che il suo dialetto non sa dire.

| Funzione | Chat Completions | Messages | Responses |
| --- | --- | --- | --- |
| Strumenti a testo libero | ✗ | ✗ | N (`custom`) |
| Ragionamento cifrato o firmato da restituire | ✗ | N (`thinking` con firma) | N (`reasoning` con `encrypted_content`) |
| Marcatori di caching esplicito | ✗ | N (`cache_control`) | ✗ (`prompt_cache_key` sì) |
| Più risposte (`n > 1`) | N | ✗ | ✗ |
| Logprobs e seed | N | ✗ | ✗ (logprobs tramite `include`, ?) |
| Documenti PDF | N (`file`) | N (`document`) | N (`input_file`) |

Fonti consultate (dicembre 2026): documentazione ufficiale di
[xAI sul ragionamento](https://docs.grok.com/developers/model-capabilities/text/reasoning) e
sulle [best practice](https://docs.x.ai/developers/model-capabilities/text/best-practices),
[compatibilità OpenAI di Gemini](https://ai.google.dev/gemini-api/docs/openai),
[compatibilità OpenAI di Ollama](https://docs.ollama.com/api/openai-compatibility); per
Anthropic e OpenAI i riferimenti già citati in [clients.md](../clients.md) e nelle
[mappature](canonical-mappings.md).
