# Roadmap

Il lavoro procede dai contratti verso il codice. Ogni fase ha un criterio di uscita
verificabile; non si inizia la successiva finché quella corrente non lo soddisfa, salvo
lavoro esplorativo dichiarato.

| Fase | Contenuto | Criterio di uscita | Stato |
| --- | --- | --- | --- |
| 0. Fondamenta | Documentazione di progetto, ADR delle cinque decisioni, regole per gli agenti | Questo repository | Fatto |
| 1. Modello canonico | Specifica, JSON Schema e mappature verso Chat Completions, Anthropic Messages, Responses | Specifica rivista; JSON Schema e casi di round-trip scritti e validati | Fatto (mappatura Bifrost spostata alla fase 4) |
| 2. Specifiche OpenAPI | `inference.yaml` (tre dialetti più `count_tokens`) e `admin.yaml` | File validi; client TypeScript generabile | Fatto |
| 3. Decisioni infrastrutturali | ADR su database, store dei contatori, bus, motore di policy, caricamento plugin | ADR accettati | Fatto (ADR 0010-0016) |
| 4. Scheletro del repository | Workspace Cargo con un crate per componente, app React, docker compose con Bifrost sidecar, CI; verifica di Bifrost e sua mappatura | Build e test verdi in CI | In corso: scheletro fatto, manca la verifica di Bifrost |
| 5. Proof of concept verticale | Una chiave, Chat Completions in streaming via Bifrost verso Ollama e Anthropic, evento di consumo, traccia OpenTelemetry | Demo ripetibile con docker compose; misure di overhead | Da fare |
| 5b. CLI di coding | Claude Code via Messages con inoltro fedele, Codex CLI via Responses, una CLI Chat Completions | Sessioni reali registrate funzionanti ([clients.md](clients.md#criteri-di-accettazione)) | Da fare |
| 6. MVP | Tutte le funzioni del perimetro del primo rilascio ([vision.md](vision.md#perimetro)) | Da dettagliare dopo il PoC | Da fare |

## Prossimo passo consigliato

**Fase 4, verifica di Bifrost.** Lo scheletro c'è ([development.md](development.md)):
workspace Cargo con modello canonico tipizzato e trait SPI, binari `gateway` e
`control-plane`, console React, docker compose di sviluppo e CI. Resta da verificare, con
chiavi reali dei provider, che cosa Bifrost lascia passare intatto (ragionamento cifrato,
strumenti a testo libero, header beta) e scriverne la mappatura. Poi la fase 5.
