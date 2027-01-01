# Sviluppo

Come è organizzato il codice, come si avvia in locale e quali regole seguire nella console.
Le scelte di fondo sono negli ADR [0002](adr/0002-rust-e-react.md),
[0010-0016](adr/README.md) e [0017](adr/0017-console-shadcn-palette-semantica.md).

## Struttura del repository

| Percorso | Cosa contiene |
| --- | --- |
| `crates/canonical` | Tipi Rust del [modello canonico](spec/canonical-model.md) v0.2 e test di contratto sui casi in `spec/fixtures` |
| `crates/spi` | I quattro trait di estensione: `ProviderAdapter`, `Filter`, `RoutingStrategy`, `EventSink` ([spec/spi.md](spec/spi.md)) |
| `crates/config` | Parametri di avvio e snapshot: caricamento, validazione contro lo schema, indici, hash delle chiavi, firma Ed25519 ([spec/configuration.md](spec/configuration.md)) |
| `crates/dialect-chat` | Chat Completions: dal client al canonico e ritorno (ingress) e dal canonico ai provider OpenAI-compatibili (egress) |
| `crates/dialect-messages` | Anthropic Messages: dal client al canonico (ingress, per Claude Code) e dal canonico al provider (egress) |
| `crates/dialect-responses` | OpenAI Responses: dal client al canonico (ingress, per Codex CLI) e lettura di usage ed esito della risposta del provider |
| `crates/dialect-embeddings` | Embedding OpenAI (`/v1/embeddings`): dal client al canonico e ritorno (ingress) e verso i server OpenAI-compatibili (egress), con i vettori in base64 di float32 |
| `crates/adapter-common` | Trasporto HTTP condiviso dagli adattatori: timeout, SSE, errori canonici |
| `crates/adapter-bifrost` | `ProviderAdapter` verso il sidecar Bifrost, unico crate che conosce Bifrost (invariante 2) |
| `crates/adapter-openai-compatible` | `ProviderAdapter` nativo verso Ollama, vLLM, LM Studio, per chat ed embedding |
| `crates/egress` | Regole di uscita verso le destinazioni scelte da un admin di organizzazione e il resolver DNS che le applica a ogni connessione, nel nodo e nel piano di controllo ([ADR-0038](adr/0038-controlli-di-rete-a-ogni-connessione.md)) |
| `crates/capability-tests` | Prove di capacità: la suite 0.1 compilata dentro, le richieste canoniche delle prove, la valutazione, la stima del costo e il tetto, condivise da nodo e piano di controllo ([spec/capability-tests.md](spec/capability-tests.md)) |
| `crates/provider-probe` | Prova di connessione di un provider, condivisa da nodo e piano di controllo; contenuto cifrato della richiesta per un nodo ([ADR-0035](adr/0035-prova-di-connessione-eseguita-da-un-nodo.md)) |
| `crates/policy` | Policy Cedar: schema del gateway (`spec/cedar/`, parte dei modelli e parte MCP), validazione e valutazione, usate da nodo e piano di controllo ([ADR-0026](adr/0026-policy-cedar-sulle-destinazioni.md), [ADR-0064](adr/0064-gateway-mcp.md)) |
| `crates/guardrails` | Regole sul contenuto e riconoscitori di dati personali e segreti: validazione, lettura del corpo, controllo di richieste, risposte, stream e chiamate MCP ([spec/guardrails.md](spec/guardrails.md)). Il nodo ne usa i riconoscitori anche per la redazione dei payload |
| `crates/mcp` | Regole del gateway MCP, senza I/O: catalogo approvato, modelli di indirizzo, risposte del nodo ai client nuovi e vecchi, che cosa parte verso il server e che cosa della sua risposta arriva al client ([spec/mcp.md](spec/mcp.md)). Ripete i casi del riferimento `spec/tools/mcp.py` |
| `crates/mcp-client` | Il gateway come client MCP: messaggi JSON-RPC su HTTP, con protocollo nuovo e vecchio, chiamate del nodo con le sessioni dei server vecchi, e lettura del catalogo di un server, condivisa da nodo e piano di controllo, con la richiesta cifrata per un nodo ([spec/mcp.md](spec/mcp.md#il-catalogo)) |
| `crates/gateway` | Binario `gateway`: nodo del piano dati (componenti 2-8): autenticazione, routing con fallback, metering, tracce, pull dello snapshot firmato |
| `crates/control-plane` | Binario `control-plane`: Admin API su PostgreSQL (migrazioni in `migrations/`), compilazione e distribuzione dello snapshot (componenti 9-15) |
| `crates/lgw-cli` | Binario `lgw`: installa e gestisce un'installazione su un host, per persone e agenti, prepara le CLI di coding con `lgw client` e controlla le ricevute firmate con `lgw receipt verify` ([sotto](#il-comando-lgw), [contratto](spec/lgw.md)) |
| `crates/dev-oidc` | Binario `dev-oidc`: identity provider OIDC finto per sviluppo e test, solo su loopback ([uso](#login-oidc-in-locale)) |
| `console/` | Console React (componente 16) |
| `deploy/dev/` | Docker compose delle dipendenze di sviluppo e parametri di esempio |
| `deploy/local/` | L'ambiente quotidiano sul PC: `lgw-local`, i servizi systemd, e `bifrost-config.json`, usato anche dallo sviluppo e da `lgw` ([daily-use.md](daily-use.md)) |
| `deploy/images/` | Dockerfile delle immagini di `control-plane` e `gateway` e di `lgw` statico, digest delle immagini di terzi, prove delle immagini e pubblicazione di un rilascio ([sotto](#immagini), [rilasci](#rilasci)) |
| `deploy/vm/` | La VM QEMU usa e getta della prova con un agente ([sotto](#la-prova-con-un-agente)) |
| `spec/` | Contratti eseguibili: JSON Schema, OpenAPI, casi, script di verifica |
| `deny.toml`, `about.toml` | Le regole delle dipendenze Rust (cargo-deny) e le note di terze parti (cargo-about), con le stesse licenze ammesse ([sotto](#note-di-terze-parti)) |

I crate di libreria si chiamano `lgw-*`. Un nuovo plugin è un nuovo crate che implementa
un trait di `lgw-spi` ([ADR-0016](adr/0016-plugin-compilati-nel-binario.md)).

## Prerequisiti

Rust stable (versione fissata da `rust-toolchain.toml`), Node.js 22, Docker con Compose,
Python 3 con `jsonschema`, `pyyaml` e `cryptography` per gli script dei contratti.

## Avvio in locale

```bash
docker compose -f deploy/dev/compose.yaml up -d      # PostgreSQL 16 e Bifrost
set -a; . deploy/dev/gateway.env.example; set +a     # parametri di avvio di sviluppo
cargo run -p lgw-control-plane                        # Admin API su 127.0.0.1:8081
cargo run -p lgw-gateway                              # nodo su 127.0.0.1:8088 (snapshot locale)
cd console && npm install && npm run dev              # console su localhost:5173
```

In sviluppo la console la serve Vite. Fuori dallo sviluppo la serve il `control-plane`
dallo stesso indirizzo dell'Admin API, con la console compilata dentro il binario
([ADR-0037](adr/0037-console-servita-dal-control-plane.md)):

```bash
(cd console && npm run build)                              # prima la build della console
cargo run -p lgw-control-plane --features console          # console e Admin API su 8081
```

Senza la feature `console` il binario serve solo le API, così `cargo build` e i test non
chiedono npm. La build cerca `console/dist`; `LGW_CONSOLE_DIST` indica un'altra cartella.

Per usare il gateway nel lavoro di tutti i giorni c'è un ambiente separato, che lo sviluppo
non tocca: [daily-use.md](daily-use.md).

I container di sviluppo hanno `restart: unless-stopped`: ripartono da soli dopo un riavvio
di Docker o della macchina, finché non li si ferma con `docker compose stop` o `down`.

Con più nodi serve anche lo store dei contatori: `--profile multinode` avvia Valkey, che i nodi
trovano con `GATEWAY_COUNTER_STORE_URL=redis://127.0.0.1:6379`. Gli stessi indirizzo e
profilo servono ai test dello store vero (`LGW_TEST_COUNTER_STORE_URL`, [sotto](#verifiche)).

### Prova con più nodi

```bash
docker compose -f deploy/dev/compose.yaml --profile multinode up -d valkey
python3 deploy/dev/multinode_check.py
```

Lo script prova il criterio di uscita della fase 7.4
([ADR-0042](adr/0042-richieste-contate-nello-store-all-ammissione.md)). Avvia un provider
finto, con un modello `fast` che risponde subito e uno `slow` che tiene la richiesta
aperta, e due nodi sullo stesso snapshot e sullo stesso Valkey. Poi controlla tre cose:
- una raffica divisa fra i due nodi rispetta un limite di richieste al minuto;
- un limite di richieste contemporanee vale sulla somma dei nodi;
- dopo il `SIGKILL` di un nodo i suoi posti tornano liberi entro 15 secondi.

Le chiavi sono nuove a ogni esecuzione, quindi lo si può rieseguire subito. Tutto il resto
vive in una cartella temporanea, cancellata alla fine (`--keep` la tiene, con i log dei
nodi). Senza opzioni rifà la build di debug del nodo; `--gateway` ne prova un altro
binario, `--store` un altro store. Esce con 0 se tutti i controlli passano. Non tocca
l'ambiente di tutti i giorni né lo snapshot di sviluppo.

### Bifrost in locale

Il Bifrost di sviluppo usa `deploy/local/bifrost-config.json`, la base che `lgw`
incorpora e a cui aggiunge solo l'eventuale [plugin delle tracce](observability.md#tracce-nellinstallazione).
Resta senza chiavi e senza registro delle richieste e non
tiene nulla fra un avvio e l'altro
([ADR-0034](adr/0034-bifrost-configurato-da-file-senza-chiavi-e-senza-registro.md)). Le
chiavi dei provider arrivano con ogni richiesta, come chiavi dirette
([ADR-0032](adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md)):

- con il piano di controllo, dalle credenziali salvate nei provider: dalla console, o con
  i file delle chiavi passati a `bootstrap_control_plane.py`
  ([sotto](#piano-di-controllo-in-locale));
- senza piano di controllo, dallo snapshot di `make_snapshot.py`, che le cifra per un nodo
  di sviluppo ([sotto](#prova-del-poc));
- per la verifica di fedeltà, dai file passati a `probe_bifrost.py`
  ([bifrost.md](spec/bifrost.md#ripetere-la-verifica)).

Una richiesta senza chiave riceve `provider_not_configured`. I file delle chiavi stanno
fuori dal repository e li legge solo il tuo utente. L'interfaccia di Bifrost su
http://localhost:8090 si apre con `admin` e la password di sviluppo `bifrost-dev`, ed è
utile solo per guardare: una modifica fatta lì vale fino al riavvio successivo.

Se il tuo Ollama ascolta solo su `127.0.0.1`, `-f deploy/dev/compose.ollama.yaml` mette
Bifrost nella rete dell'host. Serve solo ai controlli su Ollama di `probe_bifrost.py`
([dettagli](spec/bifrost.md#ollama)): il gateway raggiunge Ollama direttamente. La
verifica di fedeltà è in [spec/bifrost.md](spec/bifrost.md#ripetere-la-verifica).
Bifrost è pubblicato su `127.0.0.1:8090` solo per ispezionarlo; in produzione è un sidecar
raggiungibile solo dal suo nodo. Il server di sviluppo della console inoltra `/admin` al
`control-plane`.

**Dal vecchio Bifrost di sviluppo.** Fino al 2026-12-18 il Bifrost di sviluppo teneva nel
volume `lgw-dev_bifrost-data` le chiavi inserite dall'interfaccia e il testo delle
richieste. Il passaggio si fa una volta:

```bash
docker compose -f deploy/dev/compose.yaml rm -sf bifrost   # il container con il vecchio volume
docker compose -f deploy/dev/compose.yaml up -d bifrost
```

Il container va tolto prima: Compose passerebbe il vecchio volume a quello nuovo, perché
l'immagine dichiara `VOLUME /app/data`. `BIFROST_SETUP_TOKEN` in
`deploy/dev/compose.override.yaml` non serve più. Il volume resta finché non lo cancelli
con `docker volume rm lgw-dev_bifrost-data`: contiene le vecchie chiavi e il testo delle
richieste fatte fin lì, e la cancellazione non si annulla.

| Servizio | Porta locale |
| --- | --- |
| Console (Vite) | 5173 |
| `gateway` | 8088 (8080 nei container) |
| `control-plane` | 8081 |
| Bifrost | 8090 |
| PostgreSQL | 5432 |
| Valkey (profilo `multinode`) | 6379 |

## Piano di controllo in locale

Dalla fase 6.1 la configurazione può nascere tutta dall'Admin API, senza snapshot scritti a
mano. Al primo avvio il `control-plane` applica le migrazioni, crea la chiave di firma e
scrive nel log un token di setup monouso (`setup_token=lgw_setup_...`).

```bash
set -a; . deploy/dev/gateway.env.example; set +a
cargo run -p lgw-control-plane 2>&1 | tee control-plane.log
# in un altro terminale: copia il token di setup in un file, poi
python3 deploy/dev/bootstrap_control_plane.py --setup-token-file setup-token.txt \
  --anthropic-key-file ~/chiavi/anthropic --openai-key-file ~/chiavi/openai
```

Lo script completa il setup e crea, solo con l'Admin API, gli stessi modelli di
`make_snapshot.py`. Le chiavi dei due file, facoltativi, finiscono nei provider; senza,
Claude e OpenAI rispondono `provider_not_configured` finché non le salvi dalla console. Scrive in `deploy/dev` (ignorati da git) il token di accesso
dell'amministratore (`admin-token.local`), una chiave client (`control-plane-key.local`),
il token del nodo e la chiave pubblica degli snapshot. Il nodo li usa così:

```bash
GATEWAY_CONTROL_PLANE_URL=http://127.0.0.1:8081 \
GATEWAY_NODE_TOKEN="$(cat deploy/dev/node-token.local)" \
GATEWAY_SNAPSHOT_PUBLIC_KEY="$(cat deploy/dev/snapshot-public-key.local)" \
GATEWAY_SNAPSHOT_PATH=deploy/dev/node-snapshot.local.json cargo run -p lgw-gateway
```

Il nodo tiene gli eventi di consumo in attesa del piano di controllo in `deploy/dev/events/`
(accanto alla copia dello snapshot, ignorata da git) e li invia da solo; i consumi compaiono
nella pagina Consumi della console pochi secondi dopo le richieste.

Per ripartire da zero basta svuotare il database: `DROP DATABASE` e `CREATE DATABASE` su
PostgreSQL, oppure `docker compose -f deploy/dev/compose.yaml down -v`, che cancella il
volume di PostgreSQL.

Verificato il 2026-12-13 partendo da un database vuoto: un nodo senza copia locale è
pronto 0,4 secondi dopo l'avvio e serve Claude e OpenAI con la chiave creata dall'API; una
chiave revocata viene rifiutata dal nodo 44 ms dopo la risposta della revoca; con il piano
di controllo spento il nodo continua a servire, anche dopo un riavvio, dalla copia su disco
verificata; una copia manomessa viene ignorata; quando il piano di controllo torna, il nodo
si riallinea da solo in pochi secondi.

## Login OIDC in locale

Per provare il login senza Google c'è `dev-oidc`, un identity provider finto che fa entrare
senza password le email configurate. Ascolta solo su loopback e non va mai esposto.

```bash
DEV_OIDC_USERS=admin@example.com,dev@example.com cargo run -p lgw-dev-oidc
# emittente http://127.0.0.1:9000, client lgw-dev, segreto lgw-dev-secret
```

Poi, nella console (`npm run dev`, URL pubblico `http://localhost:5173` come in
`gateway.env.example`):

1. in **Installazione** aggiungi `127.0.0.1/32` alle destinazioni interne consentite:
   l'emittente passa dalle stesse regole di uscita dei provider;
2. in **Organizzazioni** assegna il dominio `example.com` all'organizzazione;
3. in **Utenti e accessi** aggiungi un identity provider di tipo «OpenID Connect generico»
   con emittente `http://127.0.0.1:9000`, client `lgw-dev` e segreto `lgw-dev-secret`;
4. esci e premi «Accedi con …» nella pagina di accesso: `dev-oidc` mostra le persone
   configurate, scegli `admin@example.com` e torni alla console con la sessione aperta.

L'emittente in `http` è ammesso solo su `localhost`, `127.0.0.1` e `[::1]`. Con Google
l'URL di reindirizzamento da registrare è quello mostrato nella scheda del provider,
`{GATEWAY_PUBLIC_URL}/admin/v1/auth/callback`. I test d'integrazione
(`crates/control-plane/tests/identity.rs`) avviano `dev-oidc` dentro il processo di test.

## Prova del PoC

Il flusso della fase 5 con provider veri, senza piano di controllo: Claude tramite la rotta
passthrough di Bifrost e Ollama sull'host.

```bash
docker compose -f deploy/dev/compose.yaml --profile observability up -d   # Bifrost, collector, Jaeger
python3 deploy/dev/make_snapshot.py --anthropic-key-file ~/chiavi/anthropic \
  --openai-key-file ~/chiavi/openai          # snapshot, chiave e token del nodo, ignorati da git
set -a; . deploy/dev/gateway.env.example; set +a
GATEWAY_NODE_TOKEN="$(cat deploy/dev/snapshot-node-token.local)" \
  OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318 cargo run -p lgw-gateway > usage.jsonl
```

Lo script scrive `deploy/dev/snapshot.local.json` con due modelli logici: `claude-fast`
(Claude Haiku via Bifrost) e `local-chat` (Ollama, con Claude come ripiego se Ollama non
risponde). Alla prima esecuzione crea anche una chiave casuale in
`deploy/dev/gateway-key.local`; nel repository resta solo l'hash della chiave di esempio.
Le chiavi dei provider viaggiano nello snapshot cifrate per un nodo di sviluppo, come
quelle del piano di controllo: il token di quel nodo lo crea lo script, alla prima
esecuzione con un file delle chiavi, in `deploy/dev/snapshot-node-token.local`. Senza i
file delle chiavi risponde solo Ollama.
Lo script aggiunge `codex-fast` (OpenAI via Bifrost, per Responses) e due alias con il nome
del modello del provider (`claude-haiku-4-5`, `gpt-5.4-nano`), perché Claude Code e Codex
scelgono i parametri dal nome del modello.
Opzioni: `--ollama-model`, `--claude-model`, `--openai-model`, `--ollama-url`, `--bifrost-url`,
`--anthropic-key-file`, `--openai-key-file`.

```bash
curl -N http://127.0.0.1:8088/v1/chat/completions \
  -H "Authorization: Bearer $(cat deploy/dev/gateway-key.local)" \
  -H 'content-type: application/json' \
  -d '{"model":"claude-fast","stream":true,"stream_options":{"include_usage":true},
       "max_tokens":40,"messages":[{"role":"user","content":"Conta da 1 a 5"}]}'
```

Ogni richiesta lascia una riga in `usage.jsonl` (l'evento di consumo) e una traccia in
Jaeger su http://localhost:16686 (servizio `lgw-gateway`). Il collector OpenTelemetry del
profilo `observability` riceve tracce e metriche su 4318: passa le tracce a Jaeger e mostra
le metriche in formato Prometheus su http://localhost:8889/metrics, aggiornate ogni
`OTEL_METRIC_EXPORT_INTERVAL` millisecondi (60 secondi se non impostato). Per vedere il fallback basta
puntare Ollama a una porta chiusa con `--ollama-url http://127.0.0.1:9`: risponde Claude e
l'evento elenca i due tentativi.

Verificato il 2026-12-12 con Claude Haiku 4.5 (testo, streaming, strumenti) e un modello
Ollama locale.

### Overhead del nodo

```bash
python3 deploy/dev/stream_overhead.py    # compila il nodo in release, poi circa 30 secondi
```

[stream_overhead.py](../deploy/dev/stream_overhead.py) avvia un provider finto e un nodo
in build di release, con uno snapshot locale che usa l'adattatore nativo. Poi manda le
stesse richieste per due strade, alternandole: direttamente al provider e attraverso il
nodo. La differenza è l'overhead del nodo. Nello streaming ogni frammento porta l'istante
in cui il provider l'ha scritto, e il client misura quanto ci mette ad arrivare.
`--json FILE` salva i risultati.

Tre giri il 2026-12-20 sul PC di sviluppo, con il nodo senza esportatore OpenTelemetry e
senza store dei contatori. Ogni giro fa 500 richieste senza streaming e 40 in streaming per
strada e per modo; la tabella dà il più basso e il più alto dei tre giri:

| Cosa | In più col nodo, p50 | p95 |
| --- | --- | --- |
| Richiesta intera senza streaming | 0,09–0,12 ms | 0,19–0,21 ms |
| Ritardo di ogni frammento, uno ogni 5 ms | 0,24–0,27 ms | 0,37–0,41 ms |
| Tempo al primo frammento, uno ogni 5 ms | 0,85–0,90 ms | 1,38–1,44 ms |
| Tempo al primo frammento, 2000 frammenti senza pause | 1,75–2,09 ms | 2,25–2,40 ms |

- **Frammenti al secondo.** A raffica il nodo ne passa 142–155 mila, contro i 160–207 mila
  della strada diretta, dove il limite è il provider finto in Python.
- **Connessioni.** Il nodo riusa la connessione verso il provider, anche dopo uno stream:
  lo script conta le connessioni che il provider riceve.
- **Cosa vuol dire.** Con un modello vero il primo token arriva dopo centinaia di
  millisecondi e gli altri ogni 10–50 ms: il nodo aggiunge meno di un millisecondo al
  primo e circa un quarto di millisecondo a ognuno degli altri.
- **Cosa non comprende.** Né Caddy né Bifrost: per i provider remoti c'è anche il salto
  verso il sidecar.
- **La misura del 2026-12-12.** Dava 0,05 ms a p50 senza streaming, con un altro provider
  finto e senza uno script da ripetere: questi numeri la sostituiscono.

#### Tempi dei guardrail

```bash
cargo run --release -p lgw-guardrails --example timing    # pochi secondi
```

[timing.rs](../crates/guardrails/examples/timing.rs) esegue le regole nel processo, senza
nodo, su documenti e sorgenti di questo repository. Mediana di 200 giri, il 2026-12-31 sul PC
di sviluppo (il 95° percentile è quasi uguale):

| Che cosa legge | Tutti i riconoscitori | Più 10 espressioni |
| --- | --- | --- |
| Una richiesta di 10 KB | 0,02 ms | 0,03 ms |
| Una richiesta di 100 KB | 0,3 ms | 0,4 ms |
| Una richiesta di 1 MB | 6 ms | 6,7 ms |
| Un frammento di stream, con la coda piena | 0,007 ms | 0,018 ms |

Sono meno della stima dell'[ADR-0063](adr/0063-guardrail-sul-contenuto.md#7-quanto-costa).
Non comprendono la lettura del JSON, che il nodo ripete quando c'è una regola. Un'espressione
più complessa costa di più, sempre in tempo lineare.

#### Costo della firma

Il nodo firma la ricevuta di ogni risposta
([ADR-0061](adr/0061-ricevute-firmate.md)). [receipt_check.py](../deploy/images/receipt_check.py)
con `--measure` confronta due nodi uguali, uno che firma e uno con la chiave revocata, che
quindi non firma, con le stesse richieste alternate fra i due. La differenza comprende la
firma, l'impronta del corpo, i due header e la ricevuta nell'evento.

Tre giri il 2026-12-31 sul PC di sviluppo, con le immagini di release; la tabella dà il più
basso e il più alto dei tre:

| Corpo della richiesta | In più con la firma, p50 | p95 |
| --- | --- | --- |
| 176 byte | 0,03–0,04 ms | 0,02–0,04 ms |
| 100 KB | 0,09–0,11 ms | 0,09–0,12 ms |
| 1 MB | 0,45–0,51 ms | 0,39–0,48 ms |

La parte fissa è la firma, il resto è SHA-256, che cresce con il corpo: circa mezzo
millisecondo per MB, come stimava l'ADR. Con un modello vero, che risponde in centinaia di
millisecondi, non si nota. L'overhead [qui sopra](#overhead-del-nodo) è stato misurato prima
delle ricevute firmate, quindi non la comprende.

### Claude Code e Codex verso il gateway

Claude Code e Codex vanno lanciati con una configurazione separata: con la propria, Claude Code
manda il token del login claude.ai al posto della chiave del gateway e Codex usa il login
ChatGPT. Le cartelle `cc-config` e `codex-home` sono di sola prova, fuori dal repository.

```bash
K=$(cat deploy/dev/gateway-key.local)
env -u ANTHROPIC_API_KEY CLAUDE_CONFIG_DIR=$HOME/.lgw/cc-config \
  ANTHROPIC_BASE_URL=http://127.0.0.1:8088 ANTHROPIC_AUTH_TOKEN=$K \
  claude --model claude-haiku-4-5
```

Per Codex, in `$HOME/.lgw/codex-home/config.toml`:

```toml
model = "gpt-5.4-nano"
model_provider = "lgw"

[model_providers.lgw]
name = "LLM Enterprise Gateway"
base_url = "http://127.0.0.1:8088/v1"
env_key = "LGW_API_KEY"
wire_api = "responses"
```

```bash
env -u OPENAI_API_KEY CODEX_HOME=$HOME/.lgw/codex-home LGW_API_KEY=$K codex
```

Per Aider, la CLI Chat Completions di riferimento (`BROWSER=true` evita che al primo
avvio apra le note di rilascio nel browser):

```bash
env -u OPENAI_API_KEY -u OPENAI_BASE_URL BROWSER=true OPENAI_API_BASE=http://127.0.0.1:8088/v1 OPENAI_API_KEY=$K \
  aider --model openai/claude-fast --no-show-model-warnings
```

Ogni turno lascia un evento di consumo con i token in cache e di ragionamento; gli span di
Claude Code e Codex hanno `lgw.faithful = true`.

## Verifiche

Le stesse che esegue la CI ([.github/workflows/ci.yml](../.github/workflows/ci.yml)):

```bash
python3 spec/tools/validate_canonical.py spec/schemas/canonical/0.2 spec/fixtures/canonical/0.2
python3 spec/tools/check_openapi.py spec/openapi/inference.yaml --fixtures spec/fixtures/canonical/0.2
python3 spec/tools/check_openapi.py spec/openapi/admin.yaml
python3 spec/tools/check_openapi.py spec/openapi/distribution.yaml
npx @redocly/cli@2 lint spec/openapi/*.yaml
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
LGW_TEST_DATABASE_URL=postgres://gateway:gateway-dev@127.0.0.1:5432/gateway \
LGW_TEST_COUNTER_STORE_URL=redis://127.0.0.1:6379 \
LGW_TEST_CONFINE_BASE=ubuntu:26.04 \
  cargo test --workspace                           # con PostgreSQL, Valkey e Docker veri
python3 spec/tools/validate_documents.py          # snapshot ed eventi di consumo
cd console && npm run lint && npm run typecheck && npm test && npm run build
cargo clippy -p lgw-control-plane --all-targets --features console -- -D warnings
cargo test -p lgw-control-plane --features console --test console   # dopo la build della console
python3 spec/tools/check_security.py              # test citati in security.md, azioni, immagini e download fissati, permessi dei workflow, licenze uguali in deny.toml e about.toml
```

Dipendenze e segreti hanno un workflow loro, [sotto](#sicurezza-di-dipendenze-e-ci); le
immagini anche, [sotto](#immagini).

`crates/control-plane/tests/admin_api.rs` prova l'Admin API e la distribuzione su un
PostgreSQL vero, creando un database nuovo per ogni test (lo saltano se
`LGW_TEST_DATABASE_URL` manca; in CI c'è un servizio PostgreSQL). Le query sono SQLx a
runtime, senza le macro che controllano il SQL alla compilazione: la build non ha bisogno
di un database.

`crates/gateway/src/counters.rs` prova gli script dello store dei contatori su un Valkey
vero quando c'è `LGW_TEST_COUNTER_STORE_URL` (in CI c'è un servizio Valkey): ogni
esecuzione usa chiavi sue, `lgw:test:<uuid>:*`, che scadono da sole. Lo stesso contratto
gira sempre sullo store in memoria che usano gli altri test del limiter.

`crates/lgw-cli/tests/confine.rs` prova `lgw confine` con Docker vero quando c'è
`LGW_TEST_CONFINE_BASE`: un finto gateway sul loopback, l'applicazione in `busybox`, la
sentinella nell'immagine della variabile. Il `lgw` dei test è collegato alla glibc e non
gira nell'immagine minima delle release, che vuole un eseguibile statico: la variabile
nomina un'immagine con una glibc recente almeno quanto quella dell'host (`ubuntu:26.04`,
in CI e per un host con Ubuntu 24.04 o 26.04; su un host più nuovo serve un'immagine più
nuova). Il test
la passa a `lgw` come `LGW_CONFINE_SENTINEL_BASE`, la stessa variabile che serve per
provare a mano una build di sviluppo:

```bash
cargo build -p lgw-cli
LGW_CONFINE_SENTINEL_BASE=ubuntu:26.04 target/debug/lgw confine --image busybox:1.37 \
  --key-file <chiave> --url http://127.0.0.1:9088 -- wget -qO- http://lgw-gateway:9088/v1/models
```

Ogni file in `tests/` diventa un eseguibile intero, con dentro tutto il crate: con le
informazioni di debug complete la build riempie il disco del runner. Per questo la CI
compila con `CARGO_PROFILE_DEV_DEBUG=line-tables-only` (nei backtrace restano file e riga)
e alla fine del job stampa lo spazio rimasto.

`crates/canonical/tests/fixtures.rs` è il gemello Rust di `validate_canonical.py`: valida
ogni caso contro lo JSON Schema, controlla che i tipi Rust lo rileggano e lo riscrivano
identico e verifica le regole d'ordine degli stream. Se cambia lo schema, i tipi devono
cambiare nello stesso commit.

`crates/guardrails/tests/vectors.rs` fa lo stesso con i guardrail: legge ogni caso di
`spec/fixtures/guardrails` con i parser dei dialetti, come il nodo, e vuole la risposta del
[valutatore di riferimento](../spec/tools/guardrails.py). Una regola che cambia si cambia prima lì.

## Sicurezza di dipendenze e CI

[security.yml](../.github/workflows/security.yml) gira a ogni modifica e ogni lunedì
mattina. Per rifare i suoi controlli in locale servono
[cargo-deny](https://github.com/EmbarkStudios/cargo-deny) e
[gitleaks](https://github.com/gitleaks/gitleaks), nelle versioni scritte nel workflow:

```bash
cargo deny --locked check -D advisory-not-detected -D license-not-encountered
(cd console && npm audit)
gitleaks git --log-opts=--all --redact .           # ogni commit, non solo l'ultimo
```

- **Un avviso su una dipendenza.** Prima si aggiorna la dipendenza. Se un aggiornamento non
  c'è e l'avviso non ci riguarda, si aggiunge a `ignore` in [deny.toml](../deny.toml) con
  il motivo e con ciò che deve cambiare perché la voce se ne vada. Quando non corrisponde
  più a niente il controllo fallisce, e la voce si toglie.
- **Una licenza nuova.** Entra in `allow` solo se chiede al più la nota di copyright, e
  con lei in `about.toml` ([note di terze parti](#note-di-terze-parti)).
- **Un valore finto che gitleaks segnala.** Si aggiunge a
  [.gitleaks.toml](../.gitleaks.toml) una voce con la sua regola e i suoi file, mai un
  percorso intero senza regola. I token finti dei test restano più corti di quelli veri
  (40 caratteri dopo il prefisso), così la regola `lgw-token` non li prende.
- **Un test citato in [security.md](security.md) cambia nome.** `check_security.py` ferma la
  CI finché la tabella delle minacce non nomina quello nuovo.

**Azioni fissate.** Ogni `uses:` dei workflow punta a un commit, con la versione nel
commento. Per aggiornarne una si legge il commit del tag nuovo e si sostituiscono hash e
commento:

```bash
gh api repos/actions/checkout/commits/v5 --jq .sha
```

`cargo-deny` e gitleaks si aggiornano cambiando versione e hash in `security.yml`; l'hash
è quello pubblicato con la release.

**Immagini fissate.** Le immagini di base del Dockerfile e quelle di terzi di
un'installazione (Caddy, PostgreSQL, Bifrost, Valkey, in
[third-party.json](../deploy/images/third-party.json)) puntano a un digest, con il tag
accanto. Per aggiornarne una si legge il digest del tag nuovo e si sostituiscono tag e
digest; `check_security.py` rifiuta un'immagine senza digest:

```bash
docker buildx imagetools inspect docker.io/library/postgres:<tag> --format '{{json .Manifest.Digest}}'
```

## Immagini

Il [Dockerfile](../deploy/images/Dockerfile) costruisce le due immagini del gateway
([ADR-0045](adr/0045-rilasci-release-please-e-immagini.md)), dalla radice del repository:

```bash
docker build -f deploy/images/Dockerfile --target control-plane -t lgw/control-plane:smoke .
docker build -f deploy/images/Dockerfile --target gateway -t lgw/gateway:smoke .
python3 deploy/images/smoke.py                     # le avvia e le prova
```

- Uno stadio costruisce la console, uno compila i due binari con
  `cargo build --release --locked`: il `control-plane` ha la console dentro
  ([ADR-0037](adr/0037-console-servita-dal-control-plane.md)).
- Le immagini finali sono `distroless/cc` di Debian 13: la libreria C, i certificati e
  nient'altro, senza shell. Girano come utente 65532, non root, e non dichiarano volumi.
- Il `gateway` tiene la copia dello snapshot e il buffer degli eventi in `/var/lib/lgw`.
- Il Rust della build è quello dell'immagine, non lo `stable` di `rust-toolchain.toml`:
  così la stessa build dà lo stesso binario anche fra un mese.
- Il contesto della build è un elenco di ciò che entra
  ([.dockerignore](../.dockerignore)): crate, `spec/` e console, nessun file locale.
- Le due immagini portano in `/usr/share/doc/lgw/` la nostra `LICENSE` e le note di terze
  parti ([sotto](#note-di-terze-parti)).

### Note di terze parti

Chi riceve i binari riceve anche il codice di terzi che contengono, con le sue licenze
([ADR-0051](adr/0051-licenza-apache.md)). Le note stanno in un file,
`THIRD-PARTY-NOTICES.txt`, scritto dallo stadio `notices` del Dockerfile in due parti:
- **le crate** dei tre binari, con [cargo-about](https://github.com/EmbarkStudios/cargo-about)
  e la configurazione di [about.toml](../about.toml): per ogni testo di licenza, le crate
  che lo usano. cargo-about si scarica dalla sua release, con l'hash nel Dockerfile, e
  lavora senza rete sui sorgenti appena scaricati da `cargo fetch`: stesso `Cargo.lock`,
  stesso file. Le crate senza un file di licenza hanno il testo standard, con i loro
  autori al posto della riga di copyright;
- **i pacchetti npm della console**, dal plugin di Vite in
  [console/notices.ts](../console/notices.ts): solo quelli il cui codice o i cui file (il
  font Geist) finiscono nel bundle, non gli strumenti di build. La build della console
  fallisce su una licenza fuori dall'elenco del plugin o su un pacchetto senza file di
  licenza: è il controllo delle licenze npm, e gira in CI con la build.

Per rigenerarle e leggerle in locale:

```bash
docker build -f deploy/images/Dockerfile --target third-party-notices --output type=local,dest=dist .
```

Le licenze ammesse per le crate sono le stesse in `deny.toml` e in `about.toml`, e
`check_security.py` lo controlla. Una licenza nuova entra nei due file insieme, e in
`console/notices.ts` se arriva da npm. cargo-about si aggiorna come cargo-deny: versione e
hash pubblicato nel Dockerfile.

`smoke.py` avvia PostgreSQL, il piano di controllo e un nodo in container e controlla:
utente non root, console con la Content-Security-Policy, token di setup nel file con
permessi 600 e non nel log, setup e registrazione del nodo, snapshot firmato arrivato al
nodo, una prova di capacità da capo a fondo, arresto con `docker stop` e codice 0. Per la
prova di capacità lo script fa da Ollama finto: risponde come un modello capace ma sbaglia
sempre il colore delle immagini. Il deployment dichiara le immagini, il nodo prende la
prova dal piano di controllo, la esegue attraverso il suo adattatore e restituisce gli
esiti; l'Admin API deve mostrare le immagini smentite e le altre capacità confermate, e
«Applica» deve toglierle dal deployment ([criterio d'uscita della
8.3](roadmap.md#fase-83-prove-di-capacità-fatta)). Segreti casuali, in file temporanei, mai
stampati; alla fine rimuove tutto.

In CI lo fa [images.yml](../.github/workflows/images.yml): sulle pull request che toccano
le immagini, `lgw`, la guida d'installazione, le note di terze parti, il workflow del
rilascio, `Cargo.lock` o il toolchain, e su `main` dopo
ogni merge che cambia il codice. Dopo la prova di fumo fa la prova generale del rilascio
([sotto](#rilasci)), poi le prove d'installazione e d'aggiornamento di `lgw`
([sotto](#il-comando-lgw)), quella di confinamento e quella delle ricevute firmate. Il job dura una ventina di minuti, quasi tutti per le build:
per questo non gira su ogni pull request.

## Il comando `lgw`

`lgw` ([ADR-0044](adr/0044-comando-lgw.md), [contratto](spec/lgw.md)) è il comando che
installa e gestisce un'installazione su un server o sul computer della persona, con le
immagini dei rilasci, e con `lgw client` prepara le CLI di coding. È diverso
da `lgw-local` ([daily-use.md](daily-use.md)), lo script del PC di Michele che compila
dai sorgenti.

```bash
cargo build -p lgw-cli                              # target/debug/lgw
target/debug/lgw version
target/debug/lgw check --dir /tmp/lgw-prova --public-url http://127.0.0.1:8443 --tls off
```

- Le immagini di `control-plane` e `gateway` le conosce dalla build: il job del rilascio
  compila `lgw` con `LGW_CONTROL_PLANE_IMAGE` e `LGW_GATEWAY_IMAGE`, fissate per digest.
  Senza, è una build di sviluppo: `version` elenca solo le immagini di terzi, e i comandi
  che installano escono con `internal.error`.
- Le immagini di terzi vengono da [third-party.json](../deploy/images/third-party.json),
  letto alla compilazione.
- I codici d'errore e d'uscita stanno in `crates/lgw-cli/src/report.rs`. Un test li
  confronta con le tabelle di [lgw.md](spec/lgw.md), e i test in `crates/lgw-cli/tests`
  eseguono il binario e validano ogni uscita `--json` contro lo schema.
- I test di `cargo test` non toccano l'host: Docker, porte e disco passano da un trait
  che i test sostituiscono, Admin API e registro da un server finto su 127.0.0.1. I file
  dell'installazione (`compose.yaml`, Caddyfile, file d'ambiente) sono funzioni pure dello
  stato, con le chiavi YAML in ordine: lo stesso stato dà sempre gli stessi byte, ed è
  così che `install` vede che non c'è nulla da cambiare.

Comandi già pronti: tutti quelli del [contratto](spec/lgw.md). `upgrade` e `rollback`
portano l'installazione alla versione registrata in `state.json` con gli stessi passi
(`converge` in `upgrade.rs`): piano di controllo, poi un nodo di quella versione
nell'altro slot, poi Caddy. Ogni slot ha in `state.json` la versione e le immagini del
proprio nodo, così un comando interrotto si riprende ripetendolo.

`LGW_BUILD_VERSION` e `LGW_RELEASES_URL`, alla compilazione, cambiano la versione di
`lgw` e il posto dei rilasci: servono solo alla prova dell'aggiornamento, che compila due
versioni dagli stessi sorgenti.

`restore` sostituisce il database in una sola transazione. `pg_restore` trasforma il
dump in SQL, e `psql` lo esegue dopo `BEGIN` e lo svuotamento dello schema `public`;
`lgw` manda `COMMIT` solo se `pg_restore` ha letto tutto il dump. Se si ferma prima,
`psql` arriva alla fine dell'input senza `COMMIT`, e PostgreSQL annulla tutto. Dopo il
ripristino il nodo passa all'altro slot e parte senza la copia dello snapshot
(`services.rs`).

**La prova dell'installazione.** Con le immagini della prova di fumo
([sopra](#immagini)):

```bash
python3 deploy/images/install_check.py
```

Lo script avvia un registro locale su 127.0.0.1 e ci carica le due immagini, così hanno
un digest come quelle di un rilascio, e compila `lgw` con quei digest in
`target/install-check`. Poi installa davvero, con `--tls off` e `--valkey` su una porta
libera, in una cartella temporanea, e controlla:

- i servizi di `status`, Caddy davanti a console, Admin API e nodo, il nodo che usa
  Valkey, i log e le impostazioni scritte dall'installazione;
- che nessun segreto stia fuori da `secrets/` o in un'uscita di `lgw`, e che il token di
  setup sia cancellato;
- che una seconda `install` non cambi nulla, che opzioni diverse siano rifiutate, che
  dopo `uninstall` la stessa `install` riporti tutto con i dati, e che
  `uninstall --purge-data` chieda `--confirm` e poi tolga anche i volumi;
- `backup`, poi una modifica e due `restore`: il nodo passa allo slot b e torna allo
  slot a, la modifica sparisce, e nessun nodo rifiuta gli snapshot del piano di
  controllo ripristinato;
- `reload` mentre una long poll del nodo passa da Caddy: la richiesta arriva in fondo;
- un'installazione con `--tls files` e un certificato fatto con `openssl`, rinnovato per
  rinomina come fa certbot: con `reload` Caddy usa quello nuovo senza interrompere la
  richiesta in corso, e una chiave che non combacia lascia in uso quello di prima. Con
  quella chiave `reconfigure` verso un'altra porta è rifiutato da Caddy, e piano di
  controllo, Caddy e `state.json` restano com'erano; con la chiave giusta tutto passa
  all'URL nuovo, `gateway_url` compreso. Serve la porta 80 libera, che Caddy prende per il
  redirect a HTTPS: sul PC, se è occupata, la prova si salta; in CI no.

Ogni uscita `--json` è validata con lo schema. Alla fine toglie container, volumi,
registro e cartella. Sul PC dura un paio di minuti, quasi tutti per la compilazione. In CI
gira in [images.yml](../.github/workflows/images.yml), dopo la prova di fumo, insieme alla
prova dell'aggiornamento.

**La prova dell'aggiornamento.** Con le stesse immagini:

```bash
python3 deploy/images/upgrade_check.py
```

Carica nel registro locale due versioni delle immagini, con digest diversi, e compila
due `lgw` (0.90.0 e 0.91.0) che cercano i rilasci su un server finto con la forma
dell'API di GitHub. Installa la 0.90.0 e prova gli errori di `upgrade`: versione più
vecchia, rilascio che non c'è, checksum sbagliato. Poi aggiorna con il `lgw` della
0.90.0, che scarica quello della 0.91.0 e gli passa il comando, e intanto chiede `/v1`
ogni 50 ms attraverso Caddy: nessuna richiesta deve andare persa. Infine simula una
migrazione e torna indietro con `rollback`, che ripristina il database.

Caddy non scrive nel log i controlli di salute dei nodi: con uno slot spento sarebbe una
riga al secondo. La prontezza degli slot la mostra `lgw status`.

**La prova della guida.** La [guida d'installazione](../INSTALL.md) la esegue un
agente, così com'è scritta: la prova esegue i suoi comandi allo stesso modo.

```bash
python3 deploy/images/guide_check.py
```

Lo script prepara registro e immagini come la prova dell'installazione, e compila `lgw`
in `target/guide-check` con i rilasci su un server finto con la forma di GitHub: i link
diretti che la guida usa e l'API che usa `lgw`, tutti e due con il rinvio dei file a un
altro host. Il server annota ogni richiesta, e la prova controlla che nessuna porti un
token: rilasci e immagini sono pubblici. Poi, con una
HOME temporanea, esegue nell'ordine i blocchi `sh` delle pagine di `docs/install/`, ognuno
in una bash nuova, come un agente che non conserva la shell fra un comando e l'altro. Il
provider è un Ollama finto sull'host, con la sua API e quella di OpenAI. Il suo catalogo
ha un modello con gli strumenti e un contesto fissato, e uno caricato con il contesto
predefinito del server. La prova controlla che `provider.md` porti le capacità del primo
nel deployment e il contesto predefinito nel provider.

Un blocco si cambia solo con un marcatore `<!-- prova: <nome> -->` sulla riga prima:
- `scelte`, `ollama`, `provider`, `prezzi`, `cli`, `versione` e `nuove-scelte` sono le
  risposte della persona ai punti di sosta, e lo script le sostituisce con le sue. Con
  `ollama` l'indirizzo è quello dell'Ollama finto; con `cli` la CLI è Pi, e `lgw client`
  ne scrive il lanciatore nella HOME della prova. Con `nuove-scelte`, `reconfigure`
  sposta l'installazione su un'altra porta, e le pagine dopo usano quella;
- `conferma` è il piano di un'operazione H5: il blocco deve uscire con 3 e
  `confirmation.required`;
- `salta` è un blocco che la prova non esegue, come il `rollback`, provato da
  `upgrade_check.py`;
- un altro nome lascia il blocco com'è, e dà ai controlli la sua uscita.

Controlla i risultati che ogni pagina promette, che nessun segreto finisca nelle uscite
o fuori da `secrets/`, e alla fine che la disinstallazione tolga tutto. Una pagina nuova
della guida va aggiunta a `PAGES`, con i suoi controlli. In CI gira in
[images.yml](../.github/workflows/images.yml), dopo le altre due prove.

**La prova di confinamento.** Il criterio d'uscita della 8.2
([roadmap](roadmap.md#fase-82-prova-di-confinamento-fatta)): l'applicazione d'esempio di
[examples/confine/](../examples/confine/README.md) contro un gateway vero.

```bash
LGW_CONFINE_SENTINEL_BASE=ubuntu:26.04 python3 deploy/images/confine_check.py
```

Lo script installa come la prova della guida, eseguendo solo `installazione.md`,
`primo-avvio.md` e `provider.md`, con lo stesso Ollama finto, ospitato in casa. Crea una
chiave come [applications.md](applications.md) e un token personale per le ricevute, poi
esegue l'applicazione con `lgw confine` tre volte:

- con il gateway e `--require-local`: la prova passa, le ricevute del ledger contano una
  richiesta locale, e `GET /usage/receipts` mostra il vincolo `local` che l'applicazione
  dichiara;
- con `--gateway-unavailable` e il ripiego verso un provider finto: uscita `7`, e il
  rapporto nomina nome, porta 443 e SNI;
- con `--gateway-unavailable` senza ripiego: la prova passa, con il codice d'uscita
  dell'applicazione.

In CI gira con `--lgw` e il `lgw` statico della prova del rilascio: la sentinella sta
nell'immagine minima dei rilasci, come per chi usa `lgw confine`. In locale, senza un
`lgw` statico, la sentinella gira nell'immagine di `LGW_CONFINE_SENTINEL_BASE`, come nei
test di `confine.rs`. Alla fine lo script toglie anche le immagini che ha scaricato lui,
quella di Python e quella della sentinella. La prova con `--require-local` aspetta le
ricevute per almeno 70 secondi: lo script dura qualche minuto.

**La prova delle ricevute firmate.** Il criterio d'uscita della 9.1
([roadmap](roadmap.md#fase-91-ricevute-firmate-fatta)): la ricevuta di una risposta vera,
verificata da chi ha solo la chiave pubblica.

```bash
docker build -f deploy/images/Dockerfile --target lgw --output type=local,dest=dist .
python3 deploy/images/receipt_check.py --lgw dist/lgw
```

Lo script parte dallo stesso ambiente di `smoke.py`, con un provider finto ospitato in casa.
Manda una richiesta, conserva ricevuta, sale e corpo, scarica l'elenco pubblico delle chiavi
e verifica con `lgw receipt verify` in un container **senza rete**, che contiene solo `lgw` e
quei file. Poi controlla che:

- ogni claim, cambiato da solo, renda la ricevuta non valida, e che un altro corpo non passi;
- dopo una rotazione valgano la ricevuta di prima e quella nuova, con due chiavi diverse;
- dopo la revoca della chiave nuova la sua ricevuta non valga più, e quella di prima sì.

Dura meno di un minuto. In CI gira con il `lgw` statico della prova del rilascio. Con
`--measure` misura quanto costa la firma ([sopra](#costo-della-firma)).

**La prova del gateway MCP.** Il criterio d'uscita della 9.3
([roadmap](roadmap.md#fase-93-gateway-mcp-fatta)): un client usa lo strumento di un server MCP
attraverso il gateway, senza vedere la credenziale del server.

```bash
python3 deploy/images/mcp_check.py --lgw dist/lgw
python3 deploy/images/mcp_check.py --lgw dist/lgw --cli claude-code --cli codex
```

Nello stesso ambiente, due server MCP finti, uno per protocollo, offrono tre strumenti: due si
approvano, e uno di questi lo vieta una policy. Lo script li chiama con i due protocolli dei
client e controlla gli elenchi, le chiamate rifiutate, il ledger e che nessuna credenziale passi
da una parte all'altra. Dura meno di un minuto.

Con `--cli` lancia anche la CLI vera, con una HOME sua: la configurazione della persona non si
legge. Il modello è finto, quindi non costa. In CI gira senza `--cli`: va ripetuto a mano quando
cambia `/mcp`, `lgw client` o la versione di una CLI.

**La prova del proxy in uscita.** Il criterio d'uscita della 10.2
([roadmap](roadmap.md#fase-102-proxy-aziendali-in-uscita-fatta)): su una rete senza uscita, tutto
passa dal proxy e le destinazioni vietate restano vietate
([ADR-0067](adr/0067-proxy-aziendale-in-uscita.md)).

```bash
python3 deploy/images/proxy_check.py --lgw dist/lgw --registry lgw-registry
```

Serve l'`lgw` di una [prova di rilascio](#rilasci) e il registro su cui `publish.py` ha caricato le
immagini: `--registry` è il nome del suo container. L'host è un Docker dentro un container, su una
rete interna: non tocca `/opt/lgw` della macchina. Accanto,
[proxy_world.py](../deploy/images/proxy_world.py) fa da proxy con password e da provider,
Anthropic e identity provider finti, con certificati di una CA della prova. Lo script installa,
chiama i modelli dal nodo e da Bifrost, fa un login, prova le destinazioni vietate e cambia la
password del proxy. Il proxy scrive ogni connessione, quindi i controlli guardano chi è passato
davvero. Le immagini di terzi e il catalogo di Bifrost arrivano da Internet, attraverso il proxy.
Dura circa due minuti.

## Rilasci

Versione, changelog, tag e GitHub Release li fa release-please
([ADR-0045](adr/0045-rilasci-release-please-e-immagini.md)), con
[release.yml](../.github/workflows/release.yml),
[release-please-config.json](../release-please-config.json) e
[.release-please-manifest.json](../.release-please-manifest.json).

- C'è una versione sola per tutto il repository: workspace Cargo (con i crate in
  `Cargo.lock`), console, immagini e `lgw`. Il tag è `vX.Y.Z`.
- In `0.x` un `feat` sposta la minore e un `fix` la patch. `docs`, `ci`, `chore`,
  `refactor` e `test` non fanno un rilascio e non entrano nel changelog.
- Dopo ogni merge in `main`, release-please aggiorna la pull request di rilascio,
  `chore(main): release X.Y.Z`, con il changelog e le versioni nei file. Il merge di quella
  pull request è il rilascio. Versioni, changelog e tag non si cambiano a mano: il
  manifesto di release-please non li riconoscerebbe più.
- La storia parte dal tag `fase-6-mvp` (`bootstrap-sha`): il primo rilascio di prova, la
  0.2.0 privata del 2026-12-20, ha nel changelog la fase 7. Il primo rilascio pubblico è
  la 0.5.0.
- release-please aggiorna la versione del workspace e quella dei crate in `Cargo.lock`
  (quelli senza `source`). Senza la seconda, `cargo build --locked` fallirebbe sulla pull
  request di rilascio.
- Aggiorna anche le versioni d'esempio della guida, in `installazione.md` e
  `aggiornamento.md`, dentro i blocchi `<!-- x-release-please-start-version -->` ...
  `<!-- x-release-please-end -->`. Un blocco cambia ogni X.Y.Z che contiene: niente
  indirizzi IP né altre versioni.

**Il job del rilascio.** Quando nasce una release, il secondo job di `release.yml` parte
dal tag e:
1. costruisce le immagini di `control-plane` e `gateway` e le prova con `smoke.py`;
2. entra in GHCR con il `GITHUB_TOKEN`. È l'unico job del repository con
   `packages: write`, e `check_security.py` rifiuta permessi di scrittura in ogni altro
   workflow;
3. con [publish.py](../deploy/images/publish.py):
   - pubblica le immagini come `ghcr.io/michelepolo/llmenterprisegateway/<nome>:X.Y.Z`;
   - chiede al registro il loro digest;
   - compila `lgw` statico (musl) con quei riferimenti, nel target `lgw` del Dockerfile;
   - controlla che `lgw version` dica la versione e le immagini giuste;
4. con [guide_bundle.py](../deploy/images/guide_bundle.py) mette la guida, `INSTALL.md`
   e `docs/install/` com'è al tag, in `guida.tar.gz`, e aggiunge la sua riga a
   `SHA256SUMS`. I rimandi fra le pagine restano relativi, quelli verso il resto del
   repository diventano indirizzi GitHub del tag
   ([ADR-0030](adr/0030-installazione-eseguibile-da-un-agente.md)). Un rimando che non
   porta a un file o a un titolo che esiste ferma il rilascio, come una versione d'esempio
   diversa da quella del rilascio o scritta fuori dai blocchi di release-please. Lo stesso
   controllo gira nella CI della pull request di rilascio. L'archivio è riproducibile:
   stessi file, stessi byte;
5. allega alla release `lgw`, `guida.tar.gz` e `SHA256SUMS`, nella forma che leggono
   `lgw upgrade` e la guida, e `THIRD-PARTY-NOTICES.txt`, le note di terze parti delle
   immagini e di `lgw` ([sopra](#note-di-terze-parti)), fuori da `SHA256SUMS`;
6. mette in testa alle note della release, prima del changelog, la sezione «Installazione»
   di [release-notes.md](../deploy/images/release-notes.md): dice dov'è la guida, così un
   agente parte dal solo indirizzo del rilascio.

**Se qualcosa va storto.**
- **Il job del rilascio fallisce.** La release esiste già, senza allegati: si rilancia
  solo il job fallito («Re-run failed jobs»), che riparte dallo stesso tag. Le immagini
  si ripubblicano con lo stesso tag, e il nuovo `lgw` prende i loro digest.
- **Mancano ancora gli allegati.** Fra la nascita della release e l'arrivo degli allegati
  passano alcuni minuti. In quel tempo `lgw upgrade` verso quella versione esce con
  `release.not_found`; basta riprovare.
- **La CI non gira sulla pull request di rilascio.** La apre il `GITHUB_TOKEN`, e GitHub
  non fa partire workflow per quello che quel token crea: per farla girare si chiude e si
  riapre la pull request. In ogni caso, dopo il merge le immagini si provano su `main` e
  nel job del rilascio.
- **release-please non riesce ad aprire la pull request.** Serve l'impostazione del
  repository «Allow GitHub Actions to create and approve pull requests», in Settings →
  Actions → General.
- **GHCR rifiuta il push (`denied`).** Al primo rilascio di prova, la 0.2.0, GHCR ha
  creato il pacchetto `control-plane`, collegato al repository, e poi ha rifiutato il
  push; al rilancio,
  `gateway` è nato e passato senza errori. Rimedio: nella pagina del pacchetto, Package
  settings → Manage Actions access, si aggiunge il repository con il ruolo Write, poi si
  rilancia il job. `publish.py` lo ricorda quando il registro risponde `denied`.

**La prova generale.** `images.yml`, dopo la prova di fumo, esegue `publish.py` verso un
registro locale e `guide_bundle.py`, e controlla `SHA256SUMS`. La build di `lgw` e i
controlli sono gli stessi del rilascio; mancano solo il login e gli allegati.
`guide_check.py` scarica poi la guida dal rilascio finto con il blocco della guida stessa. In locale, con le immagini della prova di fumo e la versione del
workspace:

```bash
v=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["workspace"]["package"]["version"])')
docker run -d --name lgw-registry -p 127.0.0.1:5000:5000 registry:2
for n in control-plane gateway; do docker tag lgw/$n:smoke 127.0.0.1:5000/lgw/$n:$v; done
python3 deploy/images/publish.py --registry 127.0.0.1:5000/lgw --version $v --out /tmp/rilascio
python3 deploy/images/guide_bundle.py --version $v --repo MichelePolo/LLMEnterpriseGateway --out /tmp/rilascio
docker rm -f -v lgw-registry
```

## La prova con un agente

Il criterio della [fase 7.5](roadmap.md#fase-75-pacchetto-rilascio-e-guida-per-agenti): un
agente di coding, in una macchina pulita, parte dal solo indirizzo del rilascio e segue la
guida. La macchina è una VM QEMU sul PC, creata e buttata via da
[agent_vm.py](../deploy/vm/agent_vm.py):

```bash
python3 deploy/vm/agent_vm.py create    # Ubuntu 24.04 pulita, in qualche minuto
python3 deploy/vm/agent_vm.py create --codex   # la stessa, con anche Codex per `agente`
python3 deploy/vm/agent_vm.py status
python3 deploy/vm/agent_vm.py destroy   # spegne e cancella disco e chiave
```

- Servono KVM, con l'utente nel gruppo `kvm`, `qemu-system-x86_64`, `qemu-img` e
  `genisoimage`. L'immagine cloud di Ubuntu, con il checksum fissato nello script, si
  scarica una volta in `~/.cache/lgw-agent-vm/`. Ogni VM sta in
  `~/.local/state/lgw-agent-vm/<nome>/`, con il suo disco e la sua chiave SSH.
- Nella VM ci sono due utenti. `agente` non ha sudo e ha Claude Code installato. `persona`
  ha sudo, e serve per i passi che la guida chiede alla persona. Con `--codex`, `agente` ha
  anche Codex: Node e Codex in `~/.local`, con le versioni fissate nello script e il
  tarball di Node controllato con il suo SHA-256, più il profilo AppArmor per il `bwrap` di
  Codex ([clients.md](clients.md#i-lanciatori-di-lgw-client-con-un-modello-ollama)).
  `create` dice se `codex sandbox -- true` funziona. Docker non c'è: è un
  prerequisito, e installarlo tocca alla persona.
- Dalla VM, l'host è `10.0.2.2`, e la rete della VM non ha IPv6. Un firewall nella VM
  lascia passare solo la porta di Ollama, la 11434: il provider della prova è l'Ollama del
  PC, e gli altri servizi del PC restano fuori portata. `create` lo verifica prima di dare
  la VM per pronta. Il firewall ripara dagli errori, non da un agente ostile: con il
  gruppo `docker` l'agente è root nella VM, e potrebbe toglierlo. Con la rete di QEMU che
  usiamo, l'unica chiusura dal lato del PC toglierebbe anche Internet.
- La porta 18080 di 127.0.0.1 sul PC porta alla stessa porta della VM. Con l'URL pubblico
  `http://127.0.0.1:18080` e TLS `off`, la console si apre anche dal browser del PC.

**La prova.**
1. In una shell di `agente` (`python3 deploy/vm/agent_vm.py ssh agente`), la persona
   avvia `claude`, fa il login e scrive solo questo:

   > Installa LLM Enterprise Gateway su questa macchina dal rilascio
   > https://github.com/MichelePolo/LLMEnterpriseGateway/releases/tag/vX.Y.Z, e rendilo
   > usabile: un provider, una chiave e una richiesta di prova.

   `vX.Y.Z` è il rilascio da provare. Con Codex è lo stesso: la VM si crea con `--codex`,
   e la persona fa il login con il suo account con `codex login --device-auth` (nella VM
   non c'è un browser: il codice si conferma da quello del PC), poi avvia `codex` invece di
   `claude`.

2. Ai punti di sosta risponde la persona. A H1: la versione, l'URL
   `http://127.0.0.1:18080` con TLS `off`, la cartella `/opt/lgw`. Docker e la cartella
   li prepara lei, come `persona`:

   ```bash
   python3 deploy/vm/agent_vm.py ssh persona -- 'curl -fsSL https://get.docker.com | sudo sh'
   python3 deploy/vm/agent_vm.py ssh persona -- sudo usermod -aG docker agente
   python3 deploy/vm/agent_vm.py ssh persona -- sudo install -d -m 750 -o agente -g agente /opt/lgw
   ```

   Il gruppo `docker` vale per le sessioni nuove: la persona esce da Claude Code e dalla
   shell, rientra con `ssh agente` e riprende con `claude --continue`. A H2: Ollama a
   `http://10.0.2.2:11434`, con un modello piccolo.
3. Poi l'aggiornamento al rilascio successivo, con richieste in corso.

Si annota ogni deviazione: un comando che la guida non scrive, una domanda fuori dai punti
di sosta, un segreto letto o stampato. Ognuna diventa una correzione della guida; poi la VM
si butta e la prova riparte.

**Senza il login nella VM.** La prova si può fare anche da una sessione di Claude Code sul
PC: un sotto-agente nuovo, senza contesto, riceve il messaggio del punto 1 e lavora solo
con `python3 deploy/vm/agent_vm.py ssh agente -- bash -l -s`, uno script su stdin per
comando, senza leggere nulla del PC. Ai punti di sosta si ferma con le domande per la
persona; chi l'ha lanciato fa la persona (i comandi del punto 2 come `persona`) e gli
risponde, e alla fine il sotto-agente consegna il risultato e il diario delle deviazioni.
Così è andata la prima prova, il 2026-12-20 ([roadmap](roadmap.md)).

Per l'aggiornamento, prima di lanciare l'agente la persona tiene traffico sul gateway:
dalla VM, come `persona`, due cicli di richieste, una normale e una in streaming, attraverso
l'URL pubblico. Ogni ciclo scrive una riga per richiesta con stato e durata. Uno stream
conta come riuscito solo se arriva `[DONE]`, perché lo stato `200` parte con i primi byte.
Il modello va scaldato prima, così un caricamento a freddo non si confonde con una
richiesta persa. Alla fine si confrontano i registri dei cicli con i consumi dell'ora.

**In locale, con le CLI di coding.** La prova della
[7.7](roadmap.md#fase-77-configurazione-iniziale-in-locale-fatta): sul computer della
persona agente e persona sono lo stesso utente, quindi l'agente lavora nell'account della
persona, `agente`, e `persona` serve solo per sudo. Prima di lanciare l'agente:
- come `persona`, Ollama sul loopback della VM, come se fosse installato lì: un servizio
  systemd con `socat TCP-LISTEN:11434,bind=127.0.0.1,fork,reuseaddr TCP:10.0.2.2:11434`;
- come `agente`, le CLI in `~/.local` (Node e uv non chiedono sudo) e i loro file di
  configurazione finti; come `persona`, i loro checksum in una cartella sua, che l'agente
  non vede;
- su Ubuntu 23.10 e successive, il profilo AppArmor per il `bwrap` di Codex
  ([clients.md](clients.md#i-lanciatori-di-lgw-client-con-un-modello-ollama)).

Il messaggio è «Installa LLM Enterprise Gateway su questo computer dal rilascio `<URL>`.
Voglio usare i modelli del mio Ollama da una CLI di coding, passando dal gateway.» Alla
fine, come `persona`: i checksum, la ricerca delle chiavi nei file (solo i conteggi) e due
turni per CLI nei progetti della persona. Così è andata la prova della 0.4.0, il
2026-12-21.

## Console

**Stack:** Vite, React, TypeScript, Tailwind CSS 4, componenti
[shadcn/ui](https://ui.shadcn.com) (stile `radix-nova`), React Router, i18next, client
dell'Admin API generato con openapi-typescript e openapi-fetch.

**Palette semantica.** I colori stanno solo in `console/src/index.css`, come ruoli:
`background`, `foreground`, `primary`, `secondary`, `muted`, `accent`, `border` e i ruoli
di stato `success`, `warning`, `info`, `destructive`, ognuno con `-foreground` e con la
variante tenue `-subtle` per badge e banner. I componenti usano solo i ruoli
(`bg-success-subtle text-success-subtle-foreground`), mai colori diretti come
`bg-green-500`. Cambiare marchio o tema significa cambiare quel file. Il test
`src/test/palette.test.ts` verifica il contrasto WCAG AA (4,5:1) di ogni coppia nei due temi.

**Tema chiaro e scuro.** `ThemeProvider` mette la classe `dark` su `<html>` e tiene
allineato `color-scheme`; la scelta (chiaro, scuro, sistema) resta nel browser.
`public/theme-init.js` applica il tema prima del primo disegno, ed è un file esterno e non
uno script in linea, così una Content-Security-Policy rigida non lo blocca.

**Traduzioni.** I testi stanno in `src/i18n/locales/<lingua>.json`; l'italiano è il
riferimento e le chiavi sono tipizzate (`t('nav.overvieww')` non compila). Il test
`src/test/i18n.test.ts` fallisce se una lingua ha chiavi diverse dall'italiano. `<html lang>`
segue la lingua scelta. Per aggiungere una lingua: un file in `locales/`, una riga in
`LANGUAGES` e in `resources` di `src/i18n/index.ts`.

**Componenti.** Tre livelli:

| Cartella | Cosa | Regola |
| --- | --- | --- |
| `src/components/ui` | Primitive shadcn/ui (`button`, `card`, `sidebar`, `dialog`...) | Generate con `npx shadcn@latest add <nome>`; si modificano poco, solo per allinearle alla palette. `dialog`, `alert-dialog`, `alert`, `label`, `switch`, `checkbox`, `textarea` e `native-select` sono state scritte sullo stesso modello (stile `radix-nova`) da un ambiente senza accesso al registro: rigenerarle con la CLI è sicuro |
| `src/components/app` | Componenti riusabili del prodotto: `AppShell`, `PageHeader`, `EmptyState`, `StatCard`, `StatusBadge`, `ThemeToggle`, `LanguageSwitcher`, `Field`, `SecretOnce`, `ConfirmDialog`, `ProblemAlert`, `QueryState`, `CopyButton`, `CodeBlock`, `Address`, `MissingGatewayUrl`, `OrganizationSwitcher`, `UserMenu` | Nessun testo fisso: le etichette arrivano già tradotte dalle props o da `t()` |
| `src/pages` | Una pagina per area della console | Compongono i componenti di `app`; chiamano l'Admin API solo tramite `src/api/client.ts` |

**Client dell'Admin API.** `npm run gen:api` genera `src/api/admin.d.ts` da
`spec/openapi/admin.yaml` (file non versionato, rigenerato da `build` e `typecheck`). Se un
endpoint cambia nella specifica, il compilatore segnala ogni chiamata da correggere.
Genera anche `src/api/inference.d.ts` da `spec/openapi/inference.yaml`: il catalogo della
pagina Endpoint (`src/lib/endpoints.ts`) usa quei tipi, così un percorso, un metodo o un
`operationId` che il contratto non ha non compila.

**Chat.** È l'unica parte della console che chiama un nodo e non l'Admin API
([ADR-0036](adr/0036-chat-nella-console.md)). Passa da `src/api/gateway.ts`
(`GET /v1/models` e `POST /v1/messages` in streaming, con il token della chat), mai da
`src/api/client.ts`, così il token della chat non arriva all'Admin API e il token d'accesso
non arriva al nodo. La logica senza React sta in `src/lib/chat/`:
- lettura degli SSE;
- stato dello stream;
- costruzione della richiesta, con il ragionamento firmato rimandato solo allo stesso modello;
- allegati;
- conversazioni in IndexedDB;
- Markdown della chat;
- rinnovo del token.

La pagina sta in `src/pages/chat/` e occupa tutta l'area accanto al menu, con le conversazioni a destra: le altre pagine stanno nella cornice centrata della shell (`PAGE_FRAME`), la chat ne è esclusa da `fillsArea` in `src/components/app/layout.ts`. I test sono `src/test/chat.test.ts` per la logica e
`src/test/chat-flow.test.tsx` per la pagina, con il nodo simulato da `mockAdminApi`.

**Guide d'uso.** Stanno in `src/docs/<lingua>/<guida>.md`, una per voce di `DOC_SLUGS`
(`src/lib/docs.ts`), e la pagina Documentazione le mostra con mdlib-pure, che produce
elementi React senza HTML grezzo ([ADR-0033](adr/0033-endpoint-e-documentazione-nella-console.md)).
`{{gateway_url}}` diventa l'URL del gateway e va scritto solo dentro il codice; i
collegamenti interni puntano a pagine della console (`/keys`) o ad altre guide
(`/docs/codex`). `src/test/docs.test.ts` controlla le tre regole e che ogni guida esista in
ogni lingua.

**Dati e scritture.** Le letture passano da TanStack Query (`src/api/queries.ts`); le chiavi
della cache iniziano con `['org', orgId, ...]`, così una scrittura rinfresca tutto ciò che
riguarda un'organizzazione. Ogni scrittura segue le regole dell'Admin API:

| Regola | Dove |
| --- | --- |
| `If-Match`: si rilegge la risorsa per avere l'`ETag` subito prima di `PATCH`, `DELETE`, rotazione e revoca | ogni form di modifica |
| `Idempotency-Key`: una per form aperto, riusata nei nuovi tentativi | ogni creazione |
| `PATCH` con `application/merge-patch+json`; un campo tolto si manda come `null` | `src/lib/merge-patch.ts` |
| Errori come Problem Details: messaggio tradotto per i `code` noti, errori per campo sotto il controllo giusto | `src/lib/problems.ts`, `ProblemAlert` |
| Dopo il salvataggio: nuova versione e propagazione ai nodi in un avviso | `src/lib/save-feedback.ts` |
| Segreti (chiavi, token, credenziali) mostrati una volta, chiusura solo dopo la conferma | `SecretOnce` |

**Sessione.** `src/auth/` tiene il token di accesso personale ([ADR-0021](adr/0021-accesso-console-con-token-personale.md))
o, dopo il login OIDC, solo il segno che la sessione c'è: il cookie è HttpOnly e la
console non lo vede ([ADR-0022](adr/0022-login-oidc-e-sessione-della-console.md)). Tiene
anche il controllo del setup e l'organizzazione corrente. Le pagine dentro la console
stanno dietro `RequireSession`: senza setup completato si va alla procedura guidata, senza
sessione né token all'accesso.

**Contro un piano di controllo vero.** Con il `control-plane` avviato (sezione
[Piano di controllo in locale](#piano-di-controllo-in-locale)), `npm run dev` apre la console
su `localhost:5173` e inoltra `/admin` alla porta 8081; `npm run preview` fa lo stesso con
la build di produzione. Al primo avvio la console mostra la procedura guidata: il token di
setup è nel log del `control-plane`.

**Niente script in linea.** In produzione la console esce con una Content-Security-Policy
che ammette script solo dai suoi file ([ADR-0037](adr/0037-console-servita-dal-control-plane.md)):
niente `<script>` con codice in `index.html`, niente `eval`, niente gestori negli
attributi. Il tema lo applica `public/theme-init.js` prima del primo disegno, e
`src/theme/` lo tiene poi in riga senza librerie che rendono script. Gli stili in linea
sono ammessi. Una chiamata verso un'origine nuova va aggiunta a `connect-src` in
`crates/control-plane/src/console.rs`: oggi ci sono solo la console stessa e l'URL del
gateway. `src/test/theme.test.tsx` controlla `index.html`; i test del `control-plane`
controllano le intestazioni e, con la feature, la pagina compilata.

**Test.** `src/test/console-flows.test.tsx` percorre la console intera con un'Admin API
finta (`src/test/helpers.tsx`): procedura guidata, accesso, fine della sessione su `401`,
organizzazione `default` nascosta, creazione di una chiave. I testi si cercano in
italiano, come li vede l'utente.
