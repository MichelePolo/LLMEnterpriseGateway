# ADR-0051: Licenza Apache-2.0 per tutto il progetto

- **Stato:** Accettato
- **Data:** 2026-12-20
- **Decisori:** Michele Polo (2026-12-20: «Apache-2.0», «Seguo la tua raccomandazione
  iniziale», «Procedi così»)

Supera l'[ADR-0049](0049-licenza-agpl.md) per la licenza e per il link al sorgente nella
console. Restano di quell'ADR le regole sulle dipendenze, le note di terze parti e i
contributi. La visibilità la decide l'[ADR-0050](0050-repository-pubblico-da-subito.md).

## Contesto

L'ADR-0049 sceglieva la AGPL-3.0 per il codice e la Apache-2.0 per i contratti di
`spec/`. Il 2026-12-20, con il repository appena reso pubblico, Michele ha scelto la
Apache-2.0 per tutto, tornando alla raccomandazione iniziale.

Nessun codice è mai uscito sotto AGPL. Il file `LICENSE` stava solo in una pull request
non ancora unita, e i rilasci 0.x non dichiarano una licenza. Il cambio non tocca nessuno.

## Decisione

**Tutto il progetto ha la licenza Apache-2.0**: codice Rust, console, script,
documentazione e i contratti di `spec/`.

- Un solo `LICENSE`, nella radice, con il testo ufficiale. Il workspace Cargo, il
  `package.json` della console e i file OpenAPI dichiarano `Apache-2.0`.
- **Il link al sorgente nella console** non serve più: era l'obbligo della sezione 13
  della AGPL.
- **Le dipendenze** restano quelle di `deny.toml`: solo licenze permissive, tutte
  compatibili con la Apache-2.0. Il controllo delle licenze npm in CI resta da fare.
- **Le note di terze parti** restano obbligatorie in immagini e release: le chiedono MIT e
  Apache-2.0 a chi distribuisce un binario, e la Apache-2.0 chiede anche i file `NOTICE`
  delle dipendenze che ne hanno uno.
- **I contributi** restano come dice l'ADR-0049: issue sì, codice da fuori per ora no.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Restare con la AGPL-3.0 | Scelta di Michele: la Apache-2.0. La AGPL obbliga chi modifica il gateway e lo offre in rete a pubblicare le modifiche, e alcune aziende la vietano per regola interna |
| MIT | Permissiva come la Apache-2.0, ma senza la concessione esplicita dei brevetti e senza le regole sui file `NOTICE` |
| AGPL per il codice e Apache-2.0 per `spec/` | È la scelta superata: due licenze da spiegare invece di una |

## Conseguenze

- Chiunque può usare, modificare e offrire il gateway come servizio, anche con modifiche
  chiuse, purché conservi licenza e note. Michele non può più offrire una licenza
  commerciale come alternativa alla AGPL, perché non c'è più nulla da cui esentare.
- La concessione dei brevetti della Apache-2.0 protegge chi usa il gateway da un autore
  che volesse far valere un brevetto sul proprio contributo.
- Documenti aggiornati: [roadmap](../roadmap.md) (7.6), `README.md`, `CONTRIBUTING.md`,
  il commento di `deny.toml`, l'indice degli ADR.
