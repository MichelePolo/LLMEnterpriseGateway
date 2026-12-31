# Ambiente quotidiano sul PC

Un gateway sempre acceso sul PC dello sviluppatore, da usare nel lavoro di tutti i giorni
con Claude Code, Codex e Aider: la prova più seria del prodotto è usarlo davvero
(dogfooding). Non è un'installazione di produzione: tutto ascolta solo su `127.0.0.1`.
Lo gestisce lo script `lgw-local`, che compila dai sorgenti. Un server invece si installa
con il comando `lgw` e le immagini di un rilascio
([ADR-0044](adr/0044-comando-lgw.md), [come](development.md#il-comando-lgw)).

Requisito principale: **lo sviluppo non deve romperlo.** Per questo l'ambiente quotidiano
non condivide nulla con quello di sviluppo ([development.md](development.md)):

| | Sviluppo (`deploy/dev`) | Quotidiano (`deploy/local`) |
| --- | --- | --- |
| Codice | la copia di lavoro, qualunque branch | una build di un commit (`main` di norma), in un worktree suo |
| Avvio | `cargo run`, `npm run dev` | servizi systemd utente, ripartono da soli |
| PostgreSQL | 5432, progetto Compose `lgw-dev` | 5434, progetto `lgw-local`, volume suo |
| Bifrost | 8090, lo stesso file, senza stato | 9090, senza stato: solo un file, senza chiavi |
| Piano di controllo | 8081 | 9173 |
| Nodo | 8088 | 9088 |
| Console | 5173 (Vite) | 9173, dentro il binario del piano di controllo |
| Segreti | `deploy/dev/*.local` | `~/.config/lgw`, solo per l'utente |

Analogia Oracle: è come avere un'istanza di esercizio accanto a quella di sviluppo. Lo
sviluppo può fare `DROP USER ... CASCADE` quante volte vuole; in esercizio arriva solo una
release, con un backup prima di ogni aggiornamento.

## Cosa contiene

- **Modelli logici** con il nome del modello del provider, perché Claude Code e Codex
  scelgono i parametri dal nome ([clients.md](clients.md)): `claude-opus-5-5`,
  `claude-sonnet-5-5`, `claude-haiku-5-5`, `gpt-5.4-nano`, più `local-chat` (Ollama, con
  Claude Haiku come ripiego se Ollama non risponde).
- **Listino in USD** dei modelli Claude, con i prezzi del 2026-12-14 (input, input in
  cache, scrittura in cache a 5 minuti, output). La valuta è quella della fattura di
  Anthropic, così i consumi della console si confrontano con la Console di Anthropic.
  Due limiti noti: Claude Haiku 5.5 costa cinque volte tanto sopra i 100K token di prompt
  e il listino ha un solo prezzo per deployment, quindi i prompt lunghi su Haiku sono
  sottostimati; `gpt-5.4-nano` non ha prezzo e non conta nel budget finché non lo
  aggiungi dalla console (Listini).
- **Budget mensile** dell'organizzazione (50 USD di default, bloccante, avvisi al 50, 80
  e 100%), modificabile dalla console (Limiti).
- **Una chiave per client** (`claude-code`, `codex`, `aider`): nella pagina Consumi si vede
  quanto spende ciascuno.
- **Logging dei payload**: il default, solo metadati.
- **Backup** giornaliero del database (`lgw-backup.timer`), ultimi 14 dump.

## Installazione

Prerequisiti: quelli dello sviluppo (Rust, Node.js, Docker, Python 3) e una sessione
systemd utente. Dalla copia di lavoro del repository:

```bash
deploy/local/lgw-local install --email <la tua email Google>
```

Lo script genera i segreti in `~/.config/lgw` (permessi 600), compila `main` in un
worktree separato (`~/.cache/lgw/src`), copia i binari in `~/.local/share/lgw`, avvia
PostgreSQL e Bifrost con Compose e piano di controllo e nodo come servizi systemd utente.
La console sta dentro il binario del piano di controllo, che la serve dalla stessa porta
dell'Admin API ([ADR-0037](adr/0037-console-servita-dal-control-plane.md)). Poi completa il setup con l'Admin API (`deploy/local/configure.py`)
leggendo il token monouso dal log del piano di controllo, e imposta l'URL del gateway che
la console mostra ai client. Alla fine mette in
`~/.local/bin` i comandi `lgw-local`, `claude-gw`, `codex-gw`, `aider-gw` e `lgw`
([sotto](#il-comando-lgw-sul-pc)).

Bifrost non ha stato: lo configura solo `deploy/local/bifrost-config.json`, e ogni avvio
riparte da lì ([ADR-0034](adr/0034-bifrost-configurato-da-file-senza-chiavi-e-senza-registro.md)):
- chiavi dirette accese e nessuna chiave sua: le chiavi dei fornitori le manda il nodo,
  dai provider del gateway;
- nessun registro delle richieste: i payload seguono solo la politica di logging del
  gateway;
- l'API di gestione chiede la password.

La sua interfaccia, su http://localhost:9090, non serve per configurarlo. Si apre con
l'utente `admin` e la password `LGW_BIFROST_ADMIN_PASSWORD` di `~/.config/lgw/compose.env`;
una modifica fatta lì sparisce al riavvio successivo.

Opzioni:
- `--anthropic-key-file` e `--openai-key-file`: file con la chiave API, salvata nel
  provider. I file restano dove sono; la chiave entra solo nel database, cifrata.
- `--ref`: un altro commit o branch.
- `--monthly-budget`.
- `--google-client-id` e `--google-client-secret-file`: login Google già
  all'installazione. Il modello Ollama di
`local-chat` è `gemma4-coding:12b`; si cambia dalla console (Provider, deployment). Per
aggiungere un modello: Provider › Ollama (o Anthropic, OpenAI, Google, xAI) › «Aggiungi
deployment», dalla colonna Deployment della tabella o dal menu «…» della riga; un provider
appena creato porta direttamente alla sua pagina. Il modulo carica da solo l'elenco dei
modelli, dal server o da Bifrost, e sceglierne uno compila nome, capacità e finestra di
contesto. I modelli `:cloud` di Ollama sono segnalati: girano su ollama.com, non sul PC. Solo
dopo il deployment il modello compare nella «Rotta» dei modelli logici.

Un modello Ollama senza `num_ctx` nel suo file (per esempio `gemma4-coding:12b`) usa il
contesto predefinito del server, che l'API di Ollama non espone. Si imposta una volta sul
provider: Provider › Ollama › Modifica › «Contesto predefinito del server». Il pulsante
«Leggi dal server» lo deduce da un modello caricato senza `num_ctx`: se non ce n'è uno,
fai una richiesta a `qwen4:35b-a3b-q4_K_M` e riprova entro un minuto, prima che Ollama
lo scarichi. Su questo PC (Ollama 0.40.22, circa 109 GiB di memoria per la GPU, senza
`OLLAMA_CONTEXT_LENGTH`) vale 262144.

### Passi a mano

1. **Chiavi dei provider**, se non le hai date all'installazione: nella console,
   Provider › Anthropic (o OpenAI) › Modifica › Credenziale. Una chiave salvata non si
   rilegge: il campo mostra `••••••••` con le ultime quattro cifre. Per provarla apri
   «Aggiungi deployment» nella pagina del provider: la console elenca i modelli
   chiedendoli al fornitore con quella chiave, e un errore sulla credenziale vuol dire
   chiave sbagliata. Con la chiave salvata l'elenco di OpenAI ha solo i nomi, quello di
   xAI è vuoto e il nome si scrive a mano
   ([regola 10](spec/bifrost.md#regole-per-ladattatore-bifrost)). Un provider senza
   chiave risponde `provider_not_configured`.
2. **Login con Google.** In Google Cloud, nel client OAuth, aggiungi l'URL di
   reindirizzamento `http://localhost:9173/admin/v1/auth/callback`. Poi nella console,
   in **Utenti e accessi**, aggiungi un identity provider Google con client ID e segreto
   e il dominio della tua email (l'organizzazione lo possiede già). Entra solo chi è già
   utente o invitato: un'altra persona con un'email dello stesso dominio riceve
   `not_a_member`.

Il login con token personale funziona subito: il token è in `~/.config/lgw/admin-token`.
La console è su http://localhost:9173. Se il servizio utente deve partire anche senza
login grafico, serve `loginctl enable-linger` (di solito con i permessi di
amministratore).

## Uso

```bash
claude-gw            # Claude Code, configurazione in ~/.config/lgw/claude-code
codex-gw             # Codex, CODEX_HOME in ~/.config/lgw/codex
aider-gw             # Aider su Chat Completions (LGW_AIDER_MODEL, default claude-sonnet-5-5)
```

Gli indirizzi da dare agli altri client sono nella pagina **Endpoint** della console,
raggruppati per caso d'uso e pronti da copiare; le guide d'uso, con gli esempi già
completati, sono nella documentazione (icona del libro in alto a destra). L'indirizzo che
mostrano è l'URL del gateway, un'impostazione dell'installazione: `lgw-local install` la
imposta a `http://127.0.0.1:9088`. Su un'installazione precedente si imposta una volta
dalla console, in Installazione › URL del gateway.

I wrapper usano una configurazione separata da quella abituale: con la propria, Claude
Code manderebbe il token del login claude.ai al posto della chiave del gateway, e Codex
il login ChatGPT. Il token di un abbonamento (Pro, Max) non deve mai passare dal gateway:
i termini d'uso lo vietano. `claude-gw` fissa i nomi dei modelli Opus, Sonnet e Haiku
(`ANTHROPIC_DEFAULT_*_MODEL`) sui modelli logici del gateway.

`aider-gw` impedisce al progetto di mandare la chiave a un altro indirizzo. A ogni avvio
scrive in `~/.config/lgw/` due file suoi:

- `aider-gw.env`, con l'indirizzo del gateway e i proxy della shell da cui parte. Lo passa
  con `--env-file`: Aider lo carica dopo i `.env` della home e del progetto;
- `aider-gw.model.settings.yml`, che fissa `api_base` e `base_url` per tutti i modelli.
  Lo passa con `--model-settings-file`: Aider lo legge per ultimo, e litellm lo preferisce
  a qualunque variabile, anche a quelle impostate con `set-env`.

Restano i file del progetto che Aider carica: `.env`, `.aider.conf.yml` e
`.aider.model.settings.yml`, nella cartella e nella radice del repository. Se si passano
file o cartelle, Aider li cerca anche nella radice del loro repository. Questi file
possono eseguire comandi con la chiave nell'ambiente (`lint-cmd`, `test-cmd`, le
variabili lette da git e dai programmi che Aider avvia) o passare altri parametri a
litellm. Il wrapper non prova a capire quale repository sceglierà Aider: cerca i tre file
in tutte le cartelle, dalla cartella corrente e da ogni argomento fino a `/`. Se ne trova
uno, o se un percorso passa per una cartella git (il suo `core.worktree` può indicare
un'altra cartella), non parte. Se il progetto è fidato, si avvia con
`LGW_AIDER_TRUST_PROJECT=1 aider-gw`. I file della home sono dell'utente e non lo fermano.

Dalla fase 6.5b `claude-gw --model local-chat` lavora su gemma servito da Ollama: il
gateway traduce Messages per le famiglie diverse da Anthropic
([regole](spec/canonical-mappings.md#messages-servito-da-unaltra-famiglia)). Le richieste
secondarie che Claude Code manda al modello Haiku restano su `claude-haiku-5-5`, fissato
dal wrapper.

Dalla fase 6.5c anche Codex lavora su modelli non OpenAI, per esempio
`codex-gw -m claude-haiku-5-5` o `codex-gw -m qwen4-locale`
([regole](spec/canonical-mappings.md#responses-servito-da-unaltra-famiglia)). Codex
avvisa che non conosce i metadati del modello, ma funziona. Con gemma no: scrive le
chiamate agli strumenti nel testo invece di eseguirle.

Dalla fase 6.5e il gateway serve anche `/v1/embeddings`. Basta un deployment con la capacità
Embeddings (per un modello Ollama come `nomic-embed-text` la ricerca dei modelli la accende
da sola) e un modello logico che lo usi; poi un qualunque client OpenAI, per esempio
`client.embeddings.create(model="nomic-embed-text", input=[...])` con la base URL del
gateway. Sul PC ci sono `nomic-embed-text` (Ollama, a costo zero) e
`text-embedding-3-small` (OpenAI, 0,02 USD per milione di token), ognuno nel suo modello
logico. Una rotta serve gli embedding da un solo modello del provider, quello del primo
bersaglio di embedding: se ne mescola altri, la console lo segnala tra gli avvisi del
modello.

### Il comando `lgw` sul PC

`lgw-local` compila anche `lgw`, dallo stesso commit del gateway, e lo mette in
`~/.local/bin`; un `lgw` installato in altro modo resta dov'è. Sul PC servono due suoi
comandi, che non chiedono un'installazione:

- `lgw confine`, per provare che un'applicazione parla solo con il gateway
  ([applications.md](applications.md)), con `--url http://127.0.0.1:9088` e
  `--admin-url http://127.0.0.1:9173`;
- `lgw client`, per le CLI che i lanciatori `*-gw` non coprono, OpenCode e Pi, e per i
  [server MCP](#server-mcp), con `--url http://127.0.0.1:9088` ([clients.md](clients.md)).

Per Claude Code, Codex e Aider restano `claude-gw`, `codex-gw` e `aider-gw`. I comandi per
un server (`lgw status`, `lgw api`, `lgw upgrade`...) cercano l'installazione in `/opt/lgw`
e sul PC rispondono `install.not_found`: l'ambiente quotidiano lo gestisce `lgw-local`.

### Server MCP

Dal 2026-12-31 il progetto `default` ha quattro [server MCP](spec/mcp.md) gratuiti e senza chiave:
`exa` (ricerca web), `microsoft-learn`, `context7` (documentazione delle librerie) e `deepwiki`
(repository pubblici di GitHub). Gli strumenti approvati e l'esito delle prove sono in
[clients.md](clients.md#server-mcp-pubblici-provati). Stanno nel database, quindi restano dopo un
aggiornamento.

`codex-gw` non li conosce. Li ha `codex-lgw`, un lanciatore a parte, che parte da `qwen4-locale`:

```bash
lgw client codex --key-file ~/.config/lgw/keys/codex --url http://127.0.0.1:9088 \
  --default-model qwen4-locale --mcp-server exa --mcp-server microsoft-learn \
  --mcp-server context7 --mcp-server deepwiki
```

Lo stesso comando lo riscrive, per esempio dopo aver aggiunto un modello. `~/.codex/config.toml`
non cambia. Con `codex-lgw exec` gli strumenti di `deepwiki` vengono annullati, perché chiedono una
conferma.

## Osservabilità locale

Dopo aver aggiornato l'installazione con `lgw-local promote`, scegli un momento
senza richieste in corso. Il cambio di configurazione ricrea Bifrost e riavvia
i servizi utente del nodo e del piano di controllo.

```bash
lgw-local otel enable
lgw-local otel status
```

Dalla chat invia una richiesta a un modello locale, poi una a un modello che
passa da Bifrost se hai già un provider configurato e intendi usarlo. Apri
[Osservabilità](http://localhost:9173/observability), premi **Aggiorna** e apri
la traccia del tentativo. Per cercare una chiamata di una CLI puoi incollare
il valore di `x-gateway-request-id`. Un fallback ha due o più righe numerate.
Una richiesta diretta a Ollama non produce span di Bifrost.

| Servizio | Indirizzo sul PC |
| --- | --- |
| Jaeger | http://127.0.0.1:26686 |
| Collector OTLP/HTTP | http://127.0.0.1:14318 |
| Metriche del nodo in formato Prometheus | http://127.0.0.1:18889/metrics |

Le porte sono diverse da quelle di sviluppo. Bifrost usa il DNS di Compose
`otel-collector:4318`. Solo per un PC personale fidato, i servizi di osservazione
ascoltano su loopback senza autenticazione. Chi accede al PC può leggere anche
le tracce degli altri progetti. Non esporre queste porte. Il plugin esclude
contenuti, payload grezzi e intestazioni. Tratta gli identificativi come dati interni.

`status` distingue i servizi in esecuzione dalle tracce viste da Jaeger.
Aspetta qualche secondo dopo la prima richiesta e fino a un minuto per le metriche.
Una traccia registrata nel ledger può mancare in Jaeger se l'esportazione è fallita
o se Jaeger è stato riavviato. Se hai configurato a mano gli endpoint OTLP o gli
header in `~/.config/lgw/gateway.env`, rimuovi quelle righe prima di attivare il
profilo gestito. Il comando preserva i file originali: scrive solo
`~/.config/lgw/otel.env`, letto dai due servizi utente, con l'endpoint OTLP del
Collector, il campionamento di tutte le tracce e `LGW_LOCAL_JAEGER=1`, il segnale
che accende i link della console ([ADR-0060](adr/0060-otel-locale.md)).

`lgw-local otel disable` ripristina il file di base di Bifrost e rimuove i due
container aggiuntivi, perdendo le tracce in memoria. Le ricevute restano nel
ledger. La scelta persiste tra arresti, riavvii e aggiornamenti. Prima di
passare a uno script precedente a questi comandi, disattiva il profilo.

## Aggiornare, tornare indietro, ripristinare

```bash
lgw-local promote             # compila main, backup, sostituisce, riavvia
lgw-local promote --ref <sha> # un commit preciso
lgw-local rollback            # la build precedente
lgw-local backup              # dump in ~/.local/share/lgw/backups
lgw-local restore <file>      # sostituisce il database con un dump
lgw-local status | logs gateway | logs control-plane | start | stop | restart
```

`promote` prende `main` così com'è in locale, non scarica da GitHub: dopo un merge va
prima allineato `main`. Dopo la build continua con il `lgw-local` appena compilato, così una
modifica allo script vale già in quel `promote`. Le migrazioni del database girano all'avvio del nuovo piano di
controllo e non si annullano: se dopo un `rollback` la build precedente non parte, si
ripristina il backup che `promote` ha fatto prima di sostituire i binari.

Un dump da solo non basta: i segreti nel database sono cifrati con
`GATEWAY_MASTER_KEY`, che sta in `~/.config/lgw/control-plane.env`. Senza quella chiave
un ripristino recupera i dati ma non i segreti (per esempio quello del client Google).

`lgw-local reset` serve solo se la prima installazione si è fermata a metà: svuota il
database e cancella i token emessi. Le chiavi dei provider stanno nel database: dopo un
`reset` si danno di nuovo a `install` o dalla console.

### Righe 501 nel log del nodo

`lgw-local logs gateway` può mostrare righe `no such path`, o `501 Not Implemented`
fino alla 0.14.0: un programma chiama un
indirizzo che il gateway non ha. Come trovarlo è in
[diagnosi.md](install/diagnosi.md#errori-501-nel-log-del-nodo); qui la porta del nodo è 9088.

Il caso trovato il 2026-12-31: una riga ogni 30 secondi, da un'applicazione di Michele che a
ogni aggiornamento dell'elenco dei modelli chiede `GET /api/tags`, per sapere se il server è
Ollama, e dopo il 501 legge `GET /v1/models`. L'applicazione funzionava. La correzione è lì:
ricorda la prima risposta finché l'elenco viene dal gateway. Il caso ha portato anche a
scrivere l'indirizzo nella riga del log.

### Console dal piano di controllo (7.3)

Dalla 7.3 il piano di controllo serve la console dal suo binario, con le intestazioni di
sicurezza ([ADR-0037](adr/0037-console-servita-dal-control-plane.md)). Su un'installazione
fatta prima, il primo `lgw-local promote` di una versione con questo cambio:

- compila la console e poi il piano di controllo con la console dentro;
- sposta il piano di controllo dalla porta 9081 alla 9173, quella della console, e dice al
  nodo di cercarlo lì (`control-plane.env` e `gateway.env`);
- toglie il container di Caddy e i suoi file (`~/.local/share/lgw/www`).

L'indirizzo della console resta http://localhost:9173, quindi l'URL di reindirizzamento
registrato in Google non cambia. Chi chiamava l'Admin API su 9081, per esempio uno script,
ora la trova su 9173.

#### Tornare a una build con Caddy

`lgw-local rollback` rimette solo i binari, e si rifiuta se la build precedente è di prima
di questo cambio: il suo piano di controllo non serve la console, e Caddy non c'è più. Per
tornarci davvero:

1. in `~/.config/lgw/control-plane.env` rimetti `GATEWAY_ADMIN_LISTEN=127.0.0.1:9081`;
2. in `~/.config/lgw/gateway.env` rimetti
   `GATEWAY_CONTROL_PLANE_URL=http://127.0.0.1:9081`;
3. `lgw-local promote --ref <commit di prima>`: continua con lo script di quel commit, che
   rimette Caddy e la console in `www`.

Se nel frattempo una migrazione ha cambiato il database, serve anche il backup fatto prima
del `promote`, come per ogni ritorno indietro.

### Chiavi dei provider dal gateway (7.2)

Dalla 7.2 il nodo manda a ogni richiesta la chiave salvata nel provider, come chiave diretta
di Bifrost ([ADR-0032](adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md)). Su
un'installazione fatta prima, con le chiavi nell'interfaccia di Bifrost, il passaggio si fa
in quest'ordine, perché ogni passo lascia il gateway funzionante:

1. **Registra di nuovo il nodo.** Il nodo registrato prima della 7.2 non legge le chiavi:
   la console lo segna «Da registrare di nuovo». Registra un nodo nuovo (Impostazioni ›
   Nodi), metti il suo token in `GATEWAY_NODE_TOKEN` di `~/.config/lgw/gateway.env`,
   riavvia il nodo e revoca quello vecchio.
2. **Accendi le chiavi dirette in Bifrost** (http://localhost:9090, impostazioni del
   client, «Allow Direct API Keys»). Prima di questo passo una chiave salvata nel provider
   farebbe rifiutare le richieste: Bifrost userebbe la sua e il nodo risponderebbe
   `bifrost_direct_keys_disabled`.
3. **Salva le chiavi nei provider** dalla console, come nei [passi a mano](#passi-a-mano).
   Nella prova della chiave, `direct_keys_disabled` vuol dire che il passo 2 manca, perché
   Bifrost ha usato una chiave sua.
4. **Togli le chiavi da Bifrost.** Da qui un provider senza chiave salvata risponde
   `provider_not_configured` invece di usare una chiave condivisa.
5. **`lgw-local promote`** di una versione con
   [ADR-0034](adr/0034-bifrost-configurato-da-file-senza-chiavi-e-senza-registro.md).
   - Aggiunge `LGW_BIFROST_ADMIN_PASSWORD` a `compose.env`.
   - Ricrea Bifrost senza volume, con il solo file dell'installazione: toglie prima il
     vecchio container, che altrimenti Compose ricreerebbe con il suo volume, insieme ai
     suoi volumi anonimi. Chiavi, chiavi virtuali e impostazioni fatte dall'interfaccia non
     valgono più, e il registro delle richieste si spegne.
   - Il vecchio volume `lgw-local_bifrost-data` resta: contiene la vecchia configurazione e
     il registro con i testi delle richieste salvati fin lì. Quando il gateway risponde,
     si cancella con `docker volume rm lgw-local_bifrost-data`. La cancellazione non si
     annulla; `rollback` non ne ha bisogno, perché rimette i binari ma non il compose.

Sul PC i passi 1-4 sono fatti il 2026-12-18, con le chiavi di Anthropic, OpenAI e Google
salvate nei provider e tolte da Bifrost. Lo stesso giorno il vecchio volume
`lgw-local_bifrost-data` è stato cancellato, dopo aver ricreato a mano il container di
Bifrost.
- Prova di connessione, modelli elencati (con finestra di contesto):

  | Provider | Modelli | Con finestra di contesto |
  | --- | --- | --- |
  | Anthropic | 14 | 14 |
  | OpenAI | 94 | 0 |
  | Google | 73 | 73 |
  | Ollama | 11 | 5 |

  Per OpenAI la finestra manca perché l'elenco nativo non la dà.
- Attraverso il nodo, con la chiave `claude-code`:
  - `count_tokens` su `claude-haiku-5-5` ha dato 20 token, contati dal fornitore e non
    stimati;
  - `gpt-5.4-nano` e `gemini-3.5-flash-lite` hanno risposto 200.
- `gpt-5.4-nano` rifiuta `reasoning_effort: minimal` con un 400 di OpenAI: accetta `none`,
  `low`, `medium`, `high` e `xhigh`.

Verificato il 2026-12-14 da zero sul PC, prima della 7.2: installazione in meno di due
minuti, quasi tutti di build; servizi attivi, nodo pronto su 9088, console su 9173 con
login a token personale attraverso Caddy, `local-chat` risponde e i consumi arrivano al
ledger (costo 0 USD), backup con permessi 600. Allora le chiavi stavano in Bifrost: Claude
e OpenAI rispondevano solo dopo averle inserite dalla sua interfaccia e aver spento
l'obbligo di chiavi virtuali, altrimenti Bifrost rispondeva 401 `virtual_key_required` a
ogni richiesta.

Verificato il 2026-12-15: Claude Code (`claude-gw -p`, Claude Haiku 5.5) attraverso il
gateway risponde, e il costo registrato nel ledger coincide con quello che dichiara Claude
Code (0,0022 USD, quasi tutto scrittura in cache del suo prompt di sistema).
