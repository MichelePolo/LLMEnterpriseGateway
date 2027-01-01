# Specifica: il comando `lgw`

`lgw` installa e gestisce un'installazione su un host
([ADR-0043](../adr/0043-installazione-di-produzione-con-caddy-e-slot.md),
[ADR-0044](../adr/0044-comando-lgw.md)). Chi lo usa è con ogni probabilità un agente
([ADR-0030](../adr/0030-installazione-eseguibile-da-un-agente.md)): il comando non fa
domande, si può rieseguire, ha un'uscita JSON fissata da uno schema e codici stabili.

Contratto eseguibile:
[spec/schemas/lgw/0.1/output.schema.json](../../spec/schemas/lgw/0.1/output.schema.json),
con gli esempi in [spec/fixtures/lgw/0.1/](../../spec/fixtures/lgw/0.1/). I codici d'errore
e d'uscita di questa pagina sono l'elenco di riferimento: il codice di `lgw` e la pagina di
diagnosi della guida d'installazione devono avere gli stessi, e un test lo controlla.

## Opzioni comuni

| Opzione | Effetto |
| --- | --- |
| `--dir <cartella>` | La cartella dell'installazione, predefinita `/opt/lgw` |
| `--json` | Su stdout un solo oggetto JSON, descritto sotto. I messaggi di avanzamento vanno su stderr, in testo |
| `--confirm` | Solo per i comandi H5: senza, il comando spiega cosa farebbe e non fa nulla |
| `--timeout <secondi>` | Per i comandi che aspettano un servizio pronto (`install`, `reconfigure`, `upgrade`, `rollback`, `restore`), per `confine`, che aspetta le ricevute, e per `verify`, per tutta la verifica; predefinito `300` |

Senza `--json` l'uscita è testo in italiano, per le persone. La forma del testo non è un
contratto.

## Comandi

| Comando | H5 | Opzioni proprie |
| --- | --- | --- |
| `check` | | Le stesse di `install`: controlla i prerequisiti di quell'installazione |
| `install` | | `--public-url`, `--admin-email`, `--tls acme\|files\|off`, `--tls-cert` e `--tls-key` (con `files`), `--acme-email` (facoltativa, con `acme`), `--database-url-file` (database esterno), `--valkey`, `--otel-traces-endpoint <URL>`, `--outbound-proxy <URL>`, `--outbound-proxy-auth-file`, `--outbound-ca`, `--registry-token-file`, `--releases-token-file` |
| `status` | | |
| `reload` | | |
| `reconfigure` | sì | `--public-url`, `--tls acme\|files\|off`, `--tls-cert` e `--tls-key`, `--acme-email`, con le regole di `install`; quelle non date restano come sono |
| `upgrade` | | `--to <versione>`, obbligatoria, `--otel-traces-endpoint <URL>` oppure `--no-otel-traces`, `--outbound-proxy <URL>` e `--outbound-proxy-auth-file` oppure `--no-outbound-proxy`, `--outbound-ca` oppure `--no-outbound-ca`, `--registry-token-file`, `--releases-token-file` |
| `rollback` | sì | |
| `backup` | | `--out <file>`, predefinito `backups/<data e ora>.dump` nella cartella |
| `restore` | sì | `<file>` |
| `logs` | | `<servizio>`, `--lines <n>` (predefinito `200`), `--since <durata>` |
| `api` | | `<metodo> <percorso>`, `--body-file`, `--secret-in`, `--secret-out`, `--idempotency-key`, `--if-match`, `--field`, `--set` |
| `uninstall` | con `--purge-data` | `--purge-data`: toglie anche database, backup e segreti |
| `field` | | `<puntatore>`: legge un documento JSON da stdin e ne stampa un valore ([sotto](#lgw-field)) |
| `client` | | `<cli>` (`claude-code`, `codex`, `aider`, `opencode`, `pi`), `--key-file`, obbligatoria; `--url`, `--model` (ripetibile), `--default-model`, `--mcp-server` (ripetibile), `--bin-dir`, `--config-dir` ([sotto](#lgw-client)) |
| `confine` | | `--image` e `--key-file`, obbligatorie; `--url`, `--env` (ripetibile), `--allow` (ripetibile), `--gateway-unavailable`, `--token-file`, `--key-id`, `--admin-url`, `--require-local`, poi `--` e il comando ([sotto](#lgw-confine)) |
| `diagnose` | | `--since <durata>`, predefinito `1h` ([sotto](#lgw-diagnose)) |
| `verify` | | `--allow-remote`, `--baseline <file>` ([sotto](#lgw-verify)) |
| `receipt verify` | | `<file>`; `--keys <file>`, obbligatoria; `--issuer`, `--body` con `--salt`, `--require-local` ([sotto](#lgw-receipt-verify)) |
| `version` | | |

- `check` esegue tutti i controlli e li riporta tutti, anche dopo il primo che non passa:
  una sola esecuzione mostra tutto da sistemare. Il comando fallisce con il primo
  controllo fallito, il cui codice decide l'uscita. Non crea e non cambia nulla. Con
  `--releases-token-file` prova anche il token dei rilasci: legge la release della
  propria versione.
- `check` e `install` accettano `--otel-traces-endpoint https://collector.example.org:4318/v1/traces`.
  L'URL è visibile nella configurazione. Richiede HTTPS, nome DNS, porta
  facoltativa e percorso esatto `/v1/traces`. Niente credenziali, query o frammenti.
  URL non valido → `usage.invalid`, senza ripeterlo. Nessuna prova di connessione.
  L'opzione imposta `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` sui due nodi e il plugin
  `otel` dei loro Bifrost. Senza opzione le tracce restano spente anche con variabili
  OTEL nella shell. `install` confronta l'opzione con quella salvata come le altre
  (`install.options_differ`). `reconfigure` la conserva.
- `check` e `install` accettano il proxy aziendale da cui esce tutta l'installazione
  ([ADR-0067](../adr/0067-proxy-aziendale-in-uscita.md)):
  - `--outbound-proxy` è un URL `http` o `https` con nome e porta, senza credenziali. Un
    indirizzo di loopback è `usage.invalid`, perché il container di Bifrost non lo raggiunge;
  - `--outbound-proxy-auth-file` è un file con `utente:password`, copiato in
    `secrets/outbound-proxy-auth`. `state.json` ricorda solo che le credenziali ci sono;
  - `--outbound-ca` è un file PEM con una o più CA da aggiungere a quelle di sistema, copiato
    in `secrets/outbound-ca.pem`. `state.json` ne ricorda lo SHA-256;
  - piano di controllo e nodi li ricevono con parametri propri
    ([configuration.md](configuration.md#proxy-in-uscita)), Bifrost e Caddy con `HTTPS_PROXY`,
    `NO_PROXY` (solo per un collector interno) e `SSL_CERT_FILE`. Caddy lo usa per ACME;
  - `check` prova che il proxy risponda e lasci passare `getbifrost.ai`, da cui Bifrost
    scarica le caratteristiche dei modelli a ogni avvio ([bifrost.md](bifrost.md#dietro-un-proxy));
  - anche `lgw` esce da quel proxy per rilasci e registro, e raggiunge direttamente gli
    indirizzi interni. Ignora le variabili d'ambiente del proxy: se ci sono e manca
    l'opzione, `outbound.env_ignored`. Le immagini le scarica Docker, con la sua
    configurazione: senza un proxy suo, `docker.proxy_missing`;
  - `install` confronta proxy, credenziali e CA con quelli salvati (`install.options_differ`).
    `reconfigure` e `rollback` li conservano.
- `install`:
  - L'URL pubblico decide anche le porte di Caddy. Con `acme` e `files` sono la 80 e
    quella dell'URL, la 443 se l'URL non la indica. Con `--tls off` l'URL può essere
    `http://` e Caddy prende solo la sua porta, la 80 se l'URL non la indica.
  - Con `files` controlla certificato e chiave e li copia in `secrets/tls/`, la cartella
    da cui li legge Caddy. I file indicati restano la fonte: `reload` li ricopia
    ([ADR-0048](../adr/0048-ricaricare-caddy-e-cambiare-l-url-pubblico.md)).
  - L'URL del database e i token arrivano da file, mai come valori nella riga di comando,
    dove `ps` li mostrerebbe.
  - Le porte interne le sceglie `lgw` fra quelle libere e le ricorda in `state.json`;
    `status` le mostra. Le prende fuori dall'intervallo delle porte effimere del sistema
    (`net.ipv4.ip_local_port_range`), da cui il kernel dà le porte alle connessioni in
    uscita: una connessione che ne avesse presa una impedirebbe a un nodo di partire,
    all'installazione o al passaggio di slot di un aggiornamento. Solo se fuori
    dall'intervallo non ce ne sono abbastanza, le prende anche dentro.
  - `--admin-email` è l'amministratore dell'installazione creato al primo avvio. Entrerà
    nella console con l'identity provider configurato dopo, con `lgw api`; `lgw` usa il
    token di amministrazione, che resta in `secrets/admin-token`.
  - Dopo il primo avvio `install` mette Caddy (`127.0.0.1/32`) fra i proxy fidati
    dell'installazione, e l'URL pubblico come indirizzo del gateway (`gateway_url`) se
    non ce n'è già uno: un valore scelto dalla console resta. Caddy mette in fondo a
    `X-Forwarded-For` e a `Forwarded` l'indirizzo di chi si collega a lui, e di chi
    fidarsi lo decide il piano di controllo
    ([ADR-0047](../adr/0047-caddy-passa-la-catena-degli-indirizzi.md)).
  - Rilasci e immagini sono pubblici e non servono token. Per una copia privata del
    repository i token sono due, di sola lettura
    ([ADR-0046](../adr/0046-due-token-di-sola-lettura.md)):
    - con `--registry-token-file` fa il login al registro delle immagini, con una
      configurazione Docker sua, in `secrets/docker`, senza toccare quella dell'utente; i
      comandi successivi la riusano;
    - il token di `--releases-token-file` va solo all'API dei rilasci, mai al registro né
      nella configurazione Docker.
  - Su un'installazione completa `install` non rifà nulla: niente setup, niente segreti
    nuovi. Avvia solo i servizi fermi, per esempio dopo `uninstall` senza
    `--purge-data`, e risponde `changed: true` solo se ne ha avviato qualcuno.
  - Su un'installazione a metà riprende: ogni passo che è già fatto lo salta. I controlli
    delle porte, del registro e dei rilasci valgono solo per un'installazione nuova: su
    una esistente le porte sono già dei suoi servizi. Prima di avviare un servizio fermo,
    però, ne controlla le porte: occupate da altri, `port.in_use`.
- `install` e `api` mandano un token al piano di controllo solo se chi ascolta sulla sua
  porta è l'utente dei container dell'installazione; altrimenti `port.in_use`, e il
  token non parte.
- I dati di PostgreSQL, di Caddy (certificati) e di Valkey stanno in volumi Docker del
  progetto compose dell'installazione. Nella cartella stanno `compose.yaml`,
  `state.json`, `caddy/` (il Caddyfile), `bifrost-config.json`, `secrets/` (permessi
  700), `backups/`, `run/` (il token di setup, solo durante il primo avvio) e lo stato
  dei nodi (`data/`). Così i servizi di terzi tengono i propri utenti e permessi, e
  `uninstall --purge-data` toglie tutto.
- Il progetto compose prende il nome della cartella (`/opt/lgw` dà `lgw`), con un
  suffisso se Docker ha già un progetto con quel nome. Piano di controllo e nodi girano
  con l'utente che lancia `lgw`; se è root, con l'utente `65532` delle immagini, a cui
  `lgw` dà `run/` e `data/`.
- `logs` accetta ogni nome che `status` mostra (`control-plane`, `gateway-a`, `gateway-b`,
  `bifrost-a`, `bifrost-b`, `caddy`, `postgres` e `valkey`), più `gateway` e `bifrost`,
  quelli dello slot attivo. Un servizio che
  l'installazione non ha, come `postgres` con un database esterno, è `usage.invalid`.
- `reload` fa rileggere a Caddy il Caddyfile e i certificati, senza riavviarlo: le
  richieste in corso finiscono con la configurazione di prima
  ([ADR-0048](../adr/0048-ricaricare-caddy-e-cambiare-l-url-pubblico.md)). È il comando
  da eseguire dopo aver rinnovato un certificato `files`, anche da un hook di rinnovo:
  - con `files` ricontrolla i due file e ne rifà le copie in `secrets/tls/`. Un file
    scritto con un nome nuovo e rinominato, o un link simbolico spostato, vanno bene;
  - Caddy riceve il comando da un socket di amministrazione nel suo container, senza una
    porta in più;
  - se i file non passano il controllo, o Caddy rifiuta la configurazione nuova, rimette
    le copie di prima ed esce con `tls.files_invalid`: resta in uso il certificato che
    c'era. Un Caddy fermo è `caddy.not_ready`;
  - il risultato dice se il certificato è cambiato (`certificate_changed`); con
    `changed: false` Caddy aveva già tutto.
- `reconfigure` cambia URL pubblico e TLS di un'installazione fatta
  ([ADR-0048](../adr/0048-ricaricare-caddy-e-cambiare-l-url-pubblico.md)). Un'opzione non
  data resta com'è; con `files`, certificato e chiave restano quelli registrati se non se
  ne indicano altri:
  - senza `--confirm` mostra il piano: URL, TLS e porte di Caddy prima e dopo, cosa
    succede a `gateway_url`, il redirect URI nuovo per l'identity provider, il riavvio del
    piano di controllo. Il cambio si può disfare, ma tocca chi sta fuori (i client con
    l'URL vecchio, l'identity provider, le sessioni della console): lo approva la persona;
  - con `--confirm` controlla le opzioni come `check`, con le porte nuove libere o già di
    Caddy. Poi scrive l'ambiente del piano di controllo e lo riavvia: Admin API e console
    si fermano qualche secondo, i nodi servono con l'ultimo snapshot. Poi scrive Caddyfile
    e certificati e ricarica Caddy, come `reload`;
  - se Caddy rifiuta la configurazione nuova, rimette i suoi file e l'ambiente del piano
    di controllo di prima, ed esce con `tls.files_invalid` o `caddy.not_ready`:
    l'installazione resta com'era;
  - porta `gateway_url` al nuovo URL se era quello vecchio, o vuoto: un valore diverso,
    scelto dalla console, resta. Un `restore` di un backup fatto prima del cambio riporta
    il `gateway_url` di allora;
  - registra le opzioni nuove in `state.json` per ultime: un `reconfigure` interrotto si
    riprende ripetendo lo stesso comando. Con le opzioni già in esercizio non chiede
    conferma: rimette ai valori registrati i file che non lo sono, e di solito risponde
    `changed: false`;
  - il risultato dà URL, TLS e porte in esercizio, se `gateway_url` è cambiato
    (`gateway_url_updated`) e il redirect URI dell'OIDC (`oidc_redirect_uri`). Se l'URL
    è cambiato e c'è un identity provider attivo, aggiunge l'avviso
    `oidc.redirect_uri_changed`.
- `uninstall` senza `--purge-data` ferma e toglie i container e lascia dati, segreti e
  backup: `install` con le stesse opzioni la riporta com'era.
- `state.json` registra anche le immagini dell'installazione. Su un'installazione
  esistente `install` usa quelle, non quelle del binario: la versione la cambiano solo
  `upgrade` e `rollback`.
- `backup` copia il database con `pg_dump`, in formato custom, in un file con permessi 600:
  - con il PostgreSQL della compose lo esegue dentro il suo container. Con un database
    esterno usa un container temporaneo con l'immagine di PostgreSQL dell'installazione,
    che copia server fino alla versione 16;
  - non sovrascrive: un `--out` che esiste già è `usage.invalid`;
  - non avvia servizi: con il PostgreSQL della compose fermo esce con
    `database.not_ready`.
- `restore` riporta il database al contenuto di un backup:
  - controlla prima il file, che deve essere un backup di `lgw` (`backup.not_found`
    altrimenti);
  - senza `--confirm` mostra il piano e non fa nulla;
  - con `--confirm` fa una copia di sicurezza del database com'è, in `backups/`. Poi ferma
    il piano di controllo e sostituisce tutto il contenuto del database con quello del file,
    in una sola transazione: se qualcosa va storto, il database resta com'era. Infine
    riavvia il piano di controllo e passa a un nodo nuovo nell'altro slot (sotto);
  - il traffico continua durante il ripristino, con la configurazione di prima, fino al
    passaggio al nodo nuovo;
  - il backup deve essere della versione dell'installazione o di una precedente: il piano
    di controllo applica all'avvio le migrazioni che mancano;
  - con un database esterno, l'utente dell'URL deve essere il proprietario del database;
  - il risultato riporta il file ripristinato e la copia di sicurezza
    (`safety_backup`). Se il nodo nuovo non diventa pronto, ripetere lo stesso `restore`
    dà lo stesso database.
- Ogni passaggio di slot (`restore`, `upgrade`, `rollback`) avvia il nodo nuovo senza la
  copia su disco dello snapshot, che prende dal piano di controllo; gli eventi in attesa
  di invio restano. Un nodo accetta solo snapshot più recenti di quello che ha, e dopo un
  ripristino il piano di controllo riparte da una versione più bassa: il nodo vecchio non
  accetterebbe più la configurazione.
- `install` copia il proprio binario in `bin/lgw-<versione>`, nella cartella, e
  `bin/lgw` punta a quello della versione in esercizio: è il `lgw` con cui gestire
  l'installazione. Tiene i token in `secrets/registry-token` e `secrets/releases-token`,
  per gli aggiornamenti.
- `upgrade --to <versione>`:
  - la versione ha la forma `X.Y.Z`. Una più vecchia di quella installata è
    `upgrade.older_version`. La stessa, con il nodo già aggiornato e con tracce e
    proxy invariati, non fa nulla.
  - Senza opzioni per le tracce conserva il collector registrato (assente negli stati
    precedenti). `--otel-traces-endpoint` lo imposta o lo cambia, `--no-otel-traces`
    lo rimuove. Anche alla stessa versione, se cambia la destinazione, il suo `lgw`
    passa all'altro slot senza creare un backup o cambiare versione. Ripetendo il
    comando riprende il passaggio interrotto. Prima di scegliere un altro collector
    occorre completare il passaggio in corso.
  - Proxy e CA seguono le stesse regole: senza opzioni restano, `--no-outbound-proxy` e
    `--no-outbound-ca` li tolgono, e un cambio alla stessa versione passa all'altro slot. Un
    proxy diverso non riceve le credenziali di quello di prima. Prima di cambiare qualcosa
    `upgrade` prova il proxy come `check`. Ripartono anche il piano di controllo e Caddy, che
    per qualche secondo non risponde.
  - se il `lgw` che lo esegue è di un'altra versione, scarica dalla release
    `v<versione>` il suo `lgw` e `SHA256SUMS`, controlla il checksum
    (`release.not_found`, `release.checksum_mismatch`), lo mette in `bin/` e gli passa il
    comando con le stesse opzioni: l'uscita è la sua. Per scaricare usa il token di
    `secrets/releases-token`, e per le immagini quello di `secrets/registry-token`;
    `--releases-token-file` e `--registry-token-file` li sostituiscono, per esempio quando
    sono scaduti;
  - poi segue l'[ADR-0043](../adr/0043-installazione-di-produzione-con-caddy-e-slot.md):
    scarica le immagini e fa un backup del database in `backups/`. Poi aggiorna il piano
    di controllo, che applica le migrazioni, e passa a un nodo nuovo nell'altro slot.
    Caddy, Valkey e PostgreSQL ripartono solo se cambia la loro immagine o, per Caddy, i
    suoi volumi. Un Caddyfile cambiato, o certificati `files` nuovi, Caddy li ricarica
    senza ripartire, come con `reload`; se rifiuta i certificati, `upgrade` si ferma con
    `tls.files_invalid` e Caddy tiene quelli di prima. Una versione maggiore nuova di
    PostgreSQL non arriva con `upgrade`;
  - `state.json` ricorda la versione di prima, con le sue immagini, il backup e il numero
    di migrazioni del database in quel momento: servono a `rollback`;
  - un aggiornamento interrotto, anche da `node.not_ready`, si riprende ripetendo lo
    stesso comando, senza un altro backup;
  - alla fine `bin/lgw` punta al `lgw` della versione nuova.
- `rollback` torna alla versione di prima dell'ultimo `upgrade`:
  - nel piano indica anche se ripristinerà il collector precedente o spegnerà le
    tracce. Il ritorno a uno stato senza opzione le spegne.
  - il proxy resta, perché dipende dalla rete e non dalla versione. Una versione precedente
    alla 0.20 non lo conosce: nodo e piano di controllo escono direttamente, e il piano lo
    dice.
  - senza una versione di prima è `rollback.no_previous`;
  - decide da solo se serve il ripristino del database: lo serve se il piano di controllo
    nuovo ha migrato, cioè se il database ha più migrazioni di quando è stato fatto il
    backup. Il piano che mostra senza `--confirm` lo dice;
  - con la conferma ferma il piano di controllo e, se serve, ripristina il database come
    `restore`, in una sola transazione. Poi avvia il piano di controllo della versione di
    prima e passa a un nodo di quella versione nell'altro slot;
  - un `rollback` interrotto si riprende ripetendo lo stesso comando, che non ripristina
    una seconda volta;
  - alla fine la versione di prima non c'è più: un secondo `rollback` è
    `rollback.no_previous`, e per tornare avanti si usa `upgrade`. `bin/lgw` torna al
    `lgw` della versione di prima.

## `lgw api` e i segreti

`lgw api` chiama l'Admin API (`/admin/v1` più il percorso) con il token di amministrazione
dell'installazione, letto da `secrets/` e mai mostrato. Nessuna uscita di `lgw` contiene
un segreto, e questo vale anche per i corpi delle risposte:

- **Segreti in ingresso.** `--secret-in <puntatore>=<file>` legge il file, toglie
  l'eventuale a capo finale e mette il valore nel corpo della richiesta al puntatore JSON
  indicato, per esempio `--secret-in /credential=/opt/lgw/secrets/anthropic`. La persona
  scrive il file (punto di sosta H2); l'agente non lo apre.
- **Segreti in uscita.** Le risposte che mostrano un segreto una volta sola (token di
  accesso, token di un nodo, chiave API, token della chat) lo portano in un campo `secret`
  o `token`. Nell'Admin API questi campi hanno `x-secret: true`, e la regola è controllata:
  ogni campo stringa chiamato `secret` o `token` ce l'ha, e nessun altro.
  - `lgw api` scrive ogni campo del genere in un file nuovo, con permessi `600`: quello
    indicato da `--secret-out <puntatore>=<file>`, altrimenti
    `secrets/issued/<data e ora>-<campo>` nella cartella.
  - Nell'uscita il valore diventa `{"saved_to": "<percorso>"}`.
  - Se il file non si può scrivere, il segreto non si perde: `lgw` riprova con il file
    predefinito, e se fallisce anche quello esce con `internal.error` e non stampa il
    segreto.
- `--idempotency-key <chiave>` passa l'intestazione `Idempotency-Key`: un agente che
  ripete una creazione dopo un errore di rete ottiene il primo risultato invece di un
  secondo oggetto.
- Le modifiche che l'Admin API protegge con `If-Match` (per esempio
  `PUT /installation/settings`) vogliono l'etag dell'ultima lettura: il risultato di
  `lgw api` lo riporta in `etag`, e `--if-match <etag>` lo rimanda. Un etag superato dà
  `api.request_refused` con `412`: si rilegge e si riprova.
- `--field <puntatore>` serve a prendere un valore per il comando dopo, senza strumenti
  per il JSON sull'host, per esempio `ORG=$(lgw api GET /organizations --field
  /body/data/0/id)`:
  - il puntatore JSON vale sul `result` dell'uscita: `/body/...` per il corpo, `/etag`
    per l'etag, `/status` per lo stato;
  - senza `--json`, su stdout c'è solo quel valore e un a capo. Una stringa esce senza
    virgolette, ogni altro valore come JSON compatto. Con `--json` l'uscita non cambia;
  - i segreti sono già nei loro file: il puntatore di un campo segreto dà
    `{"saved_to": ...}`, mai il segreto;
  - se il risultato non ha quel campo, l'uscita è `api.field_missing`. La richiesta però
    è stata eseguita: una creazione ripetuta con la stessa `--idempotency-key` dà lo
    stesso oggetto.
- `--set <puntatore>=<JSON>` è il contrario: mette nel corpo della richiesta, al
  puntatore, il valore JSON scritto dopo l'uguale. Si ripete, e vale dopo `--body-file`.
  Serve a cambiare una parte di una risorsa che si sostituisce intera, senza strumenti
  per il JSON:
  - un puntatore che finisce con `/-` aggiunge il valore in coda a un array. Per
    esempio, per ammettere un server in rete locale fra le destinazioni dei provider:
    `lgw api GET /installation/settings --field /body > settings.json`, poi
    `lgw api PUT /installation/settings --body-file settings.json --set
    '/egress_allowlist/-={"cidr_or_host": "192.168.1.20", "ports": [8000]}' --if-match
    "$ETAG"`;
  - un valore che non è JSON valido, o un puntatore che non indica un posto del corpo,
    è `usage.invalid`, prima di ogni richiesta;
  - non è per i segreti, che nella riga di comando `ps` mostrerebbe: quelli arrivano da
    file con `--secret-in`.

## `lgw field`

`lgw field <puntatore>` fa su un documento JSON letto da stdin quello che `--field` fa sul
risultato di `lgw api`. Serve a leggere più valori da una risposta salvata, senza
ripeterla e senza strumenti per il JSON sull'host. Per esempio la prova di un provider,
che interroga il server ogni volta:

```sh
lgw api POST /organizations/$org/providers/$provider/test --field /body > prova.json
lgw field /catalog/0/id < prova.json
```

- Il puntatore JSON vale sul documento intero.
- Senza `--json`, su stdout c'è solo il valore e un a capo, con le regole di `--field`:
  una stringa senza virgolette, ogni altro valore come JSON compatto. Con `--json` il
  valore è in `result.value`.
- Un campo che manca è `field.missing`, con il puntatore in `details.field`; su stdout non
  c'è niente. Un ciclo che legge un array elemento per elemento finisce così.
- Un documento che non è JSON, o più grande di 16 MiB, è `usage.invalid`. Lo è anche uno
  stdin che è un terminale: il documento manca.
- Non nasconde niente: è fatto per i file di `~/lgw-guida/`, scritti da `lgw api`, che
  non contengono segreti.

## `lgw client`

`lgw client <cli>` configura una CLI di coding perché usi il gateway, senza toccare la
configurazione della persona ([ADR-0052](../adr/0052-configurazione-iniziale-in-locale.md),
[ADR-0065](../adr/0065-una-famiglia-di-lanciatori-con-i-modelli-del-gateway.md)).
Scrive un lanciatore, `<cli>-lgw`, e i file della CLI in una cartella sua. Gira sul
computer dove la persona usa la CLI, con il suo utente: non serve un'installazione né il
token di amministrazione.

- **Il gateway.** `--url` è l'URL del gateway, senza `/v1`. Senza, vale l'URL pubblico
  dell'installazione di `--dir`; se lì non c'è un'installazione, è `usage.option_missing`.
  Credenziali, query e frammento nell'URL sono `usage.invalid`, perché finirebbero nei
  file della CLI; nei file va la forma normalizzata dell'URL, senza `/v1` e senza la barra
  finale. Un URL `http://` verso un host che non è questo computer dà l'avviso
  `client.plain_http`: la chiave viaggerebbe in chiaro.
- **La chiave.** `--key-file` è un file con una chiave del gateway, che la persona o
  `lgw api --secret-out` hanno scritto. Deve esistere, non essere vuoto e non essere
  leggibile da altri utenti (`secret.file_exposed`, rimedio `chmod 600`). `lgw` non la
  copia: il lanciatore la rilegge dal file a ogni avvio.
- **I modelli.** `lgw` chiede `GET <url>/v1/models` con la chiave: è anche la prova che
  URL e chiave funzionano. Prende i modelli che sanno fare chat e usare strumenti
  (`gateway.chat` e `gateway.tools`), o quelli di `--model`, che devono saper fare chat.
  Ignora i nomi fuori dalla regola dell'Admin API (`^[A-Za-z0-9][A-Za-z0-9._:/-]{0,127}$`),
  che un gateway vero non serve: nei file di alcune CLI certi caratteri hanno un
  significato, e in quello di OpenCode `{file:...}` leggerebbe un file della persona.
  Il modello di partenza è `--default-model`, altrimenti il primo dell'elenco. Di ognuno
  scrive nei file della CLI finestra di contesto, uscita massima, ragionamento e immagini.
  Claude Code ha un solo valore di contesto per i modelli che non conosce, e riceve il più
  piccolo: un modello più grande compatta prima del necessario, nessuno va oltre il suo. I
  Claude tengono il loro. L'uscita massima vale per tutti, e `lgw` la scrive solo se un
  modello ne ammette meno dei 32000 token che Claude Code chiede. Un modello sotto i 64k
  token di contesto, o senza un contesto noto, dà l'avviso `client.small_context`.
- **Il menu dei modelli.** `/model` (e `/models` di Aider) mostra i modelli scelti qui, e non
  quelli del fornitore della CLI. È l'elenco di quando gira `lgw client`: dopo un modello
  nuovo va rieseguito. Il modello salvato dal menu resta nella cartella della CLI e vale per
  le sessioni dopo, al posto di quello di partenza; in Codex, finché è nell'elenco.
- **I server MCP.** `--mcp-server <nome>` dà alla CLI un [server MCP](mcp.md) del gateway, con la
  stessa chiave. Solo per `claude-code` e `codex`: con le altre CLI è `usage.invalid`, prima di ogni richiesta. Il gateway
  non ha un elenco dei server per le chiavi, quindi il nome lo dice la persona, e `lgw` lo prova
  con un `initialize`: un server che la chiave non può usare è `client.mcp_server_unknown`, e non
  si scrive niente. Nella CLI il server ha lo stesso nome. Quelli della persona restano; senza l'opzione, una nuova esecuzione toglie quelli del gateway.
- **Dove scrive.** Il lanciatore in `--bin-dir`, predefinita `~/.local/bin`; i file della
  CLI in `--config-dir`/`<cli>`, con `--config-dir` predefinita
  `$XDG_CONFIG_HOME/lgw/clients` (`~/.config/lgw/clients`). Le cartelle che crea hanno
  permessi `700`, i file `600`, il lanciatore `700`. Nient'altro, e degli altri file della
  persona non apre nulla: di un file che ha già il nome del lanciatore legge solo la
  seconda riga, per sapere se l'ha scritto lui.
- **Rieseguirlo.** Riscrive i suoi file, per esempio dopo un modello nuovo, e `changed`
  dice se qualcosa è cambiato. Un file che esiste e che non ha scritto lui lo lascia com'è
  ed esce con `client.file_conflict`, prima di scrivere qualunque cosa: il lanciatore
  porta in seconda riga il marcatore `# Written by lgw client`, e la cartella della CLI un
  file `.lgw-client` con l'elenco dei suoi file. Se in `--bin-dir` c'è ancora `<cli>-lgw`, il
  nome di prima dell'ADR-0065, e l'ha scritto lui, lo toglie: il risultato lo dice in
  `removed_launcher`.
- **Avvisi.** `client.cli_missing` se l'eseguibile della CLI non è nel `PATH`: il
  lanciatore è pronto, e installare la CLI è un'azione della persona.
  `client.bin_dir_not_in_path` se `--bin-dir` non è nel `PATH`: `result.run` dà allora il
  percorso intero.

Ogni lanciatore:
- si rifiuta di partire, con un messaggio su stderr e uscita `1`, se il file della chiave
  manca o è vuoto: senza credenziale una CLI può ripiegare sul login del suo fornitore e
  mandarlo al gateway;
- non mette mai la chiave in una riga di comando né in un file suo. Dove la CLI sa
  leggerla da un file o da un comando, la chiave non entra nemmeno nell'ambiente del
  processo: i comandi che la CLI esegue per il modello ereditano l'ambiente, e un `env`
  la porterebbe nella conversazione;
- passa alla CLI tutti gli argomenti che riceve, per esempio un altro modello.

Cosa scrive per ogni CLI ([clients.md](../clients.md) dice con quale versione è provato):

| `<cli>` | Lanciatore | File in `<config-dir>/<cli>/` | Come resta fuori la configurazione della persona | La chiave |
| --- | --- | --- | --- | --- |
| `claude-code` | `claude-gw` | `settings.json`, `mcp.json`, `home/` | `CLAUDE_CONFIG_DIR` su `home/`, senza login; le impostazioni in `--settings`, che vincono anche su quelle del progetto, con il menu dei modelli (`modelPicker`); gli alias `opus`, `sonnet`, `haiku` e `fable` sui Claude del gateway se il modello di partenza è un Claude, altrimenti su quello di partenza; i server MCP del gateway con `--mcp-config` | `apiKeyHelper`, che legge il file, e per i server MCP `headersHelper`; il lanciatore toglie `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN` e `CLAUDE_CODE_OAUTH_TOKEN`, che la precederebbero |
| `codex` | `codex-gw` | `models.json`, `home/` | `CODEX_HOME` su `home/`; provider, modello e catalogo dei modelli (`model_catalog_json`, con il contesto di ognuno) con `-c`; credenziali effimere (`cli_auth_credentials_store`); statistiche, controllo degli aggiornamenti e ricerca web spenti; i server MCP del gateway con `-c` | Nell'ambiente, `LGW_CLIENT_KEY` per `env_key` e `bearer_token_env_var`: Codex toglie le variabili `*KEY*` ai comandi che esegue |
| `aider` | `aider-gw` | `conf.yml`, `gateway.env`, `model-settings.yml`, `metadata.json`, `sitecustomize.py` | `--config` con il suo file, che Aider legge insieme a quelli della persona e del progetto; l'indirizzo in `gateway.env` (`--env-file`), che Aider carica dopo i `.env` della persona e del progetto e sopra l'ambiente: in ogni variabile che litellm legge per l'indirizzo (`OPENAI_BASE_URL` prima di `OPENAI_API_BASE`, e `AIDER_OPENAI_API_BASE`), con `USE_LITELLM_PROXY` spento; l'indirizzo anche in `model-settings.yml` (`--model-settings-file`), che Aider legge dopo le model settings della persona e del progetto: `api_base` e `base_url` (che litellm preferisce ad `api_base`) in `aider/extra_params`, che vale per ogni modello sopra i suoi parametri e sopra le variabili d'ambiente; senza uno dei due file il lanciatore non parte; statistiche spente per la sola sessione (`analytics: false`); il menu dei modelli con `sitecustomize.py`, che Python carica da `PYTHONPATH` e che si toglie subito dall'ambiente dei programmi avviati da Aider; con un gateway su questo computer, `NO_PROXY` in `gateway.env` | Nell'ambiente, `AIDER_OPENAI_API_KEY`: Aider non sa leggerla altrimenti. I comandi proposti dal modello li esegue solo con il consenso della persona; quelli della configurazione di Aider del progetto (`lint-cmd`) e i programmi che avvia (git) ricevono l'ambiente senza chiedere: per questo il lanciatore si ferma davanti alla configurazione di Aider di un progetto ([sotto](#aider-e-i-progetti)) |
| `opencode` | `opencode-gw` | `opencode.json`, `home/` | Il suo file nel formato 1.x in `OPENCODE_CONFIG_CONTENT`, che viene dopo la configurazione della persona e quella del progetto; solo il provider `lgw` abilitato, così un modello scelto altrove fallisce invece di uscire dal gateway; condivisione delle sessioni e aggiornamenti spenti; il modello anche per i compiti minori (`small_model`). Per ogni modello contesto e uscita insieme, o nessuno dei due: senza l'uscita, un quarto del contesto, al massimo 32000. Dalla versione 2 anche `--standalone` e `OPENCODE_CONFIG_DIR` su `home/` ([sotto](#opencode-2-e-lapp-desktop)) | `{file:...}` nel suo file |
| `pi` | `pi-gw` | `models.json`, `settings.json` | `PI_CODING_AGENT_DIR` sulla sua cartella; `PI_OFFLINE`, niente richieste a `pi.dev` all'avvio | `!cat` del file in `models.json` |

Il risultato porta `cli`, `url`, il percorso del `launcher`, la `config_dir`, i `models`
con i loro dati, il `default_model`, gli `mcp_servers` se chiesti, i `files` scritti con `changed` per ognuno, `run`
(il comando da lanciare) e `cli_found`.

### OpenCode 2 e l'app desktop

L'app desktop di OpenCode si installa anche lei come `opencode`. `opencode-gw` cerca nel
`PATH` il primo `opencode` che non è l'app; se trova solo l'app, lo dice ed esce con `1`.
Anche per `cli_found` e `client.cli_missing` l'app non conta.

Con la versione 1 il lanciatore passa solo il suo file. Dalla versione 2, o se non riconosce
la versione:
- usa `--standalone`, un server privato. Senza, OpenCode si collega a un servizio in
  background, comune alla persona e all'app, che tiene la configurazione con cui è partito e
  ignora quella del lanciatore senza avvisare;
- rifiuta `service`, `acp` e `pair`, che usano quel servizio;
- mette `OPENCODE_CONFIG_DIR` su `home/`: la configurazione globale della persona, che può
  abilitare altri provider, resta fuori.

Anche la configurazione del progetto può abilitare altri provider, o aggiungere a `lgw` un
modello con un indirizzo suo, che riceverebbe la conversazione e la chiave del gateway.
Spegnerla toglierebbe pure il suo `AGENTS.md`. Il lanciatore guarda la cartella corrente,
quelle passate come argomento e quelle che le contengono: se trova `opencode.json`,
`opencode.jsonc` o qualunque cosa in `.opencode/`, si ferma con l'elenco su stderr e uscita
`1`, prima di avviare OpenCode con quel progetto. In `.opencode/` ci sono anche plugin, che
sono codice, e agenti, che possono permettersi ogni comando senza chiedere. Fa eccezione
`.opencode/bin`, dove l'installatore di OpenCode mette l'eseguibile nella home. Con `LGW_OPENCODE_TRUST_PROJECT=1` la persona dice che si fida. Il controllo vale
all'avvio: non copre una sessione di un'altra cartella aperta dopo.

### Aider e i progetti

Un `.aider.conf.yml` o un `.aider.model.settings.yml` del progetto possono eseguire
comandi con la chiave nell'ambiente (`lint-cmd`), senza chiedere. Possono anche mandare
le richieste altrove con parametri che il lanciatore non può fissare: un proxy con
`set-env`, un `model_list` per litellm. Aider li cerca nella cartella e nella radice del
repository. Se riceve file o una cartella, riparte dalla radice del loro repository, come
la trova GitPython.

Prima di leggere la chiave, `aider-gw` guarda ogni cartella dalla cartella corrente e da
ogni argomento fino a `/`, risolti con `realpath -m`: anche un file da creare o un link
simbolico. La home resta fuori, perché i suoi file sono della persona. Il lanciatore si
ferma, con l'elenco su stderr e uscita `1`, in tre casi:
- trova uno dei due file;
- trova un `.env` che imposta una variabile capace di fare lo stesso: `AIDER_*`, `LITELLM_*`,
  un proxy, un certificato (`SSL_*`, `*_CA_BUNDLE`), o ciò che git, Python e la shell eseguono
  o caricano (`GIT_*`, `LD_*`, `PYTHON*`, `PATH`, `EDITOR`...);
- incontra una cartella git (`refs/` e `HEAD`), il cui `core.worktree` può indicare
  qualunque cartella.

Con `LGW_AIDER_TRUST_PROJECT=1` la persona dice che si fida del progetto, e il lanciatore
parte. Gli altri `.env` non lo fermano, per scelta: sono comuni, e un blocco su tutti
diventerebbe l'abitudine di scavalcarlo. Resta un rischio: una variabile fuori da quell'elenco
che uno dei programmi avviati da Aider legge. Su un progetto che non conosce, la persona guarda
anche il suo `.env`.
Senza un `realpath` che conosca `-m` (coreutils) il lanciatore non parte, salvo con la
stessa variabile.

## `lgw confine`

`lgw confine` prova che un'applicazione, mentre fa il suo lavoro, parla solo con il gateway
([ADR-0055](../adr/0055-prova-di-confinamento.md)). Esegue un comando, di solito i test
dell'applicazione, in un container senza uscita, dove l'unica strada è il gateway, e
riporta ogni tentativo di raggiungere altro. Come `lgw client`, gira sul computer di chi
sviluppa o in CI, con il suo utente: non serve un'installazione, serve Docker. Gira dove
gira `lgw`, Linux su amd64 (`os.unsupported` altrove), anche nei runner Linux di GitHub
Actions; macOS arriverà con una build di `lgw` per macOS.

```sh
lgw confine --image node:22 --key-file ~/.config/lgw/keys/app-ci \
  --url https://gateway.example.com \
  --env OPENAI_BASE_URL={gateway}/v1 --env OPENAI_API_KEY={key} -- npm test
```

La guida per chi sviluppa applicazioni, con l'esempio in CI, è
[applications.md](../applications.md).

### Opzioni

| Opzione | Effetto |
| --- | --- |
| `--image <immagine>` | Obbligatoria. L'immagine in cui gira il comando. Se non c'è in locale, `lgw` la scarica |
| `--key-file <file>` | Obbligatoria. Una chiave del gateway, con le regole di `lgw client`: deve esistere, non essere vuota e non essere leggibile da altri utenti |
| `--url <url>` | Il gateway, senza `/v1`. Senza, l'URL pubblico dell'installazione di `--dir`; se lì non c'è un'installazione, è `usage.option_missing` |
| `--env <NOME>=<valore>` | Ripetibile. Una variabile d'ambiente del comando. Nel valore, `{gateway}` e `{key}` diventano l'indirizzo del gateway e la chiave |
| `--allow <nome>:<porta>[=<host>:<porta>]` | Ripetibile. Una destinazione ammessa oltre al gateway, per esempio un database ([sotto](#la-sentinella)) |
| `--gateway-unavailable` | Anche le connessioni al gateway si chiudono: scattano i ripieghi dell'applicazione, e la prova vede dove vanno |
| `--token-file <file>` | Un token dell'Admin API che possa leggere le ricevute della chiave (ruolo `project_viewer` sul suo progetto), con le regole di `--key-file`. Il file non può stare nella cartella corrente, link risolti: il container la vede in `/work`, e l'applicazione leggerebbe il token (`usage.invalid`). Senza, il rapporto ha solo la parte di rete |
| `--key-id <id>` | L'id della chiave di `--key-file` (`key_…`), per leggerne le ricevute. Obbligatoria con `--token-file`. Un valore che non ha la forma di un id è `usage.invalid`, e il messaggio non lo ripete: potrebbe essere la chiave, incollata al posto sbagliato |
| `--admin-url <url>` | L'Admin API, senza `/admin/v1`. Predefinito: l'URL del gateway, come in un'installazione dove sono dietro lo stesso URL pubblico |
| `--require-local` | Fallisce anche se una ricevuta non ha `local` vero, o se non c'è nessuna ricevuta. Richiede `--token-file` |
| `-- <comando> [argomenti]` | Obbligatorio. Il comando da eseguire nel container, senza shell: per una pipeline, `-- sh -c '…'` |

`--key-id`, `--admin-url` e `--require-local` senza `--token-file`, e `--token-file` senza
`--key-id`, sono `usage.option_missing`: `details.option` nomina l'opzione che manca.
`--timeout` limita l'attesa delle ricevute. Il comando dell'applicazione non ha un tempo
massimo: in CI lo dà il job.

### Il container dell'applicazione

- La cartella corrente è montata in `/work`, che è anche la cartella di lavoro. Il
  container gira con l'utente dell'immagine e si toglie alla fine.
- L'uscita del comando, stdout e stderr, va sullo stderr di `lgw`: lo stdout resta al
  rapporto, che con `--json` è l'oggetto JSON.
- Sta su una rete Docker interna (`--internal`), creata per la prova: nessuna rotta verso
  fuori. Il bridge della rete non ha un indirizzo dell'host
  (`com.docker.network.bridge.gateway_mode_ipv4=isolated`), così il container non
  raggiunge nemmeno i servizi dell'host in ascolto su tutti i suoi indirizzi. Dopo aver
  creato la rete `lgw` lo chiede a Docker, che non deve averle dato un gateway, e al
  kernel dell'host, che non deve avere una rotta verso la sua sottorete: se una delle due
  risposte manca o dice altro, per esempio con un Docker che non conosce l'opzione, toglie
  la rete ed è `confine.network_unavailable`. Il suo resolver DNS è la sentinella.
- Riceve `LGW_CONFINE_GATEWAY_URL`, l'indirizzo del gateway visto dal container, e le
  variabili di `--env`. I nomi seguono `^[A-Za-z_][A-Za-z0-9_]*$`; quelli che cominciano
  con `LGW_CONFINE_` sono riservati (`usage.invalid`).
- Le variabili arrivano al container con un file d'ambiente temporaneo, leggibile solo
  dalla persona e tolto appena Docker l'ha letto, prima che il comando parta: chiave e
  valori non passano mai dalla riga di comando di `docker`, dove `ps` li mostrerebbe.
- `{gateway}` è l'URL di `--url` normalizzato, senza `/v1` e senza la barra finale, come in
  `lgw client`: per l'SDK OpenAI si scrive `{gateway}/v1`. Con un nome di host l'URL resta
  uguale, e il TLS funziona come fuori, perché la sentinella inoltra il traffico senza
  aprirlo. Con un indirizzo IP, di loopback compreso, o con `localhost`, che nel
  container sarebbe il container stesso, l'host diventa `lgw-gateway`, con schema e porta
  di prima. Un URL `https://` con un indirizzo IP o `localhost` è `usage.invalid`: il
  certificato non varrebbe per il nome nuovo.
- `{key}` è la chiave di `--key-file`.

### La sentinella

- È il DNS della rete interna e l'unica altra macchina che ci sta. È un sottocomando
  nascosto di `lgw`: gira con lo stesso eseguibile, montato in sola lettura in un'immagine
  minima di terzi fissata per digest in `deploy/images/third-party.json`, come le altre
  ([ADR-0045](../adr/0045-rilasci-release-please-e-immagini.md)). Il `lgw` delle release
  è statico; una build di sviluppo, collegata alla glibc, non gira in quell'immagine, e
  la variabile `LGW_CONFINE_SENTINEL_BASE` ne indica un'altra, con una glibc recente
  almeno quanto quella dell'host ([development.md](../development.md#verifiche)).
- Risponde a ogni nome con un indirizzo suo, diverso per ogni nome, preso da una parte
  della rete interna che Docker non assegna. Così ogni connessione dice a quale nome era
  diretta, qualunque sia il protocollo. Alle richieste `AAAA` risponde senza indirizzi,
  perché la rete è solo IPv4. Le query non escono dalla rete interna. Il DNS risponde
  solo sull'indirizzo della sentinella: la porta 53 di un nome è una destinazione come le
  altre. Un nome con caratteri diversi da lettere, cifre, punti, trattini e trattini bassi
  non ha indirizzo (`REFUSED`), e nel rapporto quei caratteri diventano `?`.
- Riceve le connessioni verso ogni suo indirizzo e ogni porta, TCP e UDP. Per questo, e
  solo lei, ha tre capability, che valgono dentro la sua rete e non toccano l'host:
  `NET_ADMIN` per la rotta locale dei suoi indirizzi, `NET_RAW` per vedere i tentativi
  verso le porte su cui non ascolta, `NET_BIND_SERVICE` per il DNS e le porte 80 e 443,
  dove legge il nome del server. Le altre le sono tolte, il suo file system è in sola
  lettura e non può acquisire privilegi (`no-new-privileges`).
- Una connessione verso il gateway, o verso una destinazione di `--allow`, la passa a
  `lgw` sull'host attraverso un socket Unix montato nel container. `lgw` apre la
  connessione vera e copia i byte nei due sensi. La sentinella non ha uscita nemmeno lei:
  dall'host partono solo le connessioni verso il gateway e le destinazioni ammesse.
- Ogni altro tentativo lo registra: nome, porta, protocollo e, se la connessione comincia
  con un ClientHello TLS, il nome del server (SNI). Poi chiude la connessione, o scarta il
  pacchetto UDP. Per l'applicazione è un errore di rete, come un provider irraggiungibile.
- `--allow db:5432` ammette il nome `db` sulla porta 5432: `lgw` apre la connessione
  verso `db:5432` dall'host. Con `=<host>:<porta>` la apre verso un'altra destinazione,
  per esempio `--allow db:5432=127.0.0.1:5432` per un database che in CI ascolta sul
  loopback del runner. Una destinazione ammessa è una strada in più: va scelta come una
  regola di firewall.

### Gateway irraggiungibile

Con `--gateway-unavailable` la sentinella chiude anche le connessioni al gateway, che il
rapporto conta a parte e non sono una fuga. Così scattano i ripieghi dell'applicazione:
se uno va verso un provider, la prova lo vede e fallisce. È il caso della prova reale
dell'[ADR-0054](../adr/0054-vincoli-della-richiesta-e-ricevuta.md).

### Prima della prova

`lgw` chiede `GET <url>/v1/models` con la chiave, dall'host: è la prova che URL e chiave
funzionano (`confine.gateway_unreachable`, `confine.key_refused`). Lo fa anche con
`--gateway-unavailable`, perché le ricevute di un'altra esecuzione abbiano senso. La
richiesta non lascia una ricevuta: le ricevute sono delle richieste di inferenza. Con
`--token-file` legge anche una pagina di ricevute della chiave, per provare URL e token
dell'Admin API prima di far girare i test: un `4xx`, per esempio un token rifiutato, è
`api.request_refused`; nessuna risposta, un `5xx` o una risposta che non è dell'Admin API,
`api.unavailable`. Un URL `http://` verso un host che non è questo computer, del gateway o
dell'Admin API, dà l'avviso `client.plain_http`, come in `lgw client`.

### Le ricevute

Con `--token-file`, alla fine `lgw` legge dall'Admin API `GET /usage/receipts` con
`key_id` uguale a `--key-id`, da 60 secondi prima dell'avvio del comando (un margine per
l'orologio del gateway) al momento della lettura
([ADR-0054](../adr/0054-vincoli-della-richiesta-e-ricevuta.md)).

- Il nodo consegna gli eventi di consumo entro pochi secondi. `lgw` rilegge ogni 5
  secondi, a partire da 5 secondi dopo la fine del comando, finché due letture di fila
  danno lo stesso elenco, entro `--timeout` (`confine.receipts_not_ready`). Ogni lettura
  segue tutte le pagine. La fine della finestra la mette il gateway con il suo orologio:
  `result.receipts.to` è il momento dell'ultima lettura per `lgw`.
- Con `--require-local` l'elenco deve restare uguale per 65 secondi, più dell'attesa
  massima del nodo fra due tentativi di consegna (30 secondi di timeout e al più 30 di
  pausa): una ricevuta in ritardo per un guasto momentaneo fra nodo e piano di controllo
  non sfugge alla prova. La lettura dura così almeno 70 secondi, e `--timeout` deve
  lasciarli.
- Un'Admin API che non risponde, o risponde con un `5xx`, si rilegge alla volta dopo, e
  la stabilità si conta da capo: in quel tempo nemmeno il nodo riesce a consegnare. Se
  alla scadenza è ancora così, è `api.unavailable`. Un `4xx` ferma subito l'attesa
  (`api.request_refused`). In tutti e due i casi `result` c'è, con `receipts` nullo.
- Dalle ricevute ricava quante richieste ci sono state, quante senza `local` vero e gli
  avvisi per codice, contando ogni volta che un codice compare. Una ricevuta senza
  `local`, di un nodo precedente alla 0.6.0, non prova nulla, e conta fra le non locali.
- `lgw` non può controllare che `--key-id` sia l'id della chiave di `--key-file`. Senza
  nessuna ricevuta c'è l'avviso `confine.no_requests`: l'applicazione non ha usato il
  gateway con quella chiave, o l'id è di un'altra chiave. Con `--require-local` è invece
  l'errore `confine.no_receipts`: una prova senza ricevute non dice dove sono andate le
  richieste. Con `--gateway-unavailable` non c'è né l'uno né l'altro: lì nessuna
  richiesta arriva al gateway.
- Per non mescolare altro traffico conviene una chiave dedicata alla prova.

### Esito

- `confine.escaped` (uscita `7`): almeno un tentativo verso un nome diverso dal gateway e
  dalle destinazioni ammesse. `result.blocked` li elenca. Vince sugli altri esiti: le
  ricevute si leggono lo stesso, e sono in `result.receipts`.
- `confine.not_local` (uscita `7`), solo con `--require-local`: almeno una ricevuta non
  ha `local` vero.
- `confine.no_receipts` (uscita `7`), solo con `--require-local`: nessuna ricevuta della
  chiave.
- Negli altri casi la prova è passata: `ok` è `true`, e `lgw` esce con il codice del
  comando dell'applicazione, che c'è anche in `result.command.exit_code`. È l'unico
  comando con `ok: true` e un'uscita diversa da `0`: la prova è riuscita, i test no.
- Con un errore, dopo l'avvio del comando, `result` c'è lo stesso, con quello che la prova
  ha visto. Senza `--json`, un'uscita `7` può venire anche dal comando: il rapporto lo
  dice.
- Alla fine, anche dopo un errore, `lgw` toglie container, rete e cartella temporanea,
  con il socket. Se `lgw` viene interrotto, la sentinella si accorge che il socket si è
  chiuso e si ferma da sola, e i file d'ambiente non ci sono già più; container, rete e
  cartella rimasti li toglie la prossima esecuzione di `lgw confine` sullo stesso host,
  che riconosce dall'etichetta `org.lgw.confine.owner` quelli di un `lgw` che non c'è più.

### Cosa non copre

È una prova per un'applicazione distratta, non per una ostile
([ADR-0055](../adr/0055-prova-di-confinamento.md#cosa-non-copre)):

- un tentativo verso un indirizzo IP scritto nel codice non passa dalla sentinella: non
  esce, ma il rapporto non lo nomina;
- la prova vede solo la rete, non i dati scritti su disco o nei log;
- vede solo i percorsi che il comando esercita: per i ripieghi serve una seconda
  esecuzione con `--gateway-unavailable`.

## `lgw diagnose`

`lgw diagnose` raccoglie lo stato dell'installazione in un documento senza segreti, che un
agente sa leggere e che si può incollare in una segnalazione
([ADR-0057](../adr/0057-diagnosi-e-verifica-con-lgw.md)). Non cambia nulla, `changed` è
sempre `false`, e non prende il lock: si può lanciare anche mentre un altro `lgw` lavora.

```sh
lgw diagnose --json --since 2h
```

### Cosa raccoglie

| Parte di `result` | Da dove | Contenuto |
| --- | --- | --- |
| `installation` | `state.json` e compose | La stessa forma del `result` di `lgw status` |
| `nodes` | `GET /installation/nodes` | Per nodo: id, nome, slot (`a` e `b` per i nodi di `lgw`, `gateway-a` e `gateway-b`; `null` per gli altri), se è il nodo dello slot attivo, revocato, ultimo contatto e secondi da allora, snapshot applicato, `reads_credentials` |
| `organizations[].config` | `GET /organizations/{id}/config/propagation` | Versione della configurazione, nodi attivi e nodi che l'hanno applicata |
| `organizations[].providers` | `GET /organizations/{id}/providers` | Per provider: id, nome, famiglia, `on_premises`, `base_url` ridotto (sotto), abilitato, salute con i suoi numeri |
| `organizations[].usage` | `GET /usage` con `granularity=total` e `group_by=deployment,provider` | Per deployment, con la famiglia del suo provider: richieste ed errori nella finestra. Le richieste fallite prima di scegliere un deployment hanno `deployment_id` nullo |
| `organizations[].recent_errors` | `GET /usage/receipts` | Le 20 ricevute più recenti della finestra con stato `error` |

- La finestra va da `--since` fa fino a ora, con la sintassi di `lgw logs` (`45s`, `10m`,
  `2h`, `1h30m`), al più 31 giorni, il limite delle ricevute (`usage.invalid`).
  `result.from` e `result.to` la riportano.
- Ogni elenco dell'Admin API si legge fino all'ultima pagina, tranne le ricevute: dalla
  più recente, al più 1000 per organizzazione. `receipts_scanned` dice quante ne ha
  lette, `receipts_truncated` se ce n'erano altre.
- Le organizzazioni sono tutte, anche quelle disabilitate, con il loro `status`.

### Senza segreti

- Nessun token, chiave, prompt o risposta: l'Admin API non li restituisce, e `lgw` non
  legge i payload.
- Di una ricevuta solo:
  - id della richiesta, momento, modello, dialetto;
  - stato HTTP, categoria d'errore;
  - deployment dell'ultimo tentativo, id della chiave.

  Mai `user_id`. Il modello è quello scritto dal client: esce solo se segue la regola dei
  nomi dei modelli logici, altrimenti è `null`. Anche gli id e la categoria escono solo
  con la loro forma: il documento lo legge un agente.
- Di `base_url` solo schema, host, porta e percorso: credenziali e query si tolgono.
- Niente log: per quelli c'è `lgw logs`.
- Nel testo per le persone, i caratteri di controllo dei nomi diventano `\u{…}`.
- Prima di ogni chiamata che porta il token, `lgw` ricontrolla che sulla porta ascolti
  l'utente dei container: le chiamate sono tante, e nel frattempo un altro processo
  potrebbe prendere la porta.

### Se qualcosa non risponde

- Se l'Admin API non risponde, o risponde con un `5xx`, il comando riesce lo stesso: la
  diagnosi serve proprio quando qualcosa è rotto. `result.admin_api` è `unavailable`,
  `nodes` e `organizations` sono `null`, e c'è l'avviso `diagnose.api_unavailable`.
- Un `4xx` dell'Admin API è invece `api.request_refused`: il token di amministrazione non
  vale più.
- Docker che non risponde è `docker.unreachable`, come per `lgw status`.

### Avvisi

Ciò che va guardato diventa un avviso, uno per codice. Il messaggio nomina i casi, al più
10; `result` li ha tutti.

- `diagnose.service_not_ready`: un servizio non è `running`, o non è pronto. Gateway e
  Bifrost dello slot inattivo sono spenti per scelta, e non contano.
- `diagnose.node_silent`: un nodo non revocato non ha mai chiesto lo snapshot, o non lo
  chiede da più di 90 secondi. Non conta il nodo dello slot inattivo.
- `diagnose.node_without_credentials`: un nodo non revocato ha `reads_credentials`
  falso.
- `diagnose.config_not_applied`: un'organizzazione attiva ha nodi attivi che non hanno
  applicato la sua configurazione, o non ha nodi attivi. Subito dopo una modifica può
  essere questione di secondi.
- `diagnose.provider_unhealthy`: un provider abilitato è `degraded` o `down`.
- `diagnose.deployment_failing`: un deployment ha avuto richieste nella finestra, e sono
  fallite tutte.
- `diagnose.api_unavailable`: l'Admin API non risponde.

## `lgw verify`

`lgw verify` controlla che ogni modello logico risponda, e lo confronta con la volta prima
([ADR-0057](../adr/0057-diagnosi-e-verifica-con-lgw.md)). La guida lo fa lanciare prima e
dopo `lgw upgrade` ([aggiornamento.md](../install/aggiornamento.md)).

```sh
lgw verify --json
```

### Opzioni

| Opzione | Effetto |
| --- | --- |
| `--allow-remote` | La richiesta vera parte anche verso i modelli serviti fuori casa, che possono costare. Senza, solo verso quelli in casa |
| `--baseline <file>` | Il riferimento del confronto: un'uscita salvata di `lgw verify`. Senza, l'ultima salvata in `verify/` |

`--timeout` vale per tutta la verifica: l'attesa della configurazione nei nodi, le
richieste e le ricevute. Per `verify` vale al più 24 ore, anche se è più lungo.

### Cosa fa

1. Controlla la versione dell'installazione. Serve la 0.6.0 o una successiva, per
   anteprima e ricevute (`verify.unsupported`): un nodo più vecchio ignorerebbe
   `x-gateway-dry-run` e farebbe una richiesta vera. Poi prende il lock
   dell'installazione.
2. Legge le organizzazioni attive, con i loro modelli logici abilitati e i progetti.
   Senza modelli si ferma qui, con l'avviso `verify.no_models`, e non salva nulla:
   `saved_to` è nullo. Altrimenti controlla che il nodo dello slot attivo sia pronto
   (`/readyz`), prima di creare qualcosa: se non lo è, `node.not_ready`.
3. Crea una chiave temporanea per ogni progetto che serve:
   - il progetto predefinito dell'organizzazione, per i modelli che vede;
   - per un modello che non vede, il primo dei suoi `project_ids`.

   La chiave si chiama `lgw verify <data e ora>` e scade dopo il `--timeout` più 5
   minuti. Il segreto resta in memoria: mai su disco, mai nell'uscita. Prima di ogni
   richiesta, `lgw` controlla che sulla porta del nodo ascolti solo l'utente dei
   container, come per il token dell'Admin API; se ascolta un altro processo, `port.in_use`.
   Se una chiave non si può creare, quelle già create vengono revocate.
4. Aspetta che i nodi attivi abbiano applicato la configurazione con le chiavi: la
   versione corrente di ogni organizzazione dopo la creazione, che le comprende, letta
   con `GET /organizations/{id}/config/propagation`. Senza nodi attivi, o se non succede
   in tempo, è `node.not_ready`.
5. Per ogni modello, al nodo dello slot attivo su `127.0.0.1`, la porta di `lgw status`:
   1. L'anteprima in Chat Completions, con `x-gateway-dry-run: ?1` e senza vincoli.
   2. Se l'anteprima toglie tutte le destinazioni perché manca la capacità `chat`,
      l'anteprima negli embeddings. È il piano del gateway a decidere il dialetto.
   3. La richiesta vera, nel dialetto dell'anteprima:
      - in Chat Completions,
        `{"model": "<nome>", "messages": [{"role": "user", "content": "Reply with the word ok."}], "max_tokens": 16}`;
      - negli embeddings, `{"model": "<nome>", "input": "lgw verify"}`.

      Senza `--allow-remote` porta `x-gateway-constraints: local`, così un ripiego non
      esce di casa. E parte solo se l'anteprima ha almeno una destinazione pianificata
      con `local` vero: altrimenti è `skipped`, con l'avviso `verify.remote_skipped`. Con
      un errore nell'anteprima non parte.

   Su un `429`, `lgw` aspetta il `retry-after`, 5 secondi se manca, e riprova una volta,
   entro il `--timeout`. L'anteprima non chiama provider: un nodo che non le risponde è
   `node.not_ready`. Una richiesta vera senza risposta entro il `--timeout`, per esempio
   un modello locale lento, è `error` con `http_status` nullo. La risposta del modello non
   si legge: restano stato, `x-gateway-request-id` e ricevuta.
6. Revoca le chiavi, anche dopo un errore o un panico. Se `lgw` muore prima, scadono da
   sole.
7. Legge le ricevute delle chiavi con `GET /usage/receipts?key_id=`, da 60 secondi prima
   dell'inizio, ogni 2 secondi, finché ha quella di ogni richiesta vera, entro il
   `--timeout`. Una ricevuta che manca lascia `receipt` nullo, con l'avviso
   `verify.receipts_missing`: di solito il nodo non riesce a consegnare gli eventi di
   consumo.
8. Confronta con il riferimento, salva l'uscita e la stampa.

### L'esito di un modello

`result.models` ha un elemento per modello:

| Campo | Contenuto |
| --- | --- |
| `organization_id`, `model_id`, `model` | Il modello logico, con il suo nome |
| `project_id` | Il progetto della chiave usata |
| `dialect` | `chat_completions` o `embeddings` |
| `preview.error` | `null` se il piano ha almeno un tentativo. Altrimenti il codice di `error` del piano, oppure `http_<stato>` se l'anteprima non ha risposto con un piano, per esempio `http_404` per un modello che la chiave non vede |
| `preview.destinations` | Le destinazioni pianificate, nell'ordine dei tentativi del piano: `deployment_id`, `provider_family`, `local`, `translated`. `deployment_id` e `provider_family` sono nulli se l'organizzazione non mostra i deployment |
| `request.status` | `success`, `error` o `skipped` |
| `request.skipped_reason` | Con `skipped`: `remote`, modello servito solo fuori casa, o `preview_error` |
| `request.http_status`, `request.request_id` | Della risposta, quando la richiesta è partita |
| `receipt` | Dalla ricevuta: `local`, `error_category` e `warnings`, i codici degli avvisi senza ripetizioni e in ordine alfabetico. `null` senza richiesta o senza ricevuta |
| `comparison` | Il confronto con il riferimento, sotto. `null` senza riferimento |

`result.summary` conta modelli, riusciti, falliti, saltati, regressioni e modelli
cambiati.

### Il confronto

I modelli si confrontano per `model_id`. Un modello **riesce** se `preview.error` è
nullo e `request.status` non è `error`. Un modello **resta in casa** nel piano se ha
almeno una destinazione pianificata e sono tutte con `local` vero; nella ricevuta, se
`receipt.local` è vero.

| Campo | Come si confronta |
| --- | --- |
| `preview.error` | Uguale |
| `preview.destinations` | Come insieme di `deployment_id`, `local` e `translated`: con la strategia `weighted` l'ordine cambia da una richiesta all'altra |
| `request.status` | Uguale |
| `receipt.local`, `receipt.error_category`, `receipt.warnings` | Uguali, solo quando c'è la ricevuta in tutti e due gli esiti |

Il deployment del tentativo non si confronta, per lo stesso motivo dell'ordine.

`comparison.status` vale:

- `regression`, se il modello prima riusciva e ora no, oppure prima restava in casa, nel
  piano o nella ricevuta, e ora no;
- `changed`, per ogni altra differenza: avviso `verify.changed`;
- `same`, senza differenze;
- `new`, per un modello che il riferimento non ha.

`comparison.changes` elenca le differenze, con `field`, `before` e `after`. I modelli
del riferimento che non ci sono più vanno in `result.removed`, con l'avviso
`verify.changed`. Un modello che fallisce senza una regressione, come prima, perché nuovo
o senza riferimento, ha l'avviso `verify.model_failing`.

### Il salvataggio

- L'uscita JSON intera, anche senza `--json`, si salva in `verify/<data e ora>.json`
  nella cartella dell'installazione, con mode 600: `result.saved_to` la nomina. La data
  e ora è l'inizio, per esempio `20261225T102000Z.json`; se il nome c'è già, il secondo
  dopo. `lgw` tiene gli ultimi 20 file di `verify/` con un nome così, e non tocca gli altri.
- Il riferimento predefinito è il file più recente di `verify/` prima di questa
  esecuzione. `result.baseline` ne riporta file, inizio e versione dell'installazione,
  o è `null`.
- Senza riferimento c'è l'avviso `verify.no_baseline`, e questo esito diventa il
  riferimento della volta dopo. Un file di `verify/` che non si legge, o che non è
  un'uscita di `lgw verify`, si salta con lo stesso avviso. Con `--baseline` è invece
  `verify.baseline_invalid`.

### Esito

- `verify.regression` (uscita `8`): almeno una regressione. `details.models` le elenca,
  con organizzazione, modello e campi. `result` c'è, ed è salvato come gli altri.
  Tornare indietro resta una decisione: `rollback` è H5.
- Altrimenti `ok` è `true`, anche con modelli che falliscono come prima
  (`verify.model_failing`) o che sono cambiati (`verify.changed`).
- `changed` è `false`: la configurazione resta quella di prima. Restano le chiavi
  revocate nell'elenco, con il loro audit, e il file dell'esito.

## `lgw receipt verify`

**Fase 9.1** ([ADR-0061](../adr/0061-ricevute-firmate.md)).

`lgw receipt verify` controlla una [ricevuta firmata](inference-api.md#ricevuta-firmata) con le
chiavi pubbliche dell'installazione. Non usa la rete e non serve un'installazione: è fatto per
chi riceve una ricevuta da altri. Gira dove gira `lgw`, Linux su amd64.

```sh
curl -fsS https://gateway.example.com/admin/v1/receipt-keys -o chiavi.json
lgw receipt verify ricevuta.jws --keys chiavi.json \
  --issuer https://gateway.example.com \
  --body richiesta.json --salt "$SALE" --require-local
```

| Opzione | Effetto |
| --- | --- |
| `<file>` | Obbligatorio. Il valore di `x-gateway-receipt-jws`. Spazi e a capo intorno si ignorano |
| `--keys <file>` | Obbligatoria. L'elenco di `GET /admin/v1/receipt-keys`, scaricato prima. `lgw` non lo scarica da solo: l'indirizzo lo sceglie chi verifica, mai la ricevuta |
| `--issuer <url>` | La ricevuta deve venire da questa installazione: uguale a `iss`, carattere per carattere |
| `--body <file>` e `--salt <valore>` | La ricevuta deve parlare di questo documento: i byte esatti del corpo mandato, e il valore di `x-gateway-receipt-salt`. Vanno insieme (`usage.option_missing` altrimenti). Il sale può cominciare con `-`, e l'opzione lo accetta. Un valore che non è di 43 caratteri base64url è `usage.invalid`: un sale copiato a metà non vuol dire che il documento è un altro |
| `--require-local` | La richiesta deve essere rimasta in casa: `local` vero e almeno una destinazione. Con zero destinazioni `local` è vero, ma non prova niente |

I controlli e il loro ordine sono quelli di
[inference-api.md](inference-api.md#ricevuta-firmata), e il comando deve dare la stessa risposta
su tutti i [casi di prova](../../spec/fixtures/receipt/0.1/receipts.json).

- **Autentica, e con tutte le condizioni chieste:** uscita `0`. `result` riporta i claims così
  come sono firmati, la chiave con il suo stato (`active` o `retired`) e le condizioni
  controllate. Senza condizioni il comando dice solo che la ricevuta è autentica.
- **Autentica, ma una condizione non è soddisfatta:** `receipt.condition_unmet` (uscita `9`).
  `result` c'è, con l'esito di ogni condizione chiesta, anche dopo la prima che manca.
- **Non valida:** `receipt.invalid` (uscita `9`), con il motivo in `details.reason`:
  `malformed`, `header`, `revoked_key`, `signature`, `claims` o `after_retirement`. `result`
  non c'è, e i claims non si riportano: non c'è ragione di crederci.
- **Firmata con una chiave che l'elenco non ha:** `receipt.key_unknown` (uscita `9`). O l'elenco
  è più vecchio della chiave, o la ricevuta non è di quell'installazione.
- **Un file che non va:** `receipt.file_unreadable` e `receipt.keys_invalid` (uscita `2`), con
  il file in `details.file`. Il messaggio non dice che cosa c'è scritto in un elenco non valido:
  per sbaglio potrebbe essere il file di una chiave privata.
- `changed` è sempre `false`.

## Uscita JSON

Un oggetto, sempre con la stessa forma:

| Campo | Contenuto |
| --- | --- |
| `schema_version` | Versione di questo schema, `0.1.x` |
| `ok` | `true` se il comando è riuscito, anche quando non c'era nulla da fare |
| `command` | Il comando eseguito |
| `lgw_version` | La versione di `lgw` |
| `changed` | `true` se il comando ha cambiato qualcosa. Un comando ripetuto con successo dà `ok: true`, `changed: false` |
| `exit_code` | Lo stesso codice d'uscita del processo. Con `ok: true` è `0`, salvo per `confine`, che esce con il codice del comando dell'applicazione |
| `result` | Il risultato del comando, con una forma per comando (vedi lo schema). C'è sempre se `ok` è `true`; con `check` c'è anche quando fallisce, con l'esito di ogni controllo, con `confine` quando fallisce dopo l'avvio del comando, con quello che la prova ha visto, con `verify` quando trova una regressione, e con `receipt verify` quando la ricevuta è autentica ma non rispetta una condizione |
| `error` | Solo se `ok` è `false`: `code`, `message`, `remedy` e, per alcuni codici, `details` |
| `warnings` | Facoltativo: avvisi con `code` e `message`, che non fanno fallire il comando |

`message`, `remedy` e i messaggi degli avvisi sono in italiano, per la persona. L'agente
decide in base a `code`, che non cambia significato.

Con `--json` anche un errore d'uso è un oggetto, con `usage.invalid`. Fa eccezione un
comando sconosciuto, che non ha un nome da mettere in `command`: stdout resta vuoto,
stderr spiega e l'uscita è `2`.

## Codici d'uscita

| Codice | Classe |
| --- | --- |
| `0` | Riuscito, anche quando non c'era nulla da fare |
| `1` | Errore interno |
| `2` | Uso sbagliato: opzioni, argomenti o richiesta non validi |
| `3` | Conferma necessaria: operazione H5 senza `--confirm` |
| `4` | Prerequisito mancante sull'host o fuori da `lgw` |
| `5` | Servizio non pronto entro il tempo massimo |
| `6` | Conflitto con lo stato dell'installazione |
| `7` | Prova di confinamento fallita: l'applicazione ha cercato un'altra strada, o non risulta che le richieste siano rimaste in locale |
| `8` | Verifica fallita: un modello che prima riusciva ora no, o una richiesta che prima restava in casa ora no |
| `9` | Ricevuta firmata che non è valida, o che è autentica ma non rispetta una condizione chiesta |

Il `2` coincide con quello degli errori d'uso della libreria che legge le opzioni.

## Codici d'errore

Forma `area.motivo`, in minuscolo. Un codice pubblicato non cambia significato: se il
significato cambia, si crea un codice nuovo.

| Codice | Uscita | Quando |
| --- | --- | --- |
| `internal.error` | 1 | Un errore imprevisto. `details` porta quello che si sa, senza segreti |
| `usage.invalid` | 2 | Opzione sconosciuta, valore non valido o argomento mancante |
| `usage.option_missing` | 2 | Manca un'opzione obbligatoria in questo caso, per esempio `--tls-cert` con `--tls files`. `details.option` la nomina |
| `release.not_found` | 2 | La versione di `upgrade --to` non esiste, o il suo rilascio non ha `lgw` e `SHA256SUMS`. Con un repository privato, senza il token dei rilasci o con un token che non vede il repository, GitHub risponde allo stesso modo |
| `backup.not_found` | 2 | Il file di `restore` non esiste o non è un backup di `lgw` |
| `secret.file_unreadable` | 2 | Un file di `--secret-in` o di un'opzione `-file` non si legge o è vuoto. `details.file` lo nomina |
| `secret.file_exposed` | 2 | Il file di `--key-file`, o di `--token-file` di `confine`, si legge anche da altri utenti. `details.file` lo nomina |
| `client.model_unknown` | 2 | Un modello di `--model` o `--default-model` non è fra quelli che la chiave vede, o non sa fare chat. `details.model` lo nomina |
| `client.mcp_server_unknown` | 2 | Un server di `--mcp-server` non esiste, è spento o non è assegnato al progetto della chiave, o il gateway è precedente ai server MCP. `details.server` lo nomina |
| `api.request_refused` | 2 | L'Admin API ha risposto con un `4xx`. `details.status` e `details.problem` riportano la risposta |
| `api.field_missing` | 2 | Il risultato di `lgw api` non ha il campo di `--field`. La richiesta è stata eseguita: `details.status` ne dà lo stato, `details.field` il puntatore |
| `verify.baseline_invalid` | 2 | Il file di `--baseline` non si legge, o non è un'uscita di `lgw verify`. `details.file` lo nomina |
| `receipt.file_unreadable` | 2 | Il file della ricevuta o quello di `--body` non si legge. `details.file` lo nomina |
| `receipt.keys_invalid` | 2 | Il file di `--keys` non si legge o non è un elenco di chiavi: non è un JWK Set, una chiave non ha come `kid` la propria impronta, o un `kid` compare due volte. `details.file` lo nomina |
| `field.missing` | 2 | Il documento letto da `lgw field` non ha il campo del puntatore. `details.field` lo nomina |
| `confirmation.required` | 3 | Operazione H5 senza `--confirm`. `details.plan` elenca cosa farebbe |
| `os.unsupported` | 4 | Il sistema non è Linux su amd64 |
| `docker.missing` | 4 | Docker non è installato |
| `docker.unreachable` | 4 | Il demone Docker non risponde, o l'utente non ha il permesso di usarlo |
| `compose.missing` | 4 | Il plugin compose manca o è troppo vecchio. Il messaggio dice la versione minima |
| `port.in_use` | 4 | Una porta necessaria è occupata. `details.port` la nomina |
| `disk.insufficient` | 4 | Spazio libero insufficiente nella cartella. `details.required_bytes` dice quanto serve |
| `dir.not_writable` | 4 | La cartella dell'installazione non si può creare o scrivere |
| `registry.token_missing` | 4 | Il registro delle immagini chiede un token, per esempio in una copia privata, e manca il file del token |
| `registry.unauthorized` | 4 | Il registro delle immagini rifiuta il token di `--registry-token-file` |
| `release.unauthorized` | 4 | L'API dei rilasci rifiuta il token di `--releases-token-file`: non valido o scaduto |
| `registry.unreachable` | 4 | Il registro non risponde |
| `release.checksum_mismatch` | 4 | Il `lgw` scaricato per l'aggiornamento non corrisponde al checksum del rilascio |
| `outbound.proxy_unreachable` | 4 | Il proxy di `--outbound-proxy` non risponde |
| `outbound.proxy_refused` | 4 | Il proxy rifiuta la destinazione o le credenziali. `details.destination` la nomina |
| `outbound.destination_unreachable` | 4 | Il proxy risponde, ma `getbifrost.ai` non si raggiunge, per esempio perché il proxy ispeziona il TLS e manca `--outbound-ca`. `details.reason` dice perché |
| `tls.files_invalid` | 4 | Con `--tls files`: certificato o chiave mancanti, illeggibili, scaduti o che non combaciano. Con `reload` e `reconfigure` resta in uso il certificato di prima |
| `database.unreachable` | 4 | Il database esterno non risponde, o rifiuta le credenziali |
| `client.unreachable` | 4 | Il gateway non risponde all'URL di `lgw client`, o non risponde come un gateway. `details.url` lo nomina |
| `client.unauthorized` | 4 | Il gateway rifiuta la chiave di `--key-file`: sbagliata, revocata o scaduta |
| `confine.image_unavailable` | 4 | L'immagine di `--image`, o quella della sentinella, non c'è in locale e non si scarica, o Docker non ne crea il container. `details.image` la nomina |
| `confine.network_unavailable` | 4 | Docker non crea la rete interna della prova, per esempio perché non resta una sottorete privata libera o perché il bridge avrebbe un indirizzo dell'host, o la sentinella non parte. `details.docker` riporta la risposta di Docker; `details.network` e `details.reason`, quando ci sono, la sottorete che non risulta isolata dall'host e perché; `details.sentinel`, quando c'è, perché la sentinella non è partita |
| `confine.gateway_unreachable` | 4 | Prima della prova, il gateway non risponde all'URL di `confine` dall'host, o non risponde come un gateway. `details.url` lo nomina |
| `confine.key_refused` | 4 | Prima della prova, il gateway rifiuta la chiave di `--key-file`: sbagliata, revocata, scaduta o non ancora arrivata ai nodi |
| `client.no_models` | 4 | La chiave non vede nessun modello che sappia fare chat e usare strumenti |
| `control_plane.not_ready` | 5 | Il piano di controllo non è pronto entro il tempo massimo |
| `node.not_ready` | 5 | Il nodo nuovo non è pronto entro il tempo massimo. Lo slot vecchio resta in servizio; il piano di controllo, aggiornato per primo, resta alla versione nuova, che serve anche i nodi della precedente. `details.slot` nomina lo slot fermato |
| `caddy.not_ready` | 5 | Caddy non è in esecuzione, o rifiuta la configurazione nuova. `details.caddy` riporta la sua risposta, se c'è |
| `database.not_ready` | 5 | Il PostgreSQL della compose non è pronto entro il tempo massimo |
| `api.unavailable` | 5 | L'Admin API non risponde o risponde con un `5xx` |
| `confine.receipts_not_ready` | 5 | Le ricevute della prova non si stabilizzano entro il tempo massimo: il nodo non ha ancora consegnato gli eventi. Il comando è finito, e `result` c'è, senza le ricevute |
| `install.not_found` | 6 | Nella cartella non c'è un'installazione |
| `install.options_differ` | 6 | `install` con opzioni diverse dall'installazione esistente. `details.options` nomina quelle diverse. Nulla è cambiato. Se sono solo URL pubblico e TLS, il rimedio indica `reconfigure`; se sono solo le tracce o solo il proxy, `upgrade` |
| `install.foreign_files` | 6 | La cartella non è vuota e non contiene un'installazione di `lgw` |
| `install.locked` | 6 | Un altro `lgw` sta lavorando sulla stessa installazione |
| `setup.done_elsewhere` | 6 | Il primo avvio risulta già completato da qualcun altro, e `lgw` non ha il token di amministrazione |
| `upgrade.older_version` | 6 | `upgrade --to` indica una versione più vecchia di quella installata: si torna indietro con `rollback` |
| `rollback.no_previous` | 6 | Non c'è una versione precedente a cui tornare |
| `verify.unsupported` | 6 | L'installazione è precedente alla 0.6.0, che porta anteprima e ricevute. Nessuna richiesta è partita. `details.version` la nomina |
| `client.file_conflict` | 6 | Un file che `lgw client` deve scrivere esiste e non l'ha scritto lui. Nulla è cambiato. `details.file` lo nomina |
| `confine.escaped` | 7 | L'applicazione ha cercato una strada diversa dal gateway e dalle destinazioni ammesse. `result.blocked` elenca i tentativi |
| `confine.not_local` | 7 | Con `--require-local`, almeno una ricevuta non ha `local` vero: falso, o assente per un nodo precedente alla 0.6.0. `details.request_ids` nomina le richieste, al più 20 |
| `confine.no_receipts` | 7 | Con `--require-local`, nessuna ricevuta della chiave nella finestra della prova: la prova non dice dove sono andate le richieste. Di solito `--key-id` è di un'altra chiave, o l'applicazione non usa la chiave di `--key-file` |
| `verify.regression` | 8 | Almeno un modello che nel riferimento riusciva ora fallisce, o che restava in casa ora no. `details.models` li elenca; `result` c'è, con l'esito di ogni modello |
| `receipt.invalid` | 9 | La ricevuta firmata non è valida. `details.reason` dice quale controllo non passa |
| `receipt.key_unknown` | 9 | L'elenco di `--keys` non ha la chiave che ha firmato la ricevuta. `details.kid` la nomina |
| `receipt.condition_unmet` | 9 | La ricevuta è autentica, ma non rispetta una condizione chiesta. `details.conditions` elenca quali: `issuer`, `body`, `local` |

## Codici degli avvisi

| Codice | Quando |
| --- | --- |
| `tls.off` | Installazione senza TLS: va bene dietro un proxy che fa il TLS, da dichiarare fra i proxy fidati, o per una prova |
| `outbound.env_ignored` | L'ambiente ha `HTTPS_PROXY` o una variabile simile, che `lgw` e il gateway non usano, e manca `--outbound-proxy` |
| `docker.proxy_missing` | C'è `--outbound-proxy`, ma il demone Docker non ha un proxy: se l'host non esce direttamente, le immagini non si scaricano |
| `oidc.redirect_uri_changed` | `reconfigure` ha cambiato l'URL pubblico e c'è un identity provider attivo: il redirect URI nuovo, nel messaggio, va registrato nell'identity provider, altrimenti l'accesso alla console fallisce |
| `limits.per_node_during_upgrade` | Aggiornamento senza Valkey: mentre i due slot sono accesi, i limiti contano per nodo ([ADR-0043](../adr/0043-installazione-di-produzione-con-caddy-e-slot.md#conseguenze)) |
| `client.cli_missing` | L'eseguibile della CLI non è nel `PATH`: il lanciatore è pronto, la CLI va installata |
| `client.bin_dir_not_in_path` | La cartella del lanciatore non è nel `PATH`: `result.run` dà il percorso intero |
| `client.small_context` | Un modello scelto ha meno di 64k token di contesto, o un contesto che il gateway non conosce: il messaggio li nomina |
| `client.plain_http` | L'URL è `http://` e non porta a questo computer: la chiave viaggia in chiaro. Con `confine`, anche per l'URL dell'Admin API, dove viaggia il token |
| `confine.no_requests` | Con `--token-file`, nessuna ricevuta della chiave nella finestra della prova: l'applicazione non ha usato il gateway con quella chiave, o `--key-id` è di un'altra chiave. Non c'è con `--gateway-unavailable`; con `--require-local` è l'errore `confine.no_receipts` |
| `diagnose.service_not_ready` | Un servizio non è in esecuzione o non è pronto; non contano gateway e Bifrost dello slot inattivo |
| `diagnose.node_silent` | Un nodo non revocato non chiede lo snapshot da più di 90 secondi, o non l'ha mai chiesto; non conta il nodo dello slot inattivo |
| `diagnose.node_without_credentials` | Un nodo non revocato non riceve le credenziali dei provider: registrato prima dello snapshot 0.7 |
| `diagnose.config_not_applied` | Un'organizzazione attiva ha nodi attivi che non hanno applicato la sua configurazione, o non ha nodi attivi |
| `diagnose.provider_unhealthy` | Un provider abilitato è `degraded` o `down` |
| `diagnose.deployment_failing` | Un deployment ha avuto richieste nella finestra, e sono fallite tutte |
| `diagnose.api_unavailable` | L'Admin API non risponde: la diagnosi ha solo la parte dell'host |
| `verify.no_models` | Nessun modello logico abilitato da verificare: nessuna chiave creata, niente salvato |
| `verify.remote_skipped` | Senza `--allow-remote`, un modello servito solo fuori casa ha avuto solo l'anteprima |
| `verify.receipts_missing` | La ricevuta di una richiesta non è arrivata entro il tempo: di solito il nodo non consegna gli eventi di consumo |
| `verify.changed` | Un modello è diverso dal riferimento, senza regressioni, o il riferimento ha un modello che non c'è più |
| `verify.model_failing` | Un modello fallisce, come nel riferimento, o è nuovo |
| `verify.no_baseline` | Nessun riferimento leggibile in `verify/`: questo esito sarà il riferimento della volta dopo |
