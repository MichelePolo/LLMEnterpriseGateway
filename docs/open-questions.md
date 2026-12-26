# Domande aperte

Decisioni non ancora prese. Quando una domanda si chiude, la risposta va nel documento
pertinente (o in un ADR, se architetturale) e la riga si rimuove da qui.

## Modello canonico

Confermate con Michele (2026-12-11) e riportate nella
[specifica](spec/canonical-model.md#scelte-di-fondo): ruolo `tool` separato, ragionamento
cifrato solo verso lo stesso provider e modello, campionamento non supportato scartato con
avviso (funzioni che cambiano il significato in errore), `n > 1` solo nativo dove il
deployment ha `supports_n`. Confermate il 2026-12-12: versione dello schema solo dove il dato
esce dalla memoria; strumenti a testo libero evitati a monte con `supports_freeform_tools`, poi
"traduci" (default) o "rifiuta". Restano aperte, ma non bloccano la specifica:

| Domanda | Proposta | Blocca |
| --- | --- | --- |
| Valore iniziale delle capacità `supports_n` e `supports_freeform_tools` per LM Studio e xAI | Per ora «no», come ogni cella «?» della matrice ([valori di partenza](spec/inference-api.md#valori-di-partenza-delle-capacità)). Ollama verificato: nessuno dei due ([bifrost.md](spec/bifrost.md#ollama)); Google nemmeno, perché Bifrost restituisce una sola scelta. xAI documenta `n` e Bifrost lo passa ([bifrost.md](spec/bifrost.md#xai-e-google)) | No: prova di Michele con una chiave xAI, dopo la 0.5.0 |
| Scala unificata di `effort` e corrispondenza con budget di token Anthropic | Da tarare per modello nel catalogo | Dopo il primo rilascio |

## Inference API

| Domanda | Blocca | Note |
| --- | --- | --- |
| Fallback dopo il primo token già inviato al client: vietato, o ripartenza con errore esplicito? | Dopo il primo rilascio | Il nodo lo vieta: fallback solo prima del primo byte, poi errore nello stream |
| xAI su Responses: per xAI Chat Completions è un endpoint di compatibilità, e il ragionamento cifrato esiste solo in Responses. Bifrost non ha una rotta passthrough per xAI: serve un adattatore nativo, o basta la rotta unificata `/v1/responses` di Bifrost? | Dopo il primo rilascio | Oggi xAI passa da Chat Completions senza ragionamento cifrato ([bifrost.md](spec/bifrost.md#xai-e-google)); con Ollama la rotta Responses di Bifrost perdeva il ragionamento cifrato |
| Id delle chiamate di Gemini con la firma dentro (centinaia di caratteri): un fallback a metà conversazione verso un'altra famiglia li rimanda com'è | No | Da verificare che le altre famiglie accettino id così lunghi; verso Gemini un id senza firma passa, perché Bifrost manda il valore di scavalco di Google |
| Ingresso a token degli embedding verso un modello che non è di OpenAI: oggi passa com'è e Ollama lo rifiuta. LangChain manda token per default (`check_embedding_ctx_length`): conviene ritradurli in testo quando il client ha usato il tokenizer di OpenAI? | No | Il gateway non sa con quale tokenizer il client li ha calcolati; chi usa LangChain può spegnere l'opzione ([modello canonico](spec/canonical-model.md#embedding)) |
| Una quota del provider a zero (Gemini col piano gratuito: `gemini-4-neon` risponde 429 con `limit: 0`) arriva come `rate_limited`, cioè un limite passeggero: va riconosciuta come errore di configurazione, che non si riprova? | No | Visto sul PC il 2026-12-16; il messaggio di Google lo dice, ma il nodo oggi non lo legge |

## Client CLI

| Domanda | Blocca | Note |
| --- | --- | --- |
| Bifrost è fedele anche con una chiave vera di xAI? | No: prova di Michele dopo la 0.5.0 | Verificato con un provider finto; Google è verificato anche con la chiave vera ([bifrost.md](spec/bifrost.md#xai-e-google)). La prova usa `probe_bifrost.py --xai-model --xai-key-file` |
| Supporto a Antigravity e Gemini CLI: quale dialetto usano verso un gateway? | Dopo il primo rilascio |  |
| Stato lato provider (risposte salvate, file, vector store, container) in inoltro fedele: credenziali o progetto del provider per tenant, oppure archivio del gateway? | Dopo il primo rilascio | Oggi rifiutato ([clients.md](clients.md#claude-code)) perché l'account del provider è condiviso tra i tenant |
| `service_tier` in inoltro fedele: Messages verso Anthropic e Responses verso OpenAI lo inoltrano nel corpo, e il livello prioritario costa di più di quello che il listino conosce. Va rifiutato come i campi con stato, aggiunto al listino, o lasciato al budget? | No | Tradotto non parte mai, con un avviso ([mappature](spec/canonical-mappings.md#richiesta)); visto il 2026-12-25 durante l'analisi dell'[ADR-0058](adr/0058-elenco-dei-campi-inoltrati-su-chat-completions.md) |

## Admin API

| Domanda | Blocca | Note |
| --- | --- | --- |
| Collegamento esplicito di due identità della stessa persona (es. Google ed Entra): da chi viene approvato e come si audita? | Dopo il primo rilascio | Oggi la stessa email da un altro provider è rifiutata con `identity_conflict` |
| Gruppi Google: l'ID token di Google non porta i gruppi. Servono la Directory API (account di servizio) o basta il claim `hd` del dominio Workspace? | Dopo il primo rilascio | Le mappature funzionano già con `hd` e con il claim `groups` degli altri provider |
| Proxy d'uscita per le reti aziendali che obbligano a uscire da un proxy: i client in uscita ignorano le variabili d'ambiente del proxy ([ADR-0038](adr/0038-controlli-di-rete-a-ogni-connessione.md)) | No | Servirà un'impostazione esplicita dell'installazione, con il proxy controllato a sua volta dalle regole di uscita |
| Elenco e revoca delle sessioni aperte (proprie e, per gli admin, dei membri) | Dopo il primo rilascio | Oggi una sessione finisce con il logout, la scadenza, la rimozione del membro o la disattivazione del provider |
| Interruttore di organizzazione per vietare i token personali ai membri | Dopo il primo rilascio | |
| Soglie di avviso dei budget (`alert_thresholds`): che evento producono e chi lo riceve (email, webhook, console)? | Dopo il primo rilascio | Le soglie si salvano e arrivano nello snapshot; oggi il nodo registra nei log solo il budget esaurito con `alert_only` ([ADR-0024](adr/0024-limiti-e-budget-sui-nodi.md)) |
| Tempo del primo byte dei server in casa: 60 secondi di default, come per i fornitori. Un modello caricato a freddo può metterci di più, e la prima richiesta scade con `504`: un default più lungo per i provider `on_premises`, o un avviso quando la prova di connessione vede un modello non caricato? | No | Visto il 2026-12-20 nella prova con un agente: `agility:latest` di Ollama, con un prompt incorporato di circa 80.000 token, a freddo risponde in 115 s. Oggi la guida spiega come alzare il tempo ([diagnosi.md](install/diagnosi.md#richieste-lente)) |
| Store dei contatori in modalità cluster: lo script di ammissione tocca insieme le chiavi di chiave, progetto e organizzazione, che in un cluster starebbero su nodi diversi | Dopo il primo rilascio | Oggi serve un'istanza sola, con replica e failover ([ADR-0042](adr/0042-richieste-contate-nello-store-all-ammissione.md)). Una strada: lo stesso hash tag per tutte le chiavi di un'organizzazione |

## Dashboard

| Domanda | Blocca | Note |
| --- | --- | --- |
| Consumi per utente: solo la chat della console mette `tenant.user_id` negli eventi | Dopo il primo rilascio | Servirà quando le chiavi personali o l'inoltro dell'identità dell'utente finale lo renderanno disponibile. La chat della console lo porta già per le sue richieste, dal 2026-12-18 ([ADR-0036](adr/0036-chat-nella-console.md)) |
| La panoramica mostra una revoca come «Modifica chiave API»: l'elenco delle versioni di configurazione deve portare l'azione dell'audit (`key.revoked`)? | No | Oggi `ConfigVersion` conosce solo creazione, modifica ed eliminazione; cambiarlo tocca il contratto dell'Admin API |
| Policy Cedar sulle operazioni di amministrazione (ADR-0015 le prevede) | Dopo il primo rilascio | Oggi lo schema ha solo `infer`; servono azioni e attributi dell'Admin API |
| La chat della console non mostra il ragionamento dei modelli non Anthropic. La traduzione verso Messages lo tiene nel consumo, perché Claude Code lo rimanderebbe senza una firma valida. Va mostrato alla chat, che non lo rimanda, o la chat usa un altro dialetto per quei modelli? | No | La via più corta: passarlo senza firma solo a chi usa il token della chat, visto che la console rimanda solo ragionamento firmato. Cambia la regola di [canonical-mappings.md](spec/canonical-mappings.md#messages-servito-da-unaltra-famiglia) per un solo client. Visto il 2026-12-18 con gpt-5.4-nano, Gemini e i modelli locali |
| La chat chiede sempre il ragionamento `adaptive`, ma i modelli Claude che vogliono `budget_tokens` (come Haiku 4.5) rispondono 400 | No | Oggi la console mostra l'errore e suggerisce di spegnere il ragionamento. `/v1/models` potrebbe dire in `gateway` quale forma di ragionamento accetta il modello |

## Installazione

I quattro limiti trovati provando la guida sono risolti: la [roadmap](roadmap.md) dice
come. Restano quattro domande per dopo il primo rilascio:

| Domanda | Blocca | Note |
| --- | --- | --- |
| Immagini e `lgw` per arm64 | Dopo il primo rilascio | Solo amd64 nella 7.5 ([ADR-0045](adr/0045-rilasci-release-please-e-immagini.md)). Con il repository pubblico i runner arm standard di GitHub sono gratuiti ([ADR-0050](adr/0050-repository-pubblico-da-subito.md)) |
| Attestazioni di provenienza delle immagini e di `lgw` | Dopo il primo rilascio | Con il repository privato richiedevano GitHub Enterprise; da pubblico sono possibili ([ADR-0050](adr/0050-repository-pubblico-da-subito.md)). Oggi c'è `SHA256SUMS` nella release ([ADR-0045](adr/0045-rilasci-release-please-e-immagini.md)) |
| Nodi su altri host: la pagina della guida, con l'URL pubblico in HTTPS e Valkey condiviso | Dopo il primo rilascio | L'installazione della 7.5 è su un host solo ([ADR-0043](adr/0043-installazione-di-produzione-con-caddy-e-slot.md)) |
| Le span di Bifrost nell'installazione: accendere il suo plugin `otel` quando il nodo esporta le tracce, e con quale indirizzo del collector? | No | Il nodo manda già il contesto, e con il plugin acceso le span di Bifrost entrano nella sua traccia, verificato il 2026-12-26 ([observability.md](observability.md)). Ma `bifrost-config.json` non ha il plugin, e Bifrost si configura solo da quel file ([ADR-0034](adr/0034-bifrost-configurato-da-file-senza-chiavi-e-senza-registro.md)) |

## Rilascio pubblico

Nessuna domanda aperta. L'indirizzo email negli autori dei commit resta nella storia,
scelta di Michele del 2026-12-20 ([ADR-0050](adr/0050-repository-pubblico-da-subito.md)).

## Verificabilità

Domande della [fase 8](roadmap.md#fase-8-verificabilità). Le scelte di fondo stanno negli
ADR 0054 e 0055; queste si decidono nei contratti delle sotto-fasi:

| Domanda | Blocca | Note |
| --- | --- | --- |
| Ricevuta firmata dal nodo, verificabile fuori dal gateway e dopo | No | Rinviata nell'[ADR-0054](adr/0054-vincoli-della-richiesta-e-ricevuta.md): servono una chiave per nodo e la sua rotazione. La firma degli snapshot ([ADR-0020](adr/0020-firma-snapshot-e-credenziale-dei-nodi.md)) è un modello da cui partire |
| I vincoli della richiesta vanno anche nel contesto di Cedar, così che una policy possa *esigerli* (per esempio: le chiavi di un progetto devono mandare `local`)? | No: dopo la 8.1 | Cambia lo schema Cedar, che è un contratto ([ADR-0026](adr/0026-policy-cedar-sulle-destinazioni.md)) |
| `families` basta, o servono anche i provider dell'organizzazione (due provider della stessa famiglia con contratti diversi)? | No | Gli id dei provider sono configurazione dell'organizzazione, le famiglie un elenco del contratto |
| L'immagine che ospita la sentinella di `lgw confine` | 8.2 | Le immagini rilasciate sono quelle dei servizi; un'immagine in più va legata per digest ([ADR-0045](adr/0045-rilasci-release-please-e-immagini.md)) |
| Come la sentinella diventa il DNS del container dell'applicazione | 8.2 | Da verificare con Docker: sulle reti interne il suo DNS potrebbe non inoltrare a un server indicato con `--dns`; un `resolv.conf` montato nel container lo scavalca |
| `lgw confine` con un compose dell'applicazione, oltre a `--image` | No | Molte applicazioni hanno già un compose con database e servizi; il primo passo è un'immagine sola con `--allow` |
| I tentativi verso indirizzi IP scritti nel codice: la prova li blocca ma non li nomina | No | Per nominarli la sentinella dovrebbe fare da instradatore della rete interna |
