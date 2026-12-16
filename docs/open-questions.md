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
| Valore iniziale delle capacità `supports_n` e `supports_freeform_tools` per LM Studio e xAI | Per ora «no», come ogni cella «?» della matrice ([valori di partenza](spec/inference-api.md#valori-di-partenza-delle-capacità)). Ollama verificato: nessuno dei due ([bifrost.md](spec/bifrost.md#ollama)); Google nemmeno, perché Bifrost restituisce una sola scelta. xAI documenta `n` e Bifrost lo passa ([bifrost.md](spec/bifrost.md#xai-e-google)) | Prova con una chiave xAI |
| Scala unificata di `effort` e corrispondenza con budget di token Anthropic | Da tarare per modello nel catalogo | Fase 6 (catalogo) |

## Inference API

| Domanda | Blocca | Note |
| --- | --- | --- |
| Fallback dopo il primo token già inviato al client: vietato, o ripartenza con errore esplicito? | Fase 6 | Il PoC lo vieta: fallback solo prima del primo byte, poi errore nello stream |
| xAI su Responses: per xAI Chat Completions è un endpoint di compatibilità, e il ragionamento cifrato esiste solo in Responses. Bifrost non ha una rotta passthrough per xAI: serve un adattatore nativo, o basta la rotta unificata `/v1/responses` di Bifrost? | Dopo la 6.5 | Oggi xAI passa da Chat Completions senza ragionamento cifrato ([bifrost.md](spec/bifrost.md#xai-e-google)); con Ollama la rotta Responses di Bifrost perdeva il ragionamento cifrato |
| Id delle chiamate di Gemini con la firma dentro (centinaia di caratteri): un fallback a metà conversazione verso un'altra famiglia li rimanda com'è | No | Da verificare che le altre famiglie accettino id così lunghi; verso Gemini un id senza firma passa, perché Bifrost manda il valore di scavalco di Google |
| Ingresso a token degli embedding verso un modello che non è di OpenAI: oggi passa com'è e Ollama lo rifiuta. LangChain manda token per default (`check_embedding_ctx_length`): conviene ritradurli in testo quando il client ha usato il tokenizer di OpenAI? | No | Il gateway non sa con quale tokenizer il client li ha calcolati; chi usa LangChain può spegnere l'opzione ([modello canonico](spec/canonical-model.md#embedding)) |
| Una quota del provider a zero (Gemini col piano gratuito: `gemini-4-neon` risponde 429 con `limit: 0`) arriva come `rate_limited`, cioè un limite passeggero: va riconosciuta come errore di configurazione, che non si riprova? | No | Visto sul PC il 2026-12-16; il messaggio di Google lo dice, ma il nodo oggi non lo legge |

## Client CLI

| Domanda | Blocca | Note |
| --- | --- | --- |
| Bifrost è fedele anche con una chiave vera di xAI? | Quando ci sarà una chiave | Verificato con un provider finto; Google è verificato anche con la chiave vera ([bifrost.md](spec/bifrost.md#xai-e-google)). La prova usa `probe_bifrost.py --xai-model` |
| Supporto a Antigravity e Gemini CLI: quale dialetto usano verso un gateway? | Fase 6 | |
| Stato lato provider (risposte salvate, file, vector store, container) in inoltro fedele: credenziali o progetto del provider per tenant, oppure archivio del gateway? | Fase 6 | Oggi rifiutato ([clients.md](clients.md#claude-code)) perché l'account del provider è condiviso tra i tenant |

## Admin API

| Domanda | Blocca | Note |
| --- | --- | --- |
| Controllo delle regole di uscita a ogni connessione sul nodo (DNS rebinding): resolver che verifica gli indirizzi e si collega solo a quelli verificati, o indirizzi fissati nello snapshot? | Fase 6 | Nella 6.1 il controllo avviene al salvataggio del provider e alla compilazione dello snapshot |
| Compatibilità dello snapshot tra versioni dello schema: il nodo accetta solo la propria `schema_version`, quindi dopo un aggiornamento rifiuta la copia su disco e resta non pronto finché il piano di controllo non ripubblica. Deve accettare anche la versione minore precedente? E in un'installazione con più nodi si aggiornano prima i nodi o il piano di controllo? | Primo rilascio | Visto alla promozione della 6.5e il 2026-12-16: circa un secondo di 503 sul PC, dove i due ripartono insieme; con il piano di controllo giù l'attesa non avrebbe fine, contro l'invariante 5. Non basta accettare tutto ciò che è additivo: un campo assente vale il suo default, e per `policies` (dalla 0.3) il default è «nessuna policy», cioè uno snapshot vecchio toglierebbe i divieti. Ipotesi: il nodo legge la versione precedente solo dalla propria copia su disco, all'avvio, e solo se tra le due non ci sono campi che restringono; dal piano di controllo accetta solo la propria. Tocca il contratto di distribuzione: serve un ADR ([configurazione](spec/configuration.md#protocollo-di-distribuzione)) |
| Limite di età dello snapshot su un nodo che non riceve aggiornamenti: avvisare, o smettere di servire dopo un tempo? | Fase 6 | Va bilanciato con l'invariante 5 (il piano dati continua se il piano di controllo cade); oggi il nodo avvisa nel log a ogni pull fallito |
| Come arrivano le credenziali dei provider remoti a Bifrost: configurazione del sidecar generata dal piano di controllo e distribuita con lo snapshot, o iniettata dal nodo per richiesta? | Fase 6 | Nella 6.1 le credenziali si salvano cifrate ma Bifrost usa ancora le chiavi inserite nella sua interfaccia; dalla 6.5a la console lo dice (credenziale facoltativa, avviso nella pagina del provider) |
| Collegamento esplicito di due identità della stessa persona (es. Google ed Entra): da chi viene approvato e come si audita? | Dopo la 6.3 | Oggi la stessa email da un altro provider è rifiutata con `identity_conflict` |
| Gruppi Google: l'ID token di Google non porta i gruppi. Servono la Directory API (account di servizio) o basta il claim `hd` del dominio Workspace? | Dopo la 6.3 | Le mappature funzionano già con `hd` e con il claim `groups` degli altri provider |
| Controllo DNS a ogni connessione verso l'emittente OIDC (DNS rebinding), come per i provider | Fase 6 | Oggi l'emittente passa dalle regole di uscita al salvataggio e il client non segue redirect |
| Limiti di frequenza su `/auth/login` e `/auth/callback` | Primo rilascio | Lo `state` è monouso e scade in 10 minuti; manca un limite per IP |
| Elenco e revoca delle sessioni aperte (proprie e, per gli admin, dei membri) | Dopo la 6.3 | Oggi una sessione finisce con il logout, la scadenza, la rimozione del membro o la disattivazione del provider |
| Interruttore di organizzazione per vietare i token personali ai membri | Dopo la 6.3 | |
| Soglie di avviso dei budget (`alert_thresholds`): che evento producono e chi lo riceve (email, webhook, console)? | Dopo la 6.4 | Le soglie si salvano e arrivano nello snapshot; oggi il nodo registra nei log solo il budget esaurito con `alert_only` ([ADR-0024](adr/0024-limiti-e-budget-sui-nodi.md)) |
| Redazione delle risposte in streaming: si applica evento per evento, quindi un dato spezzato fra due eventi SSE può sfuggire | Primo rilascio | Alternative: redigere il testo ricomposto dei delta del dialetto, o ritardare di un evento la scrittura; le richieste sono redatte per intero ([ADR-0025](adr/0025-cattura-e-archivio-dei-payload.md)) |
| Prima richiesta di una chiave su un nodo con lo store dei contatori: il nodo non conosce ancora il totale degli altri nodi e può ammettere più del limite per circa un secondo | Primo rilascio | Alternative: leggere dallo store tutte le finestre dello snapshot, o una lettura sincrona solo alla prima richiesta; i budget sono già letti tutti |
| Richieste contemporanee contate per nodo, non sull'insieme dei nodi | Primo rilascio | Un contatore condiviso con `INCR`/`DECR` resterebbe sbagliato dopo la caduta di un nodo; servirebbero lease con scadenza |

## Dashboard

| Domanda | Blocca | Note |
| --- | --- | --- |
| Come si serve la console in produzione: file statici dal `control-plane` sullo stesso origine, o un server statico separato dietro lo stesso reverse proxy? | Primo rilascio | Lo stesso origine evita CORS e semplifica la Content-Security-Policy; oggi la console gira con `npm run dev` o `npm run preview`, che inoltrano `/admin` |
| Content-Security-Policy della console | Primo rilascio | Requisito di [ADR-0021](adr/0021-accesso-console-con-token-personale.md): niente script in linea (il tema si applica già da un file esterno) |
| Stato di salute dei provider resta «Sconosciuto» anche col traffico: da dove arriva? | Primo rilascio | Proposta in [ADR-0028](adr/0028-salute-dei-provider-dal-ledger.md): dagli esiti dei tentativi nel ledger, sugli ultimi 15 minuti (fase 6.6). La riga si toglie quando il calcolo è in esercizio |
| Retention del ledger configurabile dall'Admin API (oggi fissa: eventi e aggregati orari 13 mesi, giornalieri senza scadenza) | Primo rilascio | Un'impostazione di installazione basterebbe; va deciso se per organizzazione |
| Consumi per utente: gli eventi non portano ancora `tenant.user_id` | Dopo la 6.4 | Servirà quando le chiavi personali o l'inoltro dell'identità dell'utente finale lo renderanno disponibile |
| La panoramica mostra una revoca come «Modifica chiave API»: l'elenco delle versioni di configurazione deve portare l'azione dell'audit (`key.revoked`)? | No | Oggi `ConfigVersion` conosce solo creazione, modifica ed eliminazione; cambiarlo tocca il contratto dell'Admin API |
| La creazione di una chiave dalla console non chiede il progetto: va sempre nel progetto predefinito | Più progetti per org | Con più progetti serve un selettore nel dialogo o la creazione dalla pagina del progetto |
| `openai_compatible` conta come «locale» per le policy Cedar (`resource.local`), ma può puntare a un servizio esterno | Primo rilascio | Serve un attributo del provider (ospitato in casa o no) impostato dall'admin, poi nello schema Cedar. Vale anche per Ollama: i suoi modelli `:cloud` girano su ollama.com e contano come locali; la prova di connessione li segnala con `remote_host`, ma la policy non lo sa |
| La prova di connessione parte dal piano di controllo: con Bifrost solo come sidecar dei nodi, o con server raggiungibili solo dalla rete dei nodi, risponde `unreachable` e il nome del modello si scrive a mano | Primo rilascio | Alternativa: un nodo che esegue la prova per conto del piano di controllo, ma oggi i nodi non ricevono richieste dal piano di controllo (distribuzione in pull, [ADR-0014](adr/0014-distribuzione-snapshot-pull.md)) |
| Credenziale ed `extra_headers` dei provider ospitati in casa non arrivano ai nodi: lo snapshot non li porta, quindi un vLLM con `--api-key` o un proxy che vuole un header non si possono usare | Primo rilascio | La prova di connessione si comporta come il nodo e non li manda; la console lo dice nel modulo del provider |
| Policy Cedar sulle operazioni di amministrazione (ADR-0015 le prevede) | Dopo la 6.4 | Oggi lo schema ha solo `infer`; servono azioni e attributi dell'Admin API |
