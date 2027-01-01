# Dashboard (Management Console)

Il prodotto si configura al 100% dalla dashboard web
([ADR-0006](adr/0006-admin-api-fonte-di-verita.md)). La console è un'app React +
TypeScript, client puro dell'[Admin API](spec/admin-api.md) e, per la chat,
dell'Inference API dei nodi: non ha logica di dominio propria e non parla mai con il
database o con Bifrost. Componenti, palette semantica, temi e
traduzioni seguono l'[ADR-0017](adr/0017-console-shadcn-palette-semantica.md); le regole
pratiche sono in [development.md](development.md#console).

## Aree

| Area | Cosa si gestisce | Chi può farlo |
| --- | --- | --- |
| Provider ed endpoint | Tipo di provider, URL base (anche Ollama, vLLM, LM Studio), credenziali, timeout, test di connessione, stato di salute | Admin di organizzazione |
| Server MCP | Server di strumenti con la loro credenziale, progetti che li usano, catalogo con l'approvazione di ogni elemento ([mcp.md](spec/mcp.md)) | Admin di organizzazione |
| Modelli e rotte | Modelli logici, deployment, pesi, fallback, prezzi per token, capacità (tool, vision, thinking, più risposte...), interruttori per modello logico come "consenti più risposte" e comportamento con strumenti a testo libero ("traduci" o "rifiuta") | Admin di organizzazione |
| Organizzazioni, progetti, chiavi | Creazione, budget e rate limit a cascata, modelli consentiti, emissione, rotazione e revoca delle chiavi | Admin di organizzazione e di progetto |
| Chat | Conversazioni con i modelli logici consentiti. Modello, ragionamento (spento o da basso a massimo), allegati e, con più progetti, progetto si scelgono dentro il riquadro del messaggio. Le risposte sono rese con mdlib-pure e le conversazioni restano nel browser ([ADR-0036](adr/0036-chat-nella-console.md)) | Admin e membri di progetto; non i viewer di progetto, l'auditor né il lettore |
| Endpoint e documentazione | Gli indirizzi da dare ai client, per caso d'uso, e le guide d'uso con l'URL del gateway negli esempi ([ADR-0033](adr/0033-endpoint-e-documentazione-nella-console.md)) | Tutti i ruoli |
| Utenti e accessi | Inviti, ruoli, IdP OIDC (Google), mappatura gruppi → ruoli, domini ammessi | Admin di organizzazione |
| Policy e logging | Regole di accesso, politica dei payload con ereditarietà e blocchi | Admin di organizzazione e di progetto |
| Osservabilità | Richieste del ledger per periodo e ID, ricevuta firmata da copiare, tentativi e tracce Jaeger per chi usa [il profilo locale](daily-use.md#osservabilità-locale) | Come Consumi, nel proprio perimetro |
| Consumi | Cruscotti per organizzazione, progetto, chiave, modello; esportazione | Tutti i ruoli, sul proprio perimetro |
| Audit | Ricerca su modifiche di configurazione, login, letture di payload; esportazione | Admin e auditor |
| Versioni | Storico, confronto, ritorno a una versione, esportazione | Admin di organizzazione |

## Comportamenti trasversali

- **Organizzazione e progetto `default` nascosti** finché sono gli unici: chi installa per
  un solo team non vede la gerarchia.
- **Anteprima dell'effetto:** prima di salvare un limite o una politica, la console mostra
  l'impostazione effettiva risultante sui livelli sottostanti.
- **Campi bloccati** dall'organizzazione appaiono in sola lettura con il motivo.
- **Chiavi mostrate una volta sola** alla creazione; poi solo prefisso e ultimi caratteri.
  Accanto alla chiave appena creata ci sono gli indirizzi per Claude Code, Codex e i client
  OpenAI-compatibili, mai blocchi di configurazione con la chiave dentro.
- **Ogni salvataggio** mostra la nuova versione e il tempo di propagazione ai nodi attivi,
  quelli che hanno chiesto la configurazione negli ultimi 90 secondi.

## Bifrost è invisibile

Quando un admin aggiunge o modifica un provider, Bifrost non riceve nulla: gira senza
stato, con un file di configurazione fisso e senza chiavi
([ADR-0034](adr/0034-bifrost-configurato-da-file-senza-chiavi-e-senza-registro.md)). Le
credenziali stanno nel database cifrate e arrivano ai nodi nello snapshot, cifrate per
ogni nodo; il nodo le aggiunge a ogni chiamata
([ADR-0032](adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md)). Se Bifrost viene
sostituito, la dashboard non cambia.

## Primo avvio

Procedura guidata protetta da un token monouso, stampato nei log del piano di controllo o
scritto nel file indicato da `GATEWAY_SETUP_TOKEN_FILE`: crea il primo amministratore.
`lgw install` fa lo stesso passo con l'Admin API (`POST /admin/v1/setup`). Dettagli in
[spec/configuration.md](spec/configuration.md#primo-avvio).

La procedura ha tre passi: token di setup, amministratore e nome dell'organizzazione,
primo token di accesso personale mostrato una volta sola. L'Admin API accetta già nel setup
un identity provider; la console lo fa aggiungere dopo, dalla pagina «Utenti e accessi».

## Accesso

La pagina di accesso mostra un pulsante «Accedi con …» per ogni identity provider attivo,
con il nome dell'organizzazione quando sono di più organizzazioni
([ADR-0022](adr/0022-login-oidc-e-sessione-della-console.md)). Dopo il login la console usa
il cookie di sessione e non tiene nessun token. Sotto, ripiegato, resta l'accesso con un
token di accesso personale: per default resta solo nella scheda, su richiesta anche sul
dispositivo ([ADR-0021](adr/0021-accesso-console-con-token-personale.md)). Una sessione o un
token scaduti o revocati riportano alla pagina di accesso, con il motivo se il login è
fallito.

Il menu mostra solo le pagine del ruolo: un auditor vede audit, modelli, chiavi e consumi in
sola lettura, non provider, utenti e installazione.

## Stato nel primo rilascio

| Area | Stato |
| --- | --- |
| Panoramica | Primi passi, conteggi, nodi aggiornati, ultime versioni della configurazione |
| Provider ed endpoint | Fatto: «Dove gira il server» nel modulo dei provider ospitati in casa (in casa o gestito da terzi; per `openai_compatible` senza un valore iniziale, va scelto) e nella loro pagina; «Esecuzione remota» nel modulo del deployment, accesa da sola quando il modello scelto dall'elenco del server gira altrove, come i modelli cloud di Ollama, e segnalata nell'elenco dei deployment ([ADR-0039](adr/0039-modelli-ospitati-in-casa.md)); numero di deployment per provider (segnalato se manca, con il collegamento alla pagina del provider), creazione che porta alla pagina del provider per il primo deployment, modelli letti dal server o da Bifrost nel modulo del deployment; stato di salute calcolato dal ledger sugli ultimi 15 minuti ([ADR-0028](adr/0028-salute-dei-provider-dal-ledger.md)): nell'elenco con i tentativi e i fallimenti sotto lo stato e una barra di 24 blocchi, uno per ora del giorno passato, colorati con le stesse regole applicate ai tentativi di quell'ora (tooltip con orario, stato e numeri); un'ora senza chiamate ha il riempimento grigio e il bordo verde, perché non ha visto errori, nella pagina del provider con l'ultimo fallimento e l'ultima risposta riuscita, nella panoramica con i provider che hanno problemi. Dopo un guasto il provider resta «Degradato» finché i fallimenti non escono dalla finestra: un incidente recente resta visibile anche quando il provider risponde di nuovo |
| Modelli e rotte | Deployment con capacità (anche embedding); modelli logici con strategia a priorità, fallback, progetti e avvisi di configurazione, nell'elenco e nel modulo di modifica: bersaglio spento o sparito, «più risposte» senza un bersaglio che le supporti, bersagli di embedding con un modello diverso dal primo, che non servirebbero mai un embedding ([regola 2](spec/canonical-model.md#embedding)); listini prezzi (solo admin di organizzazione) con stato in vigore, futuro o superato e copia da un listino esistente; nella pagina del provider la matrice delle prove di capacità, con le capacità dichiarate accanto agli esiti, le smentite, «Applica» e il lancio con la stima del costo ([spec](spec/capability-tests.md#la-matrice)) |
| Server MCP | Elenco con lo stato del catalogo e gli elementi da approvare; modulo con indirizzo, credenziale (mai riletta), progetti e durata massima delle chiamate; pagina del server con lettura del catalogo su richiesta, definizione di ogni elemento con i caratteri invisibili segnalati, differenze riga per riga quando cambia, approvazione e rifiuto di uno o più elementi insieme. L'approvazione vale per la definizione mostrata a schermo. Chiamate in Osservabilità e numeri in Consumi; limite di chiamate accanto agli altri |
| Organizzazioni, progetti, chiavi | Fatto, con la valuta dell'organizzazione; budget e rate limit su organizzazione (scheda), progetto e chiave (menu della riga) con anteprima prima di salvare; limiti effettivi di una chiave con la spesa del periodo per ogni budget |
| Utenti e accessi | Identity provider (Google o OIDC generico) con URL di reindirizzamento da copiare, mappature di gruppo, membri con ruoli di organizzazione e di progetto e permesso di lettore di payload (segnalato nella tabella), disattivazione di chi esce con le chiavi che restano attive, directory aziendale ([SCIM](spec/scim.md)) con indirizzo e token da copiare, ultimo uso, associazioni dei gruppi e avviso se tutti gli admin vengono da lì, inviti, sessioni aperte con il pulsante per chiuderle; domini email per organizzazione e nomina di un suo admin (admin di installazione); pagina Account con metodo di accesso, sessioni proprie e token personali |
| Osservabilità | Richieste del ledger per periodo e ID, ricevuta firmata da copiare, tentativi e tracce Jaeger per chi usa [il profilo locale](daily-use.md#osservabilità-locale) |
| Consumi | Periodo, progetto, modello, raggruppamento e misura (costo, token, richieste); totali, grafico a barre impilate dei cinque gruppi maggiori, tabella per gruppo, esportazione CSV; giorni in UTC |
| Guardrail | Regole sul contenuto ([specifica](spec/guardrails.md)) nel riquadro dell'organizzazione e nei menu di progetti e chiavi, con quelle ereditate in sola lettura e l'errore accanto alla regola; nei limiti effettivi di una chiave tutte quelle in vigore, con il livello; in Osservabilità, per ogni richiesta, le regole scattate e quello che non hanno letto |
| Policy e logging | Politica di logging nel riquadro dell'organizzazione e nei menu di progetti e chiavi, con anteprima; «Richieste registrate» nella pagina Consumi per i lettori di payload; una risposta di embedding si mostra senza vettori, con la nota «vettori omessi», e quella di uno stream come JSON con la nota «ricomposta dallo stream». Pagina Policy: elenco, editor CodeMirror con evidenziazione di Cedar, modelli pronti e validazione mentre si scrive, pannello «Prova» che simula una richiesta destinazione per destinazione |
| Chat | Fatto (2026-12-18): conversazioni con i modelli logici consentiti, chiamando i nodi con un token di breve durata ([ADR-0036](adr/0036-chat-nella-console.md)) |
| Audit | Ricerca con filtri, dal più recente; esportazione più avanti |
| Versioni | Elenco, confronto fra due versioni con ogni campo prima e dopo e i nomi accanto agli id, download in JSON. Il ritorno è una pagina a parte: mostra il piano, con in testa problemi e protezioni che cambiano, e si conferma con un motivo, spuntando di aver visto le protezioni; poi si apre il confronto con la versione di prima e si segue la propagazione ([ADR-0066](adr/0066-versioni-confronto-e-rollback.md)) |
| Installazione | URL del gateway per i client, proxy fidati davanti al piano di controllo e intestazione con l'indirizzo del client ([ADR-0040](adr/0040-ip-del-client-e-limiti-sul-login.md), [ADR-0041](adr/0041-intestazione-dell-indirizzo-del-client.md)), destinazioni interne consentite, nodi, con la richiesta di una chiave nuova per le ricevute, chiavi delle [ricevute firmate](spec/admin-api.md#chiavi-delle-ricevute) con l'indirizzo dell'elenco pubblico e la revoca, limite senza contatto dei nodi, mesi di conservazione del ledger (con conferma se si riducono), chiave pubblica degli snapshot (solo admin di installazione) |
| Endpoint | Fatto (2026-12-17): URL del gateway e intestazioni di autenticazione, poi un riquadro per caso d'uso (Claude Code e SDK Anthropic, Codex e Responses, CLI e SDK OpenAI-compatibili, Embeddings, Modelli, server MCP) con l'indirizzo da configurare nel client, gli endpoint scritti per intero e ognuno con il suo pulsante per copiarlo, i collegamenti alle guide. I percorsi sono controllati alla compilazione contro [inference.yaml](../spec/openapi/inference.yaml). Senza URL impostato, gli indirizzi mostrano un segnaposto e un avviso dice chi lo imposta |
| Documentazione | Fatto (2026-12-17): icona del libro in alto a destra. Guide in italiano e inglese (introduzione, Claude Code, Codex, CLI e SDK OpenAI-compatibili, SDK Anthropic, server MCP, modelli, chiavi e limiti, vincoli e ricevuta, ricevute firmate) scritte in Markdown in `console/src/docs`, mostrate con [mdlib-pure](https://github.com/MichelePolo/mdlib-pure) come elementi React, con l'URL del gateway negli esempi, un pulsante per copiare ogni blocco di codice e l'indice della pagina. Si caricano con la pagina, in un chunk a parte |

Design system, build, routing e lingue sono decisi ([ADR-0017](adr/0017-console-shadcn-palette-semantica.md),
[development.md](development.md#console)): shadcn/ui, Vite, React Router, italiano e inglese.

**Come si serve.** La console compilata sta dentro il binario del `control-plane`, che la
serve dallo stesso indirizzo dell'Admin API
([ADR-0037](adr/0037-console-servita-dal-control-plane.md)): console e API sono sempre della
stessa versione. Ogni percorso che non è un'API riceve il suo file o, per le pagine come
`/chat`, `index.html`; un percorso sconosciuto sotto `/admin` o `/distribution` riceve il
`404` delle API. I file con l'hash nel nome restano nella cache del browser, `index.html`
no. Le risposte portano la Content-Security-Policy e le altre intestazioni descritte in
[security.md](security.md#console-nel-browser). Il TLS lo fa il reverse proxy davanti al
piano di controllo; il Caddy dell'installazione non comprime le risposte.
