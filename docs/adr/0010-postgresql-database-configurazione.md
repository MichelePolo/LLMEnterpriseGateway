# ADR-0010: PostgreSQL come unico database della configurazione

- **Stato:** Accettato
- **Data:** 2026-12-12
- **Decisori:** Michele Polo

## Contesto

Il Config Store contiene organizzazioni, progetti, chiavi, rotte, versioni della
configurazione e audit ([spec/configuration.md](../spec/configuration.md)). Le scritture
sono poche, ma devono essere transazionali e consistenti. Il percorso caldo non lo legge mai:
i nodi usano lo snapshot in memoria (invariante 4).

## Decisione

Il database della configurazione è **PostgreSQL, versione 16 o successiva**, e nessun altro
motore.

- Accesso da Rust con SQLx e query controllate in compilazione.
- Migrazioni versionate nel repository, applicate dal `control-plane` all'avvio.
- Va bene qualunque PostgreSQL compatibile, anche un servizio gestito dei cloud.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| PostgreSQL più SQLite per le installazioni piccole | Ogni query e migrazione da scrivere e testare due volte |
| Più motori (Oracle, SQL Server, MySQL) | Dialetti diversi, niente controllo in compilazione, matrice di test molto più grande; si potrà aggiungere dietro un'interfaccia se un cliente reale lo chiede |

## Conseguenze

- Un solo motore da supportare, testare e documentare.
- Chi installa deve fornire un PostgreSQL 16 o successivo; il docker compose di sviluppo ne
  include uno.
- Il ledger dei consumi e l'outbox degli eventi usano lo stesso motore nel primo rilascio
  ([ADR-0012](0012-ledger-consumi-postgresql.md), [ADR-0013](0013-eventi-senza-broker.md)).
