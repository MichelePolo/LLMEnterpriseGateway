# Specifica: gateway MCP

**Stato: contratto 0.1 (fase 9.3), implementato: piano di controllo, nodo, console e `lgw client`.
Provato con Claude Code e Codex veri ([clients.md](../clients.md))**
([ADR-0064](../adr/0064-gateway-mcp.md),
[definizioni](../../spec/schemas/mcp/0.1/vectors.schema.json),
[implementazione di riferimento](../../spec/tools/mcp.py),
[casi di prova](../../spec/fixtures/mcp/0.1/vectors.json)). Il nodo deve dare la risposta
dell'implementazione di riferimento per ogni caso.

Il gateway sta fra un agente e i server MCP. Un admin registra un server, approva gli elementi
che offre e lo assegna ai progetti; il nodo lo espone su `/mcp/{nome}` con la chiave del
gateway. Il protocollo è quello della
[specifica MCP](https://modelcontextprotocol.io/specification/2026-07-28): qui c'è solo quello
che il gateway aggiunge o toglie.

## Parole

| Parola | Significato |
| --- | --- |
| Elemento | Uno strumento (`tool`), una risorsa (`resource`), un modello di indirizzo (`resource_template`) o un prompt (`prompt`) |
| Definizione | Quello che il server dichiara di un elemento: nome, descrizione, schema degli argomenti |
| Catalogo | Gli elementi letti dal server, ognuno con il suo stato, e le istruzioni generali |
| Protocollo nuovo | La versione `2026-07-28`: ogni richiesta porta versione e capacità in `_meta` |
| Protocollo vecchio | Le versioni `2025-11-25`, `2025-06-18` e `2025-03-26`, che cominciano con `initialize` |

## Il server registrato

Risorsa `/organizations/{org}/mcp-servers` dell'Admin API
([admin-api.md](admin-api.md#server-mcp)).

| Campo | Regola |
| --- | --- |
| `name` | `^[a-z0-9]([a-z0-9_-]{0,61}[a-z0-9])?$`, senza `__`, unico nell'organizzazione. Non si cambia: sta negli indirizzi dei client e nelle regole dei guardrail |
| `url` | `http` o `https`, dentro le [regole di uscita](../adr/0038-controlli-di-rete-a-ogni-connessione.md). Senza frammento, utente e password. Un segreto nella query si vede: va in `credential`. Cambiarlo richiede di riscrivere la credenziale |
| `credential`, `credential_header` | Senza header parte come `Authorization: Bearer`; con un header, il valore così com'è. Non sono ammessi `Host`, `Cookie`, `Connection`, gli header `Content-*`, `Accept*`, `Mcp-*` e quelli di trasporto |
| `on_premises` | Il server è in casa. Obbligatorio: nessun valore di partenza |
| `all_projects`, `project_ids` | Chi lo usa. All'inizio nessuno |
| `elicitation` | Il server può fare domande alla persona. All'inizio falso |
| `timeout_ms` | Durata massima di una chiamata: 60000, da 1000 a 600000 |
| `enabled` | Spento, il server esce dallo snapshot |

## Il catalogo

La lettura chiama il server con la credenziale registrata: scopre il protocollo, poi scarica
tutte le pagine dei quattro elenchi. La fa un nodo
([configuration.md](configuration.md#lettura-dei-cataloghi-mcp-dai-nodi)); senza un nodo adatto,
il piano di controllo. Parte quando l'admin la chiede e una volta al giorno. Una lettura fallita
non cambia il catalogo. Se intanto l'admin cambia indirizzo o credenziale, quello che è stato
letto si scarta (`409 mcp_server_changed`).

**Quale protocollo parla il server.** La lettura chiede `server/discover` con il protocollo nuovo:

1. il server elenca le sue versioni, nel risultato o nell'errore `-32022`: vale l'elenco. Senza
   una versione in comune la lettura fallisce;
2. risponde `-32020` o `-32021`: è un server nuovo che rifiuta la richiesta, e la lettura fallisce;
3. risponde `401` o `403`, o non si raggiunge: la lettura fallisce, senza altri tentativi;
4. qualunque altra risposta: è un server vecchio, e si passa a `initialize`.

Si chiedono solo gli elenchi che il server dichiara fra le sue capacità. Una sessione aperta per
leggere si chiude alla fine. Uno stream interrotto non si riprende.

**Che cosa si tiene di una definizione.** Solo questi campi; il resto si scarta, icone e `_meta`
comprese, perché l'admin deve vedere tutto quello che poi arriva al modello.

| Elemento | Campi |
| --- | --- |
| `tool` | `name`, `title`, `description`, `inputSchema`, `outputSchema`, `annotations` |
| `resource` | `uri`, `name`, `title`, `description`, `mimeType`, `size`, `annotations` |
| `resource_template` | `uriTemplate`, `name`, `title`, `description`, `mimeType`, `annotations` |
| `prompt` | `name`, `title`, `description`, `arguments` (di ognuno `name`, `title`, `description`, `required`) |

Si scarta anche un campo facoltativo del tipo sbagliato, e un argomento senza nome.

La **chiave** di un elemento è il suo `name`, `uri` o `uriTemplate`.

**Stato.** `new` (mai approvato), `approved`, `changed` (la definizione letta è diversa da quella
approvata), `missing` (approvato, ma il server non lo dichiara più). Le istruzioni generali hanno
gli stessi stati, e finché non sono approvate non si mostrano.

**Approvare** vuol dire indicare l'elemento e l'impronta della definizione vista (`digest`). Se
nel frattempo una lettura l'ha cambiata, la risposta è `409 mcp_definition_changed` e non si
approva niente. Così non si approva un testo diverso da quello letto. Togliere l'approvazione fa
uscire l'elemento dagli elenchi al prossimo snapshot.

**Che cosa non si può approvare.** L'elemento compare con un `problem`:

| `problem` | Motivo |
| --- | --- |
| `invalid_name` | Nome di strumento o prompt fuori da `^[A-Za-z0-9_.-]{1,128}$`; risorsa o modello senza nome |
| `invalid_schema` | `inputSchema` non è uno schema di tipo `object` |
| `invalid_parameter_header` | Un `x-mcp-header` che non segue le regole della specifica |
| `invalid_uri` | Indirizzo senza schema, con spazi o caratteri di controllo, codificato male o due volte, o oltre 2048 caratteri |
| `unsupported_template` | Modello con operatori diversi da `{x}` e `{+x}`, con due variabili attaccate, con la stessa variabile due volte o senza uno schema scritto per intero |
| `too_large` | Definizione oltre 64 KiB, o con più di 64 livelli annidati |
| `duplicate` | Chiave ripetuta nello stesso elenco |

Un server ha al massimo 200 elementi approvati e 512 KiB di definizioni approvate
(`422 mcp_catalog_too_large`). Una lettura si ferma a 1000 elementi o 4 MiB, e lo dice
(`truncated`): in quel caso nessun elemento diventa `missing`.

### Modelli di indirizzo

Un indirizzo si legge se è una risorsa approvata, carattere per carattere, o se corrisponde a un
modello approvato:

- `{x}` vale uno o più caratteri senza `/`, `?` e `#`, nemmeno codificati (`%2F`, `%3F`, `%23`);
- `{+x}` vale uno o più caratteri senza `?` e `#`, nemmeno codificati, quindi anche più segmenti;
- il resto deve essere uguale, maiuscole comprese.

Prima del confronto si rifiuta un indirizzo oltre 2048 caratteri o con spazi. Poi si decodifica
una volta, e si rifiuta se:

- un `%` non apre una coppia esadecimale, o i byte non sono UTF-8;
- dopo la decodifica c'è ancora una coppia: codificato due volte (`%252F`), non si sa quale
  lettura farà il server;
- ha caratteri di controllo, `\`, oppure un segmento `.` o `..`.

Un valore di `{+x}` non ha segmenti vuoti: né `a//b`, né `/a`, né `a/`. Unire `/etc/passwd` a una
cartella porta spesso fuori dalla cartella. Due eccezioni: può cominciare con `schema://`, e con
una barra se nel modello lo precede solo lo schema (`file://{+path}`).

Se l'host lo scrive il client e non il modello, deve avere una sola scrittura; altrimenti una
regola su `file:///a` non vedrebbe `file://localhost/a`. Vale anche per lo schema con cui può
cominciare un valore di `{+x}`:

- con `file:` l'host è vuoto;
- con `http`, `https`, `ws`, `wss` e `ftp` è un nome minuscolo o un IPv4 in quattro numeri, senza
  porta, utente o punto finale;
- gli altri schemi sono del server: in `users://{id}` quella parte è un identificativo.

Dopo un `?` un valore non contiene `&`, `;`, `=` e `+`, se non codificati: non può aggiungere un
parametro.

Il server riceve l'indirizzo come l'ha scritto il client. Il controllo limita che cosa si può
chiedere, non sostituisce quello del server: se per il server `SEGRETA.md` e `segreta.md` sono
lo stesso file, il gateway non lo sa.

## L'indirizzo sul nodo

`POST /mcp/{nome}`, con la chiave in `Authorization: Bearer` o `x-api-key`. Il corpo è un solo
messaggio JSON-RPC, con il [limite degli altri endpoint](inference-api.md#limite-delle-richieste).
Il Caddy che scrive `lgw` manda ai nodi `/v1/*` e `/mcp/*`; un altro proxy deve fare lo stesso.

| Caso | Risposta |
| --- | --- |
| `GET`, `DELETE` | `405` |
| Header `Origin` | `403`: nessun browser chiama questo indirizzo |
| Chiave assente o non valida | `401`, senza l'indirizzo di un server di autorizzazione: la CLI non deve proporre un accesso OAuth |
| Server sconosciuto, spento o non assegnato al progetto | `404`, la stessa risposta |
| Corpo non leggibile | `400`, `-32700` |
| Più messaggi in un corpo, o un messaggio che non è una richiesta o una notifica | `400`, `-32600` |
| Notifica | `202` senza corpo; non arriva al server |
| Corpo oltre il limite | `413` |
| Nodo senza configurazione | `503`, `-32603` |

`401`, `404` e `413` portano un errore JSON-RPC `-32600` con `id: null`: quello che conta per il
client è lo stato HTTP.

**Quale protocollo.** Se `params._meta` ha `io.modelcontextprotocol/protocolVersion`, o l'header
`MCP-Protocol-Version` è `2026-07-28`, è quello nuovo. Altrimenti è quello vecchio.

### Protocollo nuovo

I controlli, in quest'ordine:

1. `MCP-Protocol-Version`, `Mcp-Method` e, dove serve, `Mcp-Name` ci sono e dicono le stesse
   cose del corpo: altrimenti `400`, `-32020`. `Mcp-Name` si decodifica prima del confronto;
2. la versione è `2026-07-28`: altrimenti `400`, `-32022`, con l'elenco delle versioni;
3. `clientCapabilities` c'è: altrimenti `400`, `-32602`;
4. il metodo è servito: altrimenti `404`, `-32601`;
5. per uno strumento con `x-mcp-header`, gli header `Mcp-Param-*` corrispondono agli argomenti:
   altrimenti `400`, `-32020`.

Metodi: `server/discover`, `tools/list`, `resources/list`, `resources/templates/list`,
`prompts/list`, `tools/call`, `resources/read`, `prompts/get`. Ogni risultato porta
`resultType`. Gli elenchi e `server/discover` portano `ttlMs: 60000` e `cacheScope: "private"`,
perché dipendono dalla chiave.

### Protocollo vecchio

- `initialize` risponde con la versione chiesta, se è una delle tre, altrimenti con
  `2025-11-25`. **Nessuna sessione:** niente `Mcp-Session-Id`, e quello che il client manda si
  ignora.
- Senza `MCP-Protocol-Version` si assume `2025-03-26`. Una versione sconosciuta riceve `400`.
- Metodi: quelli del protocollo nuovo tranne `server/discover`, più `ping`. Un metodo
  sconosciuto riceve `-32601` con stato **200**: per questi client un `404` vuol dire sessione
  scaduta.
- I risultati non portano `resultType`, `ttlMs` e `cacheScope`.

### Elenchi

Il nodo li risponde dal catalogo approvato, senza chiamare il server: un elemento c'è se è
approvato, se nessuna [policy](#policy) lo vieta e se nessun [guardrail](#guardrail) lo ferma
sempre. Sono in ordine di chiave, per byte, e in una pagina sola: un `cursor` riceve `-32602`.
Si dichiara solo la capacità di cui c'è almeno un elemento; le istruzioni ci sono se approvate.
`serverInfo` ha il nome registrato del server e la versione del gateway.

### Chiamate

`tools/call`, `resources/read` e `prompts/get`, nell'ordine:

1. **elemento.** Se non è nell'elenco che quella chiave vedrebbe, `-32602` con stato 200 e lo
   stesso testo per ogni motivo. Con il protocollo vecchio una risorsa riceve `-32002`;
2. **guardrail** sulla richiesta;
3. **limite** di chiamate;
4. **server.**

**Quando il gateway ferma una chiamata.** `tools/call` riceve un risultato con `isError: true` e
un blocco di testo che comincia con `[gateway]`: il modello lo legge e la sessione continua.
`resources/read` e `prompts/get` ricevono un errore. Stato 200 in tutti e due i casi.

| `data.code` | Codice JSON-RPC | Quando |
| --- | --- | --- |
| `guardrail_blocked` | 40001 | Una regola ha bloccato. Il testo ne porta livello e nome |
| `rate_limited` | 42901 | Limite `mcp_calls` superato. Il testo dice fra quanti secondi riprovare |
| `server_unavailable` | 50201 | Il server non risponde o dà un errore HTTP `429` o `5xx`, le regole di uscita non lo ammettono, o il nodo non riesce a leggerne la credenziale |
| `server_unauthorized` | 50202 | Il server non accetta la credenziale registrata |
| `server_invalid_response` | 50203 | La risposta non segue il protocollo |
| `response_too_large` | 50204 | Risposta oltre 5 MiB, avanzamento compreso |
| `input_not_allowed` | 50205 | Il server chiede qualcosa alla persona e non si può ([sotto](#domande-alla-persona)) |
| `timeout` | 50401 | Superato `timeout_ms`, handshake compreso. L'azione può essere avvenuta lo stesso |

I codici stanno fuori dall'intervallo riservato da JSON-RPC, come chiede la specifica. Un errore
JSON-RPC **del server** torna con il suo codice e il suo messaggio, senza `data`; un codice fra
`-32020` e `-32099` diventa `server_invalid_response`, perché parla del gateway e non del client.

**Avanzamento.** Se il client manda un `progressToken`, la risposta è uno stream SSE e il nodo
gira le notifiche di avanzamento con il token del client. Le altre notifiche non passano.
Il token è un intero o una stringa fino a 256 byte; altrimenti la chiamata riceve `-32602`. Se il
client non legge, il nodo ne tiene 64 e scarta le successive: il risultato arriva comunque.
Senza token la risposta è JSON. Se il client chiude la connessione, il nodo annulla la chiamata:
chiude la sua, e a un server vecchio manda `notifications/cancelled`.

### Domande alla persona

Un server nuovo può rispondere `input_required`. Passa al client, con `requestState` intatto,
solo se `elicitation` è acceso, il client ha dichiarato quella capacità e ogni domanda è una
`elicitation/create`. In ogni altro caso il nodo non dichiara la capacità al server, e se il
server chiede lo stesso la chiamata finisce con `input_not_allowed`. Della capacità del client
arrivano al server solo `form` e `url`, come oggetti vuoti: i guardrail non la leggono, e non deve
poter portare altro testo.

La domanda passa dai guardrail `response`, la risposta della persona da quelli `request`.

## Verso il server

Parte questo, e niente altro:

- `Content-Type`, `Accept`, gli header del protocollo, la credenziale, `User-Agent` del gateway;
- `params` ricostruito: `name` e `arguments`, oppure `uri`, più `inputResponses` e
  `requestState` quando servono;
- con un server nuovo, `_meta` con versione, `clientInfo` del gateway e capacità. Gli header
  `Mcp-Param-*` li calcola il nodo dagli argomenti e dallo schema approvato;
- un `progressToken` del nodo, se il client ne aveva mandato uno.

Con un server **vecchio** il nodo fa `initialize` e `notifications/initialized`. Se il server
assegna una sessione, il nodo la tiene per la coppia server e chiave del gateway, la chiude dopo
10 minuti senza chiamate e ne tiene al massimo 1000, chiudendo quella ferma da più tempo. Un
`404` a una chiamata con sessione la fa riaprire e ripetere, una volta sola. Un cambio di
indirizzo o di credenziale nello snapshot chiude le sessioni di quel server; il nodo che si ferma
in ordine le chiude tutte.

**Quando il protocollo del catalogo non vale più.** Il nodo chiede `server/discover` al server, con
le [regole della lettura](#il-catalogo), se:

- alla chiamata con il protocollo nuovo risponde `400`, `404` o `405`, senza un risultato e senza
  l'errore `-32020` o `-32021`;
- rifiuta `initialize`, con un errore del protocollo o uno stato `4xx`;
- il catalogo non dice quale protocollo parla.

Se il protocollo è l'altro, la chiamata parte una volta con quello: la prima è stata rifiutata,
non eseguita. Il nodo se lo ricorda finché il server non cambia o una lettura non dice altro.

Nessun altro nuovo tentativo, nessun redirect, regole di uscita a ogni connessione. A una
richiesta del server (`sampling/createMessage`, `roots/list`, `elicitation/create`) il nodo
risponde `-32601`, a `ping` risponde.

Del risultato passano tutti i campi tranne `_meta`. Senza `contents` (risorsa) o `messages`
(prompt) è `server_invalid_response`; uno strumento senza `content` ne riceve uno vuoto. Un client
nuovo riceve sempre `resultType`, e per una risorsa `cacheScope: "private"` e `ttlMs`, 0 se il
server non lo dà. Un client vecchio non riceve nessuno dei tre.

## Policy

Azioni `call_tool`, `read_resource` e `get_prompt` della
[parte MCP](../../spec/cedar/mcp.cedarschema) dello schema Cedar, che si somma a
[quella dei modelli](../../spec/cedar/gateway.cedarschema):

| Risorsa | Attributi |
| --- | --- |
| `McpTool`, `McpPrompt` | `server`, `name`, `local` |
| `McpResource` | `server`, `uri`, `local` |

Ognuna sta dentro un `McpServer`: `resource in Lgw::McpServer::"mcp_..."` vale per tutto il
server. L'identificativo di un elemento è `mcp_.../nome`, ma gli attributi sono più comodi. Il contesto ha `hour` e `weekday`. Per un modello di indirizzo
`uri` è il modello negli elenchi e l'indirizzo vero nella lettura.

Un indirizzo si può scrivere in più modi: `segreta.md` e `segret%61.md` sono lo stesso. `uri` è
sempre quello decodificato, e nelle regole si scrive così: `a b.md`. Una regola su `uri` con
`a%20b.md` non fermerebbe nulla, quindi non è valida. Una risorsa vietata non si legge nemmeno
attraverso un modello che la comprende, e un modello vietato non ammette nessun indirizzo.

Una regola si controlla con lo schema completo e poi, se non passa, con la sola parte dei
modelli: in quel caso è valida e vale solo per i modelli. Per gli attributi degli strumenti serve
nominare l'azione o il tipo: `resource is Lgw::McpTool`. `applies_to` dell'Admin API dice per che
cosa vale una policy. Una regola che non può valere per nessuna richiesta non è valida.

## Guardrail

Le [regole](guardrails.md) di organizzazione, progetto e chiave valgono anche qui.

| | Che cosa leggono |
| --- | --- |
| `request` | Ogni stringa e ogni intero di `params` che parte verso il server. L'indirizzo di una risorsa si legge decodificato, come nelle policy |
| `response` | Ogni stringa e ogni intero del risultato, dell'errore del server e delle notifiche di avanzamento |

- `flag` prosegue. `block` ferma. `local` ferma se il server non è `on_premises`.
- `tools` confronta `mcp__{server}__{strumento}` alla chiamata, qualunque sia il suo `on`. Con
  `block`, o con `local` e un server fuori casa, lo strumento non compare nell'elenco, e chiamarlo
  dà la risposta di uno strumento che non esiste.
- Un blocco sul risultato ne ferma tutto. L'azione sul server è già avvenuta, e il testo lo dice.
- Ogni notifica di avanzamento si legge da sola, prima di mandarla. Se una regola la blocca, la
  chiamata finisce lì e il nodo la annulla.
- Il contenuto binario si dichiara in `unread`: `image` per le immagini, `document` per audio e
  `blob`. Vale solo dove il protocollo mette i contenuti (`content`, `contents`, `messages`): in
  `arguments` e in `structuredContent` si legge tutto.
- Come per i modelli, i nomi dei campi non si leggono, e un testo con una `\` si legge anche con
  gli escape decodificati.
- Se il controllo non si può fare, la chiamata non parte o il risultato non arriva:
  `guardrail_blocked`.

## Che cosa resta scritto

Un evento `lgw.mcp.called` per ogni chiamata a un server assegnato al progetto
([schema](../../spec/schemas/events/0.1/mcp-call.schema.json)), anche rifiutata. Gli elenchi non
producono eventi, e nemmeno una richiesta che non segue il protocollo.

- `item` c'è solo se l'elemento è nel catalogo approvato: un nome inventato può contenere
  qualunque testo. Per una risorsa letta con un modello è il **modello**.
- Mai argomenti, risultati, indirizzi letti o messaggi del server.
- Uno strumento tolto dall'elenco da un guardrail o da una policy ha `guardrail_blocked` o
  `policy`, anche se il client legge che non esiste.
- `client_aborted` vuol dire che il client se n'è andato: l'azione può essere avvenuta lo stesso.
- Per ogni policy che ha vietato la chiamata il piano di controllo scrive una voce di audit
  `mcp.denied`, con la chiave come attore.

Il limite `mcp_calls` conta le chiamate arrivate al passo 4. Non entra in `requests`, e i budget
non lo guardano.
