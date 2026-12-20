# ADR-0050: Repository, release e immagini pubblici da subito

- **Stato:** Accettato
- **Data:** 2026-12-20
- **Decisori:** Michele Polo (2026-12-20: l'email resta nella storia, le run non si pagano;
  accettato il 2026-12-20)

Supera solo il punto «La visibilità» dell'[ADR-0049](0049-licenza-agpl.md). Licenza,
contributi e il resto di quell'ADR restano come sono.

## Contesto

L'ADR-0049 rende pubblici repository, release e immagini con il primo rilascio pubblico,
alla fine della 7.6. Il 2026-12-20 GitHub ha smesso di avviare le run del repository
privato: i minuti inclusi nel piano sono finiti, e senza un budget le run non partono più
(«recent account payments have failed or your spending limit needs to be increased»).
Ogni pull request consuma circa 30 minuti, 18 dei quali per il job delle immagini.

Secondo la documentazione di GitHub:
- nei repository pubblici i runner standard sono gratuiti e non consumano minuti;
- spazio e traffico dei pacchetti pubblici su GHCR sono gratuiti.

Michele non vuole pagare le run, e vuole tenere il suo indirizzo email negli autori dei
commit, la domanda che bloccava il rilascio pubblico.

## Decisione

**Il repository diventa pubblico subito, con le sue release, e poi le due immagini su
GHCR. L'email resta nella storia.**

- **Prima del passaggio:** `LICENSE` e `spec/LICENSE`, i campi di licenza di Cargo e della
  console, il commento di `deny.toml`, la licenza nel README, `SECURITY.md` e
  `CONTRIBUTING.md`.
- **La storia resta com'è:** niente riscrittura, gli SHA e i tag 0.x non cambiano.
- **Subito dopo il passaggio**, nelle impostazioni del repository:
  - `main` protetto da un ruleset: niente push diretti, le verifiche della CI richieste,
    nessuna approvazione obbligatoria, perché chi lavora da solo non può approvare le
    proprie pull request;
  - le run delle pull request da un fork aspettano un'approvazione;
  - le segnalazioni private di vulnerabilità attive, come dice `SECURITY.md`;
  - i pacchetti `control-plane` e `gateway` di GHCR pubblici. Un pacchetto reso pubblico
    non torna privato.
- **La guida perde il passo dei due token**, come prevede
  l'[ADR-0046](0046-due-token-di-sola-lettura.md). Le opzioni di `lgw` restano, per chi
  tiene una copia privata.
- **Le note di terze parti arrivano prima del prossimo rilascio**, la 0.3.0: da pubblico,
  ogni rilascio dà i binari a chiunque. La 0.2.0 le riceve dopo, come allegato.
- **Il primo rilascio pubblico resta la fine della 7.6.** Le 0.x di prima sono rilasci di
  prova, visibili con il repository.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Un budget per Actions | Poche decine di centesimi a pull request, ma Michele non vuole pagare le run |
| Aspettare il nuovo ciclo di fatturazione | I minuti tornano una volta al mese e finiscono di nuovo |
| Il job delle immagini solo su `main`, o solo quando cambiano i suoi file | I minuti durano di più ma finiscono lo stesso, e le pull request perdono la prova delle immagini |
| Un runner self-hosted sul PC | Gratuito anche da privato, ma la CI dipende dal PC acceso, e i job girano sulla macchina di tutti i giorni |
| Riscrivere la storia con l'indirizzo noreply di GitHub | Cambia ogni SHA e i tag 0.x che release-please legge. Scelta di Michele: l'email resta |
| Un repository pubblico nuovo, da un'istantanea | Perde la storia. Scelta di Michele: l'email resta |

## Conseguenze

- Le run tornano gratuite. L'email di Michele è visibile negli autori dei commit, e gli
  archivi pubblici dei repository la conservano anche se un giorno cambiasse idea.
- Chiunque vede codice, issue e release, e può aprire una pull request; unirla resta solo
  di Michele, e `CONTRIBUTING.md` dice che per ora il codice da fuori non entra.
- Le attestazioni di provenienza di immagini e `lgw`, che da privato richiedevano GitHub
  Enterprise, diventano possibili ([domande aperte](../open-questions.md)).
- Documenti da aggiornare: [ADR-0049](0049-licenza-agpl.md) (stato: superato per la
  visibilità), [roadmap](../roadmap.md) (7.6), [domande aperte](../open-questions.md),
  README; la guida, [lgw.md](../spec/lgw.md) e la prova con un agente nella pull request
  che toglie i token.
