# LLM Enterprise Gateway

Gateway LLM vendor-neutral: un'unica API REST per far usare a software esterni provider
remoti (Anthropic, OpenAI, xAI, Google) e modelli ospitati in casa (vLLM, Ollama,
LM Studio), con identità, quote, policy, audit e osservabilità centralizzati e
configurabili da una dashboard web.

**Stato:** fase 6 (MVP) in corso. Il nodo `gateway` serve Chat Completions, Messages e
Responses verso Anthropic, OpenAI e modelli locali, con fallback, costi, budget, rate limit,
logging dei payload e policy Cedar; il `control-plane` ha l'Admin API su PostgreSQL con
login OIDC (Google provato), ruoli e audit; la console React gestisce tutto dal primo
avvio. Mancano la traduzione tra dialetti, i provider xAI e Google e `/v1/embeddings`
(fase 6.5); dettagli nella [roadmap](docs/roadmap.md).

## Da dove partire

- [Visione e principi](docs/vision.md): cosa costruiamo e cosa no.
- [Mappa della documentazione](docs/README.md): tutti i documenti, una riga ciascuno.
- [Decisioni architetturali (ADR)](docs/adr/README.md): le scelte prese e perché.
- [Sviluppo](docs/development.md): struttura del codice e avvio in locale.
- [AGENTS.md](AGENTS.md): regole per gli agenti di sviluppo (Claude Code, Codex, Antigravity).
