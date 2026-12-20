# ADR-0045: Rilasci con release-please, immagini su GHCR e `lgw` legato alle immagini per digest

- **Stato:** Accettato; in parte superato da [ADR-0046](0046-due-token-di-sola-lettura.md) (il token unico)
- **Data:** 2026-12-19
- **Decisori:** Michele Polo (scelte del 2026-12-19 alle domande della fase 7.5; accettato il
  2026-12-19)

## Contesto

Fino alla fase 7.4 il gateway si è installato solo compilando dai sorgenti (`lgw-local`).
La 7.5 consegna un pacchetto. Una release contiene:
- le immagini di `control-plane` e `gateway`;
- il comando `lgw` ([ADR-0044](0044-comando-lgw.md));
- la guida d'installazione ([ADR-0030](0030-installazione-eseguibile-da-un-agente.md)).

La guida della versione X deve installare esattamente la versione X. Un tag di immagine
si può spostare, un digest no.

Repository e immagini sono privati. Michele deciderà la visibilità definitiva prima del
primo rilascio pubblico, alla fine della 7.6. Nei repository di Michele versioni,
changelog e rilasci li fa già release-please, partendo dai Conventional Commits.

## Decisione

**release-please fa versione, changelog, tag e GitHub Release. Il job del rilascio
costruisce le immagini, le pubblica su GHCR e poi compila `lgw` con i digest di quelle
immagini. Alla release allega `lgw`, la guida e i checksum.**

**Versioni.**
- Una versione sola per tutto il repository: workspace Cargo, console, immagini, `lgw` e
  guida. Il tag è `vX.Y.Z`.
- Si resta in `0.x` per tutta la fase 7. Un `feat` sposta la minore, un `fix` la patch.
- release-please tiene aperta una PR di rilascio. Il merge di quella PR è il rilascio.

**Job del rilascio.** Gira nello stesso workflow di release-please, solo quando nasce una
release: un rilascio creato con il `GITHUB_TOKEN` non fa partire altri workflow.
1. Costruisce le immagini di `control-plane`, con la console dentro
   ([ADR-0037](0037-console-servita-dal-control-plane.md)), e di `gateway`:
   - Dockerfile a più stadi, con `cargo build --release --locked`;
   - immagini di base fissate per digest;
   - utente non root.
2. Le pubblica come `ghcr.io/michelepolo/llmenterprisegateway/<nome>:X.Y.Z`. Non usa
   `latest`: un'installazione dice sempre quale versione vuole.
3. Legge i digest pubblicati e compila `lgw` statico con quei riferimenti dentro, insieme
   ai digest di Caddy, PostgreSQL, Bifrost e Valkey fissati nel repository.
4. Allega alla release:
   - `lgw` per linux amd64;
   - la guida (`INSTALL.md` e `docs/install/`) com'è al tag;
   - `SHA256SUMS`.

**Solo amd64.** arm64 arriva dopo: con il repository privato i runner arm di GitHub sono a
pagamento, e compilare in emulazione allunga molto il job.

**Componenti di terzi.**
- Caddy, PostgreSQL, Bifrost e Valkey sono fissati per digest in un file del repository.
- Si aggiornano a mano, con una pull request, come le azioni della CI.
- Bifrost resta l'immagine ufficiale, con la versione verificata
  ([bifrost.md](../spec/bifrost.md)).

**Visibilità durante la 7.5.** Scelta di Michele del 2026-12-19: repository, release e
immagini restano privati fino alla decisione della 7.6.
- Le prove usano un token GitHub di sola lettura (contenuti e pacchetti). La persona lo
  scrive in un file indicato dalla guida, come le credenziali dei provider (punto di sosta
  H2).
- `lgw` lo usa per il registro e per scaricare la release, senza mostrarlo.
- Quando tutto diventa pubblico, il passo della guida sparisce.

**Prove prima del rilascio.**
- Le pull request che toccano Dockerfile, `lgw` o la guida costruiscono le immagini senza
  pubblicarle.
- Sulle immagini appena costruite eseguono i passi della guida, in un runner pulito.
- Un passo che non gira rompe la build (ADR-0030, punto 2).

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Tag e changelog a mano | Si desincronizzano. release-please è già il flusso dei repository di Michele |
| Versioni separate per componente | Le parti si muovono insieme (snapshot, API, console nel control-plane): una versione sola dice cosa va con cosa |
| Immagini scelte da `lgw` per tag | Un tag si può spostare. Il digest lega `lgw` della X alle immagini della X |
| Un file di manifesto scaricato a parte, con i digest | Un oggetto in più da verificare. Con i digest dentro `lgw` basta verificare `lgw` |
| Docker Hub | Un account e un segreto in più. GHCR usa i permessi del repository |
| Immagini anche per ogni commit su `main` | Utili più avanti per provare `main`. Per il primo rilascio bastano quelle delle release |
| amd64 e arm64 subito | Job molto più lungo, o runner a pagamento finché il repository è privato |

## Conseguenze

- Ogni release è installabile da sola: `lgw` di quella versione, la guida al tag e le
  immagini per digest.
- Il workflow di rilascio ha l'unico permesso `packages: write` del repository, e solo nel
  job del rilascio.
- Per la PR di rilascio, nelle impostazioni del repository GitHub Actions deve poter creare
  pull request.
- Per provare un aggiornamento servono due rilasci: la prova finale della 7.5 ne pubblica
  almeno due, `0.x` privati.
- Restano per dopo:
  - le attestazioni di provenienza delle immagini: con il repository privato richiedono
    GitHub Enterprise;
  - arm64;
  - le immagini per `main`.

  Sono in [open-questions.md](../open-questions.md).
- Documenti da aggiornare: [development.md](../development.md) (come si rilascia) e la
  guida d'installazione.
