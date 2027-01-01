# Specifica: configurazione, snapshot e primo avvio

**Stato: snapshot v0.13 e protocollo di distribuzione implementati; il nodo legge la v0.13 e,
dalla sua copia su disco, la v0.12. Le prove di capacità della distribuzione 0.7 (fase 8.3)
le affida il piano di controllo e le esegue il nodo**
([JSON Schema](../../spec/schemas/snapshot/0.13/snapshot.schema.json),
[esempio](../../spec/fixtures/snapshot/0.13/example.json),
[contratto della distribuzione](../../spec/openapi/distribution.yaml)). Da specificare:
schema dell'export della configurazione.

## Tre tipi di configurazione

| Tipo | Dove vive | Chi la cambia |
| --- | --- | --- |
| Parametri di avvio | Variabili d'ambiente o file minimo | Chi installa |
| Stato desiderato | Config Store (DB relazionale), versionato | Dashboard tramite Admin API |
| Snapshot | Memoria dei nodi del piano dati | Config Distributor |

### Parametri di avvio (gli unici fuori dalla dashboard)

| Parametro | Esempio di nome | Note |
| --- | --- | --- |
| Indirizzo del database | `GATEWAY_DATABASE_URL` | |
| Chiave di cifratura master | `GATEWAY_MASTER_KEY` | Un riferimento a un KMS arriverà dopo |
| URL pubblico | `GATEWAY_PUBLIC_URL` | Serve per i redirect OIDC e i link |

Nomi confermati dallo scheletro ([`crates/config`](../../crates/config/src/lib.rs)). Il
`control-plane` legge anche `GATEWAY_ADMIN_LISTEN` (predefinito `0.0.0.0:8081`), dove
serve l'Admin API, la distribuzione ai nodi e, compilato con la feature `console`, la
console ([ADR-0037](../adr/0037-console-servita-dal-control-plane.md)), e
`GATEWAY_BIFROST_URL`, l'indirizzo del sidecar Bifrost scritto negli snapshot, uguale su
ogni nodo salvo quelli che hanno il proprio, [sotto](#bifrost-del-nodo) (predefinito
`http://127.0.0.1:8090`). `GATEWAY_SETUP_TOKEN_FILE`, facoltativo, è il file in cui
scrive il token di setup invece del log ([primo avvio](#primo-avvio),
[ADR-0044](../adr/0044-comando-lgw.md)).

Un nodo `gateway` non legge il database: gli servono solo `GATEWAY_CONTROL_PLANE_URL`, da
cui scarica lo snapshot, `GATEWAY_LISTEN` (predefinito `0.0.0.0:8080`) e
`GATEWAY_SNAPSHOT_PATH`, il percorso della copia locale dello snapshot,
`GATEWAY_NODE_TOKEN`, la credenziale con cui il nodo si presenta al piano di controllo, e
`GATEWAY_SNAPSHOT_PUBLIC_KEY`, la chiave pubblica con cui verifica la firma degli snapshot
([ADR-0020](../adr/0020-firma-snapshot-e-credenziale-dei-nodi.md)). Token e chiave si
ottengono dall'Admin API (`/installation/nodes`, `/installation/snapshot-signing-key`).
Con `GATEWAY_CONTROL_PLANE_URL` impostato, token e chiave sono obbligatori: il nodo non
parte piuttosto che applicare snapshot non verificati. L'URL deve essere `https://`, salvo
`localhost`, `127.0.0.0/8` e `::1`: con un URL `http://` di un altro host il nodo
rifiuta di partire, con un messaggio che lo dice
([ADR-0038](../adr/0038-controlli-di-rete-a-ogni-connessione.md)). Così il `304` arriva dal piano di controllo autenticato e il token
del nodo non viaggia in chiaro. Senza URL il nodo serve il file di
`GATEWAY_SNAPSHOT_PATH` così com'è, solo per lo sviluppo. `GATEWAY_SPOOL_DIR` è la
cartella del buffer su disco degli eventi di consumo in attesa del piano di controllo
([ADR-0013](../adr/0013-eventi-senza-broker.md)); se manca è `events/` accanto alla copia
dello snapshot, altrimenti `./lgw-events`. Dentro c'è `payloads/`, il buffer dei payload
registrati, leggibile solo dall'utente del nodo
([ADR-0025](../adr/0025-cattura-e-archivio-dei-payload.md)). `GATEWAY_COUNTER_STORE_URL` (`redis://` o
`rediss://`, facoltativo) è lo store dei contatori condiviso fra i nodi
([ADR-0011](../adr/0011-store-contatori-protocollo-redis.md),
[ADR-0024](../adr/0024-limiti-e-budget-sui-nodi.md),
[ADR-0042](../adr/0042-richieste-contate-nello-store-all-ammissione.md)): serve con più di un nodo. Deve
eseguire script Lua ed essere un'istanza sola, non un cluster. Il nodo prova a collegarsi
per al massimo 3 secondi prima di servire; se manca o non risponde ogni nodo applica i
limiti con i propri conteggi e riprova ogni 5 secondi. `GATEWAY_SHUTDOWN_DELAY_SECONDS`
regola il [ritiro ordinato](#ritiro-ordinato-del-nodo).

### Proxy in uscita

Nodo e piano di controllo leggono all'avvio gli stessi tre parametri, tutti facoltativi
([ADR-0067](../adr/0067-proxy-aziendale-in-uscita.md)). In un'installazione li scrive `lgw`.

| Parametro | Valore |
| --- | --- |
| `GATEWAY_OUTBOUND_PROXY` | L'URL del proxy, `http` o `https`, senza credenziali |
| `GATEWAY_OUTBOUND_PROXY_AUTH` | `utente:password`. Vale solo con il proxy |
| `GATEWAY_OUTBOUND_CA_FILE` | Un file PEM con le CA da aggiungere a quelle di sistema |

Un valore non valido impedisce l'avvio, con un messaggio che nomina i parametri e non li
ripete. Le variabili d'ambiente del proxy (`HTTPS_PROXY` e simili) restano ignorate: se ci
sono e manca il parametro, il processo lo scrive nel log.

Con un proxy, ogni destinazione scelta da un admin segue una sola strada:

| Destinazione | Strada |
| --- | --- |
| Metadati cloud e link-local | Rifiutata |
| Indirizzo o nome nella lista di uscita | Diretta |
| Indirizzo interno fuori dalla lista | Rifiutata |
| Indirizzo pubblico, o nome che il DNS locale non conosce | Proxy, solo `https` |
| Nome senza punto, o che finisce in `.internal`, `.local`, `.localhost`, `.home.arpa`, che il DNS locale non conosce | Rifiutata |

Il piano di controllo e il collector OpenTelemetry, che non sceglie un admin, sono diretti
quando sono interni, senza bisogno di una voce. Un proxy spento o che rifiuta dà gli errori
`proxy_unreachable` e `proxy_refused`: la richiesta non esce mai direttamente.

### Bifrost del nodo

`GATEWAY_BIFROST_URL`, facoltativo anche sul nodo, è l'indirizzo del suo sidecar Bifrost:
prende il posto di `sidecars.bifrost` dello snapshot, che è uguale per ogni nodo. Serve
quando sullo stesso host girano due nodi, ognuno con il suo Bifrost, come i due slot di
un'installazione di `lgw`
([ADR-0043](../adr/0043-installazione-di-produzione-con-caddy-e-slot.md)). Vale solo per
il nodo che lo legge: la copia dello snapshot su disco resta quella firmata. Uno snapshot
senza `sidecars.bifrost` non ha provider che passano da Bifrost, e il parametro non
cambia nulla.

### Ritiro ordinato del nodo

Al primo SIGTERM o SIGINT il nodo si ritira in tre tempi
([ADR-0043](../adr/0043-installazione-di-produzione-con-caddy-e-slot.md)):

1. **Avviso.** `/readyz` risponde subito `503`, e il nodo continua a servire come prima,
   anche le connessioni nuove, per `GATEWAY_SHUTDOWN_DELAY_SECONDS` secondi. È il tempo
   perché il proxy davanti se ne accorga e mandi le richieste nuove a un altro nodo.
   `/healthz` resta `200`: il processo è vivo.
2. **Chiusura.** Il nodo smette di accettare connessioni e aspetta la fine delle richieste
   in corso, stream compresi, senza un tempo massimo suo.
3. **Eventi.** Scrive nel buffer su disco gli eventi di consumo ancora in memoria, poi
   tenta un ultimo invio al piano di controllo, per al massimo 10 secondi, ed esce con
   codice `0`. Quello che non è partito resta nel buffer e parte al prossimo avvio con la
   stessa cartella. Il log dice quale dei due casi: tutto consegnato (`info`) o quanti
   byte restano (`warn`).

`/healthz` e `/readyz` restano fuori dalla traccia delle richieste: il proxy li chiede
ogni secondo, e il `503` dell'avviso è voluto, non una richiesta fallita.

Il tempo massimo lo decide chi gestisce il processo: la compose di `lgw` aspetta, prima
del SIGKILL, quanto può durare una richiesta verso un provider. Un secondo segnale durante
il ritiro salta le attese: il nodo chiude le connessioni ancora aperte, scrive su disco gli
eventi in memoria ed esce.

`GATEWAY_SHUTDOWN_DELAY_SECONDS` è un intero fra `0` e `60`, predefinito `5`; un altro
valore ferma l'avvio con un messaggio. Con `0` il nodo salta l'avviso, come prima della
fase 7.5. Il predefinito copre un proxy che controlla `/readyz` ogni secondo, come il Caddy
di `lgw`, con margine.

## Stato desiderato e versioni

- Ogni modifica dall'Admin API crea una versione immutabile con autore, data e motivo.
- Ogni versione conserva il suo [documento](#documento-di-una-versione): due versioni si
  confrontano, una si esporta in JSON.
- Tornare a una versione vuol dire riapplicarla come versione nuova, senza riaprire accessi
  ([admin-api.md](admin-api.md#confronto-e-ritorno-a-una-versione)).
- L'importazione non è ancora implementata: userà lo stesso documento.

### Documento di una versione

La configurazione di un'organizzazione a una versione
([ADR-0066](../adr/0066-versioni-confronto-e-rollback.md)). Lo schema è
[configuration.schema.json](../../spec/schemas/configuration/0.1/configuration.schema.json),
versione `0.1.0`.

- **Dentro:** organizzazione, progetti, provider, deployment, modelli e rotte, policy, listini,
  identity provider, server MCP con i digest degli elementi approvati; limiti, politica di
  logging e guardrail dell'organizzazione e dei progetti.
- **Fuori:** chiavi e ciò che è agganciato a una chiave, membri e inviti; salute, capacità
  osservate e consumi, che non sono configurazione.
- **Niente segreti:** di una credenziale c'è solo `has_credential`.
- **Risorse per identificativo**, non in elenco: `/resources/models/mdl_.../route`. Così una
  risorsa in più non sposta le altre nel confronto.
- **Esportato** ha in più `source_version` ed `exported_at`, che il confronto ignora.

Il documento si scrive nella stessa transazione della modifica. Due versioni con la stessa
configurazione, per esempio prima e dopo una chiave nuova, ne condividono uno, riconosciuto dal
digest. Le versioni nate prima della fase 10.1 non ne hanno; quella corrente lo riceve al primo
avvio dopo l'aggiornamento. Una colonna nuova nelle tabelle della configurazione va messa nel
documento, o esclusa di proposito: un test confronta i due elenchi.

## Snapshot

Il Config Distributor compila lo stato desiderato in uno snapshot per il piano dati:

- Immutabile e identificato da versione e hash.
- Contiene solo ciò che serve al percorso caldo: hash delle chiavi, rotte risolte, limiti
  di ogni livello, politica di logging effettiva, testo delle policy, listini, credenziali
  cifrate per i nodi.
- La politica di logging arriva già risolta. I limiti no: ogni livello porta i suoi e il
  nodo applica quelli della catena della chiave, perché il budget di un'organizzazione è
  condiviso. Le policy il nodo le compila una volta per snapshot.
- I nodi lo sostituiscono in modo atomico; un nodo senza snapshot valido non si dichiara
  pronto.
- La configurazione di Bifrost non la genera il piano di controllo: è un file fisso
  dell'installazione, uguale per ogni nodo e senza chiavi, perché le credenziali le manda
  il nodo a ogni richiesta
  ([ADR-0032](../adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md),
  [ADR-0034](../adr/0034-bifrost-configurato-da-file-senza-chiavi-e-senza-registro.md)).

Contenuto della versione 0.1, quanto basta alla fetta verticale della fase 5: indirizzo del
sidecar Bifrost, provider (famiglia, adattatore `bifrost` o `openai_compatible`, URL,
timeout), deployment (modello del provider e capacità con i nomi dell'Admin API), modelli
logici (rotta con strategia, bersagli, `fallback_on`, `max_attempts`), chiavi (hash
`sha256:<hex>`, tenant, stato, scadenza, modelli ammessi). Limiti, politica di logging,
policy e listini sono arrivati come campi nuovi nelle versioni minori successive.

La versione 0.2 aggiunge `organization_id` a provider, deployment e modelli logici
(invariante 6). Il nome di un modello logico è unico solo dentro la sua organizzazione: il
nodo cerca il modello con l'organizzazione della chiave, e uno snapshot in cui una rotta
punta a un deployment di un'altra organizzazione, o un deployment a un provider di
un'altra organizzazione, viene rifiutato. Senza questo campo due organizzazioni con un
modello `claude-fast` si sarebbero contese lo stesso nome.

La versione 0.3 (fase 6.4) aggiunge, tutti facoltativi:

- `prices`: per ogni deployment la voce di listino in vigore alla compilazione e tutte
  quelle future, con `effective_from`. Il nodo usa la voce più recente non successiva
  all'istante della richiesta, così un listino futuro entra in vigore senza un nuovo
  snapshot ([ADR-0023](../adr/0023-costi-listini-e-valuta.md)).
- `limits`: budget e rate limit impostati su organizzazione, progetto e chiave. Il nodo
  applica quelli di ogni livello della catena della chiave.
- `keys[].logging`: la politica di logging dei payload effettiva della chiave, già
  risolta lungo la catena ([ADR-0005](../adr/0005-logging-payload-configurabile.md)).
- `policies`: le policy Cedar abilitate, già validate dal piano di controllo
  ([ADR-0015](../adr/0015-cedar-motore-di-policy.md)); il nodo le compila una volta per
  snapshot e rifiuta uno snapshot che non riesce a compilare
  ([ADR-0026](../adr/0026-policy-cedar-sulle-destinazioni.md)).

Un nodo 0.3 tratta l'assenza come nessun prezzo (costo non calcolato), nessun limite,
solo metadati e nessuna policy. Dalla 6.4d il piano di controllo compila tutti i campi. Uno snapshot con un prezzo di un
deployment sconosciuto o di un'altra organizzazione viene rifiutato.

La versione 0.4 aggiunge `organizations`, facoltativo: per ogni organizzazione attiva le
sole impostazioni che il percorso caldo applica, nella 0.4 `disclose_deployment_header` (il nodo
aggiunge `x-gateway-deployment` alle risposte delle sue chiavi). Valuta e interruttori
dell'Admin API restano nel piano di controllo. Un'organizzazione assente vale come quella
con i valori predefiniti; due voci con lo stesso id fanno rifiutare lo snapshot. Salvare
un'organizzazione ricompila lo snapshot come ogni altra modifica.

La versione 0.5 aggiunge alle capacità dei deployment `embeddings` (6.5e): solo un
deployment che la dichiara serve `/v1/embeddings`. Come le altre capacità, assente vale
falso.

La versione 0.6 aggiunge `installation`, facoltativo, con le impostazioni
dell'installazione che i nodi applicano: nella 0.6 `node_max_disconnected_seconds`, il tempo
massimo senza contatto con il piano di controllo (minimo 300 secondi,
[ADR-0031](../adr/0031-compatibilita-snapshot-ed-eta-massima.md)). Assente vale nessun
limite, cioè il comportamento della 0.5. Si imposta in `PUT /installation/settings`, e
salvarlo ricompila lo snapshot.

La versione 0.7 aggiunge, facoltativi, le credenziali dei provider in `secrets`, cifrate per
ogni nodo attivo ([sotto](#credenziali-dei-provider)), gli header statici di ogni
provider in `providers[].extra_headers`, in chiaro perché l'Admin API li definisce non
segreti ([ADR-0032](../adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md)), e
`providers[].has_credential`, che dice quali provider hanno una credenziale. Assenti
valgono il comportamento della 0.6: il nodo non manda chiavi né header in più.

La versione 0.8 aggiunge, facoltativi, ciò che serve alla chat della console
([ADR-0036](../adr/0036-chat-nella-console.md)):

- `installation.chat`: l'emittente dei token (`issuer`, uguale a `GATEWAY_PUBLIC_URL`),
  l'origine della console (`console_origin`, schema, host e porta di `GATEWAY_PUBLIC_URL`),
  l'unica a cui il nodo risponde al CORS, e le chiavi pubbliche dei token (`token_keys`,
  JWK Ed25519, [sotto](#chiavi-dei-token-della-chat)).
- `projects`: i progetti attivi, ciascuno con la politica di logging dei payload effettiva,
  già risolta lungo la catena organizzazione → progetto. Valgono per le richieste della
  chat, che non hanno una chiave; budget e rate limit sono quelli di organizzazione e
  progetto già presenti in `limits`.
- `organizations[].chat_enabled`: falso quando l'organizzazione ha spento la chat; il nodo
  rifiuta i suoi token subito, senza aspettare che scadano.
- `documents` tra le capacità dei deployment (PDF). Il nodo la usa solo per l'elenco dei
  modelli; il router non la controlla, come nella 0.7.

Assenti valgono il comportamento della 0.7: senza `installation.chat` il nodo non accetta
token della chat e non risponde al CORS; senza `projects` nessun token è valido, perché
il progetto del token non si trova; `chat_enabled` assente vale vero; `documents` assente
vale falso, come ogni capacità.

La versione 0.9 aggiunge, facoltativi, i campi della fase 7.3:

- `installation.egress_allowlist`: la lista di uscita dell'installazione, intera, con le
  organizzazioni di ogni voce ([ADR-0038](../adr/0038-controlli-di-rete-a-ogni-connessione.md)). Il nodo la applica a ogni connessione
  verso un provider ospitato in casa (adattatore `openai_compatible`) con un resolver suo:
  risolve il nome, tiene solo gli indirizzi ammessi per l'organizzazione del provider e si
  collega a quelli, senza una seconda risoluzione. Un indirizzo IP scritto nell'URL si
  controlla prima della richiesta. Le regole sono quelle del piano di controllo: indirizzi
  pubblici sempre, privati e di loopback solo con una voce, metadati del cloud e link-local
  mai. Una connessione rifiutata è un errore del provider con codice `egress_denied`
  ([inference-api.md](inference-api.md#errori)). Questi client non usano il proxy delle
  variabili d'ambiente; con un [proxy dell'installazione](#proxy-in-uscita) vale la sua tabella. Il piano di controllo mette sempre la lista, anche vuota, e
  salvarla ricompila lo snapshot.
- `providers[].on_premises` e `deployments[].remote_execution`
  ([ADR-0039](../adr/0039-modelli-ospitati-in-casa.md)): il nodo calcola `resource.local` delle policy come
  `on_premises && !remote_execution`. Per le famiglie dei fornitori `on_premises` è sempre
  falso.

Assenti valgono il comportamento della 0.8: senza `egress_allowlist` il nodo non controlla
le connessioni (una lista vuota invece le controlla, e non ammette indirizzi privati); senza
`on_premises` vale la regola per famiglia, vero per `openai_compatible`, `ollama`, `vllm` e
`lmstudio`; `remote_execution` assente vale falso.

La versione 0.10 aggiunge, facoltativa, la capacità `streaming_tools` dei deployment
([ADR-0056](../adr/0056-prove-di-capacita.md)): strumenti nelle richieste in streaming.
Serve ai deployment che usano bene gli strumenti senza streaming e li perdono con lo
streaming, come capita ad alcuni modelli serviti da Ollama. Per una richiesta in streaming
con strumenti il router toglie dalla rotta i deployment che la hanno falsa, come fa con
`tools`.

Assente vale come `tools`, il comportamento della 0.9, in cui il router non distingueva lo
streaming. Il piano di controllo la mette solo quando è impostata.

La versione 0.11 aggiunge, facoltativa, la capacità `logprobs` dei deployment
([ADR-0058](../adr/0058-elenco-dei-campi-inoltrati-su-chat-completions.md)). Esisteva già
nell'Admin API, ma il compilatore non la metteva nello snapshot. Con la 0.11 il deployment
riceve i [campi inoltrati](inference-api.md#campi-inoltrati) che la chiedono, `logprobs` e
`top_logprobs`; senza, il nodo li toglie con un avviso. Il router non la usa per togliere
destinazioni, salvo in `strict` e `native`, dove conta l'avviso.

Assente vale falso, il comportamento della 0.10, in cui nessun campo veniva inoltrato. Il
piano di controllo la mette quando vale vero, dal valore del deployment o da quello di
partenza della famiglia.

La versione 0.12 aggiunge, facoltativi, i [guardrail](guardrails.md)
([ADR-0063](../adr/0063-guardrail-sul-contenuto.md)): `guardrails` ha un elemento per ogni
organizzazione, progetto o chiave che ha regole, come `limits`. Il nodo unisce quelle della
catena e compila le espressioni una volta, quando carica lo snapshot. Un'espressione che non
si compila rende lo snapshot non valido. Assente vale nessun controllo, il comportamento della
0.11.

Il piano di controllo controlla le regole prima di salvarle, con lo stesso codice del nodo. Se
una versione nuova non accettasse più una regola già salvata, il piano di controllo lascerebbe
fuori dallo snapshot quel livello, con un errore nel log, senza fermare le altre modifiche.

La versione 0.13 ([ADR-0064](../adr/0064-gateway-mcp.md)) aggiunge, facoltativi:

- `mcp_servers`: i server MCP accesi, ognuno con le definizioni **approvate** dei suoi elementi
  ([mcp.md](mcp.md#il-catalogo)). Quello che è stato letto e non approvato non arriva ai nodi.
  Due server con lo stesso nome nella stessa organizzazione rendono lo snapshot non valido;
- la credenziale di ogni server in `secrets`, sotto `mcp_servers`, come quelle dei provider;
- la metrica `mcp_calls` dei limiti.

Assenti valgono il comportamento della 0.12: nessun server MCP, `/mcp/{nome}` risponde sempre
`404`, e nessun limite di chiamate.

Un server con un indirizzo che le regole di uscita non ammettono più resta fuori dallo snapshot,
come un provider.

### Compatibilità tra versioni

Regole di [ADR-0031](../adr/0031-compatibilita-snapshot-ed-eta-massima.md):

- Una versione minore aggiunge solo campi facoltativi, e l'assenza di un campo vale
  esattamente il comportamento della versione precedente. Ogni paragrafo qui sopra dice
  cosa vale l'assenza dei campi che la versione aggiunge. Togliere o rinominare un campo,
  renderne uno obbligatorio o cambiare il significato dell'assenza fa una versione
  maggiore. `spec/tools/validate_documents.py` controlla che gli esempi della minore
  precedente siano validi per lo schema corrente, dopo aver sostituito `schema_version`.
- Il nodo legge la propria versione e la minore precedente, ma la precedente solo dalla
  propria copia su disco, all'avvio: riparte con lo snapshot che serviva, senza aspettare
  il piano di controllo. Dal piano di controllo accetta solo la propria versione; uno
  snapshot di un'altra viene rifiutato, scritto nel log, e il nodo continua con quello che
  ha. Una copia più vecchia di una minore, o di un'altra versione maggiore, lascia il nodo
  non pronto finché il piano di controllo non pubblica la sua versione.
- Si aggiorna prima il piano di controllo, poi i nodi. All'avvio il piano di controllo
  ricompila lo snapshot salvato se ha un'altra `schema_version`, e un nodo aggiornato dopo
  passa allo snapshot nuovo al primo contatto. Un nodo aggiornato prima resta in servizio
  con la sua copia ma non riceve modifiche finché il piano di controllo non è aggiornato.

Il nodo valida lo snapshot contro lo schema e controlla i riferimenti interni (ogni
deployment punta a un provider esistente della stessa organizzazione, ogni bersaglio a un
deployment della stessa organizzazione): uno snapshot non
valido viene rifiutato e il nodo resta non pronto.

All'avvio il nodo legge la sua copia su disco da `GATEWAY_SNAPSHOT_PATH` e la firma in
`<percorso>.sig`, e la riverifica: una copia senza firma valida viene ignorata, una della
minore precedente viene usata con un avviso nel log. Poi chiede al piano di controllo lo
snapshot corrente. Senza piano di controllo, in sviluppo, il file
lo genera `deploy/dev/make_snapshot.py` ([sviluppo](../development.md#prova-del-poc)).

### Credenziali dei provider

Regole di [ADR-0032](../adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md);
implementazione di riferimento in
[`spec/tools/snapshot_secrets.py`](../../spec/tools/snapshot_secrets.py).

- `secrets` è un JWE (RFC 7516) in serializzazione JSON generale. L'header protetto è
  `{"enc":"A256GCM","cty":"application/json"}`. Il contenuto, cifrato una volta sola con
  una chiave del contenuto di 256 bit, segue
  [secrets.schema.json](../../spec/schemas/snapshot/0.10/secrets.schema.json): la credenziale
  di ogni provider dello snapshot che ne ha una, per id del provider.
- Ogni nodo attivo è un destinatario, con `alg: A256KW` e `kid` uguale all'id del nodo: la
  chiave del contenuto avvolta con la chiave del nodo.
- La chiave del nodo è HKDF-SHA256 (RFC 5869) sul token del nodo, con salt
  `lgw-node-secrets-v1`, `info` `A256KW` e 32 byte di uscita. Il piano di controllo la
  calcola quando crea il nodo e la conserva cifrata con la chiave master; il nodo la calcola
  da `GATEWAY_NODE_TOKEN`. Il nodo non conosce il proprio id: trova la sua voce provando i
  destinatari, perché A256KW verifica l'integrità e con un'altra chiave fallisce.
- Il nodo apre `secrets` quando carica lo snapshot, dal disco o dal piano di controllo, e
  tiene le credenziali solo in memoria. Uno snapshot di cui non riesce ad aprire `secrets`
  viene applicato lo stesso: i provider con `has_credential` rispondono
  `provider_not_configured` su quel nodo senza essere chiamati, gli altri funzionano, e il
  nodo lo scrive nel log. `has_credential` esiste per questo: senza, il nodo non saprebbe
  quali provider chiamerebbe senza chiave.
- Gli `extra_headers` arrivano solo ai provider ospitati in casa: Bifrost non li passa al
  fornitore, e il compilatore non li mette negli altri.
- La chiave del contenuto cambia solo quando cambiano credenziali o destinatari. Registrare o
  revocare un nodo ricompila lo snapshot; un nodo revocato non è più tra i destinatari.
- I nodi registrati prima della 0.7 non hanno la chiave derivata: vanno registrati di
  nuovo, con un token nuovo. L'Admin API lo dice con `reads_credentials: false`, e la
  console li segna nell'elenco dei nodi.

Come il nodo usa la credenziale verso Bifrost (chiavi dirette) e verso un server ospitato in
casa è scritto in [bifrost.md](bifrost.md#regole-per-ladattatore-bifrost).

### Chiavi dei token della chat

Regole di [ADR-0036](../adr/0036-chat-nella-console.md); come il nodo verifica i token è
scritto in [inference-api.md](inference-api.md#token-della-chat).

- Il piano di controllo crea la chiave di firma Ed25519 al primo avvio che la trova
  mancante e la conserva cifrata con la chiave master, come quella degli snapshot. È
  un'altra chiave: chi ruba un token non impara nulla sulla firma degli snapshot, e
  viceversa.
- Lo snapshot porta solo la chiave pubblica, come JWK con `kid` uguale all'id della chiave.
  Ogni token dice nel suo header con quale `kid` è firmato.
- `token_keys` è un elenco per la rotazione: la chiave nuova entra nello snapshot prima di
  firmare il primo token, la vecchia ne esce solo quando i suoi token sono scaduti (15
  minuti più la tolleranza di 30 secondi). Oggi c'è una sola chiave e nessuna operazione di
  rotazione.

### Chiavi delle ricevute firmate

Regole di [ADR-0061](../adr/0061-ricevute-firmate.md), fase 9.1. Come è fatta una ricevuta
firmata è in [inference-api.md](inference-api.md#ricevuta-firmata).

- **La chiave nasce sul nodo.** Una coppia Ed25519 per nodo, in `<percorso>.receipt-key`
  accanto alla copia dello snapshot (`GATEWAY_SNAPSHOT_PATH`): un JWK (RFC 8037) leggibile solo
  dall'utente del nodo, permessi `600`. La parte privata non esce dal nodo: non è nei log, non
  è nel backup, nessuna API la restituisce. Il piano di controllo conserva solo la pubblica.
- **Il file c'è solo se la chiave è registrata.** Una chiave nuova sta in
  `<percorso>.receipt-key.next` finché il piano di controllo non la conferma, poi prende il
  posto dell'altra. Così un nodo che riparte con il piano di controllo giù firma ancora, e uno
  che si era fermato a metà riprende dalla stessa chiave.
- **Una chiave ritirata si distrugge.** Quando il nodo sa che la sua chiave è ritirata, revocata
  o rifiutata, cancella la parte privata e tiene nel file solo la pubblica: continua a
  dichiararla, ma non può più firmare, nemmeno dopo un riavvio. Un piano di controllo
  ripristinato da un backup precedente alla revoca non la può rimettere in uso.
- **Serve una cartella dati che resta.** Se si perde, il riavvio registra una chiave nuova, e
  l'elenco pubblico cresce. Senza `GATEWAY_SNAPSHOT_PATH`, o senza piano di controllo, il nodo
  non firma.
- **Un file che non si legge resta com'è.** Se uno dei due file è rovinato o non è leggibile, il
  nodo serve senza firmare e lo scrive nel log: scriverci sopra potrebbe distruggere una chiave
  buona. Per ripartire con una chiave nuova si cancellano i due file e si riavvia.

**Registrazione.** `PUT /distribution/v1/receipt-key`, con il token del nodo e una prova di
possesso: un JWS firmato con la chiave da registrare, che porta la chiave pubblica in `jwk` e
l'impronta del token del nodo in `ath`, come in DPoP (RFC 9449). Schema, implementazione di
riferimento e [casi di prova](../../spec/fixtures/receipt/0.1/registrations.json) sono quelli
della ricevuta firmata. Il piano di controllo controlla nell'ordine forma (`malformed`), header
(`header`), firma (`signature`), claims (`claims`) e token (`token`); un rifiuto è sempre
`422 receipt_key_proof_invalid`, e il motivo va solo nel suo log.

| Risposta | Che cosa vuol dire | Che cosa fa il nodo |
| --- | --- | --- |
| `204` | La chiave è attiva. Se il nodo ne aveva un'altra, è ritirata da questo momento | Firma con questa |
| `409 receipt_key_refused` | La chiave è ritirata, revocata o di un altro nodo, per esempio con una cartella dati copiata. Oppure è nuova, ma l'ultima chiave del nodo è stata revocata e nessun admin ha chiesto una rotazione | Cancella la parte privata, non firma e scrive un errore nel log. Si riparte con una rotazione |
| `404` | Il piano di controllo è più vecchio | Serve senza firmare e riprova ogni 5 minuti |
| Un altro `4xx` | La richiesta è sbagliata o il token è revocato | Come con `404`: la chiave resta sul disco |
| Nessuna risposta, o `5xx` | Non si sa se è registrata | Dopo 10 secondi riprova, con attesa crescente. Intanto non firma, nemmeno con la chiave che sta sostituendo: potrebbe essere già ritirata, e quelle ricevute risulterebbero non valide. I 10 secondi stanno nei 60 di tolleranza della verifica |

**Stato.** A ogni richiesta dello snapshot il nodo dice quale chiave usa in
`x-gateway-receipt-key`, e la risposta (`200` o `304`) ne porta lo stato in
`x-gateway-receipt-key-status`:

| Stato | Quando | Che cosa fa il nodo |
| --- | --- | --- |
| `active` | È la chiave attiva del nodo | Niente |
| `unknown` | Il piano di controllo non l'ha, per esempio dopo il ripristino di un backup | Registra di nuovo la stessa chiave, e riprende a firmare dopo il `204` |
| `rotate` | Un admin ha chiesto una chiave nuova. Vince sugli altri stati | Ne crea una, la registra, poi distrugge la vecchia |
| `retired` | È ritirata o revocata, o è di un altro nodo | Smette di firmare, cancella la parte privata e scrive un errore nel log |

- Lo stato è quello del momento della risposta: un nodo collegato sa di una rotazione o di una
  revoca entro 30 secondi, la durata del long poll. Quando registra una chiave nuova, il nodo
  chiude la richiesta aperta e ne manda subito un'altra: quella aperta non la nomina.
- Un nodo che ha solo la parte pubblica non firma, qualunque sia lo stato, finché non riceve
  `rotate`.
- Due nodi avviati per sbaglio con lo stesso token si riconoscono così: il secondo registra la
  sua chiave, ritira quella del primo, e il primo trova `retired`.
- Un `200` o un `304` senza lo stato viene da un piano di controllo più vecchio, che
  rifiuterebbe anche gli eventi con `signed_receipt`: il nodo smette di firmare finché lo stato
  non torna.
- Con un `401` il token del nodo è revocato e la sua chiave è ritirata: il nodo continua a
  servire, come oggi, ma smette di firmare.
- Se il piano di controllo non risponde, il nodo continua a firmare con la chiave registrata
  (invariante 5).

### Protocollo di distribuzione

Contratto: [spec/openapi/distribution.yaml](../../spec/openapi/distribution.yaml)
([ADR-0014](../adr/0014-distribuzione-snapshot-pull.md),
[ADR-0020](../adr/0020-firma-snapshot-e-credenziale-dei-nodi.md)).

1. Il nodo chiama `GET /distribution/v1/snapshot` con il suo token, l'`ETag` dello
   snapshot che serve in `If-None-Match` e la versione applicata in
   `x-gateway-applied-version`.
2. Se esiste uno snapshot più nuovo riceve subito `200` con corpo, `ETag`
   (`"sha256:<hex>"`) e firma Ed25519 in `x-gateway-snapshot-signature`; altrimenti la
   richiesta resta aperta fino a 30 secondi e si chiude con `304`, subito se il piano di
   controllo si sta fermando (il nodo richiama da solo, e lo spegnimento non aspetta).
3. Il nodo verifica firma, hash e schema, rifiuta una versione più vecchia di quella in uso,
   scrive corpo e firma su disco e sostituisce lo snapshot in memoria in modo atomico. Poi
   richiama subito.
4. Se il piano di controllo non risponde o rifiuta il token, il nodo continua con lo
   snapshot che ha e riprova con attesa crescente (fino a 30 secondi).

Dalla distribuzione 0.8 (fase 9.1) la stessa richiesta porta lo stato della
[chiave delle ricevute](#chiavi-delle-ricevute-firmate), se il nodo ne nomina una.

Un contatto riuscito è uno snapshot applicato o un `304`: uno snapshot rifiutato non
conta. Il nodo scrive l'istante dell'ultimo contatto in `<percorso>.contact`, accanto alla
copia, così un riavvio non azzera il conteggio; senza quel file conta dall'ultima modifica
della copia, senza copia dall'avvio. Con `installation.node_max_disconnected_seconds`
impostato, un nodo senza contatto da più di quel tempo risponde alle richieste di
inferenza e all'elenco dei modelli come un nodo senza snapshot: errore
`provider_overloaded` (503, 529 nel dialetto Anthropic) con `Retry-After: 30`, e `/readyz`
risponde `503`. Riprende al primo contatto. Un nodo senza `GATEWAY_CONTROL_PLANE_URL` ignora il
limite.

### Prove di connessione dai nodi

Dalla distribuzione 0.6 ([ADR-0035](../adr/0035-prova-di-connessione-eseguita-da-un-nodo.md)),
la prova di connessione dell'Admin API la esegue un nodo, così vede la rete, il DNS e il
Bifrost del nodo.

1. Un nodo che legge le credenziali tiene aperto un secondo long poll,
   `GET /distribution/v1/provider-tests`: riceve una prova alla volta, oppure `204` dopo
   30 secondi (5 se non può prendere prove di capacità, sotto).
2. Il piano di controllo affida ogni prova al nodo adatto sentito più di recente: attivo, con
   la chiave derivata, e con una richiesta di prove negli ultimi 35 secondi. Se il nodo non
   la prende entro 5 secondi, o non c'è, la prova la fa il piano di controllo.
3. La richiesta (`request`) è un JWE per quel solo nodo, come `secrets`, con
   `"typ":"lgw-provider-test"` nell'header protetto. Il contenuto porta tutto: famiglia,
   indirizzo, credenziale, header statici, timeout di connessione e le regole di uscita
   dell'organizzazione. Schema:
   `spec/schemas/distribution/0.1/provider-test-request.schema.json`.
4. Il nodo esegue la prova fuori dal percorso delle richieste. Ricontrolla le regole di
   uscita con il proprio DNS e fissa gli indirizzi risolti. Le famiglie dei fornitori
   passano dal suo Bifrost.
5. Il nodo manda l'esito con `POST /distribution/v1/provider-tests/{id}/result`: solo i
   campi letti. Il piano di controllo lo valida e lo restituisce alla chiamata dell'Admin
   API.

Le prove in attesa stanno nella memoria del piano di controllo, come il long poll degli
snapshot. Un nodo che riceve `404` parla con un piano di controllo più vecchio: riprova ogni
5 minuti.

### Prove di capacità dai nodi

Dalla distribuzione 0.7 ([ADR-0056](../adr/0056-prove-di-capacita.md)), lo stesso long poll
porta anche le prove di capacità ([specifica](capability-tests.md)). Le esegue sempre un
nodo, con l'adattatore vero: il piano di controllo non le fa mai.

1. Il nodo le chiede aggiungendo `capability_suite`, la versione della suite compilata
   dentro di sé. Il piano di controllo gli affida una prova di capacità solo se la suite è
   quella della prova, con le stesse regole di scelta del nodo, oppure al nodo scelto
   dall'admin d'installazione. Conta anche un nodo che sta eseguendo una prova di capacità,
   e intanto chiede senza la suite. Un nodo ne riceve una alla volta, e le prove di un
   lancio aspettano il loro turno: una prova che nessun nodo prende entro 30 secondi da
   quando tocca a lei finisce con `node_unavailable`.
2. Il lavoro (`CapabilityTestJob`, `kind: capability`) non è cifrato, perché non porta
   segreti: il deployment, l'organizzazione, il progetto predefinito e l'admin per gli
   eventi, la versione dello snapshot, le prove, i colori delle immagini e l'importo
   confermato. Prompt, schemi e immagini stanno nella suite del nodo.
3. Il nodo usa il deployment del suo snapshot, con la credenziale e il Bifrost di quello
   snapshot. Se lo snapshot è più vecchio di quello della prova, aspetta fino a 30 secondi
   il nuovo. Esegue una prova di capacità alla volta, e solo quando ha uno snapshot:
   altrimenti chiede senza `capability_suite` e riceve solo prove di connessione. Quando
   chiede senza la suite aspetta al più 5 secondi (`wait=5`) invece di 30: così torna a
   chiederla pochi secondi dopo essere tornato libero, ben dentro i 30 secondi in cui una
   prova aspetta di essere presa.
4. Ogni richiesta manda un evento di consumo con il segno `capability_test`, come le altre
   per ledger e budget.
5. Il nodo manda gli esiti con `POST /distribution/v1/capability-tests/{id}/result`
   (`CapabilityTestOutcome`): esiti, codici e numeri, mai il testo delle risposte. Ha 15
   minuti dalla presa (`expires_at`); il piano di controllo accetta il risultato fino a 60
   secondi dopo e tiene il primo. Se la consegna non riesce, il nodo riprova fino a quel
   limite; un `404` o un `422` la chiudono.
6. La prova diventa `running` nel database prima che il nodo la riceva, quindi il suo
   risultato non arriva mai prima del suo stato. Le prove stanno nel database: dopo un
   riavvio del piano di controllo, quelle in coda tornano a un nodo e quelle senza risposta
   scadono.

### Lettura dei cataloghi MCP dai nodi

Distribuzione 0.9.0, fase 9.3 ([ADR-0064](../adr/0064-gateway-mcp.md)). La
lettura di un catalogo segue la strada delle [prove di connessione](#prove-di-connessione-dai-nodi):
stesso long poll, stessa scelta del nodo, stesso ripiego sul piano di controllo dopo 5 secondi.

- Il nodo dice che la sa fare con `mcp=true`. Un nodo più vecchio non lo manda e non riceve
  letture.
- Il lavoro ha `kind: mcp_read` e una richiesta cifrata per quel nodo, con `typ` `lgw-mcp-read`
  ([schema](../../spec/schemas/distribution/0.1/mcp-read-request.schema.json)): indirizzo,
  credenziale e regole di uscita dell'organizzazione.
- Il risultato torna con `POST /distribution/v1/mcp-reads/{id}/result`. A differenza di una prova
  di connessione porta testo scritto dal server, perché è quello che l'admin deve leggere prima
  di approvarlo.
- Una lettura per volta per nodo, al massimo 30 secondi, 1000 elementi e 4 MiB.

Il piano di controllo la lancia anche da solo per ogni server acceso, un giorno dopo l'ultima
lettura e una alla volta: `read_due_at` nel database dice quando, e chi comincia lo sposta prima
di leggere, così più repliche leggono un server una volta sola.

### Snapshot compilato

Lo snapshot è uno per installazione e la sua `version` è un contatore dell'installazione.
Il piano di controllo ne compila uno nuovo dopo ogni scrittura che cambia la configurazione
di un'organizzazione, e lo conserva nel database insieme alla firma (gli ultimi 20).

Cosa entra nello snapshot compilato:

- provider abilitati di organizzazioni attive la cui destinazione passa ancora le regole di
  uscita attuali (le regole possono cambiare dopo il salvataggio del provider);
- deployment abilitati di quei provider, con le capacità effettive;
- modelli logici abilitati, con le sole destinazioni rimaste; un modello senza destinazioni
  resta fuori;
- chiavi attive o in rotazione, non scadute, di progetti attivi; i modelli ammessi passano
  da id a nomi, e un modello sparito non ammette nulla (fail closed);
- le credenziali dei provider solo dentro `secrets`, cifrate per i nodi attivi; nel
  database restano cifrate con la chiave master;
- dalla 0.9 la lista di uscita dell'installazione, con le organizzazioni di ogni voce: il
  nodo sceglie le voci che valgono per l'organizzazione del provider.

Ogni elemento si controlla da solo contro lo schema dello snapshot: un elemento che non
passa resta fuori con un avviso nel log, senza bloccare lo snapshot di tutti i tenant.
Prima della pubblicazione lo snapshot intero passa gli stessi controlli del nodo.

## Primo avvio

1. Il `control-plane` parte con i tre parametri e applica le migrazioni del database.
2. Se non esiste un amministratore, genera un **token monouso**, nuovo a ogni avvio finché
   il setup non è completo. Lo stampa nei log, oppure, con `GATEWAY_SETUP_TOKEN_FILE`, lo
   scrive in quel file:
   - il file si sostituisce in modo atomico, con permessi `600`, e la cartella deve esistere;
   - nel log resta solo che il setup è in attesa e il percorso del file, mai il token;
   - se il file non si può scrivere, il `control-plane` non parte, con un messaggio che dice
     il percorso;
   - a setup completo non scrive nulla. Il file lo cancella chi l'ha letto: `lgw install`
     lo fa appena ha completato il setup.
3. La console mostra la procedura guidata, accessibile solo con quel token; `lgw install`
   fa lo stesso passo con l'Admin API.
4. Il setup crea l'amministratore dell'installazione, l'organizzazione e il progetto
   `default`, e gli dà un primo token d'accesso personale. L'identity provider (Google o
   un altro OIDC) è facoltativo e si aggiunge dopo.
5. Il token di setup viene invalidato. Da qui tutto passa dall'Admin API: dalla console o
   con `lgw api`.
