# ADR-0004: Tenancy Organizzazione → Progetto → Chiave

- **Stato:** Accettato
- **Data:** 2026-12-11
- **Decisori:** Michele Polo

## Contesto

Il gateway serve più team e, potenzialmente, più aziende. Aggiungere la multi-tenancy dopo
è una migrazione dolorosa; prevederla da subito costa poco.

## Decisione

Tre livelli, come il multitenant Oracle CDB → PDB → schema:

1. **Organizzazione:** tenant di primo livello.
2. **Progetto:** dentro un'organizzazione.
3. **Chiave:** appartiene sempre a un progetto, mai a una persona, così sopravvive a chi
   l'ha creata.

Regole:

- Alla prima installazione esistono un'organizzazione e un progetto `default`, che la
  console nasconde finché sono gli unici.
- Budget e rate limit si fissano a ogni livello e valgono a cascata: un progetto non supera
  mai la sua organizzazione, una chiave mai il suo progetto.
- Gli utenti umani sono membri di organizzazioni e progetti con un ruolo: admin di
  organizzazione; admin, membro o viewer di progetto; auditor.
- Ogni entità porta `tenant_id` dal primo giorno.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Single tenant | Migrazione costosa al primo cliente o team in più |
| Due livelli (Org → Chiave) | Manca il raggruppamento per applicazione o team, utile per budget e chargeback |

## Conseguenze

- Ogni query e ogni snapshot filtrano per tenant.
- Il calcolo dei limiti effettivi a cascata avviene nel Config Distributor, non a ogni
  richiesta.
- Vedi [security.md](../security.md) per i ruoli, [spec/admin-api.md](../spec/admin-api.md)
  per le risorse.
