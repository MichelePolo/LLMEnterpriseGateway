# Architettura: i 16 componenti

Sedici componenti logici, raggruppati per piano. Nel primo rilascio alcuni possono vivere
nello stesso processo (e nello stesso binario Rust): conta che abbiano confini e
interfacce separate, così domani si staccano senza riscrivere. In Rust il confine minimo
è un crate dedicato nel workspace.

## Piano dati (percorso caldo di ogni richiesta)

| # | Componente | Responsabilità | Contratto verso l'esterno |
| --- | --- | --- | --- |
| 1 | Edge / Ingress | Terminazione TLS, protezione da abusi, limiti grossolani per IP, bilanciamento sui nodi | HTTP/2, TLS 1.3 |
| 2 | Inference API | Espone Chat Completions, Anthropic Messages e Responses, `/v1/models`, `/v1/embeddings`; valida e normalizza nel modello canonico | OpenAPI versionata (`/v1/...`), vedi [spec/inference-api.md](../spec/inference-api.md) |
| 3 | Policy Enforcement Point | Autentica (API key o token), chiede al PDP se la chiamata è permessa, applica la risposta | Chiamata al PDP (9) |
| 4 | Pipeline di filtri | Interceptor prima e dopo la chiamata: guardrail, redazione PII, template, cache. Come i Servlet Filter in Java | SPI `Filter` |
| 5 | Router | Traduce il modello logico in un deployment: priorità, peso, costo, latenza, capacità, fallback, circuit breaker | SPI `RoutingStrategy` |
| 6 | Provider Adapter | Traduce dal modello canonico al provider e ritorno, streaming incluso. Prima implementazione: Bifrost sidecar | SPI `ProviderAdapter` |
| 7 | Metering e quote | Conta token, calcola costo dal listino, applica budget e rate limit, emette un evento di consumo per chiamata | Eventi di consumo |
| 8 | Health checker | Sonde attive e passive dei backend; alimenta router e circuit breaker | Stato pubblicato nel catalogo |

## Piano identità e sicurezza

| # | Componente | Responsabilità | Contratto verso l'esterno |
| --- | --- | --- | --- |
| 9 | Policy Decision Point | Decide se un soggetto può usare un modello con certi parametri. RBAC più ABAC, regole come codice versionato | Linguaggio di policy dichiarativo, API di valutazione |
| 10 | Identity Broker | Login umani via qualunque IdP OIDC (Google per primo); mappa gruppi in ruoli; apre la sessione della console (cookie) | OIDC, OAuth 2.1, SCIM in futuro |
| 11 | Credential Service | Emissione, hashing, rotazione e revoca delle chiavi; in futuro OAuth client credentials | Admin API, token firmati |
| 12 | Secret Vault Port | Custodisce le chiavi dei vendor; il piano dati le riceve cifrate e a tempo | Interfaccia astratta verso secret manager |

## Piano di controllo

| # | Componente | Responsabilità | Contratto verso l'esterno |
| --- | --- | --- | --- |
| 13 | Catalogo modelli e provider | Provider, deployment, modelli logici, capacità, listini, stato di salute | JSON Schema versionato |
| 14 | Admin API e Config Store | Unica porta per cambiare lo stato; salva lo stato desiderato con versioni e audit | OpenAPI admin, export/import, vedi [spec/admin-api.md](../spec/admin-api.md) |
| 15 | Config Distributor | Compila lo stato desiderato in snapshot immutabili e li distribuisce ai nodi (modello xDS di Envoy); genera anche la configurazione di Bifrost | Snapshot versionati, vedi [spec/configuration.md](../spec/configuration.md) |
| 16 | Management Console | Interfaccia web React; client puro dell'Admin API e delle API di lettura dell'osservabilità | Nessuno proprio, vedi [dashboard.md](../dashboard.md) |

## Piano osservabilità e dati

Infrastruttura condivisa, ognuna dietro un'interfaccia standard (dettagli in
[observability.md](../observability.md)):

- **Telemetry pipeline:** tracce, metriche e log con le convenzioni semantiche GenAI di
  OpenTelemetry, raccolte da un collector verso qualunque backend.
- **Event bus:** trasporta eventi di consumo e di audit (CloudEvents) in modo asincrono.
- **Usage ledger:** registro append-only dei consumi, su database colonnare.
- **Payload store:** prompt e risposte, solo se abilitato, cifrati per organizzazione.
- **Audit log:** immutabile; modifiche di configurazione, login, letture di payload.

## Raggruppamento in processi (proposta per il primo rilascio)

| Processo | Componenti | Note |
| --- | --- | --- |
| `gateway` (Rust) | 2, 3, 4, 5, 6, 7, 8 | Scala orizzontalmente, senza stato |
| `bifrost` (Go, sidecar) | Motore dietro il 6 | Uno per nodo `gateway`, non esposto |
| `control-plane` (Rust) | 9, 10, 11, 12, 13, 14, 15 | Una o poche repliche |
| `console` (React, statico) | 16 | Servita dal `control-plane` o da un CDN |
| Edge | 1 | Infrastruttura esistente (reverse proxy, ingress Kubernetes) |

Ripartizione confermata dallo scheletro: un crate per processo più i crate condivisi del
modello canonico, delle SPI e della configurazione ([development.md](../development.md#struttura-del-repository)).
