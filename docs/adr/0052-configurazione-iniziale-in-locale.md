# ADR-0052: Configurazione iniziale in locale, con Ollama e le CLI di coding

- **Stato:** Accettato, punto 2 superato dall'[ADR-0053](0053-ollama-sullo-stesso-computer-dal-loopback.md), nome dei lanciatori e cartella di Codex dall'[ADR-0065](0065-una-famiglia-di-lanciatori-con-i-modelli-del-gateway.md)
- **Data:** 2026-12-20 (accettato lo stesso giorno)
- **Decisori:** Michele Polo (scenario e scelte del 2026-12-20)

## Contesto

Michele ha descritto la configurazione iniziale che vuole:
1. un agente installa il gateway in locale, sul computer della persona;
2. controlla che ci sia Ollama;
3. guida la persona nella console con la sua utenza e, se serve, con un account Google;
4. collega l'Ollama locale come provider, con deployment e modelli già configurati;
5. propone una CLI di coding e la configura perché usi Ollama attraverso il gateway;
6. con Claude Code o Codex lascia intatta la configurazione della persona e prepara un
   comando dedicato, con i modelli Ollama già impostati;
7. consiglia le CLI che non sono legate a un fornitore: Aider, OpenCode, Pi, Continue.

Le sue scelte, lo stesso giorno:
- **utenza:** l'amministratore nasce con l'email della persona ed entra con un token
  personale, poi con Google se lo vuole;
- **configurazione delle CLI:** la scrive un comando di `lgw`, non blocchi della guida;
- **prove:** una sessione vera per ogni CLI aperta;
- **niente Continue**, che non è più mantenuto (sotto);
- **roadmap:** una sotto-fase 7.7, prima del rilascio che chiude la fase 7.

Cosa c'è già:
- `lgw install` funziona in locale, con URL `http://127.0.0.1:<porta>` e TLS `off`
  (provato nella VM, [roadmap](../roadmap.md));
- la prova del provider Ollama restituisce un `catalog`: per ogni modello strumenti,
  ragionamento, visione, contesto servito e massimo, più il contesto predefinito del server
  ([admin.yaml](../../spec/openapi/admin.yaml), `ProviderTestResult`). La guida però usa
  solo una lista di nomi scritta a mano;
- `/v1/models` dà a ogni modello il campo `gateway`, con capacità, finestra di contesto e
  uscita massima ([inference-api.md](../spec/inference-api.md)).

Cosa manca o va contro lo scenario:
- **Ollama sullo stesso computer non si raggiunge.** I modelli locali li chiama il nodo,
  con l'adattatore OpenAI-compatibile, non Bifrost. Il nodo gira in Docker, e il suo
  `127.0.0.1` non è quello dell'host. Ollama, poi, ascolta su `127.0.0.1:11434`.
- **Il contesto di Ollama si fissa solo dal suo lato.** Il predefinito dipende dalla
  memoria della GPU: 4k token sotto i 24 GiB, 32k fino a 48, 256k sopra. Il suo endpoint
  `/v1`, quello che usa il nodo, ignora `num_ctx`. Ollama consiglia almeno 64k per le CLI
  di coding ([docs.ollama.com/context-length](https://docs.ollama.com/context-length)).
- **La guida tocca la configurazione della persona.** [chiavi-e-client.md](../install/chiavi-e-client.md)
  le dice di scrivere la chiave in `~/.claude/settings.json` e il provider in
  `~/.codex/config.toml`. Così cambia anche il `claude` e il `codex` di tutti i giorni.
- **Claude Code ha due trappole.** Con `ANTHROPIC_BASE_URL` e senza credenziale, manda al
  gateway il token del login claude.ai. Poi l'`env` di un `settings.json`, della persona o
  del progetto, vince sulle variabili esportate dalla shell
  ([code.claude.com](https://code.claude.com/docs/en/env-vars#precedence)). Inoltre
  scarta dalla scoperta dei modelli i nomi senza «claude», e a un modello che non conosce
  dà un contesto di un milione di token.
- **Nessuna CLI aperta è configurata dalla guida**, e nessuna è provata con un modello
  Ollama.
- **Continue non è più mantenuto:** il repository è in sola lettura, la 2.0.0 è l'ultima
  versione, CLI compresa ([github.com/continuedev/continue](https://github.com/continuedev/continue)).

## Decisione

**La guida ha un percorso «in locale»: un agente installa il gateway sul computer della
persona, collega il suo Ollama con i modelli adatti a una CLI di coding e configura la CLI
che la persona sceglie, con `lgw client`. Il comando scrive un lanciatore e una
configurazione sue, e non apre mai i file della persona.**

### 1. Il percorso in locale

Una pagina nuova, `docs/install/in-locale.md`, fissa le risposte di H1 per questo caso e
rimanda alle pagine che già esistono:
- URL `http://127.0.0.1:<porta>`, TLS `off`, Caddy in ascolto solo su `127.0.0.1`;
- l'email dell'amministratore è quella della persona: è la sua utenza;
- prima di installare, l'agente controlla Ollama (`/api/version` e `/api/tags` su
  `127.0.0.1:11434`) e riporta versione e modelli. Senza Ollama, o senza un modello
  adatto, lo dice alla persona e si ferma lì: installarlo e scaricare i modelli sono
  azioni sue;
- l'accesso alla console resta quello di [primo-avvio.md](../install/primo-avvio.md),
  con il token personale. Google si configura dopo con [accesso.md](../install/accesso.md)
  (H3), solo se la persona lo vuole.

### 2. Ollama sullo stesso computer

- Il compose di `lgw` dà ai nodi il nome `host.docker.internal`, che punta all'host
  (`extra_hosts: host-gateway`). Il nome c'è sempre: senza un servizio in ascolto non apre
  niente.
- Ollama deve ascoltare su un indirizzo che i container raggiungono. Si cambia
  `OLLAMA_HOST` nel servizio systemd, con sudo: è un'azione della persona, dentro il
  punto di sosta H2. La guida presenta le due scelte e lascia decidere:
  - l'indirizzo del bridge di Docker: Ollama lo raggiungono solo i container, e le altre
    applicazioni della persona lo usano attraverso il gateway. Il bridge esiste solo con
    Docker avviato, e Ollama deve partire dopo: la 7.7 prova che regga a un riavvio, o
    toglie questa scelta;
  - `0.0.0.0`, con un firewall che lascia entrare solo le reti di Docker. Ollama non ha
    autenticazione: senza firewall è aperto a tutta la rete locale.
- `host.docker.internal` porta a un indirizzo privato: va nella lista degli indirizzi
  ammessi in uscita, come ogni server in casa
  ([provider.md](../install/provider.md#un-server-in-una-rete-privata)).
- La verifica è la prova del provider, che parte da un nodo: `unreachable` vuol dire che
  Ollama non ascolta dove serve.

### 3. I modelli dal catalogo

- La guida legge il `catalog` della prova e mostra alla persona, a H2, i modelli con
  `tools`, con il contesto servito e la dimensione. Gli altri non reggono una CLI di
  coding, e la guida li offre solo per la chat.
- Ogni modello scelto diventa un deployment con le capacità del catalogo e un modello
  logico con lo stesso nome. Il contesto predefinito del server, se la prova lo vede, va
  nel provider (`default_context_window`).
- Sotto i 64k token di contesto la guida propone di alzarlo: le CLI di coding mandano
  prompt lunghi, e Ollama tronca in silenzio quello che non entra. Si alza con
  `OLLAMA_CONTEXT_LENGTH` nel servizio di Ollama, e la memoria che occupa cresce con lui:
  è un'azione della persona, nello stesso punto di sosta di `OLLAMA_HOST`. Dopo, la prova
  del provider si ripete, e il catalogo mostra il contesto nuovo.

### 4. `lgw client`

`lgw client <cli>` configura una CLI di coding perché usi il gateway. Le CLI del primo
gruppo: `claude-code`, `codex`, `aider`, `opencode`, `pi`.

- **Ingressi:**
  - l'URL del gateway: quello dell'installazione se c'è, altrimenti `--url`;
  - un file con una chiave del gateway (`--key-file`, permessi `600`);
  - i modelli (`--model`, ripetibile): per default quelli di `/v1/models` che sanno fare
    chat e strumenti.
- **I modelli vengono da `/v1/models`**, con la sola chiave: basta il permesso di chi
  usa il gateway, non serve l'amministrazione. Così il comando funziona anche sul
  computer di uno sviluppatore che si collega a un gateway installato altrove.
- **Cosa scrive:**
  - un lanciatore, `<cli>-lgw`, in `~/.local/bin` (`--bin-dir` per cambiarlo);
  - la configurazione della CLI in `~/.config/lgw/clients/<cli>/`.
  Non scrive altrove, e non apre i file della persona. Un file che esiste e che non ha
  scritto lui lo lascia stare e si ferma con un errore.
- **La chiave non si copia.** Il lanciatore la legge dal file a ogni avvio e la passa alla
  CLI per la sola durata del processo. Dove la CLI sa leggere un file o un comando (OpenCode
  con `{file:...}`, Pi con `!comando`), la sua configurazione punta al file. La chiave
  non finisce mai in una riga di comando.
- **Ogni modello porta i suoi dati:** finestra di contesto, uscita massima, strumenti,
  ragionamento e immagini, presi da `gateway` di `/v1/models` e scritti nel formato della
  CLI. Così la CLI compatta il contesto in tempo e non chiede quello che il modello non sa
  fare.
- **Rieseguirlo è sicuro:** riscrive i suoi file, per esempio dopo aver aggiunto un
  modello. Con `--json` dice cosa ha scritto e il comando da lanciare.

Ogni lanciatore si rifiuta di partire se il file della chiave manca o è vuoto: senza
credenziale una CLI può ripiegare sul login del suo fornitore e mandarlo al gateway. Per
ogni CLI, come resta intatta la configurazione della persona:

| CLI | Lanciatore | Configurazione separata |
| --- | --- | --- |
| Claude Code | `claude-lgw` | Una cartella sua (`CLAUDE_CONFIG_DIR`), senza login né impostazioni della persona. Le variabili senza segreti stanno in un file passato con `--settings`, che vince anche sull'`env` del progetto: URL del gateway, `CLAUDE_CODE_USE_*` vuote, i modelli Ollama in ogni posto (principale, Opus, Sonnet, Haiku, sotto-agenti), il contesto (`CLAUDE_CODE_MAX_CONTEXT_TOKENS`) e l'uscita massima, ragionamento e traffico non essenziale spenti. La chiave va in `ANTHROPIC_AUTH_TOKEN`, che precede il login; `ANTHROPIC_API_KEY` si toglie. La scelta del modello passa da `ANTHROPIC_CUSTOM_MODEL_OPTION` e dal posto principale, perché la scoperta scarta i nomi Ollama |
| Codex | `codex-lgw` | Il provider `lgw`, il modello, il contesto e la soglia di compattazione sulla riga di comando (`-c`), sopra il `config.toml` della persona, che resta com'è con i suoi server MCP e il suo `AGENTS.md`. La chiave da `env_key`. `cli_auth_credentials_store="ephemeral"` impedisce di leggere il login ChatGPT salvato. Statistiche, controllo degli aggiornamenti e ricerca web spenti |
| Aider | `aider-lgw` | `--config` e file dei metadati suoi; URL e chiave nelle variabili `AIDER_OPENAI_API_*`, perché i `.env` di Aider sostituiscono le `OPENAI_*` dell'ambiente |
| OpenCode | `opencode-lgw` | Un file di configurazione suo, nel formato V2; la chiave con `{file:...}`; il server privato (`--standalone`), così non tocca quello condiviso della persona |
| Pi | `pi-lgw` | Una cartella dell'agente sua (`--agent-dir`), con `models.json` e la chiave da `!cat` |

Il prezzo della cartella separata, per Claude Code e Pi: le skill, i plugin, i server MCP
e le istruzioni globali della persona non ci sono. È il prezzo di un lanciatore che non
eredita niente che possa portare altrove una credenziale. Copiarli è una scelta sua.

I dettagli di ogni CLI cambiano con le sue versioni: [clients.md](../clients.md) dice con
quale versione è stato provato ogni lanciatore, e la sotto-fase 7.7 li fissa.

Anthropic non garantisce Claude Code con modelli che non sono Claude, e OpenAI lo stesso
per Codex: con i modelli Ollama passano dalla traduzione del gateway, e la qualità
dipende dal modello ([clients.md](../clients.md)).

Continue resta fuori: non è più mantenuto (scelta di Michele del 2026-12-20).

### 5. Il punto di sosta H6

Ai punti di sosta dell'[ADR-0030](0030-installazione-eseguibile-da-un-agente.md) se ne
aggiunge uno: **H6, prima di configurare una CLI sul computer della persona.** L'agente:
- elenca le CLI già installate (`command -v`);
- consiglia prima quelle aperte (Aider, OpenCode, Pi);
- spiega che con Claude Code e Codex i modelli Ollama passano dalla traduzione, e che la
  qualità dipende da quanto il modello sa usare i loro strumenti.

La persona sceglie. Installare una CLI che manca è un'azione sua.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Scrivere URL e chiave nei file della persona (`~/.claude/settings.json`, `~/.codex/config.toml`) | Cambia il comportamento del suo `claude` e del suo `codex` di tutti i giorni |
| Claude Code con la cartella della persona e le variabili del lanciatore | L'`env` del suo `settings.json` vince sulle variabili esportate; a ogni avvio un avviso con le due credenziali; cronologia e stato mescolati |
| Codex con un `CODEX_HOME` separato | Più isolato, ma perde i server MCP e l'`AGENTS.md` della persona; `-c` e l'archivio effimero delle credenziali bastano a non toccare il suo login |
| Il gateway chiede a Ollama il contesto (`num_ctx`) di ogni deployment | Il `/v1` di Ollama lo ignora: servirebbe un adattatore sull'API nativa. Si può fare dopo, con un ADR suo |
| Blocchi della guida per ogni CLI | Scelta di Michele: un comando è deterministico e si prova in CI, e l'agente non scrive JSON e TOML a mano |
| Leggere i modelli dall'Admin API | Serve il token di amministrazione. `/v1/models` basta e funziona anche per chi non amministra |
| Il gateway in `network_mode: host` | Rompe gli slot e la porta unica di Caddy |
| Ollama come servizio del compose di `lgw` | La persona ha già Ollama e i suoi modelli; la GPU nei container è un'altra installazione da gestire |
| Un login con password nella console | Scelta di Michele: l'utenza è l'amministratore con la sua email, con il token personale e Google |
| Continue fra le CLI provate | Non è più mantenuto; scelta di Michele |

## Conseguenze

- Più facile: una persona con Ollama ha in pochi minuti il gateway e la sua CLI, con
  consumi e limiti, senza toccare niente di quello che usava prima.
- Più difficile: `lgw client` deve seguire cinque CLI che cambiano spesso. Lo mitigano la
  versione provata scritta in [clients.md](../clients.md), i test sui file generati e
  una sessione vera per CLI a ogni rilascio che li cambia.
- Il nome `host.docker.internal` entra nel compose di ogni installazione: senza un
  servizio dell'host in ascolto non apre niente, e la lista degli indirizzi ammessi resta
  il controllo.
- Documenti da aggiornare:
  - `INSTALL.md` (H6, la pagina nuova nella mappa);
  - [docs/install/](../install/) (pagine `in-locale.md` e `cli.md`, provider con il
    catalogo, `chiavi-e-client.md` senza i file della persona);
  - [lgw.md](../spec/lgw.md) (`lgw client`);
  - [clients.md](../clients.md) (OpenCode, Pi, Continue tolta dagli esempi, Ollama con
    Claude Code e Codex);
  - [roadmap](../roadmap.md) (sotto-fase 7.7);
  - l'ADR-0030, solo nello stato.
