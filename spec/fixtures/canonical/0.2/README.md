# Casi di andata e ritorno del modello canonico v0.2

Ogni cartella è un caso. `case.json` descrive il caso, i file e le aspettative verificabili,
con la versione del modello per cui è scritto: i casi della 0.1 restano validi nella 0.2,
perché una versione minore aggiunge soltanto.
I file `canonical.*` sono validati contro lo [schema](../../../schemas/canonical/0.2/); gli
altri sono nel formato dei dialetti esterni, scritti a partire dai riferimenti ufficiali e
dal sorgente di Codex; li riverificano i test dei crate dei dialetti
(`crates/dialect-*/tests/fixtures.rs`).

## Convenzioni dei nomi

| File | Significato |
| --- | --- |
| `<dialetto>.request.json` | Richiesta del client (`chat_completions`, `messages`, `responses`, `embeddings`) |
| `canonical.request[.<dialetto>].json` | Forma canonica attesa dopo l'adattatore di ingresso |
| `canonical.response*.json` | Risposta canonica prodotta dall'adattatore del provider |
| `<dialetto>.response.json` | Risposta attesa verso il client |
| `canonical.stream.json` | Sequenza di eventi canonici |
| `<dialetto>.stream.sse` | Stream SSE atteso verso il client |
| `<dialetto>.provider-request*.json` | Richiesta che il gateway invia al provider |
| `<dialetto>.provider-response.json` | Risposta del provider, quando il caso ne verifica la lettura |
| `canonical.embedding-request*.json`, `canonical.embedding-response.json` | Richiesta e risposta canoniche di embedding (dalla 0.2) |
| `canonical.error*.json`, `<dialetto>.error*.json` | Errore canonico e sua forma verso il client |

Gli id (`req_*`, `resp_*`) e i campi generati al momento, come `created`, sono assegnati dal
gateway: il confronto li ignora.

## Casi

| Caso | Cosa verifica | Dialetti |
| --- | --- | --- |
| [01-text-simple](01-text-simple/case.json) | Testo semplice, non in streaming; estrazione del system | tutti |
| [02-text-streaming](02-text-streaming/case.json) | Streaming di testo con keepalive; `output_item.done` completo | tutti |
| [03-system-cache-blocks](03-system-cache-blocks/case.json) | System a blocchi con marcatori di cache e header da inoltrare (Claude Code) | Messages |
| [04-parallel-tool-calls](04-parallel-tool-calls/case.json) | Tool call parallele, risultati con errore, raggruppamento dei ruoli | tutti |
| [05-freeform-apply-patch](05-freeform-apply-patch/case.json) | `apply_patch` di Codex nativo e tradotto (`freeform_fallback = translate`) | Responses → Messages, Chat |
| [06-reasoning-opaque-roundtrip](06-reasoning-opaque-roundtrip/case.json) | Firma e ragionamento cifrato restituiti allo stesso modello | Messages, Responses |
| [07-provider-switch-drops-opaque](07-provider-switch-drops-opaque/case.json) | Cambio di provider: la parte opaca si scarta con avviso | Responses → Messages |
| [08-structured-output](08-structured-output/case.json) | Output strutturato con schema, anche tradotto verso Anthropic | tutti |
| [09-client-abort](09-client-abort/case.json) | Interruzione del client: stream troncato e consumo stimato | tutti |
| [10-pause-turn](10-pause-turn/case.json) | `pause_turn` e strumento ospitato | Messages |
| [11-multiple-choices](11-multiple-choices/case.json) | `n = 2` in streaming ed errore quando non consentito | Chat |
| [12-embeddings](12-embeddings/case.json) | Due testi con vettori in base64 e `dimensions`, ingresso a token, modello logico senza deployment di embedding | Embeddings |
| [13-logprobs](13-logprobs/case.json) | Campi inoltrati (dalla 0.2.2): `logprobs` e `top_logprobs` verso vLLM e `choices[].logprobs` di ritorno, anche nello stream | Chat |
| [14-reasoning-content](14-reasoning-content/case.json) | Ragionamento leggibile in `reasoning_content` (ADR-0062): rimandato dal client e riportato a un server compatibile che ragiona, scritto nella risposta e nello stream | Chat |
| [15-tool-namespaces](15-tool-namespaces/case.json) | Strumenti in `namespace` (i server MCP di Codex) appiattiti in `namespace__nome` e riportati al nome del client | Responses → Messages, Chat |

## Cosa manca

- **Sessioni registrate reali** di Claude Code e Codex: non ancora catturate (la 5b si è
  chiusa con prove manuali); si aggiungeranno qui come casi `2x-session-*`.
