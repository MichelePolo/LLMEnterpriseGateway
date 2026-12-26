# LLM Enterprise Gateway · Strategia open source

23 dicembre 2026 · v0.5.2 · [Versione PDF](2026-12-23-strategia-open-source.pdf)

## 01. Perché scegliere questo gateway?

Il progetto è già pubblico con licenza Apache 2.0. Prima di promuoverlo, darei a chi lo scopre su GitHub una prova che può ripetere sul proprio software.

> **Decisione proposta · Rimandare il minisito**
>
> Nelle alternative esaminate ho trovato quasi tutte le singole funzioni di LGW. Il vantaggio da verificare è permettere a uno sviluppatore di dimostrare dove arrivano le richieste della propria applicazione e quali funzionalità conserva passando da un vendor al modello di casa.

### Una domanda concreta per attirare i primi utilizzatori

**Se spengo il PC che esegue il modello, la mia app si ferma o invia la richiesta a qualcun altro?** È una domanda pertinente per chi usa Ollama con software che può richiamare servizi esterni. Una regola corretta nel gateway copre solo i tentativi che lo attraversano.

| Progetto | Cosa provare | Cosa pubblicare se riesce |
| --- | --- | --- |
| **Selfcare**<br>Prima prova | Una funzione con dati sintetici, una destinazione locale e una riserva simulata. Provocare un rifiuto, un guasto e una risposta errata. | Un esempio minimale di app con due configurazioni. Il lettore vede i tentativi prima e dopo aver limitato la rotta. |
| **Aether**<br>Seconda prova | Ripetere un compito con un modello locale e uno remoto. Verificare streaming, strumenti e parametri tradotti. | Una matrice con versioni, esito e limiti. Distinguere il percorso nativo dal percorso tradotto. |
| **Pillole e Nòus**<br>Conferma successiva | Confrontare su testi autorizzati la rifinitura locale con quella remota. Conservare il batch di distillazione e distribuire contenuti verificati. | Una prova riproducibile con dati di esempio. Mostrare qualità editoriale, vincoli e costo per idea accettata. |

### La risorsa da valorizzare subito

La guida d’installazione è versionata, eseguita in CI e utilizzabile da un agente. La roadmap documenta una VM in cui un agente ha configurato cinque CLI con Ollama preservando i file di configurazione verificati. Rendere altrettanto semplice la prova della propria applicazione sarebbe una ragione concreta per provare LGW.

**Pubblico iniziale.** Sviluppatori che usano sia API esterne sia modelli locali e vogliono capire cosa succede quando cambia un modello, una regola o un SDK.

**Riferimenti.** [LGW v0.5.2](https://github.com/MichelePolo/LLMEnterpriseGateway/blob/v0.5.2/README.md) (74a3743), [guida per gli agenti](https://github.com/MichelePolo/LLMEnterpriseGateway/blob/v0.5.2/docs/adr/0030-installazione-eseguibile-da-un-agente.md) e [prove in VM, fasi 7.5 e 7.7](https://github.com/MichelePolo/LLMEnterpriseGateway/blob/v0.5.2/docs/roadmap.md). Le prove in VM appartengono al progetto. Restano da ripetere l’installazione con Codex come agente e il percorso xAI con credenziali reali.

## 02. Le alternative più vicine

Ho cercato progetti che potrebbero già risolvere ciascun problema. La documentazione pubblica permette di escludere diverse pretese di originalità.

| Progetto | Cosa documenta già | Conseguenza per LGW |
| --- | --- | --- |
| [**Ollama**](https://docs.ollama.com/faq)<br>[**RouteLabs**](https://github.com/routelabsai/router) | Ollama può disattivare le proprie funzioni cloud. RouteLabs comprende regole locali e remote e una verifica preventiva delle rotte. | Chiedere se l’app ha un’altra via di uscita. Ripetere la verifica quando cambia la configurazione. |
| [**RouteForge**](https://github.com/mani-mal/routeForge) | Calcola le destinazioni ammesse per applicazione, blocca la richiesta se nessuna è idonea e simula nuove policy sui dati storici. | È il confronto diretto per le policy. Testare la corrispondenza tra quanto l’app mostra e i tentativi effettivi anche sotto guasto. |
| [**Bifrost**](https://docs.getbifrost.ai/providers/test-harness-coverage)<br>[CLI per agenti](https://docs.getbifrost.ai/cli-agents/overview)<br>[**llm-comply**](https://github.com/Oaklight/llm-comply) | Bifrost documenta lanciatori per agenti e test di traduzione. llm-comply controlla più formati API rispetto alle relative specifiche. | Un elenco di API supportate dice poco sul compito reale. Ripetere il flusso di un client sulle versioni installate dall’utente. |
| [**OpenRouter**](https://openrouter.ai/docs/features/provider-routing)<br>[**Vercel**](https://vercel.com/docs/ai-gateway/models-and-providers/provider-options) | Entrambi consentono una lista restrittiva dei provider. OpenRouter può richiedere il supporto dei parametri inviati. | Rendere visibili gli adattamenti semantici, per esempio uno strumento tradotto o rimosso. Consentire di fermarsi prima dell’invio. |
| [**Metrum**](https://github.com/metrum-ai/router)<br>[**Inference Receipts**](https://github.com/Finest-AI/inference-receipts) | Metrum descrive requisiti di qualità basati su valutazioni periodiche. Inference Receipts propone attestazioni senza contenuto. | Verificare il beneficio di un rapporto semplice da leggere e ripetere in CI prima di introdurre un nuovo formato. |

### Quali problemi sono stati segnalati da altri sviluppatori?

La richiesta [Ollama #12436](https://github.com/ollama/ollama/issues/12436) riguarda il rischio di riattivare il cloud con una modifica. In [Claude Code #51239](https://github.com/anthropics/claude-code/issues/51239) il client si bloccava mentre la chiamata diretta rispondeva. In [Codex #26234](https://github.com/openai/codex/issues/26234) si discute la compatibilità degli strumenti MCP attraverso API compatibili con Responses.

> **Che cosa possiamo concludere**
>
> Esistono esempi concreti di entrambi i problemi. Le segnalazioni storiche non misurano il numero di potenziali utilizzatori. La verifica decisiva è osservare se altri riescono a ripetere la prova e vogliono conservarla nei loro test.

**Metodo.** Confronto delle funzionalità dichiarate nei progetti e nelle guide collegate, senza esecuzione comparativa dei concorrenti. Il campione comprende alternative open source e servizi ospitati. L’assenza di una funzione dalle guide consultate non ne dimostra l’assenza dal mercato.

## 03. Dove si ferma la regola “solo locale”

Ho verificato separatamente il nodo Rust e il motore TypeScript di Selfcare. Una seconda destinazione può essere scelta dall’app anche dopo un rifiuto del gateway.

- **103 / 103** test del nodo superati
- **12 / 12** test IA di Selfcare superati
- **12** scenari aggiuntivi simulati

### Cosa dimostra il test del nodo

Il test delle policy imposta una rotta mista e vieta le destinazioni esterne. Con Ollama irraggiungibile l’evento riporta un solo tentativo verso il deployment locale. Un altro test conferma che la rotta di riserva verso Anthropic funziona quando è consentita. Entrambi usano ambienti simulati.

### Cosa succede nel motore di Selfcare

Ho simulato sei esiti per il compito dispensa con e senza un secondo motore. Tutte le risposte HTTP sono simulate in memoria. La tabella conta le sole richieste di inferenza.

| Esito iniziale simulato | LGW + riserva nell’app | Solo LGW nell’app |
| --- | --- | --- |
| **200 e JSON valido** | 1 a LGW, 0 alla riserva | 1 a LGW, esito valido |
| **403** per accesso negato | 1 a LGW, **1 alla riserva** | 1 a LGW, errore |
| **429** per limite raggiunto | 1 a LGW, **1 alla riserva** | 1 a LGW, errore |
| **503** servizio indisponibile | 1 a LGW, **1 alla riserva** | 1 a LGW, errore |
| **Errore di rete** simulato | 1 a LGW, **1 alla riserva** | 1 a LGW, errore |
| **JSON fuori schema** | 2 a LGW, **1 alla riserva** | 2 a LGW, errore |

> **Interpretazione dei risultati**
>
> Tutti e cinque i casi di errore hanno attivato la riserva quando era configurata. È coerente con la logica di Selfcare. Se la funzione promette elaborazione locale, il backend deve limitare anche i propri tentativi. LGW non vede le chiamate dirette ad altri servizi.

**Limite della prova.** I test sono separati, con configurazioni sintetiche. Resta da provare l’intera app osservando anche il traffico in uscita. Non ho esaminato la configurazione in produzione.

**Riproducibilità.** `cargo test --offline --locked -p lgw-gateway`, [test della policy](https://github.com/MichelePolo/LLMEnterpriseGateway/blob/v0.5.2/crates/gateway/src/tests.rs#L1499). Selfcare cecacc9, `apps/server/test/ai.test.ts` e simulazione temporanea su `aiFromEnv`, motore `openai`, rotte `lgw,reserve` e `lgw`. Il secondo motore è un simulatore designato come esterno. Nessun dato personale o credenziale.

## 04. Quando ha senso il minisito

Propongo di usare GitHub per verificare l’idea. Il minisito avrà un compito preciso solo dopo che qualcuno sarà riuscito a ripetere la dimostrazione per conto proprio.

### Cosa aggiungere alla prossima versione

#### 1. Prima della chiamata · Mostrare i vincoli effettivi

Partire dal simulatore Cedar e dalle capacità dei modelli. Elencare i destinatari, incluse le riserve, e indicare cosa verrà tradotto, perso o rifiutato. Bloccare la richiesta se la traduzione rimuove uno strumento essenziale.

#### 2. Durante la chiamata · Rispettare la scelta del prodotto

Associare alla richiesta i vincoli accettati dal backend. Ricontrollarli sullo snapshot del nodo a ogni tentativo. Se la configurazione cambia, impedire che il nuovo percorso ampli i destinatari o perda una capacità obbligatoria.

#### 3. Dopo la chiamata · Rendere ripetibile la prova

Collegare le richieste LGW all’operazione dell’app. Esportare tentativi, adattamenti e versione senza prompt. Fallire il test in CI se il rapporto diverge dai conteggi di due provider simulati o dal traffico osservato nel test.

### Soglie proposte per decidere se investire

| Criterio | Prova prima del minisito |
| --- | --- |
| **Differenza utile** | Ripetere lo stesso scenario con LGW e un’alternativa vicina, a parità di client e guasti. Pubblicare passaggi, codice necessario e limiti. Se un semplice esempio per il concorrente dà lo stesso risultato con lo stesso sforzo, rivedere la proposta. |
| **Riproducibilità** | Tre persone esterne completano autonomamente la demo da una release, senza chiavi cloud. Il test deve anche rilevare una configurazione volutamente sbagliata, poi passare dopo la correzione. |
| **Adozione reale** | Almeno due progetti indipendenti ripetono la verifica dopo un cambio di configurazione o versione. Raccogliere feedback volontario tramite issue, senza chiedere log integrali o chiavi. |

> **Se le prove riescono**
>
> Mostrare il guasto, le due configurazioni e il risultato. Offrire la demo da ripetere, la matrice di compatibilità della release e il collegamento per segnalare un caso che manca.

**Stato.** Ipotesi di sviluppo e soglie decisionali, da validare. Sono già disponibili [la valutazione delle policy](https://github.com/MichelePolo/LLMEnterpriseGateway/blob/v0.5.2/spec/openapi/admin.yaml#L4522), [gli eventi di consumo](https://github.com/MichelePolo/LLMEnterpriseGateway/blob/v0.5.2/spec/schemas/events/0.1/usage.schema.json) e [le regole di traduzione](https://github.com/MichelePolo/LLMEnterpriseGateway/blob/v0.5.2/docs/spec/canonical-mappings.md). La [guida ai contributi](https://github.com/MichelePolo/LLMEnterpriseGateway/blob/v0.5.2/CONTRIBUTING.md) accoglie segnalazioni e proposte tramite issue. Nessun minisito è stato creato o pubblicato.
