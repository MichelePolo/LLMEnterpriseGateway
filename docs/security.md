# Sicurezza

Il gateway diventa il punto in cui passano tutte le chiavi dei vendor e, se abilitati, i
contenuti delle conversazioni. La sicurezza è quindi un requisito di architettura, non una
funzione aggiunta.

## Identità degli umani

- Login solo tramite IdP OIDC: Google, oppure qualunque altro provider OIDC (Microsoft
  Entra, Keycloak...) con il tipo generico `oidc`, senza modifiche al codice. In più, il
  token d'accesso personale ([ADR-0021](adr/0021-accesso-console-con-token-personale.md)).
- Il piano di controllo fa da client OIDC (codice di autorizzazione con PKCE, `state` e
  `nonce`), verifica firma, emittente, destinatario e scadenza dell'ID token, mappa claim e
  gruppi in ruoli e apre una **sessione della console**: cookie opaco `HttpOnly`, `Secure`,
  `SameSite=Strict`, salvato nel database solo come hash, valido 12 ore con 2 ore di
  inattività al massimo ([ADR-0022](adr/0022-login-oidc-e-sessione-della-console.md)).
- Le richieste che cambiano stato con il cookie devono portare l'header
  `X-Gateway-CSRF`; il login è legato al browser che lo ha avviato e lo `state` vale una
  volta sola.
- Una sessione vale solo nell'organizzazione dell'identity provider che l'ha aperta.
  Entrano solo membri, invitati o persone che una mappatura di gruppo ammette; ogni rifiuto
  finisce nell'audit come `login.failed`.
- Domini email ammessi configurabili per organizzazione.
- **Chi esce si disattiva** ([ADR-0068](adr/0068-persone-dalla-directory-aziendale.md)): finiscono
  subito le sue sessioni nell'organizzazione e il permesso di leggere i payload, e non rientra né con
  il login, né con un gruppo mappato, né con un invito. I suoi token personali si revocano, se non gli
  resta un'altra organizzazione e non è admin di installazione. Un token della chat già emesso vale
  ancora, al massimo 15 minuti.
- **Le chiavi API create da chi esce restano attive**: appartengono al progetto. La console le segnala,
  e un admin decide se ruotarle o revocarle. Finché non lo fa, chi ne ha una copia può usarle.
- Ognuno vede e chiude le proprie sessioni, un admin quelle della sua organizzazione.
- L'identità di una persona è la coppia (`issuer`, `sub`) del token OIDC, mai l'email: un
  identity provider fa entrare solo nella sua organizzazione, solo con email verificata e in
  domini dell'organizzazione ([dettagli](spec/admin-api.md#regole-di-sicurezza)).
- Per script e automazione, **token di accesso personali** (`lgw_adm_...`) con i permessi del
  loro utente, scadenza obbligatoria e revoca immediata; il primo lo riceve l'admin di
  installazione al setup ([ADR-0019](adr/0019-token-di-accesso-admin-api.md)).
- La **console** accetta anche un token personale incollato, tenuto per default solo nella
  scheda del browser ([ADR-0021](adr/0021-accesso-console-con-token-personale.md)): serve
  prima di configurare un identity provider e come accesso di emergenza.
- **Persone e gruppi possono arrivare dalla directory aziendale** con SCIM 2.0
  ([specifica](spec/scim.md)): ruoli e uscita di chi è gestito li decide lei. Il suo token
  (`lgw_scim_...`) vale solo per SCIM e solo per la sua organizzazione, è salvato come hash e **non
  scade**: un token scaduto fermerebbe in silenzio le uscite. Chi ha quel token, o può scrivere nella
  directory, può nominare admin dell'organizzazione attraverso i gruppi associati.
- L'effetto di un'uscita dipende da quando la directory avvisa: Entra di solito ogni 40 minuti circa.
  Per un'uscita urgente un admin disattiva la persona anche nella console.

## Ruoli (RBAC)

| Ruolo | Ambito | Può |
| --- | --- | --- |
| Admin di installazione | Installazione | Creare e disattivare organizzazioni e nominarne gli admin; non vede i dati interni delle organizzazioni se non ne è membro ([ADR-0009](adr/0009-admin-di-installazione.md)) |
| Admin di organizzazione | Organizzazione | Tutto nell'organizzazione: provider, modelli, utenti, IdP, policy, limiti |
| Admin di progetto | Progetto | Chiavi, limiti e logging del progetto entro i tetti dell'organizzazione |
| Membro di progetto | Progetto | Creare, ruotare e revocare chiavi del progetto entro i suoi limiti, se l'organizzazione non lo riserva agli admin di progetto (`members_can_create_keys`); vedere consumi |
| Viewer di progetto | Progetto | Solo lettura di configurazione e consumi |
| Auditor | Organizzazione | Solo lettura di audit log ed esportazioni, e di tutti i progetti come viewer; nessuna modifica |
| Lettore | Organizzazione | Solo lettura di modelli, propagazione e progetti visibili; il ruolo minimo di un membro |
| Lettore di payload | Permesso aggiuntivo | Leggere i payload registrati; ogni lettura è auditata. Non viene con nessun ruolo: lo assegna un admin di organizzazione, anche a se stesso perché spesso è l'unico, e assegnazione e revoca finiscono nell'audit come `member.payload_reader_granted` e `member.payload_reader_revoked` |

Sopra i ruoli, il PDP valuta regole ABAC scritte come policy as code in Cedar, sulle sole
richieste di inferenza: chiave, progetto e organizzazione; modello, provider, modello del
provider e «in casa» della destinazione; dialetto, streaming, strumenti, immagini, ora,
giorno, limite di token e [campi inoltrati](spec/inference-api.md#campi-inoltrati) della
richiesta ([schema](../spec/cedar/gateway.cedarschema)).
Sono validate contro lo schema del gateway prima del salvataggio
([ADR-0015](adr/0015-cedar-motore-di-policy.md)). Le policy possono solo restringere: il
permesso di base è implicito, si scrivono solo regole `forbid`, valutate sul nodo per ogni
destinazione della rotta; un rifiuto dà `403` e una voce di audit `inference.denied`
([ADR-0026](adr/0026-policy-cedar-sulle-destinazioni.md)).

## Chiavi per i software esterni

- Generate dal Credential Service con prefisso riconoscibile (es. `lgw_`), utile anche per
  la scansione di segreti nei repository.
- Salvate solo come hash SHA-256 (`sha256:<hex>`): con almeno 256 bit casuali per chiave un
  hash lento come quelli delle password non serve, e il nodo verifica una chiave con una
  sola ricerca in memoria. Mostrate in chiaro una volta sola.
- Appartengono a un progetto, con scadenza opzionale, modelli consentiti e limiti propri.
- Il nodo controlla la scadenza da solo, senza aspettare lo snapshot successivo: una chiave
  oltre `expires_at` è rifiutata anche se lo snapshot la dà ancora attiva, e una data
  illeggibile la rifiuta.
- Rotazione con periodo di sovrapposizione; revoca propagata con lo snapshot successivo.
  Un nodo isolato dal piano di controllo non la riceve: con `node_max_disconnected_seconds`
  impostato smette di servire oltre quel tempo, così una revoca vale ovunque entro il limite
  ([ADR-0031](adr/0031-compatibilita-snapshot-ed-eta-massima.md)).

### Token della chat della console

La chat della console chiama i nodi con un token breve al posto di una chiave
([ADR-0036](adr/0036-chat-nella-console.md), regole in
[inference-api.md](spec/inference-api.md#token-della-chat)).

- JWT firmato EdDSA dal piano di controllo con una chiave sua, diversa da quella degli
  snapshot e cifrata con la chiave master. I nodi lo verificano con la chiave pubblica che
  arriva nello snapshot firmato.
- Dura al massimo 15 minuti e vale solo su `GET /v1/models` e `POST /v1/messages`, con le
  regole del progetto: budget, rate limit, policy e logging dei payload.
- La console lo tiene solo in memoria, mai in `localStorage` né in un cookie; il server non
  lo conserva.
- Non si revoca uno per uno: togliere un utente ferma la sua chat entro la scadenza,
  spegnere la chat dell'organizzazione la ferma al primo snapshot nuovo.

## Console nel browser

La console tiene in memoria il token d'accesso personale e il token della chat: uno script
iniettato nella pagina potrebbe leggerli. Il `control-plane` la serve dal suo binario con
queste intestazioni ([ADR-0037](adr/0037-console-servita-dal-control-plane.md)).

Sulle risposte della console, la Content-Security-Policy:

```
default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline';
img-src 'self' data: blob:; font-src 'self'; connect-src 'self' <origine di gateway_url>;
object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'
```

- Gli script partono solo dai file della console: niente codice nella pagina, niente
  `eval`. Uno script iniettato non parte.
- Le chiamate vanno solo alla console stessa e all'origine dell'URL del gateway, che serve
  alla chat. Si legge dalle impostazioni dell'installazione e un cambio vale subito.
- Gli stili in linea sono ammessi, perché le librerie dell'interfaccia li usano; uno stile
  non esegue codice.

Su tutte le risposte, API comprese: `X-Content-Type-Options: nosniff`,
`Referrer-Policy: no-referrer`, `Cross-Origin-Opener-Policy: same-origin`,
`X-Frame-Options: DENY`, `Permissions-Policy` senza fotocamera, microfono e posizione, e
`Strict-Transport-Security` di un anno quando l'URL pubblico è in https.

In sviluppo, con Vite, queste intestazioni non ci sono.

## Segreti dei vendor

- Custoditi dietro il Secret Vault Port: implementazione iniziale cifrata nel DB con
  AES-256-GCM e una chiave derivata dalla chiave master (la envelope encryption, con una
  chiave per organizzazione, la usano solo i payload); poi Vault, KMS cloud, secret
  Kubernetes.
- I nodi li ricevono nello snapshot dentro `secrets`, un JWE con un destinatario per ogni
  nodo attivo e la chiave di ciascun nodo derivata dal suo token
  ([ADR-0032](adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md)). Su disco restano
  cifrati: chi ha la copia dello snapshot senza il token non li legge. In chiaro esistono
  solo nella memoria del nodo, che li manda al provider a ogni richiesta; Bifrost non ne
  conserva (chiavi dirette). Mai nei log.
- L'API di gestione di Bifrost chiede una password generata dall'installazione: senza,
  chi raggiunge la sua porta potrebbe aggiungere una chiave condivisa o riaccendere il suo
  registro ([ADR-0034](adr/0034-bifrost-configurato-da-file-senza-chiavi-e-senza-registro.md)).
- Un nodo revocato non è più destinatario degli snapshot successivi, ma le credenziali che
  ha già ricevuto restano leggibili con il suo token: se il nodo può essere compromesso,
  dopo la revoca si ruotano anche le credenziali dei provider.
- L'export di configurazione non esiste ancora: quando arriverà non li includerà.
- Gli errori dei provider non arrivano al client così come sono: possono nominare l'account
  del gateway presso il vendor (limiti di frequenza, credenziali rifiutate) o indirizzi
  interni. Il client riceve il messaggio del provider solo per le richieste non valide, che
  può correggere; negli altri casi un messaggio generico, e il dettaglio resta nei log del
  nodo. Anche le intestazioni di risposta dei provider non si inoltrano
  ([bifrost.md](spec/bifrost.md)).

## Payload e dati personali

Regole in [ADR-0005](adr/0005-logging-payload-configurabile.md). In sintesi: default solo
metadati, ereditarietà che può solo restringere, redazione PII e segreti attiva di
default, cifratura per organizzazione con crypto-shredding, lettura come permesso separato
e auditato. La redazione avviene sul nodo prima che il payload tocchi il disco (email,
telefoni con prefisso internazionale, IBAN e carte con controllo del checksum, segreti in
formati noti); la chiave dati di ogni organizzazione sta solo nel piano di controllo,
cifrata con la chiave master ([ADR-0025](adr/0025-cattura-e-archivio-dei-payload.md)).

Il registro delle richieste di Bifrost è spento: di default salverebbe il testo di ogni
richiesta e risposta, fuori da queste regole
([ADR-0034](adr/0034-bifrost-configurato-da-file-senza-chiavi-e-senza-registro.md)).

Con le [tracce facoltative](observability.md#tracce-nellinstallazione) anche il profilo
`otel` imposta `disable_content_logging: true`, esclude i payload grezzi, non seleziona
header e rimuove attributi di errore a testo libero. Questa restrizione vale anche se
un'organizzazione abilita la cattura dei payload nel gateway. Il collector riceve
metadati interni, inclusi nomi di modelli e identificativi. Limita accesso e conservazione,
scarta i messaggi di stato liberi prima di archiviare e non abilitare esportatori di
debug. L'indirizzo compare in chiaro nella configurazione e non deve contenere segreti.
La fiducia nel DNS, nella destinazione e nelle sue regole di rete è di chi installa.

## Audit

- Registro immutabile (append-only) di modifiche di configurazione, login, emissione e
  revoca di chiavi, letture di payload.
- Ogni voce: chi, cosa, quando, da dove, versione prima e dopo.
- Si legge dall'Admin API. L'esportazione verso un SIEM tramite `EventSink` non esiste
  ancora.

## Dipendenze e segreti

Il codice che gira non è solo il nostro: alcune centinaia di crate e i pacchetti npm della
console. Tre controlli girano in CI a ogni modifica e ogni lunedì mattina, perché un avviso su una
dipendenza arriva senza un nostro commit ([security.yml](../.github/workflows/security.yml)).

- **Dipendenze Rust**, con cargo-deny e le regole di [deny.toml](../deny.toml):
  - vulnerabilità note, crate non più mantenuti o ritirati;
  - solo licenze che chiedono al più la nota di copyright, nessun copyleft;
  - solo crates.io come origine, nessuna dipendenza da git.
- **Dipendenze npm** della console, con `npm audit`. Le licenze dei pacchetti che finiscono
  nel bundle le controlla la build della console, che scrive le loro note
  ([development.md](development.md#note-di-terze-parti)).
- **Segreti**: gitleaks legge ogni commit della storia, con le sue regole per le chiavi dei
  fornitori e una nostra per chiavi e token del gateway ([.gitleaks.toml](../.gitleaks.toml)).

Un avviso che non ci riguarda si registra in `deny.toml` con il motivo e con ciò che deve
cambiare perché se ne vada. Oggi sono due: `rsa` 0.9 (il piano di controllo verifica solo
firme, senza chiavi private) e `chrono`, non più mantenuto e portato da `openidconnect`.
Una voce che non corrisponde più a niente ferma il controllo: la lista non sopravvive ai
suoi motivi. I valori finti dei test, che gitleaks prenderebbe per segreti, stanno in
`.gitleaks.toml`, ognuno legato alla sua regola e ai suoi file: una chiave vera di un
fornitore negli stessi file si trova lo stesso.

Le azioni della CI sono fissate al loro commit, non a un tag che si può spostare, e
`spec/tools/check_security.py` rifiuta in CI un'azione che non lo è. Lo stesso vale per
le immagini: quelle da cui partono le nostre e quelle di terzi di un'installazione sono
fissate al loro digest. Le nostre girano come utente non root. Solo il workflow del
rilascio può scrivere nel repository e pubblicare immagini, e non parte mai da una pull
request ([rilasci](development.md#rilasci)).

## Prova di confinamento

`lgw confine` esegue il codice di un'applicazione sul computer di chi sviluppa o in CI, per
provare che parla solo con il gateway ([ADR-0055](adr/0055-prova-di-confinamento.md),
[lgw.md](spec/lgw.md#lgw-confine)). Le regole:

- **La chiave non passa dalla riga di comando.** Chiave e variabili di `--env` arrivano al
  container con un file d'ambiente temporaneo, in una cartella leggibile solo dalla
  persona, tolto appena Docker l'ha letto, prima che il comando parta: nemmeno un `lgw`
  interrotto lo lascia sul disco. Il rapporto non le riporta.
- **Il token delle ricevute resta a `lgw`.** Il token dell'Admin API di `--token-file`
  si legge da un file con le regole della chiave (leggibile solo dalla persona), che non
  può stare nella cartella che il container vede in `/work`, link risolti; va solo
  all'Admin API, mai al container, e non compare nel rapporto né nei messaggi; con un URL
  `http://` verso un altro host c'è l'avviso `client.plain_http`. Basta un token di sola
  lettura (`project_viewer`). Un `--key-id` che non ha la forma di un id non si ripete nel
  messaggio d'errore: potrebbe essere la chiave, incollata al posto sbagliato.
- **`--require-local` fallisce chiuso.** Una ricevuta senza `local` vero conta come non
  locale; nessuna ricevuta è un errore (`confine.no_receipts`), non un avviso; l'elenco
  deve restare uguale per più dell'attesa massima del nodo fra due consegne, così una
  ricevuta in ritardo non lascia passare la prova.
- **Rete interna.** Il container dell'applicazione sta su una rete Docker `--internal`,
  senza rotta verso fuori, e il bridge non ha un indirizzo dell'host
  (`gateway_mode_ipv4=isolated`): da lì non si raggiungono nemmeno i servizi dell'host.
  Dopo aver creato la rete `lgw` lo chiede a Docker (nessun gateway) e al kernel
  dell'host (nessuna rotta verso la sottorete), e se una delle due risposte manca o dice
  altro non parte. Le query DNS arrivano solo alla sentinella e non escono; un
  nome che il rapporto non saprebbe scrivere non ha indirizzo, e un tentativo si conta
  sempre, anche quando il nome va ripulito.
- **La sentinella non esce.** Anche lei sta solo sulla rete interna. Le connessioni verso
  il gateway e verso le destinazioni di `--allow` le apre `lgw` sull'host, attraverso un
  socket Unix in una cartella temporanea della persona: dall'host partono solo quelle.
- **Il relay apre solo quello che la prova ammette.** Ogni connessione al socket porta un
  token casuale della prova, confrontato in tempo costante. La sentinella nomina il
  gateway, o una destinazione di `--allow` per nome e porta, mai un indirizzo: chi
  riuscisse a parlare con il socket non potrebbe aprire altro.
- **Tre capability, solo alla sentinella.** `NET_ADMIN` per la rotta locale dei suoi
  indirizzi, `NET_RAW` per vedere i tentativi verso le porte su cui non ascolta,
  `NET_BIND_SERVICE` per il DNS e le porte 80 e 443. Valgono nel suo spazio di rete, non
  sull'host; le altre le sono tolte (`--cap-drop ALL`), il file system è in sola lettura
  e `no-new-privileges` le impedisce di acquisirne. Il container dell'applicazione non
  riceve capability in più, e nessuno dei due monta il socket di Docker.
- **Niente resta acceso.** Se `lgw` viene interrotto, la sentinella vede chiudersi il
  socket e si ferma; container e rete rimasti, con l'etichetta di un `lgw` che non c'è
  più, li toglie l'esecuzione successiva.
- **Immagine fissata.** La sentinella gira con l'eseguibile di `lgw` montato in sola
  lettura in un'immagine minima fissata per digest
  ([ADR-0045](adr/0045-rilasci-release-please-e-immagini.md)).
- **Limite dichiarato.** È una prova per un'applicazione distratta, non per una ostile: un
  indirizzo IP scritto nel codice non esce, ma il rapporto non lo nomina.

## Ricevute firmate

**Fase 9.1** ([ADR-0061](adr/0061-ricevute-firmate.md)). Ogni nodo firma la
[ricevuta](spec/inference-api.md#ricevuta-firmata) delle richieste, e chi ha le chiavi pubbliche
la verifica senza fidarsi di chi gliela mostra, con `lgw receipt verify` o con una libreria JOSE.
Le difese sono in fondo alla [tabella delle minacce](#minacce-principali-prima-lista).

- **La chiave privata resta sul nodo.** Nasce lì, sta in un file `600` nella sua cartella dati, e
  non è nei log, nel backup o in una risposta. Non si ricava dal token del nodo: il piano di
  controllo ha visto il token, e potrebbe firmare al posto suo.
- **Per registrarla serve possederla.** La registrazione è firmata con la chiave stessa e legata
  al token del nodo. Una chiave ritirata, revocata o di un altro nodo si rifiuta. Ogni
  registrazione è nell'audit.
- **Chi ruba il token di un nodo** può registrare una chiave sua e firmare ricevute false. Si
  vede: la chiave nuova è nell'audit e nell'elenco pubblico, e il nodo vero trova la sua
  ritirata e lo scrive nel log. Il rimedio è revocare la chiave e il nodo.
- **Rotazione e revoca sono diverse.** Dopo una rotazione le ricevute vecchie valgono ancora.
  Dopo una revoca non vale più nessuna: chi ha copiato la chiave può scrivere la data che vuole.
  Il nodo cancella la parte privata di una chiave ritirata o revocata, e dopo una revoca il
  piano di controllo non accetta una sua chiave nuova finché un admin non chiede la rotazione.
  Dopo il ripristino di un backup più vecchio di una revoca, la revoca va ripetuta.
- **Chi verifica sceglie le chiavi.** Un verificatore non prende mai una chiave, o un indirizzo,
  dalla ricevuta: l'header ha solo `alg`, `typ` e `kid`, e ogni altro campo (`jwk`, `jku`,
  `x5u`) la fa rifiutare. `alg: none` e gli algoritmi a chiave condivisa non passano.
- **Un tipo per ogni documento.** Ricevute, token della chat e registrazioni hanno un `typ`
  diverso: uno non passa per l'altro.
- **Nessuna persona e nessun testo.** Nella ricevuta non ci sono nomi, email o id utente; per la
  chat della console manca anche la chiave, che contiene l'id dell'utente. Del corpo c'è solo
  un'impronta con sale, e il sale lo ha solo il client.
- **L'elenco pubblico dice poco.** Senza login si vede quante chiavi ci sono state e quando, non
  di quali nodi.

Una ricevuta valida **non prova**:

- che la configurazione sia vera: `local` vuol dire che l'admin ha dichiarato quella
  destinazione ospitata in casa ([ADR-0039](adr/0039-modelli-ospitati-in-casa.md));
- che il nodo sia integro: chi lo controlla ha la chiave;
- che l'elenco delle chiavi sia onesto: il piano di controllo non può firmare al posto di un
  nodo, ma può pubblicare una chiave in più. Chi teme questo caso conserva le proprie copie
  dell'elenco;
- che cosa ha fatto il provider dei dati, e che cosa ha risposto il modello: gli header partono
  prima della risposta;
- che non ci siano altre richieste, o altre strade: per quello c'è la
  [prova di confinamento](#prova-di-confinamento).

## Prove di capacità

Una prova di capacità manda a un deployment poche richieste fisse, con la credenziale
dell'organizzazione, per vedere se una capacità c'è davvero
([ADR-0056](adr/0056-prove-di-capacita.md), [specifica](spec/capability-tests.md)). Le
regole:

- **Il lavoro non porta testo.** Il lavoro che arriva al nodo porta id, nomi delle prove,
  colori delle immagini e importo confermato. Prompt, schemi e immagini stanno nella suite
  compilata nel nodo: chi lancia una prova non può far arrivare a un provider un testo suo
  con la credenziale dell'organizzazione.
- **Solo i deployment dell'organizzazione, come li descrive lo snapshot.** Il nodo usa il
  deployment del suo snapshot firmato, che deve appartenere all'organizzazione della prova
  (`deployment_missing` altrimenti), con la credenziale, il Bifrost e le regole di uscita di
  quello snapshot. Un lavoro non può indicare un indirizzo né una credenziale.
- **Nessun ripiego sul piano di controllo.** Le prove di capacità le esegue solo un nodo: il
  piano di controllo non chiama i provider per conto di una prova, e la credenziale resta
  dove la porta lo snapshot ([ADR-0032](adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md)).
- **Tre freni al costo.** Un deployment non locale chiede una conferma esplicita: un importo
  non minore della stima, o il costo sconosciuto accettato. Il nodo ferma la prova prima di
  una richiesta che potrebbe superare l'importo (`cost_cap`). I budget dell'organizzazione
  e del progetto predefinito valgono come per il traffico.
- **Chi può.** Lanciare, vedere e applicare è dell'admin di organizzazione; scegliere il nodo
  e vedere quale nodo ha eseguito la prova è solo dell'admin d'installazione. Ogni prova ha
  la voce d'audit `capability_test.launched`.
- **Risultati senza contenuto.** Il nodo restituisce esiti, codici e numeri, mai il testo
  delle risposte, e il piano di controllo li valida contro lo schema e le prove del lavoro.
  Gli eventi delle prove non salvano payload, qualunque sia la politica di logging.
- **Un esito non cambia il routing da solo.** Il piano delle richieste usa solo le capacità
  dichiarate. Un esito entra nelle capacità quando l'admin lo applica: una modifica normale,
  con `If-Match`, una versione della configurazione e la voce d'audit
  `deployment.capabilities_applied`. Gli esiti `inconclusive` e quelli `stale` non si
  applicano.

- **Un risultato solo dal nodo che ha preso la prova.** Il piano di controllo accetta il
  risultato solo dal nodo a cui ha dato la prova, mentre è `running` e fino a 60 secondi
  dopo `expires_at`, e tiene il primo. Una prova di capacità va solo a una richiesta di un
  nodo che legge le credenziali e dichiara la suite, una alla volta per nodo.

Le difese del nodo e del piano di controllo sono nella tabella delle minacce, sotto.

## Minacce principali (prima lista)

La colonna **Test** nomina la prova di ogni difesa: `file::nome` per i test Rust e `file::titolo`
per quelli della console. `spec/tools/check_security.py`, che gira in CI, controlla che
ogni test nominato qui esista ancora: un test rinominato o tolto ferma la CI finché questa
tabella non torna vera.

| Minaccia | Contromisura | Test |
| --- | --- | --- |
| Furto di una chiave client | Hash, prefisso per secret scanning, limiti per chiave, revoca rapida | `crates/config/src/snapshot.rs::key_hash_format`<br>`crates/gateway/src/tests.rs::keys_are_required`<br>`crates/config/src/snapshot.rs::expired_keys_are_refused`<br>`crates/gateway/src/tests.rs::limits_refuse_with_429`<br>`crates/control-plane/tests/admin_api.rs::configuration_reaches_a_signed_snapshot`<br>`crates/gateway/src/sync.rs::only_a_node_with_a_control_plane_expires`<br>La regola `lgw-token` di gitleaks in CI |
| Furto del token della chat (XSS nella console, estensione del browser) | Scadenza di 15 minuti, solo due endpoint, regole del progetto, solo in memoria. Il rendering con mdlib-pure senza HTML grezzo e la Content-Security-Policy della console, che ammette script solo dai suoi file, riducono la superficie XSS ([ADR-0036](adr/0036-chat-nella-console.md), [Console nel browser](#console-nel-browser)) | `crates/config/src/chat_token.rs::the_test_vectors_get_the_reasons_of_the_reference`<br>`crates/gateway/src/tests.rs::a_chat_token_works_where_the_chat_needs_it_and_nowhere_else`<br>`console/src/test/chat-flow.test.tsx::streams an answer from the node with the chat token, reasoning first, rendered safely`<br>`crates/control-plane/src/console.rs::the_policy_allows_scripts_only_from_the_console`<br>`crates/control-plane/tests/console.rs::the_page_has_no_inline_script`<br>`console/src/test/theme.test.tsx::loads every script from a file of the console` |
| Token della chat falsificato o riusato altrove | Firma Ed25519 con `kid` noto, header e claims esatti (niente `alg: none`), emittente e destinatario fissi, durata massima controllata dal nodo, progetto dell'organizzazione del token. Un rifiuto è un `401` uguale per ogni motivo | `crates/config/src/chat_token.rs::the_test_vectors_get_the_reasons_of_the_reference`<br>`crates/config/src/chat_token.rs::without_chat_settings_no_token_is_valid`<br>`crates/gateway/src/tests.rs::refused_chat_tokens_look_like_a_wrong_key`<br>`crates/control-plane/tests/chat.rs::chat_tokens_follow_the_roles_and_the_organization_switch`<br>Gli stessi vettori in `spec/tools/validate_documents.py` |
| Un sito qualunque usa il browser di un utente per chiamare il nodo (CORS) | CORS solo per l'origine della console, solo sui due endpoint della chat, mai con credenziali del browser: il token viaggia in un header, che un altro sito non conosce | `crates/gateway/src/tests.rs::cors_answers_only_the_console_and_only_for_the_chat`<br>`crates/control-plane/src/api/chat.rs::the_console_origin_is_scheme_host_and_port` |
| Esfiltrazione di dati attraverso quello che scrive il modello (un allegato con istruzioni che fanno scrivere un'immagine con i dati nell'indirizzo) | Nella chat le immagini scritte dal modello non si caricano, compaiono come link; i link si aprono senza `Referer`; niente HTML grezzo né URL `javascript:` | `console/src/test/chat.test.ts::never loads an image: it becomes a link the user may open`<br>`console/src/test/chat.test.ts::keeps raw HTML as text and links only to web pages, in a new tab without Referer` |
| Corpi enormi per esaurire la memoria del nodo | Limite esplicito di 32 MiB per ogni richiesta d'inferenza, `413` prima di chiamare il provider ([inference-api.md](spec/inference-api.md#limite-delle-richieste)) | `crates/gateway/src/tests.rs::bodies_over_32_mib_get_413_in_the_dialect` |
| Il provider di un'organizzazione risponde con un corpo enorme, un evento SSE senza fine o un evento a pezzi minuscoli, per riempire la memoria o la CPU di un nodo condiviso con altre organizzazioni | Una risposta letta intera è al massimo di 64 MiB (lunghezza annunciata controllata prima, byte mentre arrivano), un evento di uno stream di 16 MiB, un corpo d'errore si legge per i primi 64 KiB; oltre, il nodo smette di leggere e risponde `provider_error` non ripetibile, anche nella modalità fedele. Lo stream si legge una riga alla volta, guardando ogni byte una volta, con i fine riga CRLF, LF o CR anche spezzati fra due pezzi ([inference-api.md](spec/inference-api.md#limiti-delle-risposte-dei-provider)) | `crates/adapter-common/src/lib.rs::a_body_over_the_limit_is_never_held_whole`<br>`crates/adapter-common/src/lib.rs::an_announced_length_over_the_limit_is_refused_before_reading`<br>`crates/adapter-common/src/lib.rs::an_error_body_is_read_only_at_its_start`<br>`crates/adapter-common/src/lib.rs::a_stream_event_over_the_limit_stops_the_stream`<br>`crates/adapter-common/src/lib.rs::an_event_holds_at_most_the_limit_however_it_arrives`<br>`crates/adapter-common/src/lib.rs::a_line_ends_with_crlf_lf_or_cr_even_split_between_chunks`<br>`crates/gateway/src/tests.rs::a_faithful_stream_event_over_the_limit_stops_the_stream` |
| Una richiesta con migliaia di parti che producono avvisi (una conversazione lunga, cento strumenti) gonfia l'header della ricevuta oltre i limiti dei proxy, o costa al nodo un lavoro quadratico | Gli avvisi della ricevuta e dell'evento hanno il campo senza indici (`messages[].content[]`), ogni coppia una volta sola in un insieme ordinato: il loro numero dipende dal codice, non dalla richiesta. Fanno eccezione i nomi dei campi sconosciuti, che sceglie il client: al più 16 identificatori semplici, poi un solo `*` per gli altri e per i nomi con caratteri diversi da lettere e cifre ASCII, `_` e `-` ([inference-api.md](spec/inference-api.md#campi-sconosciuti)). L'header ne elenca al più 32 e conta gli altri in `warnings_omitted` ([inference-api.md](spec/inference-api.md#ricevuta)) | `crates/gateway/src/tests.rs::warnings_are_counted_once_without_indices`<br>`crates/gateway/src/tests.rs::a_thousand_unknown_fields_are_sixteen_names_and_a_star`<br>`crates/canonical/src/request.rs::unknown_fields_are_at_most_16_names_and_a_star`<br>`crates/gateway/src/receipt.rs::many_warnings_of_one_kind_are_one_pair`<br>`crates/gateway/src/receipt.rs::the_header_lists_at_most_32_warnings` |
| Un campo sconosciuto di Chat Completions accende una funzione del provider che il gateway non vede: dati conservati presso il provider (`store: true`), una ricerca web a pagamento fuori dal metering | Il nodo inoltra solo i campi di un elenco fisso nel codice, oggi `logprobs` e `top_logprobs`, esaminati per costo, dati conservati e chiamate verso l'esterno; nessuna impostazione lo allarga. I valori si controllano all'ingresso come per i campi noti, l'adattatore scrive solo i nomi dell'elenco e solo verso le destinazioni con la capacità, e dalla risposta torna solo il campo che l'elenco dichiara. Le organizzazioni li vietano con le policy (`context.extra_fields`) ([inference-api.md](spec/inference-api.md#campi-inoltrati), [ADR-0058](adr/0058-elenco-dei-campi-inoltrati-su-chat-completions.md)) | `crates/dialect-chat/src/forwarded.rs::only_the_capability_lets_a_field_through`<br>`crates/dialect-chat/src/forwarded.rs::values_are_checked_as_for_the_known_fields`<br>`crates/gateway/src/tests.rs::forwarded_fields_reach_the_destinations_that_take_them`<br>`crates/adapter-bifrost/src/lib.rs::only_the_chat_route_of_openai_carries_the_forwarded_fields`<br>`crates/policy/src/lib.rs::forwarded_fields_only_toward_local_models` |
| L'anteprima (`x-gateway-dry-run`) usata per provare una rotta all'infinito senza essere contati, o per leggere la configurazione | L'anteprima passa da chiave, policy, vincoli e ammissione come la richiesta vera, ne ripete gli errori, e conta nei limiti di frequenza quando il piano ha almeno un tentativo. Non chiama nessun provider. Nomina deployment e famiglia solo se l'organizzazione li rivela già nella ricevuta; altrimenti una destinazione è la sua posizione, `local` e il motivo per cui è uscita. Gli identificativi delle policy sono gli stessi che il `403` della richiesta vera già nomina ([inference-api.md](spec/inference-api.md#anteprima)) | `crates/gateway/src/tests.rs::a_dry_run_counts_in_the_rate_limits`<br>`crates/gateway/src/tests.rs::a_dry_run_is_refused_like_the_real_request`<br>`crates/gateway/src/tests.rs::a_dry_run_answers_with_the_plan_in_every_dialect` |
| Abuso di costi | Budget a cascata e rate limit, applicati dai nodi. Con più nodi le richieste e le richieste contemporanee si contano nello store dei contatori all'ammissione, con lease che scadono se un nodo cade ([ADR-0042](adr/0042-richieste-contate-nello-store-all-ammissione.md)). Le soglie d'avviso dei budget si salvano, ma l'avviso non è ancora emesso ([domande aperte](open-questions.md)) | `crates/gateway/src/tests.rs::limits_refuse_with_429`<br>`crates/gateway/src/limits.rs::budget_adds_baseline_and_local_spend`<br>`crates/gateway/src/limits.rs::requests_are_counted_per_window`<br>`crates/gateway/src/limits.rs::requests_hold_on_the_sum_of_the_nodes_from_the_first_request`<br>`crates/gateway/src/limits.rs::concurrent_requests_hold_on_the_sum_of_the_nodes`<br>`crates/gateway/src/limits.rs::the_slots_of_a_dead_node_come_back_when_its_leases_expire`<br>`crates/gateway/src/limits.rs::budgets_are_shared_and_a_store_down_leaves_each_node_its_own_counts`<br>`crates/gateway/src/counters.rs::valkey_follows_the_contract`<br>`crates/control-plane/tests/limits.rs::limits_effective_settings_and_spend`<br>Nessuno per l'avviso, che non esiste ancora |
| Esfiltrazione di chiavi vendor | Vault, cifratura per nodo, nessun segreto nei log né nelle risposte dell'Admin API, che dice solo se una credenziale c'è. Il documento di una versione, e quindi confronto ed esportazione, dice solo `has_credential` | `crates/control-plane/src/crypto.rs::sealed_values_are_bound_to_key_and_context`<br>`crates/config/src/secrets.rs::seals_for_each_recipient_and_only_for_them`<br>`crates/config/src/secrets.rs::a_tampered_jwe_does_not_open`<br>`crates/control-plane/tests/admin_api.rs::provider_credentials_reach_only_the_active_nodes`<br>`crates/gateway/src/tests.rs::a_node_that_cannot_read_the_credentials_never_calls_without_them`<br>`crates/config/src/secrets.rs::debug_never_prints_credentials_or_keys`<br>`crates/config/src/lib.rs::control_plane_reads_values_and_hides_secrets`<br>`crates/control-plane/tests/config_versions.rs::a_version_keeps_the_configuration_without_secrets_or_keys`<br>`console/src/test/console-flows.test.tsx::masks a saved credential and says when Bifrost does not use it` |
| Prompt con dati sensibili registrati | Default solo metadati, redazione, retention. Dalla 7.3 la risposta di uno stream si redige ricomposta, come JSON, così un dato spezzato fra due eventi non sfugge ([observability.md](observability.md#payload-store)) | `crates/control-plane/src/api/logging.rs::defaults_are_metadata_only_with_redaction`<br>`crates/control-plane/src/api/logging.rs::a_child_can_only_restrict`<br>`crates/gateway/src/tests.rs::payloads_follow_the_logging_policy`<br>`crates/gateway/src/redact.rs::personal_data_is_replaced`<br>`crates/gateway/src/redact.rs::secrets_are_replaced`<br>`crates/gateway/src/capture.rs::events_follow_the_schema_and_are_redacted`<br>`crates/gateway/src/capture.rs::a_stream_that_does_not_reassemble_is_saved_only_without_redaction`<br>`crates/control-plane/tests/payloads.rs::logging_policy_and_payload_store` |
| I logprobs salvati nel payload ricostruiscono un testo che la redazione ha coperto: i loro token spezzano le parole e i `bytes` sono numeri | Dalla risposta salvata escono `choices[].logprobs`, anche dalla risposta ricomposta di uno stream, e il record lo dichiara con `omitted: ["logprobs"]`; uno stream con logprobs che non si ricompone non si salva ([osservabilità](observability.md#payload-store)) | `crates/gateway/src/capture.rs::logprobs_never_reach_the_saved_body`<br>`crates/gateway/src/tests.rs::forwarded_fields_reach_the_destinations_that_take_them` |
| La console incorporata in un altro sito per far cliccare l'utente (clickjacking) | `frame-ancestors 'none'` e `X-Frame-Options: DENY` su ogni risposta ([Console nel browser](#console-nel-browser)) | `crates/control-plane/tests/console.rs::every_response_has_the_security_headers`<br>`crates/control-plane/src/console.rs::the_policy_allows_scripts_only_from_the_console` |
| Accesso amministrativo non autorizzato | OIDC con sessioni brevi in cookie `HttpOnly` e header anti-CSRF, token di accesso personali con scadenza e revoca, RBAC + policy, audit | `crates/control-plane/tests/identity.rs::oidc_login_opens_a_scoped_session`<br>`crates/control-plane/tests/identity.rs::logins_are_single_use_and_bound_to_the_browser`<br>`crates/control-plane/tests/identity.rs::sessions_and_tokens_end_at_their_expiry`<br>`crates/control-plane/tests/admin_api.rs::tenants_and_tokens_are_isolated`<br>`crates/control-plane/tests/access_policies.rs::access_policies_validate_evaluate_and_reach_the_snapshot`<br>`console/src/test/console-flows.test.tsx::shows an auditor only the pages of the role` |
| Prompt injection verso strumenti | Fuori perimetro: il gateway non riconosce le istruzioni ostili. I [guardrail](spec/guardrails.md) limitano il danno: una regola vieta gli strumenti che il modello può chiamare, e la risposta che ne chiama uno non arriva al client | `crates/gateway/src/tests/guardrails.rs::a_forbidden_tool_is_never_called` |
| Un dato vietato esce lo stesso: verso un provider, con un fallback, o in mezzo a uno stream | Le regole si valutano prima del piano, sul corpo come è arrivato, e un blocco non fa fallback. Di uno stream nessun evento parte prima del controllo. Con una regola sulle risposte, un corpo o un evento che non è JSON non passa. Chi vuole aggirarle ci riesce ([limiti](spec/guardrails.md#limiti-da-conoscere)): sono una rete per gli errori, non un muro | `crates/gateway/src/tests/guardrails.rs::a_blocked_request_reaches_no_provider`<br>`crates/gateway/src/tests/guardrails.rs::a_request_kept_on_premises_never_leaves`<br>`crates/gateway/src/tests/guardrails.rs::a_stream_stops_at_the_event_that_completes_the_match`<br>`crates/gateway/src/tests/guardrails.rs::an_unreadable_answer_is_an_error` |
| Le espressioni di un'organizzazione consumano CPU o memoria dei nodi, a danno delle altre | Motore a tempo lineare, al massimo 1 MiB per espressione e 64 diverse per organizzazione. I testi oltre 64 KiB si leggono su thread a parte, al massimo uno ogni due core | `crates/control-plane/tests/guardrails.rs::a_rule_a_node_cannot_run_is_refused`<br>`crates/gateway/src/tests/guardrails.rs::a_large_body_is_read_too`<br>`crates/gateway/src/tests/guardrails.rs::a_large_response_is_read_too` |
| Fuga di informazioni interne negli header (organizzazione del provider, nome della chiave, limiti) | Header di risposta in lista bianca nell'adattatore ([spec/bifrost.md](spec/bifrost.md#regole-per-ladattatore-bifrost)) | `crates/gateway/src/tests.rs::messages_stream_is_relayed_byte_for_byte`<br>`crates/adapter-common/src/lib.rs::statuses_map_to_categories` |
| Contenuti o credenziali nelle tracce del sidecar | Collector HTTPS esplicito, nessuna credenziale o intestazione di richiesta, contenuti e payload grezzi spenti anche sul plugin, nessun registro. Ripetere la [prova sul binario](observability.md#tracce-nellinstallazione) quando cambia Bifrost. | `crates/lgw-cli/src/install.rs::install_renders_trace_metadata_only_in_both_slots_and_preserves_the_base`<br>`crates/lgw-cli/src/plan.rs::traces_need_one_credential_free_https_endpoint_even_in_saved_state`<br>`crates/lgw-cli/tests/cli.rs::invalid_trace_endpoints_never_reach_files_or_diagnostics` |
| Identificativi di traccia verso i provider remoti | Il contesto W3C (`traceparent`) va solo verso il sidecar Bifrost e solo con l'export delle tracce acceso. Ogni tentativo è la radice di una traccia nuova: l'identificativo è casuale e non lega richieste diverse. Le rotte passthrough di Bifrost lo passano al fornitore, la rotta unificata no, e `probe_bifrost_direct_keys.py` controlla che resti così. Quando il nodo continuerà la traccia del client, l'identificativo del client arriverebbe al fornitore: va rivisto allora ([observability.md](observability.md)) | `crates/adapter-bifrost/src/lib.rs::requests_carry_the_trace_context_only_while_traces_are_exported` |
| Uso del gateway per raggiungere servizi interni (SSRF) | Regole di uscita: controllo dopo il DNS, niente redirect, metadati cloud vietati, reti private solo da lista di installazione. Ogni indirizzo che non è unicast globale, anche scritto in forma IPv6 (mappata, NAT64, 6to4), conta come interno. Il controllo avviene al salvataggio del provider, a ogni compilazione dello snapshot e, contro il DNS rebinding, a ogni connessione del nodo verso un provider ospitato in casa: un resolver tiene solo gli indirizzi ammessi e il client si collega a quelli, senza il proxy delle variabili d'ambiente ([ADR-0038](adr/0038-controlli-di-rete-a-ogni-connessione.md)). Il client OIDC del piano di controllo fa lo stesso a ogni connessione, con le regole dell'organizzazione dell'IdP, e legge al più 1 MiB per risposta, contato mentre arriva. La prova di connessione eseguita da un nodo ([ADR-0035](adr/0035-prova-di-connessione-eseguita-da-un-nodo.md)) ricontrolla le regole con il DNS del nodo e fissa gli indirizzi risolti; la lettura del catalogo di un server MCP ([ADR-0064](adr/0064-gateway-mcp.md)) fa lo stesso, senza seguire redirect e con parole sue negli errori | `crates/egress/src/lib.rs::public_ok_internal_needs_entry_metadata_never`<br>`crates/egress/src/lib.rs::an_ip_in_the_url_is_checked_before_the_request`<br>`crates/egress/src/lib.rs::the_resolver_keeps_only_the_allowed_addresses`<br>`crates/egress/src/lib.rs::a_client_with_the_resolver_connects_only_where_the_rules_allow`<br>`crates/adapter-openai-compatible/src/lib.rs::the_egress_rules_apply_to_names_and_to_addresses`<br>`crates/adapter-openai-compatible/src/lib.rs::a_redirect_is_never_followed`<br>`crates/gateway/src/tests.rs::the_egress_rules_move_the_request_to_the_next_target`<br>`crates/control-plane/src/oidc.rs::the_identity_provider_is_reached_only_where_the_rules_allow`<br>`crates/control-plane/src/oidc.rs::a_response_over_one_mebibyte_is_refused_while_it_arrives`<br>`crates/control-plane/tests/provider_tests.rs::the_test_before_saving_runs_on_a_node_with_the_checks_of_a_save`<br>`crates/provider-probe/src/probe.rs::egress_rules_stop_the_test_before_any_request`<br>`crates/provider-probe/src/probe.rs::failures_have_a_code_and_our_own_words`<br>`crates/mcp-client/tests/read.rs::failures_have_a_code_and_never_the_words_of_the_server` |
| Con un proxy aziendale il nome lo risolve il proxy, e una destinazione vietata si raggiunge da lì ([ADR-0067](adr/0067-proxy-aziendale-in-uscita.md)) | Dal proxy si passa solo in `https`, quindi il server deve dimostrare il proprio nome. Prima del `CONNECT` valgono le regole di uscita sugli indirizzi che il DNS locale conosce; un solo indirizzo interno basta a rifiutare. I nomi chiaramente interni che il DNS locale non conosce si rifiutano. Il proxy non viene mai dalle variabili d'ambiente, e con il proxy spento la richiesta fallisce invece di uscire diretta. **Resta scoperto:** dagli errori un admin può capire se un indirizzo interno risponde al proxy; un servizio interno con un nome dell'azienda e un certificato valido si raggiunge se il DNS locale non conosce quel nome o non risponde. Per questo il proxy deve rifiutare le destinazioni interne, come chiede la [guida](install/proxy-in-uscita.md). Un proxy che ispeziona il TLS legge prompt, risposte e credenziali | `crates/egress/src/outbound.rs::with_a_proxy_each_destination_has_one_way`<br>`crates/egress/src/outbound.rs::only_https_goes_through_the_proxy`<br>`crates/egress/src/outbound.rs::internal_names_the_local_dns_does_not_know_are_refused`<br>`crates/egress/src/outbound.rs::the_proxy_gets_the_name_and_its_failures_are_told_apart`<br>`crates/lgw-cli/src/render.rs::every_provider_of_bifrost_can_go_through_a_proxy`<br>`crates/lgw-cli/src/render.rs::the_proxy_reaches_every_service_that_leaves_the_network`<br>`crates/lgw-cli/src/outbound.rs::what_is_saved_is_read_again_and_the_state_has_no_credentials` |
| Un dato vietato esce verso un server MCP, o arriva al modello da un suo risultato | Le regole leggono quello che parte prima della chiamata, e risultato, errore e avanzamento prima del client. Un controllo che non riesce ferma la chiamata. Il contenuto binario non si legge, e si dichiara. Restano i [limiti](spec/guardrails.md#limiti-da-conoscere) dei guardrail | `crates/gateway/src/tests/mcp.rs::a_rule_on_requests_stops_the_call_before_the_server`<br>`crates/gateway/src/tests/mcp.rs::a_rule_on_responses_stops_everything_the_server_gives`<br>`crates/gateway/src/tests/mcp.rs::a_rule_on_responses_reads_the_progress_too`<br>`crates/guardrails/tests/vectors.rs::every_mcp_request_vector_gives_the_reference_answer`<br>`crates/guardrails/tests/vectors.rs::every_mcp_result_vector_gives_the_reference_answer` |
| Una chiave fa troppe chiamate MCP, o le fa senza lasciare traccia | Limite `mcp_calls` a cascata, contato prima della chiamata come le richieste. Un evento per ogni chiamata, anche rifiutata o abbandonata, senza argomenti né risultati | `crates/gateway/src/limits.rs::calls_to_mcp_servers_have_a_limit_of_their_own`<br>`crates/gateway/src/tests/mcp.rs::every_call_leaves_one_event_without_its_content`<br>`crates/gateway/src/tests/mcp.rs::a_client_that_leaves_cancels_the_call` |
| Un client usa uno strumento MCP non approvato o vietato, o scopre che esiste | Elenchi e chiamate escono solo dal catalogo approvato, tolto quello che le policy o una regola sugli strumenti vietano. Vietato e inventato ricevono la stessa risposta, e il server non riceve niente. Un indirizzo si confronta decodificato | `crates/gateway/src/tests/mcp.rs::what_a_policy_forbids_is_neither_listed_nor_called`<br>`crates/gateway/src/tests/mcp.rs::a_tool_a_rule_forbids_is_as_if_it_were_not_there`<br>`crates/gateway/src/tests/mcp.rs::who_may_call_the_address`<br>`crates/mcp/tests/vectors.rs::exchanges`<br>`crates/mcp/tests/vectors.rs::addresses` |
| La credenziale di un server MCP arriva al client, o la chiave del client al server | Il nodo ricostruisce la richiesta: partono solo gli argomenti, i campi del protocollo e la credenziale registrata. Senza la credenziale il server non si chiama. Nei log mai argomenti, risultati o nomi fuori dal catalogo | `crates/gateway/src/tests/mcp.rs::a_call_carries_the_credential_of_the_server_and_nothing_of_the_client`<br>`crates/gateway/src/tests/mcp.rs::a_call_the_gateway_stops_is_readable_by_the_model`<br>`crates/mcp/tests/vectors.rs::what_the_server_receives` |
| Due chiavi vedono lo stato l'una dell'altra nella sessione di un server MCP | Una sessione per server e per chiave, chiusa quando cambiano indirizzo o credenziale | `crates/mcp-client/tests/call.rs::an_older_server_has_one_session_for_each_key`<br>`crates/mcp-client/tests/call.rs::a_changed_server_loses_its_sessions`<br>`crates/gateway/src/tests/mcp.rs::a_new_snapshot_closes_the_sessions_of_a_changed_server` |
| Un server MCP lento, guasto o ostile esaurisce il nodo o fa ripetere un'azione | Durata massima per chiamata, risposta fino a 5 MiB, al massimo 1000 sessioni; nessun redirect; una chiamata che può essere stata eseguita non si ripete. Se il client chiude, si annulla | `crates/mcp-client/tests/call.rs::a_call_that_may_have_been_executed_is_never_repeated`<br>`crates/mcp-client/tests/call.rs::an_older_server_knows_when_nobody_waits_any_more`<br>`crates/mcp-client/tests/call.rs::the_least_used_session_leaves_its_place`<br>`crates/gateway/src/tests/mcp.rs::a_client_that_leaves_cancels_the_call` |
| Credenziale vendor inviata a un host scelto da chi la modifica | Cambio di destinazione solo con una nuova credenziale nella stessa richiesta (`credential_destination_changed`). Anche il ritorno a una versione con un'altra destinazione stacca la credenziale e lascia spenti provider o server MCP | `crates/control-plane/tests/admin_api.rs::configuration_reaches_a_signed_snapshot`<br>`crates/control-plane/tests/config_versions.rs::a_credential_never_goes_to_another_destination` |
| Il ritorno a una versione precedente riapre un accesso chiuso apposta: un login spento, una chiave revocata, uno strumento MCP non più approvato | Chiavi, membri, identity provider, domini, progetti e approvazioni non fanno parte del ritorno: restano quelli di oggi, e il piano elenca che cosa resta diverso. Una risorsa eliminata rinasce spenta se aveva una credenziale, e un server MCP senza progetti né approvazioni ([ADR-0066](adr/0066-versioni-confronto-e-rollback.md)) | `crates/control-plane/tests/config_versions.rs::closed_accesses_stay_closed_and_the_plan_lists_them`<br>`crates/control-plane/tests/config_versions.rs::a_deleted_resource_comes_back_with_its_id_and_without_accesses` |
| Un ritorno toglie una protezione aggiunta dopo (una policy, un guardrail, un limite) senza che nessuno se ne accorga | È voluto che possa farlo, non che lo nasconda: nel piano le protezioni sono a parte, e la console chiede di confermare di averle viste. Solo un admin di organizzazione può farlo, sulla versione corrente (`If-Match`), e resta un evento `config.rolled_back` | `crates/control-plane/tests/config_versions.rs::what_came_later_is_turned_off_or_deleted`<br>`crates/control-plane/tests/config_versions.rs::a_rollback_needs_the_current_version_and_an_administrator`<br>`console/src/test/versions.test.tsx::shows the plan and goes back only after the protections were read` |
| Chi lascia l'azienda conserva l'accesso | Disattivazione che chiude sessioni e token e blocca ogni nuovo ingresso; chiavi create da chi è uscito segnalate; sessioni aperte visibili e chiudibili | `crates/control-plane/tests/identity.rs::a_deactivated_member_is_out_by_every_way_in`<br>`crates/control-plane/tests/identity.rs::the_roles_of_a_deactivated_member_count_nowhere`<br>`crates/control-plane/tests/identity.rs::sessions_are_listed_and_closed_by_their_owner_and_by_an_administrator` |
| Una directory aziendale, o chi ne ha rubato il token, esce dalla sua organizzazione o prende l'installazione | Il token dice l'organizzazione e vale solo per SCIM; si accettano solo email dei domini dell'organizzazione; nome ed email di un account non cambiano se la persona ha altre organizzazioni o è admin di installazione; SCIM non apre sessioni e non collega identità | `crates/control-plane/tests/scim.rs::a_directory_stays_in_its_organization` |
| La directory avvisa di un'uscita e il gateway non la capisce: la persona resta dentro | `active` accetta il booleano e il testo che manda Entra, ogni altro valore è un errore; un filtro non capito è un errore, mai l'elenco intero; un'uscita passa sempre, anche per l'ultimo admin | `crates/control-plane/tests/scim.rs::entra_brings_people_in_and_takes_them_out`<br>`crates/control-plane/tests/scim.rs::okta_updates_whole_resources_and_groups_change_roles`<br>`crates/control-plane/tests/scim.rs::the_last_administrator_leaves_only_by_leaving` |
| Identity provider ostile configurato da un admin di organizzazione | Identità per (`issuer`, `sub`), domini verificati e limitati all'organizzazione | `crates/control-plane/tests/identity.rs::identities_are_never_merged_by_email_and_groups_map_to_roles`<br>`crates/control-plane/tests/identity.rs::an_organization_admin_provider_cannot_take_over_the_installation_admin`<br>`crates/control-plane/tests/identity.rs::setup_checks_the_identity_provider_domains` |
| Un segreto dell'installazione finisce in un'uscita, in un log o in un file leggibile (chi installa è spesso un agente) | `lgw` genera i segreti e li scrive solo in `secrets/`, con permessi `700` e file `600`; i container li ricevono da file d'ambiente o montati, mai dalla riga di comando; `compose.yaml` e Caddyfile non ne contengono. Nessuna uscita di `lgw` ne mostra uno: `lgw api` sposta in un file nuovo ogni campo `secret` o `token` delle risposte. Il token di setup si cancella dopo il primo avvio ([ADR-0044](adr/0044-comando-lgw.md)) | `crates/lgw-cli/src/api.rs::a_created_secret_goes_to_a_private_file_and_never_to_the_output`<br>`crates/lgw-cli/src/render.rs::the_compose_puts_the_slots_in_profiles_and_secrets_in_files`<br>`crates/lgw-cli/src/dir.rs::a_secret_is_made_once_and_then_kept`<br>`deploy/images/install_check.py` cerca ogni segreto fuori da `secrets/` e nelle uscite, dopo un'installazione vera |
| Un processo locale occupa la porta interna del piano di controllo, mentre è fermo, per farsi mandare i token da `lgw` | Prima di avviare un servizio fermo `lgw install` controlla che le sue porte siano libere; prima di mandare un token, `install`, `lgw api`, `lgw diagnose` e `lgw verify` controllano che chi ascolta sulla porta sia l'utente dei container dell'installazione; `lgw diagnose` e `lgw verify`, che fanno molte chiamate, lo ricontrollano prima di ognuna | `crates/lgw-cli/src/host.rs::a_token_goes_only_to_a_port_of_the_installation_user`<br>`crates/lgw-cli/src/api.rs::the_token_never_goes_to_a_port_of_another_user`<br>`deploy/images/install_check.py` occupa la porta dopo `uninstall` |
| La diagnosi di `lgw diagnose`, fatta per essere mostrata o incollata in una segnalazione, porta con sé un segreto o un dato di una persona | Il documento compone solo campi scelti dell'Admin API, che già non restituisce segreti: niente token, chiavi, prompt o risposte, nessun `user_id` delle ricevute, dell'URL di un provider solo schema, host, porta e percorso, e un valore che non è un URL non esce; niente log. Il modello di una ricevuta, scritto dal client, esce solo con la regola dei nomi dei modelli logici, perché il documento lo legge un agente; nel testo per il terminale i caratteri di controllo diventano `\u{…}` ([ADR-0057](adr/0057-diagnosi-e-verifica-con-lgw.md)) | `crates/lgw-cli/src/diagnose.rs::the_admin_api_part_has_nodes_providers_usage_and_errors_without_secrets`<br>`crates/lgw-cli/src/diagnose.rs::a_base_url_keeps_only_scheme_host_port_and_path`<br>`crates/lgw-cli/src/report.rs::printable_text_has_no_control_characters_or_bidi_overrides`<br>`deploy/images/guide_check.py` esegue `lgw diagnose` e cerca i segreti della guida in ogni uscita |
| Un nome con caratteri di controllo o di direzione del testo inganna chi lo legge nella console, in una ricevuta o nell'uscita di `lgw`: sposta il cursore del terminale, cancella righe, mostra al contrario il testo che segue | L'Admin API rifiuta nei nomi e nei nomi visualizzati i caratteri di controllo (U+0000–U+001F, U+007F–U+009F) e i controlli bidirezionali (U+200E, U+200F, U+202A–U+202E, U+2066–U+2069) con `400 validation_failed`; la specifica OpenAPI lo dice con un `pattern`. Il nome che arriva da un identity provider al primo login perde quei caratteri invece di bloccare l'accesso. Le descrizioni restano testo libero e `lgw` mostra comunque i caratteri di controllo come `\u{…}`, anche per i nomi scritti prima ([Admin API](spec/admin-api.md#regole-di-validazione-importanti)) | `crates/control-plane/src/http.rs::names_refuse_control_characters_and_bidirectional_controls`<br>`crates/control-plane/tests/admin_api.rs::names_refuse_control_characters` |
| `lgw verify` crea una chiave d'inferenza per ogni progetto che serve: resta valida dopo la verifica, finisce su disco o nell'uscita, va a un processo estraneo, o fa partire richieste a pagamento | La chiave vale solo per la verifica: si chiama `lgw verify <data e ora>`, scade dopo il `--timeout` più 5 minuti, e `lgw` la revoca alla fine, anche dopo un errore o un panico; se una chiave non si crea, revoca quelle già create. Un `retry-after` del nodo si aspetta solo se finisce prima del `--timeout`. Il segreto resta in memoria, mai su disco o nell'uscita, che si salva in `verify/` con mode 600. Va solo al nodo dello slot attivo su `127.0.0.1`, e prima di ogni richiesta `lgw` controlla che sulla porta ascolti l'utente dei container. Senza `--allow-remote` la richiesta vera parte solo verso un modello con una destinazione in casa, e porta il vincolo `local`, così nemmeno un ripiego esce. La risposta del modello non si legge ([ADR-0057](adr/0057-diagnosi-e-verifica-con-lgw.md)) | `crates/lgw-cli/src/verify/tests.rs::every_model_gets_a_preview_and_a_request_on_premises_with_keys_revoked_at_the_end`<br>`crates/lgw-cli/src/verify/tests.rs::a_key_that_cannot_be_created_revokes_those_created_before`<br>`crates/lgw-cli/src/verify/tests.rs::keys_dropped_without_revoke_are_revoked`<br>`crates/lgw-cli/src/verify/tests.rs::outcomes_are_saved_private_and_the_last_twenty_kept`<br>`deploy/images/guide_check.py` esegue `lgw verify` prima e dopo `upgrade` e cerca i segreti della guida in ogni uscita |
| Un processo dell'host riconfigura Caddy, o un certificato rinnovato male lo lascia senza TLS | L'API di amministrazione di Caddy è un socket nel suo container, raggiungibile solo con `docker exec`, senza porte. `lgw reload` e `lgw reconfigure` controllano i file prima di copiarli in `secrets/tls/` (chiave `600`), e se Caddy rifiuta la configurazione nuova rimettono i file di prima: resta in uso il certificato che c'era. `reconfigure` rimette anche il piano di controllo all'URL di prima, e senza `--confirm` mostra solo il piano ([ADR-0048](adr/0048-ricaricare-caddy-e-cambiare-l-url-pubblico.md)) | `crates/lgw-cli/src/render.rs::caddy_serves_the_public_url_in_each_tls_mode`<br>`crates/lgw-cli/src/caddy.rs::files_that_do_not_pass_the_check_never_reach_the_copies`<br>`crates/lgw-cli/src/caddy.rs::the_copies_follow_the_files_of_the_person_even_renamed_into_place`<br>`crates/lgw-cli/src/reconfigure.rs::the_new_ports_are_free_or_already_of_caddy`<br>`deploy/images/install_check.py` rinnova per rinomina, prova una chiave che non combacia, anche con `reconfigure` |
| Un backup del database, con tutti i dati dell'installazione, è leggibile da altri utenti dell'host; un ripristino sbagliato cancella i dati | `lgw backup` scrive il dump con permessi `600` in `backups/` (`700`), e non sovrascrive un file. Le credenziali dei provider vi restano cifrate con la chiave master, che non è nel dump. `restore` è un punto di sosta H5: senza `--confirm` spiega soltanto; con la conferma fa prima una copia di sicurezza, e sostituisce il database in una sola transazione ([lgw.md](spec/lgw.md)) | `crates/lgw-cli/tests/cli.rs::restore_checks_the_file_and_without_confirm_only_explains`<br>`crates/lgw-cli/tests/cli.rs::backup_never_overwrites_a_file`<br>`deploy/images/install_check.py` controlla permessi, copia di sicurezza e dati dopo due ripristini veri |
| Il `lgw` scaricato da `upgrade` per passargli il comando è alterato o incompleto | `lgw` scarica dal rilascio, in HTTPS, il binario e `SHA256SUMS`, e lo esegue solo se il checksum corrisponde; altrimenti lo cancella ed esce con `release.checksum_mismatch`. Il checksum viene dallo stesso rilascio: protegge da un file rovinato o sostituito, non da un repository compromesso. Il repository è pubblico e non servono token ([ADR-0050](adr/0050-repository-pubblico-da-subito.md)); una copia privata ne usa due, di sola lettura, ognuno nel suo file `600` e diretto solo al suo servizio: quello dei rilasci (`secrets/releases-token`) all'API dei rilasci, e un rinvio verso un altro host, come lo spazio dei file, non lo porta; quello del registro (`secrets/registry-token`) solo al login di docker, nella configurazione privata `secrets/docker` ([ADR-0045](adr/0045-rilasci-release-please-e-immagini.md), [ADR-0046](adr/0046-due-token-di-sola-lettura.md)) | `crates/lgw-cli/src/release.rs::the_checksum_comes_from_the_line_of_the_file`<br>`crates/lgw-cli/tests/cli.rs::upgrade_keeps_each_read_token_in_its_own_file`<br>`deploy/images/upgrade_check.py` offre un rilascio con il binario alterato, e controlla che nessun token arrivi al servizio dell'altro |
| Abuso del token di setup | Monouso, valido solo prima del primo admin, invalidato dopo l'uso. Con `GATEWAY_SETUP_TOKEN_FILE` non passa dal log, che un agente può aprire per una diagnosi: va in un file con permessi `600`, sostituito intero ([ADR-0044](adr/0044-comando-lgw.md)) | `crates/control-plane/tests/identity.rs::the_setup_token_works_once_and_only_for_who_has_it`<br>`crates/config/src/secret_file.rs::the_token_file_is_private_and_replaced_whole` |
| Tentativi ripetuti su login e setup | Limiti per indirizzo su `POST /auth/login` (10 al minuto), `GET /auth/callback` (30) e `POST /setup` (10), con `429` e `Retry-After`, contati prima di controllare il token; un client IPv6 conta per la sua /64; dietro un reverse proxy l'indirizzo del client si legge solo dai proxy fidati (`trusted_proxies`), e solo dall'intestazione scelta dall'installazione ([ADR-0040](adr/0040-ip-del-client-e-limiti-sul-login.md), [ADR-0041](adr/0041-intestazione-dell-indirizzo-del-client.md)). Il Caddy dell'installazione mette in fondo a entrambe le intestazioni l'indirizzo di chi si collega, e di chi fidarsi lo decide il piano di controllo ([ADR-0047](adr/0047-caddy-passa-la-catena-degli-indirizzi.md)) | `crates/control-plane/tests/access_limits.rs::proxies_decide_the_client_address_for_limits_and_audit`<br>`crates/control-plane/src/access.rs::the_limit_refills_over_the_minute`<br>`crates/control-plane/src/access.rs::an_ipv6_client_counts_by_its_64`<br>`crates/control-plane/src/access.rs::the_header_counts_only_from_a_trusted_proxy`<br>`crates/control-plane/src/access.rs::only_the_chosen_header_is_read`<br>`crates/control-plane/src/access.rs::behind_caddy_the_caller_is_the_last_entry`<br>`crates/lgw-cli/src/render.rs::caddy_passes_the_caller_at_the_end_of_both_chains`<br>`deploy/images/install_check.py` prova le due intestazioni attraverso Caddy, da un indirizzo non fidato e poi fidato |
| Modello esterno fatto passare per locale per aggirare una policy | `on_premises` sul provider, sempre falso per i fornitori (anche un vincolo del database lo rifiuta), e `remote_execution` sul deployment, che può solo togliere la qualifica. Il nodo e il simulatore calcolano `resource.local` con la stessa regola ([ADR-0039](adr/0039-modelli-ospitati-in-casa.md)) | `crates/control-plane/tests/access_policies.rs::local_follows_the_provider_in_house_and_the_deployment_that_runs_there`<br>`crates/control-plane/tests/access_policies.rs::the_migration_keeps_the_family_rule_for_existing_providers`<br>`crates/config/src/snapshot.rs::local_needs_a_provider_in_house_and_a_model_that_runs_there`<br>`crates/policy/src/lib.rs::only_local_models_for_a_project` |
| Snapshot falso o manomesso consegnato a un nodo | Firma Ed25519 verificata con la chiave pubblica del parametro di avvio, anche sulla copia su disco a ogni avvio; versione mai all'indietro; token per nodo revocabile ([ADR-0020](adr/0020-firma-snapshot-e-credenziale-dei-nodi.md)). La firma non impedisce a chi sta in mezzo di trattenere gli aggiornamenti, né di fingere contatti con un `304` e aggirare `node_max_disconnected_seconds`: tra nodo e piano di controllo serve HTTPS. Il nodo con un URL `http://` rifiuta di partire, salvo il loopback ([ADR-0038](adr/0038-controlli-di-rete-a-ogni-connessione.md)) | `crates/config/src/signing.rs::signatures_round_trip_and_bind_the_body`<br>`crates/gateway/src/sync.rs::a_node_applies_only_a_signed_snapshot_newer_than_its_own`<br>`crates/gateway/src/sync.rs::the_disk_copy_is_read_only_with_the_signature_of_the_installation`<br>`crates/gateway/src/sync.rs::the_control_plane_is_reached_over_https_or_on_loopback`<br>`crates/control-plane/tests/admin_api.rs::nodes_pull_and_propagation_counts_them` |
| Dipendenza con una vulnerabilità nota, non più mantenuta o con una licenza che non possiamo usare | `cargo deny check` e `npm audit` a ogni modifica e ogni lunedì; ogni eccezione è scritta con il suo motivo in `deny.toml`, e una che non serve più ferma il controllo ([Dipendenze e segreti](#dipendenze-e-segreti)) | Il job «Dipendenze e segreti» di `.github/workflows/security.yml` |
| Un segreto finisce nel repository | gitleaks su ogni commit della storia, con le regole per le chiavi dei fornitori e una per chiavi e token del gateway; `deploy/dev/compose.override.yaml` e i file `*.local` sono ignorati da git | Lo stesso job |
| Un'azione della CI cambia codice sotto lo stesso tag | Ogni azione fissata al suo commit; `cargo-deny` e gitleaks scaricati e confrontati con il loro hash; permessi in sola lettura, salvo il workflow del rilascio | `spec/tools/check_security.py` rifiuta un'azione fissata a un tag |
| Un rilascio pubblica immagini o un `lgw` diversi da quelli costruiti e provati, o il permesso di pubblicare finisce in mano al codice di una pull request | Solo `release.yml` ha permessi di scrittura, un job alla volta: release-please scrive tag e pull request di rilascio, il job del rilascio le immagini e gli allegati. Parte solo dai push su `main`, mai da una pull request. Le immagini si pubblicano dopo la prova di fumo; `lgw` si compila con i digest che il registro riporta, e prima dell'upload si controlla che sia statico e che dica la versione e le immagini giuste. Un'installazione chiede le immagini per digest, quindi un tag spostato dopo il rilascio non cambia cosa installa ([ADR-0045](adr/0045-rilasci-release-please-e-immagini.md)) | `spec/tools/check_security.py` rifiuta permessi di scrittura fuori da `release.yml`, e `release.yml` avviato da una pull request; `deploy/images/publish.py` ferma il rilascio se `lgw` non è statico o non dice versione e immagini del rilascio, e `images.yml` lo prova su ogni pull request che tocca immagini o `lgw` |
| Un'immagine di base o di terzi cambia sotto lo stesso tag | Immagini fissate al loro digest nel Dockerfile e in `deploy/images/third-party.json`; le nostre girano come utente non root | `spec/tools/check_security.py` rifiuta un'immagine senza digest; `deploy/images/smoke.py` rifiuta un'immagine che gira come root |
| Un'applicazione sotto `lgw confine` raggiunge un provider o un altro servizio senza che la prova lo veda | Rete Docker interna; la sentinella è il DNS e dà a ogni nome un indirizzo suo, riceve ogni connessione TCP e ogni pacchetto UDP verso quegli indirizzi, inoltra solo il gateway e le destinazioni di `--allow`; ogni altro tentativo, con il nome del server TLS, è nel rapporto ed esce con `7` ([ADR-0055](adr/0055-prova-di-confinamento.md)) | `crates/lgw-cli/tests/confine.rs::attempts_elsewhere_fail_with_7_and_are_named`<br>`crates/lgw-cli/src/confine/dns.rs::every_name_gets_an_address_of_its_own`<br>`crates/lgw-cli/src/confine/wire.rs::only_an_opening_segment_is_an_attempt`<br>`crates/lgw-cli/src/confine/wire.rs::the_server_name_comes_from_the_client_hello`<br>`crates/lgw-cli/src/confine/dns.rs::a_name_the_report_cannot_carry_gets_no_address`<br>`crates/lgw-cli/src/confine/relay.rs::the_events_of_the_sentinel_become_the_report` |
| Il container sotto `lgw confine` raggiunge un servizio dell'host attraverso il bridge della rete della prova | Rete con `gateway_mode_ipv4=isolated`, senza indirizzo dell'host sul bridge; dopo averla creata `lgw` controlla che Docker non le abbia dato un gateway e che l'host non abbia una rotta verso la sottorete, e se una delle due risposte manca o dice altro toglie la rete e si ferma (`confine.network_unavailable`) | `crates/lgw-cli/tests/confine.rs::attempts_elsewhere_fail_with_7_and_are_named`<br>`crates/lgw-cli/src/confine.rs::a_network_with_a_gateway_is_not_isolated`<br>`crates/lgw-cli/src/confine.rs::a_route_of_the_host_to_the_subnet_means_the_bridge_has_its_address` |
| Un processo usa il relay di `lgw confine` per aprire connessioni dall'host | Socket in una cartella temporanea della persona (`700`); token casuale per prova, confrontato in tempo costante; il relay apre solo il gateway e le destinazioni di `--allow`, scelte per nome e porta, mai un indirizzo arrivato dal socket | `crates/lgw-cli/src/confine/relay.rs::a_wrong_token_or_an_unknown_target_opens_nothing`<br>`crates/lgw-cli/src/confine/relay.rs::the_relay_opens_the_gateway_and_the_allowed_destinations` |
| La chiave della prova finisce nella riga di comando di `docker`, in un'uscita o in un file rimasto | File d'ambiente `600` in una cartella `700`, tolto appena Docker l'ha letto; il rapporto non riporta la chiave né i valori di `--env`; alla fine `lgw` toglie container, rete e cartella | `crates/lgw-cli/tests/confine.rs::a_run_that_stays_on_the_gateway_passes_with_the_commands_exit_code` |
| Il token dell'Admin API di `lgw confine` finisce in un'uscita o al container | Token letto da un file `600` (`secret.file_exposed` altrimenti) fuori dalla cartella montata in `/work`, link risolti; mandato solo all'Admin API, mai nel file d'ambiente del container né nel rapporto; un `--key-id` non valido non si ripete nel messaggio | `crates/lgw-cli/tests/confine.rs::receipt_options_and_a_refused_token_stop_before_docker`<br>`crates/lgw-cli/tests/confine.rs::a_run_that_stays_on_the_gateway_passes_with_the_commands_exit_code`<br>`crates/lgw-cli/src/confine.rs::receipt_options_need_a_token_and_the_token_a_key_id`<br>`crates/lgw-cli/src/confine.rs::a_token_in_the_folder_the_container_sees_is_refused`<br>`crates/lgw-cli/src/confine/receipts.rs::a_refused_token_ends_the_wait_and_a_dead_api_is_unavailable` |
| Con `--require-local` la prova passa senza aver provato che le richieste siano rimaste in locale | Una ricevuta senza `local` vero conta come non locale; nessuna ricevuta è `confine.no_receipts` (uscita `7`); l'elenco deve restare uguale per 65 secondi, più dell'attesa massima del nodo fra due consegne, senza letture fallite in mezzo | `crates/lgw-cli/src/confine/receipts.rs::the_summary_counts_requests_not_local_and_warnings`<br>`crates/lgw-cli/src/confine/receipts.rs::a_list_must_stay_the_same_for_the_whole_stable_time`<br>`crates/lgw-cli/src/confine/receipts.rs::a_failed_reading_starts_the_stable_time_over`<br>`crates/lgw-cli/src/confine.rs::the_text_says_why_the_proof_did_not_pass` |
| Chi lancia una prova di capacità fa arrivare a un provider un testo suo, con la credenziale dell'organizzazione | Il lavoro porta solo nomi delle prove e colori: le richieste le costruisce il nodo dalla suite compilata dentro di sé. Un lavoro fuori contratto (un'altra suite, prove ripetute, colori che non vanno con le prove, un id che non è quello del contratto) si scarta ([prove di capacità](#prove-di-capacità)) | `crates/gateway/src/capability_tests.rs::only_jobs_of_the_contract_run`<br>`crates/capability-tests/tests/cases.rs::every_request_of_the_suite_is_a_canonical_request`<br>`crates/capability-tests/tests/cases.rs::test_ids_and_key_ids`<br>`crates/gateway/src/tests.rs::a_capable_deployment_passes_every_probe` |
| Una prova di capacità usa un deployment di un'altra organizzazione, un indirizzo o una credenziale scelti da chi la lancia | Il nodo usa solo il deployment del suo snapshot firmato, che deve essere dell'organizzazione della prova (`deployment_missing`), con la credenziale e le regole di uscita di quello snapshot | `crates/gateway/src/tests.rs::conditions_of_the_node_stop_a_test_before_any_call` |
| Una prova di capacità spende più dell'importo confermato o dei budget | Prima di ogni richiesta, anche del secondo invio senza temperatura, il nodo somma la spesa della prova e il caso peggiore della richiesta: oltre l'importo quella prova e le seguenti finiscono con `cost_cap`, e senza un prezzo nella valuta dell'importo si ferma comunque. Una richiesta che il provider può aver addebitato senza dire quanto (scadenza, timeout, stream interrotto, risposta senza uso o illeggibile) conta il suo caso peggiore; conta zero solo una richiesta mai arrivata al provider o respinta con uno stato d'errore che non sia 408 o 504. Controlla anche i budget dell'organizzazione e del progetto predefinito, in cui la spesa delle prove entra come quella del traffico | `crates/capability-tests/tests/cases.rs::the_cap_matches_the_reference`<br>`crates/capability-tests/tests/cases.rs::without_a_price_the_cap_fails_closed`<br>`crates/capability-tests/tests/cases.rs::the_ceiling_of_a_request_is_what_the_cap_counts`<br>`crates/gateway/src/capability_tests.rs::a_call_charged_without_saying_how_much_counts_its_worst_case`<br>`crates/gateway/src/capability_tests.rs::only_a_call_that_never_reached_the_provider_or_got_an_error_answer_is_free`<br>`crates/gateway/src/tests.rs::a_call_charged_without_a_usage_counts_its_worst_case_for_the_cap`<br>`crates/gateway/src/tests.rs::the_spend_of_a_test_counts_in_the_budgets_and_the_cap`<br>`crates/gateway/src/tests.rs::a_call_cut_by_a_timeout_counts_its_worst_case_for_the_cap`<br>`crates/gateway/src/tests.rs::a_probe_contradicts_a_declared_capability` |
| Il provider di un'organizzazione risponde a una prova di capacità con uno stream senza fine o enorme, per riempire la memoria di un nodo condiviso con altre organizzazioni | Il nodo tiene gli eventi di uno stream di una prova per valutarli, quindi li limita: al più 1 MiB, contando i byte di ogni evento serializzato (testo, nomi di strumenti, qualunque campo), e 20.000 eventi, poi lo considera interrotto (`stream_interrupted`) e smette di leggerlo; la scadenza della prova ferma comunque la richiesta | `crates/gateway/src/tests.rs::a_stream_that_never_ends_stops_at_a_mebibyte_and_counts_its_worst_case`<br>`crates/gateway/src/tests.rs::a_stream_of_huge_tool_calls_stops_at_a_mebibyte_too` |
| Un nodo, o chi ne ha rubato il token, consegna il risultato di una prova di capacità che non ha preso, ne cambia uno già consegnato o lo manda dopo la scadenza | Il piano di controllo accetta il risultato solo dal nodo che ha preso la prova, mentre è `running` e fino a 60 secondi dopo `expires_at` (`404` altrimenti), e tiene il primo: una ripetizione non cambia niente. La prova diventa `running` prima che il nodo la riceva | `crates/control-plane/tests/capability_tests.rs::a_node_runs_a_capability_test_and_its_outcomes_can_be_applied`<br>`crates/control-plane/tests/capability_tests.rs::tests_wait_their_turn_and_expire_when_no_node_takes_or_answers_them`<br>`crates/control-plane/tests/capability_tests.rs::a_result_past_its_time_is_refused_before_the_dispatcher_ends_the_test` |
| Un risultato di una prova di capacità porta campi in più, prove non chieste, esiti che non vanno con il codice o costi in valute diverse | Il risultato si valida contro lo schema, che non ammette altri campi, e contro le prove del lavoro, ognuna una volta: altrimenti `422 invalid_result`, con il puntatore e senza citare il corpo | `crates/control-plane/src/capability_tests.rs::a_result_has_every_probe_of_its_test_once_and_nothing_else` |
| Un admin lancia prove verso un provider a pagamento senza sapere quanto costano, o una prova va a un nodo che non le sa eseguire | La stima viene dal listino in vigore; un deployment non locale parte solo con un importo non minore della stima, nella valuta del listino, o col costo sconosciuto accettato (`422 cost_confirmation_required`), e l'importo arriva al nodo come tetto. Una prova di capacità va solo a una richiesta di un nodo che legge le credenziali e dichiara la suite, una alla volta per nodo | `crates/control-plane/tests/capability_tests.rs::a_node_runs_a_capability_test_and_its_outcomes_can_be_applied`<br>`crates/control-plane/src/provider_tests.rs::capability_tests_go_only_to_polls_that_declare_the_suite` |
| Un esito osservato cambia le capacità di un deployment senza che nessuno lo veda, o dopo che il modello è cambiato | Le capacità cambiano solo con «Applica»: `If-Match`, una versione della configurazione e la voce d'audit `deployment.capabilities_applied`. Si applicano solo esiti `passed` e `failed` non `stale`; un esito per una condizione del nodo non sostituisce quello di prima | `crates/control-plane/tests/capability_tests.rs::a_node_runs_a_capability_test_and_its_outcomes_can_be_applied`<br>`crates/control-plane/tests/capability_tests.rs::tests_wait_their_turn_and_expire_when_no_node_takes_or_answers_them` |
| Il risultato di una prova porta al piano di controllo il testo delle risposte di un provider | Il nodo restituisce esiti, codici e numeri nello schema del risultato, che non ammette altri campi; gli eventi delle prove non salvano payload | `crates/gateway/src/tests.rs::a_capable_deployment_passes_every_probe`<br>`crates/gateway/src/tests.rs::capability_tests_come_and_go_on_the_test_channel` |
| Un nodo, o chi ne ha rubato il token, registra per le ricevute una chiave che non possiede, quella di un altro nodo o una già ritirata | La registrazione è firmata con la chiave stessa e legata al token del nodo (`ath`): una prova fatta per un altro nodo o una chiave degenere danno `422 receipt_key_proof_invalid`, e il motivo va solo nel log. Una chiave ritirata, revocata o di un altro nodo dà `409 receipt_key_refused`. Un nodo ha una sola chiave attiva, anche con richieste nello stesso momento: lo garantisce un indice unico del database | `crates/control-plane/tests/receipt_keys.rs::a_node_registers_its_key_only_with_proof_of_possession`<br>`crates/control-plane/tests/receipt_keys.rs::a_rotation_retires_the_old_key_when_the_new_one_is_registered`<br>`crates/control-plane/tests/receipt_keys.rs::concurrent_registrations_leave_one_active_key`<br>`crates/config/src/signed_receipt.rs::the_registration_vectors_get_the_reasons_of_the_reference`<br>`crates/config/src/signed_receipt.rs::a_small_order_key_cannot_be_registered` |
| Chi ha rubato il token di un nodo registra una chiave sua, e firma ricevute false senza che nessuno se ne accorga | La chiave nuova è nell'audit con il nome di quella che sostituisce, e nell'elenco pubblico; il nodo vero trova la sua `retired`. Revocare il nodo ritira la chiave nello stesso momento | `crates/control-plane/tests/receipt_keys.rs::a_rotation_retires_the_old_key_when_the_new_one_is_registered`<br>`crates/control-plane/tests/receipt_keys.rs::revoking_a_node_retires_its_key` |
| La chiave privata di un nodo è stata copiata, e chi la possiede firma ricevute con la data che vuole | La revoca toglie valore a ogni ricevuta di quella chiave, anche vecchia, e non si annulla: l'elenco pubblico lo dice, la chiave non si registra più, e un nodo collegato lo sa con la risposta in corso, entro 30 secondi. Chi ha anche il token del nodo non può registrarne un'altra: il piano di controllo la rifiuta finché un admin non chiede una rotazione | `crates/control-plane/tests/receipt_keys.rs::a_revoked_key_never_comes_back`<br>`crates/control-plane/tests/receipt_keys.rs::a_change_during_the_long_poll_is_in_its_answer` |
| L'elenco pubblico delle chiavi, senza login, rivela i nodi o perché una chiave è stata revocata; chi non è admin di installazione ruota o revoca | L'elenco pubblico ha solo le chiavi, le date e un motivo fra due valori fissi: nomi e id dei nodi e il testo libero del motivo restano nell'elenco per gli admin e nell'audit. Elenco per gli admin, rotazione e revoca chiedono il ruolo `installation_admin` | `crates/control-plane/tests/receipt_keys.rs::a_node_registers_its_key_only_with_proof_of_possession`<br>`crates/control-plane/tests/receipt_keys.rs::a_revoked_key_never_comes_back`<br>`crates/control-plane/tests/receipt_keys.rs::only_an_installation_administrator_sees_and_changes_the_keys` |
| Un nodo firma con una chiave che il piano di controllo non ha confermato, o che è già stata ritirata: ricevute che nessuno può verificare, o che sembrano false | Il nodo firma solo dopo il `204`, e la chiave nuova ha un file suo fino ad allora, anche se il nodo si ferma a metà. Se la risposta non arriva smette di firmare anche con la vecchia, entro i 60 secondi di tolleranza della verifica. Legge lo stato della chiave a ogni risposta dello snapshot; con un token rifiutato o senza lo stato non firma | `crates/gateway/src/receipt_key.rs::a_node_signs_only_after_its_key_is_registered_and_keeps_it`<br>`crates/gateway/src/receipt_key.rs::a_rotation_without_an_answer_stops_the_old_key_too`<br>`crates/gateway/src/receipt_key.rs::an_older_control_plane_or_a_refused_token_only_pauses`<br>`crates/gateway/src/sync.rs::every_answer_tells_how_the_receipt_key_is` |
| La chiave privata di un nodo resta sul disco dopo una rotazione o una revoca, o la legge un altro utente | Il file ha permessi `600` e si sostituisce intero. Una chiave sostituita, ritirata o rifiutata perde la parte privata, e il nodo non ne crea un'altra finché un admin non lo chiede, nemmeno dopo un riavvio. La chiave non è mai nei log | `crates/gateway/src/receipt_key.rs::a_rotation_destroys_the_old_key_once_the_new_one_is_registered`<br>`crates/gateway/src/receipt_key.rs::a_retired_key_is_destroyed_and_only_a_rotation_brings_another`<br>`crates/gateway/src/receipt_key.rs::a_refused_key_is_destroyed` |
| Una ricevuta firmata, fatta per essere mostrata ad altri, rivela una persona o il testo della richiesta | Per la chat della console manca la chiave, che contiene l'id dell'utente. Del corpo c'è l'impronta con un sale di 32 byte casuali, nuovo a ogni richiesta: va solo al client, non nell'evento né nei log. Gli avvisi hanno i nomi dei campi, non i valori | `crates/gateway/src/tests.rs::the_signed_receipt_of_the_chat_names_no_person`<br>`crates/gateway/src/tests.rs::the_salt_changes_at_every_request`<br>`crates/gateway/src/tests.rs::every_dialect_signs_its_receipt` |
| Un'anteprima, un rifiuto o un conteggio di token passano per la prova di una richiesta servita in casa | L'anteprima e i rifiuti prima del piano non hanno firma. Una richiesta senza tentativi lo dice con `attempts` a zero, che la verifica «è rimasta in casa» rifiuta. `count_tokens` ha un claim suo | `crates/gateway/src/tests.rs::only_a_served_request_is_signed`<br>`crates/gateway/src/tests.rs::count_tokens_signs_its_receipt_too`<br>`crates/gateway/src/tests.rs::errors_and_fallbacks_are_signed_after_the_plan` |
| Una ricevuta falsa, cambiata o firmata con una chiave revocata passa per buona, o quello che dice si legge come vero anche se non lo è | `lgw receipt verify` usa gli stessi controlli dell'implementazione di riferimento, su tutti i casi di prova. Con una ricevuta non valida non riporta nessun claim. Una chiave con una data di ritiro è ritirata comunque sia scritto il numero, e un elenco con una chiave dal nome sbagliato si rifiuta intero | `crates/lgw-cli/tests/cli.rs::every_receipt_vector_gets_the_answer_of_the_reference`<br>`crates/lgw-cli/tests/cli.rs::a_receipt_for_people_says_what_it_proves_and_what_it_does_not`<br>`crates/config/src/signed_receipt.rs::a_key_set_that_cannot_be_trusted_is_refused_whole` |
| Chi verifica si fida di una ricevuta autentica che parla d'altro: un'altra installazione, un altro documento, una richiesta mai partita | Le condizioni si chiedono con `--issuer`, `--body` con `--salt` e `--require-local`: se una manca l'uscita è `9`, con l'esito di tutte. Senza condizioni il comando lo dice. Zero destinazioni non soddisfano `--require-local` | `crates/lgw-cli/tests/cli.rs::a_receipt_answers_every_condition_and_says_what_its_key_is`<br>`crates/lgw-cli/tests/cli.rs::a_receipt_for_people_says_what_it_proves_and_what_it_does_not` |
| `lgw receipt verify` scarica le chiavi da un indirizzo scelto da un falsario, o mostra una chiave privata passata per sbaglio a `--keys` | Il comando non usa la rete: l'elenco è un file che la persona ha scaricato dall'indirizzo che conosce. Il messaggio per un elenco non valido non ne cita il contenuto | `crates/lgw-cli/tests/cli.rs::receipt_files_and_options_that_cannot_be_used_have_their_own_codes` |
