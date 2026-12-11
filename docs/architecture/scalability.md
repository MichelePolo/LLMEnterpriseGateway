# Architettura: scalabilità e resilienza

Il gateway scala in orizzontale perché il piano dati non ha stato: per raddoppiare la
capacità si raddoppiano i nodi. Lo stato vive fuori, in tre posti con esigenze diverse.

| Stato | Esigenza | Tipo di storage | Candidati (da decidere) |
| --- | --- | --- | --- |
| Configurazione (tenant, ruoli, rotte, policy) | Consistenza, transazioni, poche scritture | Relazionale | PostgreSQL |
| Contatori di quota e rate limit | Latenza bassissima, scritture continue | Key-value in memoria, distribuito | Redis, Valkey |
| Consumi, tracce, payload | Grandi volumi, append-only, analisi | Colonnare e object storage | ClickHouse, storage S3-compatibile |

I candidati sono indicativi: la scelta va fissata in un ADR prima dello scheletro
(vedi [open-questions.md](../open-questions.md)).

## Scelte che tengono veloce il percorso caldo

- **Configurazione in memoria.** Ogni nodo tiene lo snapshot corrente in RAM e lo
  sostituisce in modo atomico quando ne arriva uno nuovo.
- **Metering asincrono.** Il conteggio dei token si chiude a fine stream, l'evento parte
  sul bus senza bloccare la risposta.
- **Rate limit a due livelli.** Token bucket locale per nodo, sincronizzazione periodica
  con lo store condiviso. Si accetta un piccolo sforamento in cambio di zero latenza.
- **Streaming end-to-end.** SSE con backpressure; il gateway non bufferizza mai una
  risposta intera.
- **Isolamento dei guasti.** Pool di connessioni per provider (bulkhead), timeout e
  circuit breaker per backend, fallback dichiarati nella rotta.

## Degrado controllato

| Guasto | Comportamento |
| --- | --- |
| Piano di controllo giù | Il traffico continua con l'ultimo snapshot; la console non è disponibile |
| Event bus giù | Eventi su buffer locale su disco, rispediti al ritorno del bus |
| Store dei contatori giù | Solo bucket locali; il limite globale diventa approssimato |
| Sidecar Bifrost giù su un nodo | Il nodo si dichiara non pronto (readiness) e l'edge lo esclude |
| Provider lento o in errore | Circuit breaker aperto, fallback al deployment successivo della rotta |

Analogia: un'autostrada con caselli telepass. Le auto non chiedono il permesso alla sede
centrale: il casello ha già la lista aggiornata dei badge validi, e il conto arriva a fine
mese.

## Obiettivi non funzionali (da quantificare)

Valori da fissare con misure reali sul proof of concept:

- Overhead aggiunto dal gateway al primo token (p50, p99).
- Richieste al secondo per nodo e per core.
- Tempo di propagazione di una modifica dalla console ai nodi.
- Massimo sforamento accettato sui rate limit globali.
