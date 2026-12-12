# ADR-0013: Eventi senza broker nel primo rilascio

- **Stato:** Accettato
- **Data:** 2026-12-12
- **Decisori:** Michele Polo

## Contesto

I nodi producono eventi di consumo e di audit (CloudEvents) destinati al ledger, al registro
di audit e alle destinazioni esterne (`EventSink`). Il nodo non deve mai attendere una
destinazione, e un guasto a valle non deve far perdere eventi
([architecture/scalability.md](../architecture/scalability.md#degrado-controllato)).

## Decisione

Nel primo rilascio non c'è un broker.

1. Ogni nodo scrive gli eventi in un **buffer locale su disco**, append-only.
2. Un processo del nodo li invia **a lotti** al piano di controllo con **CloudEvents su HTTP**
   (modalità batch, `application/cloudevents-batch+json`), ritentando finché non riceve
   conferma. Ogni evento ha un id univoco: il piano di controllo scarta i duplicati.
3. Il piano di controllo li scrive in PostgreSQL (ledger, audit) e li consegna alle
   destinazioni esterne tramite una **tabella outbox**, con nuovi tentativi.

L'invio passa da un'interfaccia (`EventBus`): quando i nodi saranno molti si aggiungerà
**NATS JetStream** come seconda implementazione, con un nuovo ADR.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| NATS JetStream da subito | Un componente in più da tenere in alta affidabilità, non necessario ai volumi iniziali |
| Kafka o Redpanda | Sovradimensionato e pesante da gestire per il primo rilascio |

## Conseguenze

- Consegna almeno una volta, con deduplica sull'id dell'evento.
- Se il piano di controllo è giù, gli eventi si accumulano su disco nei nodi: serve un limite
  di spazio e un allarme quando il buffer cresce.
- Il piano di controllo diventa il punto di raccolta degli eventi: il suo throughput di
  ingestione va misurato nel proof of concept.
