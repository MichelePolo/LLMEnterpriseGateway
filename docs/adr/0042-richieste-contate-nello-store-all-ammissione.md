# ADR-0042: Richieste e richieste contemporanee contate nello store all'ammissione

- **Stato:** Accettato
- **Data:** 2026-12-19
- **Decisori:** Michele Polo (scelte del 2026-12-19 alle due domande della fase 7.4; accettato il
  2026-12-19)

Supera due punti dell'[ADR-0024](0024-limiti-e-budget-sui-nodi.md): «le richieste
contemporanee contano per nodo» e, fra le alternative scartate, il «controllo sincrono
sullo store a ogni richiesta». Il resto resta valido: la cascata, le finestre fisse, i
token contati a risposta finita, i budget dal ledger. Precisa l'invariante 4 di
[AGENTS.md](../../AGENTS.md).

## Contesto

Con più nodi i limiti vanno rispettati sulla somma dei nodi. Oggi
([ADR-0024](0024-limiti-e-budget-sui-nodi.md)) ogni nodo conta in memoria e ogni secondo
scambia i conteggi con lo store dei contatori
([ADR-0011](0011-store-contatori-protocollo-redis.md)). Restano tre buchi.

- **L'intervallo fra due scambi.** Per un secondo un nodo non vede quello che ammettono
  gli altri. Con un limite di 60 richieste al minuto e due nodi, una raffica divisa a metà
  dal bilanciatore ne fa passare fino a 120.
- **La prima richiesta.** Un nodo che vede una chiave per la prima volta parte da zero,
  anche se gli altri nodi hanno già esaurito il limite.
- **Le richieste contemporanee.** Si contano per nodo: un limite di 4 diventa 8 con due
  nodi. Qui lo sforamento dura quanto le richieste, cioè anche minuti.

Uno scambio più frequente non basta. Le richieste parallele di un agente arrivano nello
stesso millisecondo, prima che un nodo possa sapere qualcosa dall'altro. E un contatore
condiviso con `INCR` e `DECR` resta sbagliato per sempre se un nodo cade mentre tiene dei
posti.

Il costo di chiedere allo store a ogni richiesta è stato misurato sul PC il 2026-12-19:
uno script che controlla e conta una finestra e un lease risponde in 0,03 ms a p50 e
0,06 ms a p99 (Valkey 8 in un container, 5000 chiamate in sequenza su una connessione
locale). In una rete locale ci si aspetta qualche decimo di millisecondo. L'overhead del
nodo senza streaming è 0,05 ms a p50 ([development.md](../development.md#prova-del-poc)), e
una richiesta a un modello dura da centinaia di millisecondi in su.

## Decisione

**Con lo store, il nodo chiede allo store una volta, all'ammissione. Lo store controlla i
limiti sulla somma dei nodi, conta la richiesta e assegna i posti delle richieste
contemporanee. Se lo store non risponde, il nodo torna ai propri conteggi.**

- **Quando chiede.** Solo se lo store è configurato e risponde, e la catena della chiave
  (chiave, progetto, organizzazione) ha:
  - un limite di richieste o di richieste contemporanee, oppure
  - una finestra di token di cui il nodo non conosce ancora il totale.

  Una chiave senza rate limit non chiede mai. Senza store non cambia nulla: un nodo solo
  conta in memoria ed è esatto.
- **Una chiamata, atomica.** Uno script sullo store (Lua, `EVALSHA`) prima controlla tutti
  i limiti della catena, poi conta. Una richiesta rifiutata non consuma nulla, come oggi.
  - *Richieste*: rifiuta se il totale più uno supera il limite, altrimenti aggiunge uno
    alla finestra.
  - *Token*: legge il totale e rifiuta se ha raggiunto il limite. I token si contano
    ancora a risposta finita e arrivano allo store con lo scambio di ogni secondo.
  - *Richieste contemporanee*: prende un lease.
- **Lease.** Per ogni livello con un limite di richieste contemporanee lo store tiene un
  insieme ordinato, `lgw:cc:<livello>:<id>`. Ogni richiesta in corso è un elemento, con la
  sua scadenza come punteggio, letta dall'orologio dello store.
  - Lo script toglie i lease scaduti e conta quelli rimasti. Se c'è posto aggiunge il
    lease, che scade dopo **15 secondi**.
  - A fine richiesta il nodo toglie il lease subito, fuori dal percorso della risposta.
  - Ogni **5 secondi** il nodo riscrive i lease di tutte le sue richieste in corso. Se un
    lease manca, per esempio dopo un riavvio dello store, torna al suo posto.
  - Se il nodo muore, nessuno li rinnova: scadono entro 15 secondi e i posti tornano
    liberi.
  - Il nome del lease contiene un identificativo generato all'avvio del nodo: un nodo
    riavviato non eredita i lease di prima.
- **Tempo massimo e ripiego.** La chiamata ha **100 ms**. Se scade o fallisce, il nodo
  decide con i propri conteggi e non chiede allo store per **5 secondi**. Lo scambio di
  sfondo continua. In questo stato le finestre si contano come nell'ADR-0024 (l'ultimo
  totale dello store più quello che il nodo ha contato dopo) e le richieste contemporanee
  per nodo. Lo store resta facoltativo: un suo guasto non ferma il traffico.
- **Quello che il nodo sa già.** Prima di chiedere, il nodo rifiuta da solo quando gli
  basta quello che conosce:
  - un budget esaurito;
  - una finestra il cui ultimo totale ha già raggiunto il limite, perché dentro una
    finestra il totale può solo crescere;
  - più richieste proprie in corso del limite.

  Una chiave che insiste oltre il limite non costa chiamate allo store.
- **Invariante 4.** Il percorso caldo continua a non interrogare il database della
  configurazione: legge lo snapshot in memoria. L'unica attesa di rete prima del provider
  è questa chiamata allo store dei contatori, che è facoltativo, ha un tempo massimo e un
  ripiego.

È il comportamento del lock di una sessione in un database: se la sessione muore, il lock
si libera da solo.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Restare asincroni: leggere dallo store solo alla prima richiesta e inviare subito i conteggi | Nessuna attesa sulle altre richieste, ma le richieste arrivate nello stesso istante su due nodi passano tutte. Per le richieste contemporanee lo sforamento dura quanto le richieste |
| Leggere ogni secondo tutte le finestre dello snapshot | Toglie il caso della prima richiesta ma non l'intervallo fra due scambi. Il costo cresce con i limiti configurati, non con il traffico |
| Limite di richieste contemporanee dichiarato per nodo | Semplice, ma la somma cambia con il numero dei nodi: chi amministra rifà i conti a ogni nodo aggiunto o tolto |
| Contatore condiviso con `INCR` e `DECR` | Resta sbagliato per sempre dopo la caduta di un nodo che teneva dei posti |
| Un contatore per nodo con scadenza, sommato dagli altri | Un rinnovo solo per nodo, ma un rilascio perso sfalsa il conteggio finché il nodo vive. Con un lease per richiesta ogni errore si corregge da solo alla scadenza |
| Posti presi a blocchi: il nodo riserva N permessi alla volta | Nessuna attesa a regime, ma i permessi non usati restano fermi su un nodo mentre un altro rifiuta. Alla prima richiesta serve comunque un'attesa |
| Rifiutare le richieste quando lo store non risponde | Lo store diventerebbe un punto di guasto del traffico. L'ADR-0011 lo vuole facoltativo |

## Conseguenze

- Finché lo store risponde, la somma dei nodi non supera un limite di richieste o di
  richieste contemporanee. Vale anche alla prima richiesta di una chiave e all'inizio di
  una finestra.
- Restano approssimati, come nell'ADR-0024:
  - i limiti di token, che si contano a risposta finita: sforano delle richieste in corso
    e di quello che gli altri nodi hanno contato nell'ultimo secondo;
  - i budget;
  - ogni limite mentre lo store non risponde.
- Le chiavi con un limite di richieste o di richieste contemporanee pagano un'andata e
  ritorno verso lo store a ogni richiesta. Lo store va messo vicino ai nodi, sulla stessa
  rete. Una metrica misura la durata della chiamata e conta i ripieghi.
- I posti di un nodo morto restano occupati fino a 15 secondi. Lo stesso vale per un
  lease che il nodo non riesce a togliere perché lo store non risponde.
- Se lo store perde i dati, i lease tornano entro 5 secondi. Le finestre in corso
  ripartono da zero nello store. Fino alla loro fine, un nodo che ne conosceva già il
  totale continua a rifiutare da quel totale, che dentro una finestra non scende mai; gli
  altri contano da zero.
- Lo store deve eseguire script Lua, come fanno Valkey, Redis e i servizi gestiti
  compatibili. Deve essere un'istanza sola, con la replica e il failover che offre chi lo
  gestisce. La modalità cluster non è supportata: lo script tocca insieme le chiavi di tre
  livelli. Era già così per il client che usiamo
  ([open-questions.md](../open-questions.md)).
- Durante un aggiornamento a nodi alterni i nodi della versione precedente non prendono
  lease: le loro richieste in corso non entrano nel conteggio fino alla fine
  dell'aggiornamento. Le finestre usano le stesse chiavi di prima.
- Lo script si prova contro un Valkey vero, anche in CI.
- Documenti da aggiornare con il codice:
  - [AGENTS.md](../../AGENTS.md), il testo dell'invariante 4;
  - [architecture/scalability.md](../architecture/scalability.md): il percorso caldo e il
    degrado controllato;
  - [spec/configuration.md](../spec/configuration.md), il parametro
    `GATEWAY_COUNTER_STORE_URL`;
  - [observability.md](../observability.md), le metriche nuove;
  - il [glossario](../glossary.md), con «lease»;
  - lo stato dell'[ADR-0024](0024-limiti-e-budget-sui-nodi.md).
