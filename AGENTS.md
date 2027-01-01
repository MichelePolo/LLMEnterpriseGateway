# AGENTS.md

Istruzioni per gli agenti di sviluppo (Claude Code, OpenAI Codex, Google Antigravity e
qualunque strumento che legga `AGENTS.md`). Questo file è l'**unica fonte** delle
istruzioni: `CLAUDE.md` e `GEMINI.md` rimandano qui e non duplicano nulla.

## Il progetto in breve

**LLM Enterprise Gateway** è un gateway LLM vendor-neutral: un'unica API REST che permette
a software esterni di usare provider remoti (Anthropic, OpenAI, xAI, Google) e modelli
ospitati in casa (vLLM, Ollama, LM Studio), con identità, quote, policy, audit e
osservabilità centralizzati. Tutto si configura da una dashboard web. Tra i client di prima
classe ci sono le CLI di coding: Claude Code, Codex CLI e le CLI OpenAI-compatibili
([docs/clients.md](docs/clients.md)).

**Fase attuale: la fase 9 (fiducia e strumenti) è chiusa dal 2026-12-31: ricevute firmate
([ADR-0061](docs/adr/0061-ricevute-firmate.md)), guardrail
([ADR-0063](docs/adr/0063-guardrail-sul-contenuto.md)) e gateway MCP
([ADR-0064](docs/adr/0064-gateway-mcp.md)). La 10 (azienda) dal 2027-01-01: versioni e rollback
([ADR-0066](docs/adr/0066-versioni-confronto-e-rollback.md)), proxy in uscita
([ADR-0067](docs/adr/0067-proxy-aziendale-in-uscita.md)) e SCIM
([ADR-0068](docs/adr/0068-persone-dalla-directory-aziendale.md)). Segue la 11 ([roadmap](docs/roadmap.md)).** Chi installa è con ogni probabilità un agente:
installazione e gestione seguono una guida in Markdown a strati, di prima classe,
pubblicata con ogni rilascio ([ADR-0030](docs/adr/0030-installazione-eseguibile-da-un-agente.md)).
Il nodo `gateway` serve Chat Completions, Messages, Responses (inoltro fedele per Claude
Code e Codex) ed embeddings con fallback, metering con costi, tracce e metriche
OpenTelemetry, prende la configurazione dal `control-plane` come snapshot firmato e gli
rimanda gli eventi di consumo. Il piano di controllo ha l'Admin API su PostgreSQL con
login OIDC, ruoli, token personali, listini, ledger dei consumi, budget e rate limit a
cascata applicati dai nodi; la console la usa per tutto. Il comando `lgw` installa,
aggiorna, diagnostica, verifica modelli e ricevute, fa backup e prepara le CLI di coding. Il lavoro procede dai contratti verso il
codice. Non scrivere codice applicativo se il task non lo chiede esplicitamente. Struttura
e regole del codice: [docs/development.md](docs/development.md).

## Come usare la documentazione (progressive disclosure)

Non leggere tutto. Parti dall'indice e apri solo i documenti che servono al task.

1. [docs/README.md](docs/README.md): mappa della documentazione, una riga per documento.
2. Il documento dell'area su cui lavori (architettura, spec, sicurezza, dashboard...).
3. Gli ADR citati da quel documento, solo se devi capire il *perché* di una scelta.

Termini ambigui? Controlla il [glossario](docs/glossary.md) prima di inventarne uno nuovo.

## Invarianti architetturali (non negoziabili)

Violare uno di questi punti richiede un nuovo ADR approvato, non una modifica al codice.

1. **Modello canonico nostro.** Dentro il gateway esiste un solo formato di richiesta e
   risposta, versionato, definito in [spec/canonical-model.md](docs/spec/canonical-model.md).
   I formati esterni (OpenAI, Anthropic, Bifrost) si traducono ai bordi. ([ADR-0001](docs/adr/0001-piano-dati-ibrido-bifrost.md))
2. **Bifrost è incapsulato.** Solo l'adattatore che lo implementa parla con Bifrost.
   Token, costi e quote si calcolano nel nostro metering, mai letti dal proxy.
3. **Admin API unica fonte di verità.** Ogni modifica di stato passa dall'Admin API. La
   dashboard è un suo client puro. Nessun file di configurazione da editare a mano, salvo
   i parametri di avvio (DB, chiave master, URL pubblico, proxy in uscita).
   ([ADR-0006](docs/adr/0006-admin-api-fonte-di-verita.md), [ADR-0067](docs/adr/0067-proxy-aziendale-in-uscita.md))
4. **Piano dati senza stato e fuori dal DB.** Il percorso caldo non interroga database in
   modo sincrono: legge lo snapshot di configurazione in memoria. Unica attesa ammessa: con
   più nodi, una chiamata allo store dei contatori all'ammissione, con tempo massimo e
   ripiego ([ADR-0042](docs/adr/0042-richieste-contate-nello-store-all-ammissione.md)).
5. **Piano di controllo fuori dal percorso critico.** Se cade, il traffico continua con
   l'ultimo snapshot noto.
6. **Multi-tenant dal primo giorno.** Ogni entità porta `tenant_id`
   (Organizzazione → Progetto → Chiave). ([ADR-0004](docs/adr/0004-tenancy-org-progetto-chiave.md))
7. **Payload: default solo metadati.** L'ereditarietà della politica di logging può solo
   restringere, mai allargare. ([ADR-0005](docs/adr/0005-logging-payload-configurabile.md))
8. **Standard aperti sui confini.** OpenAPI, OIDC, OpenTelemetry (convenzioni GenAI),
   CloudEvents, policy as code, JSON Schema. Nessun formato proprietario su un confine.
9. **Estensione solo tramite SPI.** Nuovi provider, filtri, strategie di routing e
   destinazioni di eventi si aggiungono implementando `ProviderAdapter`, `Filter`,
   `RoutingStrategy`, `EventSink`, senza toccare il nucleo. ([spec/spi.md](docs/spec/spi.md))

## Stack

- Tutto il nostro codice (piano dati e piano di controllo): **Rust** (Tokio, Axum/Hyper,
  Reqwest, SQLx, OpenTelemetry). ([ADR-0002](docs/adr/0002-rust-e-react.md))
- Console: **React + TypeScript**, Vite, shadcn/ui, i18next, client generato dalla specifica
  OpenAPI dell'Admin API. ([ADR-0017](docs/adr/0017-console-shadcn-palette-semantica.md))
- Bifrost (Go) gira come sidecar per nodo, raggiunto via HTTP locale o socket Unix.

## Convenzioni

- **Lingua:** documentazione, ADR e messaggi verso gli utenti del progetto in italiano.
  Codice, identificatori, nomi di API e commenti nel codice in inglese.
- **Contratti prima del codice:** una modifica a un'API o al modello canonico parte dalla
  specifica (`docs/spec/` e, quando esisteranno, i file OpenAPI/JSON Schema), poi il codice.
- **Decisioni:** ogni scelta architetturale nuova o cambiata diventa un ADR in
  [docs/adr/](docs/adr/README.md) usando il template. Un ADR accettato non si riscrive: si
  sostituisce con uno nuovo che lo dichiara superato.
- **Documentazione viva:** se un cambiamento rende falso un documento, aggiornalo nello
  stesso commit. Le domande aperte vivono in [docs/open-questions.md](docs/open-questions.md).
- **Git:** lavora su un branch, commit in stile Conventional Commits
  (`docs:`, `feat:`, `fix:`, `chore:`...), integrazione su `main` tramite pull request.
- **Segreti:** mai chiavi, token o credenziali nel repository, nemmeno di test reali.

## Comandi

- Validare schema e casi del modello canonico (richiede `jsonschema` >= 4.18):
  `python3 spec/tools/validate_canonical.py spec/schemas/canonical/0.2 spec/fixtures/canonical/0.2`
- Controllare i file OpenAPI e i casi dei dialetti (richiede anche PyYAML):
  `python3 spec/tools/check_openapi.py spec/openapi/inference.yaml --fixtures spec/fixtures/canonical/0.2`
  e `python3 spec/tools/check_openapi.py spec/openapi/admin.yaml` (idem per `distribution.yaml`)
- Validare snapshot, eventi, prove per i nodi e uscita di `lgw` (richiede anche `cryptography` e PyYAML):
  `python3 spec/tools/validate_documents.py`
- Linter OpenAPI standard: `npx @redocly/cli@2 lint spec/openapi/*.yaml`
- Test citati in `docs/security.md` e azioni della CI fissate: `python3 spec/tools/check_security.py`

- Rust: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace` (i test su PostgreSQL girano solo con `LGW_TEST_DATABASE_URL`,
  vedi [development.md](docs/development.md#verifiche))
- Console (in `console/`): `npm run lint`, `npm run typecheck`, `npm test`, `npm run build`
- Dipendenze di sviluppo: `docker compose -f deploy/dev/compose.yaml up -d`

I contratti eseguibili stanno in [spec/](spec/README.md). La console usa solo i ruoli della
palette semantica e le chiavi di traduzione, mai colori o testi fissi
([dettagli](docs/development.md#console)).

## Mantenere questo file

Tienilo breve (sotto ~8 KB): viene caricato per intero all'avvio da tutti gli strumenti.
I dettagli vanno nei documenti in `docs/`, qui solo il rimando.
