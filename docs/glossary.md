# Glossario

Termini usati nella documentazione e nel codice, con il nome inglese da usare negli
identificatori. Se un concetto non è qui, aggiungilo prima di usarlo.

| Termine | Identificatore | Definizione |
| --- | --- | --- |
| Adattatore di ingresso | `IngressAdapter` | Traduce un dialetto esterno (Chat Completions, Messages, Responses, Embeddings) nel modello canonico e ritorno |
| Adattatore provider | `ProviderAdapter` | Implementazione della SPI che traduce dal modello canonico verso un provider o un proxy (es. Bifrost) |
| Admin API | `admin-api` | API REST di amministrazione: unica porta per cambiare lo stato del sistema |
| Anteprima | `x-gateway-dry-run` | Richiesta che si ferma al piano: mostra le destinazioni ammesse e quelle tolte, con il motivo, senza chiamare provider ([ADR-0054](adr/0054-vincoli-della-richiesta-e-ricevuta.md)) |
| Auditor | `auditor` | Ruolo che legge audit log ed esportazioni senza poter modificare la configurazione |
| Bifrost | - | Proxy LLM open source (Go, Apache 2.0) usato come sidecar dietro un `ProviderAdapter` |
| Budget | `Budget` | Limite di spesa su un periodo, impostabile su organizzazione, progetto o chiave, valido a cascata |
| Capacità | `Capability` | Funzione che un deployment supporta: tool, vision, thinking, prompt caching, lunghezza di contesto, più risposte (`supports_n`), strumenti a testo libero (`supports_freeform_tools`) |
| Capacità osservata | `observed_capabilities` | Esito di una prova di capacità su un deployment (`passed`, `failed`, `inconclusive`), con data, versione e nodo; entra nel piano solo quando l'admin lo applica ([ADR-0056](adr/0056-prove-di-capacita.md)) |
| Catalogo | `Catalog` | Registro di provider, deployment, modelli logici, capacità, listini e stato di salute |
| Chiave (API key) | `ApiKey` | Credenziale di un software esterno; appartiene sempre a un progetto, mai a una persona |
| Chiave delle ricevute | `ReceiptKey` | Coppia Ed25519 con cui un nodo firma le ricevute. Nasce sul nodo e la parte privata non ne esce; il piano di controllo pubblica quella pubblica, anche dopo il ritiro ([ADR-0061](adr/0061-ricevute-firmate.md)) |
| Circuit breaker | `CircuitBreaker` | Interruttore che esclude temporaneamente un deployment dopo errori ripetuti. Non ancora nel nodo ([ADR-0028](adr/0028-salute-dei-provider-dal-ledger.md)) |
| Config Distributor | `config-distributor` | Compila lo stato desiderato in snapshot e li distribuisce ai nodi del piano dati |
| Crypto-shredding | - | Cancellazione dei payload di un'organizzazione distruggendone la chiave di cifratura |
| Deployment | `Deployment` | Modello fisico su un provider specifico (es. `claude-sonnet-x` su Anthropic, `llama3` su un Ollama) |
| Diagnosi | `lgw diagnose` | Documento senza segreti con lo stato dell'installazione: host, nodi, configurazione applicata, salute dei provider, errori recenti, con gli avvisi da guardare ([ADR-0057](adr/0057-diagnosi-e-verifica-con-lgw.md)) |
| Esecuzione remota | `remote_execution` | Flag di un deployment: il modello gira fuori anche se il provider è ospitato in casa, come i modelli `:cloud` di Ollama; il deployment non conta come locale per le policy ([ADR-0039](adr/0039-modelli-ospitati-in-casa.md)) |
| Evento di consumo | `UsageEvent` | Evento CloudEvents emesso a fine chiamata con token, costo, latenza, esito |
| Filtro | `Filter` | Interceptor della pipeline con fasi `on_request`, `on_response` e, per gli stream, `open_stream` con `StreamInterceptor::on_event`. Guarda e decide, non modifica. I guardrail della fase 9.2 sono i primi |
| Server MCP | `McpServer` | Server di strumenti, risorse e prompt registrato da un admin, che i client raggiungono su `/mcp/{nome}` con la chiave del gateway ([specifica](spec/mcp.md)). Diverso dal provider, che offre modelli |
| Catalogo MCP | `McpCatalog` | Gli elementi che un server MCP dichiara, ognuno con il suo stato. I client vedono solo quelli approvati |
| Guardrail | `GuardrailRule` | Regola sul contenuto di richieste e risposte, con un'azione: `flag` segnala, `local` tiene in casa, `block` blocca. Non modifica il testo ([specifica](spec/guardrails.md)). Diversa dalla policy, che decide sugli attributi e non legge il testo |
| Impostazione effettiva | `EffectivePolicy` | Il valore più restrittivo lungo la catena organizzazione → progetto → chiave |
| Lease | `Lease` | Posto di una richiesta in corso nello store dei contatori, per i limiti di richieste contemporanee contati sulla somma dei nodi. Il nodo lo rinnova mentre la richiesta è in corso e lo toglie alla fine; senza rinnovo scade da solo, così i posti di un nodo caduto tornano liberi ([ADR-0042](adr/0042-richieste-contate-nello-store-all-ammissione.md)) |
| Ledger dei consumi | `UsageLedger` | Registro append-only degli eventi di consumo, base per cruscotti e chargeback |
| `lgw` | `lgw-cli` | Comando che installa e gestisce un'installazione su un host: non fa domande, ha `--json` e codici d'errore stabili, non stampa segreti ([ADR-0044](adr/0044-comando-lgw.md)). Diverso da `lgw-local`, che sul PC di sviluppo compila dai sorgenti |
| Metadati | `RequestMetadata` | Soggetto, modello, token, costo, latenza, esito: si registrano sempre |
| Modello canonico | `canonical` | Formato interno, nostro e versionato, di richieste, risposte, eventi di stream e usage |
| Modello logico | `LogicalModel` | Nome stabile esposto ai client (es. `coding-top`) che il router traduce in deployment |
| Admin di installazione | `installation_admin` | Ruolo sopra le organizzazioni: le crea e ne nomina gli admin, senza vederne i dati interni ([ADR-0009](adr/0009-admin-di-installazione.md)) |
| Ospitato in casa | `on_premises` | Attributo di un provider il cui server è gestito dall'installazione; con l'esecuzione remota decide `resource.local` delle policy ([ADR-0039](adr/0039-modelli-ospitati-in-casa.md)) |
| Organizzazione | `Organization` | Tenant di primo livello; contiene progetti, utenti, provider e policy |
| Payload | `Payload` | Contenuto completo di prompt e risposte; registrato solo se la politica lo consente |
| PDP | `PolicyDecisionPoint` | Motore che decide se una richiesta è permessa |
| PEP | `PolicyEnforcementPoint` | Punto del piano dati che autentica e applica la decisione del PDP |
| Piano | - | Uno dei quattro gruppi di componenti: dati, identità, controllo, osservabilità |
| Progetto | `Project` | Tenant di secondo livello dentro un'organizzazione; possiede le chiavi |
| Prova di capacità | `CapabilityTest` | Serie fissa di richieste brevi che un nodo manda a un deployment per misurare strumenti, output strutturato, immagini e ragionamento ([ADR-0056](adr/0056-prove-di-capacita.md)) |
| Prova di confinamento | `lgw confine` | Esecuzione dei test di un'applicazione in un container dove l'unica strada è il gateway: fallisce se l'applicazione ne cerca un'altra ([ADR-0055](adr/0055-prova-di-confinamento.md)) |
| Provider | `Provider` | Fornitore o endpoint di modelli: Anthropic, OpenAI, xAI, Google, vLLM, Ollama, LM Studio |
| Proxy fidato | `trusted_proxies` | Rete di un reverse proxy davanti al piano di controllo, da cui si accetta l'indirizzo del client scritto nell'intestazione scelta dall'installazione, `X-Forwarded-For` o `Forwarded` ([ADR-0040](adr/0040-ip-del-client-e-limiti-sul-login.md), [ADR-0041](adr/0041-intestazione-dell-indirizzo-del-client.md)) |
| Regole di uscita | `egress` | Destinazioni che i provider ospitati in casa e gli identity provider possono raggiungere: indirizzi pubblici sì, privati solo dalla lista dell'installazione, metadati del cloud mai; si controllano a ogni connessione ([ADR-0038](adr/0038-controlli-di-rete-a-ogni-connessione.md)) |
| Ricevuta | `x-gateway-receipt` | Quello che il gateway ha fatto con una richiesta: destinazioni tentate, località, traduzione, avvisi, versione della configurazione ([ADR-0054](adr/0054-vincoli-della-richiesta-e-ricevuta.md)) |
| Ricevuta firmata | `x-gateway-receipt-jws` | La ricevuta come JWT firmato dal nodo, con l'id della richiesta e un'impronta del corpo: chi ha le chiavi pubbliche la verifica senza rete e senza accesso al gateway ([ADR-0061](adr/0061-ricevute-firmate.md), fase 9.1) |
| Rotta | `Route` | Regola che associa un modello logico a una lista ordinata o pesata di deployment, con fallback |
| Sentinella | `sentinel` | Il container della prova di confinamento che fa da DNS, inoltra le connessioni al gateway e registra ogni altro tentativo ([lgw.md](spec/lgw.md#la-sentinella)) |
| Slot | `slot` | Uno dei due posti, `a` e `b`, in cui gira il nodo di un host, ciascuno con il suo Bifrost e le sue porte. All'aggiornamento il nodo nuovo parte nello slot libero e il vecchio si ritira quando il nuovo è pronto ([ADR-0043](adr/0043-installazione-di-produzione-con-caddy-e-slot.md)) |
| Snapshot | `ConfigSnapshot` | Configurazione compilata, immutabile e versionata, caricata in memoria da ogni nodo |
| SPI | - | Service Provider Interface: interfaccia che un plugin implementa per estendere il nucleo |
| Store dei contatori | `CounterStore` | Archivio chiave-valore condiviso dai nodi per rate limit, lease e spesa recente dei budget. Parla il protocollo Redis (Valkey di riferimento) ed è facoltativo: serve con più di un nodo ([ADR-0011](adr/0011-store-contatori-protocollo-redis.md)) |
| Tenant | `tenant_id` | Identificatore di organizzazione presente su ogni entità |
| Token della chat | `ChatToken` | JWT breve (15 minuti) firmato dal piano di controllo con cui la chat della console chiama i nodi al posto di una chiave; i nodi lo verificano con le chiavi pubbliche dello snapshot ([ADR-0036](adr/0036-chat-nella-console.md)) |
| Vincoli della richiesta | `x-gateway-constraints` | Restrizioni che l'applicazione dichiara per una richiesta: località, famiglie, fallback, modalità. Possono solo restringere quello che l'admin permette ([ADR-0054](adr/0054-vincoli-della-richiesta-e-ricevuta.md)) |
| Verifica | `lgw verify` | Anteprima e richiesta piccola per ogni modello logico, con una chiave temporanea; l'esito si salva e si confronta con il precedente per trovare le regressioni di un aggiornamento ([ADR-0057](adr/0057-diagnosi-e-verifica-con-lgw.md)) |
