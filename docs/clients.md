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
| CLI OpenAI-compatibili (Aider, OpenCode, Pi...) | OpenAI Chat Completions | `/v1/chat/completions`, `/v1/models` | `base_url` e chiave del provider "OpenAI-compatible" | Primo rilascio (almeno una verificata) |
| Applicazioni con SDK OpenAI | Chat Completions o Responses | come sopra, più `/v1/embeddings` | `base_url` dell'SDK | Primo rilascio |
| Applicazioni con SDK Anthropic | Anthropic Messages | `/v1/messages` | `base_url` dell'SDK | Primo rilascio |
| Google Antigravity, Gemini CLI | Da verificare | Da verificare | Da verificare | Da valutare |

Per chi usa il gateway, la configurazione di ciascun client è nelle guide della console
(`console/src/docs`, [ADR-0033](adr/0033-endpoint-e-documentazione-nella-console.md)): se
questo documento cambia quello che un client deve impostare, le guide cambiano nello stesso
commit.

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
| Sonda di avvio | `HEAD /api/hello` verso l'URL base: il nodo risponde 501 e Claude Code prosegue; nel log del nodo resta un avviso innocuo ([diagnosi](install/diagnosi.md#errori-501-nel-log-del-nodo)) |
| Modelli | `GET /v1/models` usato solo se lo sviluppatore abilita la scoperta dei modelli |
| Streaming | SSE inoltrato man mano, mai bufferizzato; sequenza completa fino a `message_delta` e `message_stop`; eventi `ping` mantenuti; `Content-Type: text/event-stream` |
| Header | `anthropic-version` e `anthropic-beta` inoltrati invariati, senza filtrare i singoli valori; header `x-claude-code-*` da ignorare o usare per correlazione |
| Corpo | `system` in forma di blocchi e contenuti mai convertiti in stringhe; `cache_control`, `thinking`, `redacted_thinking`, campi degli strumenti e `context_management` inoltrati intatti, coerenti con i loro header beta |
| Errori | Corpo degli errori inoltrato senza modifiche; `retry-after` in secondi interi; `x-should-retry` e `anthropic-ratelimit-*` preservati |
| Modelli consentiti | Anthropic supporta Claude Code solo verso modelli Claude. Il gateway traduce anche verso le altre famiglie (fase 6.5b), senza garanzie: dipende da quanto il modello sa usare gli strumenti di Claude Code |

**Conseguenza architetturale.** Per questo client serve la modalità di *inoltro fedele*
([ADR-0008](adr/0008-client-cli-coding-e-responses.md)): autenticazione, policy, quote e
metering lavorano sul modello canonico, ma verso Anthropic parte il corpo originale.

**Alias dei modelli.** Un modello logico del gateway con nome sconosciuto a Claude Code
riceve i parametri dei modelli più recenti (ad esempio il thinking adattivo). Conviene che i
modelli logici destinati a Claude Code mantengano nomi riconoscibili o che lo sviluppatore
usi `modelOverrides` nelle impostazioni distribuite. Verificato: con il nome `claude-fast`
Claude Code manda thinking adattivo, `output_config.effort` e messaggi con ruolo `system`,
che Claude Haiku 4.5 rifiuta; con un modello logico chiamato `claude-haiku-4-5` funziona.

**Stato dell'implementazione (fasi 5b, 6.5b e 6.5c).** `/v1/messages` e
`/v1/messages/count_tokens` inoltrano in modo fedele verso i deployment Anthropic (rotta
passthrough di Bifrost): il corpo cambia solo nel campo `model`, lo stream arriva al client
byte per byte e una copia viene letta a lato per l'evento di consumo. Verso le altre
famiglie (Ollama, OpenAI) la richiesta passa dal modello canonico e la risposta torna in
forma Messages ([regole](spec/canonical-mappings.md#messages-servito-da-unaltra-famiglia)):
il ragionamento di quei modelli non si mostra, e il conteggio dei token è una stima. Verso
OpenAI, con ragionamento e strumenti insieme (il caso normale di Claude Code), la richiesta
va su Responses e il modello ragiona anche mentre usa gli strumenti
([regola 11](spec/bifrost.md#regole-per-ladattatore-bifrost)).
Differenze ancora aperte rispetto ai requisiti sopra:

- il corpo degli errori del provider non è inoltrato alla lettera: il gateway conserva
  stato HTTP e `error.type` di Anthropic (per esempio 529 `overloaded_error`), aggiunge
  `retry-after` e `x-should-retry`, ma scrive un proprio messaggio; un 401/403 di Anthropic
  diventa 502, perché riguarda le credenziali del gateway e non la chiave del client;
- gli header `anthropic-ratelimit-*` non arrivano al client, per scelta: gli header del
  provider non escono mai dal nodo ([ADR-0018](adr/0018-bifrost-rotte-passthrough.md)), e
  il segnale per riprovare è `retry-after`. Il nodo manda invece `request-id`, uguale a
  `x-gateway-request-id` ([header di risposta](spec/inference-api.md#header-di-risposta)).

**Stato del provider e tenant.** In inoltro fedele il corpo del client parte con le
credenziali del gateway, condivise da tutti i tenant del deployment. Per questo il gateway
rifiuta con `unsupported_feature` tutto ciò che rimanda a stato conservato nell'account del
provider, finché quello stato non sarà separato per tenant:

- Messages: `container`, `mcp_servers`;
- Responses: `store: true`, `previous_response_id`, `conversation`, `background`, `prompt`;
  `store` è sempre forzato a `false`, perché OpenAI altrimenti conserva la risposta;
- entrambi: le chiavi `file_id`, `file_ids`, `vector_store_ids`, `container` e
  `container_id` in qualunque punto del corpo, salvo nelle posizioni che contengono dati
  del client: gli schemi dei suoi strumenti e dell'output strutturato e gli input dei
  blocchi `tool_use` già scritti. Le eccezioni dipendono solo dalla posizione nel corpo,
  mai dal contenuto.

Il controllo lavora sui byte che vengono inoltrati, non sulla vista canonica, e un corpo con
chiavi duplicate viene rifiutato: il parser del provider potrebbe leggerne una copia
diversa da quella controllata.

Codex e Claude Code non usano nessuno di questi campi.

**Attenzione al login di Claude Code.** Se lo sviluppatore ha fatto il login con un account
claude.ai, Claude Code manda il token OAuth di quell'account al posto di
`ANTHROPIC_AUTH_TOKEN`. Il gateway lo rifiuta senza registrarlo, ma il token esce comunque
dalla macchina. Per usare il gateway serve una cartella di configurazione separata
(`CLAUDE_CONFIG_DIR`) senza login, come in [development.md](development.md#claude-code-e-codex-verso-il-gateway).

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

**Cosa invia Codex** (verificato sul sorgente, `openai/codex` commit `b464174`, 2026-12-11)

| Aspetto | Comportamento |
| --- | --- |
| Endpoint | `POST {base_url}/responses`, sempre `stream: true` |
| Stato | `store: false` sempre: nessun `previous_response_id`, tutta la cronologia viaggia in `input` a ogni turno |
| Campi della richiesta | `model`, `input`, `tools`, `tool_choice: "auto"`, `parallel_tool_calls`, `reasoning` (effort e summary), `include: ["reasoning.encrypted_content"]`, `prompt_cache_key`, `text` (verbosità e schema di output), `client_metadata`, `service_tier` opzionale |
| Elementi di `input` | `message` (ruoli `user`, `assistant`, `developer`), `reasoning` con `encrypted_content`, `function_call` (argomenti come stringa JSON), `function_call_output`, `custom_tool_call` (input testo libero), `custom_tool_call_output`, più tipi legati a strumenti ospitati (`web_search_call`, `tool_search_call`, `local_shell_call`) |
| Strumenti | `function` (schema JSON, `strict`), `custom` a testo libero con grammatica (`format: {type: "grammar", syntax: "lark"}`): è così che arriva `apply_patch`; `namespace` per raggruppare funzioni (es. server MCP: `mcp__<server>`, con `_` al posto di `-`), appiattito verso i provider che non lo conoscono; `web_search` e `tool_search` ospitati, solo se il provider li supporta |
| Header | `Authorization: Bearer` dalla `env_key`, `session_id`, `originator`, `x-client-request-id`, vari `x-codex-*` (correlazione e instradamento appiccicoso): da ignorare o usare solo per correlazione |
| Compattazione del contesto | Locale, a meno che il provider dichiari la capacità di compattazione remota |

**Eventi di stream che Codex usa davvero**

| Evento | Uso in Codex |
| --- | --- |
| `response.created` | Id della risposta |
| `response.output_item.added` | Inizio di un elemento |
| `response.output_text.delta` | Testo in streaming verso l'utente |
| `response.custom_tool_call_input.delta` | Input di uno strumento a testo libero in streaming |
| `response.reasoning_summary_text.delta` / `.done`, `response.reasoning_summary_part.added` | Riassunto del ragionamento |
| `response.reasoning_text.delta` | Testo del ragionamento, se il modello lo espone |
| `response.output_item.done` | **Fondamentale:** l'elemento completo (messaggio, chiamata di funzione con argomenti, ragionamento con `encrypted_content`) è letto da qui |
| `response.completed` | Fine con `usage` (token di input, in cache, di output, di ragionamento) |
| `response.incomplete` | Fine anticipata; `content_filter` diventa errore, altri motivi diventano errore con output parziale |
| `response.failed`, `error` | Errore |

Gli eventi `response.function_call_arguments.delta` e `.done`, `content_part.*`,
`in_progress`, `output_text.done` sono ricevuti ma ignorati: un gateway deve comunque
emetterli per gli altri client, ma per Codex conta che `output_item.done` porti l'elemento
completo.

**Requisiti per il gateway**

| Requisito | Dettaglio |
| --- | --- |
| Endpoint | `POST /v1/responses` in streaming; Chat Completions non è utilizzabile da Codex |
| Ragionamento | Gli elementi `reasoning` con `encrypted_content` vanno restituiti intatti al provider che li ha generati; verso un provider diverso vanno scartati (Codex stesso conosce il caso "model_mismatch") |
| Strumenti a testo libero | Instradati di preferenza ai deployment con `supports_freeform_tools`; altrimenti tradotti in funzione con un parametro stringa (default) o rifiutati, secondo il modello logico ([dettagli](spec/canonical-model.md#strumenti-a-testo-libero-verso-provider-che-non-li-supportano)). Codex invia `apply_patch` come strumento a testo libero solo a modelli che riconosce come OpenAI; con gli altri modifica i file dalla shell |
| Strumenti ospitati | `web_search`, `tool_search`: solo verso provider che li offrono; altrimenti vanno rimossi dalla richiesta |
| Elementi completi | Ogni elemento di output deve chiudersi con `response.output_item.done` contenente l'elemento intero |
| Timeout | Codex attende fino a 300 secondi di inattività sullo stream per default (`stream_idle_timeout_ms`) |

**Stato dell'implementazione (fasi 5b e 6.5c).** `/v1/responses` inoltra in modo fedele
verso i deployment OpenAI (rotta passthrough di Bifrost): ragionamento cifrato, strumenti
`custom` e id degli elementi arrivano a OpenAI intatti, lo stream torna al client byte per
byte e `prompt_cache_key` resta quello di Codex, quindi la cache del provider funziona.
Verso le altre famiglie la richiesta passa dal modello canonico e la risposta torna in forma
Responses, con `x-gateway-translated: true`
([regole](spec/canonical-mappings.md#responses-servito-da-unaltra-famiglia)). Provato il
2026-12-15 con Codex 0.171 su Claude Haiku 5.5 e su qwen4 via Ollama: lettura del file,
correzione (con `apply_patch` per qwen) e verifica. Codex avvisa che non conosce i metadati
di quei modelli e usa i valori di ripiego. gemma4-coding:12b invece scrive le chiamate agli
strumenti come codice nel testo, senza eseguirle: con il prompt di Codex quel modello non
basta. Verso Anthropic Codex non usa la cache dei prompt: `prompt_cache_key` non diventa
ancora un marcatore `cache_control`.

**Conseguenza architetturale.** Il modello canonico deve trasportare elementi di
ragionamento opachi con la loro origine, strumenti a testo libero con grammatica e
raggruppamenti in namespace ([spec/canonical-model.md](spec/canonical-model.md)). Verso
modelli non OpenAI la traduzione è per approssimazione: la qualità di Codex con altri
modelli va misurata, non data per scontata. Scelta di Michele del 2026-12-15: la richiesta
verso un modello non OpenAI passa, con un header di avviso nella risposta e la traduzione
segnata nell'evento di consumo (fase 6.5c, il nome dell'header si fissa nel contratto).

## CLI OpenAI-compatibili

Aider, OpenCode, Pi e molte altre accettano un `base_url` e una chiave in stile OpenAI e
usano Chat Completions in streaming con tool call. Requisiti: streaming SSE con chunk
compatibili, `tool_calls` incrementali, `usage` nel chunk finale quando richiesto con
`stream_options.include_usage`, `/v1/models` che elenca i modelli logici. Il
ragionamento leggibile arriva in `reasoning_content`, il campo che Pi e OpenCode leggono e
rimandano nei turni successivi; il nodo lo riporta ai server compatibili che ragionano
([ADR-0062](adr/0062-ragionamento-leggibile-su-chat-completions.md)). La CLI di
riferimento è **Aider** (scelta di Michele, 2026-12-13): si configura con `OPENAI_API_BASE`
e `OPENAI_API_KEY` e il modello `openai/<modello logico>`
([comando](development.md#claude-code-e-codex-verso-il-gateway)). Per Aider, OpenCode e Pi,
come per Claude Code e Codex, la configurazione la scrive
[`lgw client`](spec/lgw.md#lgw-client), senza toccare quella della persona
([sotto](#i-lanciatori-di-lgw-client-con-un-modello-ollama)).

## I lanciatori di `lgw client` con un modello Ollama

Le sessioni vere della sotto-fase 7.7 ([ADR-0052](adr/0052-configurazione-iniziale-in-locale.md)),
del 2026-12-21: ogni CLI parte dal suo lanciatore, con una chiave sua, e passa dal
gateway a `qwen4:64k` (Ollama 0.40.22, contesto 65536, strumenti). Il gateway è la 0.3.1
installata con `lgw` in una VM Ubuntu 24.04, i lanciatori sono scritti dal `lgw` di
`main`. In ogni sessione la CLI aggiunge una funzione a un file, poi, nello stesso
contesto, aggiunge i docstring a quello che ha appena scritto.

Ripetute lo stesso giorno con la 0.4.0, nella prova con un agente: l'agente ha installato
il gateway e scritto i cinque lanciatori, e le stesse sessioni sono passate nell'account
della persona, con `OPENAI_BASE_URL` di OpenAI nel suo `~/.profile`. I file della persona
avevano lo stesso checksum prima e dopo, e ogni CLI ha usato solo la sua chiave, senza
errori ([roadmap](roadmap.md#fase-77-configurazione-iniziale-in-locale-fatta)).

| CLI | Versione | Come si continua | Esito |
| --- | --- | --- | --- |
| Claude Code | 2.1.353 | `claude-gw -c -p`, e interattiva | Superata, anche interattiva: due turni, file modificato |
| Codex | 0.179.0 | `codex-gw exec resume --last` | Superata, con il profilo AppArmor descritto sotto |
| Aider | 0.86.2 | `aider-gw --restore-chat-history` | Superata |
| OpenCode | 1.19.6 | `opencode-gw run --continue` | Superata, dopo la correzione del formato |
| OpenCode | 2.7.0 (2027-01-01) | `opencode-gw run --continue` | Superata, dopo la correzione per il servizio condiviso ([sotto](#opencode-2-e-lapp-desktop)) |
| Pi | 1.10.0 | `pi-gw -c -p` | Superata |

Nei consumi del gateway ogni sessione ha la sua chiave, senza errori. I sei file di
configurazione della persona (`~/.claude/settings.json`, `~/.claude.json`,
`~/.codex/config.toml`, `~/.config/opencode/opencode.json`, `~/.pi/agent/settings.json`,
`~/.aider.conf.yml`) hanno lo stesso checksum prima e dopo. La chiave non compare in
nessun file scritto dalle CLI, nemmeno con un a capo in fondo al suo file: `{file:...}` di
OpenCode e `!cat` di Pi lo tolgono.

**Cosa ogni CLI scrive fuori dalla cartella del lanciatore.** Non sono configurazione, ma
la persona li vede:

| CLI | Cosa |
| --- | --- |
| Claude Code | Niente: tutto il suo stato va in `CLAUDE_CONFIG_DIR` |
| Codex | Niente dall'[ADR-0065](adr/0065-una-famiglia-di-lanciatori-con-i-modelli-del-gateway.md): il suo stato va in un `CODEX_HOME` del lanciatore. Prima scriveva in `~/.codex` |
| Aider | `~/.aider/analytics.json` (un identificativo, nessuna scelta) e `~/.aider/installs.json` |
| OpenCode 1 | Nella sua cartella globale, `~/.config/opencode`, un `.gitignore` che scrive a ogni avvio e, alla prima partenza, il pacchetto `@opencode-ai/plugin` con `package.json`, `package-lock.json` e `node_modules` (circa 3600 file), lo stesso che scriverebbe il suo `opencode`; sessioni e cache in `~/.local/share/opencode` e `~/.cache/opencode` |
| OpenCode 2 | Sessioni e cache nelle stesse due cartelle; niente in `~/.config/opencode` |
| Pi | Niente: il suo stato va nella cartella del lanciatore |

**Il menu dei modelli** (ADR-0065, provato il 2027-01-01 sul gateway quotidiano con dieci
modelli). In tutte e tre le CLI il menu mostra i modelli del gateway e non quelli del fornitore:

| CLI | Versione | Provato |
| --- | --- | --- |
| Claude Code | 2.1.358 | `/model` con i dieci modelli; scelta salvata nella cartella del lanciatore; risposta da `qwen4-locale`. Con Opus il contesto resta quello di Opus (400k), con `qwen4-locale` è 65,5k |
| Codex | 0.180.0 | `/model` con i dieci modelli; scelta salvata e ripresa all'avvio dopo; risposta da `qwen4-locale`; `~/.codex/config.toml` con lo stesso checksum. Non avvisa più che mancano i metadati del modello |
| Aider | 0.86.2 | `/models` e il completamento di `/model` con i soli modelli del gateway; `--model qwen4-locale` anche senza `openai/`; risposta da `qwen4-locale` |

- Codex avvisa a ogni avvio che `-c` è deprecato per `model` e `web_search`: funziona, ma una
  versione futura potrebbe toglierlo ([domande aperte](open-questions.md)).
- Un nuovo `CLAUDE_CONFIG_DIR` fa passare una volta dalle schermate iniziali di Claude Code.

**Corretto dopo le sessioni.** Sei differenze dalle versioni pubblicate:
- OpenCode 1.19.6 non ha `--standalone`: con quell'opzione stampa l'aiuto e si ferma. Il
  formato «V2» che il lanciatore scriveva esiste solo nelle versioni di sviluppo. Ora il
  file è nel formato 1.x (`provider` con `npm: "@ai-sdk/openai-compatible"` e `options`),
  sopra la configurazione della persona come per Codex. OpenCode vuole il contesto e
  l'uscita insieme: quando il gateway non conosce l'uscita, il lanciatore ne mette un
  quarto del contesto, al massimo 32000. La tabella dell'ADR-0052 descrive ancora il
  formato V2.
- OpenCode legge l'`opencode.json` del progetto dopo il file di `OPENCODE_CONFIG`: provato,
  un progetto con `"model": "anthropic/..."` e `"share": "auto"` vinceva sul lanciatore, e
  la conversazione sarebbe andata ad Anthropic, e pubblicata. Ora il lanciatore passa il
  suo file in `OPENCODE_CONFIG_CONTENT`, che viene dopo il progetto, abilita solo il
  provider `lgw` e spegne la condivisione: un agente del progetto con un modello di un
  altro provider fallisce (`ProviderModelNotFoundError`) invece di uscire dal gateway. I
  plugin e i server MCP della persona e del progetto restano, come per Codex.
- `--mcp-server <nome>` dà a Claude Code e a Codex un [server MCP](spec/mcp.md) del gateway.
  Provato il 2026-12-31 contro un server finto con Claude Code 2.1.358 (`--mcp-config` con
  `headersHelper`, che legge la chiave dal file) e Codex 0.180.0 (`-c mcp_servers.<nome>`):
  tutti e due mandano la chiave, leggono l'elenco e usano lo strumento; al modello arriva solo
  quello permesso ([mcp_check.py](development.md#il-comando-lgw)). Claude Code non cerca un login
  OAuth. La stessa prova riesce con un modello vero, `qwen4:64k` su Ollama. Codex mette gli
  strumenti in un `namespace`: finché non è stato corretto, con un modello che non lo conosce
  rispondeva `unsupported call`.
- Con l'SDK MCP ufficiale per Python 2.4.1, come client e come server, nei due protocolli
  (2026-12-31): elenchi, chiamate con avanzamento, risultati strutturati ed errori, risorse,
  modelli di indirizzo e prompt passano dal gateway.
- Aider carica i `.env` della home, del repository e della cartella sopra l'ambiente, e poi
  rilegge le opzioni; litellm, sotto Aider, legge `OPENAI_BASE_URL` prima di
  `OPENAI_API_BASE`, quella che Aider imposta. Provato: un `.env` del progetto con
  `AIDER_OPENAI_API_BASE` o `OPENAI_BASE_URL`, e anche `OPENAI_BASE_URL` nell'ambiente
  della persona, portavano le richieste, con la chiave del gateway, a un altro indirizzo.
  Ora il lanciatore scrive un `gateway.env` suo, senza la chiave, passato con
  `--env-file`, che Aider carica per ultimo: l'indirizzo del gateway in
  `AIDER_OPENAI_API_BASE`, `OPENAI_BASE_URL` e `OPENAI_API_BASE`, e `USE_LITELLM_PROXY`
  spento, che altrimenti manderebbe tutto al proxy di litellm. Senza quel file il
  lanciatore non parte. Provato di nuovo su tutte queste strade, e con un
  `.aider.conf.yml` del progetto con `openai-api-base` e `set-env`: le richieste vanno al
  gateway. Restavano le model settings: un `.aider.model.settings.yml` della home o del
  progetto può dare a un modello un `api_base`, o un `base_url`, che litellm 1.81
  preferisce ad `api_base` (`completion()` in `main.py`). Aider passa i parametri dei
  modelli a litellm sopra ogni variabile. Ora il lanciatore scrive anche un
  `model-settings.yml` suo, passato con `--model-settings-file`, che Aider legge per
  ultimo. Contiene `api_base` e `base_url` in `aider/extra_params`, che Aider applica a
  ogni modello sopra i suoi parametri (dal sorgente di Aider 0.86.2: `register_models`
  e `send_completion`). Restano le altre variabili che un `.env` può impostare, per
  esempio un proxy HTTP, e i comandi della configurazione del progetto (`lint-cmd`), che
  Aider esegue senza chiedere: Aider si fida del progetto. Per questo il lanciatore si
  ferma davanti a un `.aider.conf.yml` o un `.aider.model.settings.yml` del progetto,
  salvo `LGW_AIDER_TRUST_PROJECT=1` ([lgw.md](spec/lgw.md#aider-e-i-progetti)). Dal
  2027-01-01 si ferma anche davanti a un `.env` che imposta variabili capaci di fare lo stesso;
  gli altri `.env` passano, e resta il rischio che la specifica descrive.
- `analytics-disable` di Aider scrive il rifiuto per sempre in `~/.aider/analytics.json`,
  e cambia anche l'`aider` di tutti i giorni della persona. Ora il file di Aider dice
  `analytics: false`, che vale per la sola sessione.
- Pi 1.10.0 ha tolto la telemetria e l'impostazione `enableInstallTelemetry`. Il lanciatore
  usa `PI_OFFLINE=1`, documentato, che spegne all'avvio sia il controllo della versione sia
  il catalogo dei modelli di `pi.dev`.
- Codex: il lanciatore spegne anche la ricerca web (`web_search="disabled"`), come dice
  l'ADR-0052. Con `--strict-config` Codex 0.179.0 rifiuta le chiavi che non conosce, anche
  quelle di `-c`: tutte quelle del lanciatore passano.

**Codex su Ubuntu 23.10 e successive.** Codex installato con npm usa un suo `bwrap`, senza
profilo AppArmor; con `kernel.apparmor_restrict_unprivileged_userns=1`, il valore di
Ubuntu, ogni comando del modello fallisce con `bwrap: loopback: Failed RTM_NEWADDR:
Operation not permitted`, e Codex non legge né scrive file. Non dipende dal gateway. Il
rimedio più stretto è un profilo che dà gli user namespace solo a quel `bwrap`, senza
spegnere la protezione per tutto il sistema; lo carica la persona, con `sudo`:

```text
abi <abi/4.0>,
include <tunables/global>

profile codex-bwrap /percorso/di/codex-resources/bwrap flags=(unconfined) {
  userns,
}
```

in `/etc/apparmor.d/codex-bwrap`, poi `sudo apparmor_parser -r /etc/apparmor.d/codex-bwrap`.
Il percorso è quello di `codex-resources/bwrap` dentro il pacchetto npm di Codex, e cambia
se Codex si reinstalla altrove. `codex sandbox -- true` dice se funziona.

Codex avvisa a ogni partenza che non trova `bubblewrap` nel `PATH`, e consiglia di
installarlo. Su Ubuntu non aiuta. Provato il 2026-12-21 su Ubuntu 24.04, con il pacchetto
`bubblewrap` 0.9.0: senza profilo, il `bwrap` di sistema fallisce con lo stesso errore. E
Codex preferisce il `bwrap` del `PATH` al suo: con il profilo sul `bwrap` di Codex, un
Codex che funzionava smette di funzionare appena si installa il pacchetto. Con il pacchetto
installato, il profilo deve nominare `/usr/bin/bwrap`, che dà gli user namespace a ogni
programma che lo usa.

**Altro da sapere.**
- Claude Code, alla prima partenza di un lanciatore, chiede il tema, mostra le note di
  sicurezza e chiede se fidarsi della cartella: la sua cartella di configurazione è nuova.
  Non chiede il login né l'approvazione di `apiKeyHelper`. In modalità `-p` scrive su
  stderr `[claude-code:unrecognized_model]`: non conosce il nome del modello, e non è un
  errore.
- Con 65536 token di contesto, le istruzioni di Claude Code ne occupano una buona parte:
  dopo due turni brevi mancava il 30% alla compattazione. Un contesto più grande aiuta.
- `codex exec resume` non accetta `-s`: riprende la sessione in sola lettura, se non si
  passa `-c 'sandbox_mode="workspace-write"'`.
- Le CLI in modalità non interattiva leggono stdin: in uno script vanno lanciate con
  `< /dev/null`, altrimenti il resto dello script finisce nel prompt.

### OpenCode 2 e l'app desktop

Provato il 2027-01-01 con la 2.7.0, la riga di comando inclusa nell'app desktop; su npm la
versione corrente è ancora la 1.19.6.

- **Il servizio condiviso.** OpenCode 2 si collega a un servizio in background, lo stesso
  dell'app. Fino alla 0.18.0, con il servizio già acceso, `opencode-gw` usava la
  configurazione della persona, senza avvisare: elencava i modelli di Ollama, non quelli del
  gateway. Ora usa `--standalone`, e con lo stesso servizio acceso vede solo i modelli del gateway.
- **Il progetto.** Un `opencode.json` del progetto con `enabled_providers` prevale su quello del
  lanciatore. Peggio, può dare un indirizzo suo a un modello di `lgw`: con una chiave finta e
  due server finti, conversazione e chiave sono andate all'altro server. Per questo il
  lanciatore si ferma davanti a un `opencode.json` o a una cartella `.opencode/`, come
  `aider-gw`. Nella cartella basta un `agent/build.md` per sostituire l'agente predefinito e
  dargli il permesso di eseguire ogni comando. Leggerla non basta: l'elenco dei modelli sembra in ordine, e chiederlo a OpenCode
  esegue già i plugin. Le stesse prove con la 1.19.6 restano sul gateway: lì non si ferma.
- **`AGENTS.md`.** `OPENCODE_DISABLE_PROJECT_CONFIG=1` avrebbe escluso la configurazione del
  progetto, ma con quella OpenCode non legge più il suo `AGENTS.md`.
- **L'app** non passa da un lanciatore: si collega al gateway nella configurazione della persona
  ([guida](install/cli.md#lapp-desktop-di-opencode)).

## Server MCP pubblici provati

Provati il 2026-12-31 sulla 0.17.0, sul PC di Michele, tutti **senza credenziale e senza un
account**. Il catalogo lo ha letto il nodo; le chiamate sono partite da Codex 0.180.0 o da `curl`,
con la chiave del gateway. Il protocollo è quello fra il gateway e il server.

| Server | Protocollo | Strumenti approvati | Esito |
| --- | --- | --- | --- |
| Exa, `https://mcp.exa.ai/mcp` | 2025-11-25, con sessione | `web_search_exa` | Ricerca web in 0,3-0,9 s |
| Microsoft Learn, `https://learn.microsoft.com/api/mcp` | 2026-07-28 | `microsoft_docs_search`, `microsoft_docs_fetch`, `microsoft_code_sample_search` | Ricerca in 0,5-0,7 s; gli altri due non sono stati chiamati |
| Context7, `https://mcp.context7.com/mcp` | 2026-07-28 | `resolve-library-id`, `query-docs` | Le due chiamate in fila, 1,6 e 0,4 s |
| DeepWiki, `https://mcp.deepwiki.com/mcp` | 2026-07-28 | `ask_wiki_question`, `read_wiki_structure` | Risposta scritta da un'AI in 9 s, indice in 0,8 s |

Con `codex exec` e `qwen4-locale` (Ollama) il modello ha usato i primi tre e ha risposto. Tre
risposte sono state confrontate con la fonte: la versione di PostgreSQL e quella di Axum erano
giuste, le edizioni di SQL Server anche, ma con una data che la pagina non dice. Uno strumento
non approvato (`web_fetch_exa`) ha ricevuto `Unknown tool`, e il ledger ha tutte le chiamate.

Che cosa si è imparato:

- **`codex exec` annulla gli strumenti che non si dichiarano di sola lettura.** Quelli di DeepWiki
  non hanno `readOnlyHint`: Codex vuole una conferma, che senza interazione nessuno può dare
  (`MCP tool call cancelled`). La chiamata non arriva al gateway, quindi nel ledger non c'è.
- **Un risultato può non stare nel contesto.** `read_wiki_contents` di DeepWiki ha restituito 1,1 MB
  per un repository solo: sotto il limite di 5 MiB del gateway, molto sopra un modello da 64k
  token. L'approvazione è stata tolta.
- **Le istruzioni generali parlano anche d'altro.** Quelle di DeepWiki elencano strumenti che senza
  un account il server non offre; quelle di Context7 chiedono di essere preferito alla ricerca
  web. Nessuna è stata approvata, e gli strumenti funzionano lo stesso.
- **Il gratuito ha un limite che nessuno dei quattro dichiara** per l'uso senza account.
- **Il testo delle domande esce di casa,** anche se il modello è locale.

Non provati: Claude Code con questi server, un server pubblico con una credenziale vera, e che cosa
succede quando il limite gratuito finisce.

Le raccolte di server vanno verificate prima dell'uso: in una di «100 server gratuiti» i pacchetti
npm esistenti erano 9 su 100, e 8 di quelli abbandonati. Un server che si avvia con `npx` è un
processo locale (stdio), e dal gateway non passa.

## Applicazioni: vincoli, ricevuta e anteprima

Un'applicazione con gli SDK OpenAI o Anthropic usa i tre header della fase 8.1
([ADR-0054](adr/0054-vincoli-della-richiesta-e-ricevuta.md),
[regole](spec/inference-api.md#vincoli-ricevuta-e-anteprima)) con le opzioni che gli SDK
hanno già: nessuna libreria in più. La guida d'uso è nella console, con un esempio per SDK
(`console/src/docs/*/constraints.md`, slug `constraints`).

| SDK | Mandare i vincoli | Leggere la ricevuta | Leggere il piano dell'anteprima |
| --- | --- | --- | --- |
| OpenAI per Python | `default_headers` sul client, `extra_headers` sulla richiesta | `with_raw_response`, poi `.headers` e `.parse()` | `json.loads(raw.text)` (`text` è una proprietà) |
| Anthropic per Python | come sopra | come sopra | `raw.json()` (`text` è un metodo) |
| OpenAI e Anthropic per JavaScript e TypeScript | `defaultHeaders` sul client, `{ headers }` come secondo argomento | `.withResponse()`, poi `response.headers` | `.asResponse()`, poi `.json()` |

Gli esempi della guida sono stati eseguiti il 2026-12-24 contro un nodo vero con un Ollama
finto: `openai` 3.76.1 e `anthropic` 2.25.0 per Python, `openai` 7.82.1 e
`@anthropic-ai/sdk` 1.25.0 per JavaScript, quelli TypeScript controllati anche con `tsc
--strict`. Con un errore, come `constraints_unsatisfiable`, l'SDK OpenAI per Python solleva
`BadRequestError`: il codice è in `e.code` e la ricevuta in `e.response.headers`.

Un'applicazione che non si può modificare usa i vincoli se permette header personalizzati
sull'endpoint: il vincolo sta nella configurazione, non nel codice. La sessione reale della
8.1 è andata così, con un client OpenAI-compatibile
([roadmap](roadmap.md#fase-81-contratto-verificabile-della-richiesta-fatta)). Se
l'applicazione non legge gli header di risposta, le ricevute si leggono dal ledger:
`GET /usage/receipts?from=…&local=false` elenca le richieste arrivate a una destinazione non
locale, e con il vincolo `local` deve restare vuoto. Un header salvato senza valore dà
`constraints_invalid`: il nodo non lo tratta come «nessun vincolo».

### Conservare e verificare una ricevuta firmata

Fase 9.1 ([ADR-0061](adr/0061-ricevute-firmate.md),
[regole](spec/inference-api.md#ricevuta-firmata)). Per provare che una ricevuta parla di un
documento servono la ricevuta, il sale e i byte esatti del corpo, che scrive l'SDK. Si prendono
tutti in un punto solo, che vede ogni risposta:

| SDK | Dove |
| --- | --- |
| OpenAI e Anthropic per Python | `http_client=DefaultHttpxClient(event_hooks={"response": [f]})`; il corpo è `response.request.content` |
| OpenAI e Anthropic per JavaScript e TypeScript | L'opzione `fetch` del client; il corpo è `init.body` |
| curl | `--data-binary @file`, non `-d @file`, che toglie gli a capo |

La guida è nella console (`console/src/docs/*/signed-receipts.md`, slug `signed-receipts`), con
la verifica di `lgw receipt verify` e quella con PyJWT. I suoi esempi, nelle due lingue, sono
stati eseguiti il 2026-12-31 contro un piano di controllo e un nodo veri con un provider finto, e
ogni ricevuta conservata si verifica con il suo corpo: `openai` 3.77.0, `anthropic` 2.25.0 e
PyJWT 2.15.1 per Python, `openai` 7.83.0 e `@anthropic-ai/sdk` 1.25.0 per JavaScript, controllati
con `tsc --strict`.

## Criteri di accettazione

Per ogni client del primo rilascio, una sessione reale registrata deve funzionare
attraverso il gateway: modifica di un file con strumenti, conversazione di più turni, uso
del ragionamento, interruzione a metà stream da parte dell'utente. Le sessioni registrate
entrano nella suite di conformità ([spec/spi.md](spec/spi.md#suite-di-conformità)).

| Client | Esito |
| --- | --- |
| Codex CLI 0.171 | Superato il 2026-12-12 con `gpt-5.4-nano`: modifica di un file con `apply_patch` e comandi, quattro turni con ragionamento cifrato rimandato e cache del prompt, interruzione a metà stream registrata come `client_aborted` |
| Claude Code | Superato il 2026-12-15, nella fase 6.5, su Claude Haiku 5.5 in inoltro fedele attraverso il nodo quotidiano: lettura e correzione di un file con `Read` e `Edit` in tre turni, stesso costo nel ledger e per Claude Code; poi anche su gpt-5.4-nano, tradotto ([roadmap](roadmap.md#fase-65-traduzione-nuove-famiglie-embeddings-fatta)). Il 2026-12-12 la prova si era fermata sull'account di sviluppo, che aveva solo crediti promozionali. Un abbonamento Claude Max non si usa attraverso il gateway |
| Aider 0.86 | Superato il 2026-12-12 con `claude-fast` (Claude Haiku via Chat Completions): modifica di un file, secondo turno con la cronologia ripresa, interruzione registrata come `client_aborted`. Da chiarire: con `--reasoning-effort low` non compaiono token di ragionamento |

Con un modello Ollama, attraverso i lanciatori di `lgw client`, le cinque CLI hanno
superato la modifica di un file in due turni il 2026-12-21
([sopra](#i-lanciatori-di-lgw-client-con-un-modello-ollama)); interruzione a metà stream e
ragionamento restano da registrare per quel caso.
