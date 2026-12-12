# ADR-0011: Store dei contatori con protocollo Redis, opzionale

- **Stato:** Accettato
- **Data:** 2026-12-12
- **Decisori:** Michele Polo

## Contesto

Quote, budget e rate limit richiedono contatori aggiornati a ogni richiesta. Il rate limit
è a due livelli ([architecture/scalability.md](../architecture/scalability.md)): ogni nodo
conta in locale senza latenza e sincronizza periodicamente con uno store condiviso,
accettando un piccolo sforamento. Serve scegliere lo store condiviso.

## Decisione

Lo store condiviso dei contatori parla il **protocollo Redis**; l'implementazione di
riferimento, usata in sviluppo e nei test, è **Valkey** (Linux Foundation, licenza BSD).

- Valgono anche Redis 8 e i servizi gestiti compatibili (ElastiCache, Memorystore e simili).
- Lo store è **opzionale**: con un solo nodo i contatori locali sono esatti e lo store non
  si configura.
- Se lo store è irraggiungibile, i nodi continuano con i soli contatori locali e il limite
  globale diventa approssimato, come già previsto nel degrado controllato.
- L'accesso passa da un'interfaccia interna (`CounterStore`), così un'altra implementazione
  resta possibile.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Solo PostgreSQL | Scritture continue nel database della configurazione; con molti nodi e chiavi diventa un collo di bottiglia |
| Nodi che si scambiano i conteggi (gossip) | Nessuna dipendenza esterna, ma molto più complesso e con limiti globali più approssimati |
| Redis come unico riferimento | Licenza tripla (AGPL, RSAL, SSPL); Valkey è BSD e compatibile a livello di protocollo |

## Conseguenze

- Le installazioni con un nodo partono con il solo PostgreSQL.
- Lo sforamento massimo accettato va misurato nel proof of concept
  ([architecture/scalability.md](../architecture/scalability.md#obiettivi-non-funzionali-da-quantificare)).
