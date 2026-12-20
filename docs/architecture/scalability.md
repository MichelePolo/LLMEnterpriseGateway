# Architettura: scalabilità e resilienza

Il gateway scala in orizzontale perché il piano dati non ha stato: per raddoppiare la
capacità si raddoppiano i nodi. Lo stato vive fuori, in tre posti con esigenze diverse.

| Stato | Esigenza | Tipo di storage | Scelta |
| --- | --- | --- | --- |
| Configurazione (tenant, ruoli, rotte, policy) | Consistenza, transazioni, poche scritture | Relazionale | PostgreSQL 16+ ([ADR-0010](../adr/0010-postgresql-database-configurazione.md)) |
| Contatori di quota e rate limit | Latenza bassissima, scritture continue | Key-value in memoria, distribuito | Protocollo Redis, Valkey; opzionale con un nodo ([ADR-0011](../adr/0011-store-contatori-protocollo-redis.md)) |
| Consumi, tracce, payload | Grandi volumi, append-only, analisi | Relazionale partizionato, poi colonnare | PostgreSQL nel primo rilascio, ClickHouse dopo ([ADR-0012](../adr/0012-ledger-consumi-postgresql.md)); payload store da decidere con lo scheletro |

Gli eventi arrivano senza broker nel primo rilascio
([ADR-0013](../adr/0013-eventi-senza-broker.md)) e lo snapshot si distribuisce in pull con
attesa lunga ([ADR-0014](../adr/0014-distribuzione-snapshot-pull.md)).

## Scelte che tengono veloce il percorso caldo

- **Configurazione in memoria.** Ogni nodo tiene lo snapshot corrente in RAM e lo
  sostituisce in modo atomico quando ne arriva uno nuovo.
- **Metering asincrono.** Il conteggio dei token si chiude a fine stream, l'evento parte
  sul bus senza bloccare la risposta.
- **Rate limit sulla somma dei nodi.** Con un nodo solo i contatori stanno in memoria e
  sono esatti. Con più nodi, richieste e richieste contemporanee si contano nello store
  condiviso all'ammissione, con una sola chiamata atomica e lease che scadono se un nodo
  cade ([ADR-0042](../adr/0042-richieste-contate-nello-store-all-ammissione.md)): costa un'andata e ritorno, 0,03 ms
  sul PC, solo per le chiavi che hanno questi limiti. Token e spesa si conoscono a risposta
  finita: si contano in memoria e si scambiano con lo store ogni secondo, e la spesa dei
  budget parte dal ledger ([ADR-0024](../adr/0024-limiti-e-budget-sui-nodi.md)). Lì si
  accetta un piccolo sforamento.
- **Streaming end-to-end.** SSE con backpressure; il gateway non bufferizza mai una
  risposta intera.
- **Isolamento dei guasti.** Pool di connessioni per provider (bulkhead), timeout e
  circuit breaker per backend, fallback dichiarati nella rotta.

## Degrado controllato

| Guasto | Comportamento |
| --- | --- |
| Piano di controllo giù | Il traffico continua con l'ultimo snapshot; la console non è disponibile |
| Piano di controllo irraggiungibile per gli eventi | Eventi su buffer locale su disco, rispediti al ritorno |
| Store dei contatori giù o lento | Se non risponde entro 100 ms il nodo decide con i propri conteggi per 5 secondi; il limite globale diventa approssimato. I lease di un nodo caduto scadono entro 15 secondi |
| Sidecar Bifrost giù su un nodo | Il nodo si dichiara non pronto (readiness) e l'edge lo esclude |
| Nodo fermato (aggiornamento, riavvio) | Ritiro ordinato: per qualche secondo si dichiara non pronto ma serve ancora, così l'edge sposta le richieste nuove; poi chiude le richieste in corso, stream compresi, e scrive su disco gli eventi ([configuration.md](../spec/configuration.md#ritiro-ordinato-del-nodo)) |
| Provider lento o in errore | Circuit breaker aperto, fallback al deployment successivo della rotta |

Analogia: un'autostrada con caselli telepass. Le auto non chiedono il permesso alla sede
centrale: il casello ha già la lista aggiornata dei badge validi, e il conto arriva a fine
mese.

## Obiettivi non funzionali (da quantificare)

Valori da fissare con misure reali sul proof of concept:

- Overhead aggiunto dal gateway al primo token (p50, p99). Misurato il 2026-12-20 sul
  nodo, senza Caddy né Bifrost: meno di un millisecondo a p50, 1,4 ms a p95
  ([development.md](../development.md#overhead-del-nodo)).
- Richieste al secondo per nodo e per core.
- Tempo di propagazione di una modifica dalla console ai nodi.
- Massimo sforamento accettato sui rate limit globali.
