# LLM Enterprise Gateway

Gateway LLM vendor-neutral: un'unica API REST per far usare a software esterni provider
remoti (Anthropic, OpenAI, xAI, Google) e modelli ospitati in casa (vLLM, Ollama,
LM Studio), con identità, quote, policy, audit e osservabilità centralizzati e
configurabili da una dashboard web.

**Stato:** l'MVP (fase 6) è chiuso; è in corso la fase 7, verso il primo rilascio, con la
7.1 (aggiornamenti senza fermare il traffico) e la 7.2 (credenziali dei provider) fatte. Il
nodo `gateway` serve Chat Completions, Messages, Responses ed embeddings verso Anthropic,
OpenAI, Google, xAI e modelli locali, con fallback, costi, budget, rate limit, logging dei
payload e policy Cedar; il `control-plane` ha l'Admin API su PostgreSQL con login OIDC
(Google provato), ruoli e audit; la console React gestisce tutto dal primo avvio. Dettagli
nella [roadmap](docs/roadmap.md).

## Da dove partire

- [Visione e principi](docs/vision.md): cosa costruiamo e cosa no.
- [Mappa della documentazione](docs/README.md): tutti i documenti, una riga ciascuno.
- [Decisioni architetturali (ADR)](docs/adr/README.md): le scelte prese e perché.
- [Sviluppo](docs/development.md): struttura del codice e avvio in locale.
- [AGENTS.md](AGENTS.md): regole per gli agenti di sviluppo (Claude Code, Codex, Antigravity).
