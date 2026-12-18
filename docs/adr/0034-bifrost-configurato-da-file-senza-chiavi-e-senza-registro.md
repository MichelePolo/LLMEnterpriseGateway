# ADR-0034: Bifrost dell'installazione senza stato, configurato da un file, senza chiavi e senza registro

- **Stato:** Accettato
- **Data:** 2026-12-18
- **Decisori:** Michele Polo (richiesta del 2026-12-18 di completare la 7.2; configurazione
  proposta dall'agente e accettata il 2026-12-18)

## Contesto

[ADR-0032](0032-credenziali-dei-provider-iniettate-dal-nodo.md) vuole Bifrost con le chiavi
dirette accese e senza chiavi memorizzate. L'installazione sul PC però chiedeva ancora di
aprire l'interfaccia di Bifrost per inserire le chiavi e spegnere l'obbligo di chiavi
virtuali. È un passo a mano che un agente non sa fare bene
([ADR-0030](0030-installazione-eseguibile-da-un-agente.md)). Il criterio di uscita della 7.2
chiede invece che le chiavi passino solo dall'Admin API, senza aprire quell'interfaccia.

**Verifica di Bifrost v2.9.1** (2026-12-18), con contenitori usa e getta e un server finto
al posto del fornitore:

- **Solo file di configurazione, config store spento.** Bifrost non carica
  l'autenticazione («auth middleware requires config store»). L'API di gestione
  (`/api/config`, `/api/providers/{p}/keys`) risponde quindi a chiunque raggiunga la porta,
  e permette anche di aggiungere chiavi.
- **Registro delle richieste.**
  - Di default `enable_logging` è acceso e `disable_content_logging` spento: Bifrost scrive
    il testo di richieste e risposte in `logs.db`. Un marcatore mandato al server finto è
    comparso nel file.
  - Così i payload si salvano fuori dalla politica di logging del gateway, che di default
    tiene solo i metadati (invariante 7,
    [ADR-0005](0005-logging-payload-configurabile.md)).
  - Con `enable_logging: false` il registro non si scrive e `/api/logs` risponde 404, ma
    `logs.db` si crea e si apre lo stesso. Con `logs_store.enabled: false` il file non c'è.
- **Config store SQLite più `config.json`.**
  - Il percorso relativo `./config.db` finisce in `/app`, fuori dal volume dei dati: si
    perde quando il container viene ricreato, non quando riparte.
  - Bifrost riapplica il file quando il file cambia. Con lo store conservato, una chiave
    aggiunta con l'API resta dopo un `docker restart` e serve le richieste senza chiave
    diretta.
  - Con lo store in un tmpfs ogni avvio, riavvio compreso, riparte dal file: la chiave
    aggiunta con l'API sparisce. L'avvio dura circa 6 secondi e lo store occupa circa
    70 MB.
- **Autenticazione** (`auth_config`, utente e password presi dall'ambiente).
  - L'API di gestione risponde 401 senza credenziali e 200 con la password.
  - Con `disable_auth_on_inference: true` l'inferenza con chiave diretta passa senza
    password.
  - Ogni richiesta senza chiave diretta riceve però 401 `virtual_key_required` e non arriva
    al fornitore. Con `client.enforce_auth_on_inference: false` torna
    `400 no_key_supports_model`, che il nodo traduce in `provider_not_configured`
    (regola 9 di [bifrost.md](../spec/bifrost.md)).
  - La chiave `enforce_governance_header` nel file viene ignorata.

## Decisione

**Il Bifrost dell'installazione non ha stato. Lo configura solo un file del repository,
`deploy/local/bifrost-config.json`, montato in sola lettura come `config.json`.**

Il config store sta in un tmpfs (`/app/store`) e Bifrost non ha volumi: ogni avvio,
riavvio compreso, parte dal file. L'interfaccia di Bifrost non serve per configurarlo, come
il piano dati non ha stato proprio (invariante 4).

1. **Nessuna chiave.**
   - `client.allow_direct_keys: true`.
   - Nessuna chiave memorizzata per `anthropic`, `openai`, `gemini` e `xai`.
   - `client.enforce_auth_on_inference: false`: senza chiave diretta Bifrost risponde
     `no_key_supports_model`, non con il suo `virtual_key_required`.
2. **Nessun registro delle richieste.** `client.enable_logging: false`,
   `client.disable_content_logging: true` e `logs_store.enabled: false`. I payload si
   salvano solo come vuole la politica del gateway; tracce, metriche e consumi vengono dal
   nodo.
3. **API di gestione protetta da password.**
   - `auth_config` attivo, con utente `admin` e una password generata dall'installazione:
     `LGW_BIFROST_ADMIN_PASSWORD` in `compose.env`, permessi 600.
   - Il file prende utente e password dall'ambiente (`env.`), quindi nel repository non c'è
     nessun segreto.
   - L'inferenza non chiede password (`disable_auth_on_inference: true`): la porta di
     Bifrost ascolta solo su `127.0.0.1`.
   - Il config store resta acceso solo perché senza Bifrost non applica l'autenticazione.
4. **Le chiavi dei fornitori passano solo dall'Admin API.**
   - `lgw-local install --anthropic-key-file … --openai-key-file …` le salva nei provider;
     altrimenti si inseriscono dalla console, nella credenziale del provider.
   - `lgw-local promote` aggiunge la password di Bifrost alle installazioni che non
     l'hanno.
5. **Verifica.** `spec/tools/probe_bifrost_direct_keys.py` avvia un Bifrost con il file e
   la disposizione del compose, puntato al server finto. Controlla i punti 1-3, che una
   chiave aggiunta con l'API sparisca dopo un riavvio e che l'installazione usi la versione
   verificata. Va ripetuta a ogni aggiornamento di Bifrost: i nomi delle chiavi sono quelli
   della v2.9.1.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Solo file, con il config store spento | L'API di gestione resta aperta a qualunque processo che raggiunge la porta: può aggiungere una chiave condivisa o riaccendere il registro |
| Config store conservato, in un volume o nel container | Una modifica fatta con l'API sopravvive ai riavvii finché il file non cambia: lo stato vero non è più quello del repository |
| Configurare Bifrost dalla sua interfaccia, seguendo la guida | È un passo a mano, difficile per un agente. Lo stato vive solo nel volume e nessuna verifica lo controlla |
| Tenere il registro di Bifrost con `disable_content_logging: true` | Sono metadati che nessuno legge, già nelle tracce del nodo, in una copia in più sul disco |
| Lasciare `virtual_key_required` e tradurlo nel nodo | Il nodo non sa se Bifrost ha chiavi proprie: meglio che Bifrost dia la risposta che il nodo capisce già |
| Configurazione generata dal piano di controllo con l'API di gestione | Già scartata in [ADR-0032](0032-credenziali-dei-provider-iniettate-dal-nodo.md) |

## Conseguenze

- **Installazione nuova.** Non apre mai l'interfaccia di Bifrost. Con i due file delle
  chiavi, Claude e OpenAI rispondono subito dopo l'installazione.
- **`lgw-local promote` su un'installazione esistente** ricrea Bifrost senza volume.
  - Le chiavi inserite dall'interfaccia, le chiavi virtuali e le altre impostazioni fatte a
    mano non valgono più.
  - Un provider senza credenziale salvata risponde `provider_not_configured`: prima del
    `promote` si completa il passaggio di
    [daily-use.md](../daily-use.md#chiavi-dei-provider-dal-gateway-72).
- **Il vecchio volume di Bifrost resta.** Contiene la vecchia configurazione e il registro
  con i payload salvati fin lì. Non si cancella da solo: la guida dice come toglierlo.
- **Interfaccia di Bifrost.** Si apre con `admin` e la password di `compose.env`, ed è utile
  solo per guardare: una modifica fatta lì vale fino al riavvio successivo.
- **Costi.** Ogni avvio ricarica lo store, circa 6 secondi. Il tmpfs usa circa 70 MB di
  memoria, con un limite di 256 MB.
- **Compose di sviluppo.** Per ora non cambia. Il Bifrost di sviluppo tiene le chiavi
  inserite dall'interfaccia, che servono a `probe_bifrost.py` con i modelli veri, e con le
  impostazioni di default registra i payload. Va portato allo stesso file con una pull
  request a parte, come chiede
  [ADR-0032](0032-credenziali-dei-provider-iniettate-dal-nodo.md): la roadmap lo tiene tra
  i lavori aperti della 7.2.
- **Pacchetto della 7.5.** Usa lo stesso file e la stessa disposizione.
- **Documenti da aggiornare:**
  - [bifrost.md](../spec/bifrost.md): verifica e regola 13;
  - [daily-use.md](../daily-use.md);
  - [configuration.md](../spec/configuration.md);
  - [security.md](../security.md);
  - [development.md](../development.md);
  - la roadmap.

## Nota del 2026-12-18, dopo l'accettazione

La decisione non cambia; cambia il punto di mount del tmpfs. Al primo `promote` sul PC il
container nuovo montava ancora il vecchio volume su `/app/data`: l'immagine di Bifrost
dichiara `VOLUME /app/data`, e Compose, quando ricrea un container, gli passa il volume del
precedente. Per questo il tmpfs copre tutta `/app/data`, config store compreso
(`/app/data/config.db`), e non solo `/app/store`. `lgw-local` toglie una volta il container
che ha ancora il vecchio volume. Dettagli in [bifrost.md](../spec/bifrost.md#configurazione-dellinstallazione).

## Nota del 2026-12-18, il compose di sviluppo

Il compose di sviluppo è passato allo stesso file e alla stessa disposizione, come prevedeva
la conseguenza «Compose di sviluppo». La decisione non cambia.
- Le prove con i modelli veri prendono le chiavi da file e le mandano come chiavi dirette:
  `probe_bifrost.py`, `bootstrap_control_plane.py` e `make_snapshot.py` accettano i file
  delle chiavi.
- `make_snapshot.py`, che lavora senza piano di controllo, le cifra nello snapshot per un
  nodo di sviluppo.
- La password di gestione di sviluppo è fissa (`bifrost-dev`), come quella del PostgreSQL
  di sviluppo: Bifrost ascolta solo su loopback.
- `probe_bifrost_direct_keys.py` controlla che i due compose restino allineati.

Dettagli in [development.md](../development.md#bifrost-in-locale).
