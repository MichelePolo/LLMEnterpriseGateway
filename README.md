# LLM Enterprise Gateway

Gateway LLM vendor-neutral: un'unica API REST per far usare a software esterni provider
remoti (Anthropic, OpenAI, xAI, Google) e modelli ospitati in casa (vLLM, Ollama,
LM Studio), con identità, quote, policy, audit e osservabilità centralizzati e
configurabili da una dashboard web.

**Stato:** in corso la fase 7, verso il primo rilascio pubblico. Ci sono già rilasci 0.x
di prova: immagini container, il comando `lgw` che installa, aggiorna senza fermare il
traffico e fa backup, e una [guida d'installazione](INSTALL.md) scritta anche per un
agente di coding. Il nodo `gateway` serve Chat Completions, Messages, Responses ed
embeddings verso Anthropic, OpenAI, Google, xAI e modelli locali, con fallback, costi,
budget, rate limit anche fra più nodi, logging dei payload e policy Cedar. Il
`control-plane` ha l'Admin API su PostgreSQL con login OIDC, ruoli e audit, e la console
React gestisce tutto dal primo avvio. Dettagli nella [roadmap](docs/roadmap.md).

## Da dove partire

- [Visione e principi](docs/vision.md): cosa costruiamo e cosa no.
- [Mappa della documentazione](docs/README.md): tutti i documenti, una riga ciascuno.
- [Installazione](INSTALL.md): installare e gestire il gateway su un host Linux.
- [Decisioni architetturali (ADR)](docs/adr/README.md): le scelte prese e perché.
- [Sviluppo](docs/development.md): struttura del codice e avvio in locale.
- [AGENTS.md](AGENTS.md): regole per gli agenti di sviluppo (Claude Code, Codex, Antigravity).

## Licenza

Il codice è distribuito con la [GNU Affero General Public License 3.0](LICENSE)
(`AGPL-3.0-only`). I contratti in [spec/](spec/), cioè OpenAPI, JSON Schema, casi e
strumenti, hanno la [licenza Apache-2.0](spec/LICENSE): chi genera un client o scrive
un'altra implementazione non prende obblighi della AGPL
([ADR-0049](docs/adr/0049-licenza-agpl.md)).

Segnalazioni e issue sono benvenute, il codice da fuori per ora no
([CONTRIBUTING.md](CONTRIBUTING.md)). Vulnerabilità: [SECURITY.md](SECURITY.md).
