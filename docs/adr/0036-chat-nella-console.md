# ADR-0036: Chat nella console

- **Stato:** Accettato
- **Data:** 2026-12-18
- **Decisori:** Michele Polo (richiesta e accettazione del 2026-12-18: token breve verso il
  nodo, conversazioni nel browser, prima della 7.3)

## Contesto

Michele vuole nella fase 7 una chat nella console per usare i modelli configurati nel
gateway: la chat classica, con la scelta del modello, il ragionamento (thinking) e il
caricamento di allegati, con le risposte rese da mdlib-pure.

[vision.md](../vision.md) mette fuori dal prodotto le «funzioni applicative sopra i modelli
(chat UI per utenti finali, RAG, agenti)». La chat della console non è un prodotto per
utenti finali: è il modo più diretto per usare e provare i modelli logici che il gateway
offre, con le stesse regole di qualunque client (budget, limiti, policy, logging dei
payload, consumi). Questo ADR sposta il confine, non lo toglie: RAG, agenti e assistenti
per utenti finali restano fuori.

I vincoli:
- **La console è un client puro dell'Admin API** ([dashboard.md](../dashboard.md)). I nodi
  però accettano solo chiavi API, e la sessione della console non vale sui nodi.
- **Console e nodi stanno su origini diverse**
  ([ADR-0033](0033-endpoint-e-documentazione-nella-console.md)): sul PC la console è su
  `localhost:9173` e il nodo su `127.0.0.1:9088`. Il nodo oggi non risponde al CORS.
- **Il piano di controllo è fuori dal percorso dei dati**
  ([ADR-0014](0014-distribuzione-snapshot-pull.md)): i nodi scaricano, non ricevono.
- **Una chiave in più nello snapshot è una versione in più della configurazione.** Una
  chiave per ogni apertura della chat riempirebbe di versioni lo storico, l'audit e i
  rollback.
- **I payload di default non si conservano** (invariante 7). Una conversazione è payload.
- **Quello che scrive un modello è contenuto non fidato.** Un allegato può contenere
  istruzioni che spingono il modello a scrivere link o immagini costruiti per far uscire
  dati.
- **Il nodo rifiuta i corpi oltre 2 MB** (`413`, il limite predefinito di Axum). Una chat
  rimanda tutta la storia a ogni turno, allegati compresi. Lo stesso limite tocca già i
  client CLI che mandano immagini.

## Decisione

**La chat è una pagina della console che parla direttamente con il nodo, all'indirizzo
`gateway_url`, con l'API Messages in streaming. Si autentica con un token breve firmato dal
piano di controllo, che i nodi verificano da soli. Le conversazioni restano nel browser.**

### Autenticazione: un token breve firmato

- **Il token.** La console lo chiede all'Admin API per l'organizzazione e il progetto
  correnti. È un JWT (RFC 7519) firmato EdDSA. Dice:
  - organizzazione, progetto e utente;
  - che è un token della chat;
  - la scadenza: **15 minuti**.
- **Rinnovo.** La console tiene il token solo in memoria e lo rinnova prima della scadenza,
  finché la sessione della console vale. Ricaricare la pagina ne chiede uno nuovo.
  All'uscita il token muore con la scheda. Togliere un utente dall'organizzazione ferma la
  sua chat al più tardi alla scadenza del token.
- **Verifica sul nodo.** Il piano di controllo firma i token con una chiave sua. La chiave
  pubblica viaggia nello snapshot, che è già firmato
  ([ADR-0020](0020-firma-snapshot-e-credenziale-dei-nodi.md)). Il nodo verifica firma,
  scadenza e organizzazione senza chiamare nessuno. Chiedere un token non crea versioni
  della configurazione e non ha tempi di propagazione.
- **Stesse regole delle chiavi.** Per il nodo una richiesta con il token è una richiesta del
  progetto:
  - budget, rate limit, policy Cedar e politica dei payload sono quelli del progetto;
  - gli eventi di consumo portano `tenant.user_id`, che oggi resta vuoto, e un
    identificativo stabile della chat dell'utente al posto della chiave.
- **Chi la usa.** La usano tutti i ruoli tranne l'auditor, che è in sola lettura.
  L'organizzazione può spegnerla con un'impostazione, accesa di default.

### Il nodo: CORS e dimensione delle richieste

- **CORS solo per la console.** Il nodo risponde al CORS solo per l'origine della console
  (`GATEWAY_PUBLIC_URL`, portata dallo snapshot), solo su `/v1/models` e `/v1/messages`, e
  senza credenziali del browser: il token viaggia in un header, mai in un cookie. Le altre
  origini non ricevono intestazioni CORS.
- **Limite delle richieste esplicito.** Il limite del corpo delle richieste d'inferenza
  diventa esplicito, documentato e più alto: 32 MB, come l'API Messages di Anthropic. Vale
  per tutti i client.

### Modelli e capacità

- **Elenco dal nodo.** Il selettore mostra i modelli logici che il token può usare: li dà
  `GET /v1/models` del nodo, con gli stessi filtri di una chiave.
- **Capacità nell'elenco.** `/v1/models` aggiunge a ogni modello le capacità del modello
  logico (immagini, documenti, ragionamento) e i suoi limiti di contesto e di uscita.
  L'aggiunta è additiva e serve anche agli altri client. La console abilita allegati e
  ragionamento solo dove il modello li accetta.

### La chat

- **Dialetto: Messages.** L'API Messages (`/v1/messages`) esprime tutto ciò che serve a una
  chat: ragionamento con firma, immagini e PDF come blocchi. Il gateway la traduce già
  verso le altre famiglie (fase 6.5b), quindi la console usa un solo dialetto per ogni
  modello.
- **Ragionamento.**
  - Un interruttore e un livello di sforzo, solo per i modelli con `reasoning`.
  - Il ragionamento compare in un blocco richiudibile sopra la risposta, mentre arriva.
    Quando il provider ne restituisce solo un riassunto, o niente, la console lo dice.
  - Il ragionamento firmato torna intatto allo stesso modello nei turni successivi. Se la
    conversazione cambia modello, la console non lo rimanda.
- **Allegati.**
  - Immagini (PNG, JPEG, GIF, WebP) per i modelli con `vision`.
  - PDF per i modelli con `documents`.
  - File di testo (testo, Markdown, CSV, JSON, codice) per tutti i modelli: la console li
    legge e li manda come testo.
  - Gli allegati si aggiungono con un pulsante, si trascinano o si incollano. Viaggiano
    dentro la richiesta e non vengono caricati altrove.
  - Un tipo che il modello non accetta, o un file oltre il limite, viene rifiutato prima
    dell'invio, con il motivo.
- **Conversazioni nel browser.**
  - Stanno in IndexedDB, separate per utente e organizzazione, con l'elenco a lato:
    nuova, rinomina, elimina, elimina tutte.
  - Il server non conserva niente di più di quello che conserva per qualunque client:
    vale la politica dei payload dell'organizzazione, di default solo metadati.
- **Rendering con mdlib-pure**, già nella console per le guide
  ([ADR-0033](0033-endpoint-e-documentazione-nella-console.md)).
  - L'HTML grezzo è spento e gli URL `javascript:` sono bloccati. L'uscita sono elementi
    React, senza `dangerouslySetInnerHTML`.
  - Durante lo streaming il testo si ridisegna al più una volta per fotogramma.
  - Le immagini scritte dal modello non si caricano: compaiono come link. Un'immagine
    remota caricata da sola potrebbe portare fuori dati nel suo indirizzo.
  - I link si aprono in una nuova scheda, senza `Referer`.
  - I blocchi di codice hanno il tasto copia.
- **Fuori, per ora:**
  - strumenti e MCP, ricerca web, generazione di immagini;
  - istruzioni di sistema salvate;
  - condivisione delle conversazioni e sincronizzazione tra dispositivi.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Il piano di controllo inoltra la chat al gateway (stessa origine, niente CORS e niente token nel browser) | Il piano di controllo entra nel percorso dei dati, con stream lunghi nel processo dell'Admin API. Deve raggiungere nodi o bilanciatore, mentre oggi sono i nodi a cercare lui. La chat seguirebbe una strada diversa da quella dei client |
| Una chiave API temporanea per ogni apertura della chat | Ogni chiave è una versione della configurazione: lo storico, l'audit e i rollback si riempirebbero di chiavi effimere. In più una chiave nuova vale solo dopo la propagazione |
| L'utente incolla una delle sue chiavi | Le chiavi si vedono una volta sola, e incollarle in una pagina web le espone. I consumi non direbbero chi ha scritto |
| Chat Completions o Responses come dialetto | Chat Completions non restituisce il ragionamento firmato e non ha i PDF. Responses è il dialetto di OpenAI, e verso le altre famiglie il gateway lo traduce come Messages, senza vantaggi per la chat |
| Conversazioni sul server | Un nuovo archivio di payload, contro il default solo metadati. Servirebbe un ADR su conservazione, cifratura e accessi; si può aggiungere dopo, se serve la sincronizzazione |
| Conversazioni solo in memoria | Si perdono a ogni ricaricamento: non è la chat classica |
| Una libreria di chat già fatta (componenti React per chat) | Porta le sue dipendenze e un suo rendering del Markdown, mentre la console ha già mdlib-pure, e va adattata alla palette e alla CSP |
| Open WebUI o un'altra app accanto al gateway | Resta un client esterno, con login e chiavi suoi; Michele vuole la chat nella console |

## Conseguenze

- Chi ha accesso alla console usa i modelli del gateway senza configurare un client. I
  consumi dicono chi ha usato la chat.
- **Un nuovo tipo di credenziale sul nodo.**
  - Le regole di verifica (algoritmo, scadenza, organizzazione, tipo) vanno nel contratto
    e nei test.
  - La chiave di firma dei token nasce con il piano di controllo e si cifra con la chiave
    master, come quella degli snapshot.
- **Un token nel browser.** Un XSS nella console lo potrebbe rubare.
  - Lo limitano la scadenza di 15 minuti, le regole del progetto, mdlib-pure e la
    Content-Security-Policy della 7.3.
  - La CSP dovrà ammettere `gateway_url` in `connect-src`.
  - Se la console è in `https` e `gateway_url` in `http`, il browser blocca la chat: la
    pagina lo dice.
- **Conversazioni nel browser.** Restano sul dispositivo anche dopo l'uscita, finché
  l'utente non le cancella. Su un computer condiviso le vede chi usa lo stesso profilo del
  browser. La pagina lo dice e offre «elimina tutte».
- Il limite di 32 MB sul nodo vale per tutti i client e va scritto nel contratto
  d'inferenza.
- Si fa prima della 7.3, così la revisione di sicurezza della 7.3 copre anche la chat.
- **Documenti da aggiornare:**
  - [vision.md](../vision.md) (perimetro) e la [roadmap](../roadmap.md);
  - [dashboard.md](../dashboard.md), [admin-api.md](../spec/admin-api.md) e
    [inference-api.md](../spec/inference-api.md);
  - [security.md](../security.md) e [open-questions.md](../open-questions.md), per
    `tenant.user_id`;
  - i contratti: `admin.yaml` (token della chat), `inference.yaml` (capacità in
    `/v1/models`, limite delle richieste), lo schema dello snapshot (chiave pubblica dei
    token, origine della console) e quello degli eventi.
