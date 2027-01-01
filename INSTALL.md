# INSTALL.md

Guida per installare e gestire **LLM Enterprise Gateway** su un host Linux. È scritta per
un agente di coding (Claude Code, Codex o simili) che lavora per conto di una persona, e
va bene anche per una persona. Questo file è l'ingresso: leggi le pagine di
[docs/install/](docs/install/) solo quando ti servono
([ADR-0030](docs/adr/0030-installazione-eseguibile-da-un-agente.md)).

La guida viaggia con il rilascio: è `guida.tar.gz` fra i suoi allegati, con il checksum in
`SHA256SUMS`. Quella della versione X installa la X e aggiorna alla X.

## Cosa si installa

Un gateway LLM: un'unica API (Chat Completions, Messages, Responses, embeddings) davanti a
provider remoti (Anthropic, OpenAI, xAI, Google) e a modelli ospitati in casa (vLLM,
Ollama, LM Studio), con chiavi, limiti, consumi e audit. Sull'host girano in Docker:

- **Caddy**, l'unica porta pubblica, con il TLS;
- il **piano di controllo**, con l'Admin API e la console web;
- due **slot** per il nodo del gateway, ognuno con il suo Bifrost: gli aggiornamenti
  passano da uno all'altro senza perdere richieste;
- **PostgreSQL**, salvo un database esterno, e **Valkey** se lo si chiede.

Tutto si gestisce con il comando `lgw`, che installa, aggiorna, fa backup e chiama
l'Admin API ([lgw.md](docs/spec/lgw.md)).

## Le regole

1. **I segreti non entrano nella conversazione.** Non aprire, non stampare e non copiare
   i file di `~/lgw-input/`, che scrive la persona, né quelli di `$LGW_DIR/secrets/`, che
   scrive `lgw`. I comandi della guida li leggono da soli: tu passi solo il percorso.
2. **Mai un segreto nella riga di comando**, dove `ps` lo mostra a ogni utente
   dell'host: si passa sempre come file.
3. **Usa i comandi come sono scritti.** Ogni blocco della guida si può ripetere senza
   danni: i comandi di `lgw` lo garantiscono, e le creazioni con `lgw api` portano una
   `--idempotency-key`. Con `--json`, `lgw` stampa un solo oggetto JSON. Decidi in base a `error.code`, mai
   in base al testo.
4. **Se un passo non va come scritto**, apri [diagnosi.md](docs/install/diagnosi.md) e
   segui la riga del codice d'errore. Se il codice non c'è o il rimedio non basta,
   fermati e riporta alla persona comando, codice e messaggio.
5. **Fermati solo nei punti di sosta** qui sotto. Fuori da quelli non chiedere conferme e
   non improvvisare: niente file di configurazione modificati a mano, niente comandi
   inventati.

## I punti di sosta

Sono i soli momenti in cui ti fermi e chiedi alla persona.

| | Quando | Cosa chiedi |
| --- | --- | --- |
| **H1** | Prima di installare | L'host, l'URL pubblico, il DNS che punta all'host e il TLS: `acme`, `files` (certificato e chiave in due file) o `off` (dietro un altro proxy, o per una prova). L'email dell'amministratore |
| **H2** | Prima di aggiungere un provider | Quale provider e quali modelli. La chiave del provider, che la persona scrive in un file di `~/lgw-input/`: tu non la vedi |
| **H3** | Se si vuole il login nella console | La registrazione del client OIDC presso l'identity provider; il segreto del client in un file di `~/lgw-input/`. È facoltativa: senza, si entra con un token personale |
| **H4** | Prima di listini, budget, guardrail e server MCP | Prezzi, budget, regole sul contenuto e strumenti da dare agli agenti sono scelte di business: tu proponi, la persona conferma. La credenziale di un server MCP la scrive in un file di `~/lgw-input/` |
| **H5** | Prima di un'operazione irreversibile, o che tocca chi sta fuori | Ripristino di un backup, ritorno alla versione precedente, disinstallazione con i dati, cambio di URL pubblico o TLS. Questi comandi senza `--confirm` mostrano solo il piano: mostralo alla persona e ripeti con `--confirm` solo con il suo sì |
| **H6** | Prima di configurare una CLI di coding | Quale CLI, fra quelle installate e quelle consigliate. Installare una CLI è un'azione della persona |

## Come lavora la guida

- **Le scelte di H1** stanno in `~/lgw-guida/scelte.env`, che non contiene segreti. Ogni
  blocco di comandi lo rilegge, perché ogni comando può girare in una shell nuova.
- **Gli ID** che l'Admin API restituisce (organizzazione, progetto, provider...) finiscono
  in file di `~/lgw-guida/`, con `lgw api ... --field`, e i comandi dopo li rileggono.
- **I file della persona** stanno in `~/lgw-input/`, con permessi `600`. Ogni pagina dice
  quale file serve e come si chiama.
- Ogni blocco di comandi comincia con `. ~/lgw-guida/lgw.sh`, che rilegge le scelte e
  definisce `lgw`: prima dell'installazione il binario scaricato, dopo
  `$LGW_DIR/bin/lgw`, che punta sempre alla versione in esercizio.

## La mappa

| Pagina | Quando |
| --- | --- |
| [prerequisiti.md](docs/install/prerequisiti.md) | Prima di tutto: Linux amd64, Docker, compose, porte, spazio |
| [installazione.md](docs/install/installazione.md) | Scaricare `lgw`, controllare l'host e installare (H1) |
| [primo-avvio.md](docs/install/primo-avvio.md) | Subito dopo: amministratore, organizzazione e progetto, accesso alla console |
| [provider.md](docs/install/provider.md) | Collegare un provider remoto o un server in casa e offrire i suoi modelli (H2) |
| [chiavi-e-client.md](docs/install/chiavi-e-client.md) | Una chiave per un'applicazione e la prima richiesta |
| [cli.md](docs/install/cli.md) | Una CLI di coding attraverso il gateway, senza toccare la sua configurazione (H6) |
| [in-locale.md](docs/install/in-locale.md) | Il gateway sul computer della persona, con il suo Ollama: le risposte di H1 e H2 |
| [accesso.md](docs/install/accesso.md) | Login OIDC nella console (H3), persone dalla directory aziendale con SCIM, uscite e token personali |
| [listini-e-budget.md](docs/install/listini-e-budget.md) | Prezzi dei modelli e budget (H4) |
| [guardrail.md](docs/install/guardrail.md) | Regole sul contenuto: segnalare dati personali, tenerli in casa, bloccare segreti e strumenti (H4) |
| [versioni.md](docs/install/versioni.md) | Vedere che cosa è cambiato nella configurazione e annullare una modifica (H4) |
| [mcp.md](docs/install/mcp.md) | Gli strumenti di un server MCP attraverso il gateway, approvati uno per uno (H4) |
| [url-pubblico-e-tls.md](docs/install/url-pubblico-e-tls.md) | DNS, certificati, proxy davanti a Caddy; cambiare URL pubblico o TLS (H5) |
| [proxy-in-uscita.md](docs/install/proxy-in-uscita.md) | Una rete da cui si esce solo da un proxy aziendale (H1) |
| [aggiornamento.md](docs/install/aggiornamento.md) | Passare a una versione nuova, verificare con `lgw verify` che i modelli rispondano come prima, o tornare indietro (H5) |
| [backup-e-ripristino.md](docs/install/backup-e-ripristino.md) | Backup del database e ripristino (H5) |
| [diagnosi.md](docs/install/diagnosi.md) | Lo stato dell'installazione in un documento, con `lgw diagnose`, e ogni codice d'errore di `lgw`, con il rimedio |
| [disinstallazione.md](docs/install/disinstallazione.md) | Togliere tutto, con o senza i dati (H5) |

L'ordine per una installazione nuova è quello della tabella, fino a
[chiavi-e-client.md](docs/install/chiavi-e-client.md): a quel punto il gateway risponde.
Per una CLI di coding segue [cli.md](docs/install/cli.md). Le altre pagine si aprono
quando servono. Sul computer della persona, con Ollama, comincia da
[in-locale.md](docs/install/in-locale.md), che dice l'ordine.

## In ogni momento

Lo stato dell'installazione, con la versione e i servizi:

```sh
. ~/lgw-guida/lgw.sh
lgw status --json
```

Ogni servizio deve essere `running` e, se ha un controllo di prontezza, `ready: true`;
fanno eccezione il nodo e il Bifrost dello slot spento, `missing` o `stopped` (lo slot
acceso è `result.active_slot`). Un servizio appena avviato può restare `starting` fino a
mezzo minuto: Bifrost controlla la propria salute ogni 30 secondi. Ripeti dopo. Per i log di un servizio: `lgw logs <servizio> --lines 100`
([diagnosi.md](docs/install/diagnosi.md#i-log)). Quando qualcosa non va, lo stato intero,
con nodi, provider ed errori recenti, è in `lgw diagnose --json`
([diagnosi.md](docs/install/diagnosi.md#lo-stato-dellinstallazione)). Per controllare che ogni
modello risponda, e come la volta prima: `lgw verify --json`
([aggiornamento.md](docs/install/aggiornamento.md#verifica)).
