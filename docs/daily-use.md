# Ambiente quotidiano sul PC

Un gateway sempre acceso sul PC dello sviluppatore, da usare nel lavoro di tutti i giorni
con Claude Code, Codex e Aider: la prova più seria del prodotto è usarlo davvero
(dogfooding). Non è un'installazione di produzione: tutto ascolta solo su `127.0.0.1`.

Requisito principale: **lo sviluppo non deve romperlo.** Per questo l'ambiente quotidiano
non condivide nulla con quello di sviluppo ([development.md](development.md)):

| | Sviluppo (`deploy/dev`) | Quotidiano (`deploy/local`) |
| --- | --- | --- |
| Codice | la copia di lavoro, qualunque branch | una build di un commit (`main` di norma), in un worktree suo |
| Avvio | `cargo run`, `npm run dev` | servizi systemd utente, ripartono da soli |
| PostgreSQL | 5432, progetto Compose `lgw-dev` | 5434, progetto `lgw-local`, volume suo |
| Bifrost e chiavi dei provider | 8090 | 9090, volume suo |
| Piano di controllo | 8081 | 9081 |
| Nodo | 8088 | 9088 |
| Console | 5173 (Vite) | 9173 (build servita da Caddy) |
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
worktree separato (`~/.cache/lgw/src`), copia binari e console in `~/.local/share/lgw`,
avvia PostgreSQL, Bifrost e la console con Compose e piano di controllo e nodo come servizi
systemd utente. Poi completa il setup con l'Admin API (`deploy/local/configure.py`)
leggendo il token monouso dal log del piano di controllo, e imposta l'URL del gateway che
la console mostra ai client. Alla fine mette in
`~/.local/bin` i comandi `lgw-local`, `claude-gw`, `codex-gw` e `aider-gw`.

Opzioni: `--ref` (un altro commit o branch), `--monthly-budget`, `--google-client-id` e
`--google-client-secret-file` (login Google già all'installazione). Il modello Ollama di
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

### Due passi a mano

1. **Chiavi dei provider.** Su http://localhost:9090 (Bifrost; il token di setup è
   `LGW_BIFROST_SETUP_TOKEN` in `~/.config/lgw/compose.env`) inserisci in *Model
   Providers* la chiave API di Anthropic e, se usi Codex, quella di OpenAI, e spegni
   l'obbligo di chiavi virtuali come in [development.md](development.md#bifrost-in-locale).
   Le chiavi restano nel volume di Bifrost, mai nel gateway. Dalla 7.2 la chiave si può
   salvare invece nel provider, dalla console: vedi
   [sotto](#chiavi-dei-provider-dal-gateway-72).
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
prima allineato `main`. Le migrazioni del database girano all'avvio del nuovo piano di
controllo e non si annullano: se dopo un `rollback` la build precedente non parte, si
ripristina il backup che `promote` ha fatto prima di sostituire i binari.

Un dump da solo non basta: i segreti nel database sono cifrati con
`GATEWAY_MASTER_KEY`, che sta in `~/.config/lgw/control-plane.env`. Senza quella chiave
un ripristino recupera i dati ma non i segreti (per esempio quello del client Google).

`lgw-local reset` serve solo se la prima installazione si è fermata a metà: svuota il
database e cancella i token emessi, lasciando Bifrost con le sue chiavi.

### Chiavi dei provider dal gateway (7.2)

Dalla 7.2 il nodo manda a ogni richiesta la chiave salvata nel provider, come chiave diretta
di Bifrost ([ADR-0032](adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md)). Dopo il
`promote` tutto funziona come prima: i provider senza chiave salvata usano ancora quelle di
Bifrost. Il passaggio si fa in quest'ordine, perché ogni passo lascia il gateway funzionante:

1. **Registra di nuovo il nodo.** Il nodo registrato prima della 7.2 non legge le chiavi:
   la console lo segna «Da registrare di nuovo». Registra un nodo nuovo (Impostazioni ›
   Nodi), metti il suo token in `GATEWAY_NODE_TOKEN` di `~/.config/lgw/gateway.env`,
   riavvia il nodo e revoca quello vecchio.
2. **Accendi le chiavi dirette in Bifrost** (http://localhost:9090, impostazioni del
   client, «Allow Direct API Keys»). Prima di questo passo una chiave salvata nel provider
   farebbe rifiutare le richieste: Bifrost userebbe la sua e il nodo risponderebbe
   `bifrost_direct_keys_disabled`.
3. **Salva le chiavi nei provider** dalla console: Provider › nome del provider ›
   Modifica › Credenziale. Una chiave salvata non si rilegge: il campo mostra `••••••••`
   con le ultime quattro cifre. Per provarla apri «Aggiungi deployment» nella pagina del
   provider: la console elenca i modelli chiedendoli al fornitore con quella chiave. Un
   errore sulla credenziale vuol dire chiave sbagliata; `direct_keys_disabled` vuol dire
   che il passo 2 manca, perché Bifrost ha usato una chiave sua. Con la chiave salvata
   l'elenco di OpenAI ha solo i nomi, quello di xAI è vuoto e il nome si scrive a mano
   ([regola 10](spec/bifrost.md#regole-per-ladattatore-bifrost)).
4. **Togli le chiavi da Bifrost.** Da qui un provider senza chiave salvata risponde
   `provider_not_configured` invece di usare una chiave condivisa.

Verificato il 2026-12-14 da zero sul PC: installazione in meno di due minuti, quasi tutti di
build; servizi attivi, nodo pronto su 9088, console su 9173 con login a token personale
attraverso Caddy, `local-chat` risponde e i consumi arrivano al ledger (costo 0 USD),
backup con permessi 600. Claude e OpenAI rispondono solo dopo aver inserito le chiavi in
Bifrost: prima il nodo inoltra l'errore di Bifrost (`failed to get config for provider`).
Con le chiavi inserite ma l'obbligo di chiavi virtuali ancora acceso, Bifrost risponde 401
`virtual_key_required` a ogni richiesta, anche con una chiave del fornitore valida.

Verificato il 2026-12-15: Claude Code (`claude-gw -p`, Claude Haiku 5.5) attraverso il
gateway risponde, e il costo registrato nel ledger coincide con quello che dichiara Claude
Code (0,0022 USD, quasi tutto scrittura in cache del suo prompt di sistema).
