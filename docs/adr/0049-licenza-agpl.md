# ADR-0049: Licenza AGPL-3.0 per il primo rilascio pubblico

- **Stato:** Accettato; superato da [ADR-0051](0051-licenza-apache.md) per la licenza e il link al
  sorgente, e da [ADR-0050](0050-repository-pubblico-da-subito.md) per la visibilità
- **Data:** 2026-12-20
- **Decisori:** Michele Polo (la licenza AGPL, 2026-12-20; accettato il 2026-12-20)

## Contesto

Oggi il gateway è codice chiuso: il workspace Rust dichiara
`license = "LicenseRef-Proprietary"`, [deny.toml](../../deny.toml) scrive che il gateway non
è open source, nella radice non c'è un file `LICENSE` e repository, release e immagini sono
privati ([ADR-0045](0045-rilasci-release-please-e-immagini.md),
[ADR-0046](0046-due-token-di-sola-lettura.md)). La fase 7 si chiude con il primo rilascio
pubblico, e Michele ha deciso che sarà open source, con la licenza AGPL.

Perché proprio la AGPL conta per un gateway:
- il gateway è un servizio di rete. Con la GPL chi lo modifica e lo offre come servizio non
  distribuisce nulla, quindi non deve pubblicare le modifiche. La sezione 13 della AGPL
  chiude questo varco: chi modifica il programma e lo fa usare in rete deve offrire il
  sorgente a chi lo usa;
- chi lo usa senza modifiche, anche in azienda, non ha obblighi in più: il sorgente è già
  pubblico.

I vincoli:
- le dipendenze Rust hanno solo licenze permissive (le regole di `deny.toml`), tutte
  compatibili con la AGPL-3.0. Quelle npm della console oggi non hanno un controllo delle
  licenze;
- Bifrost (Apache-2.0), Caddy (Apache-2.0), PostgreSQL e Valkey girano nei loro container,
  con le loro immagini: non sono parte del nostro programma;
- l'invariante 8 vuole standard aperti sui confini. Chi scrive un client parte dai nostri
  file OpenAPI e JSON Schema;
- oggi Michele è l'unico autore. Una licenza si può cambiare, o affiancare con una licenza
  commerciale, solo finché tutti i diritti sul codice sono suoi.

## Decisione

**Il codice del gateway è open source con licenza AGPL-3.0-only. I contratti in `spec/`
hanno la licenza Apache-2.0.**

- **AGPL-3.0-only** per il codice Rust (piano dati, piano di controllo, `lgw`), la
  console, gli script e la documentazione. Il testo completo sta in `LICENSE`, nella
  radice; il workspace Cargo e il `package.json` della console dichiarano
  `AGPL-3.0-only`. «only» vuol dire i termini che si leggono oggi: una versione futura
  della AGPL vale solo se Michele la sceglie.
- **Apache-2.0 per `spec/`** (OpenAPI, JSON Schema, casi ed esempi, strumenti), con il suo
  `spec/LICENSE`. Chi genera un client o scrive un'altra implementazione dei contratti non
  prende obblighi della AGPL.
- **Il link al sorgente.** La console mostra il link al codice della versione in esercizio,
  cioè al tag del suo rilascio. Per l'originale è una cortesia. Per una versione modificata
  è l'obbligo della sezione 13, e il link ricorda a chi la modifica di aggiornarlo.
- **Le dipendenze** devono avere licenze compatibili con la AGPL-3.0. L'elenco di
  `deny.toml` resta di sole licenze permissive: allargarlo, per esempio alla MPL-2.0, è una
  modifica di `deny.toml` con il suo motivo. Le dipendenze npm della console hanno lo
  stesso controllo in CI.
- **Le note di terze parti.** Immagini e release portano le licenze delle dipendenze, come
  chiedono MIT e Apache-2.0 per chi distribuisce un binario.
- **I contributi.** Per ora issue e segnalazioni sì, codice da fuori no. Così i diritti
  restano tutti di Michele, e con loro la possibilità di cambiare licenza o di offrirne una
  commerciale accanto alla AGPL. Se un giorno i contributi si apriranno, un nuovo ADR
  deciderà come (accordo di contribuzione o DCO).
- **La visibilità.** Repository, release e immagini diventano pubblici con il primo
  rilascio pubblico, alla fine della 7.6. Fino ad allora restano privati, e la guida tiene
  i due token di sola lettura ([ADR-0046](0046-due-token-di-sola-lettura.md)).

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Apache-2.0 o MIT | Lasciano offrire il gateway come servizio con modifiche chiuse. Scelta di Michele: la AGPL |
| GPL-3.0 | Non copre l'uso in rete, che per un gateway è l'uso normale |
| BSL o FSL, con il codice visibile e aperto dopo qualche anno | Non sono open source secondo la definizione dell'OSI |
| AGPL-3.0-or-later | Accetta in anticipo versioni future della licenza, di cui oggi non si conoscono i termini |
| AGPL anche per `spec/` | Chi integra un client generato dall'OpenAPI dovrebbe chiedersi se è un'opera derivata: contro l'invariante 8 |
| Contributi aperti da subito, con il DCO | Ogni contributo porterebbe diritti di altri autori, e cambiare licenza richiederebbe il consenso di tutti |

## Conseguenze

- Una versione modificata del gateway offerta in rete deve pubblicare il suo codice. Chi
  lo usa com'è non ha obblighi in più.
- Alcune aziende vietano la AGPL per regola interna. Possono usarlo solo con una licenza
  diversa, che oggi Michele può dare perché i diritti sono tutti suoi.
- Prima del primo rilascio pubblico, nella 7.6:
  - `LICENSE` e `spec/LICENSE`; i campi di licenza di Cargo e della console; il commento
    di `deny.toml`;
  - il controllo delle licenze npm in CI;
  - le note di terze parti in immagini e release;
  - il link al sorgente nella console;
  - la licenza nel README, `SECURITY.md` (come segnalare una vulnerabilità) e
    `CONTRIBUTING.md` (issue sì, codice no);
  - la protezione di `main` per un repository pubblico.
- Resta aperta la domanda sull'indirizzo email personale negli autori dei commit, che un
  repository pubblico mostra ([domande aperte](../open-questions.md#rilascio-pubblico)).
- Documenti da aggiornare: [roadmap](../roadmap.md) (7.6),
  [domande aperte](../open-questions.md), [sicurezza](../security.md) quando arriva il
  controllo delle licenze npm.
