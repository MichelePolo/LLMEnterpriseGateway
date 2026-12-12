# Specifica: Inference API (front door)

**Stato: v0.1 in revisione.** Contratto: [spec/openapi/inference.yaml](../../spec/openapi/inference.yaml)
(OpenAPI 3.1). Resta da compilare la matrice di compatibilità in fondo.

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
  [casi del modello canonico](../../spec/fixtures/canonical/0.1/README.md) contro questi
  schemi, così le due specifiche non possono divergere senza che ce ne accorgiamo.

Il contratto aggiunge anche `GET /v1/models/{model}`, che gli SDK OpenAI usano per leggere un
singolo modello.

## Endpoint del primo rilascio

| Metodo e percorso | Dialetto | Streaming | Note |
| --- | --- | --- | --- |
| `POST /v1/chat/completions` | OpenAI Chat Completions | SSE | |
| `POST /v1/messages` | Anthropic Messages | SSE | Passaggio senza perdite verso modelli Claude; inoltro fedele per Claude Code |
| `POST /v1/messages/count_tokens` | Anthropic | No | Usato da Claude Code per il conteggio del contesto |
| `POST /v1/responses` | OpenAI Responses | SSE | Solo senza stato (`store=false`); necessario per Codex CLI ([ADR-0008](../adr/0008-client-cli-coding-e-responses.md)) |
| `GET /v1/models` | OpenAI e Anthropic | No | Elenca i modelli logici visibili alla chiave; un solo corpo valido per entrambi i dialetti (vedi sotto) |
| `GET /v1/models/{model}` | OpenAI e Anthropic | No | Un singolo modello logico |
| `POST /v1/embeddings` | OpenAI | No | |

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

`/v1/messages/count_tokens` verso Anthropic è inoltrato fedelmente. Verso altri provider il
gateway restituisce una stima del tokenizer del metering e lo dichiara con l'header
`x-gateway-token-count: estimated`.

## Il campo `model`

Il client indica un **modello logico** (es. `coding-top`), mai un deployment fisico.
Il router lo risolve secondo la rotta. Se consentito dalla configurazione, un modello
logico può avere lo stesso nome di un modello del provider per compatibilità con client
che hanno nomi fissi.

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
| `x-gateway-deployment` | Se la policy del tenant lo consente | Deployment che ha servito la richiesta |
| `request-id` | Dialetto Anthropic | Quello del provider in inoltro fedele, altrimenti uguale a `x-gateway-request-id` |
| `retry-after`, `x-should-retry` | Errori ritentabili | Secondi interi; `x-should-retry` del provider inoltrato invariato |
| `x-ratelimit-*` | Dialetto OpenAI, 429 | Dalla quota della chiave nel gateway |
| `anthropic-ratelimit-*` | Dialetto Anthropic in inoltro fedele | Inoltrati invariati dal provider |

## Matrice di compatibilità (da compilare)

Colonne aggiuntive per dialetto di ingresso (Chat Completions, Messages, Responses).
Righe: funzioni (tool, tool in streaming, strumenti a testo libero, ragionamento cifrato, vision, documenti PDF, thinking, prompt caching
esplicito, output strutturato JSON, logprobs, n > 1, seed). Colonne: famiglie di provider
(Anthropic, OpenAI, xAI, Google, OpenAI-compatibili). Valori: nativo, tradotto,
non supportato.
