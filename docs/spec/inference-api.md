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
| `POST /mcp/{server}` | MCP (JSON-RPC) | SSE con `progressToken` | Server MCP registrati, con gli elementi approvati ([mcp.md](mcp.md)). Fase 9.3, in corso |

Dopo: funzioni con stato di Responses (`store=true`, `previous_response_id` su risposte
salvate, `GET`/`DELETE /v1/responses/{id}`), endpoint audio, immagini, rerank.

Requisiti dei singoli client (header da inoltrare, streaming, alias): [clients.md](../clients.md).

## Autenticazione

- `Authorization: Bearer <chiave>` (stile OpenAI) e `x-api-key: <chiave>` (stile
  Anthropic), entrambi accettati su tutti gli endpoint.
- Il token della chat della console (`Authorization: Bearer <token>`), solo su
  `GET /v1/models` e `POST /v1/messages` ([sotto](#token-della-chat)). Sugli altri
  endpoint vale come una chiave sbagliata.
- Il routing guarda solo il percorso: query string come `?beta=true` (inviata da Claude
  Code) non cambiano l'endpoint.
- Formato della chiave, prefisso e hashing: vedi [security.md](../security.md).

## Limite delle richieste

Il corpo di una richiesta d'inferenza può essere al massimo di **32 MiB** (33.554.432 byte),
come nell'API Messages di Anthropic, su tutti gli endpoint e con qualunque credenziale
([ADR-0036](../adr/0036-chat-nella-console.md)). Oltre, il nodo risponde `413` nel formato
del dialetto chiamato, con `request_too_large`, senza chiamare nessun provider. Prima il
limite era quello predefinito di Axum, 2 MB, e non era scritto da nessuna parte: bastava
un'immagine grande da una CLI di coding per superarlo.

## Limiti delle risposte dei provider

Anche quello che arriva dal provider ha un limite. Un nodo serve organizzazioni diverse, e
il provider di una non deve poter riempire la memoria del nodo, o tenerne occupata la CPU,
a spese di tutte:

- una risposta letta intera (non in streaming) è al massimo di **64 MiB**, il doppio del
  limite delle richieste, per lasciare spazio agli embeddings in batch. La lunghezza
  annunciata si controlla prima di leggere, i byte mentre arrivano;
- in uno stream, un singolo evento SSE è al massimo di **16 MiB**, senza contare i fine
  riga. Il conto riparte a ogni evento: uno stream lungo va bene finché i suoi eventi sono
  normali. Il nodo legge lo stream una riga alla volta, guardando ogni byte una volta sola,
  anche quando un evento arriva a pezzi minuscoli;
- di un corpo d'errore si leggono solo i primi 64 KiB, entro il tempo del primo byte.

Oltre, il nodo smette di leggere e risponde con l'errore del dialetto: `provider_error`,
non ripetibile, perché il provider può aver già addebitato la richiesta, quindi il router
non passa al bersaglio successivo. In uno stream già iniziato l'errore arriva come ultimo
evento. I limiti valgono nella modalità tradotta e in quella fedele.

## Token della chat

La chat della console ([ADR-0036](../adr/0036-chat-nella-console.md)) chiama il nodo
direttamente dal browser, con un token breve al posto di una chiave. La console lo chiede
all'Admin API (`POST /organizations/{org_id}/chat-tokens`,
[admin-api.md](admin-api.md#chat-della-console)) e lo tiene solo in memoria.

**Com'è fatto.** Un JWT (RFC 7519) in serializzazione compatta, firmato EdDSA su Ed25519
(RFC 8037) dal piano di controllo. Contratto:
[token.schema.json](../../spec/schemas/chat/0.1/token.schema.json); implementazione di
riferimento: [chat_token.py](../../spec/tools/chat_token.py).

- Header esattamente `{"alg": "EdDSA", "typ": "lgw-chat+jwt", "kid": <id della chiave>}`.
- Claims esattamente `iss` (l'URL pubblico del piano di controllo), `aud`
  (`lgw-inference`), `sub` (l'utente), `org`, `prj`, `iat`, `exp`, `jti`. Nient'altro.
- Durata al massimo 15 minuti.

**Verifica sul nodo.** Senza chiamare nessuno, con lo snapshot in memoria
([configuration.md](configuration.md#chiavi-dei-token-della-chat)). Il token vale solo se
tutte queste condizioni sono vere; l'ordine decide quale motivo finisce nel log:

| # | Condizione | Motivo nel log |
| --- | --- | --- |
| 1 | Tre parti base64url che si decodificano in JSON (header e claims) e in byte (firma) | `malformed` |
| 2 | Header esattamente come sopra | `header` |
| 3 | `kid` tra le chiavi dello snapshot (`installation.chat.token_keys`) | `unknown_key` |
| 4 | Firma valida con quella chiave | `signature` |
| 5 | Claims validi per lo schema | `claims` |
| 6 | `iss` uguale a `installation.chat.issuer` | `issuer` |
| 7 | `aud` uguale a `lgw-inference` | `audience` |
| 8 | `iat` non oltre 30 secondi nel futuro | `not_yet_valid` |
| 9 | Adesso prima di `exp` più 30 secondi | `expired` |
| 10 | `exp - iat` al massimo 900 secondi | `lifetime` |
| 11 | `prj` tra i progetti dello snapshot, nell'organizzazione `org` | `project` |
| 12 | L'organizzazione non ha spento la chat (`chat_enabled`) | `chat_disabled` |

- Ogni rifiuto è un `401` uguale a quello di una chiave sbagliata: il motivo va solo nel
  log del nodo, così chi prova token falsi non impara quale controllo ha fallito.
- I 30 secondi di tolleranza coprono gli orologi un po' sfasati fra piano di controllo e
  nodi.
- `alg: none` e gli altri algoritmi non arrivano mai alla firma: li ferma il controllo
  dell'header, che ammette solo `EdDSA`.
- I [casi di prova](../../spec/fixtures/chat/0.1/tokens.json) coprono ogni motivo; il codice
  del nodo li deve rifare uguali.

**Cosa vale per la richiesta.** Per il nodo una richiesta con il token è una richiesta del
progetto `prj`:

- vede tutti i modelli logici visibili al progetto, come una chiave senza `allowed_models`;
- budget e rate limit sono quelli di organizzazione e progetto, la politica dei payload è
  quella del progetto (`projects[].logging` dello snapshot), le policy Cedar sono le stesse
  delle chiavi del progetto;
- gli eventi di consumo portano l'utente in `tenant.user_id` e, al posto della chiave, un
  identificativo stabile della chat dell'utente in `tenant.api_key_id`: `cht_` seguito
  dalla parte dell'id dell'utente dopo il prefisso (`usr_ab12…` → `cht_ab12…`).

Il nodo non conosce gli utenti: togliere qualcuno dall'organizzazione ferma la sua chat al
più tardi alla scadenza del token, cioè entro 15 minuti. Spegnere la chat
dell'organizzazione la ferma al primo snapshot nuovo.

### Chiamate dal browser (CORS)

Console e nodo stanno su origini diverse, quindi il browser chiede il permesso al nodo.
Il nodo lo dà solo alla console, e solo dove serve alla chat:

- solo per l'origine della console portata dallo snapshot
  (`installation.chat.console_origin`); senza, nessuna intestazione CORS;
- solo su `GET /v1/models` e `POST /v1/messages`;
- la richiesta preliminare (`OPTIONS`) risponde `204` con `Access-Control-Allow-Origin`
  uguale all'origine della console, `Access-Control-Allow-Methods: GET, POST`,
  `Access-Control-Allow-Headers: authorization, content-type, anthropic-version,
  anthropic-beta, x-gateway-constraints` e `Access-Control-Max-Age: 600`;
- le risposte portano `Access-Control-Allow-Origin` e `Access-Control-Expose-Headers:
  x-gateway-request-id, request-id, retry-after, x-gateway-receipt, x-gateway-receipt-jws,
  x-gateway-receipt-salt`, e tutte quelle di questi percorsi `Vary: Origin`;
- `x-gateway-constraints` e `x-gateway-receipt` sono nelle liste dalla 0.6.0;
  `x-gateway-receipt-jws` e `x-gateway-receipt-salt` dalla fase 9.1;
- mai `Access-Control-Allow-Credentials`: il token viaggia in un header, mai in un cookie.

Le altre origini e gli altri percorsi non ricevono intestazioni CORS: il browser blocca la
chiamata, mentre i client che non sono browser non ne sono toccati.

## Elenco dei modelli

Un solo corpo serve entrambi i dialetti: contiene i campi della lista OpenAI (`object`,
`created`, `owned_by`) e di quella Anthropic (`type`, `display_name`, `created_at`,
`has_more`, `first_id`, `last_id`). Ogni SDK legge i suoi campi e ignora gli altri, quindi il
gateway non deve indovinare il dialetto dagli header. La scoperta dei modelli di Claude Code
legge solo `id`, `display_name` e `description`, invia `limit=1000` e scarta gli id che non
contengono `claude` o `anthropic`: un modello logico destinato a Claude Code deve quindi
avere un nome che li contenga. Paginazione non necessaria nel primo rilascio:
`has_more` è sempre `false`.

Ogni modello porta anche `gateway` (`ModelGatewayInfo` nel contratto), le capacità del
modello logico calcolate dal nodo sui bersagli della sua rotta. La chat della console lo
usa per offrire allegati e ragionamento solo dove il modello li accetta; gli altri client
lo ignorano.

| Campo | Valore |
| --- | --- |
| `chat` | Almeno un bersaglio ha la capacità `chat` |
| `embeddings` | Almeno un bersaglio ha la capacità `embeddings` |
| `vision`, `documents`, `reasoning`, `tools` | Vero solo se **tutti** i bersagli di chat hanno la capacità: vale qualunque bersaglio risponda, anche dopo un fallback |
| `context_window`, `max_output_tokens` | Il valore più piccolo fra i bersagli di chat; assente se uno di loro non lo dichiara |

Le capacità descrivono la rotta, non la singola richiesta: una policy Cedar può ancora
togliere qualche bersaglio a una chiave. I nodi precedenti non mandano `gateway`, e i
client devono tollerarne l'assenza.

## Conteggio dei token

`/v1/messages/count_tokens` segue il primo deployment del piano, cioè della rotta dopo
capacità, policy e [vincoli](#vincoli-della-richiesta). Se è Anthropic la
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
| Chiave o token della chat mancante o non valido | 401 | Stesso corpo per ogni motivo |
| Corpo oltre 32 MiB | 413 | `request_too_large` ([sopra](#limite-delle-richieste)) |
| Modello non consentito alla chiave | 403 | |
| Modello logico inesistente | 404 | |
| Corpo non valido | 400 | |
| Funzione non supportata dal deployment o non abilitata (es. `n > 1`) | 400 | Codice `unsupported_feature` |
| Nessun bersaglio adatto all'endpoint: nessun deployment di embedding su `/v1/embeddings`, nessun deployment di chat sugli altri | 400 | `unsupported_feature` sul campo `model` |
| Vettori di una lunghezza diversa da `dimensions` | 400 | `unsupported_feature`: il deployment non rispetta il parametro |
| Quota o rate limit superati | 429 | Con `Retry-After` |
| Tutti i deployment della rotta falliti | 502 o 503 | |
| Destinazione di un provider ospitato in casa rifiutata dalle regole di uscita | 502 | Errore del provider `provider_error`, codice `egress_denied`: il router lo tratta come un errore di connessione e passa al bersaglio successivo. Il client riceve l'errore normale del dialetto, senza indirizzi né dettagli della rete ([ADR-0038](../adr/0038-controlli-di-rete-a-ogni-connessione.md)) |
| Il proxy d'uscita dell'installazione non risponde, o rifiuta la destinazione o le credenziali | 502 | `provider_error`, codice `proxy_unreachable` o `proxy_refused`, trattato allo stesso modo. Che ci sia un proxy resta nel log del nodo ([ADR-0067](../adr/0067-proxy-aziendale-in-uscita.md)). Per i provider serviti da Bifrost il proxy lo usa il sidecar, e l'errore è un `502` del provider |
| Timeout verso il provider | 504 | |
| Risposta del provider oltre 64 MiB, o un suo evento SSE oltre 16 MiB | 502 | `provider_error` non ripetibile ([sopra](#limiti-delle-risposte-dei-provider)); in uno stream già iniziato, l'ultimo evento |
| Provider sovraccarico (dialetto Anthropic) | 529 | Come Anthropic |
| `store: true` o `previous_response_id` su `/v1/responses` | 400 | `unsupported_feature`, solo senza stato nel primo rilascio |
| Header `x-gateway-constraints` che non si legge | 400 | `constraints_invalid`, con il motivo nel messaggio ([sotto](#vincoli-della-richiesta)) |
| Nessuna destinazione rispetta i vincoli | 400 | `constraints_unsatisfiable`, non ritentabile ([sotto](#vincoli-della-richiesta)) |
| Un [guardrail](guardrails.md) blocca la richiesta o la risposta, o vuole un modello in casa che non c'è (fase 9.2) | 400 | `guardrail_blocked`, non ritentabile; in uno stream già iniziato, l'ultimo evento (in Responses con il codice [`invalid_prompt`](guardrails.md#la-risposta)) |
| `x-gateway-dry-run` con un valore diverso da `?1` e `?0` (fase 8.1) | 400 | `invalid_request` |

Il codice del gateway (`unsupported_feature`, `model_not_found`...) sta in `error.code` in
ogni dialetto: nei dialetti OpenAI è il campo standard, nel dialetto Anthropic un campo in
più accanto a `error.type`. Il corpo di un errore lo scrive sempre il gateway, anche quando
riporta un errore del provider, quindi il codice c'è sempre. Un codice per ogni categoria
canonica ([tabella](canonical-mappings.md#errori)). `Retry-After` è sempre
un numero intero di secondi, mai una data, come richiesto da Claude Code.

## Header di risposta

| Header | Quando | Contenuto |
| --- | --- | --- |
| `x-gateway-request-id` | Sempre | Id della richiesta, lo stesso di tracce, audit ed eventi di consumo |
| `x-gateway-deployment` | Se l'organizzazione lo abilita (`disclose_deployment_header`, spento di default); Chat Completions, Messages, Responses ed Embeddings | Id del deployment che ha servito la richiesta, dopo un eventuale fallback |
| `x-gateway-translated` | Messages e Responses serviti da un deployment che non parla il dialetto del client ([regole](canonical-mappings.md#messages-servito-da-unaltra-famiglia)) | `true`: la risposta è una traduzione, quindi un'approssimazione del dialetto. Il valore non dice quale famiglia ha risposto, per chi tiene nascosto il deployment |
| `request-id` | Dialetto Anthropic (`/v1/messages` e `/v1/messages/count_tokens`) | Uguale a `x-gateway-request-id`; gli SDK Anthropic lo leggono come id della richiesta |
| `retry-after` | Errori con un tempo d'attesa noto | Secondi interi |
| `x-should-retry` | Ogni errore del dialetto Anthropic | `true` o `false`, deciso dal gateway dalla ritentabilità dell'errore |
| `x-gateway-receipt` | Fase 8.1: ogni risposta per cui il gateway ha calcolato un piano, errori compresi | La [ricevuta](#ricevuta) |
| `x-gateway-receipt-jws` | Fase 9.1: ogni risposta con la ricevuta, salvo l'anteprima, da un nodo con una chiave registrata | La [ricevuta firmata](#ricevuta-firmata) |
| `x-gateway-receipt-salt` | Insieme a `x-gateway-receipt-jws` | Il [sale](#ricevuta-firmata) dell'impronta del corpo |

Gli header del provider non arrivano mai al client, nemmeno in inoltro fedele: niente
`anthropic-ratelimit-*` né `x-ratelimit-*`. Il segnale per riprovare è `retry-after`. Un
limite del gateway può stare su tre livelli e su metriche diverse (richieste, token,
richieste contemporanee), che gli header in stile OpenAI non sanno descrivere.

## Vincoli, ricevuta e anteprima

**Fase 8.1** ([ADR-0054](../adr/0054-vincoli-della-richiesta-e-ricevuta.md)). Il nodo
applica vincoli e modalità, scrive la ricevuta e risponde all'anteprima dalla 0.6.0.
Un'applicazione dichiara
dove possono andare i dati di una richiesta, riceve la prova di dove sono andati e di che
cosa il gateway ha adattato, e può vedere il piano senza chiamare provider. Gli header
`x-gateway-*` della richiesta non arrivano mai al provider, nemmeno in inoltro fedele.

### Vincoli della richiesta

L'header `x-gateway-constraints` vale su Chat Completions, Responses, Messages,
`count_tokens` ed embeddings; su `/v1/models` si ignora, perché nessun dato esce. È un
dizionario di [RFC 9651](https://www.rfc-editor.org/rfc/rfc9651):

| Chiave | Tipo RFC 9651 | Effetto |
| --- | --- | --- |
| `local` | Boolean | Solo destinazioni ospitate in casa: la regola di `resource.local` ([ADR-0039](../adr/0039-modelli-ospitati-in-casa.md)) |
| `families` | Inner List di Token | Solo destinazioni di queste famiglie: `anthropic`, `openai`, `xai`, `google`, `openai_compatible`, `ollama`, `vllm`, `lmstudio` |
| `fallback` | Boolean | Con `?0`, solo la prima destinazione del piano |
| `mode` | Token | `compatible` (predefinito), `strict` o `native` ([sotto](#modalità)) |

Esempi: `local, mode=strict`; `families=(anthropic openai), fallback=?0`. Una chiave
senza valore vale vero.

**Lettura stretta.** Il nodo rifiuta l'header con `400 constraints_invalid`, prima del
routing, in questi casi, controllati in quest'ordine:

| Motivo | Caso |
| --- | --- |
| `too_long` | Più di 1024 byte, righe unite |
| `empty` | Valore vuoto o di soli spazi: di solito una variabile che non si è espansa |
| `syntax` | Non è un dizionario RFC 9651 (chiavi solo minuscole) |
| `duplicate_key` | Una chiave ripetuta. RFC 9651 terrebbe l'ultima: `local, local=?0` toglierebbe il vincolo |
| `unknown_key` | Una chiave fuori tabella: un nodo vecchio non deve ignorare un vincolo nuovo |
| `parameters` | Un parametro (`;x`) su un valore o su una famiglia |
| `type` | Un tipo diverso da quello della tabella, per esempio `mode="strict"` (String invece di Token) |
| `unknown_mode` | `mode` fuori dai tre valori |
| `empty_families` | `families=()` |
| `unknown_family` | Una famiglia fuori elenco |

Più righe dello stesso header si uniscono con `, ` prima della lettura. Il messaggio
dell'errore dice il motivo. Il lettore di riferimento è
[constraints.py](../../spec/tools/constraints.py) e i
[vettori di prova](../../spec/fixtures/constraints/0.1/vectors.json) fissano la risposta
attesa: il nodo deve dare la stessa per ognuno, e un suo test li ripete
([constraints.rs](../../crates/gateway/src/constraints.rs)). Il risultato normalizzato è
`RequestConstraints`, lo stesso oggetto del modello canonico (`ClientContext.constraints`),
dell'evento di consumo e dell'anteprima.

**Il piano.** Il nodo toglie le destinazioni della rotta in quest'ordine; il primo passo
che toglie una destinazione è il suo motivo:

1. `capability`: le capacità che la richiesta chiede (strumenti, `n`, embedding...);
2. `policy`: le policy Cedar ([ADR-0026](../adr/0026-policy-cedar-sulle-destinazioni.md));
3. `local`;
4. `families`;
5. `native`: la destinazione non parla il dialetto del client;
6. `strict`: la richiesta riceverebbe un avviso andando lì (anche con `native`);
7. `circuit_open`: un interruttore aperto. Oggi il nodo non ha interruttori, e il motivo
   non compare;
8. poi la strategia della rotta ordina le destinazioni rimaste, e `fallback` (con `?0`
   ne tiene una) e `max_attempts` le tagliano.

Se il piano si svuota, l'errore dipende dal passo che ha tolto l'ultima destinazione:
`unsupported_feature` dopo le capacità, `403 permission_denied` dopo le policy, come
oggi; `400 constraints_unsatisfiable` dopo i vincoli, con `x-should-retry: false` nel
dialetto Anthropic. Il messaggio di `constraints_unsatisfiable` dice quali vincoli hanno
tolto destinazioni e, con `strict`, gli avvisi con codice e campo. Se il piano ha
destinazioni ma falliscono tutte, l'errore è quello di oggi (`502` o `503`): nessun
fallback esce dai vincoli.

### Modalità

| Modalità | Cosa può fare il gateway |
| --- | --- |
| `compatible` | Come oggi: tradurre fra dialetti, scartare parametri e approssimare funzioni, con un avviso per ognuno |
| `strict` | Tradurre senza perdite. Il nodo calcola la traduzione verso ogni destinazione prima della chiamata: quelle per cui produce avvisi escono dal piano, compresi gli strumenti a testo libero tradotti in funzioni |
| `native` | Come `strict`, e solo destinazioni che parlano il dialetto del client |

Le destinazioni native per dialetto:

| Dialetto del client | Famiglie native |
| --- | --- |
| Messages | `anthropic`, in inoltro fedele |
| Responses | `openai`, in inoltro fedele |
| Chat Completions | `openai`, `xai`, `openai_compatible`, `ollama`, `vllm`, `lmstudio` |
| Embeddings | `openai`, `openai_compatible`, `ollama`, `vllm`, `lmstudio` |

Gli avvisi li calcola l'adattatore della destinazione, con la stessa traduzione della
chiamata (`request_warnings` dell'[SPI](spi.md)). Se l'adattatore non li sa dire prima della
chiamata, la destinazione esce dal piano: nel dubbio la modalità chiude. Un corpo inoltrato
senza traduzione non ha avvisi. Anche i campi che il gateway non conosce danno un avviso
quando si perdono ([sotto](#campi-sconosciuti)).

Gli avvisi che nascono solo sulla risposta non fermano niente, perché la risposta è già
pagata e in streaming già partita. Vanno nella ricevuta o, se arrivano dopo gli header,
nell'evento di consumo.

#### Campi sconosciuti

Un campo di primo livello del corpo che il gateway non conosce arriva solo dove il nodo
inoltra il corpo originale: Messages verso Anthropic e Responses verso OpenAI, in inoltro
fedele. Verso ogni altra destinazione si perde, e il nodo lo dice con un avviso
`parameter_dropped` che ha per campo il nome scritto dal client, per esempio
`parameter_dropped:logit_bias`. Vale in ogni modalità: in `compatible` l'avviso finisce nella
ricevuta, in `strict` e `native` toglie la destinazione dal piano.

Chat Completions ed embeddings non hanno inoltro fedele: il nodo ricostruisce sempre la
richiesta dal modello canonico, quindi l'avviso vale per tutte le destinazioni. In `strict`
un campo sconosciuto su Chat Completions dà sempre `constraints_unsatisfiable`, con il nome
del campo nel messaggio: si toglie il campo, o si usa `compatible`.

I nomi li sceglie il client, quindi il nodo ne tiene al più 16, in ordine alfabetico. Un
nome che non è un identificatore semplice (lettere e cifre ASCII, `_` e `-`, al più 64
caratteri) e quelli oltre il sedicesimo diventano un solo campo `*`. Così gli avvisi di una
richiesta restano pochi anche quando il corpo porta migliaia di campi inventati.

Fanno eccezione i campi dell'elenco qui sotto.

#### Campi inoltrati

Su Chat Completions il nodo inoltra i campi di un **elenco fisso**, scritto nel codice
([ADR-0058](../adr/0058-elenco-dei-campi-inoltrati-su-chat-completions.md)). Un campo entra
nell'elenco solo con un rilascio, dopo un esame che guarda costo, dati conservati presso il
provider e chiamate verso l'esterno. Nessuna impostazione lo allarga.

| Campo | Valore | Capacità | Restituisce | Esame |
| --- | --- | --- | --- | --- |
| `logprobs` | booleano | `logprobs` | `choices[].logprobs` | Nessun costo in più, niente conservato, nessuna chiamata esterna |
| `top_logprobs` | intero da 0 a 20 | `logprobs` | Dentro `choices[].logprobs` | Come `logprobs` |

**Ingresso.** Il nodo controlla il valore come per i campi noti: un tipo sbagliato o un
numero fuori intervallo danno `400` con codice `invalid_request` e il nome del campo in
`param` (`top_logprobs`). Un campo
dell'elenco non è sconosciuto, quindi non dà l'avviso dei campi sconosciuti. Il valore
viaggia nel modello canonico in `ext.chat_completions`
([modello canonico](canonical-model.md#extensions)). Messages e Responses non hanno un
elenco: lì i campi sconosciuti arrivano solo in inoltro fedele.

**Destinazioni.** Un campo arriva a una destinazione quando il corpo che il nodo le manda è
Chat Completions e il deployment ha la capacità della riga. Lo decide l'adattatore, che sa
quale corpo manda ([SPI](spi.md)):

| Destinazione | Riceve i campi dell'elenco |
| --- | --- |
| Server in casa (`openai_compatible`, Ollama, vLLM, LM Studio) | Sì, con la capacità |
| OpenAI | Sì, con la capacità, sulla rotta Chat Completions di Bifrost |
| OpenAI con ragionamento e strumenti a funzione | No: il nodo manda un corpo Responses ([bifrost.md](bifrost.md), regola 11) |
| xAI, Google | No: la rotta unificata di Bifrost li scarta |
| Anthropic | No: il corpo è Messages |

La capacità `logprobs` arriva ai nodi dallo snapshot 0.11
([configurazione](configuration.md#snapshot)). I valori di partenza sono nella
[matrice](#valori-di-partenza-delle-capacità): sì per OpenAI e vLLM, no per gli altri.

**Avvisi.** Verso una destinazione che riceve il campo non c'è avviso. Verso le altre il
campo si perde con `parameter_dropped:<campo>`, come un campo sconosciuto, e in `strict` e
`native` la destinazione esce dal piano. Così una richiesta con `logprobs: true` in
`strict`, su una rotta con vLLM e Anthropic, va a vLLM, e il piano dice perché Anthropic è
uscito.

**Risposta.** Quello che il provider restituisce per un campo dell'elenco torna al client
nello stesso posto: `choices[].logprobs` nella risposta intera e nei pezzi dello stream. Torna
solo se la destinazione che ha risposto ha ricevuto il campo, e solo per i campi che la riga
dichiara. Gli altri campi della risposta che il gateway non conosce restano fuori. Valgono i
[limiti delle risposte dei provider](#limiti-delle-risposte-dei-provider).

**Policy.** Le policy Cedar vedono i campi dell'elenco presenti nella richiesta in
`context.extra_fields`, anche quelli che una destinazione poi non riceve
([ADR-0026](../adr/0026-policy-cedar-sulle-destinazioni.md)). Per esempio, i logprobs solo
verso i modelli in casa:

```cedar
forbid (principal, action == Lgw::Action::"infer", resource)
when { context.extra_fields.contains("logprobs") && !resource.local };
```

**Payload.** La richiesta si salva intera. Dalla risposta salvata escono i campi restituiti
per l'elenco, anche dalla risposta ricomposta di uno stream, e il record lo dichiara con
`omitted: ["logprobs"]` ([osservabilità](../observability.md#payload-store)). La redazione
lavora sul testo, mentre i token dei logprobs spezzano le parole e i loro `bytes` sono
numeri: dai logprobs salvati si potrebbe ricostruire un testo redatto.

### Ricevuta

L'header `x-gateway-receipt` è un dizionario RFC 9651 su ogni risposta per cui il nodo ha
calcolato un piano, errori compresi. Manca sugli errori che vengono prima: chiave, corpo,
limite di dimensione, header dei vincoli, modello che non esiste o che la chiave non può
usare, ammissione (rate limit e budget).

| Chiave | Tipo RFC 9651 | Contenuto |
| --- | --- | --- |
| `attempts` | Integer | Destinazioni a cui il nodo ha mandato la richiesta, comprese quelle fallite |
| `local` | Boolean | Vero solo se tutte quelle destinazioni sono ospitate in casa: anche un tentativo fallito ha ricevuto il prompt. Vero con zero tentativi |
| `translated` | Boolean | La risposta è una traduzione da un altro dialetto, come `x-gateway-translated`, ma in tutti i dialetti: l'ultima destinazione tentata non è fra quelle native del dialetto ([sotto](#modalità)) |
| `mode` | Token | La modalità applicata, `compatible` senza header |
| `warnings` | Inner List di String | Gli avvisi nati sulla richiesta nell'ultimo tentativo, quello che risponde, come `codice:campo`, o `codice` senza campo; `()` se non ce ne sono. Il campo è senza indici (`messages[].content[]`) e ogni coppia compare una volta sola: cento blocchi di ragionamento scartati fanno un avviso. Per un [campo sconosciuto](#campi-sconosciuti) è il nome scritto dal client |
| `warnings_omitted` | Integer | Solo se gli avvisi sono più di 32: quanti non sono in `warnings`, che ne elenca 32. Tiene corto l'header anche nel caso peggiore |
| `guardrails` | Inner List di String | Fase 9.2, solo se c'è qualcosa da dire: le regole sul contenuto scattate sulla richiesta, come `azione:livello/nome` (livello `org`, `project` o `key`), e quello che non hanno potuto leggere, come `unread:tipo`. Al massimo 8 voci, nell'ordine `block`, `local`, `unread`, `flag` ([guardrail](guardrails.md)) |
| `guardrails_omitted` | Integer | Solo se le voci sono più di 8: quante non sono in `guardrails` |
| `config` | Integer | La versione dello snapshot in vigore, che dice quali policy valevano |
| `deployment` | String | Solo se l'organizzazione mostra il deployment (`disclose_deployment_header`): l'ultimo tentato |

Un esempio:

```http
x-gateway-receipt: attempts=2, local=?1, translated=?0, mode=compatible, warnings=("parameter_dropped:generation.seed"), config=57
```

Il router fa fallback solo prima del primo token, quindi quando partono gli header le
destinazioni tentate sono già note, anche in streaming. L'evento di consumo porta gli
stessi fatti: `local` in ogni voce di `attempts`, i vincoli in `constraints` e tutti gli
avvisi in `warnings`, nella forma della ricevuta ma senza il tetto di 32, anche quelli nati
sulla risposta (schema
[0.1.4](../../spec/schemas/events/0.1/usage.schema.json)). Le ricevute del ledger si leggono
con `GET /usage/receipts` dell'[Admin API](admin-api.md). Lo span di ogni tentativo porta
`lgw.attempt.local`, e quello della richiesta, quando ci sarà, gli attributi
`lgw.receipt.*` ([observability.md](../observability.md#tracce-e-metriche)).

### Ricevuta firmata

**Fase 9.1** ([ADR-0061](../adr/0061-ricevute-firmate.md)). La ricevuta dice che cosa ha
fatto il gateway a chi si fida di chi gliela mostra. Quella firmata lo dice anche a chi non si
fida: chi ha le chiavi pubbliche la verifica dopo, senza rete e senza accesso al gateway.

L'header `x-gateway-receipt-jws` contiene un JWT (RFC 7519) in serializzazione compatta,
firmato EdDSA su Ed25519 (RFC 8037) dal nodo. Contratto:
[receipt.schema.json](../../spec/schemas/receipt/0.1/receipt.schema.json); implementazione di
riferimento: [receipt.py](../../spec/tools/receipt.py);
[casi di prova](../../spec/fixtures/receipt/0.1/receipts.json), uno o più per ogni motivo di
rifiuto.

**Header del JWT.** Esattamente `{"alg": "EdDSA", "typ": "lgw-receipt+jwt", "kid": <impronta
della chiave>}`. L'impronta è quella della RFC 7638.

**Claims.**

| Claim | Contenuto |
| --- | --- |
| `iss` | L'URL pubblico dell'installazione (`installation.chat.issuer` dello snapshot) |
| `iat` | Quando il nodo ha firmato, in secondi Unix, con il suo orologio |
| `jti` | L'id della richiesta, lo stesso di `x-gateway-request-id` |
| `org`, `prj` | Organizzazione e progetto |
| `key` | La chiave. Manca per la chat della console: l'identificativo che il ledger usa al suo posto (`cht_…`) contiene l'id di una persona, e la ricevuta è fatta per essere consegnata ad altri |
| `model`, `dialect` | Il modello logico chiesto e il dialetto |
| `count_tokens` | `true` su `/v1/messages/count_tokens`, assente altrove: anche lì il prompt può arrivare a un provider, ma nessuno ha chiesto una risposta |
| `attempts`, `local`, `translated`, `mode`, `warnings`, `warnings_omitted`, `config`, `deployment` | Gli stessi fatti della [ricevuta](#ricevuta), con le stesse regole |
| `constraints` | I vincoli di `x-gateway-constraints`, normalizzati, se c'erano |
| `body` | `{"alg": "sha-256", "hash": …}`: l'impronta del corpo, spiegata più avanti |

Non c'è `exp`: una ricevuta è un fatto e non scade.

**Quando c'è.** Su ogni risposta che porta `x-gateway-receipt`, errori e streaming compresi, in
tutti i dialetti. Manca:

- nell'anteprima: «zero tentativi, tutto in casa» firmato sembrerebbe la prova di una
  richiesta mai servita;
- finché il nodo non ha una chiave registrata, o dopo che è stata ritirata
  ([configuration.md](configuration.md#chiavi-delle-ricevute-firmate));
- da un nodo senza piano di controllo o senza cartella dati, come in sviluppo;
- se lo snapshot non ha `installation.chat`, cioè quando `GATEWAY_PUBLIC_URL` non ha
  un'origine valida: manca il valore di `iss`, e il nodo lo scrive nel log.

**Quanto è lunga.** Al massimo 2048 caratteri: alcuni proxy rifiutano le risposte con troppi
header. Se non ci sta, il nodo toglie gli avvisi a partire dall'ultimo e li conta in
`warnings_omitted`, quindi l'elenco può essere più corto di quello di `x-gateway-receipt`.
Senza avvisi occupa circa 700 caratteri. Se non ci sta nemmeno così, per esempio con un URL
pubblico di centinaia di caratteri, il nodo non la manda e lo scrive nel log.

**Il legame con il corpo.** `body.hash` è il base64url di `SHA-256(sale ‖ corpo)`: i 32 byte
del sale, poi i byte del corpo come sono arrivati al nodo. Il sale è casuale, nuovo a ogni
richiesta, e sta solo nell'header `x-gateway-receipt-salt`, in base64url senza riempimento
(43 caratteri). Il gateway non lo conserva. Chi vuole provare che una ricevuta parla di un
documento conserva la ricevuta, il sale e i byte esatti che ha mandato: lo stesso JSON scritto
con altri spazi ha un'altra impronta.

**Le chiavi pubbliche.** `GET /admin/v1/receipt-keys`, senza login: un JWK Set (RFC 7517) con
tutte le chiavi, anche quelle ritirate ([admin-api.md](admin-api.md#chiavi-delle-ricevute)).
Chi verifica lo scarica dall'indirizzo che conosce e lo conserva. Non segue mai un indirizzo
letto nella ricevuta, e nemmeno `iss`: un falsario ci scriverebbe il suo.

**Come si verifica.** Con `lgw receipt verify` ([lgw.md](lgw.md#lgw-receipt-verify)), oppure
con una libreria JOSE e questi passi. L'ordine decide il motivo:

| # | Condizione | Motivo |
| --- | --- | --- |
| 1 | Tre parti base64url; header e claims sono oggetti JSON | `malformed` |
| 2 | Header con esattamente `alg`, `typ` e `kid`; `typ` è `lgw-receipt+jwt`; `alg` è `EdDSA`, o `Ed25519`, il nome nuovo della stessa firma (RFC 9864) | `header` |
| 3 | `kid` tra le chiavi dell'elenco | `unknown_key` |
| 4 | La chiave non ha `revoked` | `revoked_key` |
| 5 | Firma valida con quella chiave | `signature` |
| 6 | Claims validi per lo schema. Un claim sconosciuto si ignora: può venire da una versione più nuova | `claims` |
| 7 | Se la chiave ha `exp`, `iat` al massimo 60 secondi dopo `exp` | `after_retirement` |

Se tutto passa la ricevuta è autentica. Poi si controlla quello che interessa a chi verifica:

| # | Condizione | Motivo |
| --- | --- | --- |
| 8 | `iss` è l'installazione attesa, carattere per carattere | `issuer` |
| 9 | L'impronta di sale e corpo è `body.hash` | `body` |
| 10 | Per «è rimasta in casa»: `attempts` è almeno 1 | `no_attempts` |
| 11 | Per «è rimasta in casa»: `local` è vero | `not_local` |

- Il punto 10 serve perché `local` è vero anche con zero tentativi: la richiesta non è andata
  da nessuna parte, e quindi non prova dove vanno i dati.
- `iat` della chiave non si confronta con quello della ricevuta: dopo il ripristino di un
  backup una chiave può risultare registrata più tardi delle ricevute che ha firmato.
- Le librerie JOSE fanno i passi 1, 2, 3 e 5. I passi 4 e 7 restano a chi verifica: `exp` e
  `revoked` stanno nella chiave, non nel token.

**Dove finisce.** L'evento di consumo la porta in `signed_receipt` (schema
[0.1.7](../../spec/schemas/events/0.1/usage.schema.json)), così com'è uscita, e
`GET /usage/receipts` la restituisce. Il sale non c'è. `count_tokens` ha la ricevuta firmata
nella risposta ma non nel ledger, perché non produce un evento; una prova di capacità non ne
ha, perché nessuna risposta va a un client.

**Che cosa non prova.** L'elenco è in [security.md](../security.md#ricevute-firmate): fra
l'altro, che la configurazione sia vera e che cosa ha risposto il modello.

### Anteprima

Con `x-gateway-dry-run: ?1` la richiesta fa tutto il percorso fino al piano, compresa la
traduzione verso ogni destinazione, e si ferma prima della chiamata. `?0` vale come
l'assenza dell'header. La risposta è `200` con `Content-Type: application/json` e un
documento uguale in tutti i dialetti, anche con `stream: true`
([schema](../../spec/schemas/plan/0.1/plan.schema.json),
[esempi](../../spec/fixtures/plan/0.1/)):

- le destinazioni nell'ordine della rotta, ognuna con `local`, e:
  - se è nel piano: il numero del tentativo, se la risposta sarebbe tradotta e gli avvisi
    che la richiesta riceverebbe;
  - se è tolta: il primo passo che l'ha tolta, con le capacità che mancano, le policy o
    gli avvisi;
- `deployment_id` e `provider_family` solo se l'organizzazione mostra il deployment;
  altrimenti ogni destinazione ha solo la sua posizione;
- i vincoli letti, la modalità, la strategia della rotta (con una rotta pesata l'ordine è
  un'estrazione) e la versione dello snapshot;
- con la fase 9.2, in `guardrails`, le regole sul contenuto che scatterebbero. Se una blocca,
  `destinations` è vuoto ed `error` dice `guardrail_blocked`;
- in `error`, l'errore che la richiesta vera riceverebbe senza chiamare provider, oppure
  `null`.

I passi che tolgono una destinazione, nell'ordine:

| Motivo | Quando |
| --- | --- |
| `capability` | Al deployment manca quello che la richiesta chiede: `chat`, `tools`, `streaming_tools` (strumenti in una richiesta in streaming, dallo snapshot 0.10), `supports_n` o `embeddings`, con i nomi delle capacità dell'Admin API; `adapter` se il nodo non ha l'adattatore del provider, per esempio un provider via Bifrost su un nodo senza Bifrost |
| `vector_space` | Un deployment di embedding con un modello upstream diverso da quello del primo della rotta: un altro spazio vettoriale ([regola 2](canonical-model.md#embedding)) |
| `policy` | Una policy d'accesso la vieta, con gli id |
| `local`, `families`, `native` | Il vincolo con quel nome; `local` anche per un [guardrail](guardrails.md) |
| `strict` | La richiesta riceverebbe avvisi, con gli avvisi; senza avvisi quando l'adattatore non li sa dire prima della chiamata |
| `circuit_open` | L'interruttore del deployment è aperto sul nodo che risponde (oggi il nodo non ne ha) |
| `fallback` | Dopo la prima destinazione, con `fallback=?0` |
| `max_attempts` | Dopo i tentativi che la rotta consente |

Gli avvisi hanno la forma della ricevuta: il campo senza indici, ogni coppia una volta sola.
Il piano esce dallo stesso calcolo della richiesta vera, quindi `error` è l'errore che
quella riceverebbe, con lo stesso messaggio.

Gli errori che vengono prima del piano rispondono come una richiesta vera, ricevuta
compresa quando la richiesta vera la avrebbe: chiave, corpo, header, modello che non esiste
o che la chiave non può usare, `n` che il modello logico non consente, ammissione (rate
limit e budget). L'anteprima porta la ricevuta con zero tentativi. Non chiama provider e
non consuma token, non ha costo e non produce eventi di consumo, ma conta nei rate limit di
richieste quando il piano ha almeno un tentativo, come la richiesta vera. Su
`/v1/messages/count_tokens` il piano è quello di `/v1/messages`: il conteggio usa solo il
primo tentativo, e non passa dai rate limit.

## Matrice di compatibilità

Stato: v0.1, dicembre 2026. È il punto di partenza delle **capacità per famiglia di
provider** che l'Admin API assegna ai nuovi deployment (`Capabilities` in
[admin.yaml](../../spec/openapi/admin.yaml)); l'admin le può sovrascrivere per singolo
deployment. Le celle "?" si verificano con le prove di
[bifrost.md](bifrost.md#ripetere-la-verifica) prima di dichiararle (xAI con la chiave vera
è una prova di Michele dopo la 0.5.0); fino ad allora valgono come "non supportato".
Dalla fase 8.3 una cella cambia anche con una [prova di capacità](capability-tests.md#la-matrice)
su un deployment di riferimento, citando data, versione del gateway e suite. Gli esiti delle
prove sui deployment di un'installazione restano capacità osservate di quei deployment: non
cambiano questa matrice né i valori di partenza.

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
| Logprobs | ✗ | N (modelli non di ragionamento) | ? | ? | N | ? (sì con la 0.40.22) | ? |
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
- "Logprobs" con Ollama: la 0.40.22 li restituisce sull'API OpenAI-compatibile, nella
  forma di OpenAI, compresi quelli dei token del ragionamento (provato il 2026-12-26).
  Le versioni vecchie ignorano il campo senza dirlo, e la risposta arriverebbe senza
  logprobs e senza avviso: per questo il valore di partenza resta no, e la capacità si
  accende sul deployment quando il server la ha.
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
dipendono dal modello. `streaming_tools` (dallo snapshot 0.10,
[ADR-0056](../adr/0056-prove-di-capacita.md)) non ne ha uno suo: lasciata su «Predefinito»
vale come `tools`, anche dove la matrice dice **?** per gli strumenti in streaming; la
[prova di capacità](capability-tests.md) `streaming_tools` serve a scoprire se un modello li
perde con lo streaming. Un deployment di embedding dichiara `embeddings: sì` e di solito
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
| Ragionamento leggibile, mostrato e restituito | N (`reasoning_content`, [ADR-0062](../adr/0062-ragionamento-leggibile-su-chat-completions.md)) | ✗ (da un'altra famiglia non si mostra) | ✗ (idem) |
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
