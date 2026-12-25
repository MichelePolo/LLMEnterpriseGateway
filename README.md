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

La prossima fase, la 8, punta sulla verificabilità: un'applicazione dichiara dove possono
andare i suoi dati e riceve la prova di dove sono andati
([roadmap](docs/roadmap.md#fase-8-verificabilità)). È in corso: le prime due parti sono
nella 0.7.0, la terza nella 0.8.0, la quarta arriva con la prossima versione. Il nodo applica i vincoli della richiesta, scrive la
ricevuta di ogni risposta, che l'Admin API rilegge dal ledger, e mostra in anteprima il
piano di una richiesta senza chiamare nessun provider. `lgw confine` esegue i test di
un'applicazione in un container dove l'unica strada è il gateway, riporta ogni altro
tentativo e legge le ricevute delle sue richieste ([applications.md](docs/applications.md)).
Le prove di capacità verificano su un modello vero quello che il suo deployment dichiara:
strumenti, output strutturato, immagini, ragionamento. Le esegue un nodo, solo su
richiesta, e la console mostra le capacità smentite e le corregge con «Applica»
([capability-tests.md](docs/spec/capability-tests.md)).

## Cosa fa

- **Un'API, tanti provider.** Chat Completions, Anthropic Messages, OpenAI Responses ed
  embeddings verso Anthropic, OpenAI, Google, xAI e i modelli locali, con fallback fra
  deployment, un catalogo che dice cosa sa fare ogni modello e prove che lo verificano sul
  modello vero.
- **CLI di coding di prima classe.** Claude Code e Codex passano in inoltro fedele.
  `lgw client` prepara un comando dedicato, per esempio `aider-lgw`, per Claude Code,
  Codex, Aider, OpenCode e Pi, senza toccare la loro configurazione
  ([clients.md](docs/clients.md)).
- **Governo dei consumi.** Organizzazioni, progetti e chiavi; login OIDC, ruoli e audit;
  listini e costi; budget e rate limit a cascata, anche fra più nodi; policy Cedar.
- **Osservabilità.** Tracce e metriche OpenTelemetry, consumi in un ledger, payload
  registrati solo se lo si chiede: di default solo i metadati.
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
