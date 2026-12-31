# Architettura: estendibilità e anti lock-in

Il lock-in si evita mettendo uno standard aperto su ogni confine: se il contratto è
pubblico, chi lo implementa è sostituibile.

| Confine | Standard aperto | Cosa ci protegge |
| --- | --- | --- |
| Client → gateway | API OpenAI (de facto: Chat Completions, Responses, embeddings) e Anthropic Messages, descritte in OpenAPI | I client usano gli SDK esistenti; si può sostituire l'intero gateway |
| Gateway → provider | SPI `ProviderAdapter` e modello canonico nostro | Un nuovo vendor costa un adattatore, non una modifica al nucleo |
| Login umani | OpenID Connect, OAuth 2.1 | Google o qualunque altro IdP OIDC, già oggi |
| Provisioning utenti | SCIM 2.0 (futuro, [fase 10](../roadmap.md#fase-103-provisioning-con-scim)) | Utenti e gruppi sincronizzati da qualunque directory |
| Autorizzazione | Policy as code in Cedar, linguaggio dichiarativo aperto ([ADR-0015](../adr/0015-cedar-motore-di-policy.md)) | Le regole sopravvivono al cambio di motore |
| Telemetria | OpenTelemetry, convenzioni semantiche GenAI | Qualunque backend di osservabilità |
| Eventi | CloudEvents in HTTP, dietro la SPI `EventSink` | Oggi senza broker ([ADR-0013](../adr/0013-eventi-senza-broker.md)); un broker si aggiunge come nuova implementazione, senza toccare il gateway |
| Configurazione | JSON Schema; export/import YAML/JSON previsti nell'Admin API, non ancora nel codice | Diff, rollback, copia tra ambienti |
| Storage | SQL standard (PostgreSQL) dietro le interfacce del ledger e dei payload | Database intercambiabile; l'object storage S3-compatibile verrà se servirà |
| Segreti | Interfaccia astratta verso secret manager | Oggi cifrati nel database con una chiave derivata dalla chiave master; Vault, KMS cloud o secret Kubernetes dopo |
| Strumenti per agent | MCP, versione 2026-07-28 e tre precedenti ([mcp.md](../spec/mcp.md), in corso nella [fase 9.3](../roadmap.md#fase-93-gateway-mcp)) | Il gateway può diventare anche gateway di tool |
| Deploy | Immagini OCI, manifest dichiarativi | Compose oggi, scritto da `lgw`; le stesse immagini girano su Kubernetes o in cloud |

## I quattro punti di estensione

Interfacce del nucleo, specificate in [spec/spi.md](../spec/spi.md):

- **`ProviderAdapter`:** nuovo provider o tipo di endpoint (audio, immagini, rerank).
- **`Filter`:** guardrail, cache semantica. Guarda e decide, non modifica
  ([ADR-0063](../adr/0063-guardrail-sul-contenuto.md)).
- **`RoutingStrategy`:** scelta del modello per costo, qualità misurata, A/B test.
- **`EventSink`:** consumi e audit verso fatturazione, SIEM, data lake.

## Sostituibilità di Bifrost

Bifrost è un'implementazione di `ProviderAdapter`, non una dipendenza del nucleo. Le
regole che lo mantengono sostituibile sono in
[ADR-0001](../adr/0001-piano-dati-ibrido-bifrost.md). La garanzia pratica sarà la **suite
di conformità della SPI**, non ancora scritta: qualunque adattatore la superi (un
adattatore Rust nativo, LiteLLM) potrà prendere il posto di Bifrost, anche un provider alla
volta (strangler fig). Oggi la sostituibilità la proteggono le traduzioni del modello
canonico, provate sui casi di round-trip, e le prove di Bifrost con
`probe_bifrost.py` ([spec/bifrost.md](../spec/bifrost.md#ripetere-la-verifica)). Il
secondo adattatore esiste già: `openai-compatible`, nativo, per i modelli ospitati in casa.
Le condizioni per aggiungere LiteLLM come secondo adattatore sono
nell'[ADR-0027](../adr/0027-litellm-secondo-adattatore.md), rinviato finché non serve un
provider che manca.

## Nota sullo "standard" OpenAI

L'API OpenAI è uno standard di fatto, non formale, e cambia nel tempo (Chat Completions,
poi Responses). Per questo il modello canonico è nostro e versionato: ogni API esterna è
un adattatore come gli altri.
