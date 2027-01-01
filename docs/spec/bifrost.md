# Specifica: uso di Bifrost

**Stato: verificato su Bifrost v2.9.1** (immagine `maximhq/bifrost:v2.9.1`, digest
`sha256:f258ac00…`), il 2026-12-12, con chiavi reali Anthropic e OpenAI e con un Ollama locale (v0.40.18, modello `nimble`); xAI e Google
il 2026-12-15 con un provider finto dietro Bifrost, Google anche con la chiave vera
([sotto](#xai-e-google)); le chiavi dirette il 2026-12-17 con il provider finto
([sotto](#chiavi-dirette)). La scelta delle
rotte è nell'[ADR-0018](../adr/0018-bifrost-rotte-passthrough.md).

Bifrost è il motore dietro l'adattatore `bifrost` ([ADR-0001](../adr/0001-piano-dati-ibrido-bifrost.md)).
Questo documento dice che cosa Bifrost lascia passare intatto, quali rotte usa
l'adattatore e quali regole deve rispettare.

## Le due famiglie di rotte

| Rotta | Esempio | Cosa fa Bifrost |
| --- | --- | --- |
| Integrazione | `/anthropic/v1/messages`, `/openai/v1/responses` | Rilegge la richiesta nei propri tipi e la riscrive verso il provider |
| Passthrough | `/anthropic_passthrough/v1/messages`, `/openai_passthrough/v1/responses` | Inoltra corpo e header del client, aggiunge solo la chiave del provider |

## Risultati della verifica

Ogni controllo "negativo" (firma alterata, campo sconosciuto, beta inesistente) deve
tornare con l'errore del provider: se torna 200, Bifrost ha cambiato la richiesta.

| Controllo | Integrazione | Passthrough |
| --- | --- | --- |
| **Anthropic Messages** (`claude-haiku-4-5`) | | |
| Blocco `thinking` con firma nella risposta | Sì | Sì |
| Ciclo di strumenti con il blocco firmato rimandato | Accettato | Accettato |
| Firma alterata | **Accettata**: Bifrost ripete la chiamata senza il ragionamento, senza dirlo | Rifiutata dal provider |
| Firma mancante | **Accettata** | Rifiutata dal provider |
| Campo sconosciuto nel corpo | **Scartato** | Rifiutato dal provider |
| Header `anthropic-beta` | **Non inoltrato** | Inoltrato |
| Stream con `thinking_delta` e `signature_delta` | Sì, nomi degli eventi intatti | Sì |
| `cache_control` sui blocchi (lettura dalla cache alla seconda chiamata) | Sì | Sì |
| `count_tokens` | Sì | Non provato |
| **OpenAI Responses** (`gpt-5.4-nano`, `store: false`) | | |
| `reasoning.encrypted_content` nella risposta | Sì | Sì |
| Ragionamento cifrato rimandato al turno dopo | Accettato | Accettato |
| Ragionamento cifrato alterato | **Accettato**: ripetuta senza il ragionamento, senza dirlo | Rifiutato dal provider |
| Strumento a testo libero (`custom`) | Sì | Sì |
| Campo sconosciuto nel corpo | **Scartato** | Rifiutato dal provider |
| **OpenAI Chat Completions** (`gpt-4o-mini`) | | |
| `n: 2` | Due scelte | Due scelte |
| Stream con `include_usage` | Usage nell'ultimo pezzo | Usage nell'ultimo pezzo |
| Campo sconosciuto nel corpo | **Scartato** | Rifiutato dal provider |
| Usage | Riscritto nella forma di Bifrost | Quello del provider |

Il ripiego silenzioso compare solo nei log di Bifrost, come avviso "retrying once without
it". Per il client la risposta sembra normale, ma il modello ha perso il proprio
ragionamento precedente. Il modello canonico chiede invece che una perdita del genere sia
esplicita (`opaque_reasoning_dropped`).

**Header di risposta.** Entrambe le rotte restituiscono al chiamante gli header del
provider e di Bifrost: limiti di frequenza, `anthropic-organization-id`,
`anthropic-workspace-id`, `x-bifrost-routing-info-key` (il nome della chiave usata) e
altri. Sono informazioni interne che non devono arrivare ai client del gateway.

### Ollama

Bifrost **non ha una rotta passthrough per Ollama**: `/ollama_passthrough/...` non esiste e
`/openai_passthrough` non lo raggiunge (risponde OpenAI con "invalid model ID"). Restano la
rotta unificata e quelle di integrazione con il nome `ollama/<modello>`.

| Controllo | Ollama diretto | Attraverso Bifrost |
| --- | --- | --- |
| Formati capiti | Chat Completions, Messages e Responses | Gli stessi, tutti riscritti da Bifrost |
| Ragionamento in Chat Completions | `reasoning` | `reasoning` più due copie aggiunte da Bifrost (`reasoning_content`, `reasoning_details`) |
| Chiamata di funzione | Sì | Sì |
| `n: 2` | **Una sola scelta**, senza errore | Una sola scelta, senza errore |
| Strumento a testo libero (`custom`) in Responses | Errore 500 | Non provato |
| Ragionamento in Responses | `encrypted_content` presente | **Perso**: diventa testo in chiaro |
| Ragionamento sulla rotta `/anthropic` | `thinking` senza firma | `thinking` con una **firma inventata da Bifrost** |
| Usage | Quello di Ollama | Riscritto nella forma di Bifrost |
| Campo sconosciuto nel corpo | Ignorato da Ollama | Non provato |

Per i modelli locali Bifrost non porta valore (non ci sono chiavi da custodire) e cambia
quello che passa. I tre server locali previsti (Ollama, vLLM, LM Studio) parlano tutti Chat
Completions, quindi l'adattatore nativo `openai-compatible` dell'[SPI](spi.md) li copre
direttamente. Che `n` venga ignorato è un limite di Ollama, non di Bifrost: le
capacità del deployment devono dichiararlo (`n > 1` solo nativo).

**Rete in sviluppo.** Se Ollama ascolta solo su `127.0.0.1` dell'host, il container di
Bifrost non lo raggiunge. Per provarlo comunque c'è `deploy/dev/compose.ollama.yaml`, che
mette Bifrost nella rete dell'host (solo Linux). Il file di Bifrost non ha un provider
Ollama, perché il gateway raggiunge Ollama direttamente: per la prova lo si aggiunge
dall'interfaccia, con l'URL base `http://127.0.0.1:11434`, e vale fino al riavvio.

### xAI e Google

Senza chiavi, la verifica ha messo dietro un Bifrost di prova (stessa versione, solo file di
configurazione) un server finto che registra ciò che riceve e risponde come xAI (Chat
Completions) e come l'API nativa di Gemini. Così si vede che cosa Bifrost cambia nei due
sensi, non come si comportano i modelli veri.

Nessuna delle due famiglie ha una rotta passthrough utile: `/xai_passthrough` non esiste
(405); `/genai_passthrough` esiste ma inoltra il formato nativo di Gemini, che il gateway
non parla. Resta la rotta unificata `/v1/chat/completions` con il nome `xai/<modello>` o
`gemini/<modello>`.

| Controllo | xAI | Google |
| --- | --- | --- |
| Formato verso il provider | Chat Completions, quasi intatto | API nativa (`generateContent`, `streamGenerateContent?alt=sse`) |
| Nome del modello | Prefisso `xai/` tolto | Prefisso `gemini/` tolto, nel percorso |
| Limite di output | `max_tokens` diventa `max_completion_tokens` | `maxOutputTokens` |
| Strumenti, `tool_choice`, schema JSON | Intatti | Tradotti (`functionDeclarations`, `functionCallingConfig`, `responseJsonSchema`) |
| `reasoning_effort` | Intatto | `thinkingLevel` (Gemini 3) o `thinkingBudget` (2.5); **perso** se Bifrost non riconosce il nome (`gemini-flash-latest`, `gemini-2.0-flash`) |
| `temperature`, `top_p`, `stop`, penalità | Intatti | Tradotti |
| `seed` | Intatto | **Perso** |
| `parallel_tool_calls` | Intatto | **Perso** (Gemini non ha l'equivalente) |
| `n: 2` | Due scelte | `candidateCount: 2`, ma **una sola scelta** nella risposta (Gemini vero: 400) |
| Immagini e PDF (`image_url`, `file`) | Intatti | `inlineData` |
| Campo sconosciuto nel corpo | Scartato | Scartato |
| Ragionamento nella risposta | `reasoning_content` più due copie (`reasoning`, `reasoning_details`) | **Solo** `reasoning_details` di tipo `reasoning.text` |
| Firma del ragionamento | Nessuna in Chat Completions | In `reasoning_details` (`reasoning.encrypted`) e **nell'id della chiamata**: `<nome>_ts_<firma in base64url>` |
| Turno dopo, con i soli campi standard | – | Bifrost ricava la firma dall'id e la rimette sulla `functionCall`, intatta; con un id senza firma manda il valore di scavalco `skip_thought_signature_validator` |
| Stream | Pezzi intatti, usage nell'ultimo | Pezzi tradotti, usage nell'ultimo |
| Usage | Riscritto, cache e ragionamento conservati | Token di ragionamento compresi in quelli di output; cache in `cached_tokens` |
| Errori del provider | Stato e `retry-after` intatti; l'errore di xAI arriva **come testo** dentro quello di Bifrost | Stato e `retry-after` intatti; `error.type` con lo stato di Google (`RESOURCE_EXHAUSTED`) |
| Ripetizioni dopo un errore | Nessuna | Nessuna |
| Famiglia senza chiave in Bifrost | 400 «failed to get config for provider», senza `type` | Idem |

**Google con la chiave vera** (2026-12-15, `gemini-3.5-flash-lite` dal Bifrost quotidiano,
`probe_bifrost.py --google-model`):

- Il comportamento visto con il provider finto si conferma: la chiamata di strumento porta
  la firma nell'id, il ciclo con l'id rimandato è accettato, e lo stream ha l'usage
  nell'ultimo pezzo.
- Con `n: 2` è Gemini stesso a rispondere 400 («Multiple candidates is not enabled for this
  model»).
- Il testo del ragionamento arriva in `reasoning_details` con sforzo `high`; con `low` e uno
  strumento arriva solo la firma.
- Una firma alterata nell'id è stata accettata: su questo modello Gemini non l'ha
  controllata.
- Claude Code ha letto e corretto un file in quattro turni attraverso un nodo del branch,
  ogni turno al primo tentativo, con i token di ragionamento e, dal secondo turno, circa
  8.000 token dalla cache implicita di Gemini.

Note pratiche sui nomi dei modelli:

- `gemini-2.5-flash-lite` non è più disponibile per i nuovi utenti.
- `gemini-3.5-flash` viene servito come `gemini-3.6-flash`.
- `gemini-flash-latest` punta a `gemini-3.8-flash`, e Bifrost non ne riconosce il nome per
  lo sforzo.
- `gemini-3.8-flash` ha impiegato 86 secondi per una risposta di 20 token: oltre il primo
  byte predefinito del provider (60 secondi) senza streaming.

Dalla documentazione di xAI (dicembre 2026): `reasoning_effort` vale da grok-4.3 in su con
`low`, `medium`, `high` (e `xhigh` dalla 4.6), mai `minimal`; i modelli Grok attuali
rifiutano con 400 `presence_penalty` e `frequency_penalty`, quelli di ragionamento anche
`stop`. Per xAI Chat Completions è un endpoint di compatibilità: il ragionamento cifrato
esiste solo in Responses ([domande aperte](../open-questions.md)).

**Non verificato:** xAI con una chiave vera (solo con il provider finto), vLLM e LM Studio (nessuna chiave o server in questa prova), header
`anthropic-beta` sulla rotta di integrazione con la lista di header ammessi di Bifrost,
blocchi `redacted_thinking`.

### Chiavi dirette

Verificate il 2026-12-17 per [ADR-0032](../adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md)
con `python3 spec/tools/probe_bifrost_direct_keys.py`: un Bifrost di prova della stessa
versione, solo file di configurazione con `client.allow_direct_keys`, e un server finto che
registra la credenziale ricevuta. In Bifrost ci sono chiavi memorizzate `stored-*`, nelle
richieste chiavi dirette `direct-*` con `x-bf-direct-key: true`.

| Rotta | Credenziale che arriva al fornitore |
| --- | --- |
| `/openai_passthrough/v1/chat/completions`, `/responses`, `/embeddings` | Diretta, `Authorization: Bearer` |
| `/anthropic_passthrough/v1/messages` | Diretta, `x-api-key` |
| `/v1/chat/completions` con `openai/`, `xai/` | Diretta, `Authorization: Bearer` |
| `/v1/chat/completions` con `gemini/` | Diretta, `x-goog-api-key` (anche se mandata come `Bearer`) |
| `GET /v1/models?provider=` per le quattro famiglie | Diretta, ma l'elenco restituito è **vuoto** |
| `GET /anthropic_passthrough/v1/models`, `/openai_passthrough/v1/models`, `/genai_passthrough/v1beta/models` | Diretta, elenco nativo del fornitore con la query intatta |

- Gli header `x-bf-*` non arrivano al fornitore.
- Sulle rotte di inferenza la risposta porta `x-bifrost-routing-info-key: header-provided`
  con la chiave diretta, il nome della chiave memorizzata altrimenti. Vale anche per gli
  stream (verificato il 2026-12-17 sulle sei rotte di inferenza con `stream: true`):
  l'header arriva con la risposta, prima del primo evento. Lo mandano anche gli elenchi
  dalle passthrough; l'elenco di Bifrost (`/v1/models?provider=`) no.
- Con la chiave diretta l'elenco di Bifrost chiama il fornitore con quella chiave (una
  chiave sbagliata dà il suo `401`) ma risponde `data: []`, anche quando Bifrost ha chiavi
  memorizzate; con le chiavi memorizzate l'elenco è pieno. Le passthrough restituiscono
  l'elenco nativo. Verificato il 2026-12-17 anche sul Bifrost quotidiano: con la credenziale
  salvata la prova di connessione di Anthropic dava 0 modelli invece di 14.
- Senza `x-bf-direct-key` Bifrost usa una chiave memorizzata; se non ne ha risponde
  `400` con `type: no_key_supports_model`.
- Con `allow_direct_keys` spento e chiavi memorizzate Bifrost **ignora la chiave diretta e
  usa la sua senza dirlo**; senza chiavi memorizzate risponde `400 no_key_supports_model`.

### Configurazione dell'installazione

Verificata il 2026-12-18 per
[ADR-0034](../adr/0034-bifrost-configurato-da-file-senza-chiavi-e-senza-registro.md), con
Bifrost v2.9.1 in contenitori usa e getta. Il file è `deploy/local/bifrost-config.json`,
montato in sola lettura come `/app/data/config.json`. Tutta `/app/data`, config store SQLite
compreso, è un tmpfs, e Bifrost non ha volumi.

Nell'installazione gestita da `lgw` quel file è la base. Solo con un
[collector esplicito](../observability.md#tracce-nellinstallazione) il rendering
aggiunge il plugin `otel` in modalità HTTP con TLS verificato, senza metriche,
contenuti, corpi grezzi o intestazioni. Non cambia la regola 14.

| Impostazione | Effetto verificato |
| --- | --- |
| Config store spento (solo file) | Bifrost non carica l'autenticazione: l'API di gestione (`/api/config`, `/api/providers/{p}/keys`) risponde a chiunque |
| Config store SQLite conservato | Bifrost riapplica il file quando cambia; una chiave aggiunta con l'API resta dopo un `docker restart` e serve le richieste. Con `./config.db` lo store finisce in `/app`, fuori dal volume dei dati |
| Config store in un tmpfs | Ogni avvio, riavvio compreso, parte dal file: la chiave aggiunta con l'API sparisce. Avvio in circa 6 secondi, store di circa 70 MB |
| `auth_config` con utente e password da `env.` | API di gestione: 401 senza password, 200 con la password |
| `disable_auth_on_inference: true` | L'inferenza non chiede la password |
| `client.enforce_auth_on_inference: false` | Senza chiave diretta Bifrost risponde `400 no_key_supports_model`; acceso (il default con `auth_config`) risponde `401 virtual_key_required` senza chiamare il fornitore |
| `enable_logging` acceso (default) | Testo di richieste e risposte scritto in `logs.db` |
| `enable_logging: false`, `disable_content_logging: true` | Nessun registro: `/api/logs` risponde 404, ma `logs.db` si crea lo stesso |
| `logs_store.enabled: false` | Nessun `logs.db` |
| L'immagine dichiara `VOLUME /app/data` | Senza un mount esplicito su `/app/data` Docker crea un volume anonimo, e Compose, quando ricrea il container, gli passa il volume del container precedente, anche con un tmpfs sopra: il vecchio container va tolto una volta |

`client.enforce_governance_header` nel file viene ignorato.

### Dietro un proxy

Verificato il 2027-01-01 per l'[ADR-0067](../adr/0067-proxy-aziendale-in-uscita.md), con
Bifrost v2.9.1 in contenitori usa e getta e un proxy finto.

| Impostazione | Effetto verificato |
| --- | --- |
| Solo `HTTPS_PROXY` nell'ambiente | I provider ignorano il proxy e provano a uscire diretti. Lo usa solo lo scaricamento del catalogo |
| `"proxy_config": {"type": "environment"}` sul provider, con `HTTPS_PROXY` | Tutte le rotte passano dal proxy, in streaming e no, con un proxy `http` o `https` e con credenziali. Senza la variabile l'uscita è diretta: il file resta uno solo |
| `SSL_CERT_FILE` con una CA | Si aggiunge a quelle di sistema |
| Catalogo irraggiungibile (`getbifrost.ai/datasheet` e `/datasheet/model-parameters`, circa 35 MB) | Bifrost si ferma all'avvio |
| `getbifrost.ai` sconosciuto al DNS locale, con il proxy | Bifrost si ferma prima di provare. Con un indirizzo qualsiasi negli host del container parte: la connessione la apre il proxy, con il nome. `lgw` scrive `192.0.2.1`, che non è di nessuno (RFC 5737) |
| Catalogo sostituito da un file minimo (`framework.pricing`) | Parte senza rete, ma cambia le richieste: a Gemini arrivano le penalità che Bifrost altrimenti toglie, e a xAI non arriva più `reasoning_effort` |
| Proxy spento | `502` con `error.type` `provider_connection_failed` ed `error.error` che comincia con `dial proxy` |
| Proxy che rifiuta | Lo stesso, con `proxy refused CONNECT` |

L'adattatore traduce gli ultimi due in `proxy_unreachable` e `proxy_refused`, e tiene fuori
dalla risposta l'indirizzo del proxy.

## Regole per l'adattatore `bifrost`

1. **Anthropic e OpenAI solo sulle rotte passthrough.** L'adattatore traduce dal modello
   canonico al formato nativo del provider con le
   [mappature](canonical-mappings.md) già specificate (Messages, Responses, Chat
   Completions) e invia a `/<famiglia>_passthrough/...`.
2. **Le altre famiglie remote** (xAI e Google) passano dalla rotta unificata
   `/v1/chat/completions` con il nome `<provider>/<modello>` (`xai/…`, `gemini/…`) e la
   stessa traduzione in Chat Completions di OpenAI, con le correzioni della regola 12.
   Per ogni nuova famiglia va verificata la fedeltà prima di dichiararne le capacità.
3. **I modelli locali non passano da Bifrost**: Ollama, vLLM e LM Studio usano l'adattatore
   nativo `openai-compatible`.
4. **Mai le rotte di integrazione `/anthropic` e `/openai`**, per via del ripiego
   silenzioso.
5. **Header di risposta in lista bianca.** Verso il client passano solo gli header che il
   gateway decide (`content-type`, `x-gateway-request-id` e `retry-after`); tutto il resto
   si scarta, compresi i limiti di frequenza del provider.
6. **Header di richiesta.** L'adattatore inoltra solo gli header del provider ammessi
   dalla politica di inoltro (per esempio `anthropic-beta` per Claude Code) e non manda
   mai credenziali del client. La credenziale del provider la manda il nodo come chiave
   diretta (regola 13).
7. **Usage dalla risposta del provider**, letto dal nostro metering (invariante 2).
8. **Versione fissata.** Il docker compose usa una versione precisa. A ogni aggiornamento
   si ripete la verifica con lo script qui sotto prima di cambiare versione.
9. **I rifiuti di Bifrost hanno il loro nome.** Un errore di Bifrost stesso, che arriva
   prima del provider, porta i suoi `extra_fields` e un `type` con il motivo (per esempio
   `virtual_key_required` se la governance di Bifrost esige le sue chiavi virtuali: la
   configurazione dell'installazione lo evita con `enforce_auth_on_inference: false`).
   L'adattatore lo riconosce e lo nomina nel messaggio e nel codice dell'errore, invece
   del generico «the provider returned HTTP 401» che fa sospettare la chiave del
   fornitore. Lo stesso per una famiglia senza chiave in Bifrost, che risponde 400 senza
   `type` («failed to get config for provider») o con `type: no_key_supports_model`:
   diventa `provider_not_configured`. Un
   rifiuto di Bifrost è sempre un errore del provider, mai della richiesta. Gli errori del
   provider inoltrati da Bifrost restano generici.
10. **Elenco dei modelli solo per i nomi.** La prova di connessione del piano di controllo
    legge l'elenco per precompilare i deployment. Percorsi, nomi dei fornitori e forme delle
    risposte stanno in `lgw-adapter-bifrost::catalog`.
    - Senza credenziale chiede a Bifrost `GET /v1/models?provider=<nome>` (`gemini` per
      Google) e ne legge nome, `context_length`, `max_output_tokens` e `is_deprecated`.
      Bifrost elenca anche i prezzi: non si leggono, perché i costi vengono dai nostri
      listini (invariante 2).
    - Con la credenziale l'elenco di Bifrost torna vuoto, quindi si usa la passthrough del
      fornitore con la chiave diretta: `/anthropic_passthrough/v1/models?limit=1000` (con
      `anthropic-version`; nome, `max_input_tokens`, `max_tokens`),
      `/openai_passthrough/v1/models` (solo il nome),
      `/genai_passthrough/v1beta/models?pageSize=1000` (nome senza `models/`,
      `inputTokenLimit`, `outputTokenLimit`). xAI non ha passthrough: resta l'elenco di
      Bifrost, vuoto, e il nome del modello si scrive a mano.
    - La risposta della passthrough deve portare `x-bifrost-routing-info-key:
      header-provided`; altrimenti Bifrost ha elencato con una chiave sua e il test
      fallisce con `direct_keys_disabled`.
11. **Verso OpenAI, ragionamento e strumenti su Responses.** Su `/v1/chat/completions`
    OpenAI rifiuta `reasoning_effort` insieme agli strumenti funzione sui suoi modelli di
    ragionamento (400, «use /v1/responses or set reasoning_effort to 'none'»), e Claude
    Code chiede il ragionamento a ogni turno. Quando una richiesta tradotta verso OpenAI ha
    ragionamento e strumenti, l'adattatore la traduce in Responses e la manda a
    `/openai_passthrough/v1/responses`, senza stato
    ([regole](canonical-mappings.md#responses-verso-openai); scelta di Michele del
    2026-12-15); senza strumenti o senza ragionamento resta su Chat Completions. Fa
    eccezione `n > 1`, che solo Chat Completions conosce: lì il ragionamento si toglie con
    un avviso `parameter_dropped` sul campo `reasoning`.
12. **Correzioni per famiglia sulla rotta unificata.** Ciò che Bifrost perde senza dirlo o
    che il provider rifiuta, l'adattatore lo toglie prima, con un avviso
    `parameter_dropped` sul campo:
    - verso Google `seed` e `parallel_tool_calls: false` (con `true` nessun avviso: Gemini
      fa già così); `n > 1` si rifiuta con `unsupported_feature` anche con la capacità
      `supports_n` accesa, perché Gemini lo rifiuta o Bifrost restituisce una scelta sola;
    - verso xAI `presence_penalty` e `frequency_penalty`, `stop` quando il deployment ha
      la capacità `reasoning`; lo sforzo `minimal` diventa `low`, senza avviso.

    Il ragionamento di Gemini si legge da `reasoning_details`; la firma viaggia nell'id
    della chiamata e torna da sola, quindi il gateway non la tratta come ragionamento
    cifrato. Un errore di xAI che Bifrost incarta come testo torna con il messaggio e il
    codice di xAI. La tabella delle correzioni sta in
    `lgw-adapter-openai-compatible::chat::target`.
13. **Chiavi dirette dal nodo** (dalla 7.2,
    [ADR-0032](../adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md)). Per un provider
    con credenziale l'adattatore manda `x-bf-direct-key: true` e la chiave nell'header della
    famiglia: `Authorization: Bearer` per OpenAI e xAI, `x-api-key` per Anthropic,
    `x-goog-api-key` per Google. Vale per tutte le rotte, compreso l'elenco dei modelli della
    prova di connessione.
    - Se ha mandato una chiave diretta su una rotta di inferenza e la risposta non porta
      `x-bifrost-routing-info-key: header-provided`, Bifrost ha usato una chiave sua:
      l'adattatore non passa la risposta e restituisce un errore del provider con codice
      `bifrost_direct_keys_disabled`, scritto nel log. Il controllo si fa sugli header,
      prima dello stream. Sull'elenco dei modelli lo fa la prova di connessione
      (regola 10).
    - Bifrost va configurato con `client.allow_direct_keys: true` e senza chiavi memorizzate
      per le famiglie servite dal gateway: così una richiesta senza chiave fallisce invece
      di usare una chiave condivisa da tutta l'installazione. Nell'installazione Bifrost non
      ha stato: lo configura solo un file, senza registro delle richieste e con l'API di
      gestione protetta da password
      ([configurazione](#configurazione-dellinstallazione),
      [ADR-0034](../adr/0034-bifrost-configurato-da-file-senza-chiavi-e-senza-registro.md)).
    - Un provider senza credenziale non manda chiavi e usa quelle di Bifrost, se ce ne sono.
      Con la configurazione dell'installazione non ce ne sono: risponde
      `provider_not_configured`.

14. **Contesto della traccia** (dalla 7.6, [observability.md](../observability.md)). Con
    l'export delle tracce acceso, ogni richiesta a Bifrost porta `traceparent` e
    `tracestate` dello span del tentativo: con il plugin `otel` acceso, le span di Bifrost
    entrano nella traccia del nodo. Le rotte passthrough li passano al fornitore così come
    arrivano, la rotta unificata no (v2.9.1).

**Stato dell'adattatore (2026-12-17).** Con traduzione dal modello canonico: Anthropic verso
`/anthropic_passthrough/v1/messages` e OpenAI verso
`/openai_passthrough/v1/chat/completions` (lo stesso codice di traduzione dell'adattatore
`openai-compatible`), o verso `/openai_passthrough/v1/responses` quando la richiesta ha
ragionamento e strumenti (regola 11). xAI e Google verso la rotta unificata
`/v1/chat/completions`, con la stessa traduzione e le correzioni della regola 12. In inoltro
fedele: Messages verso Anthropic e Responses verso OpenAI. Embedding solo verso OpenAI, su
`/openai_passthrough/v1/embeddings`, con la traduzione dell'adattatore `openai-compatible`
e i vettori chiesti in base64 ([regole](canonical-model.md#embedding)), provati con
`text-embedding-3-small`; per xAI e Google l'adattatore risponde `unsupported_feature`. Su
tutte le rotte la credenziale del provider viaggia come chiave diretta (regola 13), e il
controllo di `x-bifrost-routing-info-key` vale anche per l'inoltro fedele e gli stream.

## Ripetere la verifica

Le chiavi dirette si verificano senza chiavi reali e senza costi, con un Bifrost di prova
della versione del compose di sviluppo e un server finto (serve Docker):

```bash
python3 spec/tools/probe_bifrost_direct_keys.py
```

Lo script fallisce se una rotta, anche in streaming, non usa la chiave diretta, se un
header `x-bf-*` arriva al fornitore, se il `traceparent` del nodo smette di arrivargli
intatto dalle rotte passthrough o comincia ad arrivargli dalla rotta unificata
(regola 14), se Bifrost smette di segnalare la chiave usata sulle
rotte di inferenza o se comincia a segnalarla sull'elenco dei modelli (un cambio da
recepire nell'adattatore). Il Bifrost senza chiavi memorizzate gira con il file
dell'installazione, con la stessa disposizione del compose. Lo script fallisce anche se:
- l'API di gestione risponde senza password;
- il registro delle richieste è acceso o c'è un `logs.db`;
- una chiave aggiunta con l'API resta dopo un riavvio;
- una richiesta senza chiave diretta non riceve `no_key_supports_model`;
- l'installazione usa una versione di Bifrost diversa da quella verificata;
- il compose di sviluppo non usa lo stesso file con la stessa disposizione.

Va ripetuto prima di cambiare la versione di Bifrost, nel compose di sviluppo e in quello
dell'installazione insieme.

Per la fedeltà delle rotte con i modelli veri:

Serve il Bifrost del compose di sviluppo, che come quello dell'installazione non tiene
chiavi ([development.md](../development.md#bifrost-in-locale)). Lo script legge le chiavi
dai file e le manda con ogni richiesta come chiavi dirette, nello stesso modo del nodo:

```bash
python3 spec/tools/probe_bifrost.py --anthropic-key-file ~/chiavi/anthropic \
  --openai-key-file ~/chiavi/openai
```

Lo script fa una ventina di chiamate a modelli piccoli (pochi centesimi), stampa la tabella
dei controlli per le due rotte e fallisce se la rotta passthrough non è fedele. Non legge
né stampa chiavi. Con `--ollama-model nimble:latest` aggiunge i controlli su un modello
Ollama aggiunto dall'interfaccia di Bifrost ([Ollama](#ollama)); con
`--google-model gemini-3-flash-preview` e `--xai-model grok-4.3` quelli sulla rotta unificata
per Google e xAI (una decina di chiamate ciascuno), con le chiavi in `--google-key-file` e
`--xai-key-file`. `--skip-passthrough` salta Anthropic e OpenAI.
