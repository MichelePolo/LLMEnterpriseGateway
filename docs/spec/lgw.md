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
| `--timeout <secondi>` | Per i comandi che aspettano un servizio pronto (`install`, `reconfigure`, `upgrade`, `rollback`, `restore`), predefinito `300` |

Senza `--json` l'uscita è testo in italiano, per le persone. La forma del testo non è un
contratto.

## Comandi

| Comando | H5 | Opzioni proprie |
| --- | --- | --- |
| `check` | | Le stesse di `install`: controlla i prerequisiti di quell'installazione |
| `install` | | `--public-url`, `--admin-email`, `--tls acme\|files\|off`, `--tls-cert` e `--tls-key` (con `files`), `--acme-email` (facoltativa, con `acme`), `--database-url-file` (database esterno), `--valkey`, `--registry-token-file`, `--releases-token-file` |
| `status` | | |
| `reload` | | |
| `reconfigure` | sì | `--public-url`, `--tls acme\|files\|off`, `--tls-cert` e `--tls-key`, `--acme-email`, con le regole di `install`; quelle non date restano come sono |
| `upgrade` | | `--to <versione>`, obbligatoria; `--registry-token-file`, `--releases-token-file` |
| `rollback` | sì | |
| `backup` | | `--out <file>`, predefinito `backups/<data e ora>.dump` nella cartella |
| `restore` | sì | `<file>` |
| `logs` | | `<servizio>`, `--lines <n>` (predefinito `200`), `--since <durata>` |
| `api` | | `<metodo> <percorso>`, `--body-file`, `--secret-in`, `--secret-out`, `--idempotency-key`, `--if-match`, `--field`, `--set` |
| `uninstall` | con `--purge-data` | `--purge-data`: toglie anche database, backup e segreti |
| `version` | | |

- `check` esegue tutti i controlli e li riporta tutti, anche dopo il primo che non passa:
  una sola esecuzione mostra tutto da sistemare. Il comando fallisce con il primo
  controllo fallito, il cui codice decide l'uscita. Non crea e non cambia nulla. Con
  `--releases-token-file` prova anche il token dei rilasci: legge la release della
  propria versione.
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
    `upgrade.older_version`; la stessa, con il nodo già aggiornato, non fa nulla;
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

## Uscita JSON

Un oggetto, sempre con la stessa forma:

| Campo | Contenuto |
| --- | --- |
| `schema_version` | Versione di questo schema, `0.1.x` |
| `ok` | `true` se il comando è riuscito, anche quando non c'era nulla da fare |
| `command` | Il comando eseguito |
| `lgw_version` | La versione di `lgw` |
| `changed` | `true` se il comando ha cambiato qualcosa. Un comando ripetuto con successo dà `ok: true`, `changed: false` |
| `exit_code` | Lo stesso codice d'uscita del processo |
| `result` | Il risultato del comando, con una forma per comando (vedi lo schema). C'è sempre se `ok` è `true`; con `check` c'è anche quando fallisce, con l'esito di ogni controllo |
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
| `api.request_refused` | 2 | L'Admin API ha risposto con un `4xx`. `details.status` e `details.problem` riportano la risposta |
| `api.field_missing` | 2 | Il risultato di `lgw api` non ha il campo di `--field`. La richiesta è stata eseguita: `details.status` ne dà lo stato, `details.field` il puntatore |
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
| `tls.files_invalid` | 4 | Con `--tls files`: certificato o chiave mancanti, illeggibili, scaduti o che non combaciano. Con `reload` e `reconfigure` resta in uso il certificato di prima |
| `database.unreachable` | 4 | Il database esterno non risponde, o rifiuta le credenziali |
| `control_plane.not_ready` | 5 | Il piano di controllo non è pronto entro il tempo massimo |
| `node.not_ready` | 5 | Il nodo nuovo non è pronto entro il tempo massimo. Lo slot vecchio resta in servizio; il piano di controllo, aggiornato per primo, resta alla versione nuova, che serve anche i nodi della precedente. `details.slot` nomina lo slot fermato |
| `caddy.not_ready` | 5 | Caddy non è in esecuzione, o rifiuta la configurazione nuova. `details.caddy` riporta la sua risposta, se c'è |
| `database.not_ready` | 5 | Il PostgreSQL della compose non è pronto entro il tempo massimo |
| `api.unavailable` | 5 | L'Admin API non risponde o risponde con un `5xx` |
| `install.not_found` | 6 | Nella cartella non c'è un'installazione |
| `install.options_differ` | 6 | `install` con opzioni diverse dall'installazione esistente. `details.options` nomina quelle diverse. Nulla è cambiato. Se sono solo URL pubblico e TLS, il rimedio indica `reconfigure` |
| `install.foreign_files` | 6 | La cartella non è vuota e non contiene un'installazione di `lgw` |
| `install.locked` | 6 | Un altro `lgw` sta lavorando sulla stessa installazione |
| `setup.done_elsewhere` | 6 | Il primo avvio risulta già completato da qualcun altro, e `lgw` non ha il token di amministrazione |
| `upgrade.older_version` | 6 | `upgrade --to` indica una versione più vecchia di quella installata: si torna indietro con `rollback` |
| `rollback.no_previous` | 6 | Non c'è una versione precedente a cui tornare |

## Codici degli avvisi

| Codice | Quando |
| --- | --- |
| `tls.off` | Installazione senza TLS: va bene dietro un proxy che fa il TLS, da dichiarare fra i proxy fidati, o per una prova |
| `oidc.redirect_uri_changed` | `reconfigure` ha cambiato l'URL pubblico e c'è un identity provider attivo: il redirect URI nuovo, nel messaggio, va registrato nell'identity provider, altrimenti l'accesso alla console fallisce |
| `limits.per_node_during_upgrade` | Aggiornamento senza Valkey: mentre i due slot sono accesi, i limiti contano per nodo ([ADR-0043](../adr/0043-installazione-di-produzione-con-caddy-e-slot.md#conseguenze)) |
