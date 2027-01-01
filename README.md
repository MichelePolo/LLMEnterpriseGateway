# LLM Enterprise Gateway

Gateway LLM vendor-neutral: un'unica API REST per far usare a software esterni provider
remoti (Anthropic, OpenAI, xAI, Google) e modelli ospitati in casa (vLLM, Ollama,
LM Studio), con identità, quote, policy, audit e osservabilità centralizzati e
configurabili da una dashboard web.

**Stato:** la 0.5.0 è il primo rilascio pubblico, e chiude la fase 7 della
[roadmap](docs/roadmap.md). Le versioni sono ancora 0.x: API e formati possono cambiare
da una versione minore all'altra, e il [changelog](CHANGELOG.md) lo dice. Ogni versione è
fra i [rilasci](https://github.com/MichelePolo/LLMEnterpriseGateway/releases), con le
immagini container, il comando `lgw` e la guida d'installazione.

La fase 8, chiusa il 2026-12-30, ha aggiunto la verificabilità: un'applicazione dichiara
dove possono andare i suoi dati e riceve la prova di dove sono andati
([roadmap](docs/roadmap.md#fase-8-verificabilità-fatta)). Le sue cinque parti sono uscite
dalla 0.6.0 alla 0.10.0:

- **Vincoli e ricevuta.** Il nodo applica i vincoli della richiesta, scrive la ricevuta di
  ogni risposta, che l'Admin API rilegge dal ledger, e mostra in anteprima il piano di una
  richiesta senza chiamare nessun provider.
- **Prova di confinamento.** `lgw confine` esegue i test di un'applicazione in un
  container dove l'unica strada è il gateway, riporta ogni altro tentativo e legge le
  ricevute delle sue richieste ([applications.md](docs/applications.md)).
- **Prove di capacità.** Verificano su un modello vero quello che il suo deployment
  dichiara: strumenti, output strutturato, immagini, ragionamento. Le esegue un nodo, solo
  su richiesta, e la console mostra le capacità smentite e le corregge con «Applica»
  ([capability-tests.md](docs/spec/capability-tests.md)).
- **Operazioni da agente.** `lgw diagnose` e `lgw verify`, descritti sotto.
- **Campi inoltrati.** `logprobs` e `top_logprobs` di Chat Completions arrivano ai
  deployment che li sanno restituire, da un elenco fisso nel codice; verso gli altri la
  ricevuta dice che si sono persi
  ([inference-api.md](docs/spec/inference-api.md#campi-inoltrati)).

Con la [fase 9](docs/roadmap.md#fase-9-fiducia-e-strumenti) ci sono le ricevute firmate,
verificabili anche fuori dal gateway, i guardrail, cioè le regole su dati personali, segreti e
strumenti ([guardrails.md](docs/spec/guardrails.md)), e il gateway MCP: gli strumenti approvati di
un server MCP, con la chiave del gateway e senza la credenziale del server
([mcp.md](docs/spec/mcp.md)). Della
[fase 10](docs/roadmap.md#fase-10-azienda) c'è il confronto fra due versioni della configurazione,
con il ritorno a una precedente ([versioni.md](docs/install/versioni.md)).

## Cosa fa

- **Un'API, tanti provider.** Chat Completions, Anthropic Messages, OpenAI Responses ed
  embeddings verso Anthropic, OpenAI, Google, xAI e i modelli locali, con fallback fra
  deployment, un catalogo che dice cosa sa fare ogni modello e prove che lo verificano sul
  modello vero. Ogni risposta porta una ricevuta: dove è andata la richiesta e cosa si è
  perso per strada.
- **CLI di coding di prima classe.** Claude Code e Codex passano in inoltro fedele.
  `lgw client` prepara un comando dedicato, per esempio `aider-gw`, per Claude Code,
  Codex, Aider, OpenCode e Pi, senza toccare la loro configurazione
  ([clients.md](docs/clients.md)).
- **Governo dei consumi.** Organizzazioni, progetti e chiavi; login OIDC, persone e gruppi
  dalla directory aziendale con SCIM 2.0, ruoli e audit;
  listini e costi; budget e rate limit a cascata, anche fra più nodi; policy Cedar.
- **Osservabilità.** Tracce e metriche OpenTelemetry con le convenzioni GenAI, consumi in
  un ledger, payload registrati solo se lo si chiede: di default solo i metadati. Il nodo
  passa la traccia al sidecar Bifrost, e dalla 0.12.0 `lgw install` e `lgw upgrade`
  accendono su richiesta le tracce di entrambi verso un collector HTTPS
  (`--otel-traces-endpoint`): le span di Bifrost, senza contenuti, entrano nella stessa
  traccia del nodo ([observability.md](docs/observability.md)). Sul PC di chi sviluppa,
  dalla 0.13.0, `lgw-local otel enable` aggiunge un Collector e un Jaeger locali, e la
  pagina Osservabilità della console apre la traccia di ogni tentativo a partire dalla
  ricevuta nel ledger.
- **Console web** in italiano e in inglese, dalla procedura guidata del primo avvio alla
  chat con i modelli configurati.
- **Installazione per persone e agenti.** Il comando `lgw` installa, aggiorna senza
  fermare il traffico, fa backup e ripristino. `lgw diagnose` raccoglie lo stato in un
  documento senza segreti, e `lgw verify` prova ogni modello prima e dopo un aggiornamento
  e ne confronta gli esiti. La guida è scritta anche per un agente di coding, e i suoi
  comandi girano in CI.

## Provarlo

- **Su un server Linux con Docker:** [INSTALL.md](INSTALL.md). A un agente di coding basta
  l'indirizzo di un rilascio: le note dicono dove trovare la guida, e l'agente si ferma
  solo quando serve una scelta della persona.
- **Sul proprio computer, con Ollama e una CLI di coding:**
  [docs/install/in-locale.md](docs/install/in-locale.md).

## Da dove partire

- [Visione e principi](docs/vision.md): cosa costruiamo e cosa no.
- [Mappa della documentazione](docs/README.md): tutti i documenti, una riga ciascuno.
- [Decisioni architetturali (ADR)](docs/adr/README.md): le scelte prese e perché.
- [Sviluppo](docs/development.md): struttura del codice, avvio in locale e verifiche.
- [AGENTS.md](AGENTS.md): regole per gli agenti di sviluppo (Claude Code, Codex, Antigravity).

## Licenza

Tutto il progetto, codice e contratti di [spec/](spec/), è distribuito con la
[licenza Apache-2.0](LICENSE) ([ADR-0051](docs/adr/0051-licenza-apache.md)). Le note del
codice di terzi che contengono i binari sono in `THIRD-PARTY-NOTICES.txt`, fra gli allegati
di ogni rilascio e in `/usr/share/doc/lgw/` delle immagini.

Segnalazioni e issue sono benvenute, il codice da fuori per ora no
([CONTRIBUTING.md](CONTRIBUTING.md)). Vulnerabilità: [SECURITY.md](SECURITY.md).
