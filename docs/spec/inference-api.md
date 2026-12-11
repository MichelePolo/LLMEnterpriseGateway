# Specifica: Inference API (front door)

**Stato: da specificare.** Deliverable: un file OpenAPI versionato in
`spec/openapi/inference.yaml` (da creare) più la matrice di compatibilità.

L'API pubblica che usano i software esterni. Obiettivo: un client OpenAI o Anthropic
esistente funziona cambiando solo URL base e chiave.

## Endpoint del primo rilascio

| Metodo e percorso | Dialetto | Streaming | Note |
| --- | --- | --- | --- |
| `POST /v1/chat/completions` | OpenAI Chat Completions | SSE | |
| `POST /v1/messages` | Anthropic Messages | SSE | Passaggio senza perdite verso modelli Claude; inoltro fedele per Claude Code |
| `POST /v1/messages/count_tokens` | Anthropic | No | Usato da Claude Code per il conteggio del contesto |
| `POST /v1/responses` | OpenAI Responses | SSE | Solo senza stato (`store=false`); necessario per Codex CLI ([ADR-0008](../adr/0008-client-cli-coding-e-responses.md)) |
| `GET /v1/models` | OpenAI | No | Elenca i modelli logici visibili alla chiave |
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

## Header di risposta

Proposta: `x-gateway-request-id` (correlazione con tracce e audit) e
`x-gateway-deployment` (deployment effettivo, se la policy lo consente), più gli header di
rate limit nello stile del dialetto chiamato.

## Matrice di compatibilità (da compilare)

Colonne aggiuntive per dialetto di ingresso (Chat Completions, Messages, Responses).
Righe: funzioni (tool, tool in streaming, strumenti a testo libero, ragionamento cifrato, vision, documenti PDF, thinking, prompt caching
esplicito, output strutturato JSON, logprobs, n > 1, seed). Colonne: famiglie di provider
(Anthropic, OpenAI, xAI, Google, OpenAI-compatibili). Valori: nativo, tradotto,
non supportato.
