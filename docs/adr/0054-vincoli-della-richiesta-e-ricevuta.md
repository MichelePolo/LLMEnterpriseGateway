# ADR-0054: Vincoli dichiarati dall'applicazione e ricevuta di ogni richiesta

- **Stato:** Accettato
- **Data:** 2026-12-23 (accettato il 2026-12-24)
- **Decisori:** Michele Polo (direzione della fase 8 del 2026-12-23, accettazione con «Procedi» del 2026-12-24)

## Contesto

La fase 8 vuole un gateway che si possa verificare, non solo uno che instrada e conta:
un'applicazione deve poter dimostrare dove sono andati i suoi dati e che cosa il gateway
ha cambiato nella richiesta. Oggi non può, per quattro motivi.

- **Le regole le scrive solo l'admin.** Le policy Cedar tolgono destinazioni dal piano
  ([ADR-0026](0026-policy-cedar-sulle-destinazioni.md)), anche in base alla località con
  `resource.local` ([ADR-0039](0039-modelli-ospitati-in-casa.md)). Ma la natura dei dati
  la conosce l'applicazione, richiesta per richiesta: la stessa applicazione può riassumere
  un documento pubblico e poi una cartella clinica. Oggi, per separare i due casi, servono
  due chiavi in due progetti con policy diverse, e l'applicazione deve scegliere quella
  giusta.
- **L'applicazione non sa dove è andata la richiesta.** `x-gateway-deployment` è spento di
  default e dice solo l'ultimo deployment. `x-gateway-translated` dice solo se c'è stata
  una traduzione. Un tentativo fallito verso un provider remoto ha ricevuto il prompt lo
  stesso, ma il client non lo vede.
- **Gli adattamenti restano nel nodo.** Il modello canonico promette gli avvisi «in
  `warnings` e header» ([canonical-model.md](../spec/canonical-model.md)), ma nessun header
  è definito. Il nodo scrive gli avvisi nel proprio log e il client non li riceve: un
  parametro scartato, per esempio `temperature` verso un modello che non lo accetta, passa
  in silenzio.
- **L'applicazione non ha un'anteprima.** Il simulatore della pagina Policy (ADR-0026,
  punto 7) è per l'admin: chiede un ruolo della console e non considera capacità e
  adattamenti.

Una prova reale con un'applicazione di Michele mostra dove sta il confine. La policy
vietava le destinazioni esterne e il gateway si è fermato, come doveva. Il dato è uscito
per un'altra strada: l'applicazione ha ripiegato sul provider, chiamandolo direttamente.
Quella strada la copre la prova di confinamento
([ADR-0055](0055-prova-di-confinamento.md)). Questo ADR copre quello che passa dal
gateway.

## Decisione

**L'applicazione dichiara i vincoli di una richiesta in un header. I vincoli possono solo
restringere quello che l'admin permette. Ogni risposta porta una ricevuta con quello che
il gateway ha fatto, e un'anteprima mostra il piano senza chiamare provider.**

### 1. Vincoli: `x-gateway-constraints`

È un header della richiesta, valido su tutti gli endpoint d'inferenza e in tutti i
dialetti. Si scrive come dizionario di [RFC 9651](https://www.rfc-editor.org/rfc/rfc9651)
(Structured Field Values). Gli SDK lo mandano con le loro opzioni per gli header
aggiuntivi, senza toccare il corpo.

| Chiave | Valore | Effetto |
| --- | --- | --- |
| `local` | booleano | Solo destinazioni ospitate in casa, con la regola di `resource.local` dell'ADR-0039 |
| `families` | lista di token, per esempio `(anthropic openai)` | Solo destinazioni di queste famiglie di provider |
| `fallback` | booleano | Con `?0`, solo la prima destinazione ammessa del piano: niente fallback |
| `mode` | token: `compatible`, `strict` o `native` | Quanto il gateway può adattare la richiesta ([punto 2](#2-modalità)) |

Un esempio è `x-gateway-constraints: local, mode=strict`. In RFC 9651 una chiave senza
valore vale vero.

Le regole:

- **Solo restrittivi.** I vincoli valgono dopo i filtri di capacità e le policy Cedar, come
  un filtro in più sul piano: tolgono destinazioni e non ne aggiungono mai. È la regola
  dell'ereditarietà del logging (invariante 7).
- **Un errore chiude, non apre.** Un header illeggibile, una chiave sconosciuta o un valore
  fuori elenco danno `400` con codice `constraints_invalid`, prima di ogni altro controllo.
  Un errore di battitura come `locale` non deve diventare «nessun vincolo».
- **Se il piano resta vuoto.** Se dopo i vincoli non resta nessuna destinazione, la
  richiesta riceve `400` con:
  - il codice `constraints_unsatisfiable` (categoria `invalid_request`);
  - `x-should-retry: false` nel dialetto Anthropic;
  - un messaggio che dice quali vincoli hanno tolto destinazioni.

  Se invece restano destinazioni ma falliscono tutte, vale l'errore di oggi, `502` o
  `503`. Il vincolo resta in piedi: nessun fallback esce dal perimetro.
- **Mai al provider.** Gli header `x-gateway-*` non si inoltrano, nemmeno in inoltro fedele,
  che passa solo `anthropic-version` e `anthropic-beta`.
- **Nel modello canonico.** I vincoli entrano in `ClientContext` come campo facoltativo
  `constraints`. Se il campo manca, non c'è nessun vincolo: è il comportamento di oggi.

### 2. Modalità

| Modalità | Cosa può fare il gateway |
| --- | --- |
| `compatible` (default, come oggi) | Tradurre fra dialetti, scartare parametri e approssimare funzioni, con un avviso per ognuno |
| `strict` | Tradurre fra dialetti, ma senza perdite: una destinazione per cui la richiesta produrrebbe un avviso esce dal piano |
| `native` | Come `strict`, e in più solo destinazioni che parlano il dialetto del client. Per Messages e Responses vuol dire inoltro fedele; la tabella per Chat Completions ed Embeddings sta nella specifica |

In `strict` il controllo si fa destinazione per destinazione, prima della chiamata. Il
gateway calcola la traduzione verso ogni destinazione candidata, e quelle per cui la
traduzione produce avvisi escono dal piano. Così una richiesta `strict` può passare a una
destinazione che la serve senza perdite, invece di fallire alla prima. Rientrano qui anche
gli strumenti a testo libero tradotti in funzioni (`freeform_fallback: translate`).

Alcuni avvisi nascono solo sulla risposta: per esempio un blocco che il dialetto del
client non sa rappresentare. Questi non possono fermare una risposta già pagata, e in
streaming già partita. Finiscono nella ricevuta (punto 3).

Se `strict` svuota il piano, l'errore `constraints_unsatisfiable` elenca gli avvisi che
l'hanno svuotato, con codice e campo. L'applicazione sa così quale parametro togliere.

### 3. Ricevuta: `x-gateway-receipt`

Ogni risposta d'inferenza per cui il gateway ha calcolato un piano porta l'header
`x-gateway-receipt`, anche quando è un errore. È un dizionario RFC 9651:

| Chiave | Valore |
| --- | --- |
| `attempts` | Intero: a quante destinazioni il gateway ha mandato la richiesta, comprese quelle fallite |
| `local` | Booleano: vero solo se **tutte** quelle destinazioni sono ospitate in casa, perché anche un tentativo fallito ha ricevuto il prompt. Con zero tentativi vale vero |
| `translated` | Booleano: come `x-gateway-translated`, ma in tutti i dialetti |
| `mode` | La modalità applicata |
| `warnings` | Lista di stringhe `codice:campo` con gli avvisi nati sulla richiesta |
| `config` | Intero: la versione dello snapshot in vigore, che dice quali policy valevano |
| `deployment` | Stringa: c'è solo se l'organizzazione mostra il deployment (`disclose_deployment_header`) |

- **Perché basta un header.** Il router fa fallback solo prima del primo token. Quando
  partono gli header della risposta, anche in streaming, le destinazioni tentate sono già
  note.
- **Avvisi tardivi.** Gli avvisi nati sulla risposta, in streaming, arrivano dopo gli header:
  li porta l'evento di consumo, non l'header.
- **Quando manca.** Gli errori che vengono prima del piano non hanno ricevuta: chiave
  sbagliata, corpo non valido, vincoli illeggibili, limiti superati all'ammissione.
  Nessuna destinazione è stata toccata.
- **Evento di consumo** (CloudEvents):
  - ogni voce di `attempts` riceve `local`;
  - l'evento riceve i vincoli, la modalità e i codici di tutti gli avvisi, compresi quelli
    nati sulla risposta.

  Lo schema dell'evento passa alla 0.1.4, con soli campi facoltativi: il piano di
  controllo, che valida gli eventi con lo schema, li accetta dal rilascio che lo contiene,
  e va aggiornato prima dei nodi. Così le ricevute stanno nel ledger, e l'Admin API le
  restituisce per chiave e finestra di tempo.
- **Tracce.** Lo span della richiesta porta gli stessi fatti come attributi `lgw.receipt.*`:
  le convenzioni GenAI di OpenTelemetry non li coprono.

### 4. Anteprima: `x-gateway-dry-run`

Con `x-gateway-dry-run: ?1` la richiesta fa tutto il percorso fino al piano e si ferma
prima della chiamata. Il percorso comprende autenticazione, ammissione, capacità, policy,
vincoli e traduzione verso ogni destinazione. La risposta è un `200` con un documento JSON
nostro, uguale in tutti i dialetti, con lo schema in `spec/schemas/`. Il documento ha:

- le destinazioni nell'ordine della rotta, ognuna con:
  - `local`;
  - l'esito: nel piano o tolta;
  - il motivo, se è tolta: una capacità, una policy (con l'id), un vincolo, un avviso in
    `strict`, o l'interruttore aperto sul nodo che risponde.

  Gli id dei deployment ci sono solo se l'organizzazione li mostra; altrimenti le
  destinazioni hanno la loro posizione nella rotta.
- i vincoli letti e la modalità.

L'anteprima non chiama provider e non consuma token. Non ha costo e non produce eventi di
consumo. Conta però nei rate limit di richieste, come le altre richieste.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Vincoli nel corpo della richiesta, in `metadata` o in un campo nuovo | `metadata` appartiene al client e non decide mai la sicurezza (modello canonico). Un campo nuovo, in inoltro fedele, arriverebbe al provider, che lo rifiuterebbe |
| Un header per vincolo (`x-gateway-local`, `x-gateway-mode`...) | Più facile da scrivere a mano, ma ogni vincolo nuovo sarebbe un header nuovo da far passare da SDK, proxy e CORS della chat. Un dizionario RFC 9651 ha già tipi e sintassi standard |
| Vincoli solo dall'admin, sulla chiave o sul progetto | È già possibile con Cedar, ma separa i dati per chiave, non per richiesta. Resta possibile, e i due tipi di regola si sommano |
| Ignorare le chiavi sconosciute, per compatibilità con le versioni future | Un vincolo che un nodo vecchio non conosce sparirebbe in silenzio. Per una regola di riservatezza è il guasto peggiore |
| `strict` come rifiuto della richiesta al primo avviso | Fallirebbe anche quando un'altra destinazione della rotta serve la richiesta senza perdite. Come filtro, il piano sceglie quella |
| Ricevuta solo nell'evento di consumo e nelle tracce | L'applicazione dovrebbe interrogare il piano di controllo per ogni richiesta. L'header la dà subito, anche nei test |
| Ricevuta firmata dal nodo | Utile per verifiche fatte dopo e fuori dal gateway, ma porta chiavi e rotazione sui nodi. Rinviata ([domanda aperta](../open-questions.md#verificabilità)) |
| Anteprima come endpoint separato | Il piano dipende dal corpo intero (strumenti, immagini, `n`, streaming): un endpoint separato dovrebbe accettare lo stesso ogni dialetto |
| Anteprima nell'Admin API | Servirebbe un ruolo della console, non la chiave dell'applicazione |

## Conseguenze

- **Test più espressivi.** Un'applicazione può verificare nei suoi test che una richiesta
  non esca di casa (`local`, nella richiesta e nella ricevuta) e che nessun parametro sia
  stato scartato (`mode=strict`), senza conoscere la rotta.
- **Compatibilità.** I client che non mandano l'header si comportano come prima. La
  ricevuta è un header in più, che gli SDK ignorano.
- **Capacità.** `strict` e `native` si fidano delle capacità dichiarate: se sono sbagliate,
  il piano è sbagliato. Le prove di capacità della fase 8.3 le misurano.
- **Costo.** In `strict` e nell'anteprima la traduzione verso ogni destinazione si calcola
  prima della chiamata. Costa CPU sul percorso caldo, ma solo per le richieste che lo
  chiedono.
- **Chat della console.**
  - Per leggere la ricevuta, deve aggiungere `x-gateway-receipt` a
    `Access-Control-Expose-Headers`.
  - Per mandare vincoli, deve aggiungere `x-gateway-constraints` agli header ammessi.
- **Documenti da aggiornare prima del codice** (fase 8.1):
  - [inference-api.md](../spec/inference-api.md) e `spec/openapi/inference.yaml`, per header,
    errori e anteprima;
  - [canonical-model.md](../spec/canonical-model.md), per `ClientContext.constraints` e per
    togliere l'header degli avvisi mai definito, ora nella ricevuta;
  - lo schema dell'evento di consumo e [admin-api.md](../spec/admin-api.md), per le
    ricevute nel ledger;
  - lo schema del documento dell'anteprima in `spec/schemas/`;
  - [clients.md](../clients.md) e la documentazione d'uso della console, con un esempio
    per SDK.
