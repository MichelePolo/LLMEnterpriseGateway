# Domande aperte

Decisioni non ancora prese. Quando una domanda si chiude, la risposta va nel documento
pertinente (o in un ADR, se architetturale) e la riga si rimuove da qui.

## Modello canonico

Confermate con Michele (2026-12-11) e riportate nella
[bozza v0.1](spec/canonical-model.md#scelte-di-fondo): ruolo `tool` separato, ragionamento
cifrato solo verso lo stesso provider e modello, campionamento non supportato scartato con
avviso (funzioni che cambiano il significato in errore), `n > 1` solo nativo dove il
deployment ha `supports_n`. Confermate il 2026-12-12: versione dello schema solo dove il dato
esce dalla memoria; strumenti a testo libero evitati a monte con `supports_freeform_tools`, poi
"traduci" (default) o "rifiuta". Restano aperte, ma non bloccano la specifica:

| Domanda | Proposta in bozza | Blocca |
| --- | --- | --- |
| Valore iniziale delle capacità `supports_n` e `supports_freeform_tools` per LM Studio e xAI | Per ora «no», come ogni cella «?» della matrice ([valori di partenza](spec/inference-api.md#valori-di-partenza-delle-capacità)). Ollama verificato: nessuno dei due ([bifrost.md](spec/bifrost.md#ollama)); Google nemmeno, perché Bifrost restituisce una sola scelta. xAI documenta `n` e Bifrost lo passa ([bifrost.md](spec/bifrost.md#xai-e-google)) | Fase 7.6 (prova con una chiave xAI) |
| Scala unificata di `effort` e corrispondenza con budget di token Anthropic | Da tarare per modello nel catalogo | Dopo il primo rilascio |

## Inference API

| Domanda | Blocca | Note |
| --- | --- | --- |
| Fallback dopo il primo token già inviato al client: vietato, o ripartenza con errore esplicito? | Dopo il primo rilascio | Il PoC lo vieta: fallback solo prima del primo byte, poi errore nello stream |
| xAI su Responses: per xAI Chat Completions è un endpoint di compatibilità, e il ragionamento cifrato esiste solo in Responses. Bifrost non ha una rotta passthrough per xAI: serve un adattatore nativo, o basta la rotta unificata `/v1/responses` di Bifrost? | Dopo la 6.5 | Oggi xAI passa da Chat Completions senza ragionamento cifrato ([bifrost.md](spec/bifrost.md#xai-e-google)); con Ollama la rotta Responses di Bifrost perdeva il ragionamento cifrato |
| Id delle chiamate di Gemini con la firma dentro (centinaia di caratteri): un fallback a metà conversazione verso un'altra famiglia li rimanda com'è | No | Da verificare che le altre famiglie accettino id così lunghi; verso Gemini un id senza firma passa, perché Bifrost manda il valore di scavalco di Google |
| Ingresso a token degli embedding verso un modello che non è di OpenAI: oggi passa com'è e Ollama lo rifiuta. LangChain manda token per default (`check_embedding_ctx_length`): conviene ritradurli in testo quando il client ha usato il tokenizer di OpenAI? | No | Il gateway non sa con quale tokenizer il client li ha calcolati; chi usa LangChain può spegnere l'opzione ([modello canonico](spec/canonical-model.md#embedding)) |
| Una quota del provider a zero (Gemini col piano gratuito: `gemini-4-neon` risponde 429 con `limit: 0`) arriva come `rate_limited`, cioè un limite passeggero: va riconosciuta come errore di configurazione, che non si riprova? | No | Visto sul PC il 2026-12-16; il messaggio di Google lo dice, ma il nodo oggi non lo legge |

## Client CLI

| Domanda | Blocca | Note |
| --- | --- | --- |
| Bifrost è fedele anche con una chiave vera di xAI? | Fase 7.6 | Verificato con un provider finto; Google è verificato anche con la chiave vera ([bifrost.md](spec/bifrost.md#xai-e-google)). La prova usa `probe_bifrost.py --xai-model --xai-key-file` |
| Supporto a Antigravity e Gemini CLI: quale dialetto usano verso un gateway? | Dopo il primo rilascio |  |
| Stato lato provider (risposte salvate, file, vector store, container) in inoltro fedele: credenziali o progetto del provider per tenant, oppure archivio del gateway? | Dopo il primo rilascio | Oggi rifiutato ([clients.md](clients.md#claude-code)) perché l'account del provider è condiviso tra i tenant |

## Admin API

| Domanda | Blocca | Note |
| --- | --- | --- |
| Collegamento esplicito di due identità della stessa persona (es. Google ed Entra): da chi viene approvato e come si audita? | Dopo la 6.3 | Oggi la stessa email da un altro provider è rifiutata con `identity_conflict` |
| Gruppi Google: l'ID token di Google non porta i gruppi. Servono la Directory API (account di servizio) o basta il claim `hd` del dominio Workspace? | Dopo la 6.3 | Le mappature funzionano già con `hd` e con il claim `groups` degli altri provider |
| Proxy d'uscita per le reti aziendali che obbligano a uscire da un proxy: i client in uscita ignorano le variabili d'ambiente del proxy ([ADR-0038](adr/0038-controlli-di-rete-a-ogni-connessione.md)) | No | Servirà un'impostazione esplicita dell'installazione, con il proxy controllato a sua volta dalle regole di uscita |
| Elenco e revoca delle sessioni aperte (proprie e, per gli admin, dei membri) | Dopo la 6.3 | Oggi una sessione finisce con il logout, la scadenza, la rimozione del membro o la disattivazione del provider |
| Interruttore di organizzazione per vietare i token personali ai membri | Dopo la 6.3 | |
| Soglie di avviso dei budget (`alert_thresholds`): che evento producono e chi lo riceve (email, webhook, console)? | Dopo la 6.4 | Le soglie si salvano e arrivano nello snapshot; oggi il nodo registra nei log solo il budget esaurito con `alert_only` ([ADR-0024](adr/0024-limiti-e-budget-sui-nodi.md)) |
| Store dei contatori in modalità cluster: lo script di ammissione tocca insieme le chiavi di chiave, progetto e organizzazione, che in un cluster starebbero su nodi diversi | Dopo il primo rilascio | Oggi serve un'istanza sola, con replica e failover ([ADR-0042](adr/0042-richieste-contate-nello-store-all-ammissione.md)). Una strada: lo stesso hash tag per tutte le chiavi di un'organizzazione |

## Dashboard

| Domanda | Blocca | Note |
| --- | --- | --- |
| Immagini e `lgw` per arm64 | Dopo il primo rilascio | Solo amd64 nella 7.5 ([ADR-0045](adr/0045-rilasci-release-please-e-immagini.md)): con il repository privato i runner arm di GitHub sono a pagamento |
| Attestazioni di provenienza delle immagini e di `lgw` | Dopo il primo rilascio | Con il repository privato richiedono GitHub Enterprise; oggi c'è `SHA256SUMS` nella release ([ADR-0045](adr/0045-rilasci-release-please-e-immagini.md)) |
| Nodi su altri host: la pagina della guida, con l'URL pubblico in HTTPS e Valkey condiviso | Dopo il primo rilascio | L'installazione della 7.5 è su un host solo ([ADR-0043](adr/0043-installazione-di-produzione-con-caddy-e-slot.md)) |
| Consumi per utente: gli eventi non portano ancora `tenant.user_id` | Dopo la 6.4 | Servirà quando le chiavi personali o l'inoltro dell'identità dell'utente finale lo renderanno disponibile. La chat della console lo porta già per le sue richieste, dal 2026-12-18 ([ADR-0036](adr/0036-chat-nella-console.md)) |
| La panoramica mostra una revoca come «Modifica chiave API»: l'elenco delle versioni di configurazione deve portare l'azione dell'audit (`key.revoked`)? | No | Oggi `ConfigVersion` conosce solo creazione, modifica ed eliminazione; cambiarlo tocca il contratto dell'Admin API |
| La creazione di una chiave dalla console non chiede il progetto: va sempre nel progetto predefinito | Più progetti per org | Con più progetti serve un selettore nel dialogo o la creazione dalla pagina del progetto |
| Policy Cedar sulle operazioni di amministrazione (ADR-0015 le prevede) | Dopo la 6.4 | Oggi lo schema ha solo `infer`; servono azioni e attributi dell'Admin API |
| La chat della console non mostra il ragionamento dei modelli non Anthropic. La traduzione verso Messages lo tiene nel consumo, perché Claude Code lo rimanderebbe senza una firma valida. Va mostrato alla chat, che non lo rimanda, o la chat usa un altro dialetto per quei modelli? | No | La via più corta: passarlo senza firma solo a chi usa il token della chat, visto che la console rimanda solo ragionamento firmato. Cambia la regola di [canonical-mappings.md](spec/canonical-mappings.md#messages-servito-da-unaltra-famiglia) per un solo client. Visto il 2026-12-18 con gpt-5.4-nano, Gemini e i modelli locali |
| La chat chiede sempre il ragionamento `adaptive`, ma i modelli Claude che vogliono `budget_tokens` (come Haiku 4.5) rispondono 400 | No | Oggi la console mostra l'errore e suggerisce di spegnere il ragionamento. `/v1/models` potrebbe dire in `gateway` quale forma di ragionamento accetta il modello |

## Installazione

| Domanda | Blocca | Note |
| --- | --- | --- |
| Un proxy davanti a Caddy: Caddy sostituisce l'`X-Forwarded-For` che arriva da un indirizzo non fidato, quindi per il piano di controllo ogni client ha l'indirizzo del proxy. E lascia passare `Forwarded` com'è: con `client_address_header` a `forwarded`, un client che raggiunge Caddy sceglie il proprio indirizzo, contro l'[ADR-0041](adr/0041-intestazione-dell-indirizzo-del-client.md). `lgw` deve scrivere i `trusted_proxies` dell'installazione anche nel Caddyfile, e togliere `Forwarded` quando arriva da chi non è fidato? | Installazioni dietro un proxy | Verificato il 2026-12-20 con l'immagine di Caddy dell'installazione (2.11.9). La guida dice di non cambiare `client_address_header` ([url-pubblico-e-tls.md](install/url-pubblico-e-tls.md#dietro-un-altro-proxy)) |
| La propagazione conta anche il nodo dello slot spento: un'installazione fatta con `lgw` mostra 1 nodo su 2 per sempre, e la panoramica della console non dà mai la configurazione come applicata dappertutto | No | I nodi registrati sono due, uno per slot ([ADR-0043](adr/0043-installazione-di-produzione-con-caddy-e-slot.md)). Contare solo i nodi visti di recente, o solo lo slot attivo? La guida oggi chiede almeno 1 ([provider.md](install/provider.md#verifica)) |
| Un certificato `files` rinnovato richiede di riavviare Caddy, e `lgw` non ha un comando per farlo | No | La guida usa `docker restart` sul container di Caddy dell'installazione ([url-pubblico-e-tls.md](install/url-pubblico-e-tls.md#il-certificato-con-files)) |
| L'URL pubblico non si cambia dopo l'installazione: `install` con un altro URL risponde `install.options_differ` | No | Cambiano il Caddyfile, le porte e il `gateway_url`. Un backup non basta per spostarsi su un'installazione nuova: le chiavi dei provider sono cifrate con la chiave master, che sta in `secrets/` e non nel backup |
