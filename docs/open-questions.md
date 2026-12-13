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
| Valore iniziale delle capacità `supports_n` e `supports_freeform_tools` per LM Studio, xAI, Google | Da verificare sulla documentazione di ciascuno (Ollama verificato: nessuno dei due, [bifrost.md](spec/bifrost.md#ollama)) | Fase 6 (catalogo) |
| Scala unificata di `effort` e corrispondenza con budget di token Anthropic | Da tarare per modello nel catalogo | Fase 6 (catalogo) |

## Inference API

| Domanda | Blocca | Note |
| --- | --- | --- |
| Fallback dopo il primo token già inviato al client: vietato, o ripartenza con errore esplicito? | Fase 6 | Il PoC lo vieta: fallback solo prima del primo byte, poi errore nello stream |
| Esporre al client il deployment effettivo? Sempre, mai, per policy? | Fase 2 | |
| Alias con lo stesso nome dei modelli del provider: ammessi? | Fase 6 | Proposta: sì. Claude Code e Codex scelgono i parametri della richiesta dal nome del modello; con un nome sconosciuto Claude Code manda parametri che i modelli più vecchi rifiutano (verificato in fase 5b) |

## Client CLI

| Domanda | Blocca | Note |
| --- | --- | --- |
| Bifrost preserva corpo e header `anthropic-*` per l'inoltro fedele di Claude Code, o serve un adattatore Anthropic nativo? | Risolta | Sì, solo sulla rotta passthrough ([spec/bifrost.md](spec/bifrost.md), [ADR-0018](adr/0018-bifrost-rotte-passthrough.md)) |
| Bifrost supporta Responses in ingresso e in uscita, con ragionamento cifrato e strumenti a testo libero? | Risolta | Sì sulla rotta passthrough; la rotta di integrazione scarta in silenzio il ragionamento rifiutato ([spec/bifrost.md](spec/bifrost.md)) |
| Bifrost è fedele anche per Google e xAI? | Fase 5 | Da verificare famiglia per famiglia; i modelli locali usano l'adattatore `openai-compatible` ([ADR-0018](adr/0018-bifrost-rotte-passthrough.md)) |
| Quale CLI Chat Completions usare come riferimento (Aider, OpenCode, Continue)? | Risolta | Aider (scelta di Michele, 2026-12-13), verificata ([clients.md](clients.md#criteri-di-accettazione)) |
| Supporto a Antigravity e Gemini CLI: quale dialetto usano verso un gateway? | Fase 6 | |
| Codex verso modelli non OpenAI: lo permettiamo, con quale avviso di qualità? | Fase 5b | |
| Stato lato provider (risposte salvate, file, vector store, container) in inoltro fedele: credenziali o progetto del provider per tenant, oppure archivio del gateway? | Fase 6 | Oggi rifiutato ([clients.md](clients.md#claude-code)) perché l'account del provider è condiviso tra i tenant |

## Admin API

| Domanda | Blocca | Note |
| --- | --- | --- |
| Controllo delle regole di uscita a ogni connessione sul nodo (DNS rebinding): resolver che verifica gli indirizzi e si collega solo a quelli verificati, o indirizzi fissati nello snapshot? | Fase 6 | Nella 6.1 il controllo avviene al salvataggio del provider e alla compilazione dello snapshot |
| Limite di età dello snapshot su un nodo che non riceve aggiornamenti: avvisare, o smettere di servire dopo un tempo? | Fase 6 | Va bilanciato con l'invariante 5 (il piano dati continua se il piano di controllo cade); oggi il nodo avvisa nel log a ogni pull fallito |
| Come arrivano le credenziali dei provider remoti a Bifrost: configurazione del sidecar generata dal piano di controllo e distribuita con lo snapshot, o iniettata dal nodo per richiesta? | Fase 6 | Nella 6.1 le credenziali si salvano cifrate ma Bifrost usa ancora le chiavi inserite nella sua interfaccia |
| Collegamento esplicito di due identità della stessa persona (es. Google ed Entra): da chi viene approvato e come si audita? | Dopo la 6.3 | Oggi la stessa email da un altro provider è rifiutata con `identity_conflict` |
| Gruppi Google: l'ID token di Google non porta i gruppi. Servono la Directory API (account di servizio) o basta il claim `hd` del dominio Workspace? | Dopo la 6.3 | Le mappature funzionano già con `hd` e con il claim `groups` degli altri provider |
| Controllo DNS a ogni connessione verso l'emittente OIDC (DNS rebinding), come per i provider | Fase 6 | Oggi l'emittente passa dalle regole di uscita al salvataggio e il client non segue redirect |
| Limiti di frequenza su `/auth/login` e `/auth/callback` | Primo rilascio | Lo `state` è monouso e scade in 10 minuti; manca un limite per IP |
| Elenco e revoca delle sessioni aperte (proprie e, per gli admin, dei membri) | Dopo la 6.3 | Oggi una sessione finisce con il logout, la scadenza, la rimozione del membro o la disattivazione del provider |
| Interruttore di organizzazione per vietare i token personali ai membri | Dopo la 6.3 | |
| Permesso di lettore di payload dalla console | Fase 6.4 | Il campo esiste nell'Admin API; la console lo mostrerà con la politica di logging |
| Soglie di avviso dei budget (`alert_thresholds`): che evento producono e chi lo riceve (email, webhook, console)? | Dopo la 6.4 | Le soglie si salvano e arrivano nello snapshot; oggi il nodo registra nei log solo il budget esaurito con `alert_only` ([ADR-0024](adr/0024-limiti-e-budget-sui-nodi.md)) |
| Redazione delle risposte in streaming: si applica evento per evento, quindi un dato spezzato fra due eventi SSE può sfuggire | Primo rilascio | Alternative: redigere il testo ricomposto dei delta del dialetto, o ritardare di un evento la scrittura; le richieste sono redatte per intero ([ADR-0025](adr/0025-cattura-e-archivio-dei-payload.md)) |
| Prima richiesta di una chiave su un nodo con lo store dei contatori: il nodo non conosce ancora il totale degli altri nodi e può ammettere più del limite per circa un secondo | Primo rilascio | Alternative: leggere dallo store tutte le finestre dello snapshot, o una lettura sincrona solo alla prima richiesta; i budget sono già letti tutti |
| Richieste contemporanee contate per nodo, non sull'insieme dei nodi | Primo rilascio | Un contatore condiviso con `INCR`/`DECR` resterebbe sbagliato dopo la caduta di un nodo; servirebbero lease con scadenza |
| Esiste un ruolo "super admin" sopra le organizzazioni? | Risolta | Sì, admin di installazione ([ADR-0009](adr/0009-admin-di-installazione.md)) |
| I provider sono per organizzazione o condivisibili tra organizzazioni? | Risolta | Solo per organizzazione nel primo rilascio (scelta di Michele, 2026-12-12); la condivisione si potrà aggiungere a livello di installazione senza rompere l'API |
| Un membro di progetto può creare chiavi? | Risolta | Sì, entro i limiti del progetto, con l'interruttore di organizzazione `members_can_create_keys` (default attivo) che può riservarle agli admin di progetto (scelta di Michele, 2026-12-12) |

## Infrastruttura

| Domanda | Blocca | Candidati |
| --- | --- | --- |
| Database relazionale | Risolta | PostgreSQL 16+ ([ADR-0010](adr/0010-postgresql-database-configurazione.md)) |
| Store dei contatori di quota | Risolta | Protocollo Redis, Valkey di riferimento, opzionale ([ADR-0011](adr/0011-store-contatori-protocollo-redis.md)) |
| Event bus | Risolta | Nessun broker: buffer su disco, CloudEvents HTTP, outbox ([ADR-0013](adr/0013-eventi-senza-broker.md)) |
| Database del ledger | Risolta | PostgreSQL dietro interfaccia ([ADR-0012](adr/0012-ledger-consumi-postgresql.md)) |
| Motore di policy | Risolta | Cedar ([ADR-0015](adr/0015-cedar-motore-di-policy.md)) |
| Caricamento dei plugin SPI | Risolta | Compilati nel binario; WebAssembly come strada futura ([ADR-0016](adr/0016-plugin-compilati-nel-binario.md)) |
| Distribuzione degli snapshot: push o pull? | Risolta | Pull con attesa lunga, snapshot firmato ([ADR-0014](adr/0014-distribuzione-snapshot-pull.md)) |
| Raggruppamento dei componenti in processi | Fase 4 | Proposta in [architecture/components.md](architecture/components.md) |

## Dashboard

| Domanda | Blocca | Note |
| --- | --- | --- |
| Libreria di componenti e design system | Risolta | shadcn/ui con palette semantica ([ADR-0017](adr/0017-console-shadcn-palette-semantica.md)) |
| Lingue dell'interfaccia | Risolta | Italiano (riferimento) e inglese |
| Come si serve la console in produzione: file statici dal `control-plane` sullo stesso origine, o un server statico separato dietro lo stesso reverse proxy? | Primo rilascio | Lo stesso origine evita CORS e semplifica la Content-Security-Policy; oggi la console gira con `npm run dev` o `npm run preview`, che inoltrano `/admin` |
| Content-Security-Policy della console | Primo rilascio | Requisito di [ADR-0021](adr/0021-accesso-console-con-token-personale.md): niente script in linea (il tema si applica già da un file esterno) |
| Stato di salute dei provider resta «Sconosciuto» anche col traffico: da dove arriva? | Primo rilascio | Servono i dati dei nodi (esiti per deployment nel ledger o un rapporto dei nodi). L'«ultimo uso» delle chiavi invece arriva dal ledger dalla 6.4a |
| Retention del ledger configurabile dall'Admin API (oggi fissa: eventi e aggregati orari 13 mesi, giornalieri senza scadenza) | Primo rilascio | Un'impostazione di installazione basterebbe; va deciso se per organizzazione |
| Consumi per utente: gli eventi non portano ancora `tenant.user_id` | Dopo la 6.4 | Servirà quando le chiavi personali o l'inoltro dell'identità dell'utente finale lo renderanno disponibile |
| La panoramica mostra una revoca come «Modifica chiave API»: l'elenco delle versioni di configurazione deve portare l'azione dell'audit (`key.revoked`)? | No | Oggi `ConfigVersion` conosce solo creazione, modifica ed eliminazione; cambiarlo tocca il contratto dell'Admin API |
| La creazione di una chiave dalla console non chiede il progetto: va sempre nel progetto predefinito | Più progetti per org | Con più progetti serve un selettore nel dialogo o la creazione dalla pagina del progetto |
| Capacità «Predefinito» dei deployment: il contratto parla di valori di famiglia uniti alle sostituzioni, ma il `control-plane` oggi mette `false` a tutto tranne `chat` (un deployment OpenAI senza «Strumenti: Sì» rifiuta le richieste con strumenti) | Primo rilascio | Serve una tabella di default per famiglia nella specifica, poi nel compilatore dello snapshot |
| Strumenti con modelli di ragionamento OpenAI (es. `gpt-6.3-astra`) da Chat Completions: OpenAI li rifiuta su quella rotta e chiede Responses | No | Possibile traduzione Chat Completions → Responses verso il provider nell'adattatore Bifrost; oggi l'errore di OpenAI arriva al client |
| `openai_compatible` conta come «locale» per le policy Cedar (`resource.local`), ma può puntare a un servizio esterno | Primo rilascio | Serve un attributo del provider (ospitato in casa o no) impostato dall'admin, poi nello schema Cedar |
| Policy Cedar sulle operazioni di amministrazione (ADR-0015 le prevede) | Dopo la 6.4 | Oggi lo schema ha solo `infer`; servono azioni e attributi dell'Admin API |
