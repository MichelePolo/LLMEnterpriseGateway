# Mappa della documentazione

La documentazione è a strati: questa pagina dice cosa c'è e dove, ogni documento dice il
necessario sulla sua area e rimanda agli altri per i dettagli. Leggi solo ciò che serve.

Analogia: è come il dizionario dati di Oracle. `DICT` ti dice quali viste esistono, poi
interroghi solo `DBA_TABLES` o `DBA_INDEXES` a seconda di cosa cerchi.

## Livello 1: orientarsi

| Documento | Cosa contiene | Quando leggerlo |
| --- | --- | --- |
| [vision.md](vision.md) | Obiettivo, principi, cosa è dentro e fuori dal perimetro | Sempre, la prima volta |
| [glossary.md](glossary.md) | Termini del dominio e loro significato preciso | Quando un termine è ambiguo |
| [roadmap.md](roadmap.md) | Fasi di lavoro, ordine e criteri di uscita | Per scegliere il prossimo task |
| [open-questions.md](open-questions.md) | Domande aperte, con chi decide e cosa blocca | Prima di dare per scontata una scelta |

## Livello 2: architettura

| Documento | Cosa contiene |
| --- | --- |
| [architecture/overview.md](architecture/overview.md) | I quattro piani e come si parlano |
| [architecture/components.md](architecture/components.md) | I 16 componenti: responsabilità e contratti |
| [architecture/request-flow.md](architecture/request-flow.md) | Il percorso di una richiesta e quello degli amministratori |
| [architecture/scalability.md](architecture/scalability.md) | Stato, storage, resilienza e degrado controllato |
| [architecture/extensibility.md](architecture/extensibility.md) | Standard aperti sui confini e strategia anti lock-in |

## Livello 2: specifiche (contratti)

| Documento | Cosa contiene | Stato |
| --- | --- | --- |
| [spec/canonical-model.md](spec/canonical-model.md) | Il formato interno di richieste, risposte, stream, usage ed embedding | v0.1 approvata, v0.2 (embedding) in revisione |
| [spec/canonical-mappings.md](spec/canonical-mappings.md) | Traduzioni campo per campo verso Chat Completions, Messages, Responses ed Embeddings | v0.1 approvata, v0.2 (embedding) in revisione |
| [spec/inference-api.md](spec/inference-api.md) | API pubblica: Chat Completions, Messages, Responses, models, embeddings | v0.1 |
| [spec/admin-api.md](spec/admin-api.md) | API di amministrazione: risorse, versioni, audit | v0.1 |
| [spec/spi.md](spec/spi.md) | Interfacce di estensione: ProviderAdapter, Filter, RoutingStrategy, EventSink | Trait v0.1 in bozza |
| [spec/bifrost.md](spec/bifrost.md) | Cosa Bifrost lascia passare intatto, rotte e regole dell'adattatore | Verificato su v2.9.1 |
| [spec/configuration.md](spec/configuration.md) | Snapshot di configurazione, distribuzione ai nodi, versioni, export/import, primo avvio | Snapshot v0.6 e distribuzione; export da specificare |
| [spec/lgw.md](spec/lgw.md) | Il comando `lgw`: opzioni, uscita `--json`, codici d'uscita e d'errore, segreti in `lgw api` | v0.1, realizzato nella fase 7.5 |

## Livello 2: aree trasversali

| Documento | Cosa contiene |
| --- | --- |
| [clients.md](clients.md) | Client supportati (Claude Code, Codex, CLI OpenAI-compatibili, SDK) e requisiti di compatibilità |
| [dashboard.md](dashboard.md) | Aree della console, ruoli, procedura guidata del primo avvio |
| [security.md](security.md) | Identità, RBAC, chiavi, segreti, payload, audit, minacce |
| [observability.md](observability.md) | Tracce, metriche, eventi di consumo, ledger |
| [development.md](development.md) | Struttura del codice, avvio in locale, verifiche, regole della console |
| [INSTALL.md](../INSTALL.md) e [install/](install/) | La guida d'installazione, scritta per un agente: installare, configurare, aggiornare, ripristinare, disinstallare. I suoi comandi girano in CI ([development.md](development.md#il-comando-lgw)) |
| [daily-use.md](daily-use.md) | Ambiente quotidiano sul PC: gateway sempre acceso per Claude Code, Codex e Aider, separato dallo sviluppo |

## Livello 3: decisioni

[adr/README.md](adr/README.md): indice degli Architecture Decision Record. Un ADR spiega
il contesto, la decisione e le conseguenze di una scelta. Si legge quando serve il
*perché*, non il *cosa*.

## Contratti eseguibili

[../spec/README.md](../spec/README.md): JSON Schema del modello canonico, casi di andata e
ritorno e script di validazione.

## Fonte

Il contenuto deriva dal documento di architettura
[Gateway LLM: architettura a componenti vendor-neutral](https://claude.ai/artifact/P4oXh7Pgi3pRn3WnKEP3XF).
Da qui in avanti la fonte di verità è questo repository.
