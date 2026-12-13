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
| 5b. CLI di coding | Claude Code via Messages con inoltro fedele, Codex CLI via Responses, una CLI Chat Completions | Sessioni reali registrate funzionanti ([clients.md](clients.md#criteri-di-accettazione)) | Fatto (Codex e Aider verificati in sessioni reali; la prova reale di Claude Code è rinviata a quando ci sarà credito API pagato, scelta di Michele del 2026-12-13) |
| 6. MVP | Tutte le funzioni del perimetro del primo rilascio ([vision.md](vision.md#perimetro)), in cinque sotto-fasi | Un criterio per sotto-fase (sotto) | In corso: 6.1 fatta; 6.2 fatta nel codice, da rivedere |

## Prossimo passo consigliato

**Fase 6.3, identità e permessi**, dopo la revisione della 6.2. Le sotto-fasi della fase 6, ognuna
con il suo criterio di uscita:

1. **Piano di controllo minimo:** Admin API su PostgreSQL per organizzazioni, progetti,
   chiavi, provider, deployment e modelli logici; generazione dello snapshot e
   distribuzione in pull ai nodi ([ADR-0014](adr/0014-distribuzione-snapshot-pull.md)).
2. **Console** sulle stesse entità, con la procedura guidata al primo avvio.
3. **Identità e permessi:** login OIDC, RBAC, ruolo auditor.
4. **Quote, budget e policy** a cascata ([ADR-0011](adr/0011-store-contatori-protocollo-redis.md),
   [ADR-0015](adr/0015-cedar-motore-di-policy.md)), ledger dei consumi.
5. **Traduzione tra dialetti** (Messages e Responses verso provider di altre famiglie),
   provider xAI e Google, `/v1/embeddings`.

Rinviato dalla fase 5b: la prova reale di Claude Code, da ripetere con credito API pagato.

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

### Fase 6.2: console (fatta, in revisione)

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
