# Architettura: i 16 componenti

Sedici componenti logici, raggruppati per piano. Nel primo rilascio alcuni vivono nello
stesso processo (e nello stesso binario Rust): conta che abbiano confini e interfacce
separate, così domani si staccano senza riscrivere. In Rust il confine minimo è un crate
dedicato nel workspace.

## Piano dati (percorso caldo di ogni richiesta)

| # | Componente | Responsabilità | Contratto verso l'esterno |
| --- | --- | --- | --- |
| 1 | Edge / Ingress | Terminazione TLS, protezione da abusi, limiti grossolani per IP, bilanciamento sui nodi | HTTP/2, TLS 1.3 |
| 2 | Inference API | Espone Chat Completions, Anthropic Messages e Responses, `/v1/models`, `/v1/embeddings`; valida e normalizza nel modello canonico | OpenAPI versionata (`/v1/...`), vedi [spec/inference-api.md](../spec/inference-api.md) |
| 3 | Policy Enforcement Point | Autentica la chiave confrontandone l'hash con quelli dello snapshot, valuta le policy Cedar sulle destinazioni della richiesta, applica la risposta | Policy nello snapshot ([ADR-0026](../adr/0026-policy-cedar-sulle-destinazioni.md)) |
| 4 | Pipeline di filtri | Interceptor prima e dopo la chiamata: guardrail, redazione PII, template, cache. Come i Servlet Filter in Java. Il punto d'estensione esiste, ma il primo rilascio non ha filtri | SPI `Filter` |
| 5 | Router | Traduce il modello logico in un deployment. Oggi: priorità e fallback sugli errori ammessi; peso, costo, latenza misurata e circuit breaker verranno dopo | SPI `RoutingStrategy` |
| 6 | Provider Adapter | Traduce dal modello canonico al provider e ritorno, streaming incluso. Due implementazioni: Bifrost sidecar per i provider remoti, `openai-compatible` nativo per i modelli in casa | SPI `ProviderAdapter` |
| 7 | Metering e quote | Conta token, calcola costo dal listino, applica budget e rate limit, emette un evento di consumo per chiamata | Eventi di consumo |
| 8 | Health checker | Sonde attive e passive dei backend per router e circuit breaker. Non ancora nel nodo: oggi la salute dei provider si calcola dal ledger, solo per la console ([ADR-0028](../adr/0028-salute-dei-provider-dal-ledger.md)) | Stato pubblicato nel catalogo |

## Piano identità e sicurezza

| # | Componente | Responsabilità | Contratto verso l'esterno |
| --- | --- | --- | --- |
| 9 | Policy Decision Point | Decide se un soggetto può usare un modello con certi parametri. RBAC più ABAC, regole come codice versionato in Cedar ([ADR-0015](../adr/0015-cedar-motore-di-policy.md)). Il piano di controllo le valida e le simula; il nodo le valuta | Cedar, API di valutazione e simulazione |
| 10 | Identity Broker | Login umani via Google o qualunque altro IdP OIDC; mappa gruppi in ruoli; apre la sessione della console (cookie) | OIDC, OAuth 2.1, SCIM in futuro |
| 11 | Credential Service | Emissione, hashing, rotazione e revoca delle chiavi; in futuro OAuth client credentials | Admin API, token firmati |
| 12 | Secret Vault Port | Custodisce le chiavi dei vendor, cifrate con una chiave derivata dalla chiave master; il piano dati le riceve nello snapshot, cifrate per ogni nodo ([ADR-0032](../adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md)) | Interfaccia astratta verso secret manager |

## Piano di controllo

| # | Componente | Responsabilità | Contratto verso l'esterno |
| --- | --- | --- | --- |
| 13 | Catalogo modelli e provider | Provider, deployment, modelli logici, capacità, listini, stato di salute | JSON Schema versionato |
| 14 | Admin API e Config Store | Unica porta per cambiare lo stato; salva lo stato desiderato con versioni e audit. Export e import sono nel contratto ma non ancora nel codice | OpenAPI admin, vedi [spec/admin-api.md](../spec/admin-api.md) |
| 15 | Config Distributor | Compila lo stato desiderato in snapshot immutabili e firmati, che i nodi scaricano in pull (modello xDS di Envoy, [ADR-0014](../adr/0014-distribuzione-snapshot-pull.md)). Bifrost non riceve configurazione: usa un file fisso, senza chiavi ([ADR-0034](../adr/0034-bifrost-configurato-da-file-senza-chiavi-e-senza-registro.md)) | Snapshot versionati, vedi [spec/configuration.md](../spec/configuration.md) |
| 16 | Management Console | Interfaccia web React; client puro dell'Admin API e, per la chat, dell'Inference API dei nodi ([ADR-0036](../adr/0036-chat-nella-console.md)) | Nessuno proprio, vedi [dashboard.md](../dashboard.md) |

## Piano osservabilità e dati

Infrastruttura condivisa, ognuna dietro un'interfaccia standard (dettagli in
[observability.md](../observability.md)):

- **Telemetry pipeline:** tracce, metriche e log con le convenzioni semantiche GenAI di
  OpenTelemetry, raccolte da un collector verso qualunque backend.
- **Consegna degli eventi:** il nodo scrive gli eventi di consumo (CloudEvents) in un
  buffer su disco e li manda a lotti in HTTP al piano di controllo, senza broker
  ([ADR-0013](../adr/0013-eventi-senza-broker.md)).
- **Usage ledger:** registro append-only dei consumi, su PostgreSQL partizionato per mese;
  un database colonnare potrà aggiungersi dopo ([ADR-0012](../adr/0012-ledger-consumi-postgresql.md)).
- **Payload store:** prompt e risposte, solo se abilitato, cifrati per organizzazione, in
  PostgreSQL ([ADR-0025](../adr/0025-cattura-e-archivio-dei-payload.md)).
- **Audit log:** immutabile; modifiche di configurazione, login, letture di payload. Lo
  scrive il piano di controllo nella stessa transazione della modifica.

## Raggruppamento in processi (primo rilascio)

| Processo | Componenti | Note |
| --- | --- | --- |
| `gateway` (Rust) | 2, 3, 5, 6, 7, più la valutazione delle policy | Scala orizzontalmente, senza stato. Il 4 e l'8 non ci sono ancora |
| `bifrost` (Go, sidecar) | Motore dietro il 6 | Uno per nodo `gateway`, non esposto |
| `control-plane` (Rust) | 9, 10, 11, 12, 13, 14, 15, 16 | Una o poche repliche. Serve anche la console, dallo stesso origine dell'Admin API ([ADR-0037](../adr/0037-console-servita-dal-control-plane.md)) |
| Edge | 1 | Il Caddy che scrive `lgw` ([ADR-0043](../adr/0043-installazione-di-produzione-con-caddy-e-slot.md)) o un reverse proxy esistente |
| PostgreSQL | Config Store, ledger, payload, audit | Usato solo dal `control-plane` ([ADR-0010](../adr/0010-postgresql-database-configurazione.md)) |
| Valkey | Store dei contatori | Solo con più di un nodo ([ADR-0042](../adr/0042-richieste-contate-nello-store-all-ammissione.md)) |

Ripartizione confermata dal codice: un crate per processo più i crate condivisi del
modello canonico, delle SPI e della configurazione ([development.md](../development.md#struttura-del-repository)).
