# ADR-0065: Una sola famiglia di lanciatori, con i modelli del gateway nel menu

- **Stato:** Accettato
- **Data:** 2027-01-01
- **Decisori:** Michele

Cambia l'[ADR-0052](0052-configurazione-iniziale-in-locale.md), che per il resto vale: il nome
dei lanciatori di `lgw client` e la cartella di Codex.

## Contesto

Per la stessa CLI esistevano due configurazioni:
- `claude-gw`, `codex-gw` e `aider-gw`, scritti a mano nel repository per il gateway quotidiano
  e copiati da `lgw-local`;
- `claude-lgw`, `codex-lgw` e gli altri, scritti da `lgw client` per chiunque.

Ogni correzione andava fatta due volte, e sul PC ce n'erano di tutti e due i tipi.

Inoltre le CLI mostravano i modelli del loro fornitore, non quelli del gateway:
- Codex, in `/model`, il catalogo di OpenAI che ha al suo interno;
- Claude Code, in `/model`, solo Opus, Sonnet, Haiku e Fable, anche quelli che il gateway non ha;
- Aider, in `/model` e `/models`, le centinaia di modelli che conosce litellm.

In Codex c'era un problema in più. Chi confermava la scelta con Invio la salvava in
`~/.codex/config.toml`, e cambiava anche il `codex` di tutti i giorni.

## Decisione

**Una sola famiglia, `<cli>-gw`, scritta da `lgw client`.** I lanciatori si chiamano `claude-gw`,
`codex-gw`, `aider-gw`, `opencode-gw` e `pi-gw`. Il repository non ne contiene più di suoi:
`lgw-local` chiama `lgw client` quando installa e quando aggiorna. Un lanciatore `<cli>-lgw`
scritto da una versione precedente viene tolto quando `lgw client` scrive quello nuovo.

**Nel menu della CLI ci sono i modelli del gateway, e solo quelli.**

| CLI | Come |
| --- | --- |
| Claude Code | `modelPicker` nelle impostazioni del lanciatore, con `replaceBuiltInOptions` (dalla 2.1.242) |
| Codex | `model_catalog_json`, un catalogo che sostituisce quello interno |
| Aider | Un aggancio Python (`sitecustomize.py`), caricato con `PYTHONPATH` per il solo processo di Aider: Aider non ha un'opzione |
| OpenCode, Pi | Già così: un solo provider, `lgw`. Da OpenCode 2 servono altre protezioni ([lgw.md](../spec/lgw.md#opencode-2-e-lapp-desktop)) |

**La scelta fatta nel menu resta nella cartella del lanciatore.**
- Codex riceve un `CODEX_HOME` suo, come Claude Code ha già il suo `CLAUDE_CONFIG_DIR`.
- Il modello di partenza vale finché la persona non ne salva un altro.

**Gli alias di Claude Code** (`opus`, `sonnet`, `haiku`, `fable`; `haiku` serve anche ai compiti in
secondo piano) seguono il modello di partenza:
- se è un Claude, ogni alias va al modello del gateway di quella famiglia;
- se non lo è, vanno tutti al modello di partenza. Così una sessione con un modello in casa non
  raggiunge da sola un modello a pagamento.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Tenere le due famiglie e correggerle entrambe | Scelta di Michele: una configurazione per CLI, scritta dall'installatore |
| Il nome `<cli>-lgw` per tutti | Scelta di Michele |
| Codex con la cartella della persona e solo il catalogo | La scelta nel menu cambierebbe il suo `codex` |
| La scoperta dei modelli di Claude Code (`CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY`) | Tiene solo i nomi che contengono `claude` o `anthropic` |
| Per Aider, svuotare l'elenco di litellm | litellm lo usa anche per decidere i parametri di una richiesta |
| Per Aider, un indirizzo nostro in `LITELLM_MODEL_COST_MAP_URL` | Il nodo dovrebbe servire senza chiave un formato di litellm |
| Istruzioni nostre nel catalogo di Codex | Cambierebbero il comportamento dei modelli. Il testo è quello che Codex dà già a un modello che non conosce: con e senza catalogo la richiesta è la stessa |

## Conseguenze

- Più facile: una correzione vale per tutti, e il PC usa ciò che usa chi installa.
- Codex perde ciò che la persona ha nel suo `~/.codex`: server MCP, `AGENTS.md` globale, skill e
  sessioni. È lo stesso prezzo che l'ADR-0052 accetta per Claude Code e Pi. L'`AGENTS.md` del
  progetto si legge come prima.
- L'elenco è quello del momento in cui gira `lgw client`: dopo un modello nuovo va rieseguito
  (sul PC, `lgw-local clients`).
- Claude Code ha un solo valore di contesto per tutti i modelli che non conosce: il più piccolo. I
  Claude tengono il loro.
- Il catalogo di Codex e l'aggancio di Aider dipendono da dettagli delle due CLI. Se Aider cambia
  i nomi interni, parte con il suo elenco e lo dice. Le versioni provate sono in
  [clients.md](../clients.md).
- `lgw` contiene le istruzioni di Codex (Apache-2.0), citate nelle note di terze parti.
- Il vecchio `aider-gw` si fermava davanti a qualunque `.env` del progetto, `lgw client` a nessuno.
  Ora si ferma davanti a quelli che impostano variabili capaci di eseguire comandi o di deviare le
  richieste ([lgw.md](../spec/lgw.md#aider-e-i-progetti)). Con un gateway sullo stesso computer
  `NO_PROXY` tiene comunque la chiave fuori da un proxy.
- Aggiornati: [lgw.md](../spec/lgw.md), [clients.md](../clients.md),
  [daily-use.md](../daily-use.md), la guida [cli.md](../install/cli.md), la documentazione della
  console.
