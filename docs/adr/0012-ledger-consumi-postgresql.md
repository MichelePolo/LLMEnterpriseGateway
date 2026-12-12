# ADR-0012: Ledger dei consumi su PostgreSQL, dietro un'interfaccia

- **Stato:** Accettato
- **Data:** 2026-12-12
- **Decisori:** Michele Polo

## Contesto

Ogni richiesta produce un evento di consumo (soggetto, modello, token, costo, latenza). Il
ledger lo conserva per cruscotti, chargeback ed export. I volumi sono alti (un milione di
richieste al giorno sono circa 365 milioni di righe all'anno), le righe si scrivono una volta
e si leggono quasi sempre aggregate.

## Decisione

Nel primo rilascio il ledger sta in **PostgreSQL**, dietro un'interfaccia (`UsageStore`).

- Tabelle degli eventi partizionate per mese; la retention si applica eliminando partizioni.
- Tabelle di aggregati orari e giornalieri, aggiornate dallo scrittore del ledger: i
  cruscotti e `GET /usage` leggono gli aggregati, non le righe.
- Il ledger è un consumatore degli eventi di consumo
  ([ADR-0013](0013-eventi-senza-broker.md)), non una scrittura del percorso caldo.
- Quando i volumi lo richiederanno si aggiungerà **ClickHouse** come seconda
  implementazione dell'interfaccia, con un nuovo ADR.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| ClickHouse da subito | Un database in più per tutte le installazioni, anche le piccole |
| PostgreSQL con TimescaleDB | Funzioni importanti con licenza non open source; spesso assente nei servizi gestiti |

## Conseguenze

- Nessun componente in più nel primo rilascio.
- I payload restano fuori dal ledger: vanno nel payload store cifrato
  ([ADR-0005](0005-logging-payload-configurabile.md)), la cui implementazione si decide con
  lo scheletro del repository.
