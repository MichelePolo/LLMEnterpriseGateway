# Specifica: mappature del modello canonico (v0.2)

Tabelle di traduzione tra il [modello canonico](canonical-model.md) e i tre dialetti di
ingresso. Legenda: **=** corrispondenza diretta, **~** approssimazione documentata,
**✗** non rappresentabile (errore `unsupported_feature` o campo scartato con avviso, secondo
le regole del modello canonico).

Riferimenti ufficiali dei dialetti:
[OpenAI Chat Completions](https://platform.openai.com/docs/api-reference/chat),
[OpenAI Responses](https://platform.openai.com/docs/api-reference/responses),
[Anthropic Messages](https://docs.anthropic.com/en/api/messages).
Il comportamento di Codex è verificato sul sorgente (vedi [clients.md](../clients.md)).
I nomi dei campi vanno ricontrollati sui riferimenti al momento di scrivere il JSON Schema.

## Richiesta

| Canonico | Chat Completions | Anthropic Messages | Responses |
| --- | --- | --- | --- |
| `model` | `model` = | `model` = | `model` = |
| `system` | messaggi `system` / `developer` estratti, in ordine ~ | `system` (stringa o blocchi) = | `instructions` + elementi `message` con ruolo `system`/`developer` ~ |
| `messages` | `messages` | `messages` | `input` (elementi) |
| `tools` | `tools[].function` | `tools` | `tools` |
| `tool_choice` | `tool_choice` = | `tool_choice` (`auto`, `any`, `tool`, `none`) = | `tool_choice` = |
| `parallel_tool_calls` | `parallel_tool_calls` = | `tool_choice.disable_parallel_tool_use` (negato) = | `parallel_tool_calls` = |
| `generation.max_output_tokens` | `max_completion_tokens` verso OpenAI e xAI, `max_tokens` verso Google e i server OpenAI-compatibili; in ingresso si accettano entrambi = | `max_tokens` = (obbligatorio) | `max_output_tokens` = |
| `generation.temperature`, `top_p` | = | = | = |
| `generation.top_k` | ✗ | `top_k` = | ✗ |
| `generation.stop` | `stop` = | `stop_sequences` = | ✗ |
| `generation.seed` | `seed` = | ✗ | ✗ |
| `generation.verbosity` | `verbosity` = verso OpenAI; ✗ con avviso verso le altre famiglie | ✗ con avviso | `text.verbosity` = |
| `generation.service_tier` | ✗ con avviso | ✗ con avviso | ✗ con avviso |
| `reasoning` | `reasoning_effort` ~ | `thinking` (`enabled` + `budget_tokens`, `adaptive`) e `output_config.effort` ~ | `reasoning.effort`, `reasoning.summary` = |
| `reasoning.include_opaque` | ✗ | implicito (firme sempre presenti) | `include: ["reasoning.encrypted_content"]` = |
| `output_format` | `response_format` = | `output_config.format` ~ ([regole](#output-strutturato)) | `text.format` = |
| `cache` | `prompt_cache_key` ~ verso OpenAI; altrove tolto senza avviso | marcatori `cache_control` sui blocchi = | `prompt_cache_key` = |
| `stream` | `stream` + `stream_options.include_usage` = | `stream` = | `stream` = |
| `client.metadata` | `metadata`, letto e non tradotto | `metadata.user_id`, letto e non tradotto | `metadata`, `client_metadata` (Codex), letti e non tradotti |
| `generation.n` | `n` = (solo verso deployment con capacità `supports_n`) | ✗ | ✗ |
| funzioni con stato | - | - | `store: true`, `previous_response_id` ✗ in v0.1 |

Tre campi di questa tabella hanno una regola propria, dalla correzione del 2026-12-25
([ADR-0058](../adr/0058-elenco-dei-campi-inoltrati-su-chat-completions.md)):

- **`service_tier`** non si traduce mai: il livello di servizio cambia il prezzo, e il
  listino conosce solo quello normale. L'avviso è `parameter_dropped` con campo
  `generation.service_tier`, verso ogni destinazione tradotta.
- **`prompt_cache_key`** cambia che cosa il provider tiene in cache, non la risposta. Dove
  non ha posto si toglie senza avviso, come i marcatori `cache_control` verso Chat
  Completions.
- **`metadata`** non cambia la risposta. Verso OpenAI serve alle risposte conservate presso
  il provider, che il gateway non chiede. Il nodo lo legge e non lo traduce, senza avviso;
  in inoltro fedele resta nel corpo.

## Ruoli e messaggi

| Canonico | Chat Completions | Anthropic Messages | Responses |
| --- | --- | --- | --- |
| `user` | `user` = | `user` = | `message` con ruolo `user` = |
| `assistant` con blocchi `text` | `assistant.content` = | `assistant` = | `message` con ruolo `assistant` = |
| `assistant` con `tool_use` | `assistant.tool_calls[]` = | blocco `tool_use` = | elemento `function_call` o `custom_tool_call` separato = |
| `assistant` con `reasoning` | `reasoning_content`, solo il ragionamento leggibile ([sotto](#ragionamento-su-chat-completions)) ~ | blocco `thinking` (+ `signature`) = | elemento `reasoning` (+ `encrypted_content`) = |
| `tool` con `tool_result` | un messaggio `tool` per risultato (`tool_call_id`) = | blocchi `tool_result` in un messaggio `user` = | elemento `function_call_output` o `custom_tool_call_output` = |

Regole di raggruppamento:

- **Responses → canonico:** gli elementi consecutivi `reasoning`, `message` di ruolo
  `assistant` e `*_call` si fondono in un unico messaggio `assistant`, mantenendo l'ordine.
  Gli elementi `*_call_output` consecutivi formano un messaggio `tool`.
- **Canonico → Anthropic:** un messaggio `tool` si fonde con il messaggio `user` successivo
  (o diventa un messaggio `user`), perché Anthropic richiede l'alternanza dei ruoli.
- **Canonico → Chat:** un messaggio `tool` con N risultati diventa N messaggi `tool`.
- **Anthropic → canonico:** i blocchi `tool_result` di un messaggio `user` diventano un
  messaggio `tool`, nell'ordine in cui compaiono; il resto del messaggio resta `user`.
  I messaggi con ruolo `system` dentro `messages`, che Claude Code invia anche se l'API
  pubblica non li prevede, si aggiungono al prompt di sistema. In inoltro fedele il
  provider riceve comunque il corpo originale.

## Blocchi di contenuto

| Canonico | Chat Completions | Anthropic Messages | Responses |
| --- | --- | --- | --- |
| `text` | parte `text` o stringa = | `text` = | `input_text` / `output_text` = |
| `text.citations` | ✗ | `citations` = | `annotations` ~ |
| `image` | parte `image_url` = | `image` (base64, url, file) = | `input_image` = |
| `document` | parte `file` ~ | `document` = | `input_file` = |
| `tool_use` (`kind = json`) | `tool_calls[].function.arguments` (stringa) = | `tool_use.input` (oggetto) ~ ricostruzione di `raw` | `function_call.arguments` (stringa) = |
| `tool_use` (`kind = text`) | funzione con parametro `input` ~ | strumento con parametro `input` ~ | `custom_tool_call.input` = |
| `tool_result` | `tool` message `content` = | `tool_result` (+ `is_error`) = | `*_call_output.output` (testo o elementi) = |
| `reasoning` | `reasoning_content` ~ (solo il testo; firma e parte cifrata ✗) | `thinking` = | `reasoning` (`summary`, `content`) = |
| `redacted_reasoning` | ✗ | `redacted_thinking` = | ✗ (scartato) |
| `hosted_tool_call` / `_result` | ✗ | `server_tool_use`, risultati dei tool server = | `web_search_call`, `tool_search_call`, `local_shell_call` = |
| `refusal` | `refusal` = | testo + `stop_reason: refusal` ~ | parte `refusal` = |

Nota su `tool_use.input` verso Anthropic: Anthropic riceve e restituisce un oggetto JSON,
non una stringa. Il canonico conserva `raw` come serializzazione compatta del valore; la
cache dei prompt di Anthropic non dipende dalla forma testuale, quindi non ci sono perdite.

## Definizioni di strumenti

| Canonico | Chat Completions | Anthropic Messages | Responses |
| --- | --- | --- | --- |
| `function` | `{type: function, function: {name, description, parameters, strict}}` = | `{name, description, input_schema, strict}` = | `{type: function, name, description, parameters, strict}` = |
| `freeform` | funzione con parametro stringa ~ (solo con `freeform_fallback = translate`) | strumento con parametro stringa ~ (idem) | `{type: custom, format: {type: grammar, syntax, definition}}` = |
| `namespace` | nome appiattito `namespace__name` ~ | nome appiattito ~ | `{type: namespace, ...}` = |
| `hosted` | ✗ (tolto con avviso) | strumenti server di Anthropic =; quelli di altre famiglie tolti con avviso | `web_search`, `tool_search` = |
| `defer_loading` | ✗ | `defer_loading` = (con il relativo header beta) | `defer_loading` = (solo con `tool_search` di OpenAI; senza, caricati subito ~) |
| `cache` | ✗ | `cache_control` = | ✗ |

Il nome appiattito vale ovunque lo legga il provider: definizioni, chiamate dei turni passati e
`tool_choice`. Quando il provider chiama lo strumento, la risposta canonica riprende nome e
`namespace` del client, e `function_call` porta il campo `namespace`. Codex mette ogni server MCP
in un gruppo `mcp__<server>`: il nome appiattito è lo stesso che usa Claude Code. Un nome che la
richiesta non dichiara resta com'è.

## Eventi di stream

| Canonico | Chat Completions (chunk) | Anthropic Messages (SSE) | Responses (SSE) |
| --- | --- | --- | --- |
| `response_start` | primo chunk con `role: assistant` | `message_start` | `response.created`, `response.in_progress` |
| `block_start` testo | (implicito) | `content_block_start` `text` | `response.output_item.added` (`message`), `response.content_part.added` |
| `text_delta` | `delta.content` | `content_block_delta` `text_delta` | `response.output_text.delta` |
| `block_start` strumento | primo `delta.tool_calls[i]` con `id` e `name` | `content_block_start` `tool_use` | `response.output_item.added` (`function_call` / `custom_tool_call`) |
| `tool_input_delta` | `delta.tool_calls[i].function.arguments` | `content_block_delta` `input_json_delta` | `response.function_call_arguments.delta` / `response.custom_tool_call_input.delta` |
| `block_start` ragionamento | (implicito) | `content_block_start` `thinking` | `response.output_item.added` (`reasoning`) |
| `reasoning_delta` | `delta.reasoning_content` | `content_block_delta` `thinking_delta` | `response.reasoning_text.delta` |
| `reasoning_summary_delta` | `delta.reasoning_content` | - | `response.reasoning_summary_part.added`, `response.reasoning_summary_text.delta` |
| `opaque_delta` | - | `content_block_delta` `signature_delta` | (dentro l'elemento finale) |
| `block_end` | (implicito) | `content_block_stop` | `response.*.done` + **`response.output_item.done` con l'elemento completo** |
| `usage` | chunk finale con `usage` (se `include_usage`) | `message_start.usage`, `message_delta.usage` | `response.completed.usage` |
| `keepalive` | commento SSE | `ping` | commento SSE |
| `choice_end` | chunk con `choices[i].finish_reason` | `message_delta` (`stop_reason`) | `response.completed` o `response.incomplete` |
| `response_end` | `data: [DONE]` dopo l'ultimo `finish_reason` | `message_delta` (`stop_reason`) + `message_stop` | `response.completed` o `response.incomplete` |
| `error` | errore HTTP o chunk di errore | evento `error` | `response.failed` o `error` |

Per ricostruire `block_end` con il blocco completo, l'adattatore di ingresso accumula i delta
di ciascun blocco mentre li inoltra: è memoria proporzionale al singolo blocco, non buffering
della risposta.

Con `n > 1` (solo Chat Completions) ogni chunk porta `choices[i].index`, che corrisponde al
campo `choice` degli eventi canonici.

## Output strutturato

Il formato JSON con schema esiste in tutti e tre i dialetti, con forme diverse: Chat
Completions `response_format`, Responses `text.format`, Messages `output_config.format`
(caso [08](../../spec/fixtures/canonical/0.2/08-structured-output/)).

- **Da Messages.** `output_config.format` con `type: json_schema` diventa `output_format`
  di tipo `json_schema`, con `name` = `output` (Messages non ha un nome, Chat e Responses
  lo vogliono) e `strict` vero, perché Anthropic rispetta sempre lo schema. Un altro `type`
  risponde `unsupported_feature` su `output_config.format`; un `json_schema` senza
  `schema` risponde `invalid_request`. Verso OpenAI uno schema che non segue le regole di
  `strict` (ogni proprietà in `required`, `additionalProperties: false`) torna come errore
  del provider: meglio di un JSON che non rispetta lo schema.
- **Verso Anthropic.** `json_schema` diventa `output_config.format` con il solo `schema`:
  `name` e `strict` in Messages non esistono, e Anthropic applica comunque lo schema. Anche
  Anthropic ha le sue regole sugli schemi (per esempio `additionalProperties: false` su
  ogni oggetto, niente schemi ricorsivi): uno schema fuori regola torna come errore del
  provider. `json_object`, JSON senza schema, in Messages non ha un equivalente e risponde
  `unsupported_feature`.
- **In inoltro fedele** il campo arriva ad Anthropic intatto.

## Ragionamento su Chat Completions

Chat Completions di OpenAI non ha un campo per il ragionamento. Il nodo usa
`reasoning_content`, la forma dei server compatibili (DeepSeek, Kimi, vLLM, llama.cpp), nei
due sensi ([ADR-0062](../adr/0062-ragionamento-leggibile-su-chat-completions.md)):

- **Verso il client.** `message.reasoning_content` porta il testo dei blocchi `reasoning`
  della scelta (`text` o, se manca, le parti di `summary`); nello stream lo portano i
  `delta.reasoning_content` di `reasoning_delta` e `reasoning_summary_delta`. Il testo di
  un ragionamento firmato di Anthropic va al client, la firma no.
- **Dal client.** Sui messaggi `assistant` una stringa non vuota diventa un blocco
  `reasoning` senza parte opaca, primo del messaggio. `""` e `null` non lasciano blocchi;
  un altro tipo dà 400 con il campo.
- **Verso il provider.** Il messaggio `assistant` riporta il ragionamento senza parte opaca
  solo dall'adattatore OpenAI-compatibile e solo verso un deployment con la capacità
  `reasoning`. Lo stesso testo va in `reasoning_content` e in `reasoning`, il solo nome che
  Ollama legge. Il nodo non sa quale modello l'ha prodotto e lo passa comunque. Le rotte di Bifrost non lo portano, senza
  avviso. Il ragionamento cifrato o firmato si scarta con `opaque_reasoning_dropped`, come
  prima.
- **Messages e Responses tradotti** non cambiano: il ragionamento di un'altra famiglia non
  arriva al client (sezioni sotto).

## Messages servito da un'altra famiglia

Quando il deployment scelto non è Anthropic, una richiesta Messages non va in inoltro
fedele: passa dal modello canonico all'adattatore del deployment (per esempio Chat
Completions verso Ollama) e la risposta torna al client in forma Messages, con le tabelle di
questa pagina. Nella stessa rotta i due modi convivono: il fallback prima del primo byte
passa da un deployment Anthropic in inoltro fedele a uno tradotto e viceversa. Regole
proprie della traduzione:

- **Identità.** `id` è `msg_` seguito dall'id della richiesta del gateway; `model` è il
  modello logico chiesto dal client, come per gli altri dialetti.
- **Ragionamento.** Non arriva al client. Un blocco `thinking` porta una firma di
  Anthropic e Claude Code lo rimanda nei turni successivi: se uno di quei turni va in
  inoltro fedele verso Anthropic, una firma assente o non valida fa rifiutare tutta la
  richiesta. Il ragionamento di un altro provider resta quindi nel consumo (è compreso in
  `output_tokens`) ma non si mostra. Nella direzione opposta il ragionamento firmato che il
  client rimanda si scarta con avviso, come già fa l'uscita verso Chat Completions.
- **Argomenti degli strumenti.** Il blocco `tool_use` porta `input` come oggetto JSON. In
  streaming gli argomenti si accumulano e partono in un solo `input_json_delta` alla chiusura
  del blocco, già controllati: un modello piccolo può scrivere JSON non valido, e il client
  fallirebbe sul turno invece di rimandare l'errore al modello. Un argomento non valido, o
  che non è un oggetto, diventa `{}` con avviso nel log.
- **Motivi di arresto.** Con almeno un blocco `tool_use` il motivo è `tool_use`, anche quando
  il server dice `stop` (Ollama lo fa). `content_filter`, che Messages non ha, diventa
  `refusal` ~.
- **Usage.** I server Chat Completions danno i token solo alla fine dello stream:
  `message_start` porta zeri e `message_delta.usage` porta il conteggio completo (ingresso,
  cache e uscita), che l'SDK di Anthropic sostituisce a quello iniziale.
- **Cosa si perde verso Chat Completions.** I marcatori `cache_control`; le parti non
  testuali dei `tool_result` (immagini lette da uno strumento); `top_k`, con avviso. Gli
  strumenti server di Anthropic (per esempio `web_search`) si tolgono dalla richiesta con
  l'avviso `hosted_tool_removed`, come le loro chiamate passate.
- **Conteggio dei token.** `/v1/messages/count_tokens` segue il primo deployment della rotta:
  inoltro fedele se è Anthropic, altrimenti la stima del metering con
  `x-gateway-token-count: estimated` ([inference-api.md](inference-api.md#conteggio-dei-token)).
- **Avviso.** La risposta porta `x-gateway-translated: true`
  ([inference-api.md](inference-api.md#header-di-risposta)) e l'evento di consumo
  `translated: true`, contato nei Consumi.

## Responses servito da un'altra famiglia

Quando il deployment scelto non è OpenAI, una richiesta Responses segue la stessa strada di
Messages: passa dal modello canonico all'adattatore del deployment (Anthropic via Bifrost,
Ollama e gli altri server compatibili con l'adattatore nativo) e la risposta torna al client
in forma Responses, con le tabelle di questa pagina. Il fallback prima del primo byte passa
tra inoltro fedele e traduzione nei due sensi. Regole proprie della traduzione:

- **Identità.** `id` è `resp_` seguito dall'id della richiesta del gateway. Ogni elemento
  di output ha come id un prefisso (`msg` per i messaggi, `fc` per le chiamate di funzione,
  `ctc` per quelle a testo libero), l'id della richiesta e la sua posizione nell'output.
  `model` è il modello logico chiesto dal client; `created_at` è l'inizio della risposta in
  secondi.
- **Ragionamento.** Non arriva al client, come per Messages: i token restano nel consumo
  (`output_tokens_details.reasoning_tokens` quando il provider li dà). Il ragionamento
  cifrato che Codex rimanda è di OpenAI e verso un altro provider si scarta con avviso
  (caso 07).
- **Strumenti.** Una chiamata `kind = json` diventa un elemento `function_call` con gli
  `arguments` come li ha scritti il modello, senza controllarli: Responses li porta come
  stringa e Codex rimanda l'errore di lettura al modello. Una chiamata `kind = text` diventa
  `custom_tool_call` con il suo `input`: è il caso di `apply_patch`, tradotto in funzione
  con un parametro `input` verso Anthropic e Chat Completions e qui ricomposto. In streaming
  gli argomenti partono in un solo `.delta` alla chiusura dell'elemento, seguito da `.done`
  e da `response.output_item.done` con l'elemento completo: la ricomposizione di uno
  strumento a testo libero si può fare solo a blocco chiuso.
- **Motivi di arresto.** Come nella tabella sotto: `completed` anche con chiamate a
  strumenti; `max_tokens` e `content_filter` diventano `incomplete` con
  `incomplete_details.reason` (`max_output_tokens`, `content_filter`); `context_exceeded`
  diventa `failed` con il codice `context_length_exceeded`. Un blocco `refusal` è una parte
  `refusal` del messaggio.
- **Usage.** `response.completed` porta il conteggio completo: `input_tokens` comprende i
  token in cache (letti e scritti), con `input_tokens_details.cached_tokens`;
  `output_tokens`, `output_tokens_details.reasoning_tokens` e `total_tokens`.
- **Strumenti ospitati.** Quelli di OpenAI che Codex dichiara (per esempio `web_search`)
  si tolgono dalla richiesta con l'avviso `hosted_tool_removed`: il deployment non li
  esegue, e rifiutare tutta la richiesta fermerebbe Codex al primo turno
  ([clients.md](../clients.md#openai-codex-cli)). Se non resta nessuno strumento si tolgono
  anche `tool_choice` e `parallel_tool_calls`, che i provider rifiutano senza strumenti.
- **Errori a stream iniziato.** Un errore dopo il primo byte chiude lo stream con
  `response.failed`, che porta in `error` il codice del gateway (`invalid_prompt` per un
  [guardrail](guardrails.md#la-risposta)) e il messaggio; prima del
  primo byte valgono gli errori HTTP di sempre.
- **Avviso.** La risposta porta `x-gateway-translated: true`
  ([inference-api.md](inference-api.md#header-di-risposta)) e l'evento di consumo
  `translated: true`, contato nei Consumi.

## Responses verso OpenAI

Una richiesta tradotta verso OpenAI va su Chat Completions, tranne quando chiede il
ragionamento insieme a strumenti funzione: OpenAI rifiuta la coppia su quella rotta, e
l'adattatore Bifrost usa Responses ([regola 11](bifrost.md#regole-per-ladattatore-bifrost)).
Succede per esempio con Claude Code su `gpt-5.4-nano`. L'uscita segue le tabelle di questa
pagina, con queste regole proprie:

- **Senza stato.** Sempre `store: false`, con tutta la cronologia in `input` a ogni turno.
  Gli elementi della cronologia non portano `id`: con `store: false` non indicherebbero
  nulla.
- **Ragionamento.** Si chiede con `reasoning.effort` (più `summary` se il client lo chiede).
  Il ragionamento cifrato (`include`) non si chiede mai: il client di una risposta tradotta
  non lo vede e non potrebbe rimandarlo. Il ragionamento nella cronologia resta fuori,
  come sulle rotte Chat Completions di Bifrost: quello firmato da un altro provider con l'avviso
  `opaque_reasoning_dropped`, quello leggibile senza avviso. Nella risposta un riassunto
  diventa un blocco `reasoning`; un elemento di ragionamento vuoto non lascia blocchi.
- **Strumenti.** `strict` è sempre esplicito, `false` se il client non lo dice: Responses lo
  considera `true` quando manca e rifiuterebbe gli schemi scritti senza i vincoli della
  modalità rigorosa, come quelli di Claude Code. Gli strumenti con `namespace` si
  raggruppano in un elemento `namespace`. Gli strumenti ospitati di OpenAI passano come li
  ha scritti il client; quelli di altre famiglie si tolgono con `hosted_tool_removed`.
  `defer_loading` passa solo se la richiesta porta anche `tool_search` di OpenAI, che
  OpenAI esige per gli strumenti differiti; altrimenti quegli strumenti si caricano subito,
  con un solo avviso `feature_approximated`. Claude Code ne differisce alcuni: senza questa
  regola OpenAI rifiuterebbe la richiesta.
- **Risultati degli strumenti.** Testo semplice se sono solo testo; altrimenti parti
  `input_text`, `input_image` e `input_file`, così un'immagine letta da uno strumento
  arriva al modello.
- **Parametri.** Con il ragionamento `temperature` e `top_p` si tolgono con
  `parameter_dropped`, perché i modelli di ragionamento di OpenAI li rifiutano. `stop`,
  `seed`, `top_k` e le penalità non esistono in Responses e si tolgono con lo stesso avviso.
  Con `n > 1` la richiesta resta su Chat Completions.
- **Ritorno.** Risposta e stream tornano canonici con le tabelle sopra. `usage` viene da
  `response.completed`. `response.incomplete` dà `max_tokens` o `content_filter`;
  `response.failed` dà un errore, `context_exceeded` per `context_length_exceeded`. Un
  elemento che arriva intero in `response.output_item.done`, senza delta, si emette in un
  solo passo.

## Chat Completions verso xAI e Google

xAI e Google si raggiungono dalla rotta unificata di Bifrost, con la traduzione in Chat
Completions di questa pagina ([regola 12](bifrost.md#regole-per-ladattatore-bifrost)).
Le differenze:

- **Parametri tolti.** Verso xAI `presence_penalty` e `frequency_penalty`, e `stop` quando
  il deployment ha la capacità `reasoning`: xAI li rifiuta con 400. Verso Google `seed` e
  `parallel_tool_calls: false`, che Bifrost perderebbe senza dirlo. Tutti con
  `parameter_dropped`.
- **Sforzo di ragionamento.** Verso xAI `minimal` diventa `low`, il livello più basso che
  conosce. Verso Google Bifrost traduce `reasoning_effort` in `thinkingLevel` (Gemini 3) o
  `thinkingBudget` (Gemini 2.5); con un nome di modello che non riconosce lo perde.
- **Più risposte.** Verso Google `n > 1` si rifiuta con `unsupported_feature`: Gemini 3.5
  rifiuta più candidati, e dove li accetta Bifrost ne restituisce uno.
- **Ragionamento nella risposta.** Il testo viene da `reasoning`, da `reasoning_content` o,
  se mancano, dai `reasoning_details` di tipo `reasoning.text` (Gemini). La firma di Gemini
  non diventa ragionamento cifrato: viaggia nell'id della chiamata, che il client rimanda
  com'è, e Bifrost la rimette al suo posto.
- **Errori.** Bifrost mette l'errore di xAI, come testo, dentro il proprio: l'adattatore
  ne estrae messaggio e codice.

## Motivi di arresto

| Canonico | Chat Completions | Anthropic Messages | Responses |
| --- | --- | --- | --- |
| `end_turn` | `stop` | `end_turn` | `completed` |
| `max_tokens` | `length` | `max_tokens` | `incomplete` (`max_output_tokens`) |
| `stop_sequence` | `stop` | `stop_sequence` | ✗ |
| `tool_use` | `tool_calls` | `tool_use` | `completed` con elementi di chiamata |
| `pause` | ✗ (si chiude come `stop`) | `pause_turn` | ✗ |
| `refusal` | `stop` + `refusal` | `refusal` | `completed` con parte `refusal` |
| `content_filter` | `content_filter` | `refusal` ~ | `incomplete` (`content_filter`) |
| `context_exceeded` | errore | `model_context_window_exceeded` | errore |

## Usage

| Canonico | Chat Completions | Anthropic Messages | Responses |
| --- | --- | --- | --- |
| `input_tokens` | `prompt_tokens` − `prompt_tokens_details.cached_tokens` | `input_tokens` | `input_tokens` − `input_tokens_details.cached_tokens` |
| `cache_read_tokens` | `prompt_tokens_details.cached_tokens` | `cache_read_input_tokens` | `input_tokens_details.cached_tokens` |
| `cache_write_tokens` | ✗ (0) | `cache_creation_input_tokens` (con dettaglio per durata) | `input_tokens_details.cache_write_tokens`, se presente (sottratto da `input_tokens`) |
| `output_tokens` | `completion_tokens`, più `completion_tokens_details.reasoning_tokens` quando ne è escluso | `output_tokens` | `output_tokens` |
| `reasoning_tokens` | `completion_tokens_details.reasoning_tokens` | ✗ (compresi in `output_tokens`) | `output_tokens_details.reasoning_tokens` |

Su Chat Completions quasi tutti i server contano il ragionamento dentro `completion_tokens`.
Grok di xAI, anche servito da Azure AI Foundry, lo lascia fuori e lo conta solo in
`total_tokens`. Quando `total_tokens` è la somma di `prompt_tokens`, `completion_tokens` e
`reasoning_tokens`, il ragionamento era escluso e si risomma a `output_tokens`. Senza
`total_tokens`, o con un totale diverso, `completion_tokens` resta com'è. Verso un client
Chat Completions `completion_tokens` esce quindi ragionamento compreso.

Verso il client si ricostruisce il formato del suo dialetto (ad esempio si risommano i token
in cache dentro `prompt_tokens` per Chat Completions). Il metering usa sempre i campi
canonici.

## Errori

| Categoria canonica | HTTP | Chat Completions `error.type` | Anthropic `error.type` | Responses | `error.code`, in ogni dialetto |
| --- | --- | --- | --- | --- | --- |
| `authentication` | 401 | `invalid_request_error` | `authentication_error` | come Chat | `invalid_api_key` |
| `permission` | 403 | `permission_error` | `permission_error` | come Chat | `permission_denied` |
| `not_found` | 404 | `invalid_request_error` | `not_found_error` | come Chat | `model_not_found` |
| `invalid_request` | 400 | `invalid_request_error` | `invalid_request_error` | come Chat | `invalid_request` |
| `unsupported_feature` | 400 | `invalid_request_error` | `invalid_request_error` | come Chat | `unsupported_feature` |
| `context_exceeded` | 400 | `invalid_request_error` | `invalid_request_error` | come Chat | `context_length_exceeded` |
| `content_filter` | 400 | `invalid_request_error` | `invalid_request_error` | come Chat | `content_filter` |
| `rate_limited` | 429 | `rate_limit_error` | `rate_limit_error` | come Chat | `rate_limit_exceeded` |
| `quota_exceeded` | 429 | `rate_limit_error` | `rate_limit_error` | come Chat | `insufficient_quota` |
| `provider_overloaded` | 529 (Anthropic) o 503 | `server_error` | `overloaded_error` | come Chat | `provider_overloaded` |
| `provider_error` | 502 | `server_error` | `api_error` | come Chat | `provider_error` |
| `timeout` | 504 | `server_error` | `api_error` | come Chat | `timeout` |
| `internal` | 500 | `server_error` | `api_error` | come Chat | `internal_error` |

Un corpo oltre il limite di dimensione riceve `413` con il codice `request_too_large`.
I vincoli della richiesta hanno due codici propri, nella categoria `invalid_request` con
`400`: `constraints_invalid` per un header `x-gateway-constraints` che non si legge, e
`constraints_unsatisfiable` quando i vincoli tolgono ogni destinazione
([inference-api.md](inference-api.md#vincoli-della-richiesta)). Il codice viaggia nel campo
`code` dell'errore canonico, che vince su quello della categoria. Allo stesso modo un
[guardrail](guardrails.md) che blocca (fase 9.2) dà `guardrail_blocked`, nella categoria
`content_filter`, con `400` e non ritentabile. In uno stream già iniziato l'evento d'errore
di ogni dialetto porta lo stesso `code`, tranne in Responses: lì un guardrail chiude con
`response.failed` e il codice `invalid_prompt`, uno di quelli di OpenAI, anche nell'inoltro
fedele ([perché](guardrails.md#la-risposta)). Quello di Messages, che nelle API di Anthropic non ha
`code`, lo aggiunge solo per i codici propri del gateway.
Alcuni codici seguono quelli di OpenAI (`rate_limit_exceeded`, `context_length_exceeded`),
così i client OpenAI li riconoscono.

In modalità di inoltro fedele il corpo dell'errore del provider dovrebbe arrivare al client
senza modifiche, come richiesto da Claude Code. Oggi il gateway conserva stato HTTP e tipo
dell'errore ma riscrive il messaggio ([clients.md](../clients.md#claude-code)).

## Embedding

Un solo dialetto, `POST /v1/embeddings` di OpenAI ([modello canonico](canonical-model.md#embedding)).
OpenAI, Ollama e vLLM parlano lo stesso formato, quindi verso il provider la richiesta
cambia poco: il nome del modello e la codifica dei vettori.

| Canonico | Dal client | Verso il provider |
| --- | --- | --- |
| `model` | `model` = (modello logico) | `model` = modello del provider del deployment |
| `inputs` di tipo `text` | `input`, stringa o lista di stringhe = | `input`, sempre lista di stringhe |
| `inputs` di tipo `tokens` | `input`, lista di interi o lista di liste = | `input`, lista di liste di interi, invariata |
| `dimensions` | `dimensions` = | `dimensions` = |
| `encoding` | `encoding_format` = (assente vale `float`) | `encoding_format: base64`, sempre |
| - | `user` | Ignorato, come in Chat Completions |

Una richiesta OpenAI non mescola testi e token, quindi un misto non arriva mai al provider.
Gli SDK di OpenAI chiedono `base64` quando il programma non sceglie la codifica.

| Canonico | Verso il client | Dal provider |
| --- | --- | --- |
| `embeddings[].index` | `data[].index` = | `data[].index` = |
| `embeddings[].vector` | `data[].embedding`: numeri, oppure base64 di float32 little-endian se il client l'ha chiesto | `data[].embedding` in base64, decodificato, o numeri |
| `model` | `model` = modello logico | Ignorato |
| `usage.input_tokens` | `usage.prompt_tokens` e `usage.total_tokens` | `usage.prompt_tokens` |

Comportamento di Ollama 0.40.22, verificato il 2026-12-16 con `nomic-embed-text` e
`all-minilm`:

| Richiesta | Risposta di Ollama |
| --- | --- |
| Stringa o lista di stringhe | Vettori nello stesso ordine, con `usage.prompt_tokens` |
| Token (lista di interi o di liste) | 400 `invalid input type` |
| `encoding_format: base64` | Base64 di float32 little-endian |
| `dimensions` | Taglia il vettore alla lunghezza chiesta, anche per un modello non addestrato a farlo (`all-minilm`): la qualità del risultato è responsabilità di chi configura |
| Lista vuota | 400 `invalid input` |
| Modello di chat | Errore `This server does not support embeddings` |

OpenAI tramite Bifrost, verificato il 2026-12-16 con `text-embedding-3-small` sulla rotta
`/openai_passthrough/v1/embeddings`: accetta token, `base64` e `dimensions`, e restituisce
`usage.prompt_tokens`. vLLM non è ancora provato con un server vero; dalla sua documentazione accetta
token, `base64` e, solo per i modelli che lo prevedono, `dimensions`.

Gli errori seguono la tabella di Chat Completions ([Errori](#errori)).

## Casi di round-trip

| Caso | Dialetti |
| --- | --- |
| Testo semplice, non streaming e streaming | tutti |
| Prompt di sistema in blocchi con marcatori di cache | Messages |
| Più tool call parallele con risultati, anche con errore | tutti |
| Strumento a testo libero (`apply_patch` di Codex) | Responses, e tradotto verso Messages e Chat |
| Ragionamento con firma o contenuto cifrato restituito al turno successivo | Messages, Responses |
| Cambio di provider a metà conversazione (scarto della parte opaca) | Responses → Messages |
| Output strutturato con schema | tutti |
| `n = 3` in streaming su un deployment che lo supporta; `n = 3` su una rotta che non lo consente (errore) | Chat Completions |
| Interruzione del client a metà stream | tutti |
| `pause_turn` e ripresa | Messages |
| Embedding di due testi in base64 con `dimensions`; ingresso a token; modello logico senza deployment di embedding (errore) | Embeddings |
| Sessione registrata reale di Claude Code e di Codex | Messages, Responses |
