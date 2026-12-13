# Architettura: estendibilità e anti lock-in

Il lock-in si evita mettendo uno standard aperto su ogni confine: se il contratto è
pubblico, chi lo implementa è sostituibile.

| Confine | Standard aperto | Cosa ci protegge |
| --- | --- | --- |
| Client → gateway | API OpenAI (de facto) e Anthropic Messages, descritte in OpenAPI | I client usano gli SDK esistenti; si può sostituire l'intero gateway |
| Gateway → provider | SPI `ProviderAdapter` e modello canonico nostro | Un nuovo vendor costa un adattatore, non una modifica al nucleo |
| Login umani | OpenID Connect, OAuth 2.1 | Google oggi, qualunque IdP domani |
| Provisioning utenti | SCIM 2.0 (futuro) | Utenti e gruppi sincronizzati da qualunque directory |
| Autorizzazione | Policy as code in linguaggio dichiarativo | Le regole sopravvivono al cambio di motore |
| Telemetria | OpenTelemetry, convenzioni semantiche GenAI | Qualunque backend di osservabilità |
| Eventi | CloudEvents su bus astratto | Broker sostituibile, nuovi consumatori senza toccare il gateway |
| Configurazione | JSON Schema, export/import YAML/JSON | Diff, rollback, copia tra ambienti |
| Storage | SQL standard, API S3-compatibile | Database e object storage intercambiabili |
| Segreti | Interfaccia astratta verso secret manager | Vault, KMS cloud o secret Kubernetes |
| Strumenti per agent | MCP (futuro) | Il gateway può diventare anche gateway di tool |
| Deploy | Immagini OCI, manifest dichiarativi | Compose, Kubernetes, cloud |

## I quattro punti di estensione

Interfacce del nucleo, specificate in [spec/spi.md](../spec/spi.md):

- **`ProviderAdapter`:** nuovo provider o tipo di endpoint (audio, immagini, rerank).
- **`Filter`:** guardrail, redazione PII, cache semantica, arricchimento del prompt.
- **`RoutingStrategy`:** scelta del modello per costo, qualità misurata, A/B test.
- **`EventSink`:** consumi e audit verso fatturazione, SIEM, data lake.

## Sostituibilità di Bifrost

Bifrost è un'implementazione di `ProviderAdapter`, non una dipendenza del nucleo. Le
regole che lo mantengono sostituibile sono in
[ADR-0001](../adr/0001-piano-dati-ibrido-bifrost.md). La garanzia pratica è la **suite di
conformità della SPI**: qualunque adattatore la superi (un adattatore Rust nativo,
LiteLLM) può prendere il posto di Bifrost, anche un provider alla volta (strangler fig).
Le condizioni per aggiungere LiteLLM come secondo adattatore sono
nell'[ADR-0027](../adr/0027-litellm-secondo-adattatore.md), rinviato finché non serve un
provider che manca.

## Nota sullo "standard" OpenAI

L'API OpenAI è uno standard di fatto, non formale, e cambia nel tempo (Chat Completions,
poi Responses). Per questo il modello canonico è nostro e versionato: ogni API esterna è
un adattatore come gli altri.
