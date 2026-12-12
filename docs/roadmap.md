# Roadmap

Il lavoro procede dai contratti verso il codice. Ogni fase ha un criterio di uscita
verificabile; non si inizia la successiva finché quella corrente non lo soddisfa, salvo
lavoro esplorativo dichiarato.

| Fase | Contenuto | Criterio di uscita | Stato |
| --- | --- | --- | --- |
| 0. Fondamenta | Documentazione di progetto, ADR delle cinque decisioni, regole per gli agenti | Questo repository | Fatto |
| 1. Modello canonico | JSON Schema e mappature verso Chat Completions, Anthropic Messages, Responses, Bifrost | Specifica rivista; JSON Schema e casi di round-trip scritti | In corso: specifica v0.1 approvata |
| 2. Specifiche OpenAPI | `inference.yaml` (tre dialetti più `count_tokens`) e `admin.yaml` | File validi; client TypeScript generabile | Da fare |
| 3. Decisioni infrastrutturali | ADR su database, store dei contatori, bus, motore di policy, caricamento plugin | ADR accettati | Da fare |
| 4. Scheletro del repository | Workspace Cargo con un crate per componente, app React, docker compose con Bifrost sidecar, CI | Build e test verdi in CI | Da fare |
| 5. Proof of concept verticale | Una chiave, Chat Completions in streaming via Bifrost verso Ollama e Anthropic, evento di consumo, traccia OpenTelemetry | Demo ripetibile con docker compose; misure di overhead | Da fare |
| 5b. CLI di coding | Claude Code via Messages con inoltro fedele, Codex CLI via Responses, una CLI Chat Completions | Sessioni reali registrate funzionanti ([clients.md](clients.md#criteri-di-accettazione)) | Da fare |
| 6. MVP | Tutte le funzioni del perimetro del primo rilascio ([vision.md](vision.md#perimetro)) | Da dettagliare dopo il PoC | Da fare |

## Prossimo passo consigliato

**Completare la fase 1:** la specifica del [modello canonico](spec/canonical-model.md) e le
[mappature](spec/canonical-mappings.md) sono approvate. Restano da produrre il JSON Schema in
`spec/schemas/canonical/` e i casi di round-trip elencati nelle mappature.
