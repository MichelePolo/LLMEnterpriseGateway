# Client supportati

Il gateway deve servire due famiglie di client: applicazioni che usano gli SDK OpenAI o
Anthropic, e **CLI di coding** (harness agentici) usate dagli sviluppatori. Le seconde sono
le più esigenti: lunghe sessioni in streaming, molti strumenti, ragionamento esteso e
header specifici. Se il gateway regge loro, regge anche le applicazioni.

Decisione di riferimento: [ADR-0008](adr/0008-client-cli-coding-e-responses.md).
Stato delle informazioni: dicembre 2026, da ricontrollare a ogni rilascio delle CLI.

## Riepilogo

| Client | Dialetto | Endpoint usati | Configurazione lato client | Priorità |
| --- | --- | --- | --- | --- |
| Claude Code | Anthropic Messages | `/v1/messages`, `/v1/messages/count_tokens`, `/v1/models` (opzionale) | `ANTHROPIC_BASE_URL` + `ANTHROPIC_AUTH_TOKEN` | Primo rilascio |
| OpenAI Codex CLI | OpenAI Responses | `/v1/responses` | `model_providers.<id>` in `config.toml` con `wire_api = "responses"` | Primo rilascio |
| CLI OpenAI-compatibili (Aider, OpenCode, Continue...) | OpenAI Chat Completions | `/v1/chat/completions`, `/v1/models` | `base_url` e chiave del provider "OpenAI-compatible" | Primo rilascio (almeno una verificata) |
| Applicazioni con SDK OpenAI | Chat Completions o Responses | come sopra, più `/v1/embeddings` | `base_url` dell'SDK | Primo rilascio |
| Applicazioni con SDK Anthropic | Anthropic Messages | `/v1/messages` | `base_url` dell'SDK | Primo rilascio |
| Google Antigravity, Gemini CLI | Da verificare | Da verificare | Da verificare | Da valutare |

Analogia: è come un listener che deve accettare sia client SQL*Net sia JDBC thin. Il
motore è uno, ma ogni protocollo va parlato alla perfezione, compresi i dettagli che il
client dà per scontati.

## Claude Code

Fonte: [LLM gateway protocol](https://code.claude.com/docs/en/llm-gateway-protocol),
[Connect to a gateway](https://code.claude.com/docs/en/llm-gateway-connect).

**Configurazione dello sviluppatore**

- `ANTHROPIC_BASE_URL` = URL del gateway.
- `ANTHROPIC_AUTH_TOKEN` = chiave del gateway, inviata come `Authorization: Bearer`.
  (`ANTHROPIC_API_KEY` la invierebbe come `x-api-key`: il gateway accetta entrambi.)

**Requisiti per il gateway**

| Requisito | Dettaglio |
| --- | --- |
| Endpoint | `POST /v1/messages` obbligatorio; la richiesta arriva come `/v1/messages?beta=true`, quindi il routing guarda solo il percorso |
| Conteggio token | `POST /v1/messages/count_tokens` opzionale; senza, Claude Code stima per caratteri |
| Modelli | `GET /v1/models` usato solo se lo sviluppatore abilita la scoperta dei modelli |
| Streaming | SSE inoltrato man mano, mai bufferizzato; sequenza completa fino a `message_delta` e `message_stop`; eventi `ping` mantenuti; `Content-Type: text/event-stream` |
| Header | `anthropic-version` e `anthropic-beta` inoltrati invariati, senza filtrare i singoli valori; header `x-claude-code-*` da ignorare o usare per correlazione |
| Corpo | `system` in forma di blocchi e contenuti mai convertiti in stringhe; `cache_control`, `thinking`, `redacted_thinking`, campi degli strumenti e `context_management` inoltrati intatti, coerenti con i loro header beta |
| Errori | Corpo degli errori inoltrato senza modifiche; `retry-after` in secondi interi; `x-should-retry` e `anthropic-ratelimit-*` preservati |
| Modelli consentiti | Solo modelli Claude: Anthropic non supporta Claude Code verso modelli di altri vendor tramite gateway |

**Conseguenza architetturale.** Per questo client serve la modalità di *inoltro fedele*
([ADR-0008](adr/0008-client-cli-coding-e-responses.md)): autenticazione, policy, quote e
metering lavorano sul modello canonico, ma verso Anthropic parte il corpo originale.

**Alias dei modelli.** Un modello logico del gateway con nome sconosciuto a Claude Code
riceve i parametri dei modelli più recenti (ad esempio il thinking adattivo). Conviene che i
modelli logici destinati a Claude Code mantengano nomi riconoscibili o che lo sviluppatore
usi `modelOverrides` nelle impostazioni distribuite.

## OpenAI Codex CLI

Fonte: [Codex advanced configuration](https://developers.openai.com/codex/config-advanced),
[Codex configuration reference](https://developers.openai.com/codex/config-reference).

**Configurazione dello sviluppatore** (`~/.codex/config.toml`)

| Chiave | Valore |
| --- | --- |
| `model_providers.gateway.base_url` | URL del gateway con `/v1` |
| `model_providers.gateway.wire_api` | `responses` (unico valore supportato, anche default) |
| `model_providers.gateway.env_key` | Variabile d'ambiente che contiene la chiave del gateway |
| `model_providers.gateway.http_headers` | Opzionale, header statici aggiuntivi |
| `model_provider` / `model` | Il provider `gateway` e il modello logico da usare |

**Requisiti per il gateway**

| Requisito | Dettaglio | Stato |
| --- | --- | --- |
| Endpoint | `POST /v1/responses` in streaming | Verificato |
| Chat Completions | Non utilizzabile da Codex | Verificato |
| Eventi di stream | Sequenza di eventi tipizzati della Responses API, fino all'evento di completamento con usage | Da verificare sul sorgente di Codex |
| Strumenti | Funzioni con schema JSON e strumenti a testo libero (come la modifica dei file) | Da verificare |
| Ragionamento | Elementi di ragionamento cifrati restituiti al turno successivo, senza stato lato server | Da verificare |
| Timeout | Codex attende fino a 300 secondi di inattività sullo stream per default | Verificato (`stream_idle_timeout_ms`) |

**Conseguenza architetturale.** Il modello canonico deve trasportare elementi di
ragionamento opachi e strumenti a testo libero. Verso modelli non OpenAI la traduzione è
per approssimazione: la qualità di Codex con altri modelli va misurata, non data per
scontata.

## CLI OpenAI-compatibili

Aider, OpenCode, Continue e molte altre accettano un `base_url` e una chiave in stile
OpenAI e usano Chat Completions in streaming con tool call. Requisiti: streaming SSE con
chunk compatibili, `tool_calls` incrementali, `usage` nel chunk finale quando richiesto con
`stream_options.include_usage`, `/v1/models` che elenca i modelli logici. Nel primo rilascio
se ne verifica almeno una (quale: da scegliere, vedi [open-questions.md](open-questions.md)).

## Criteri di accettazione

Per ogni client del primo rilascio, una sessione reale registrata deve funzionare
attraverso il gateway: modifica di un file con strumenti, conversazione di più turni, uso
del ragionamento, interruzione a metà stream da parte dell'utente. Le sessioni registrate
entrano nella suite di conformità ([spec/spi.md](spec/spi.md#suite-di-conformità)).
