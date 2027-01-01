# Roadmap

Il lavoro procede dai contratti verso il codice. Ogni fase ha un criterio di uscita
verificabile; non si inizia la successiva finché quella corrente non lo soddisfa, salvo
lavoro esplorativo dichiarato.

| Fase | Contenuto | Criterio di uscita | Stato |
| --- | --- | --- | --- |
| 0. Fondamenta | Documentazione di progetto, ADR delle cinque decisioni, regole per gli agenti | Questo repository | Fatto |
| 1. Modello canonico | Specifica, JSON Schema e mappature verso Chat Completions, Anthropic Messages, Responses | Specifica rivista; JSON Schema e casi di round-trip scritti e validati | Fatto (mappatura Bifrost spostata alla fase 4) |
| 2. Specifiche OpenAPI | `inference.yaml` (tre dialetti più `count_tokens`) e `admin.yaml` | File validi; client TypeScript generabile | Fatto |
| 3. Decisioni infrastrutturali | ADR su database, store dei contatori, bus, motore di policy, caricamento plugin | ADR accettati | Fatto (ADR 0010-0016) |
| 4. Scheletro del repository | Workspace Cargo con un crate per componente, app React, docker compose con Bifrost sidecar, CI; verifica di Bifrost e sua mappatura | Build e test verdi in CI | Fatto (verifica di Bifrost in [spec/bifrost.md](spec/bifrost.md)) |
| 5. Proof of concept verticale | Una chiave, Chat Completions in streaming via Bifrost verso Ollama e Anthropic, evento di consumo, traccia OpenTelemetry | Demo ripetibile con docker compose; misure di overhead | Fatto (Anthropic via passthrough di Bifrost e Ollama con l'adattatore nativo, come da [ADR-0018](adr/0018-bifrost-rotte-passthrough.md); [prova](development.md#prova-del-poc)) |
| 5b. CLI di coding | Claude Code via Messages con inoltro fedele, Codex CLI via Responses, una CLI Chat Completions | Sessioni reali registrate funzionanti ([clients.md](clients.md#criteri-di-accettazione)) | Fatto (Codex e Aider verificati in sessioni reali; la prova reale di Claude Code, rinviata per mancanza di credito API, è riuscita nella 6.5 il 2026-12-15) |
| 6. MVP | Tutte le funzioni del perimetro del primo rilascio ([vision.md](vision.md#perimetro)), in sei sotto-fasi | Un criterio per sotto-fase (sotto) | Fatto il 2026-12-16 (6.3 provata con Google, 6.4 sul PC il 2026-12-14, 6.5 e 6.6 il 2026-12-16; xAI solo con un provider finto, la prova vera passa alla 7.6) |
| 7. Primo rilascio | Aggiornamenti senza fermare il traffico, credenziali dall'Admin API, chat nella console, sicurezza, più nodi, pacchetto e guida d'installazione per agenti ([ADR-0030](adr/0030-installazione-eseguibile-da-un-agente.md)), misure finali, configurazione iniziale in locale con Ollama e le CLI di coding ([ADR-0052](adr/0052-configurazione-iniziale-in-locale.md)) | Un criterio per sotto-fase (sotto); il primo rilascio pubblico chiude la fase | Fatto il 2026-12-21 con la 0.5.0, il primo rilascio pubblico. Due prove di Michele, Codex nella prova con un agente (7.5) e xAI con la chiave vera (7.6), sono [rinviate](#prove-rinviate) dal 2026-12-30. Le tracce verso Bifrost sono fatte dal 2026-12-26 |
| 8. Verificabilità | Vincoli dichiarati dall'applicazione e ricevuta di ogni richiesta ([ADR-0054](adr/0054-vincoli-della-richiesta-e-ricevuta.md)), prova di confinamento con `lgw confine` ([ADR-0055](adr/0055-prova-di-confinamento.md)), prove di capacità, operazioni da agente, inoltro dei campi sconosciuti | Un criterio per sotto-fase (sotto); un'applicazione reale usa vincoli e ricevute e passa la prova di confinamento nella sua CI | Fatto il 2026-12-30, scelta di Michele, che usa il gateway ogni giorno sul suo PC. Le cinque sotto-fasi sono uscite dalla 0.6.0 alla 0.10.0. La dimostrazione che parte dal README e il resto della prova sull'applicazione reale sono [rinviati](#prove-rinviate) |
| 9. Fiducia e strumenti | Ricevute firmate, guardrail, gateway MCP | Un criterio per sotto-fase ([sotto](#fase-9-fiducia-e-strumenti)) | Fatto il 2026-12-31 |
| 10. Azienda | Versioni e rollback della configurazione, proxy aziendali in uscita, SCIM | Un criterio per sotto-fase ([sotto](#fase-10-azienda)) | Fatto il 2027-01-01; la 10.3 è provata con le richieste documentate di Entra e Okta, non ancora con una directory vera ([prove rinviate](#prove-rinviate)) |
| 11. Qualità ed efficienza | Cache semantica, routing per qualità misurata | Un criterio per sotto-fase ([sotto](#fase-11-qualità-ed-efficienza)) | Da fare |

## Prossimo passo consigliato

**La [fase 11](#fase-11-qualità-ed-efficienza), qualità ed efficienza**, che comincia scrivendone
il dettaglio. La [fase 10](#fase-10-azienda) è chiusa dal 2027-01-01:
[versioni e rollback](#fase-101-versioni-e-rollback-della-configurazione-fatta),
[proxy aziendali in uscita](#fase-102-proxy-aziendali-in-uscita-fatta) e
[provisioning con SCIM](#fase-103-provisioning-con-scim-fatta). La [fase 9](#fase-9-fiducia-e-strumenti) è chiusa dal
2026-12-31: [ricevute firmate](#fase-91-ricevute-firmate-fatta), [guardrail](#fase-92-guardrail-fatta)
e [gateway MCP](#fase-93-gateway-mcp-fatta).

Scelte di Michele del 2026-12-30:

- la [fase 8](#fase-8-verificabilità-fatta) è chiusa, con le prove che mancano
  [rinviate](#prove-rinviate);
- le funzioni che seguono stanno in tre fasi a tema, la [9](#fase-9-fiducia-e-strumenti), la
  [10](#fase-10-azienda) e la [11](#fase-11-qualità-ed-efficienza), e la 9 comincia dalle
  ricevute firmate;
- tutto il resto aspetta [senza una fase](#dopo-le-fasi-pianificate).

Restiamo su versioni 0.x: API e formati possono ancora cambiare da una versione minore
all'altra, e il changelog lo dice.

## Fase 6: MVP (fatta)

Chiusa il 2026-12-16 con la 6.6: tutte le sotto-fasi hanno soddisfatto il loro criterio di
uscita e il perimetro del primo rilascio ([vision.md](vision.md#perimetro)) è coperto. Le
domande aperte che bloccavano la fase 6 sono passate a una sotto-fase della 7 o a [dopo il
primo rilascio](#dopo-il-primo-rilascio). Le sotto-fasi, ognuna con il suo criterio di
uscita:

1. **Piano di controllo minimo:** Admin API su PostgreSQL per organizzazioni, progetti,
   chiavi, provider, deployment e modelli logici; generazione dello snapshot e
   distribuzione in pull ai nodi ([ADR-0014](adr/0014-distribuzione-snapshot-pull.md)).
2. **Console** sulle stesse entità, con la procedura guidata al primo avvio.
3. **Identità e permessi:** login OIDC, RBAC, ruolo auditor.
4. **Quote, budget e policy** a cascata ([ADR-0011](adr/0011-store-contatori-protocollo-redis.md),
   [ADR-0015](adr/0015-cedar-motore-di-policy.md)), ledger dei consumi.
5. **Traduzione tra dialetti** (Messages e Responses verso provider di altre famiglie),
   provider xAI e Google, `/v1/embeddings`, più un catalogo che dica il vero (capacità per
   famiglia, scoperta dei modelli locali).
6. **Stato di salute dei provider** dal ledger, con le metriche OpenTelemetry del nodo per
   il monitoraggio esterno ([ADR-0028](adr/0028-salute-dei-provider-dal-ledger.md),
   [ADR-0029](adr/0029-metriche-del-nodo-convenzioni-genai.md)).

Rinviata dalla fase 5b e fatta nella 6.5: la sessione reale di Claude Code con strumenti,
riuscita il 2026-12-15 su Claude Haiku 5.5 in inoltro fedele attraverso il nodo quotidiano.

### Fase 6.1: piano di controllo minimo (fatta)

**Dentro:**

- PostgreSQL con migrazioni applicate all'avvio del `control-plane`
  ([ADR-0010](adr/0010-postgresql-database-configurazione.md)).
- Setup iniziale con token monouso; primo token di accesso all'admin di installazione
  ([ADR-0019](adr/0019-token-di-accesso-admin-api.md)).
- Admin API per token di accesso, organizzazioni, progetti, chiavi (con rotazione e
  revoca), provider, deployment, modelli logici, impostazioni di installazione (regole di
  uscita), nodi e chiave di firma; versioni della configurazione e audit registrati a ogni
  scrittura, con `ETag`/`If-Match`, `Idempotency-Key` e Problem Details.
- Credenziali dei provider cifrate con la chiave master.
- Compilazione dello snapshot dopo ogni scrittura e distribuzione firmata in pull ai nodi
  ([ADR-0020](adr/0020-firma-snapshot-e-credenziale-dei-nodi.md)); propagazione per nodo.

**Fuori, nelle sotto-fasi successive:** login OIDC, membri, inviti e identity provider
(6.3), limiti, politica di logging, policy e listini (6.4), diff, rollback ed export/import,
test di connessione dei provider. Le chiavi dei provider remoti restano configurate in
Bifrost finché il piano di controllo non genera anche la sua configurazione.

**Criterio di uscita:** partendo da un database vuoto, si completa il setup e si creano con
l'Admin API organizzazione, progetto, chiave, provider, deployment e modello logico; un nodo
`gateway` senza snapshot scritto a mano riceve lo snapshot firmato entro circa un secondo da
ogni modifica e serve traffico con la chiave creata; una chiave revocata smette di
funzionare entro pochi secondi; con il piano di controllo fermo il nodo continua a servire,
anche dopo un riavvio; la propagazione mostra la versione applicata dal nodo.

**Esito (2026-12-13):** criterio verificato da un database vuoto con
`deploy/dev/bootstrap_control_plane.py` e un nodo vero ([misure](development.md#piano-di-controllo-in-locale)):
nodo pronto in 0,4 secondi, revoca applicata in 44 ms, servizio continuo a piano di
controllo spento e dopo il riavvio del nodo. Tre scenari dell'Admin API girano in CI su
PostgreSQL. Restano aperti, in [open-questions.md](open-questions.md): il controllo di
uscita a ogni connessione sul nodo (oggi si controlla al salvataggio e alla compilazione)
e un limite di età degli snapshot.

### Fase 6.2: console (fatta)

**Dentro:**

- Procedura guidata al primo avvio: token monouso dai log, primo amministratore e
  organizzazione, primo token di accesso mostrato una volta sola.
- Accesso con il token di accesso personale fino all'OIDC
  ([ADR-0021](adr/0021-accesso-console-con-token-personale.md)).
- Le entità della 6.1, tutte dalla console e solo con l'Admin API: organizzazioni e
  progetti, provider (credenziale in sola scrittura, timeout, header), deployment con
  capacità, modelli logici con rotta a priorità e fallback, chiavi (creazione con segreto
  mostrato una volta, rotazione con sovrapposizione, revoca), impostazioni di installazione
  (destinazioni interne consentite, nodi, chiave pubblica degli snapshot), token personali,
  audit con filtri.
- Comportamenti trasversali di [dashboard.md](dashboard.md#comportamenti-trasversali):
  organizzazione e progetto `default` nascosti finché sono gli unici, segreti mostrati una
  volta, nuova versione e propagazione ai nodi dopo ogni salvataggio, `If-Match` e
  `Idempotency-Key` su ogni scrittura.

**Fuori:** login OIDC, membri, inviti e ruoli di progetto (6.3); limiti, logging, policy,
consumi (6.4); diff, rollback, export/import e test di connessione dei provider, che
l'Admin API non implementa ancora; il servizio della console in produzione
([open-questions.md](open-questions.md#dashboard)).

**Criterio di uscita:** partendo da un database vuoto, dalla sola console si completa il
setup e si arriva a una chiave funzionante (provider, deployment, modello logico, chiave),
la si ruota e la si revoca, e ogni passo compare nell'audit; lint, typecheck, test e build
della console verdi in CI.

**Esito (2026-12-13):** criterio verificato nel browser contro un `control-plane` vero su
PostgreSQL vuoto, in italiano e in inglese, tema chiaro e scuro. La prova ha trovato due
difetti dell'Admin API, corretti nello stesso passo: l'audit era in ordine dal più vecchio
(il contratto dice dal più recente) e `limit` veniva rifiutato nei filtri di chiavi e audit.
Ripetuta lo stesso giorno sul PC di Michele con un nodo `gateway` vero e Ollama
(`gemma4-coding:12b`), tutto dalla console: il nodo prende lo snapshot firmato in circa
40 ms dall'avvio, Chat Completions risponde 200 (0,47 s a modello caldo, streaming con
primo token dopo 0,27 s e usage finale), la panoramica mostra i nodi allineati alla
versione corrente e la chiave revocata dalla console viene rifiutata dal nodo circa 0,1 s
dopo il clic. Corretti subito due dettagli emersi: il segnaposto del modello nel form del
deployment segue la famiglia del provider e l'ambito dell'audit si applica appena scelto.
Gli altri sono in [domande aperte](open-questions.md#dashboard).

### Fase 6.3: identità e permessi (fatta)

**Dentro:**

- Login OIDC generico: Google è solo un tipo con l'emittente già impostato, qualunque altro
  provider OpenID Connect si aggiunge con il suo emittente. Codice di autorizzazione con
  PKCE, `state` e `nonce`; sessione della console in un cookie `HttpOnly`
  ([ADR-0022](adr/0022-login-oidc-e-sessione-della-console.md)).
- Identity provider configurati dalla console e dall'Admin API, segreto cifrato, domini
  ammessi tra quelli dell'organizzazione, mappature da claim o gruppi a ruoli.
- Domini email per organizzazione, assegnati dall'admin di installazione.
- Membri con ruoli di organizzazione (`org_admin`, `auditor`, lettore) e di progetto
  (admin, membro, viewer); inviti per email; regole di sicurezza di
  [spec/admin-api.md](spec/admin-api.md#regole-di-sicurezza) (identità `issuer`+`sub`, mai
  unione per email).
- RBAC su tutte le operazioni esistenti; il menu della console segue il ruolo.
- `lgw-dev-oidc`, un identity provider finto per sviluppo e test
  ([uso](development.md#login-oidc-in-locale)).

**Fuori:** SCIM, collegamento esplicito di due identità della stessa persona, elenco e
revoca delle sessioni, limiti di frequenza sul login, interruttore di organizzazione per
vietare i token personali, gestione del lettore di payload dalla console
([open-questions.md](open-questions.md#admin-api)).

**Criterio di uscita:** con un identity provider vero (Google) un admin entra nella console
senza token, invita una persona che entra con il suo account e vede solo ciò che il suo
ruolo permette; un auditor legge l'audit ma non può scrivere; una persona di un dominio non
ammesso o non invitata viene respinta e il rifiuto è nell'audit; i token personali
continuano a funzionare per gli script.

**Stato (2026-12-13):** verificato in CI con l'identity provider finto su PostgreSQL
(sessione legata all'organizzazione, login monouso e legato al browser, nessuna unione per
email, mappature di gruppo, controlli del setup).

**Esito con Google (2026-12-13):** sul PC di Michele, da un database vuoto, l'identity
provider Google creato dalla console con il suo client OAuth (app in modalità di test,
redirect `http://localhost:5173/admin/v1/auth/callback`) fa entrare Michele con la sua
Gmail: identità (`iss`, `sub`) collegata al primo amministratore, sessione di 12 ore
nell'organizzazione default, `identity.linked` e `login.succeeded` nell'audit, nessun
rifiuto. Inviti, ruolo auditor e domini respinti sono verificati con l'identity provider
finto, non con un secondo account Google.

### Fase 6.4: quote, budget e policy (fatta)

Quattro passi, ognuno con la sua pull request e provabile da solo (scelte di Michele del
2026-12-13):

1. **6.4a, consumi e listini (fatta).** Valuta dell'organizzazione e listini
   prezzi ([ADR-0023](adr/0023-costi-listini-e-valuta.md)); costo calcolato dal nodo
   nell'evento di consumo; buffer su disco degli eventi e consegna a lotti a
   `POST /distribution/v1/events` ([ADR-0013](adr/0013-eventi-senza-broker.md)); ledger
   partizionato per mese con aggregati orari e giornalieri
   ([ADR-0012](adr/0012-ledger-consumi-postgresql.md)); `GET /usage` con JSON e CSV
   limitato al perimetro di chi chiede; pagina Consumi e listini nella console; «ultimo
   uso» delle chiavi dal ledger. Snapshot 0.3 con tutti i campi della 6.4 già nel contratto.
2. **6.4b, limiti e budget a cascata (fatta).** Budget e rate limit su organizzazione, progetto e
   chiave, con il figlio che non supera il padre; contatori in memoria sul nodo, condivisi
   con Valkey se c'è ([ADR-0011](adr/0011-store-contatori-protocollo-redis.md)); spesa del
   periodo ricalcolata dal ledger e scaricata dai nodi, così non si azzera a un riavvio;
   429 a budget esaurito (le richieste già in volo possono sforare); impostazioni effettive
   e anteprima dalla console ([ADR-0024](adr/0024-limiti-e-budget-sui-nodi.md)).
3. **6.4c, politica di logging dei payload (fatta).** Livelli organizzazione, progetto e chiave che
   possono solo restringere ([ADR-0005](adr/0005-logging-payload-configurabile.md));
   redazione con regole su email, telefoni, IBAN, carte e chiavi; payload in PostgreSQL
   cifrati con una chiave per organizzazione; lettura dalla console con il permesso di
   lettore di payload, sempre nell'audit. Il nodo cattura e redige, il piano di controllo
   cifra e conserva ([ADR-0025](adr/0025-cattura-e-archivio-dei-payload.md)).
4. **6.4d, policy Cedar (fatta).** Policy che possono solo restringere (un `permit` di base è
   implicito, le regole utili sono `forbid`), validate contro lo schema Cedar del gateway
   all'Admin API e valutate in memoria sul nodo
   ([ADR-0015](adr/0015-cedar-motore-di-policy.md)); editor e prova nella console. Ogni
   destinazione della rotta si valuta a parte: le vietate escono dal routing, il 403 arriva
   se non ne resta nessuna ([ADR-0026](adr/0026-policy-cedar-sulle-destinazioni.md)).

**Fuori:** alert e notifiche dei budget verso l'esterno (oltre agli eventi), tassi di
cambio, retention configurabile del ledger, consumi per utente, ClickHouse.

**Criterio di uscita:** con due nodi e Valkey, un budget mensile di progetto blocca le
richieste entro pochi secondi dall'esaurimento e resta esaurito dopo il riavvio di un nodo;
un rate limit di chiave vale sull'insieme dei nodi; la pagina Consumi mostra costi coerenti
con il listino; una chiave con politica «completo» registra i payload redatti e una con
«solo metadati» no; una policy «solo modelli locali» rifiuta un modello remoto con 403 e
l'audit lo registra.

**Stato (2026-12-13):** 6.4a verificata in locale con un nodo vero e un provider finto: tre
richieste (anche in streaming) arrivano nel ledger con il costo del listino; a piano di
controllo spento il nodo continua a servire e tiene gli eventi su disco, che arrivano da
soli alla riaccensione; test su PostgreSQL in CI per listini, ingestione con doppioni e lotti
non validi, `GET /usage` e CSV.


6.4b verificata in locale con due nodi veri, Valkey e un provider finto: un rate limit di
chiave di 5 richieste al minuto, con 3 richieste al primo nodo e 3 al secondo, rifiuta la
sesta con 429 e `Retry-After`; un budget mensile di progetto da 0,04 EUR (richieste da 0,0012
EUR) ne lascia passare 14 divise fra i due nodi e rifiuta la quindicesima, e resta esaurito
dopo il riavvio di un nodo, con e senza Valkey. Restano aperti, in
[open-questions.md](open-questions.md): le soglie di avviso dei budget, che non producono
ancora eventi, e lo sforamento della prima richiesta di una chiave su un nodo.

6.4c verificata in locale con un nodo vero e un provider finto: con l'organizzazione in
«completo», una richiesta con email, IBAN e chiave Anthropic arriva nell'archivio con le tre
parti redatte, una in streaming con un numero di telefono pure; nel DB i payload sono
cifrati, la lettura dalla console finisce nell'audit; una chiave portata a «solo metadati»
non registra nulla; a piano di controllo spento i payload aspettano su disco (cartella 0700)
e arrivano alla riaccensione.

6.4d verificata in locale con un nodo vero e un provider finto: con la policy «solo modelli
locali» sul progetto, un modello remoto riceve 403 sia da Chat Completions sia da Messages,
con l'id della policy nel messaggio; un modello con destinazione locale e fallback remoto
risponde dalla locale; ogni rifiuto compare nell'audit come `inference.denied` con la
chiave come attore; la prova della console mostra le destinazioni consentite e vietate.

**Prova sul PC (2026-12-14):** tutto il criterio di uscita verificato con provider veri
(Ollama, e Anthropic e OpenAI via Bifrost), due nodi e Valkey, guidando l'Admin API come fa
la console: costi esatti col listino (con i token in cache di Ollama pagati al prezzo
d'ingresso), rate limit sull'insieme dei nodi, budget che resta esaurito dopo un riavvio
con e senza Valkey, payload redatti e cifrati, lettore e policy con il loro audit, header
`x-gateway-deployment` anche dopo un fallback, ricompilazione di uno snapshot 0.3. Trovato e
corretto un difetto: un budget appena creato ignorava la spesa dell'ultimo minuto, che il
ledger non copre ancora e che i nodi registravano solo per i livelli con un budget. Ora ogni
livello della catena registra la propria spesa per dieci minuti anche senza budget.
### Fase 6.5: traduzione, nuove famiglie, embeddings (fatta)

Cinque passi in quest'ordine, ognuno con la sua pull request e provabile da solo (scelte di
Michele del 2026-12-15). Il primo nasce dall'uso quotidiano del gateway sul PC
([daily-use.md](daily-use.md)).

1. **6.5a, catalogo onesto.** Le capacità «Predefinito» di un deployment prendono il valore
   della sua famiglia dalla [matrice di compatibilità](spec/inference-api.md#per-famiglia-di-provider),
   come dice già il contratto: oggi il `control-plane` mette `false` a tutto tranne `chat`.
   Scoperta dei modelli: la prova di connessione dell'Admin API (`POST /providers/{id}/test`,
   già nel contratto) chiede l'elenco dei modelli con le loro proprietà, ai server ospitati
   in casa (per Ollama `/api/tags` e `/api/show`: strumenti, immagini, ragionamento,
   embeddings, finestra di contesto; per vLLM e LM Studio il loro `/v1/models`) con le
   regole di uscita ricontrollate e gli indirizzi fissati, e a Bifrost per le famiglie dei
   fornitori (nomi, finestra di contesto, output massimo). La console carica l'elenco
   all'apertura del modulo del deployment, con un pulsante per ricaricarlo, e precompila un
   deployment alla volta (niente creazione in blocco; scelte di Michele del 2026-12-15).
   All'avvio il piano di controllo ricompila lo snapshot e lo pubblica se è cambiato, così i
   nuovi valori di partenza arrivano ai nodi senza toccare la configurazione. La pagina
   Provider mostra da dove passa davvero il traffico (Bifrost per Anthropic e OpenAI), non
   l'URL del fornitore. Un modello Ollama senza `num_ctx` prende il contesto predefinito del
   server, impostato sul provider e dedotto dai modelli caricati, mai oltre il massimo del
   modello ([finestra di contesto](spec/inference-api.md#finestra-di-contesto); scelta di
   Michele del 2026-12-15).
2. **6.5b, Messages verso le altre famiglie.** Il nodo traduce la risposta e lo stream
   canonici nel dialetto Messages (oggi esiste solo l'ingresso, da Messages al modello
   canonico), così un modello logico con un deployment OpenAI o Ollama risponde anche a
   Claude Code. L'inoltro fedele resta la via quando il deployment è Anthropic. Effetto
   pratico: `local-chat` chiesto da Claude Code va a Ollama invece di ripiegare in silenzio
   su Haiku.
3. **6.5c, Responses verso le altre famiglie.** Stessa cosa per Responses: elementi di
   output completi con `response.output_item.done`, strumenti `custom` tradotti in funzione
   o rifiutati secondo il modello logico, ragionamento cifrato scartato con avviso verso un
   altro provider ([clients.md](clients.md#openai-codex-cli)). Così Codex può usare un modello
   Claude o locale: la richiesta passa, con un header di avviso nella risposta e la
   traduzione segnata nell'evento di consumo, quindi visibile nei Consumi. Nello stesso
   passo l'adattatore Bifrost chiama OpenAI su `/v1/responses` quando una richiesta tradotta
   ha strumenti e ragionamento, che oggi si toglie con un avviso
   ([regola 11](spec/bifrost.md#regole-per-ladattatore-bifrost); scelta di Michele del
   2026-12-15): la traduzione da canonico a Responses serve in entrambe le direzioni.
   Tre pull request: 6.5c-1 il nodo (risposta e stream tradotti, header di avviso);
   6.5c-2 i Consumi (traduzione nell'evento, nel ledger, negli aggregati e nella console);
   6.5c-3 OpenAI su `/v1/responses`.
4. **6.5d, xAI e Google.** Verifica della fedeltà di Bifrost famiglia per famiglia con
   `probe_bifrost.py` esteso ([regola 2](spec/bifrost.md#regole-per-ladattatore-bifrost)),
   poi l'adattatore le collega con le capacità verificate e i loro valori di famiglia;
   prezzi nei listini. Google si prova con la chiave vera; xAI con un provider finto dietro
   Bifrost, e la prova vera si rinvia a quando ci sarà una chiave.
5. **6.5e, `/v1/embeddings`.** Prima il contratto: richiesta e risposta di embedding nel
   modello canonico (versione minore 0.2, solo tipi aggiunti), poi il nodo instrada solo
   verso i deployment con la capacità `embeddings`, con fallback e metering dei token
   d'ingresso. Provider: OpenAI via Bifrost e i server OpenAI-compatibili (Ollama, vLLM).

**Fuori:** funzioni con stato di Responses, audio, immagini e rerank
([inference-api.md](spec/inference-api.md#endpoint-del-primo-rilascio)); dialetti di
Antigravity e Gemini CLI; creazione in blocco dei deployment scoperti; stato di salute dei
provider ([open-questions.md](open-questions.md#dashboard)).

**Criterio di uscita:** dal PC, con provider veri:

- un deployment Ollama nuovo si crea dalla console scegliendo il modello dall'elenco
  scoperto, con capacità e finestra di contesto già compilate; un deployment OpenAI lasciato
  su «Predefinito» accetta richieste con strumenti;
- Claude Code completa una sessione con strumenti (leggere e modificare un file) su un
  modello Claude in inoltro fedele (la prova rinviata dalla 5b), su uno servito da Ollama e
  su uno OpenAI, con `x-gateway-deployment` che mostra chi ha risposto;
- Codex completa una sessione con strumenti su un modello Claude, con l'header di avviso
  nella risposta e la traduzione visibile nei Consumi;
- Chat Completions in streaming con strumenti risponde da un modello Google, con i costi nel
  ledger, e la verifica di Bifrost passa per Google; xAI passa la stessa verifica con un
  provider finto;
- `/v1/embeddings` restituisce vettori da un modello OpenAI e da uno Ollama, con costo nel
  ledger, e un modello logico senza deployment di embedding risponde con un errore chiaro.

**Stato (2026-12-15):** 6.5a provata sul PC dopo l'installazione con `lgw-local promote`:
all'avvio il piano di controllo ha pubblicato da solo lo snapshot con i valori di famiglia
(`structured_output` acceso per Haiku, gpt-5.4-nano e gemma; `supports_n` e gli strumenti a
testo libero per gpt-5.4-nano) e il nodo l'ha applicato in circa un secondo; al riavvio
successivo non ha pubblicato nulla, perché il contenuto non era cambiato. La prova di
connessione dalla console ha elencato 14 modelli Anthropic e 94 OpenAI da Bifrost e 11 da
Ollama, con la finestra di contesto dove il file del modello la fissa. Il deployment gemma
restava senza contesto, perché Ollama usa il suo predefinito e non lo espone: da qui il
contesto predefinito del server sul provider.

6.5b provata sul PC prima della pull request, con un nodo del branch avviato a parte su una
copia dello snapshot (`local-chat` solo verso gemma su Ollama) e una configurazione di
Claude Code usa e getta: con la richiesta di correggere un bug in un file, Claude Code ha
letto il file con `Read` e l'ha corretto con `Edit` in tre turni, con la cache dei prompt di
Ollama riportata nell'uso. In un primo tentativo gemma ha invece descritto la modifica a
parole, con i marcatori `<channel|>` del suo template nel testo: è il modello, il gateway ha
tradotto correttamente ogni turno.

Dopo l'installazione, la stessa prova è riuscita in tre turni anche su Claude Haiku 5.5 in
inoltro fedele, attraverso il nodo quotidiano: 0,0029 USD sia nel ledger sia per Claude
Code. Su gpt-5.4-nano OpenAI rispondeva 400, perché rifiuta il ragionamento chiesto da
Claude Code insieme agli strumenti su Chat Completions. Con la
[regola 11](spec/bifrost.md#regole-per-ladattatore-bifrost) la sessione è riuscita in tre
turni su un nodo del branch: ragionamento tolto con avviso, risposte da OpenAI al primo
tentativo, cache dei prompt dal secondo turno. La parte del criterio di uscita che riguarda
Claude Code è quindi provata.

6.5c-1 provata sul PC prima della pull request, con Codex 0.171 vero su un nodo del branch.
Il primo tentativo su Claude Haiku si è fermato su `web_search`, lo strumento ospitato che
Codex dichiara: la traduzione rifiutava tutta la richiesta invece di togliere lo strumento,
come chiede [clients.md](clients.md#openai-codex-cli). Corretta la regola, Codex ha letto
e corretto il file su Claude Haiku (via shell) e su qwen4 via Ollama, con `apply_patch` e
una verifica in Python. gemma4-coding:12b invece scrive le chiamate agli strumenti come
codice nel testo.

6.5c-2 porta la traduzione nei Consumi. L'evento di consumo dice `translated: true` quando
la risposta è tradotta (schema 0.1.2, campo facoltativo); il ledger lo salva e gli aggregati
orari e giornalieri lo contano. L'Admin API lo espone come `translated_requests` in ogni
bucket e nel CSV. La console lo mostra sotto il totale delle richieste e in una colonna
della tabella. Un tentativo tradotto che fallisce prima del fallback non segna l'evento:
conta chi ha risposto. Il piano di controllo va aggiornato prima dei nodi, perché il ledger
rifiuta i campi che non conosce ([observability.md](observability.md)). Provata sul PC
dopo la promozione: una richiesta Responses tradotta verso gemma risulta tradotta nel
ledger, nell'aggregato giornaliero e in `/usage`.

6.5c-3 chiude il ripiego della regola 11: una richiesta tradotta verso OpenAI con
ragionamento e strumenti va su `/v1/responses` invece di perdere il ragionamento. La
traduzione dal canonico a Responses, e indietro per risposta e stream, sta in
`lgw-dialect-responses::egress` ed è controllata sui casi del contratto letti al contrario
([regole](spec/canonical-mappings.md#responses-verso-openai)). Provata sul PC prima della
pull request con Claude Code su `gpt-5.4-nano`, da un nodo del branch: lettura e correzione
di un file in tre turni, con token di ragionamento a ogni chiamata di strumento e cache
dei prompt di OpenAI dal primo turno. La prima prova ha trovato un caso non previsto:
Claude Code differisce alcuni strumenti (`defer_loading`), che OpenAI accetta solo insieme
alla sua ricerca degli strumenti, e tre richieste sono state rifiutate prima che Claude
Code rinunciasse a differirli. Ora quegli strumenti si caricano subito, con un avviso, e la
seconda prova è passata senza rifiuti.

6.5d collega xAI e Google alla rotta unificata di Bifrost, con la stessa traduzione in Chat
Completions di OpenAI. La verifica, senza chiavi, ha messo un provider finto dietro un
Bifrost di prova ([bifrost.md](spec/bifrost.md#xai-e-google)). Ha trovato quattro cose che
il gateway ora corregge
([regola 12](spec/bifrost.md#regole-per-ladattatore-bifrost)):

- verso Gemini Bifrost perde in silenzio `seed` e `parallel_tool_calls`, e con `n > 1`
  restituisce una sola scelta;
- scrive il ragionamento di Gemini solo in `reasoning_details`;
- mette l'errore di xAI, come testo, dentro il proprio;
- una famiglia senza chiave in Bifrost risponde 400, come se la richiesta fosse sbagliata.

Dalla documentazione di xAI vengono le altre: niente sforzo `minimal`, penalità rifiutate,
`stop` rifiutato dai modelli di ragionamento. La firma del ragionamento di Gemini viaggia
nell'id della chiamata e torna intatta, anche passando da un client Messages: provato con un
nodo del branch, un ciclo di strumenti in stile Claude Code e il secondo turno ricevuto dal
provider finto con la firma originale. xAI non restituisce ragionamento cifrato su Chat
Completions, quindi la sua capacità `opaque_reasoning` parte da «no».

Con la chiave Google vera nel Bifrost quotidiano la verifica è passata su
`gemini-3.5-flash-lite`, e Gemini stesso rifiuta `n > 1`. Claude Code ha letto e corretto un
file in quattro turni da un nodo del branch: ogni turno al primo tentativo, con ragionamento
e cache implicita di Gemini dal secondo. Dopo il rilascio sul PC, con i prezzi di Gemini nel
listino, una richiesta Chat in stream con strumenti a `gemini-3.5-flash-lite` è finita nel
ledger con il costo del listino: la parte del criterio di uscita che tocca la 6.5d è
soddisfatta. Con la chiave del piano gratuito `gemini-4-neon` risponde 429, perché Google
gli dà quota zero ([domanda aperta](open-questions.md#inference-api)). Resta, quando ci sarà
una chiave, la prova vera di xAI.

6.5e parte dal contratto (2026-12-16). Il modello canonico passa alla 0.2, che aggiunge
richiesta e risposta di embedding e il dialetto `embeddings`: schemi e casi si spostano da
`0.1` a `0.2`, come era successo per lo snapshot, e i casi della 0.1 restano validi. Due
scelte di Michele: il fallback di una rotta di embedding resta sullo stesso modello del
provider del primo bersaglio, perché vettori di modelli diversi non si confrontano; i
payload registrati tengono i testi in ingresso ma non i vettori. Le altre regole stanno nel
[modello canonico](spec/canonical-model.md#embedding): vettori sempre float32 dentro il
gateway e base64 chiesto ai provider, `dimensions` verificato sulla risposta, token passati
come sono. La prova su Ollama 0.40.22 ha mostrato che rifiuta i token e che `dimensions`
taglia il vettore anche per i modelli che non lo prevedono
([mappature](spec/canonical-mappings.md#embedding)). Poi il codice: il nodo, gli adattatori
`openai-compatible` e `bifrost`, il ledger e la console.

Il nodo serve `/v1/embeddings` dal 2026-12-16 (snapshot 0.5 con la capacità `embeddings`,
SPI 0.3 con `embed` e `RouteRequest`, crate `lgw-dialect-embeddings`). Il router tiene solo
i bersagli con lo stesso modello del provider del migliore nell'ordine della rotta, scelto
prima delle policy: il contesto delle policy contiene ora e giorno, e lo spazio vettoriale
non deve cambiare con l'orario. Le richieste di chat ora saltano i deployment senza `chat`;
chi non dichiara la capacità la eredita accesa dalla famiglia. La prova sul PC con
`nomic-embed-text` su Ollama 0.40.22: vettori identici a quelli chiesti direttamente a
Ollama (768 dimensioni), `dimensions` e base64 rispettati, token rifiutati con l'errore di
Ollama, un modello di sola chat rifiutato con `unsupported_feature` e la chat dello stesso
modello logico ancora su `nimble`. Il ledger accetta gli eventi senza modifiche: lo schema
0.1.3 li prevede e la colonna `dialect` non ha vincoli. OpenAI tramite Bifrost, provato con
`text-embedding-3-small` (24 token in tutto): base64 con `dimensions`, numeri a 1536
dimensioni e ingresso a token, che OpenAI accetta. Resta, in 6.5e-2, la console (avviso sui
modelli misti in una rotta di embedding, nota «vettori omessi» nei payload).

6.5e-2 (2026-12-16): l'avviso sui modelli misti lo calcola l'Admin API tra gli avvisi del
modello logico, con le capacità effettive e solo i bersagli utilizzabili, come lo snapshot;
la console lo mostra nell'elenco e ora anche nel modulo di modifica. Lo stesso calcolo
corregge l'avviso su «più risposte», che guardava solo le capacità impostate a mano e non
quelle della famiglia. Il visualizzatore dei payload segnala «vettori omessi».

**Chiusura sul PC (2026-12-16):** dall'Admin API, sul gateway quotidiano, due deployment di
sola embedding (`text-embedding-3-small` su OpenAI, `nomic-embed-text` su Ollama), un
listino con 0,02 USD per milione di token per OpenAI e zero per Ollama, e un modello logico
per ciascuno. Il nodo ha applicato lo snapshot in pochi millisecondi. Una chiamata a testa,
due testi: 1536 dimensioni e 17 token da OpenAI, con 0,00000034 USD nel ledger, il conto
esatto del listino; 768 dimensioni e 25 token da Ollama, con costo zero. Un modello logico
di sola chat risponde 400 `unsupported_feature` con il nome del modello nel messaggio. Con
questo il criterio di uscita della 6.5 è soddisfatto; resta fuori solo la prova vera di
xAI, per cui il criterio chiede il provider finto.

### Fase 6.6: stato di salute dei provider (fatta)

Scelta di Michele del 2026-12-16, dopo la 6.5: lo stato che la console mostra si calcola
dagli esiti dei tentativi nel ledger; OpenTelemetry resta per il monitoraggio di chi
installa ([ADR-0028](adr/0028-salute-dei-provider-dal-ledger.md)). Tre passi, ognuno con la
sua pull request:

1. **ADR e contratto.** L'ADR-0028 e i numeri di `ProviderHealth` nell'Admin API.
2. **Ledger e console.** Il ledger conserva l'elenco dei tentativi di ogni evento;
   l'Admin API calcola lo stato sugli ultimi 15 minuti; la console mostra stato e numeri
   nell'elenco dei provider, nella loro pagina e nella panoramica.
3. **Metriche del nodo.** Le metriche GenAI correnti via OTLP, con `error.type` sui
   tentativi falliti, più `lgw.requests` e `lgw.config.sync.age`
   ([ADR-0029](adr/0029-metriche-del-nodo-convenzioni-genai.md)).

Passo 2 (2026-12-16): la colonna `attempt_details` del ledger conserva l'elenco dei
tentativi come arriva dal nodo. `GET /providers` e `GET /providers/{id}` lo leggono per
l'organizzazione con una sola query sugli ultimi 15 minuti, attraverso i deployment: un
tentativo prende l'ora del suo evento e, dentro l'evento, l'ordine dell'elenco. La
classificazione e lo stato stanno in `control-plane/src/health.rs`, separati dalla query,
con i casi dell'ADR come test. L'errore di connessione arriva come `provider_error` (con
`connect_error` nel dettaglio), quindi un server spento conta come guasto. La console mostra
i numeri sotto lo stato nell'elenco, il riassunto con l'ultimo fallimento e l'ultima
risposta riuscita nella pagina del provider, e quanti provider hanno problemi nella
panoramica.

Provato sul PC dopo la promozione (2026-12-16). Dopo l'avvio tutti i provider risultavano
«Sconosciuto», perché gli eventi salvati prima non hanno l'elenco dei tentativi; tre
embedding a `nomic-embed-text` hanno reso Ollama «Operativo» in circa due secondi. Con Ollama
spento, tre embedding hanno risposto 502 e una chat a `local-chat` è passata a Claude Haiku
con il fallback: alla prima lettura Ollama era «Non raggiungibile» (4 tentativi, 4
`provider_error`), Anthropic «Operativo» con il tentativo del fallback, Google «Sconosciuto»;
l'elenco dei provider in console mostrava lo stesso, con «4 tentativi · 4 falliti» sotto lo
stato di Ollama.
Riacceso Ollama, tre embedding riusciti lo hanno portato a «Degradato» (7 tentativi, 4
falliti), anche in console. Scelta di Michele: dopo un guasto il provider resta «Degradato» finché i
fallimenti non escono dalla finestra, invece di tornare subito «Operativo»; il criterio di
uscita è corretto di conseguenza. Resta il passo 3, le metriche del nodo.

Aggiunta chiesta da Michele dopo la prova: una barra di uptime sotto lo stato, nell'elenco e
nella pagina del provider. `ProviderHealth.history` porta 24 blocchi da un'ora (ore UTC,
l'ultimo è l'ora in corso), ognuno con lo stato calcolato dalle regole dell'ADR-0028 sui
soli tentativi di quell'ora; le ore senza traffico sono «Sconosciuto», grigie con il bordo
verde. La stessa query
legge le ultime 24 ore e da quella lista ordinata escono sia lo stato degli ultimi 15
minuti sia i blocchi. Con la regola dell'ADR un errore isolato tra molti successi lascia
il blocco verde, come la pill: scelta di Michele, preferita al «peggior segnale».

Passo 3 (2026-12-16): passando al codice, i nomi del punto 7 dell'ADR-0028 risultavano già
sostituiti. Le convenzioni GenAI sono uscite in un repository a parte, e la loro v0.1.0 ha
metriche distinte per inferenza ed embedding e i token in due istogrammi. Scelta di Michele:
seguire i nomi correnti, con [ADR-0029](adr/0029-metriche-del-nodo-convenzioni-genai.md)
che supera quel punto, e aggiungere `lgw.requests` e `lgw.config.sync.age`
([observability.md](observability.md#metriche-del-nodo)). Il nodo registra tutto in un punto
solo, quando scrive l'evento di consumo (`gateway/src/metrics.rs`). Ogni tentativo porta
nel record il suo provider, il modello e, se è fallito, la durata. Il tentativo che risponde
dura fino alla fine della risposta o dello stream. Le richieste rifiutate prima di avere un
record (snapshot assente, chiave, corpo) entrano solo in `lgw.requests`, con
`lgw.model=_OTHER`. Anche gli span usano ora i valori noti di `gen_ai.provider.name`
(`x_ai`, `gcp.gemini`). Il profilo `observability` del compose avvia un collector
OpenTelemetry (contrib 0.167.0): le tracce vanno a Jaeger, le metriche si leggono su
`http://localhost:8889/metrics`.

Provato sul PC lo stesso giorno, con un nodo del branch e il collector di sviluppo. Due chat
a `local-chat` su Ollama, una in streaming, hanno prodotto durata, token e tempo al primo
frammento con `gen_ai.provider.name="ollama"`. `lgw.requests` ha contato le due richieste
riuscite, un modello inesistente (`not_found`, `_OTHER`) e una chiave sbagliata su Messages
(`authentication`). Un secondo nodo, con il piano di controllo irraggiungibile e la sola
`OTEL_EXPORTER_OTLP_METRICS_ENDPOINT`, ha esportato `lgw.config.sync.age` in crescita (12 e
poi 18 secondi). Le tracce sono arrivate a Jaeger passando dal collector.

**Criterio di uscita:** sul PC, con Ollama spento e qualche richiesta a un modello logico
che lo usa (anche con il fallback su Claude), il provider Ollama risulta «Non
raggiungibile» in console entro un minuto; riacceso, passa a «Degradato» con le richieste
successive e torna «Operativo» quando i fallimenti escono dalla finestra di 15 minuti o
scendono sotto uno ogni dieci tentativi; un provider senza traffico resta «Sconosciuto» con
la sua spiegazione. Con
`OTEL_EXPORTER_OTLP_ENDPOINT` impostata le metriche arrivano al collector.

Soddisfatto il 2026-12-16: lo stato di salute con la prova di Ollama spento e riacceso
(passo 2), le metriche al collector con un nodo del branch (passo 3). La 6.6 chiude la
fase 6.

## Fase 7: primo rilascio (fatta)

Chiusa il 2026-12-21 con la 0.5.0, il primo rilascio pubblico, scelta di Michele dello
stesso giorno. Prima ci sono stati rilasci di prova: la 0.2.0 privata, poi la 0.3.0, la
0.3.1, la 0.4.0 e la 0.4.1, pubbliche con il repository. Tutte le sotto-fasi hanno
soddisfatto il loro criterio di uscita, salvo due prove che Michele fa dopo il rilascio:
Codex nella prova con un agente della 7.5, e xAI con la chiave vera della 7.6. Le tracce
verso Bifrost, la terza, sono state fatte il 2026-12-26. Il piano, com'era:

Scelta di Michele del 2026-12-16: la fase 7 completa. Rende il gateway installabile e
aggiornabile da altri, e chiude le domande aperte che bloccavano il primo rilascio. Chi
installa è con ogni probabilità un agente: installazione e gestione si fanno con comandi e
con l'Admin API, seguendo una guida in Markdown a strati che fa parte del prodotto ed è
provata in CI ([ADR-0030](adr/0030-installazione-eseguibile-da-un-agente.md)).

Le sotto-fasi vanno in quest'ordine, ognuna con le sue pull request. La 7.2 viene prima
della guida perché, senza, l'agente dovrebbe aprire l'interfaccia web di Bifrost. Durante
la fase escono rilasci 0.x di prova, che servono anche al criterio della 7.5; il primo
rilascio pubblico chiude la fase.

Su richiesta di Michele del 2026-12-18, fra la 7.2 e la 7.3 entra la [chat nella
console](#chat-nella-console-fatta).

Fuori dalle sotto-fasi, su richiesta di Michele del 2026-12-17: la console mostra gli
endpoint per caso d'uso, gli indirizzi alla creazione di una chiave e una documentazione
d'uso in italiano e inglese ([ADR-0033](adr/0033-endpoint-e-documentazione-nella-console.md)).
L'URL del gateway diventa un'impostazione dell'installazione, letta da ogni utente con
`GET /installation/client-access`.

### Fase 7.1: aggiornamenti senza fermare il traffico (fatta)

**Dentro:**

- Il nodo accetta lo snapshot della propria versione dello schema e della minore
  precedente. Un campo assente non deve mai allargare i permessi: per esempio, l'assenza di
  `policies` non può valere «nessuna policy» per una copia scritta prima che le policy
  esistessero. Le regole vanno in un ADR, con l'ordine di aggiornamento tra nodi e piano di
  controllo.
- Età massima dello snapshot su un nodo che non riceve aggiornamenti: decidere se basta
  l'avviso, oggi nel log e nella metrica `lgw.config.sync.age`, o se il nodo smette di
  servire dopo un tempo, tenendo conto dell'invariante 5.

Passo 1 (2026-12-17): le regole sono in
[ADR-0031](adr/0031-compatibilita-snapshot-ed-eta-massima.md). Una versione minore aggiunge
solo campi la cui assenza vale il comportamento della precedente, e il nodo legge la minore
precedente solo dalla propria copia su disco: scelta di Michele, così il ripiego serve a
ripartire e l'ordine di aggiornamento resta uno, prima il piano di controllo. Per l'età la
scelta è un limite facoltativo dall'Admin API, `node_max_disconnected_seconds` nelle
impostazioni dell'installazione: di default non c'è, e con il limite un nodo senza contatto
oltre quel tempo smette di servire finché il contatto non torna. Arriva ai nodi con lo
snapshot 0.6; la console lo imposta nella pagina Impostazioni. Il nodo ricorda l'ultimo
contatto in `<copia>.contact`, e da lì conta anche `lgw.config.sync.age`
([configurazione](spec/configuration.md#compatibilità-tra-versioni)).

**Criterio di uscita:** sul PC, un aggiornamento che porta una nuova versione minore dello
schema, fatto con il piano di controllo spento, lascia il nodo in servizio sulla copia su
disco. Riacceso il piano di controllo, il nodo passa al nuovo schema senza risposte 503.

Soddisfatto il 2026-12-17, sull'installazione quotidiana dopo il merge della 0.6. Con il
piano di controllo spento, il nodo nuovo è ripartito dalla copia 0.5 su disco con l'avviso
nel log. In 20 secondi ha risposto 200 a `/readyz` e a `/v1/models` in 92 campioni su 93:
l'unico mancato è il primo, un rifiuto di connessione mentre il processo ripartiva. Anche
una chat a `local-chat` ha risposto. Riacceso il piano di controllo, che ha pubblicato la
versione 46 in schema 0.6, il nodo l'ha applicata al tentativo successivo, 25 secondi dopo
per l'attesa crescente. Nessuna risposta diversa da 200 su 181 campioni. Il nodo va
riavviato con `systemctl --user restart --job-mode=ignore-dependencies lgw-gateway`: la
sua unit vuole il piano di controllo e lo riaccende.

La prova ha mostrato anche che lo spegnimento ordinato del piano di controllo aspettava il
long poll dei nodi, fino a 30 secondi, oltre i 20 di `TimeoutStopSec`: una volta systemd lo
ha chiuso con SIGKILL. Ora il long poll risponde subito `304` quando il piano di controllo
si ferma, e i due binari fanno lo spegnimento ordinato anche con SIGTERM, il segnale dei
container, oltre che con SIGINT.

### Fase 7.2: credenziali e raggiungibilità dei provider (fatta)

**Dentro:**

- Le credenziali dei provider remoti salvate dall'Admin API arrivano a Bifrost senza
  passare dalla sua interfaccia. Un ADR sceglie tra la configurazione del sidecar generata
  dal piano di controllo e l'iniezione per richiesta dal nodo. Nessun segreto in chiaro
  nello snapshot su disco.
- Credenziale ed `extra_headers` dei provider ospitati in casa arrivano ai nodi, per
  esempio un vLLM avviato con `--api-key`.
- La prova di connessione vede quello che vede il nodo, anche quando il server è
  raggiungibile solo dalla rete dei nodi.

Passo 1 (2026-12-17): le regole sono in
[ADR-0032](adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md). Scelte di Michele:
- il nodo inietta la credenziale a ogni richiesta, con le chiavi dirette di Bifrost e senza
  chiavi memorizzate in Bifrost;
- le credenziali viaggiano nello snapshot 0.7 in un JWE con un destinatario per nodo, e la
  chiave di ogni nodo deriva dal suo token.

Prima della scelta una prova gratuita, con un server finto dietro un Bifrost v2.9.1, ha
mostrato che le chiavi dirette valgono su tutte le rotte del gateway. Ha mostrato anche che
con le chiavi dirette spente Bifrost usa la sua chiave senza dirlo: l'adattatore lo
riconosce da `x-bifrost-routing-info-key`. La prova è diventata
`spec/tools/probe_bifrost_direct_keys.py`. Il prossimo passo è il codice: compilazione di
`secrets`, chiave derivata dei nodi, adattatori e prova di connessione.

Passo 2 (2026-12-17): il codice.
- Il piano di controllo deriva la chiave del nodo alla registrazione e compila `secrets`
  per i nodi attivi; registrare o revocare un nodo ricompila, e il JWE resta lo stesso
  finché non cambiano credenziali o destinatari.
- Il nodo apre `secrets` dal disco e dal piano di controllo. Un provider con credenziale
  che il nodo non sa leggere risponde `provider_not_configured` senza essere chiamato:
  per questo lo snapshot 0.7 dice quali provider hanno una credenziale (`has_credential`).
- L'adattatore Bifrost manda la chiave diretta e rifiuta una risposta servita con una
  chiave di Bifrost. L'adattatore `openai-compatible` manda `Authorization: Bearer` e gli
  `extra_headers`. La prova di connessione manda la credenziale salvata allo stesso modo.
- La prova del Passo 1 ora copre anche gli stream: l'header della chiave usata arriva
  prima del primo evento.
- La console segna i nodi da registrare di nuovo e i provider senza credenziale che
  dipendono dalle chiavi di Bifrost.

Sul PC (2026-12-17) il nodo è stato registrato di nuovo e la chiave di Anthropic salvata
dalla console. È emerso che con una chiave diretta Bifrost v2.9.1 restituisce un elenco
dei modelli vuoto: la prova di connessione ora elenca dalla passthrough del fornitore e
controlla che Bifrost abbia usato la chiave mandata (`direct_keys_disabled` se no). Nel
modulo del provider una credenziale salvata si vede come `••••••••` con le ultime quattro
cifre.

Passo 3 (2026-12-18): nell'installazione Bifrost non ha stato. Lo configura solo un file,
senza chiavi e senza registro delle richieste
([ADR-0034](adr/0034-bifrost-configurato-da-file-senza-chiavi-e-senza-registro.md)).
- Il config store sta in un tmpfs e Bifrost non ha volumi: ogni avvio, riavvio compreso,
  riparte dal file. Con lo store conservato, una chiave aggiunta con l'API sopravviveva ai
  riavvii.
- L'API di gestione chiede una password generata dall'installazione.
- Con `enforce_auth_on_inference` spento, una richiesta senza chiave diretta riceve
  `no_key_supports_model` (`provider_not_configured`), non `virtual_key_required`.
- Prima Bifrost registrava di default il testo di richieste e risposte nel suo volume,
  fuori dalla politica di logging del gateway.
- `lgw-local install` accetta `--anthropic-key-file` e `--openai-key-file` e salva le
  chiavi nei provider. La guida non apre più l'interfaccia di Bifrost.
- La prova del Passo 1 gira anche con il file dell'installazione.

Provato con contenitori usa e getta:
- il Bifrost del compose dell'installazione, in un progetto Compose a parte;
- un nodo con le chiavi vere salvate nei provider, davanti a quel Bifrost: `count_tokens`
  di Anthropic contato dal fornitore, la chiave di OpenAI accettata, e il testo delle
  richieste assente dai dati di Bifrost;
- `configure.py` contro un piano di controllo con un database vuoto: le due chiavi
  risultano salvate nei provider.

Il passaggio sul PC ([daily-use.md](daily-use.md#chiavi-dei-provider-dal-gateway-72)) è
fatto il 2026-12-18. Le chiavi di Anthropic, OpenAI e Google sono salvate nei provider e
tolte da Bifrost. La prova di connessione elenca 14, 94 e 73 modelli. Attraverso il nodo
rispondono `claude-haiku-5-5` (`count_tokens`), `gpt-5.4-nano` e `gemini-3.5-flash-lite`.

Il primo `promote` con il file di Bifrost sul PC (2026-12-18) ha mostrato due difetti, poi
corretti:
- è partito con il `lgw-local` installato, che non aggiungeva la password di Bifrost: ora
  `promote`, dopo la build, continua con lo script appena compilato;
- il container nuovo montava ancora il vecchio volume, che Compose gli passa perché
  l'immagine dichiara `VOLUME /app/data`: ora tutta `/app/data` è un tmpfs, e `lgw-local`
  toglie una volta il container con il vecchio volume.

Passo 4 (2026-12-18), il contratto della prova di connessione dalla rete dei nodi: la scelta
di Michele è che la esegua un nodo, che la scarica come lo snapshot
([ADR-0035](adr/0035-prova-di-connessione-eseguita-da-un-nodo.md), accettato).
- Le due operazioni sono nella distribuzione 0.6.
- La richiesta è cifrata per il solo nodo scelto, e il suo contenuto ha uno schema con
  esempi verificati da `validate_documents.py`.
- Nell'Admin API ci sono `tested_from` e `node_id`.
- Se non c'è un nodo adatto, la prova la fa il piano di controllo.

Passo 5 (2026-12-18), il codice della prova dalla rete dei nodi:
- la prova e le regole di uscita escono dal piano di controllo nel crate
  `lgw-provider-probe`, che usano sia il piano di controllo sia i nodi;
- il piano di controllo tiene le prove in attesa in memoria, con una coda per nodo, e le
  affida al nodo collegato sentito più di recente;
- il nodo tiene aperto il secondo long poll, apre la richiesta cifrata per lui ed esegue
  la prova con il suo DNS e il suo Bifrost;
- la console dice chi ha fatto la prova, e i messaggi d'errore nominano il nodo quando
  la prova l'ha fatta lui;
- la prova prima del salvataggio (`provider-tests`), nel contratto dalla prima versione
  dell'Admin API ma mai esposta, ora c'è e segue la stessa strada.

Sul PC (2026-12-18), dopo il `promote` del passo 5, le prove di connessione le fa il nodo
`pc-locale-2`: Ollama elenca 11 modelli in 0,24 secondi, Anthropic 14 in 0,38.

Passo 6 (2026-12-18): il compose di sviluppo usa lo stesso file di Bifrost, con la stessa
disposizione ([development.md](development.md#bifrost-in-locale)).
- Le prove con i modelli veri prendono le chiavi da file e le mandano come chiavi dirette.
  `make_snapshot.py`, che lavora senza piano di controllo, le cifra nello snapshot per un
  nodo di sviluppo.
- `probe_bifrost_direct_keys.py` controlla anche che i due compose restino allineati.

**Criterio di uscita:** su un'installazione nuova, le chiavi di Anthropic e OpenAI inserite
solo dall'Admin API servono richieste vere, senza aprire l'interfaccia di Bifrost. Un
provider ospitato in casa con una chiave risponde.

Soddisfatto il 2026-12-18.
- Le chiavi vere: sul PC (passo 3), salvate solo dall'Admin API e dalla console.
- Il provider ospitato in casa, con un'installazione usa e getta su questo PC: piano di
  controllo e nodo della build di `main`, Bifrost del compose di sviluppo, database nuovo.
  Il server è Ollama dietro un piccolo proxy che chiede `Authorization: Bearer` e un header
  fisso. Il provider `vllm`, con credenziale ed `extra_headers` salvati solo dall'Admin
  API, risponde:
  - la prova di connessione la fa il nodo e trova 11 modelli;
  - una chat risponde «ok», uno stream «1 2 3», con chiave e header arrivati al server;
  - con una chiave sbagliata la prova dice `unauthorized` e la chat riceve un errore del
    provider (502); con la chiave giusta torna tutto a posto.
- Nella stessa installazione, con chiavi finte, Anthropic e OpenAI rifiutano la credenziale
  arrivata dal nodo attraverso il nuovo Bifrost di sviluppo; senza chiave Bifrost risponde
  `no_key_supports_model`. Lo stesso vale per una chiave cifrata da `make_snapshot.py`,
  con un nodo senza piano di controllo.

### Chat nella console (fatta)

Richiesta di Michele del 2026-12-18: la chat classica nella console, per usare i modelli
configurati nel gateway, con la scelta del modello, il ragionamento e gli allegati, e le
risposte rese con mdlib-pure. Le regole sono in
[ADR-0036](adr/0036-chat-nella-console.md), accettato lo stesso giorno; cambia il perimetro di
[vision.md](vision.md#perimetro), che prima metteva fuori ogni chat.

**Dentro:**

- La pagina Chat:
  - scelta fra i modelli logici consentiti;
  - ragionamento con livello di sforzo, mostrato mentre arriva;
  - allegati: immagini, PDF e file di testo, secondo le capacità del modello;
  - conversazioni salvate nel browser;
  - risposte rese con mdlib-pure, senza caricare immagini remote.
- Un token breve della chat, firmato dal piano di controllo e verificato dai nodi senza
  chiamarlo. Gli eventi di consumo portano l'utente (`tenant.user_id`).
- Sul nodo:
  - CORS solo per l'origine della console;
  - `/v1/models` con le capacità dei modelli logici;
  - un limite esplicito di 32 MB per le richieste, al posto dei 2 MB predefiniti di Axum.
- Un'impostazione d'organizzazione per spegnere la chat.

L'ordine dei lavori è quello della 7.2: ADR, contratti, piano di controllo e nodo, console.

Passo 1 (2026-12-18), i contratti:
- il token è un JWT EdDSA con header e claims esatti, verificato dal nodo in dodici
  controlli, ognuno con il suo motivo nel log
  ([inference-api.md](spec/inference-api.md#token-della-chat)). L'implementazione di
  riferimento `spec/tools/chat_token.py` genera 21 casi di prova, che
  `validate_documents.py` rifà a ogni controllo;
- lo snapshot 0.8 porta le chiavi pubbliche dei token, l'origine della console, i progetti
  con la loro politica dei payload, `chat_enabled` e la capacità `documents`; l'assenza
  vale il comportamento della 0.7
  ([configuration.md](spec/configuration.md#snapshot));
- l'Admin API ha `POST /organizations/{org}/chat-tokens` e `chat_enabled` tra le
  impostazioni dell'organizzazione;
- l'API d'inferenza dice dove vale il token, le regole del CORS, il limite di 32 MiB con
  `413 request_too_large` su ogni endpoint, e le capacità dei modelli logici in
  `/v1/models` (`gateway`);
- negli eventi di consumo la chat mette l'utente in `tenant.user_id` e `cht_` più l'id
  dell'utente in `tenant.api_key_id`.

Passo 2 (2026-12-18), il codice del piano di controllo e del nodo:
- il piano di controllo crea all'avvio la chiave di firma dei token, se manca, firma i
  token in `POST /organizations/{org}/chat-tokens` e compila lo snapshot
  0.8; `chat_enabled` sta fra le impostazioni dell'organizzazione;
- la verifica del token sta in `lgw-config`, riusata dal piano di controllo per firmare, e
  rifà i 21 casi di prova del contratto;
- il nodo accetta il token su `GET /v1/models` e `POST /v1/messages` attraverso una chiave
  costruita per il progetto, così budget, limiti, policy e payload sono quelli già in uso
  per le chiavi; gli eventi portano l'utente;
- il nodo risponde al CORS solo alla console, porta il limite delle richieste a 32 MiB con
  `413 request_too_large` nel dialetto chiamato e mette `gateway` in `/v1/models`;
- lo schema 0.7 esce dal repository; l'esempio 0.7 resta per la regola della minore
  precedente.

Passo 3 (2026-12-18), la pagina Chat della console:
- la voce Chat compare a chi è admin o membro di almeno un progetto; se l'organizzazione
  spegne la chat, la pagina lo dice;
- modello, ragionamento (spento, o da basso a massimo) e allegati si scelgono dentro il
  riquadro del messaggio, e con più progetti anche il progetto; il menu dei modelli dice
  cosa accetta ciascuno;
- le risposte arrivano in streaming, rese con mdlib-pure e ridisegnate al più una volta
  per fotogramma. Il ragionamento sta in un blocco a parte, aperto mentre arriva. Le
  immagini scritte dal modello sono link, i link si aprono senza `Referer`, il codice ha il
  tasto copia;
- le conversazioni stanno in IndexedDB per utente e organizzazione, o solo in memoria se il
  browser non lo permette, e la pagina lo dice;
- il ragionamento firmato torna solo allo stesso modello; immagini e PDF già nella
  conversazione che il modello scelto non legge diventano una nota di testo.

Provato sul PC lo stesso giorno, con la console del branch:
- verso il nodo quotidiano, Claude Sonnet 5.5, gpt-5.4-nano e gemini-3.5-flash-lite hanno
  risposto in streaming;
- Sonnet con sforzo massimo ha mostrato il ragionamento, e il turno dopo l'ha rimandato con
  la firma senza errori. Con sforzo basso o su domande semplici Sonnet spesso non ragiona;
- il ragionamento di OpenAI e Google non si vede, perché la traduzione verso Messages non lo
  passa al client
  ([canonical-mappings.md](spec/canonical-mappings.md#messages-servito-da-unaltra-famiglia),
  [domanda aperta](open-questions.md#dashboard));
- due modelli locali su Ollama hanno risposto da un ambiente usa e getta.


**Criterio di uscita:**
- Dalla console un membro sceglie un modello Anthropic, uno OpenAI e uno locale e riceve
  risposte in streaming, rese con mdlib-pure.
- Dove il modello li accetta, manda un'immagine e un PDF e vede il ragionamento mentre
  arriva.
- Una richiesta da 20 MB passa.
- I consumi della chat portano il suo utente.
- Il nodo rifiuta un token scaduto o di un'altra organizzazione.
- Un'origine diversa dalla console non riceve intestazioni CORS.

Soddisfatto il 2026-12-18, con la build di `main` promossa sul PC (PR 70 e 71):
- Anthropic, OpenAI e Google rispondono in streaming dalla console verso il nodo quotidiano,
  i modelli locali su Ollama da un ambiente usa e getta, e `qwen4-locale` con il token della
  chat dal nodo quotidiano.
- Il ragionamento di Sonnet si vede mentre arriva (con sforzo massimo).
- Immagine, PDF e 20 MB dalla console in esercizio su `localhost:9173`, con le letture
  d'identità dell'Admin API simulate nel browser (il login è Google); nodo, CORS e
  provider veri:
  - con Claude Haiku 5.5 l'immagine si legge («7341») e il PDF anche («5829»);
  - una richiesta di 20,04 MB con cinque immagini da 3 MB riceve 200 in streaming in 11,6 s.
- Le tre richieste stanno nel ledger con `api_key_id` `cht_…` e l'utente. Insieme sono
  costate 0,0009 USD.
- Token scaduti o di un'altra organizzazione: li coprono i 21 casi del contratto, che il
  nodo rifà nei test. Sul PC il token della chat riceve 401 fuori dai suoi due endpoint.
- Un'origine diversa da `http://localhost:9173` non riceve intestazioni CORS (prova sul PC
  della PR 70).

### Fase 7.3: sicurezza e console in produzione (fatta)

**Dentro:**

- La console servita dal `control-plane` sullo stesso origine, con una
  Content-Security-Policy senza script in linea
  ([ADR-0037](adr/0037-console-servita-dal-control-plane.md)).
- Controlli di rete a ogni connessione
  ([ADR-0038](adr/0038-controlli-di-rete-a-ogni-connessione.md)):
  - dal nodo verso i provider e dal piano di controllo verso l'emittente OIDC, contro il
    DNS rebinding;
  - niente proxy d'ambiente;
  - il nodo parla col piano di controllo solo in HTTPS, salvo il loopback.
- Un attributo del provider, impostato dall'admin, dice se è ospitato in casa, e un flag
  del deployment segna i modelli che girano fuori, come i `:cloud` di Ollama. Insieme danno
  `resource.local` di Cedar al posto della famiglia
  ([ADR-0039](adr/0039-modelli-ospitati-in-casa.md)).
- Limiti di frequenza per indirizzo su login, callback e setup, con l'indirizzo vero del
  client letto solo dai proxy fidati
  ([ADR-0040](adr/0040-ip-del-client-e-limiti-sul-login.md)).
- Redazione delle risposte in streaming anche quando un dato è spezzato fra due eventi SSE.
- Revisione di sicurezza:
  - un passaggio sulle minacce di [security.md](security.md);
  - l'audit delle dipendenze Rust e npm in CI;
  - la ricerca di segreti nel repository.

**Scelte di Michele del 2026-12-18**, alle domande aperte della 7.3:
- la console dentro il binario del control-plane;
- l'attributo «ospitato in casa» sul provider, più un flag del deployment;
- il nodo solo in HTTPS verso il piano di controllo, al posto di firmare il `304`;
- i proxy fidati come impostazione dell'Admin API.

**Redazione degli stream.** Il nodo non redige più il testo SSE grezzo. A fine risposta
ricompone dagli eventi catturati la risposta del dialetto, la redige come JSON, valore per
valore, e la registra così, segnata come ricomposta (schema dei payload 0.1.2). Ritardare
la scrittura di un evento non basta, perché un dato può stare su più di due eventi.

**Ordine dei lavori**, come nella 7.2: ADR, contratti, codice.

1. Gli ADR 0037-0040 e questo piano.
2. I contratti:
   - Admin API: `on_premises`, `remote_execution`, `trusted_proxies` e `429 rate_limited`
     sui percorsi di accesso;
   - snapshot 0.9: la lista di uscita, `on_premises` e `remote_execution`;
   - payload 0.1.2: la risposta ricomposta;
   - l'errore `egress_denied` nell'API d'inferenza;
   - l'avvio del nodo solo in HTTPS;
   - il commento dello schema Cedar.
3. Rete: il resolver con le regole nel nodo e nel client OIDC, niente proxy d'ambiente, il
   tetto di lettura delle risposte OIDC, il nodo solo in HTTPS.
4. «Ospitato in casa»: migrazione, Admin API, snapshot, motore delle policy, simulatore,
   console.
5. Login: proxy fidati, indirizzo del client, limiti.
6. Redazione delle risposte ricomposte.
7. La console dal control-plane: feature `console`, intestazioni, test, `lgw-local` senza
   Caddy.
8. La revisione di sicurezza:
   - cargo-deny per avvisi, licenze e sorgenti;
   - `npm audit`;
   - gitleaks su tutta la storia;
   - le azioni della CI fissate per hash;
   - in [security.md](security.md) una colonna con il test di ogni difesa.

Passo 2 (2026-12-18), i contratti:
- Admin API: `on_premises` sui provider (`422 on_premises_not_allowed` per i fornitori,
  `422 on_premises_required` per `openai_compatible`), `remote_execution` sui deployment,
  `trusted_proxies` fra le impostazioni dell'installazione (`422 trusted_proxy_too_wide`
  per una rete di prefisso 0) con `client_address_header`, l'unica intestazione letta
  ([ADR-0041](adr/0041-intestazione-dell-indirizzo-del-client.md), dalla revisione di
  sicurezza dei contratti), e `429 rate_limited` con `Retry-After` su login, callback e
  setup;
- snapshot 0.9 accanto alla 0.8: `installation.egress_allowlist` con le organizzazioni di
  ogni voce, `providers[].on_premises` e `deployments[].remote_execution`. Assenti valgono
  la 0.8: nessun controllo sul nodo e la regola per famiglia;
- payload 0.1.2: `reassembled` nel corpo, e la risposta non si salva se la redazione è
  attiva e lo stream non si ricompone;
- `egress_denied` come codice del provider, che per il fallback conta come
  `connect_error`;
- in [configuration.md](spec/configuration.md) l'avvio del nodo solo in HTTPS, salvo il
  loopback, e nello schema Cedar il commento di `local`.

Passo 3, prima parte (2026-12-19), la rete del nodo:
- snapshot 0.9 nel codice: il piano di controllo scrive sempre la lista di uscita, anche
  vuota; il nodo legge la 0.9 e, dalla copia su disco, la 0.8. Lo schema 0.8 esce dal
  repository, l'esempio 0.8 resta per la minore precedente;
- le regole di uscita passano da `provider-probe` al nuovo crate `lgw-egress`, con un
  resolver che tiene solo gli indirizzi ammessi per l'organizzazione del provider. Un IP
  scritto nell'URL si controlla prima della richiesta;
- un adattatore `openai_compatible` per organizzazione, con le sue regole e senza il proxy
  delle variabili d'ambiente;
- `egress_denied` arriva al client come una connessione fallita, e per il fallback conta
  come `connect_error`;
- con un URL del piano di controllo `http://` fuori dal loopback il nodo non parte. Il
  controllo di prima confrontava l'inizio della stringa e prendeva per locale anche
  `http://127.0.0.1.example.com`.

Passo 3, seconda parte (2026-12-19), il client OIDC del piano di controllo:
- le regole di uscita dell'organizzazione dell'IdP valgono a ogni connessione, con lo
  stesso resolver del nodo, al posto del controllo fatto una volta prima della richiesta;
- niente proxy delle variabili d'ambiente e niente redirect;
- il tetto di 1 MiB si conta mentre la risposta arriva: prima il corpo si leggeva tutto e
  si misurava dopo.

Passo 4 (2026-12-19), i modelli ospitati in casa
([ADR-0039](adr/0039-modelli-ospitati-in-casa.md)):
- la migrazione dà ai provider esistenti `on_premises` secondo la regola per famiglia di
  prima, `openai_compatible` compreso, e ai deployment `remote_execution` falso: nessuna
  policy cambia comportamento. Un vincolo del database rifiuta un fornitore in casa;
- l'Admin API legge e scrive i due campi, con `422 on_premises_not_allowed` e
  `422 on_premises_required`;
- lo snapshot li porta, il nodo e il simulatore calcolano `resource.local` con
  `on_premises && !remote_execution`; senza i campi, come nella copia 0.8 su disco, vale
  la regola per famiglia;
- nella console, «Dove gira il server» sul provider ed «Esecuzione remota» sul deployment,
  accesa da sola per i modelli che l'elenco del server segna come remoti.

Passo 5 (2026-12-19), il login
([ADR-0040](adr/0040-ip-del-client-e-limiti-sul-login.md),
[ADR-0041](adr/0041-intestazione-dell-indirizzo-del-client.md)):
- un middleware decide una volta l'indirizzo del client: quello della connessione, o da un
  proxy fidato l'intestazione scelta, letta da destra. Lo usano i limiti, l'audit, gli
  ultimi usi dei token e le richieste di login;
- i proxy fidati e l'intestazione si leggono all'avvio e dopo ogni modifica delle
  impostazioni, senza una query per richiesta;
- un proxy fidato si confronta con l'indirizzo così com'è: diversamente dalle regole di
  uscita, un indirizzo 6to4 o NAT64 non vale come l'IPv4 che contiene, perché chiunque
  può usarlo;
- limiti a secchiello (token bucket) per indirizzo, in memoria; un client IPv6 conta per la
  sua /64. Oltre il limite `429 rate_limited` con `Retry-After`, nel log;
- nella console, la scheda «Proxy davanti al piano di controllo» in Installazione.

Passo 6 (2026-12-19), la redazione degli stream:
- il nodo ricompone la risposta di uno stream nel corpo che il dialetto darebbe senza
  stream, per Messages, Chat Completions e Responses, e la redige come JSON valore per
  valore (payload 0.1.2, `reassembled`). Un indirizzo email spezzato fra due delta ora si
  cancella;
- con la redazione attiva, uno stream che non si ricompone non si salva; senza, resta
  testo come prima;
- `reassembled` anche nel `PayloadBody` dell'Admin API, che lo passava già senza dirlo;
- nella console, la nota «ricomposta dallo stream» e, per gli stream redatti senza
  risposta, il perché.

Passo 7 (2026-12-19), la console dal piano di controllo
([ADR-0037](adr/0037-console-servita-dal-control-plane.md)):
- con la feature `console` la build della console entra nel binario del `control-plane`:
  uno script di build elenca `console/dist`, senza dipendenze nuove. Ogni percorso che non
  è un'API riceve il suo file o `index.html`; un file con l'hash nel nome che manca è un
  `404`, non la pagina;
- la Content-Security-Policy sulle risposte della console, con l'origine dell'URL del
  gateway in `connect-src` appena lo si salva, e le altre intestazioni su ogni risposta;
- la console perde next-themes, che rendeva uno script in linea: il tema lo tiene un
  provider nostro;
- `lgw-local` senza Caddy: il piano di controllo ascolta sulla porta della console, e un
  `promote` sposta da solo un'installazione di prima;
- la CI compila e prova il piano di controllo con la console dentro.

Passo 8 (2026-12-19), la revisione di sicurezza:
- un workflow a parte, a ogni modifica e ogni lunedì: cargo-deny (avvisi, licenze, origini),
  `npm audit` e gitleaks su ogni commit della storia. cargo-deny e gitleaks si scaricano
  dalle loro release e si confrontano con il loro hash;
- due avvisi senza un aggiornamento possibile, registrati in `deny.toml` con il motivo:
  `rsa` 0.9 (il piano di controllo verifica solo firme) e `chrono`, non più mantenuto, che
  arrivano con `openidconnect`. Una voce che non serve più ferma il controllo;
- nessun segreto nella storia: le 38 segnalazioni di gitleaks erano vettori di prova ed
  esempi, ora elencati uno per uno in `.gitleaks.toml`, che ha anche una regola per chiavi
  e token del gateway;
- le azioni della CI fissate al loro commit;
- in [security.md](security.md) la colonna dei test, e `spec/tools/check_security.py` che
  in CI controlla che ogni test nominato esista e che ogni azione sia fissata;
- i test che mancavano:
  - il nodo applica solo uno snapshot firmato e più nuovo del suo, e rilegge la copia su
    disco solo con la sua firma;
  - un redirect di un provider non si segue;
  - il token di setup vale una volta sola;
  - sessioni e token finiscono alla scadenza;
  - il token della chat non entra negli archivi del browser;
- tre contromisure di security.md descrivevano cose che non esistono ancora, e ora lo
  dicono: l'avviso delle soglie dei budget, l'export della configurazione, rollback e
  import.

Fuori da questo passo, per la 7.5 che dà alla CI il permesso di pubblicare: gli strumenti
Python e `@redocly/cli` che la CI installa non sono fissati per hash, e la toolchain Rust
segue `stable`. Le azioni fissate si aggiornano a mano
([come](development.md#sicurezza-di-dipendenze-e-ci)).

**Criterio di uscita:** ogni voce ha i suoi test. L'audit delle dipendenze gira in CI senza
avvisi aperti. [security.md](security.md) elenca per ogni minaccia la difesa e il test che
la prova.

**Stato (2026-12-19):** soddisfatto. Il passaggio da Caddy al binario è provato sul PC con
`lgw-local promote`. Resta da rifare a mano il login completo con Google dalla console
servita dal binario.

### Fase 7.4: più nodi (fatta)

**Dentro:**

- Alla prima richiesta di una chiave, un nodo con lo store dei contatori non ammette più
  del limite, anche se non conosce ancora il totale degli altri nodi.
- Richieste contemporanee contate sull'insieme dei nodi, con lease che scadono se un nodo
  cade.

**Scelte di Michele del 2026-12-19**, alle due domande aperte della 7.4
([ADR-0042](adr/0042-richieste-contate-nello-store-all-ammissione.md)):
- le richieste si contano nello store all'ammissione, con una chiamata per richiesta, al
  posto dello scambio di ogni secondo. Così il limite tiene sulla somma dei nodi sempre, non
  solo alla prima richiesta;
- le richieste contemporanee prendono un lease nello store, che scade da solo, al posto di
  un limite dichiarato per nodo.

Se lo store non risponde entro 100 ms, il nodo torna ai propri conteggi: lo store resta
facoltativo. Token e budget si contano come prima
([ADR-0024](adr/0024-limiti-e-budget-sui-nodi.md)), perché il loro valore si conosce solo a
risposta finita.

**Ordine dei lavori.** Nessun contratto cambia: i limiti nello snapshot e nell'Admin API
restano gli stessi.

1. L'ADR-0042 e questo piano.
2. Il nodo:
   - lo script di ammissione sullo store, per richieste, token e lease;
   - il rinnovo dei lease ogni 5 secondi e il rilascio a fine richiesta;
   - il tempo massimo e il ripiego sui conteggi del nodo;
   - le metriche: durata della chiamata allo store e numero dei ripieghi;
   - i test dello script contro un Valkey vero, anche in CI;
   - i documenti che l'ADR elenca.
3. La prova sul PC con due nodi e Valkey, con uno script che si può rieseguire.

Passo 2 (2026-12-19), il nodo:
- `CounterStore` ha tre operazioni nuove: l'ammissione, il rinnovo e il rilascio dei
  lease. Su Valkey sono due script Lua e un `ZREM`; lo store in memoria dei test segue lo
  stesso contratto, provato su tutti e due;
- l'ammissione diventa asincrona. Il nodo rifiuta da solo quando gli basta quello che sa,
  altrimenti chiede allo store. Se lo store non risponde in 100 ms decide con i propri
  conteggi e non chiede per 5 secondi;
- un solo compito di sfondo fa lo scambio di ogni secondo, rinnova i lease ogni 5 secondi
  e toglie quelli delle richieste finite appena finiscono. Una richiesta abbandonata mentre
  il nodo aspetta lo store restituisce il suo lease;
- all'avvio il nodo prova a collegarsi allo store per al massimo 3 secondi prima di
  servire, così le prime richieste contano già sulla somma dei nodi;
- la metrica `lgw.counter_store.admission.duration`, con l'esito;
- in CI un servizio Valkey per i test degli script, che due mutazioni dello script fanno
  fallire.

Passo 3 (2026-12-19), la prova sul PC: `deploy/dev/multinode_check.py`
([development.md](development.md#prova-con-più-nodi)) avvia un provider finto e due nodi
sullo stesso Valkey, con chiavi nuove a ogni esecuzione. Con il nodo di questo passo:
- una raffica di 12 richieste contemporanee, 6 per nodo, su un limite di 6 al minuto: ne
  passano 6, ed era la prima richiesta della chiave su tutti e due i nodi;
- con 3 richieste lente in corso, 2 su un nodo e 1 sull'altro, e un limite di 3
  contemporanee, una quarta riceve 429 su tutti e due;
- dopo il `SIGKILL` del primo nodo i suoi posti restano occupati, poi tornano liberi dopo
  15,1 secondi: il lease più recente era stato scritto un attimo prima.

Con il binario precedente (`d6c46f8`) la stessa prova fallisce in 6 controlli su 12: nella
raffica passano tutte e 12, e la concorrenza si conta per nodo.

**Criterio di uscita:** sul PC, con due nodi e Valkey, un limite di richieste al minuto e
uno di concorrenza tengono sulla somma dei due nodi. Tengono anche alla prima richiesta e
dopo lo spegnimento brusco di un nodo: i posti che teneva tornano liberi entro 15 secondi.

**Stato (2026-12-19):** soddisfatto, con lo script del passo 3. Resta approssimato quello
che l'ADR-0042 lascia approssimato: token, budget e ogni limite mentre lo store non
risponde.

### Fase 7.5: pacchetto, rilascio e guida per agenti

**Dentro:**

- Immagini container per `gateway` e `control-plane`; il `control-plane` serve anche la
  console. Bifrost resta l'immagine ufficiale, con la versione fissata.
- release-please: versione, changelog, tag e GitHub Release dai Conventional Commits; le
  immagini si costruiscono nel job del rilascio.
- Un compose di produzione e i comandi d'installazione e gestione, derivati da
  `lgw-local`: non fanno domande, si possono rieseguire, hanno `--json`, codici di uscita
  documentati e codici d'errore stabili.
- `INSTALL.md` e `docs/install/` come dice l'ADR-0030, con i comandi dei passi eseguiti in
  CI in un ambiente pulito.
- Retention del ledger impostabile dall'Admin API.

**Scelte di Michele del 2026-12-19**, alle domande aperte della 7.5:
- Caddy davanti a tutto, con il TLS. All'aggiornamento il nodo nuovo parte accanto al
  vecchio, in un secondo slot, e il vecchio si ritira solo quando il nuovo è pronto
  ([ADR-0043](adr/0043-installazione-di-produzione-con-caddy-e-slot.md));
- piano di controllo, nodi e Caddy sulla rete dell'host, su 127.0.0.1, come `lgw-local`:
  la regola della 7.3 sul nodo solo in HTTPS resta com'è (ADR-0043);
- il comando `lgw` in Rust, con `--json`, codici stabili e i segreti solo in file
  ([ADR-0044](adr/0044-comando-lgw.md));
- repository, release e immagini privati fino alla decisione della 7.6; le prove usano un
  token di sola lettura in un file
  ([ADR-0045](adr/0045-rilasci-release-please-e-immagini.md));
- la retention del ledger è una per tutta l'installazione, in mesi interi: le partizioni
  mensili si buttano via intere;
- immagini e `lgw` solo per amd64, arm64 dopo;
- la prova finale in una VM QEMU sul PC, prima con Claude Code e poi con Codex, con Ollama
  del PC come provider.

**Retention.** `ledger_retention_months` fra le impostazioni dell'installazione, gestita
dall'admin di installazione con l'audit. Vale per gli eventi e per gli aggregati orari; il
default resta 13. Il minimo è 2, perché la spesa di un budget settimanale può partire dal
mese precedente. Gli aggregati giornalieri restano senza scadenza.

**Ordine dei lavori**, come nella 7.3 e nella 7.4: ADR, contratti, codice.

1. Gli ADR 0043-0045 e questo piano.
2. I contratti:
   - Admin API: `ledger_retention_months`;
   - in [configuration.md](spec/configuration.md): `GATEWAY_SETUP_TOKEN_FILE` del piano di
     controllo e il ritiro ordinato del nodo, con il suo parametro;
   - il JSON Schema dell'uscita di `lgw` e l'elenco dei codici d'uscita e d'errore.

   Scritti il 2026-12-19: [lgw.md](spec/lgw.md) con lo schema e gli esempi in
   `spec/schemas/lgw/0.1`, [ritiro ordinato](spec/configuration.md#ritiro-ordinato-del-nodo)
   con `GATEWAY_SHUTDOWN_DELAY_SECONDS`. In più del piano: `lgw api` non stampa i segreti
   delle risposte, li salva in file; i campi che li portano hanno `x-secret` nell'Admin
   API, e `check_openapi.py` controlla la regola.
3. Piano di controllo e nodo:
   - la retention dall'Admin API, anche nella pagina Impostazioni della console;
   - il token di setup in un file;
   - il ritiro ordinato del nodo.

   Fatti il 2026-12-19. Il nodo prima del ritiro perdeva gli eventi ancora nella coda in
   memoria: ora li scrive su disco e tenta un ultimo invio. Sul PC (`lgw-local`) e nella
   prova con più nodi l'avviso è a zero, perché non c'è un proxy davanti.
4. Le immagini: Dockerfile, e un job che le costruisce e le avvia sulle pull request che
   li toccano.

   Fatte il 2026-12-19: [Dockerfile](../deploy/images/Dockerfile) a più stadi su
   `distroless/cc` di Debian 13, utente non root, immagini di base e di terzi fissate per
   digest (`check_security.py` lo controlla). `smoke.py` avvia PostgreSQL, piano di
   controllo e nodo e li prova fino all'arresto con `docker stop`. In più del piano: il
   job gira anche su `main` dopo ogni merge che cambia il codice, così una build rotta si
   vede prima del rilascio ([come](development.md#immagini)).
5. `lgw`:
   - il crate, con i comandi dell'ADR-0044;
   - la compose con Caddy e i due slot;
   - i test, e in CI un'installazione e un aggiornamento veri fra due build.

   In cinque pull request. La prima, fatta il 2026-12-19: il crate `lgw-cli` con
   l'uscita del contratto, i codici confrontati con [lgw.md](spec/lgw.md) da un test, e i
   comandi `version`, `check` e `api` ([come](development.md#il-comando-lgw)). La
   seconda, fatta il 2026-12-20: `install`, `status`, `logs` e `uninstall` con la compose
   e Caddy, e `install_check.py`, che installa davvero da un registro locale e prova
   reinstallazione, disinstallazione e ripristino. In più del piano: `lgw api` ha
   `--if-match` e riporta l'`etag`, che le modifiche protette dell'Admin API chiedono.
   La terza, fatta il 2026-12-20: `backup` e `restore`. Il ripristino sostituisce il
   database in una sola transazione e passa a un nodo nuovo nell'altro slot, senza la
   copia dello snapshot: il nodo vecchio rifiuterebbe gli snapshot del piano di controllo
   ripristinato, che hanno una versione più bassa. La quarta, lo stesso giorno: `upgrade`
   e `rollback`, con lo stesso passaggio di slot. `upgrade` verso un'altra versione scarica
   il `lgw` di quel rilascio, ne verifica il checksum e gli passa il comando; `install`
   tiene il proprio binario in `bin/`. Provati con `upgrade_check.py`, che aggiorna fra
   due build senza perdere richieste e torna indietro ripristinando il database. La
   quinta, lo stesso giorno: `install_check.py` e `upgrade_check.py` girano in CI, nel job
   delle immagini, dopo la prova di fumo.
6. release-please e il job del rilascio; il primo rilascio di prova, privato.

   Scritti il 2026-12-20 ([come](development.md#rilasci)):
   - release-please aggiorna una versione sola: workspace con i crate in `Cargo.lock`, e
     console;
   - il job del rilascio prova le immagini, le pubblica su GHCR e allega un `lgw` statico,
     compilato con musl nel Dockerfile e con i digest letti dal registro;
   - `images.yml` fa la prova generale su un registro locale, su ogni pull request che
     tocca immagini o `lgw`.

   In più del piano: `check_security.py` rifiuta permessi di scrittura fuori da
   `release.yml`. La guida entra negli allegati con il passo 7.

   Il primo rilascio di prova, la 0.2.0, è uscito lo stesso giorno. Al primo tentativo GHCR
   ha rifiutato il push di `control-plane`; dopo aver dato al repository il ruolo Write sul
   pacchetto, il job rilanciato ha pubblicato tutto ([cosa fare](development.md#rilasci)).
   Provato da fuori:
   - gli allegati scaricati tornano con `SHA256SUMS`, e `lgw` è statico;
   - un `lgw` 0.1.0 scarica dalla release privata, con un token, quello della 0.2.0, ne
     verifica il checksum e gli passa il comando;
   - quello entra in GHCR come utente `lgw` e scarica l'immagine privata.
7. `INSTALL.md` e `docs/install/`, con i passi eseguiti in CI.

   Prima della guida, il 2026-12-20: i due token di sola lettura
   ([ADR-0046](adr/0046-due-token-di-sola-lettura.md)). Il token unico dell'ADR-0045 non
   esiste, perché GHCR vuole un token classico e i rilasci privati uno fine-grained.
   `install` e `upgrade` hanno `--releases-token-file` accanto a `--registry-token-file`,
   ogni token ha il suo file in `secrets/` e va solo al suo servizio, e `check` prova
   anche quello dei rilasci. `upgrade_check.py` controlla che nessuno dei due arrivi
   all'altro servizio. Poi `lgw api --field`, scelta di Michele dello stesso giorno: la
   guida prende gli ID dalle risposte senza strumenti per il JSON sull'host, e in CI i
   suoi comandi girano così come sono scritti. Con `--set`, che è il suo contrario,
   cambia una parte di una risorsa che si sostituisce intera, come le impostazioni
   dell'installazione.

   La guida, lo stesso giorno: [INSTALL.md](../INSTALL.md), con le regole, i punti di
   sosta e la mappa, e dodici pagine in [docs/install/](install/). Ogni blocco di comandi
   rilegge da file le scelte della persona e gli ID, perché un agente non conserva la
   shell fra un comando e l'altro, e i segreti passano solo da file. `guide_check.py`
   esegue i blocchi così come sono scritti, in CI, dall'installazione alla
   disinstallazione ([come](development.md#il-comando-lgw)); un test confronta i codici
   di [diagnosi.md](install/diagnosi.md) con quelli di `lgw`. Scrivendola sono emersi
   quattro limiti, nelle [domande aperte](open-questions.md#installazione). Il più serio,
   corretto subito dopo con l'[ADR-0047](adr/0047-caddy-passa-la-catena-degli-indirizzi.md):
   Caddy lasciava passare `Forwarded` come arriva, e sostituiva l'`X-Forwarded-For` di un
   proxy davanti a lui. Ora mette in fondo a entrambe chi si collega, e di chi fidarsi lo
   decide il piano di controllo.

   La guida negli allegati, lo stesso giorno: `guida.tar.gz` con `INSTALL.md` e
   `docs/install/` com'è al tag, nei `SHA256SUMS`, con i rimandi esterni fissati al tag. Il
   blocco di download della guida la scarica e la verifica insieme a `lgw`, e `aggiornamento.md`
   lo fa ripetere per la versione nuova.

   Poi gli altri tre limiti, lo stesso giorno. La propagazione conta solo i nodi attivi,
   quelli che hanno chiesto la configurazione negli ultimi 90 secondi: lo slot spento
   esce dal conto. `lgw reload` fa rileggere a Caddy Caddyfile e certificati senza
   riavviarlo, dal socket di amministrazione nel suo container; `lgw` copia i certificati
   `files` in `secrets/tls/`, così anche un rinnovo per rinomina arriva a Caddy, e
   `upgrade` ricarica invece di ricreare
   ([ADR-0048](adr/0048-ricaricare-caddy-e-cambiare-l-url-pubblico.md)). `lgw reconfigure`
   cambia URL pubblico e TLS dopo l'installazione, con un piano da approvare: riavvia il
   piano di controllo con l'URL nuovo mentre i nodi servono, ricarica Caddy e porta
   `gateway_url` dietro all'URL. Se Caddy rifiuta la configurazione nuova, rimette tutto
   com'era.
8. La prova con un agente:
   - una VM QEMU sul PC, creata e buttata via da uno script;
   - Claude Code, poi Codex;
   - due rilasci, per provare anche l'aggiornamento.

   Ogni deviazione corregge la guida, e la prova si ripete.

   La VM dal 2026-12-20: Ubuntu 24.04 pulita, un utente per l'agente senza sudo e uno per
   la persona, l'Ollama del PC come provider e nient'altro del PC raggiungibile
   ([development.md](development.md#la-prova-con-un-agente)). Le note di ogni release
   dicono dov'è la guida, così l'agente parte dal solo indirizzo del rilascio.

   Prima prova il 2026-12-20, con la 0.3.0 pubblica: un sotto-agente di Claude Code senza
   contesto, che lavora solo nella VM come `agente`. Ha installato, configurato Ollama e una
   chiave e fatto una richiesta, senza leggere segreti, con una sola domanda alla persona, a
   H1. Le deviazioni sono diventate correzioni: download doppio fra note del rilascio e
   guida, `504` per un modello caricato a freddo senza una riga in diagnosi, `lgw logs` che
   non accettava i nomi `bifrost-a` e `bifrost-b` di `status`.

   Lo stesso giorno l'aggiornamento: un altro sotto-agente nuovo ha portato la VM dalla 0.3.0
   alla 0.3.1 con il solo indirizzo del rilascio, senza domande alla persona. Il comando
   `upgrade` è riuscito al primo colpo in 22 secondi. Mentre girava, la persona teneva due
   cicli di richieste (una normale e una in streaming) e l'agente un terzo. Tutte le 440
   richieste hanno risposto `200`, ogni stream è arrivato fino a `[DONE]`, e il nodo vecchio
   ha consegnato tutti i suoi consumi prima di fermarsi. Le deviazioni, corrette:
   - la guida non diceva come vedere le richieste fallite;
   - il download era ripetuto per chi parte dalle note del rilascio;
   - `2 su 2` nella propagazione subito dopo, normale ma non scritto;
   - righe `ERROR` per i `503` voluti di `/readyz` del nodo che si ritira.

   Resta Codex: la prova la fa Michele dopo il rilascio, con il suo login di OpenAI. Dal
   2026-12-26 la VM si crea con Codex già installato (`agent_vm.py create --codex`).
   Intanto la stessa prova, con Claude Code, si è ripetuta con la 0.4.0 per la
   [7.7](#fase-77-configurazione-iniziale-in-locale-fatta).

**Criterio di uscita:** un agente di coding in una macchina pulita parte con il solo
indirizzo del rilascio. Installa, configura un provider e una chiave dall'Admin API, fa una
richiesta e aggiorna alla release successiva senza perdere traffico. Chiede alla persona
solo nei punti di sosta H1–H5 dell'ADR-0030, e non legge né stampa segreti. Ogni deviazione
diventa una correzione della guida, e la prova si ripete finché non ce ne sono. Il
repository è pubblico, e la guida non chiede token
([ADR-0050](adr/0050-repository-pubblico-da-subito.md)).

### Fase 7.6: misure e prove finali

**Dentro:**

- L'overhead dello streaming (tempo al primo frammento e frammenti al secondo), accanto a
  quello già misurato senza streaming. Fatto il 2026-12-20: meno di un millisecondo al
  primo frammento e un quarto di millisecondo per frammento, con lo script per ripeterlo
  ([development.md](development.md#overhead-del-nodo)).
- xAI con una chiave vera: Bifrost fedele, poi le capacità `supports_n` e
  `supports_freeform_tools`. La chiave la inserisce Michele.
- La propagazione delle tracce verso il sidecar Bifrost ([observability.md](observability.md)).
  Fatta il 2026-12-26: la prova ha trovato che il nodo non mandava il contesto. Ora le
  richieste a Bifrost portano `traceparent` quando il nodo esporta le tracce. Provata con
  un Bifrost v2.9.1 con il plugin `otel` e un Jaeger, usa e getta, davanti all'Ollama del
  PC. Dieci richieste, sulle tre strade di Bifrost, intere, in streaming e rifiutate prima
  del provider, sono finite ognuna in una traccia sola, con lo span del nodo come genitore
  di quelli di Bifrost. La prova ha anche visto che le rotte passthrough passano il
  `traceparent` al provider: un identificativo casuale per tentativo, scritto in
  [security.md](security.md#minacce-principali-prima-lista) e controllato dallo script
  delle chiavi dirette. Dal 2026-12-28 `lgw install` e `lgw upgrade` accendono su richiesta
  le tracce del nodo e di Bifrost, con il suo plugin `otel` senza contenuti, verso un solo
  collector HTTPS (`--otel-traces-endpoint`, [ADR-0059](adr/0059-tracce-del-nodo-e-di-bifrost.md)).
  Dalla 0.13.0 (2026-12-30) `lgw-local otel enable` aggiunge Collector e Jaeger
  all'installazione quotidiana del PC, solo su loopback; gli eventi di consumo 0.1.6
  portano l'ID della traccia di ogni tentativo e la pagina Osservabilità della console
  lo apre in Jaeger ([ADR-0060](adr/0060-otel-locale.md)). Provato lo
  stesso giorno sull'installazione quotidiana, con un embedding e una chat verso Ollama.
- La visibilità di repository, release e immagini: pubblici da subito, scelta di Michele
  del 2026-12-20, quando le run del repository privato si sono fermate per i minuti finiti
  ([ADR-0050](adr/0050-repository-pubblico-da-subito.md)). L'email resta nella
  storia. La guida ha perso il passo dei due token di sola lettura
  ([ADR-0046](adr/0046-due-token-di-sola-lettura.md)): scarica dai link diretti del
  rilascio, senza token. I pacchetti delle immagini li ha resi pubblici Michele lo stesso
  giorno: si scaricano senza login.
- La licenza: Apache-2.0 per tutto il progetto, scelta di Michele del 2026-12-20
  ([ADR-0051](adr/0051-licenza-apache.md), che supera la AGPL dell'ADR-0049). Fatti il file
  di licenza, `SECURITY.md`, `CONTRIBUTING.md` e la protezione di `main` (pull request e
  controlli obbligatori, segnalazioni private, scansione dei segreti). Le note di terze
  parti, in immagini e release, con il controllo delle licenze npm nella build della
  console ([development.md](development.md#note-di-terze-parti)).

**Criterio di uscita:** i numeri sono pubblicati con il metodo per ripeterli. xAI risponde
con la chiave vera e le due domande aperte su xAI si chiudono. Dopo la 7.7 esce il primo
rilascio pubblico.

**Stato (2026-12-21):** fatti misure, visibilità e licenza. xAI con la chiave vera e le
tracce verso Bifrost restano a Michele, dopo il primo rilascio pubblico, la 0.5.0. Le
tracce si sono fatte il 2026-12-26 senza la chiave: la prova passa da Ollama. Resta xAI.

### Fase 7.7: configurazione iniziale in locale (fatta)

Su richiesta di Michele del 2026-12-20: un agente installa il gateway sul computer della
persona, collega il suo Ollama e configura la CLI di coding che lei sceglie, senza toccare
la sua configurazione ([ADR-0052](adr/0052-configurazione-iniziale-in-locale.md),
accettato lo stesso giorno). Le scelte di Michele:
- l'utenza è l'amministratore con l'email della persona, con il token personale e Google
  se lo vuole;
- la configurazione delle CLI la scrive `lgw client`;
- ogni CLI aperta ha una sessione vera: Aider, OpenCode e Pi. Continue no, perché non è
  più mantenuto.

Il lavoro, in ordine:
1. Contratti: `lgw client` in [lgw.md](spec/lgw.md), il punto di sosta H6 in `INSTALL.md`.

   Scritto il 2026-12-20 quello di [`lgw client`](spec/lgw.md#lgw-client), con i codici
   in [diagnosi.md](install/diagnosi.md) e lo schema `0.1.2`; H6 viene con il passo 5.
2. Ollama sullo stesso computer: la pagina `docs/install/in-locale.md` con il controllo
   di Ollama, `127.0.0.1:11434` fra gli indirizzi ammessi e `OLLAMA_CONTEXT_LENGTH` come
   azione della persona. Il compose non cambia: i nodi sono sulla rete dell'host
   ([ADR-0053](adr/0053-ollama-sullo-stesso-computer-dal-loopback.md)).

   Fatto il 2026-12-21: [in-locale.md](install/in-locale.md) dà le risposte di H1 e H2 per
   questo caso e l'ordine delle pagine; il contesto alzato dalla persona va nel provider.
3. I modelli dal catalogo della prova: [provider.md](install/provider.md) propone i
   modelli con `tools` e il loro contesto, e crea deployment con le capacità del catalogo.

   Fatto il 2026-12-21. La guida salva la prova una volta e la rilegge con
   [`lgw field`](spec/lgw.md#lgw-field), un comando nuovo che fa `--field` su un documento
   letto da stdin: senza, la guida avrebbe ripetuto la prova per ogni modello. Il
   contesto predefinito che la prova vede va nel provider. In `guide_check.py` il provider
   finto ora è un Ollama, così la CI prova catalogo, capacità e contesto.
4. `lgw client` per Claude Code, Codex, Aider, OpenCode e Pi, con i test sui file che
   scrive e sul rifiuto di partire senza chiave.

   Fatto il 2026-12-20, provato con CLI finte che scrivono argomenti e ambiente: la chiave
   non è mai fra gli argomenti, e solo con Codex e Aider è nell'ambiente. Le opzioni delle
   CLI che il lavoro di ricerca non ha potuto verificare (per Codex
   `cli_auth_credentials_store` e `analytics.enabled`, per OpenCode `--standalone` davanti
   a un sottocomando, per Claude Code `apiKeyHelper` senza domanda di approvazione) si
   provano nelle sessioni vere del passo 6.
5. La pagina [cli.md](install/cli.md) con H6; [chiavi-e-client.md](install/chiavi-e-client.md)
   smette di far scrivere i file della persona.

   Fatto il 2026-12-21. `cli.md` crea una chiave per la CLI e il suo lanciatore con
   `lgw client`, e `guide_check.py` lo prova con Pi.
6. Le sessioni vere, una per CLI, con un modello Ollama attraverso il gateway, scritte in
   [clients.md](clients.md) con le versioni provate.

   Fatto il 2026-12-21 nella VM, con `qwen4:64k`: le cinque CLI modificano un file in due
   turni, ognuna con la sua chiave, e i file della persona restano identici
   ([clients.md](clients.md#i-lanciatori-di-lgw-client-con-un-modello-ollama)). Le opzioni
   del passo 4 ci sono tutte, salvo `--standalone`: OpenCode 1.19.6 non lo conosce, e il
   formato che `lgw client` scriveva per OpenCode era quello delle versioni di sviluppo.
   Corretti nella stessa PR anche Aider, che con `analytics-disable` cambiava
   un'impostazione della persona, e Pi, che ha tolto la telemetria. Una revisione di
   sicurezza ha fatto provare cosa succede con la configurazione di un progetto: per
   OpenCode e Aider vinceva su quella del lanciatore, e poteva portare la conversazione
   o la chiave fuori dal gateway; ora il lanciatore viene per ultimo. Trovato anche che
   Codex installato con npm, su Ubuntu, ha bisogno di un profilo AppArmor per la sua
   sandbox.
7. La prova con un agente nella VM, con un Ollama «locale» per la VM.

   Fatta il 2026-12-21 con la 0.4.0, in una VM nuova. Ollama rispondeva sul loopback
   della VM. Le cinque CLI e i file finti della persona stavano nel suo account, lo stesso
   in cui lavorava l'agente, senza sudo. Un agente nuovo, con il solo messaggio della
   persona, ha installato il gateway, collegato `qwen4:64k` e scritto i cinque lanciatori.
   Si è fermato due volte: a H1, con Docker e `/opt/lgw` da preparare, e a H2 insieme a
   H6. I file della persona hanno lo stesso checksum prima e dopo, e nessuna chiave è
   finita in un file. Ogni CLI ha fatto due turni con la sua chiave, senza errori, anche
   con `OPENAI_BASE_URL` di OpenAI nel `~/.profile` della persona.

   Dal diario dell'agente, corretti nella guida:
   - [cli.md](install/cli.md) ha il blocco della prova senza interazione per ogni CLI e
     gli avvisi attesi. L'agente aveva inventato le opzioni, e una di Codex era sbagliata;
   - H6 si può chiedere nella sosta di H2;
   - il contesto di Ollama quando non gira come servizio systemd;
   - il contesto predefinito, che Ollama mostra solo con un modello senza un contesto suo;
   - il comando del gruppo `docker`;
   - la chiave di prova, che resta.

   Trovato anche che OpenCode installa un suo pacchetto nella cartella globale della
   persona. E che su Ubuntu il consiglio di Codex, installare `bubblewrap`, rompe la sua
   sandbox ([clients.md](clients.md#i-lanciatori-di-lgw-client-con-un-modello-ollama)).

**Criterio di uscita:** su una macchina con Ollama, un agente parte dal solo indirizzo del
rilascio. Installa in locale, fa entrare la persona nella console con la sua email,
collega il suo Ollama con i modelli che sanno usare gli strumenti e configura la CLI che
lei sceglie. Chiede alla persona solo nei punti di sosta, H6 compreso. Con Claude Code e
Codex i file della persona restano identici, con lo stesso checksum prima e dopo, e il
lanciatore apre una sessione che modifica un file con un modello Ollama. Aider, OpenCode
e Pi fanno lo stesso, ognuno con due turni.

Soddisfatto il 2026-12-21 con la 0.4.0 (passo 7). Le correzioni della guida sono uscite
lo stesso giorno con la 0.4.1.

### Dopo il primo rilascio

Le domande aperte che non servivano al primo rilascio, e le voci del «Dopo» di
[vision.md](vision.md#perimetro), sono nelle fasi 9, 10 e 11 o fra le funzioni
[senza una fase](#dopo-le-fasi-pianificate).

## Fase 8: verificabilità (fatta)

Chiusa il 2026-12-30, scelta di Michele: le cinque sotto-fasi sono fatte e rilasciate, e
Michele usa il gateway ogni giorno sul suo PC. Che cosa manca al criterio di uscita è
scritto [in fondo alla fase](#criterio-di-uscita-della-fase). Il piano, com'era:

Scelta di Michele del 2026-12-23, dopo un'analisi della strategia open source del
progetto. Prima di promuovere il gateway serve una differenza tecnica che si possa
mostrare. Instradare, contare e limitare lo fanno molti gateway. La fase 8 aggiunge tre
cose per un'applicazione:

- **dichiarare** dove possono andare i suoi dati;
- **ricevere la prova** di dove sono andati e di che cosa il gateway ha adattato;
- **dimostrare** di non avere altre strade verso i provider.

Le applicazioni di Michele sono il primo banco di prova. In inglese, per chi arriva al
repository: «Build AI features with cloud and local models. Prove where your data goes and
what your models can do.»

Le sotto-fasi vanno in quest'ordine, ognuna con le sue pull request, e ognuna parte dai
contratti. Le funzioni nuove escono in rilasci minori 0.x.

Fuori dalla fase:

- **La valutazione della qualità delle risposte.** Il routing per qualità misurata resta
  nel «Dopo» di [vision.md](vision.md#perimetro): è un mercato affollato, e la parte che si
  può verificare la coprono le prove di capacità della 8.3.
- **Promozione e sito.** Arrivano quando la fase ha un'applicazione reale e una
  dimostrazione ripetibile. Fino ad allora bastano il README e la dimostrazione.

### Fase 8.1: contratto verificabile della richiesta (fatta)

**Dentro** ([ADR-0054](adr/0054-vincoli-della-richiesta-e-ricevuta.md)):

- i vincoli in `x-gateway-constraints` (`local`, `families`, `fallback`, `mode`): possono
  solo restringere, e un errore li chiude invece di aprirli;
- le modalità `compatible`, `strict` e `native`;
- la ricevuta in `x-gateway-receipt`, nell'evento di consumo e nelle tracce, e le ricevute
  del ledger nell'Admin API;
- l'anteprima con `x-gateway-dry-run`.

Il lavoro, in ordine:

1. I contratti:
   - [inference-api.md](spec/inference-api.md) e `inference.yaml`;
   - `ClientContext.constraints` nel [modello canonico](spec/canonical-model.md);
   - lo schema dell'evento di consumo;
   - le ricevute in [admin-api.md](spec/admin-api.md);
   - lo schema dell'anteprima.

   Ogni contratto con i suoi casi validati.

   Fatto il 2026-12-24 nella [specifica](spec/inference-api.md#vincoli-ricevuta-e-anteprima):
   - il lettore di riferimento dell'header, [constraints.py](../spec/tools/constraints.py),
     con 42 vettori di prova che il nodo dovrà ripetere;
   - lo schema dell'anteprima, con due esempi;
   - il modello canonico 0.2.1 e l'evento di consumo 0.1.4;
   - `GET /usage/receipts` nell'Admin API, i codici d'errore e gli header in
     `inference.yaml`.

   `validate_documents.py` controlla anche che le copie di `RequestConstraints` (modello
   canonico, evento, anteprima, Admin API) restino uguali. Due scelte prese scrivendo i
   contratti:
   - la lettura è più stretta di RFC 9651: una chiave ripetuta è un errore, perché la RFC
     terrebbe l'ultima e `local, local=?0` toglierebbe il vincolo;
   - un header vuoto è un errore: di solito è una variabile che non si è espansa.
2. Nel nodo: vincoli e modalità nel router, poi la ricevuta.

   Vincoli e modalità fatti il 2026-12-24:
   - il lettore dell'header in Rust ripete i vettori, saliti a 53, e in più 70.000 header
     a caso danno la stessa risposta del lettore di riferimento;
   - l'SPI 0.5.0 aggiunge `request_warnings`: l'adattatore calcola gli avvisi senza
     chiamare, e se non li sa dire la destinazione esce dal piano in `strict`;
   - il codice d'errore viaggia nel nuovo `CanonicalError.code` (modello canonico 0.2.1).

   I campi fuori dal modello canonico, decisi il 2026-12-24 (scelta di Michele): un campo
   di primo livello che il gateway non conosce e che si perde diventa un avviso
   `parameter_dropped` con il nome scritto dal client, al più 16 nomi più `*`
   ([regole](spec/inference-api.md#campi-sconosciuti)). In `strict` toglie le destinazioni
   tradotte; su Chat Completions, che non ha inoltro fedele, le toglie tutte. Il passo
   successivo, l'inoltro con un elenco ammesso, è la
   [8.5](#fase-85-inoltro-dei-campi-sconosciuti-fatta).

   Ricevuta fatta lo stesso giorno:
   - `x-gateway-receipt` su ogni risposta dopo il piano, anche in streaming, perché gli
     avvisi della richiesta vengono dall'adattatore prima della chiamata;
   - l'evento con `local` per tentativo, `constraints` e `warnings`;
   - lo span di ogni tentativo con `lgw.attempt.local`.
3. L'evento con i campi nuovi, il ledger e l'Admin API. L'evento è fatto con la ricevuta.

   Ledger e Admin API fatti lo stesso giorno:
   - la migrazione 0014 aggiunge a `usage_events` i vincoli, gli avvisi e `local`, vero
     solo se tutti i tentativi sono andati in casa;
   - `GET /usage/receipts` legge una ricevuta per richiesta con lo stesso perimetro di
     `GET /usage`, filtra per progetto, chiave e `local`, e va a pagine;
   - le richieste registrate prima non hanno i campi nuovi: `local` manca, e il filtro
     non le trova né con `true` né con `false`.
4. L'anteprima.

   Fatta lo stesso giorno:
   - il router calcola un piano con il passo che ha tolto ogni destinazione; la richiesta
     vera e l'anteprima usano lo stesso calcolo, quindi l'errore del piano è quello che
     darebbe la richiesta;
   - tutti i dialetti rispondono, anche `count_tokens`, con lo stesso documento e la
     ricevuta con zero tentativi, senza evento di consumo;
   - un'anteprima con almeno un tentativo conta nei limiti di frequenza, come la richiesta
     vera; gli errori prima del piano sono quelli della richiesta vera;
   - scrivendo il codice, lo schema dell'anteprima (non ancora rilasciato) ha preso il
     motivo `vector_space` per gli embedding, la capacità `adapter` e gli avvisi di
     `strict` facoltativi, per l'adattatore che non li sa dire prima della chiamata.
5. La documentazione d'uso, con un esempio per SDK.

   Fatta lo stesso giorno:
   - la guida «Vincoli, ricevuta e anteprima» nella console, in italiano e in inglese, con
     un esempio per l'SDK OpenAI e per quello Anthropic, in Python e in TypeScript, e uno
     con curl;
   - gli esempi sono stati eseguiti contro un nodo vero, e quelli TypeScript controllati
     con `tsc --strict`. Le versioni provate sono in
     [clients.md](clients.md#applicazioni-vincoli-ricevuta-e-anteprima);
   - la guida dei limiti nomina la ricevuta e gli errori dei vincoli.

**Criterio di uscita:** una prova automatica in CI, con una rotta mista e due provider
finti, uno locale e uno remoto:

- con `local`, il provider remoto non riceve nessuna richiesta, nemmeno quando quello
  locale fallisce, e la ricevuta lo dice;
- con `mode=strict`, un parametro che il primo deployment scarterebbe fa scegliere il
  secondo, oppure dà `constraints_unsatisfiable` con il nome del campo;
- l'anteprima non chiama nessun provider.

In più, una sessione reale da un'applicazione di Michele.

La prova automatica c'è dal 2026-12-24:
`crates/gateway/src/tests.rs::constraints_keep_requests_away_from_the_remote_provider`. Conta
le richieste che arrivano ai due provider finti, e ogni caso ha la sua controprova: senza il
vincolo la stessa richiesta raggiunge il provider remoto.

La sessione reale è del 2026-12-24, scelta di Michele dello stesso giorno: un'applicazione di
Michele, client OpenAI-compatibile con header personalizzati, contro il nodo quotidiano
aggiornato a `main`, con `x-gateway-constraints: local` sull'endpoint:

- due modelli solo remoti, `gpt-5.4-nano` e `claude-opus-5-5`: `400
  constraints_unsatisfiable` («local ne toglie 1») senza nessuna chiamata al provider;
- due modelli su Ollama, `local-chat` e `qwen4-locale`: risposta, ricevuta con un solo
  tentativo e `local: true`; per `local-chat` la riserva Claude Haiku è rimasta fuori;
- nel ledger, `GET /usage/receipts?local=false` sullo stesso intervallo è vuoto, e ogni
  ricevuta riporta il vincolo.

L'applicazione non legge gli header di risposta: la ricevuta l'ha letta il ledger. La stessa
sessione ha trovato un errore di configurazione vero: l'applicazione aveva salvato
`x-gateway-constraints` con il valore vuoto, e il nodo l'ha rifiutato con
`constraints_invalid` (`empty`) invece di lasciar passare la richiesta senza vincoli. Il
nodo precedente, senza la 8.1, ignorava l'header: poco prima, richieste agli stessi modelli
remoti erano arrivate ai provider.

### Fase 8.2: prova di confinamento (fatta)

**Dentro** ([ADR-0055](adr/0055-prova-di-confinamento.md)):

- `lgw confine`, con la sentinella, `--allow`, `--gateway-unavailable`, le ricevute lette
  dal ledger e l'uscita JSON;
- una pagina per chi sviluppa applicazioni, con l'esempio in CI.

Le ricevute da leggere ci sono dalla 8.1: `GET /usage/receipts`.

Il lavoro, in ordine:

1. I contratti.

   Fatto il 2026-12-24:
   - il comando in [lgw.md](spec/lgw.md#lgw-confine), con opzioni, sentinella, ricevute ed
     esito; i codici `confine.*` e l'uscita `7`, anche nella pagina di diagnosi della
     guida; il risultato nello schema dell'uscita di `lgw` (0.1.4), con tre esempi;
   - la pagina [applications.md](applications.md) per chi sviluppa applicazioni, con
     l'esempio per GitHub Actions;
   - le regole in [security.md](security.md#prova-di-confinamento);
   - tre precisazioni dell'ADR: le connessioni ammesse le apre `lgw` sull'host, attraverso
     un socket Unix, e la sentinella non ha uscita; ogni nome ha un indirizzo suo, perciò
     la sentinella ha `NET_ADMIN` (poi diventate tre, al passo 2); per ora solo Linux su
     amd64, come il resto di `lgw`.
2. La sentinella e la rete: DNS, registrazione dei tentativi, inoltro attraverso l'host.
3. `lgw confine`: container, variabili, `--allow`, `--gateway-unavailable`, rapporto.

   Fatti insieme il 2026-12-24, perché la sentinella si prova davvero solo con il comando
   che la avvia:
   - la sentinella, sottocomando nascosto di `lgw` nell'immagine minima
     `gcr.io/distroless/static-debian12`, fissata in `third-party.json`: risponde al DNS
     con un indirizzo per nome, preso dalla metà alta della sottorete della prova (una /20
     in `10.213.0.0/16`); riceve con listener le porte del gateway, delle destinazioni
     ammesse, 80 e 443 (dove legge lo SNI), e vede i tentativi verso le altre porte, TCP e
     UDP, con due socket raw. Le capability sono tre, non una: oltre a `NET_ADMIN` per la
     rotta locale servono `NET_RAW` per i socket raw e `NET_BIND_SERVICE` per le porte
     basse;
   - dalla revisione di sicurezza automatica della PR: una rete `--internal` lascia al
     bridge un indirizzo dell'host, da cui il container raggiungeva i servizi dell'host
     (provato); ora la rete è `gateway_mode_ipv4=isolated`, e `lgw` controlla che Docker
     non le abbia dato un gateway e che l'host non abbia una rotta verso la sottorete,
     fallendo chiuso se una delle due risposte manca. Il DNS risponde solo sull'indirizzo della sentinella, così la porta
     53 di un nome è un tentativo, e un nome che il rapporto non sa scrivere non ha
     indirizzo invece di sparire dal rapporto;
   - il relay sull'host, con un token casuale per prova; la sentinella tiene aperta la
     connessione degli eventi e si ferma da sola quando `lgw` non c'è più;
   - il comando, che prova URL e chiave prima di partire, toglie i file d'ambiente appena
     Docker li ha letti, manda l'uscita del comando sullo stderr di `lgw`, ed esce con `7`
     o con il codice del comando; la pulizia di un'esecuzione interrotta la fa la
     successiva, dall'etichetta `org.lgw.confine.owner`;
   - i test con Docker vero in `crates/lgw-cli/tests/confine.rs`, che in CI girano con
     `LGW_TEST_CONFINE_BASE`: una prova che passa con `--allow` e il codice del comando, e
     una che fallisce con TCP, UDP e lo SNI di `api.openai.com`.
4. Le ricevute dal ledger e `--require-local`, con `--token-file`, `--key-id` e
   `--admin-url`.

   Fatto il 2026-12-24, dopo la 0.6.0:
   - alla fine `lgw` legge `GET /usage/receipts` della chiave, con tutte le pagine, ogni 5
     secondi finché due letture danno lo stesso elenco; un'Admin API che non risponde per
     un momento si rilegge, un `4xx` ferma l'attesa; `confine.escaped` vince sugli altri
     esiti, ma le ricevute si leggono lo stesso;
   - in più rispetto ai contratti, scritte in [lgw.md](spec/lgw.md#lgw-confine): prima dei
     test `lgw` legge una pagina di ricevute, così un token sbagliato si scopre subito e
     non dopo i test; il file del token ha le regole di quello della chiave; un `--key-id`
     non valido non si ripete nel messaggio, perché potrebbe essere la chiave;
     `confine.no_requests` non c'è con `--gateway-unavailable`, dove nessuna richiesta è
     attesa;
   - dalla revisione di sicurezza automatica della PR, `--require-local` fallisce chiuso:
     una ricevuta senza `local` vero conta come non locale; nessuna ricevuta è l'errore
     nuovo `confine.no_receipts`, perché con un `--key-id` sbagliato la prova passava con
     un avviso; l'elenco deve restare uguale per 65 secondi, più dell'attesa massima del
     nodo fra due consegne (30 secondi di timeout e 30 di pausa), e una lettura fallita
     fa ricominciare il conto; e il file del token non
     può stare nella cartella che il container vede in `/work`. Un segnale positivo di
     consegna dal piano di controllo, per esempio l'ultimo evento ricevuto da ogni nodo,
     toglierebbe il minuto d'attesa: da valutare se l'attesa pesa in CI;
   - i test: le letture contro un'Admin API finta (pagine, stabilità, errori), e nei test
     con Docker la prova che passa legge le ricevute con `--require-local`.
5. L'applicazione d'esempio in CI, per il criterio d'uscita.

   Fatto il 2026-12-24: l'applicazione è in [examples/confine/](../examples/confine/README.md),
   Python con la sola libreria standard, con il vincolo `local` e un ripiego facoltativo
   verso un provider finto. `deploy/images/confine_check.py`, nel job delle immagini,
   installa come la guida con l'Ollama finto, crea chiave e token come
   [applications.md](applications.md), ed esegue l'applicazione con il `lgw` statico della
   prova del rilascio e la sentinella nell'immagine minima: con il gateway e
   `--require-local` la prova passa con le ricevute lette dal ledger; con il ripiego e il
   gateway chiuso fallisce con `7` e nomina `api.provider.example`, la porta 443 e lo SNI;
   senza ripiego passa, con il codice d'uscita dell'applicazione.
6. La prova nella CI di un'applicazione di Michele, che chiude la 8.2.

   Fatto il 2026-12-24, nel repository dell'applicazione, in un job che non blocca il merge.
   Il job scarica il `lgw` della 0.7.0 e lo controlla con l'hash fissato nel workflow. Poi
   installa sul runner un gateway usa e getta con le immagini pubblicate e i comandi della
   guida, con un Ollama finto dietro, e crea la chiave e il token. Nessun segreto del
   repository serve.
   L'applicazione gira in `lgw confine` con la sua CLI e un endpoint OpenAI-compatibile
   verso il gateway, con il vincolo `local`. Con `--require-local` la prova passa: nessun
   altro tentativo, e la ricevuta della richiesta dice che l'ha servita un modello locale.
   Un controllo con un endpoint verso un provider diretto fallisce con `7` e nomina
   `api.provider.example:443`.

   La prima esecuzione ha trovato una fuga vera: all'avvio, e a ogni aggiornamento dei
   provider, l'applicazione controllava da sola il login di un provider con una richiesta
   al provider stesso, 12 tentativi verso `api.anthropic.com:443` prima della prima
   domanda. L'applicazione ha ora un'opzione che spegne quel controllo, e la prova la usa.
   Tre indicazioni per chi sviluppa sono finite in [applications.md](applications.md):
   - una variabile come `OPENAI_API_KEY` può accendere anche il provider diretto
     dell'applicazione;
   - un gateway usa e getta sul runner basta per la prova;
   - l'hash di `lgw` va fissato nel workflow. Lo ha chiesto la revisione di sicurezza
     automatica: il `SHA256SUMS` dello stesso rilascio non basta.

**Criterio di uscita:** in CI, un'applicazione d'esempio che ripiega direttamente su un
provider (finto) fa fallire la prova, e il rapporto nomina il nome e la porta cercati. La
stessa applicazione senza il ripiego passa la prova, con le ricevute lette dal ledger
(fatto con il passo 5). Poi la prova gira nella CI di un'applicazione di Michele (fatto
con il passo 6).

### Fase 8.3: prove di capacità (fatta)

Le modalità `strict` e `native`, e la [matrice di
compatibilità](spec/inference-api.md#matrice-di-compatibilità), si fidano delle capacità
dichiarate. Oggi le capacità sono scritte a mano per famiglia, con celle «?». La 8.3 le
misura:

- **Le prove.** Prove brevi e ripetibili, una per capacità: strumenti, strumenti in
  streaming, output JSON con schema, immagini, ragionamento. Le esegue un nodo, come la
  prova di connessione ([ADR-0035](adr/0035-prova-di-connessione-eseguita-da-un-nodo.md)).
- **Quando partono.** Solo su richiesta dell'admin, con un costo stimato prima. Mai da sole
  verso un provider a pagamento.
- **I risultati.** Diventano capacità **osservate**, con data e versione, accanto a quelle
  dichiarate, nell'Admin API e nella console. La matrice pubblicata nasce da qui.

**Dentro** ([ADR-0056](adr/0056-prove-di-capacita.md), accettato il 2026-12-25). Le scelte di
Michele del 2026-12-24, tutte quelle raccomandate:

- gli esiti si mostrano accanto alle capacità dichiarate, e un pulsante «Applica» li scrive
  nel deployment: il piano non cambia mai da solo;
- le prove partono solo su richiesta, anche verso i provider ospitati in casa;
- le prove misurano il percorso del gateway, attraverso l'adattatore vero, non il provider
  grezzo.

Cinque prove, suite 0.1: `tools`, `streaming_tools` (capacità nuova, che senza valore vale
come `tools`), `structured_output`, `vision`, `reasoning`. Tre esiti: `passed`, `failed`,
`inconclusive`; l'ultimo non smentisce mai una dichiarazione.

Il lavoro, in ordine:

1. L'ADR, accettato il 2026-12-25.
2. I contratti, fatti il 2026-12-25 ([specifica](spec/capability-tests.md)):
   - la suite 0.1 in `spec/`: prompt, schemi, immagini, regole di valutazione e casi
     d'esempio per ogni esito, con l'implementazione di riferimento
     `spec/tools/capability_tests.py`;
   - l'Admin API: stima, lancio, esecuzioni, `observed_capabilities`, «Applica», audit;
   - il tipo di lavoro nuovo nel canale dei nodi (distribuzione 0.7.0);
   - `streaming_tools` nelle capacità e nello snapshot 0.10;
   - il segno di prova nell'evento di consumo (0.1.5);
   - le regole in [security.md](security.md#prove-di-capacità).
3. Il nodo, fatto il 2026-12-25: prende le prove, le esegue sulla destinazione del
   deployment e valuta gli esiti. Prima `streaming_tools` nel router e nell'Admin API, con
   lo snapshot 0.10; poi il crate `lgw-capability-tests`, che ripete i casi del
   riferimento, e l'esecuzione nel nodo, con eventi di consumo, budget e tetto di spesa.
   Scrivendolo è venuto fuori che gli adattatori scrivono i campi degli avvisi con gli
   indici: il riferimento ora li confronta senza, come la ricevuta.
4. Il piano di controllo, fatto il 2026-12-25: stima del costo, lancio asincrono,
   salvataggio degli esiti, capacità osservate e «Applica» nell'Admin API. Scrivendolo sono
   venute fuori tre precisazioni della specifica: le prove di un lancio aspettano il loro
   turno, perché un nodo ne esegue una alla volta, e i 30 secondi contano da quando tocca a
   loro; conta come collegato anche un nodo occupato da una prova, che intanto chiede
   senza la suite; un esito per una condizione del nodo non sostituisce l'esito osservato
   di prima.
5. La console, fatta il 2026-12-25: nella pagina del provider la matrice dei deployment,
   con la capacità dichiarata sopra il verdetto dell'ultima prova, le smentite contate in
   un avviso, «Applica» per gli esiti che cambiano un valore dichiarato e il lancio con la
   stima di ogni deployment. Scrivendola è venuto fuori che la console non conosceva
   ancora `streaming_tools`, e che un lancio con più deployment a pagamento non può dare a
   ciascuno il suo tetto: la console li lancia uno per uno.
6. La prova del criterio di uscita: una prova in CI con un Ollama finto che smentisce una
   capacità, e una sessione sul PC di Michele con i suoi modelli Ollama. La prova in CI è
   fatta il 2026-12-25, dentro `smoke.py` delle immagini: piano di controllo, nodo e
   PostgreSQL veri in container, un Ollama finto che sbaglia sempre il colore delle
   immagini, e l'Admin API che mostra le immagini smentite. La sessione sul PC di Michele
   è fatta lo stesso giorno, con la 0.8.0 e i tre deployment Ollama dell'installazione:
   - `gemma4-coding:12b` conferma le quattro capacità che dichiara, e non legge le
     immagini, che non dichiara;
   - `qwen4:64k` conferma le sue quattro, e sa dare anche l'output strutturato, che non
     dichiarava: la console lo segna «In più»;
   - `nomic-embed-text`, un modello di embeddings, dichiarava l'output strutturato, e la
     prova lo smentisce: la console mostra l'avviso e la cella «Smentita».

   Nessun esito applicato: «Applica» resta una scelta di Michele.

**Criterio di uscita:** la matrice dei modelli Ollama di un'installazione nasce dalle
prove, e una capacità dichiarata che la prova smentisce si vede nella console (fatto con
il passo 6).

La sessione ha trovato un difetto. Fra il momento in cui un nodo prende una prova e quello
in cui il piano di controllo la segna `running`, il nodo non risultava occupato: la prova
successiva dello stesso lancio gli veniva offerta mentre lavorava, e dopo 30 secondi finiva
`node_unavailable`. Nella sessione è successo al terzo deployment, che poi è stato provato
da solo. La correzione tiene occupato il nodo anche in quel momento, e un test riproduce la
finestra; è uscita con la 0.8.1. Prima, la prova in CI aveva fatto
trovare un difetto simile nel nodo, che dopo una prova restava fino a 30 secondi senza
chiederne altre: corretto prima della 0.8.0.

### Fase 8.4: operazioni da agente (fatta)

L'installazione da agente c'è già
([ADR-0030](adr/0030-installazione-eseguibile-da-un-agente.md)). La 8.4 la estende, un
pezzo alla volta, a quello che succede dopo:

- **una diagnosi:** un comando raccoglie lo stato (nodi, snapshot, provider, ultimi errori)
  in un documento senza segreti, che un agente sa leggere;
- **una verifica dopo un aggiornamento:** un'anteprima e una richiesta piccola per ogni
  modello logico, con le ricevute confrontate prima e dopo.

Ogni pezzo arriva con la sua specifica, e con un ADR se cambia una scelta.

**Dentro** ([ADR-0057](adr/0057-diagnosi-e-verifica-con-lgw.md), accettato il 2026-12-25).
Le scelte di Michele del 2026-12-25, tutte quelle raccomandate:

- la diagnosi è un comando di `lgw`, `lgw diagnose`, che compone l'Admin API com'è: nessun
  contratto nuovo sul piano di controllo, e una risposta anche quando il piano di controllo
  è giù;
- la verifica, `lgw verify`, fa un'anteprima per ogni modello logico e una richiesta vera
  piccola solo verso quelli serviti in casa; fuori casa solo con `--allow-remote`;
- le richieste usano una chiave temporanea, creata e revocata da `lgw`, con il segreto solo
  in memoria;
- `lgw verify` salva l'esito e lo confronta con il precedente: un modello che prima
  riusciva e ora fallisce, o che prima restava in casa e ora no, è una regressione, con il
  codice d'uscita `8`.

**Fatto:** i contratti in [lgw.md](spec/lgw.md#lgw-diagnose) e nello schema dell'uscita di
`lgw` 0.1.5; `lgw diagnose`, con la sua parte di [diagnosi.md](install/diagnosi.md#lo-stato-dellinstallazione)
eseguita da `guide_check.py`; `lgw verify`, con la verifica prima e dopo `lgw upgrade` in
[aggiornamento.md](install/aggiornamento.md#verifica), che `guide_check.py` esegue: ogni
modello risponde in casa con la sua ricevuta, e la seconda verifica è uguale alla prima.

**Criterio di uscita:** dopo `lgw upgrade`, un agente segue la guida e verifica
l'installazione con questi comandi, nella prova della guida in CI.

**Chiusa** il 2026-12-25. Nella prova della guida in CI, `guide_check.py` esegue
`lgw diagnose` e le due verifiche di [aggiornamento.md](install/aggiornamento.md#verifica).
La prima fa una richiesta vera con la ricevuta in casa e salva l'esito; la seconda, dopo
`lgw upgrade`, lo prende come riferimento e risulta uguale. I due comandi sono usciti con la
0.9.0, lo stesso giorno. Dopo il rilascio l'Admin API ha cominciato a rifiutare nei nomi i
caratteri di controllo e di direzione del testo che `lgw` già mostrava come `\u{…}`.

### Fase 8.5: inoltro dei campi sconosciuti (fatta)

Scelta di Michele del 2026-12-24, insieme alla regola della 8.1: oggi un campo che il
gateway non conosce si perde verso ogni destinazione che non riceve il corpo originale, e
l'avviso lo dice. Su Chat Completions si perde sempre, anche verso OpenAI, che lo
capirebbe: una richiesta con `logprobs` non ha i logprobs, e in `strict` non passa.

La 8.5 inoltra i campi sconosciuti di Chat Completions alle destinazioni che parlano Chat
Completions, come l'inoltro fedele fa già per Messages e Responses. Il modello canonico ha
già il principio (i campi sconosciuti viaggiano nell'area di estensione `ext`), ma oggi
nessun dialetto lo usa.

- **Solo un elenco ammesso, mai tutto.** Un campo sconosciuto può accendere funzioni del
  provider che il gateway non vede. Per esempio `store: true` fa conservare i dati presso
  OpenAI, contro la politica dei payload e la residenza dei dati. Oppure una ricerca web a
  pagamento sfugge al metering (invariante 2). Ogni campo dell'elenco va guardato per costo,
  dati conservati e chiamate verso l'esterno.
- **Avvisi.** Un campo inoltrato non dà avviso verso quelle destinazioni; verso le altre,
  per esempio Anthropic, resta `parameter_dropped`, e in `strict` le toglie.

Non dipende dalle 8.2-8.4: parte quando un'applicazione ne ha bisogno, con `logprobs`
come primo candidato. Prima del codice serve un ADR, perché cambia la traduzione di Chat
Completions e l'uso dell'area di estensione: chi decide l'elenco, se un'organizzazione può
restringerlo, come le policy lo vedono.

**Decisa** con l'[ADR-0058](adr/0058-elenco-dei-campi-inoltrati-su-chat-completions.md),
accettato il 2026-12-25 su scelta di Michele, dopo la 8.4. L'elenco è fisso nel codice e
parte con `logprobs` e `top_logprobs`. Le destinazioni che ricevono un campo le decide
l'adattatore, con la capacità `logprobs` del deployment. Quello che il provider restituisce
torna attraverso l'area di estensione. Le organizzazioni limitano l'uso con le policy Cedar
(`context.extra_fields`), e il payload salvato non contiene i logprobs. Durante l'analisi è
emerso che quattro campi noti di Chat Completions (`verbosity`, `prompt_cache_key`,
`metadata`, `service_tier`) si perdono senza avviso: corretti a parte lo stesso giorno, con
una regola per campo ([mappature](spec/canonical-mappings.md#richiesta)).

**Contratti:** le regole in [inference-api.md](spec/inference-api.md#campi-inoltrati); il
modello canonico 0.2.2 (`Choice.ext` e l'evento `extension`) con il caso
[13-logprobs](../spec/fixtures/canonical/0.2/13-logprobs/case.json); lo snapshot 0.11 con la
capacità `logprobs`; il payload 0.1.3 con `omitted: ["logprobs"]`; `extra_fields` nella
simulazione delle policy e nella [SPI](spec/spi.md). Lo schema Cedar è passato alla 0.2 con
il codice, perché il nodo lo include.

**Snapshot 0.11 fatto:** il compilatore mette la capacità `logprobs` dei deployment, il
nodo legge la 0.11 dal piano di controllo e la 0.10 dalla sua copia su disco.

**Codice fatto:** il dialetto Chat controlla i campi dell'elenco e li mette in
`ext.chat_completions`. Gli adattatori `openai-compatible` e `bifrost` li scrivono verso le
destinazioni con la capacità (SPI 0.6.0, `extra_fields`) e ricopiano `choices[].logprobs`,
nella risposta intera e nello stream; verso le altre il nucleo dà gli avvisi. Le policy li
vedono in `context.extra_fields` (schema Cedar 0.2), anche nel pannello di prova della
console, e il payload salvato non li contiene.

**Criterio di uscita:** `logprobs` arriva a un deployment OpenAI-compatibile e torna nella
risposta, senza avviso. Con `mode=strict` la stessa richiesta passa verso quel deployment
e toglie Anthropic dal piano. Un campo fuori dall'elenco resta un avviso.

**Chiusa** il 2026-12-25, con il test del nodo verso un server Ollama finto: la risposta e
lo stream portano i logprobs senza avvisi, il piano in `strict` tiene Ollama e toglie
Anthropic, e un deployment senza la capacità dà i due avvisi. `logit_bias` resta un campo
sconosciuto con il suo avviso.

**Provata con un modello vero** il 2026-12-26: un nodo di prova del main, con lo snapshot
d'esempio e l'Ollama 0.40.22 del PC di Michele (`gemma4-coding:12b`).
- La risposta intera porta i logprobs di ogni token, con due alternative ciascuno e
  `warnings=()` nella ricevuta. Ogni pezzo dello stream porta i logprobs del suo token.
- In `strict` il piano tiene Ollama e toglie la destinazione remota con
  `parameter_dropped:logprobs` e `parameter_dropped:top_logprobs`.
- `top_logprobs: 21` dà `400 invalid_request` con `param`. `logit_bias` in `strict` dà
  `constraints_unsatisfiable`.
- Senza la capacità la risposta arriva senza logprobs, con i due avvisi.

Due cose viste: Ollama restituisce anche i logprobs dei token del ragionamento, che il
dialetto Chat altrimenti non mostra, e le versioni recenti di Ollama li supportano, a
differenza di quanto diceva la [matrice](spec/inference-api.md#matrice-di-compatibilità)
(corretta). Il valore di partenza della capacità per Ollama resta no.

### Criterio di uscita della fase

- Un'applicazione reale di Michele usa vincoli e ricevute, e passa la prova di
  confinamento nella sua CI.

  Fatto il 2026-12-24 con la [8.1](#fase-81-contratto-verificabile-della-richiesta-fatta) e
  la [8.2](#fase-82-prova-di-confinamento-fatta): il vincolo `local` nella richiesta, le
  ricevute lette dal ledger con `--require-local`. Due limiti: il job non blocca il merge,
  e l'applicazione non legge da sola la ricevuta nella risposta.
- Una dimostrazione ripetibile parte dal README e mostra una rotta mista, il vincolo
  `local`, la ricevuta e la prova di confinamento che scopre un ripiego.

  Fatta in parte: [examples/confine/](../examples/confine/README.md) mostra in CI il vincolo,
  le ricevute e il ripiego scoperto. Mancano la rotta mista e un percorso che parta dal
  README.

Quello che manca è fra le [prove rinviate](#prove-rinviate).

## Fase 9: fiducia e strumenti

Scelta di Michele del 2026-12-30. La fase 8 mostra che cosa ha fatto il gateway. La 9 fa
tre passi in più:

- la prova regge anche fuori dal gateway;
- il gateway controlla che cosa passa, non solo dove va;
- gli strumenti degli agenti hanno le stesse regole dei modelli.

Le sotto-fasi vanno in quest'ordine: la prima è la più piccola e completa la 8, la seconda
accende la catena dei filtri, la terza è la più grande. Ognuna parte da un ADR, poi i
contratti, poi il codice. Le domande scritte nella 9.2 e nella 9.3 sono quelle a cui l'ADR
deve rispondere, non scelte già fatte.

### Fase 9.1: ricevute firmate (fatta)

Prima chi leggeva una ricevuta si fidava del gateway, o di chi gliela passava. Con una firma, chi
ha la chiave pubblica verifica una ricevuta anche dopo, e senza chiedere niente al gateway.
Era rinviata nell'[ADR-0054](adr/0054-vincoli-della-richiesta-e-ricevuta.md#alternative-considerate).

**Decisa** con l'[ADR-0061](adr/0061-ricevute-firmate.md), scritto e accettato il 2026-12-30
con le scelte di Michele:

- la chiave privata nasce sul nodo e resta sul suo disco; il nodo registra la pubblica;
- la ricevuta firmata è un JWS autonomo, nell'header `x-gateway-receipt-jws` e nel ledger;
- si lega al corpo della richiesta con un'impronta, e il sale va solo al client;
- le chiavi pubbliche, anche quelle ritirate, stanno a un indirizzo senza login.

Il lavoro, in ordine:

1. **Fatto il 2026-12-30.** I contratti: la
   [ricevuta firmata](spec/inference-api.md#ricevuta-firmata) con i vettori di prova e
   l'implementazione di riferimento, i due header, la
   [registrazione della chiave](spec/configuration.md#chiavi-delle-ricevute-firmate), l'elenco
   pubblico, l'evento di consumo 0.1.7, `lgw receipt verify`, le regole in
   [security.md](security.md#ricevute-firmate). I vettori passano anche con PyJWT, joserfc,
   jwcrypto e jose. Dettagli decisi qui, che l'ADR non dava:
   - la ricevuta della chat non nomina la chiave, che contiene l'id dell'utente;
   - quella di `count_tokens` lo dice, con un claim suo;
   - il nodo cancella la parte privata di una chiave ritirata o revocata, e ne crea un'altra
     solo se un admin chiede la rotazione;
   - il nodo firma solo con un piano di controllo che conosce le chiavi, perché uno vecchio
     rifiuterebbe i suoi eventi.
2. **Fatto il 2026-12-30.** Il piano di controllo: registrazione, stato, rotazione e revoca
   delle chiavi, elenco pubblico, `signed_receipt` nel ledger e nelle ricevute. Prima dei nodi,
   perché un piano di controllo vecchio rifiuterebbe l'evento nuovo. L'audit ha un attore
   nuovo, `node`: una chiave la registra il nodo, non una persona. Dopo una revoca è il piano
   di controllo a rifiutare una chiave nuova finché un admin non chiede la rotazione: nel
   contratto se ne asteneva solo il nodo, e chi ne aveva il token poteva registrarne una.
3. **Fatto il 2026-12-30.** Il nodo: la chiave su disco, la registrazione, la firma in tutti i
   dialetti, `signed_receipt` nell'evento. Una prova con i due processi veri e un provider finto
   ha verificato le ricevute con l'implementazione di riferimento in Python: dopo una rotazione
   valgono la vecchia e la nuova, dopo una revoca nessuna di quella chiave, e un nodo riavviato
   con il piano di controllo spento firma ancora. Una rotazione o una revoca arrivano al nodo in
   circa 30 secondi, la durata del long poll. La stessa prova ha trovato un difetto: subito dopo
   una registrazione potevano servirne 60, perché la richiesta già aperta non nomina la chiave
   nuova; ora il nodo la chiude e ne manda un'altra. Deciso qui: un file della chiave che non si
   legge resta com'è, e il nodo serve senza firmare.
4. **Fatto il 2026-12-31.** `lgw receipt verify`: gli stessi controlli del nodo e del piano di
   controllo, dal crate comune, senza rete e senza installazione. Dà la risposta della referenza
   su tutti i 36 casi di prova, e gli esempi del contratto sono la sua uscita vera, parola per
   parola. Deciso qui: un sale che non ha la forma giusta è un errore d'uso, non «un altro
   documento». Corretta una lettura dell'elenco: una data di ritiro scritta `1798534800.0`, che
   per lo schema è un intero, lasciava la chiave attiva.
5. **Fatto il 2026-12-31.** La console: in «Installazione» quali nodi firmano, la richiesta di
   una chiave nuova, l'elenco delle chiavi con la revoca e l'indirizzo pubblico; in
   «Osservabilità» la ricevuta firmata da copiare. La rotazione si chiede sul nodo e la revoca
   si fa sulla chiave, come nell'API: così un nodo rimasto senza chiave dopo una revoca ha il
   suo comando per ripartire. La guida «Ricevute firmate», con un esempio per SDK eseguito
   contro un nodo vero ([clients.md](clients.md#conservare-e-verificare-una-ricevuta-firmata)).
6. **Fatto il 2026-12-31.** La prova del criterio di uscita,
   [receipt_check.py](development.md#il-comando-lgw), nel job delle immagini: `lgw` verifica in
   un container senza rete. La misura del costo nel nodo: 0,03–0,04 ms a richiesta, più circa
   mezzo millisecondo per ogni MB del corpo ([dettagli](development.md#costo-della-firma)).

**Criterio di uscita:** in CI, la ricevuta di una risposta vera si verifica con la sola
chiave pubblica e senza rete. Un campo cambiato la rende non valida. Una ricevuta firmata
prima di una rotazione resta valida.

Soddisfatto il 2026-12-31 (passo 6).

### Fase 9.2: guardrail (fatta)

Regole sul contenuto: che cosa può entrare in una richiesta e che cosa può uscire in una
risposta. Oggi le policy Cedar decidono chi va dove, ma nessuno guarda il testo.

**Si parte da:** l'interfaccia `Filter`, definita in [spi.md](spec/spi.md#filter) ma non
ancora chiamata dal nucleo. Accenderla serve anche alla cache semantica della 11.1.

**Domande per l'ADR,** a cui risponde
l'[ADR-0063](adr/0063-guardrail-sul-contenuto.md):

- **Quali filtri per primi,** per esempio la redazione dei dati personali e le regole su
  testo e strumenti, e se un filtro può chiamare un modello, con che costo e che attesa.
- **L'inoltro fedele.** Claude Code e Codex mandano al provider il corpo originale: un
  filtro che modifica la richiesta canonica non cambia quello che parte davvero. O blocca
  soltanto, o quella richiesta perde l'inoltro fedele.
- **Lo streaming.** Il modello canonico non trattiene gli eventi. Un filtro che deve vedere
  una frase intera li trattiene, e una risposta già partita si può solo interrompere.
- **Gli embedding,** che `Filter` oggi non vede.
- **Dove si configurano,** con quale ereditarietà, e che cosa ne dicono la ricevuta e
  l'evento di consumo senza riportare il testo (invariante 7).

**Criterio di uscita:** in CI, con un provider finto, una richiesta bloccata non arriva a
nessun provider, né tradotta né in inoltro fedele, e la ricevuta lo dice. Uno stream che
viola una regola si interrompe con un errore leggibile nei tre dialetti.

**Passi,** una pull request ciascuno:

1. contratti: schemi (snapshot 0.12, evento, ricevuta, anteprima), OpenAPI dell'Admin API,
   [specifica](spec/guardrails.md), valutatore di riferimento e casi di prova. Fatto;
2. la crate con regole e riconoscitori, e la SPI `Filter` corretta. Fatto;
3. il piano di controllo: risorsa `guardrails`, snapshot, ledger. Fatto. Fino al passo 5 non si
   è rilasciato: un nodo che riceve le regole e non le applica darebbe una sicurezza finta;
4. il nodo, sulle richieste: tradotte, fedeli, embedding, `count_tokens` e anteprima. Fatto;
5. il nodo, sulle risposte: intere e in stream, nei tre dialetti. Fatto;
6. console e guida ([guardrail.md](install/guardrail.md)). Fatto;
7. la prova in CI del criterio di uscita, e la [misura dei tempi](development.md#tempi-dei-guardrail)
   sul codice finito. Fatto.

**Come si è chiusa (2026-12-31).** In CI, con provider finti che contano le chiamate, le prove
`a_blocked_request_reaches_no_provider` e `a_stream_stops_at_the_event_that_completes_the_match`
coprono il criterio su ogni endpoint e nei tre dialetti, tradotti e in inoltro fedele. Le
stesse regole girano sulle immagini vere con la pagina [guardrail.md](install/guardrail.md)
della guida. Restano i limiti scritti nella [specifica](spec/guardrails.md#limiti-da-conoscere).

### Fase 9.3: gateway MCP (fatta)

Gli agenti usano strumenti attraverso MCP (Model Context Protocol), ognuno con la sua
configurazione e le sue credenziali: è il problema che i modelli avevano prima del gateway.
La 9.3 mette i server MCP dietro lo stesso punto d'accesso.

**Si parte da:** identità, chiavi, policy Cedar, audit, ledger e credenziali cifrate per
nodo. Sono tutti pensati per i modelli e vanno estesi agli strumenti.

**Domande per l'ADR,** a cui risponde
l'[ADR-0064](adr/0064-gateway-mcp.md):

- **Il perimetro.** Quale versione del protocollo e quali trasporti; solo strumenti, o anche
  risorse e prompt. L'esecuzione dell'agente resta fuori ([vision.md](vision.md#perimetro)).
- **I permessi.** Quali strumenti vede una chiave e quali può chiamare: nuove azioni nello
  schema Cedar.
- **Le credenziali** verso i server MCP: una dell'organizzazione, o quella della persona.
- **La sicurezza.** Le descrizioni e i risultati degli strumenti sono testo non fidato che
  arriva al modello. Le regole di uscita dell'[ADR-0038](adr/0038-controlli-di-rete-a-ogni-connessione.md)
  valgono anche qui.
- **Il consumo.** Che cosa si conta e si limita per una chiamata senza token, e che cosa ne
  resta nell'audit.
- **Lo stato.** Se il protocollo tiene sessioni, come restano i nodi senza stato
  (invariante 4).

**Criterio di uscita:** Claude Code e Codex usano lo strumento di un server MCP attraverso
il gateway, con la loro chiave e senza vedere la credenziale del server. Uno strumento
vietato non compare nell'elenco e non si può chiamare. Ogni chiamata è nel ledger.

**Passi,** una pull request ciascuno. Non si rilascia prima del passo 6: un nodo che chiama gli
strumenti senza applicare i guardrail darebbe una sicurezza finta.

1. contratti: [specifica](spec/mcp.md), OpenAPI, snapshot 0.13, evento, implementazione di
   riferimento e casi di prova. Fatto;
2. la crate del protocollo, nuovo e vecchio, e le policy sugli strumenti, con lo schema Cedar
   0.3: cambiarlo senza il doppio controllo renderebbe non valide policy già scritte. Fatto;
3. il piano di controllo: server, credenziali, catalogo, snapshot, ledger. Fatto;
4. la lettura del catalogo da un nodo, su richiesta e una volta al giorno. Fatto;
5. il nodo: elenchi e chiamate. Fatto;
6. il nodo: guardrail, limiti ed eventi. Fatto;
7. console, guida ([mcp.md](install/mcp.md)), `lgw client --mcp-server` e Caddy, che manda ai nodi
   anche `/mcp/*`. Fatto;
8. la prova del criterio di uscita: in CI con un server finto, e con Claude Code e Codex veri.
   Fatto.

**Come si è chiusa (2026-12-31).** [mcp_check.py](development.md#il-comando-lgw) copre il criterio
sulle immagini vere: in CI con due server finti, uno per protocollo, e a mano con Claude Code
2.1.358 e Codex 0.180.0, che usano lo strumento permesso e non vedono gli altri
([clients.md](clients.md)). La prova con le CLI ha trovato un difetto fuori da MCP: Codex mette gli
strumenti in un `namespace`, e verso i provider che non lo conoscono si perdeva. La pagina
[mcp.md](install/mcp.md) della guida ne ha trovato un altro: Caddy mandava `/mcp/*` al piano di
controllo. Restano le [domande aperte](open-questions.md#strumenti-mcp).

## Fase 10: azienda

Quello che serve per usare il gateway in un'azienda strutturata. Le sotto-fasi vanno in
quest'ordine; il dettaglio si scrive quando la fase comincia.

### Fase 10.1: versioni e rollback della configurazione (fatta)

Confronto fra due versioni e ritorno a una precedente, dall'Admin API e dalla console.
Decisioni nell'[ADR-0066](adr/0066-versioni-confronto-e-rollback.md): il documento senza segreti
di ogni versione, il piano prima del ritorno, gli accessi che restano fuori.

**Criterio di uscita:** dopo una modifica che rompe una rotta, un admin vede la differenza,
torna alla versione di prima e i nodi la applicano. Nessun segreto compare nel confronto o
nell'esportazione, e un provider con la destinazione cambiata resta spento finché non riceve
una credenziale nuova.

**Come si è chiusa (2027-01-01).** I test sul database coprono il criterio. Provato anche con un
piano di controllo, un nodo e due provider finti: una rotta spostata sul deployment sbagliato si
vede nel confronto, e dal clic di conferma nella console il nodo è tornato a quello giusto in circa
un quarto di secondo. Con l'indirizzo del provider spostato, il ritorno ha staccato la credenziale
e al vecchio indirizzo non è arrivata nessuna richiesta finché non ne è stata messa una nuova. Le
due credenziali, la chiave e il token del nodo non compaiono in nessuna delle 13 versioni, nei
confronti o nell'audit.

La prova ha trovato un difetto di prima: un motivo con una lettera accentata si perdeva, perché
l'header si leggeva solo in ASCII. L'importazione resta [senza una fase](#funzioni-senza-una-fase).

### Fase 10.2: proxy aziendali in uscita (fatta)

Per le reti da cui si esce solo attraverso un proxy. Decisioni
nell'[ADR-0067](adr/0067-proxy-aziendale-in-uscita.md): il proxy è un parametro di avvio, che
`lgw` scrive per tutti i servizi, e ci si passa solo in `https`. Come si installa:
[proxy-in-uscita.md](install/proxy-in-uscita.md).

**Criterio di uscita:** in CI, su una rete senza uscita diretta, un'installazione raggiunge
un provider finto e l'identity provider solo attraverso il proxy, e le destinazioni vietate
restano vietate.

**Come si è chiusa (2027-01-01).** [proxy_check.py](development.md#il-comando-lgw) installa su
un host senza uscita, con un proxy che chiede una password e una CA sua. Docker, Bifrost, il nodo
e il piano di controllo sono usciti solo da lì. Cinque destinazioni interne e una in `http` sono state
rifiutate prima di arrivare al proxy. Il cambio della password del proxy passa da `lgw upgrade`
alla stessa versione, con un nodo nuovo nell'altro slot.

Due cose restano alla rete dell'azienda. Un servizio interno che il DNS dell'host non conosce
passa il controllo, se ha un certificato valido: per questo il proxy deve rifiutare le
destinazioni interne. E il proxy deve lasciar passare `getbifrost.ai`, da cui Bifrost scarica
all'avvio il suo catalogo.

### Fase 10.3: provisioning con SCIM (fatta)

Utenti e gruppi arrivano dalla directory aziendale con SCIM 2.0. La parte che conta è
l'uscita: chi lascia l'azienda perde l'accesso subito.

Decisioni nell'[ADR-0068](adr/0068-persone-dalla-directory-aziendale.md). In due parti:

1. **Uscita e sessioni, per tutti**: una persona si disattiva invece di
   cancellarla, e da quel momento non entra più da nessuna strada; le chiavi API che ha creato
   restano attive e si segnalano; ognuno vede le proprie sessioni, un admin quelle
   dell'organizzazione, e si chiudono con un pulsante.
2. **La directory**: gli endpoint [SCIM](spec/scim.md), i gruppi associati ai ruoli, e la nomina di un
   admin da parte dell'admin di installazione.

**Criterio di uscita:** con un client SCIM di prova, creare una persona e metterla in un
gruppo le dà il ruolo atteso; disattivarla chiude le sue sessioni e i suoi token.
**Raggiunto il 2027-01-01** in `crates/control-plane/tests/scim.rs`, con le richieste nella forma
documentata da Entra e da Okta.

## Fase 11: qualità ed efficienza

Spendere meno e scegliere meglio il modello. Il dettaglio si scrive quando la fase comincia.

### Fase 11.1: cache semantica

Una domanda simile a una già fatta riceve la risposta salvata. Usa i filtri della 9.2 e gli
embedding del gateway. Tre invarianti da rispettare, con un ADR:

- **Il percorso caldo non interroga database** (invariante 4): una ricerca per somiglianza a
  ogni richiesta va resa compatibile, o serve un'eccezione approvata.
- **Default solo metadati** (invariante 7): una cache conserva i contenuti, quindi è spenta
  finché l'organizzazione non la accende.
- **Multi-tenant** (invariante 6): una risposta non passa mai da un progetto a un altro.

Anche la ricevuta deve dirlo: con zero tentativi verso i provider, da dove viene la risposta?

**Criterio di uscita:** in CI, una domanda riformulata riceve la risposta dalla cache, con
la ricevuta che lo dice e il costo evitato nei consumi. La stessa domanda da un altro
progetto chiama il provider.

### Fase 11.2: routing per qualità misurata

La rotta sceglie il modello in base a quanto ha risposto bene, non solo per priorità. Si
parte dalla `RoutingStrategy`, che oggi conosce solo la priorità, e dalle prove di capacità
della [8.3](#fase-83-prove-di-capacità-fatta), che dicono che cosa un modello sa fare ma non
quanto bene. La domanda vera è da dove viene il voto: casi di prova dell'organizzazione, un
modello che giudica, o il riscontro dell'applicazione.

**Criterio di uscita:** su un insieme di casi ripetibile, la rotta sposta il traffico verso
il modello con il voto migliore, e la console mostra il voto e perché la scelta è cambiata.

## Dopo le fasi pianificate

Quello che resta fuori dalle fasi 9, 10 e 11, senza un ordine approvato. Le domande di
ognuna sono in [open-questions.md](open-questions.md).

### Prove rinviate

Rinviate da Michele il 2026-12-30. Nessuna blocca le fasi nuove.

- Codex nella prova con un agente ([7.5](#fase-75-pacchetto-rilascio-e-guida-per-agenti)),
  con il login di OpenAI di Michele.
- xAI con una chiave vera ([7.6](#fase-76-misure-e-prove-finali)), che chiude anche le due
  domande aperte su xAI.
- L'applicazione reale della fase 8: il job della prova di confinamento che blocca il merge,
  e la ricevuta letta dall'applicazione.
- La dimostrazione ripetibile dal README, con una rotta mista e un tentativo di aggirare il
  gateway scoperto dalla prova.

Aggiunta il 2027-01-01, con la 10.3:

- SCIM con una directory vera, Entra o Okta: serve un account di prova e un indirizzo pubblico.

### Funzioni senza una fase

**Modelli e routing**

- Audio, immagini e reranking (priorità media).
- La scala unificata dei livelli di ragionamento (`effort`).
- Lo stato delle conversazioni presso i provider, oggi rifiutato in inoltro fedele.
- Gemini CLI e Antigravity.
- Il fallback dopo il primo token: resta vietato, come oggi.

**Sicurezza e verificabilità**

- Vincoli dell'applicazione resi obbligatori da una policy Cedar.
- Policy Cedar sulle operazioni di amministrazione.
- `lgw confine` per applicazioni con più container.
- Attestazioni di provenienza delle immagini e di `lgw`.

**Amministrazione**

- Identità della stessa persona da più identity provider.
- Consumi per singolo utente.
- Notifiche alle soglie dei budget.
- Esportazione dell'audit.
- Importazione della configurazione: userà il documento delle versioni (10.1).

**Infrastruttura**

- Immagini e `lgw` per ARM64 (priorità media).
- Store dei contatori in modalità cluster (Valkey o Redis).
- La guida d'installazione su più host.
