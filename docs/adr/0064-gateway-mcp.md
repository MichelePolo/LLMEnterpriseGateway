# ADR-0064: Gateway MCP: server registrati, catalogo approvato

- **Stato:** Accettato
- **Data:** 2026-12-31 (accettato lo stesso giorno)
- **Decisori:** Michele Polo (scelte del 2026-12-31: un indirizzo per server; catalogo
  approvato; una credenziale per server registrato; solo HTTP, protocollo nuovo e vecchio;
  strumenti, risorse e prompt; chiamate contate senza costo; gli stessi guardrail dei
  modelli); dettagli proposti dall'agente

## Contesto

Gli agenti usano strumenti attraverso MCP (Model Context Protocol). Oggi ogni persona
configura i server nella sua CLI, con le sue credenziali, e nessuno sa chi ha chiamato che
cosa. È il problema che i modelli avevano prima del gateway.

I fatti che limitano le scelte:

- **Il protocollo è appena cambiato.** La versione 2026-07-28 non ha più sessioni né
  `initialize`: ogni richiesta porta con sé versione e capacità. Le versioni prima
  cominciano con `initialize` e possono avere una sessione.
- **Le due CLI non parlano la stessa versione.** Provato il 2026-12-31 con un server finto:
  Claude Code 2.1.358 prova quella nuova e ripiega sulla 2025-11-25; Codex 0.180 parla solo la
  vecchia (chiede 2025-06-18), e funziona anche se il server non gli assegna una sessione.
- **Le descrizioni sono testo che il modello legge.** Un server può cambiarle dopo che
  qualcuno le ha controllate e metterci istruzioni. La specifica dice di non fidarsi nemmeno
  delle annotazioni, come «sola lettura».
- **La chiave del client non va girata al server:** la specifica lo vieta.
- **Lo schema delle policy vale per tutte le azioni.** Provato: se si aggiungono gli strumenti
  allo schema Cedar, una policy già salvata come
  `forbid(principal, action, resource) when { resource.provider == "openai" }` non è più
  valida. Una policy non valida oggi esce dallo snapshot: l'aggiornamento spegnerebbe un
  divieto.

## Decisione

**Un admin registra un server MCP, approva gli elementi che offre e lo assegna ai progetti. Il
nodo lo espone su `/mcp/{nome}` con la chiave del gateway: mostra solo le definizioni
approvate, chiama il server con la credenziale registrata e annota ogni chiamata, senza
contenuti.**

### 1. Il server registrato

Risorsa `.../mcp-servers` dell'organizzazione, con i permessi dei provider.

| Campo | Contenuto |
| --- | --- |
| `name` | Unico nell'organizzazione, minuscole, cifre, `-` e `_`, senza `__`. Sta nell'indirizzo |
| `url` | L'indirizzo del server |
| `credential` | Un token `Bearer` o il valore di un header scelto. Si scrive e non si rilegge |
| `on_premises` | Vero se il server è in casa: lo usano `local` e le policy |
| `projects` | I progetti che lo usano, o tutti. **All'inizio nessuno** |
| `elicitation` | Se il server può fare domande alla persona. **All'inizio no** |
| `timeout` | 60 secondi, fino a 10 minuti |

La credenziale viaggia come quelle dei provider, cifrata per ogni nodo
([ADR-0032](0032-credenziali-dei-provider-iniettate-dal-nodo.md)). Due team con accessi diversi registrano
il server due volte, con due nomi.

**Fuori da questa fase:** i server locali su stdio, il vecchio trasporto HTTP+SSE e i server
che accettano solo l'accesso OAuth della persona.

### 2. Il catalogo

La lettura del server la fa un nodo, sulla strada delle prove di connessione
([ADR-0035](0035-prova-di-connessione-eseguita-da-un-nodo.md)): quando l'admin la chiede e una
volta al giorno. Il piano di controllo confronta quello che ha letto con quello approvato.

| Stato | Che cosa vede il client |
| --- | --- |
| Nuovo | Niente, finché non è approvato |
| Approvato | La definizione approvata |
| Cambiato | Ancora la definizione approvata; la console mostra le differenze |
| Sparito | Ancora la definizione approvata; la chiamata riceve l'errore del server |

- **Si approva la definizione intera:** nome, descrizione, schema degli argomenti, annotazioni.
  Anche le istruzioni generali del server sono testo per il modello, e si approvano. Le icone
  si tolgono: il client le scaricherebbe da un indirizzo scelto dal server.
- **Nello snapshot va solo l'approvato.** Gli elenchi li risponde il nodo senza chiamare il
  server, sempre nello stesso ordine.
- **Limiti:** 200 elementi e 512 KiB per server, 64 KiB per definizione.
- **Risorse.** Si approva un indirizzo fisso o un modello di indirizzo
  (`file:///docs/{nome}`). Si legge solo un indirizzo approvato o che corrisponde a un modello
  approvato. `{x}` vale un solo segmento, `{+x}` più segmenti; i modelli con altri operatori
  non si possono approvare. Un indirizzo con segmenti `..`, anche codificati, è rifiutato.
- **Prompt.** Si approvano nome, descrizione e argomenti. Il testo arriva dal server a ogni
  richiesta, come il risultato di uno strumento.

**Che cosa non garantisce.** Si approva quello che il server dichiara, non quello che fa: uno
strumento può cambiare comportamento con la stessa descrizione. Risultati, risorse e testi dei
prompt restano non fidati.

### 3. Chi vede e chi chiama

Tre controlli, ognuno può solo togliere:

1. il server è assegnato al progetto della chiave;
2. l'elemento è approvato;
3. nessuna policy Cedar lo vieta. Azioni nuove `call_tool`, `read_resource`, `get_prompt`;
   risorse `McpTool`, `McpResource`, `McpPrompt`, ognuna dentro un `McpServer`, con nome (o
   indirizzo), server e `local`.

**Quello che non si può chiamare non compare nell'elenco.** Chiamarlo dà la stessa risposta di
un nome che non esiste. L'unica differenza è per i modelli di indirizzo: una regola
sull'indirizzo si valuta alla lettura, quando si conosce quello vero.

**Le policy già scritte restano valide.** Ogni regola si controlla prima con lo schema
completo, poi con la sola parte dei modelli. Se passa solo la seconda, vale solo per i
modelli, e l'Admin API lo dice. Una regola che passa entrambe, come
`forbid(principal == ..., action, resource)`, da adesso ferma anche gli strumenti.

### 4. Verso il client

`POST /mcp/{nome}` sul nodo, con la stessa autenticazione degli altri endpoint.

- **Protocollo nuovo e vecchio sullo stesso indirizzo.** Con `initialize` il nodo risponde
  nella versione vecchia e **non assegna mai una sessione**: resta senza stato. `GET` e
  `DELETE` danno `405`.
- Header e corpo devono dire la stessa cosa, come chiede la specifica. Una richiesta con
  `Origin` è rifiutata: qui non chiamano i browser, nemmeno la chat della console.
- **Metodi serviti:** `server/discover`, `initialize`, `ping`, i quattro elenchi, `tools/call`,
  `resources/read`, `prompts/get`. Completamento degli argomenti, iscrizioni, task, roots,
  sampling e logging non si dichiarano e non si servono.
- **Avanzamento.** Durante una chiamata lunga il nodo gira le notifiche di avanzamento. Se il
  client chiude la connessione, la chiamata al server si annulla.
- **Domande alla persona.** Passano solo se `elicitation` è acceso e client e server parlano la
  versione nuova, dove domanda e risposta sono due richieste separate e il nodo non deve
  ricordare niente.

**Errori.** Se `tools/call` si ferma per un guardrail, un limite o un guasto del server, la
risposta è un risultato con `isError` e un testo leggibile: così il modello lo legge e la
sessione continua. Per risorse e prompt è un errore del protocollo. Una chiave non valida
riceve `401`.

### 5. Verso il server

- **Con le regole di uscita** dell'[ADR-0038](0038-controlli-di-rete-a-ogni-connessione.md), a
  ogni connessione, e senza seguire i redirect.
- **Parte solo quello che serve:** gli argomenti, i campi del protocollo e la credenziale del
  server. Mai la chiave, gli altri header o l'identità di chi chiama. Di un errore di accesso
  del server il client sa solo che la credenziale registrata non è accettata.
- **Il protocollo lo dice la lettura del catalogo.** Se il server non lo accetta più, il nodo lo
  negozia di nuovo.
- **Sessioni dei server vecchi.** Il nodo le tiene in memoria, come connessioni: una per server
  e per chiave del gateway, perché due chiavi non si vedano lo stato a vicenda. Si chiudono dopo
  10 minuti senza chiamate. Se una si perde, il nodo la riapre.
- **Nessun nuovo tentativo:** la chiamata può aver già avuto effetto. Fa eccezione la sessione
  scaduta, che il server rifiuta prima di eseguire.
- Una richiesta del server al client, nelle versioni vecchie, riceve un errore. Un risultato
  oltre 5 MiB diventa un errore.

### 6. Guardrail

Valgono le regole dell'[ADR-0063](0063-guardrail-sul-contenuto.md), senza riscriverle:

- **`request`** legge gli argomenti prima che escano;
- **`response`** legge risultati, risorse e testi dei prompt prima che tornino. Il risultato
  arriva intero, quindi un blocco non lascia passare niente;
- **`local`** ammette solo i server con `on_premises`;
- **`tools`** confronta il nome `mcp__{server}__{strumento}`, quello che usano le CLI, e vale
  sulla chiamata qualunque sia il suo `on`. Uno strumento che la regola ferma sempre non
  compare nell'elenco. Un elenco `allow` senza nomi MCP li esclude tutti.

Se la persona dà al server un altro nome nella sua CLI, la regola non riconosce più lo
strumento nelle richieste al modello, ma lo riconosce qui.

### 7. Consumo

- **Limite:** una metrica nuova, `mcp_calls`, su organizzazione, progetto e chiave, contata
  all'ammissione ([ADR-0042](0042-richieste-contate-nello-store-all-ammissione.md)). Non tocca
  `requests` né i budget. Gli elenchi non si contano. Una chiamata bloccata da un guardrail non
  consuma quota.
- **Evento** di tipo nuovo, uno per chiamata, anche rifiutata: chiave, server, elemento, esito,
  durata, dimensioni, regole scattate. Il ledger lo tiene in una tabella sua.
- **Mai argomenti o risultati,** nemmeno se la politica di logging conserva i payload dei
  modelli. Di una risorsa si scrive il modello di indirizzo, non l'indirizzo letto. Di un nome
  fuori dal catalogo si scrive solo che era sconosciuto: può contenere qualunque cosa.
- **Audit:** ogni modifica del server e ogni approvazione, con chi l'ha fatta.
- **Nessuna ricevuta** in questa fase: il suo formato parla di modelli.

### 8. Codice

Una crate nostra per il protocollo, usata dal nodo e dalla lettura del catalogo. Il gateway non
esegue strumenti e non interpreta i risultati: gli servono tre chiamate e quattro elenchi. Il
modello canonico e la SPI non cambiano, perché MCP non è un dialetto dei modelli.

Lo snapshot passa alla 0.13. Un nodo ancora alla 0.12 lo rifiuta e continua con quello che ha
([ADR-0031](0031-compatibilita-snapshot-ed-eta-massima.md)).

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Un solo indirizzo con tutti gli strumenti | I nomi andrebbero cambiati per non scontrarsi, e ogni client caricherebbe tutto |
| Mostrare gli elenchi del server così come sono | Uno strumento nuovo, o una descrizione cambiata, arriverebbe al modello senza che nessuno l'abbia letta |
| Togliere uno strumento appena la definizione cambia | Un server che ritocca una descrizione fermerebbe il lavoro di tutti. La definizione approvata resta quella mostrata |
| La credenziale di ogni persona | Le chiavi sono dei progetti, non delle persone ([ADR-0004](0004-tenancy-org-progetto-chiave.md)). Servirebbero accessi OAuth e un archivio di token per persona |
| Server stdio avviati dal nodo | Il nodo eseguirebbe programmi scelti da un admin |
| Solo il protocollo nuovo | Codex non funzionerebbe |
| Una sessione per nodo, comune a tutti | Lo stato di un progetto potrebbe finire in un altro |
| Un prezzo per chiamata | Un listino da tenere a mano per ogni strumento, senza un prezzo pubblico da cui partire |
| L'SDK ufficiale in Rust (`rmcp`) | Copre client e server completi. Qui conta controllare ogni byte che passa e ogni connessione. Resta utile come controparte nelle prove |
| Scrivere le azioni nuove nello schema Cedar e basta | Policy valide oggi uscirebbero dallo snapshot |

## Conseguenze

- Claude Code e Codex usano gli stessi server con una sola chiave, e la credenziale del server
  non sta su nessun PC.
- **Il gateway governa solo quello che ci passa.** Chi configura un server direttamente nella
  sua CLI lo aggira. La guida mostra come limitarlo con le impostazioni gestite delle CLI.
- **Approvare è un lavoro.** Un server che cambia spesso va seguito, e le risorse che nascono di
  continuo si usano solo con un modello di indirizzo.
- **Un server vecchio che tiene lavoro nella sessione** può perderlo: se il nodo riparte o se il
  bilanciatore cambia nodo. La console mostra quali server usano sessioni.
- La prompt injection nei risultati resta possibile. Catalogo, policy e guardrail riducono che
  cosa può fare, non la riconoscono.
- **Criterio di uscita** ([roadmap](../roadmap.md#fase-93-gateway-mcp-fatta)): Claude Code e Codex usano
  lo strumento di un server MCP con la loro chiave e senza vedere la credenziale. Uno strumento
  vietato non compare e non si può chiamare. Ogni chiamata è nel ledger.
- **Da aggiornare prima del codice:** una specifica nuova `mcp.md`, `configuration.md` con lo
  snapshot 0.13, `admin-api.md` e `inference-api.md` con gli OpenAPI, lo schema Cedar 0.3, lo
  schema del nuovo evento, `guardrails.md`. Con il codice: `security.md`, `extensibility.md`,
  `vision.md`, `clients.md`, `dashboard`, la guida, il glossario e le domande aperte (OAuth verso
  i server, ricevute per gli strumenti).
