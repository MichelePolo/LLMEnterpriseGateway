# ADR-0061: Ricevute firmate dal nodo, verificabili fuori dal gateway

- **Stato:** Accettato
- **Data:** 2026-12-30 (accettato lo stesso giorno)
- **Decisori:** Michele Polo (scelte del 2026-12-30: la chiave nasce sul nodo e resta sul suo
  disco; la ricevuta è un JWS autonomo; si lega al corpo della richiesta con un'impronta con
  sale; le chiavi pubbliche stanno a un indirizzo senza login); dettagli proposti dall'agente

## Contesto

Ogni risposta porta una ricevuta, `x-gateway-receipt`
([ADR-0054](0054-vincoli-della-richiesta-e-ricevuta.md)): quante destinazioni hanno ricevuto
la richiesta, se erano tutte in casa, che cosa si è perso. Il ledger conserva gli stessi
fatti. Chi la legge però deve fidarsi: del gateway, e di chi gli passa la ricevuta.

- **Si può cambiare.** È testo in un header. Chi la copia in un rapporto può scrivere
  `local=?1` al posto di `local=?0`, e chi amministra il database può fare lo stesso con il
  ledger.
- **Non dice di che cosa parla.** Non contiene l'id della richiesta, né l'ora, né chi l'ha
  mandata. Una ricevuta vera si può presentare per un'altra richiesta.

L'ADR-0054 aveva rinviato la firma perché «porta chiavi e rotazione sui nodi». La fase 9
comincia da qui ([roadmap](../roadmap.md#fase-91-ricevute-firmate-fatta)).

Che cosa c'è già:

- il piano di controllo firma gli snapshot con Ed25519
  ([ADR-0020](0020-firma-snapshot-e-credenziale-dei-nodi.md));
- il token della chat è un JWS con `EdDSA`, e i nodi lo verificano con chiavi pubbliche in
  formato JWK ([ADR-0036](0036-chat-nella-console.md));
- ogni nodo ha un token e una cartella dati propri, anche nei due slot di un'installazione
  ([ADR-0043](0043-installazione-di-produzione-con-caddy-e-slot.md)).

## Decisione

**Il nodo firma la ricevuta di ogni richiesta con una chiave privata che nasce sul nodo e non
ne esce. La ricevuta firmata è un documento autonomo, legato al corpo della richiesta. Chi ha
le chiavi pubbliche la verifica dopo, senza rete e senza accesso al gateway.**

### 1. La ricevuta firmata: `x-gateway-receipt-jws`

È un header in più, accanto a `x-gateway-receipt`, che resta com'è. Contiene un JWS in forma
compatta (RFC 7515) con i claim di un JWT (RFC 7519).

L'intestazione ha tre campi:

- `alg: EdDSA`;
- `typ: lgw-receipt+jwt`, il tipo esplicito che la RFC 8725 raccomanda: un token della chat
  non passa per una ricevuta, e viceversa;
- `kid`, l'impronta della chiave pubblica (RFC 7638).

| Claim | Contenuto |
| --- | --- |
| `iss` | L'URL pubblico dell'installazione |
| `iat` | Quando il nodo ha firmato, in secondi, con il suo orologio |
| `jti` | L'id della richiesta, lo stesso di `x-gateway-request-id` |
| `org`, `prj`, `key` | Gli id di organizzazione, progetto e chiave |
| `model`, `dialect` | Il modello logico chiesto dal client e il dialetto |
| `attempts`, `local`, `translated`, `mode`, `warnings`, `warnings_omitted`, `config`, `deployment` | Gli stessi fatti della ricevuta, con le stesse regole: il deployment c'è solo se l'organizzazione lo mostra |
| `constraints` | I vincoli che l'applicazione aveva dichiarato, se c'erano |
| `body` | L'impronta del corpo ([punto 2](#2-il-legame-con-il-corpo)) |

- **Quando c'è.** Su ogni risposta che porta una ricevuta, errori compresi, in tutti i
  dialetti e anche in streaming. Sempre: non è un'impostazione.
- **Quando manca.** Nell'anteprima (`x-gateway-dry-run`): dice «zero tentativi, tutto in
  casa», ed è vero, ma firmata sembrerebbe la prova di una richiesta mai servita. Manca
  anche finché il nodo non ha una chiave registrata ([punto 3](#3-la-chiave-del-nodo)).
- **Non scade.** Non c'è `exp`: una ricevuta è un fatto, non un permesso.
- **Niente persone.** Nessun nome, nessuna email e nessun id utente: la ricevuta è fatta per
  essere consegnata ad altri.
- **Tetto di 2 KB.** Una ricevuta senza avvisi ne occupa circa 800 byte. Con 32 avvisi
  arriverebbe a 3 KB, e alcuni proxy rifiutano le risposte con troppi header. Gli avvisi che
  non ci stanno si contano in `warnings_omitted`.

**`EdDSA` e non `Ed25519`.** La RFC 9864 (ottobre 2025) preferisce il nome `Ed25519` e depreca
`EdDSA`, senza vietarlo. La firma è la stessa. In una prova del 2026-12-30, `EdDSA` passa con
PyJWT 2.15.1, joserfc 1.8.0, jwcrypto 1.6.4 e jose 6.3.1; `Ed25519` non passa con PyJWT. Il
nodo scrive `EdDSA`, come nel token della chat. I nostri verificatori accettano tutti e due i
nomi, solo con una chiave Ed25519, così il nome si potrà cambiare senza rompere nulla.

### 2. Il legame con il corpo

Il nodo estrae 32 byte casuali, il **sale**, e calcola `SHA-256(sale ‖ corpo)` sui byte del
corpo come gli sono arrivati. L'impronta va nel claim `body`. Il sale va solo al client,
nell'header `x-gateway-receipt-salt`.

- **Chi vuole provare** che quella ricevuta parla di quel documento conserva tre cose: la
  ricevuta, il sale e i byte esatti del corpo.
- **Chi legge il ledger** vede un'impronta che non gli dice niente. Senza sale potrebbe
  indovinare un testo breve provandone molti, e riconoscere le richieste uguali: sarebbe un
  dato sul contenuto, contro il default «solo metadati» (invariante 7).
- **Il sale non resta da noi.** Non va nell'evento, nel ledger, nei log o nelle tracce. Se il
  client lo perde, la ricevuta resta valida, ma non si può più legare al testo.

### 3. La chiave del nodo

- **Nasce sul nodo.** Al primo avvio il nodo genera una coppia Ed25519 e la salva nella sua
  cartella dati, accanto alla copia dello snapshot, con permessi `600`. La chiave privata non
  viaggia mai, non compare nei log e nessuna API la restituisce.
- **Si registra.** Il nodo manda la chiave pubblica al piano di controllo, con il suo token e
  con una firma che prova che possiede la privata. La registrazione finisce nell'audit.
- **Prima la registrazione, poi le firme.** Il nodo firma solo dopo la conferma, così ogni
  ricevuta in circolazione ha la sua chiave nell'elenco. Se la registrazione non riesce, per
  esempio con un piano di controllo più vecchio, il nodo serve il traffico senza firmare e lo
  scrive nel log.
- **Poi non dipende più da nessuno.** Con una chiave registrata il nodo firma anche se il
  piano di controllo è giù (invariante 5). La firma è un calcolo locale (invariante 4).
- **Una sola chiave attiva per nodo.** Registrarne una nuova ritira la precedente.
- **Riconciliazione.** A ogni richiesta dello snapshot il nodo dice quale chiave usa, e il
  piano di controllo risponde con lo stato:

  | Stato | Che cosa fa il nodo |
  | --- | --- |
  | Attiva | Niente |
  | Sconosciuta, per esempio dopo un ripristino del database | Registra di nuovo la stessa chiave |
  | Da ruotare | Ne genera una nuova, la registra, poi distrugge la vecchia |
  | Ritirata o revocata | Smette di firmare e lo scrive nel log |

  L'ultimo caso scopre anche un errore di configurazione: due nodi avviati con lo stesso
  token.

Un nodo senza piano di controllo o senza cartella dati, come in sviluppo, non firma.

### 4. Rotazione e compromissione

Sono due casi diversi, con due effetti diversi sulle ricevute già emesse.

- **Rotazione.** La chiede un admin di installazione, dalla console o dall'Admin API. La
  vecchia chiave privata viene distrutta. Le ricevute firmate prima restano valide, e una
  con la data successiva al ritiro non lo è. Vale lo stesso quando si revoca un nodo: la sua
  chiave è ritirata in quel momento.
- **Compromissione.** Se la chiave privata può essere stata copiata, l'admin la **revoca** con
  un motivo. Da lì nessuna ricevuta firmata con quella chiave si verifica più, nemmeno le
  vecchie: chi ha la chiave può scrivere la data che vuole. Per il passato resta il ledger,
  che ha registrato le ricevute quando sono arrivate.

La rotazione automatica a scadenza è rinviata. Il meccanismo è lo stesso, manca solo il
calendario.

### 5. Le chiavi pubbliche

Il piano di controllo le pubblica a `GET /admin/v1/receipt-keys`, **senza login**, come fanno
gli identity provider OIDC. È un JWK Set (RFC 7517). Le chiavi ritirate restano nell'elenco
per sempre, con i campi delle chiavi storiche di
[OpenID Federation 1.0](https://openid.net/specs/openid-federation-1_0.html): `iat`, `exp` per
la data del ritiro, `revoked` con data e motivo.

- **Che cosa mostra.** Quante chiavi ci sono state e quando. Non i nomi né gli id dei nodi.
- **Chi verifica sceglie da dove prenderle.** Scarica l'elenco dall'URL che conosce e lo
  conserva. Un verificatore non segue mai un indirizzo letto nella ricevuta: un falsario ci
  metterebbe il suo.

### 6. Il ledger

L'evento di consumo (0.1.7) porta la ricevuta firmata così com'è uscita, nel campo
facoltativo `signed_receipt`. Il ledger la conserva e `GET /usage/receipts` la restituisce,
con lo stesso perimetro di oggi. Il piano di controllo non la rifà e non la corregge: è la
stessa che ha il client.

### 7. La verifica: `lgw receipt verify`

Funziona senza rete e senza un'installazione, come `lgw confine`. Prende la ricevuta e il file
delle chiavi. In più, a richiesta:

- `--body` e `--salt`, per il legame con il documento;
- `--issuer`, per pretendere una certa installazione;
- `--require-local`, che fallisce se la richiesta è uscita di casa o se `attempts` è zero.

Controlla nell'ordine il tipo, l'algoritmo, la chiave, la firma, la data rispetto al ritiro
(con 60 secondi di tolleranza fra gli orologi) e le condizioni chieste. Una ricevuta che non
passa ha un codice d'uscita suo. Chi non usa `lgw` può farlo con una libreria JOSE: i passi
stanno nella specifica, con i vettori di prova e un'implementazione di riferimento in Python.

### 8. Che cosa la firma non prova

Va scritto nella guida d'uso con lo stesso risalto della funzione.

- **Che la configurazione sia vera.** `local` vuol dire «l'admin ha dichiarato quella
  destinazione ospitata in casa» ([ADR-0039](0039-modelli-ospitati-in-casa.md)). Se ha
  dichiarato il falso, la firma è valida e il fatto no.
- **Che il nodo sia integro.** Chi controlla il nodo controlla la chiave e può firmare quello
  che vuole.
- **Che l'elenco delle chiavi sia onesto.** Il piano di controllo non può firmare al posto di
  un nodo, ma può pubblicare una chiave in più. Chi teme questo caso conserva le proprie copie
  dell'elenco e controlla le chiavi nuove.
- **Che cosa ha fatto il provider** dei dati ricevuti.
- **Che cosa ha risposto il modello.** Gli header partono prima della risposta: testo, token,
  costo e avvisi nati sulla risposta restano nell'evento di consumo, non firmati.
- **Che non ci siano altre richieste.** Una ricevuta vale per la sua. Che l'applicazione non
  abbia altre strade lo mostra la prova di confinamento
  ([ADR-0055](0055-prova-di-confinamento.md)).

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Chiave ricavata dal token del nodo, come per le credenziali ([ADR-0032](0032-credenziali-dei-provider-iniettate-dal-nodo.md)) | Il piano di controllo ha visto il token: potrebbe scrivere ricevute al posto del nodo |
| Chiave nuova a ogni avvio, solo in memoria | La più difficile da rubare, ma l'elenco cresce a ogni riavvio e chi verifica deve riscaricarlo spesso |
| Il piano di controllo firma le ricevute quando arrivano nel ledger | Una chiave sola e nessuna rotazione sui nodi, ma il client non riceve niente di firmato, e chi firma non ha visto la richiesta |
| HTTP Message Signatures (RFC 9421) | Pesa meno, perché firma gli header che ci sono già. Per verificare dopo, però, servono gli header esatti di richiesta e risposta, e un file solo non basta |
| Solo la firma di `x-gateway-receipt`, come per gli snapshot | Il formato sarebbe nostro (invariante 8), e l'header di oggi non dice di quale richiesta parla |
| Impronta del corpo senza sale | Chi legge il ledger potrebbe indovinare i testi brevi e riconoscere le richieste uguali |
| Nessun legame con il corpo | Chi riceve la ricevuta dovrebbe fidarsi di chi gli dice quale testo c'era nella richiesta |
| Chiavi pubbliche solo dall'Admin API con login | Un revisore esterno le riceverebbe da chi deve controllare |
| Firma solo su richiesta, o per organizzazione | Un'opzione in più da spiegare e da dimenticare spenta. Il costo è basso, e una ricevuta serve di solito quando nessuno l'aveva prevista |
| Un registro pubblico a sola aggiunta delle ricevute, come per i certificati TLS | Mostrerebbe anche le ricevute tolte o nascoste, ma è un servizio in più da gestire. Si può aggiungere sopra queste ricevute |

## Conseguenze

- **La prova si può consegnare.** Un'applicazione conserva ricevuta, sale e corpo, e un
  revisore verifica da solo che quel documento è stato servito in casa, alle condizioni del
  [punto 8](#8-che-cosa-la-firma-non-prova).
- **Serve il corpo esatto.** Gli SDK scrivono il JSON da soli: chi vuole il legame con il
  testo deve conservare i byte mandati, non l'oggetto. La guida d'uso lo mostra per gli SDK
  più usati.
- **Tempo.** Sul PC di Michele, con OpenSSL, una firma costa circa 18 microsecondi e SHA-256
  legge 2 GB al secondo: 0,05 ms per 100 KB, 16 ms per il corpo più grande ammesso (32 MB). Da
  misurare nel nodo con il metodo di [development.md](../development.md#overhead-del-nodo).
- **Spazio.** Ogni riga del ledger cresce di circa 1 KB: 1 GB ogni milione di richieste.
- **Durata.** Il ledger conserva le righe 13 mesi, se l'installazione non cambia il valore. Chi
  deve provare qualcosa più tardi conserva la sua copia, che resta verificabile perché le
  chiavi pubbliche non si cancellano.
- **Ordine di aggiornamento.** Prima il piano di controllo, poi i nodi, come fa già
  `lgw upgrade`: un piano di controllo vecchio rifiuterebbe gli eventi con il campo nuovo.
- **Backup.** La chiave privata non entra nel backup. Un nodo che perde il suo disco ne genera
  una nuova, e le ricevute vecchie restano verificabili con la pubblica, che è nel database.
  Un ripristino riporta l'elenco alla data del backup: la chiave in uso si registra da sola,
  quelle nate e ritirate dopo il backup vanno perse. Chi verifica con una copia recente
  dell'elenco non se ne accorge.
- **Browser.** La chat della console legge gli header nuovi solo se entrano in
  `Access-Control-Expose-Headers`.
- **Documenti da aggiornare prima del codice** (fase 9.1):
  - [inference-api.md](../spec/inference-api.md) e `spec/openapi/inference.yaml`, per i due
    header;
  - lo schema della ricevuta firmata in `spec/schemas/`, con i vettori di prova e
    l'implementazione di riferimento in `spec/tools/`;
  - `spec/openapi/distribution.yaml` e [configuration.md](../spec/configuration.md), per la
    registrazione e lo stato della chiave;
  - `spec/openapi/admin.yaml` e [admin-api.md](../spec/admin-api.md), per l'elenco pubblico,
    la rotazione, la revoca e `signed_receipt`;
  - lo schema dell'evento di consumo (0.1.7) e [observability.md](../observability.md);
  - [lgw.md](../spec/lgw.md), per `lgw receipt verify`;
  - [security.md](../security.md), per la chiave del nodo e i limiti del punto 8;
  - [applications.md](../applications.md), [glossary.md](../glossary.md) e la guida d'uso
    della console.
