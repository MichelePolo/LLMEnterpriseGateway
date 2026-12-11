# ADR-0007: Documentazione a progressive disclosure con AGENTS.md unico

- **Stato:** Accettato
- **Data:** 2026-12-11
- **Decisori:** Michele Polo

## Contesto

Lo sviluppo userà tre agenti: Claude Code, OpenAI Codex e Google Antigravity. Ognuno legge
file di istruzioni diversi, con limiti di dimensione, e caricare tutta la documentazione a
ogni sessione spreca contesto e confonde l'agente.

Comportamento verificato sulla documentazione ufficiale (dicembre 2026):

| Strumento | Cosa legge |
| --- | --- |
| OpenAI Codex | `AGENTS.md` (e `AGENTS.override.md`) dalla radice del progetto alla cartella corrente, concatenati; tetto complessivo configurabile (`project_doc_max_bytes`) |
| Claude Code | `CLAUDE.md`; legge `AGENTS.md` al suo posto solo se `CLAUDE.md` manca. Il modo raccomandato per condividere è un `CLAUDE.md` che contiene `@AGENTS.md` |
| Google Antigravity | `AGENTS.md`, `GEMINI.md`, `.agents/rules/*.md` dalla cartella di lavoro alla radice del repository, in modo cumulativo; limite 24.000 byte per file |

Fonti: [Codex AGENTS.md](https://developers.openai.com/codex/guides/agents-md),
[Claude Code memory](https://code.claude.com/docs/en/memory),
[Antigravity rules](https://antigravity.google/docs/rules).

## Decisione

1. **`AGENTS.md`** alla radice è l'unica fonte delle istruzioni per gli agenti, breve
   (sotto ~8 KB): progetto, invarianti, convenzioni, mappa verso `docs/`.
2. **`CLAUDE.md`** contiene solo `@AGENTS.md` più eventuali note esclusive di Claude Code.
3. **`GEMINI.md`** contiene solo un rimando testuale ad `AGENTS.md`, **senza import**:
   Antigravity carica già entrambi i file e un import duplicherebbe le regole.
4. La documentazione in `docs/` è a strati: `docs/README.md` mappa tutto, ogni documento
   tratta un'area e rimanda agli altri, gli ADR spiegano il perché.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Tre file completi e separati | Si disallineano al primo cambiamento |
| Symlink `CLAUDE.md` → `AGENTS.md` | Fragile su Windows; alcuni strumenti rifiutano di scrivere attraverso il link |
| Tutto in un unico file lungo | Supera i limiti di dimensione e spreca contesto |

## Conseguenze

- Una regola cambia in un solo posto.
- Chi aggiunge documentazione deve aggiornare `docs/README.md`.
- Da ricontrollare se uno strumento cambia le proprie convenzioni.
