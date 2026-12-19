# Sicurezza

Il gateway diventa il punto in cui passano tutte le chiavi dei vendor e, se abilitati, i
contenuti delle conversazioni. La sicurezza è quindi un requisito di architettura, non una
funzione aggiunta.

## Identità degli umani

- Login solo tramite IdP OIDC; Google per primo, poi Microsoft Entra, Keycloak o altri
  senza modifiche al codice.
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
- L'identità di una persona è la coppia (`issuer`, `sub`) del token OIDC, mai l'email: un
  identity provider fa entrare solo nella sua organizzazione, solo con email verificata e in
  domini dell'organizzazione ([dettagli](spec/admin-api.md#regole-di-sicurezza)).
- Per script e automazione, **token di accesso personali** (`lgw_adm_...`) con i permessi del
  loro utente, scadenza obbligatoria e revoca immediata; il primo lo riceve l'admin di
  installazione al setup ([ADR-0019](adr/0019-token-di-accesso-admin-api.md)).
- La **console** accetta anche un token personale incollato, tenuto per default solo nella
  scheda del browser ([ADR-0021](adr/0021-accesso-console-con-token-personale.md)): serve
  prima di configurare un identity provider e come accesso di emergenza.
- Provisioning automatico via SCIM 2.0: dopo il primo rilascio.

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

Sopra i ruoli, il PDP valuta regole ABAC (team, ambiente, costo, orario) scritte come
policy as code in Cedar, validate contro lo schema del gateway prima del salvataggio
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

- Custoditi dietro il Secret Vault Port: implementazione iniziale cifrata nel DB con la
  chiave master (envelope encryption), poi Vault, KMS cloud, secret Kubernetes.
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
- Mai inclusi negli export di configurazione.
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

## Audit

- Registro immutabile (append-only) di modifiche di configurazione, login, emissione e
  revoca di chiavi, letture di payload.
- Ogni voce: chi, cosa, quando, da dove, versione prima e dopo.
- Esportabile verso SIEM tramite `EventSink`.

## Minacce principali (prima lista)

| Minaccia | Contromisura |
| --- | --- |
| Furto di una chiave client | Hash, prefisso per secret scanning, limiti per chiave, revoca rapida |
| Furto del token della chat (XSS nella console, estensione del browser) | Scadenza di 15 minuti, solo due endpoint, regole del progetto, solo in memoria. Il rendering con mdlib-pure senza HTML grezzo e la Content-Security-Policy della console, che ammette script solo dai suoi file, riducono la superficie XSS ([ADR-0036](adr/0036-chat-nella-console.md), [Console nel browser](#console-nel-browser)) |
| Token della chat falsificato o riusato altrove | Firma Ed25519 con `kid` noto, header e claims esatti (niente `alg: none`), emittente e destinatario fissi, durata massima controllata dal nodo, progetto dell'organizzazione del token. Un rifiuto è un `401` uguale per ogni motivo |
| Un sito qualunque usa il browser di un utente per chiamare il nodo (CORS) | CORS solo per l'origine della console, solo sui due endpoint della chat, mai con credenziali del browser: il token viaggia in un header, che un altro sito non conosce |
| Esfiltrazione di dati attraverso quello che scrive il modello (un allegato con istruzioni che fanno scrivere un'immagine con i dati nell'indirizzo) | Nella chat le immagini scritte dal modello non si caricano, compaiono come link; i link si aprono senza `Referer`; niente HTML grezzo né URL `javascript:` |
| Corpi enormi per esaurire la memoria del nodo | Limite esplicito di 32 MiB per ogni richiesta d'inferenza, `413` prima di chiamare il provider ([inference-api.md](spec/inference-api.md#limite-delle-richieste)) |
| Abuso di costi | Budget a cascata, rate limit, allarmi |
| Esfiltrazione di chiavi vendor | Vault, cifratura, nessun segreto in log o export |
| Prompt con dati sensibili registrati | Default solo metadati, redazione, retention. Dalla 7.3 la risposta di uno stream si redige ricomposta, come JSON, così un dato spezzato fra due eventi non sfugge ([observability.md](observability.md#payload-store)) |
| La console incorporata in un altro sito per far cliccare l'utente (clickjacking) | `frame-ancestors 'none'` e `X-Frame-Options: DENY` su ogni risposta ([Console nel browser](#console-nel-browser)) |
| Accesso amministrativo non autorizzato | OIDC con sessioni brevi in cookie `HttpOnly` e header anti-CSRF, token di accesso personali con scadenza e revoca, RBAC + policy, audit |
| Prompt injection verso strumenti | Fuori perimetro del primo rilascio; filtri guardrail come estensione |
| Fuga di informazioni interne negli header (organizzazione del provider, nome della chiave, limiti) | Header di risposta in lista bianca nell'adattatore ([spec/bifrost.md](spec/bifrost.md#regole-per-ladattatore-bifrost)) |
| Uso del gateway per raggiungere servizi interni (SSRF) | Regole di uscita: controllo dopo il DNS, niente redirect, metadati cloud vietati, reti private solo da lista di installazione. Ogni indirizzo che non è unicast globale, anche scritto in forma IPv6 (mappata, NAT64, 6to4), conta come interno. Il controllo avviene al salvataggio del provider, a ogni compilazione dello snapshot e, contro il DNS rebinding, a ogni connessione del nodo verso un provider ospitato in casa: un resolver tiene solo gli indirizzi ammessi e il client si collega a quelli, senza il proxy delle variabili d'ambiente ([ADR-0038](adr/0038-controlli-di-rete-a-ogni-connessione.md)). Il client OIDC del piano di controllo fa lo stesso a ogni connessione, con le regole dell'organizzazione dell'IdP, e legge al più 1 MiB per risposta, contato mentre arriva. La prova di connessione eseguita da un nodo ([ADR-0035](adr/0035-prova-di-connessione-eseguita-da-un-nodo.md)) ricontrolla le regole con il DNS del nodo e fissa gli indirizzi risolti |
| Credenziale vendor inviata a un host scelto da chi la modifica | Cambio di destinazione solo con nuova credenziale; rollback e import staccano la credenziale |
| Identity provider ostile configurato da un admin di organizzazione | Identità per (`issuer`, `sub`), domini verificati e limitati all'organizzazione |
| Abuso del token di setup | Monouso, valido solo prima del primo admin, invalidato dopo l'uso |
| Tentativi ripetuti su login e setup | Limiti per indirizzo su `POST /auth/login` (10 al minuto), `GET /auth/callback` (30) e `POST /setup` (10), con `429` e `Retry-After`, contati prima di controllare il token; un client IPv6 conta per la sua /64; dietro un reverse proxy l'indirizzo del client si legge solo dai proxy fidati (`trusted_proxies`), e solo dall'intestazione scelta dall'installazione ([ADR-0040](adr/0040-ip-del-client-e-limiti-sul-login.md), [ADR-0041](adr/0041-intestazione-dell-indirizzo-del-client.md)) |
| Modello esterno fatto passare per locale per aggirare una policy | `on_premises` sul provider, sempre falso per i fornitori (anche un vincolo del database lo rifiuta), e `remote_execution` sul deployment, che può solo togliere la qualifica. Il nodo e il simulatore calcolano `resource.local` con la stessa regola ([ADR-0039](adr/0039-modelli-ospitati-in-casa.md)) |
| Snapshot falso o manomesso consegnato a un nodo | Firma Ed25519 verificata con la chiave pubblica del parametro di avvio, anche sulla copia su disco a ogni avvio; versione mai all'indietro; token per nodo revocabile ([ADR-0020](adr/0020-firma-snapshot-e-credenziale-dei-nodi.md)). La firma non impedisce a chi sta in mezzo di trattenere gli aggiornamenti, né di fingere contatti con un `304` e aggirare `node_max_disconnected_seconds`: tra nodo e piano di controllo serve HTTPS. Il nodo con un URL `http://` rifiuta di partire, salvo il loopback ([ADR-0038](adr/0038-controlli-di-rete-a-ogni-connessione.md)) |
