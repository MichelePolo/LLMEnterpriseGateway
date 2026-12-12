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
| 4. Scheletro del repository | Workspace Cargo con un crate per componente, app React, docker compose con Bifrost sidecar, CI; verifica di Bifrost e sua mappatura | Build e test verdi in CI | Fatto (verifica di Bifrost in [spec/bifrost.md](spec/bifrost.md)) |
| 5. Proof of concept verticale | Una chiave, Chat Completions in streaming via Bifrost verso Ollama e Anthropic, evento di consumo, traccia OpenTelemetry | Demo ripetibile con docker compose; misure di overhead | Fatto (Anthropic via passthrough di Bifrost e Ollama con l'adattatore nativo, come da [ADR-0018](adr/0018-bifrost-rotte-passthrough.md); [prova](development.md#prova-del-poc)) |
| 5b. CLI di coding | Claude Code via Messages con inoltro fedele, Codex CLI via Responses, una CLI Chat Completions | Sessioni reali registrate funzionanti ([clients.md](clients.md#criteri-di-accettazione)) | Fatto (Codex e Aider verificati in sessioni reali; la prova reale di Claude Code è rinviata a quando ci sarà credito API pagato, scelta di Michele del 2026-12-13) |
| 6. MVP | Tutte le funzioni del perimetro del primo rilascio ([vision.md](vision.md#perimetro)) | Da dettagliare dopo il PoC | Da fare |

## Prossimo passo consigliato

**Dettagliare la fase 6 (MVP).** Le fasi 5 e 5b hanno dimostrato il piano dati: tre dialetti,
inoltro fedele, fallback, metering e tracce. Tutto però gira con uno snapshot scritto a mano
e una chiave sola. La proposta è dividere la fase 6 in sotto-fasi con un criterio di uscita
ciascuna, partendo da ciò che toglie lo snapshot manuale:

1. **Piano di controllo minimo:** Admin API su PostgreSQL per organizzazioni, progetti,
   chiavi, provider, deployment e modelli logici; generazione dello snapshot e
   distribuzione in pull ai nodi ([ADR-0014](adr/0014-distribuzione-snapshot-pull.md)).
2. **Console** sulle stesse entità, con la procedura guidata al primo avvio.
3. **Identità e permessi:** login OIDC, RBAC, ruolo auditor.
4. **Quote, budget e policy** a cascata ([ADR-0011](adr/0011-store-contatori-protocollo-redis.md),
   [ADR-0015](adr/0015-cedar-motore-di-policy.md)), ledger dei consumi.
5. **Traduzione tra dialetti** (Messages e Responses verso provider di altre famiglie),
   provider xAI e Google, `/v1/embeddings`.

Rinviato dalla fase 5b: la prova reale di Claude Code, da ripetere con credito API pagato.
