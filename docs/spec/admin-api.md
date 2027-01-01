# Specifica: Admin API

**Stato: v0.1.** Contratto: [spec/openapi/admin.yaml](../../spec/openapi/admin.yaml)
(OpenAPI 3.1), da cui si genera il client TypeScript della console.

L'Admin API è l'unica porta per cambiare lo stato del sistema
([ADR-0006](../adr/0006-admin-api-fonte-di-verita.md)). La console la usa come qualunque
altro client.

## Convenzioni

| Tema | Regola | Standard |
| --- | --- | --- |
| Percorsi | `/admin/v1/...`, gerarchia Organizzazione → Progetto → Chiave ([ADR-0004](../adr/0004-tenancy-org-progetto-chiave.md)) | |
| Identificatori | Stringhe opache con prefisso di tipo (`org_`, `prj_`, `key_`...); i nomi possono cambiare, gli id no | |
| Concorrenza | `ETag` su ogni risorsa; scritture con `If-Match` obbligatorio: senza dà `428`, se vecchio dà `412` | RFC 9110 |
| Modifiche parziali | `PATCH` con JSON Merge Patch; le impostazioni singole (limiti, logging) si sostituiscono con `PUT` | RFC 7396 |
| Versioni | Ogni scrittura crea una versione della configurazione dell'organizzazione (header `x-gateway-config-version`) e una voce di audit; motivo facoltativo in `x-gateway-change-reason`, testo in UTF-8 | |
| Creazioni ripetibili | `Idempotency-Key` sui `POST` di creazione: un nuovo tentativo con la stessa chiave e lo stesso token di accesso restituisce il primo risultato per 24 ore; la chiave vale solo per quel token, perché il risultato può contenere un segreto mostrato una volta | Bozza IETF |
| Paginazione | A cursore: `limit` e `cursor`, risposta con `next_cursor`; filtri espliciti, nessuna query libera | |
| Errori | Problem Details con un `code` stabile ed errori per campo con JSON Pointer | RFC 9457, RFC 6901 |
| Segreti | Solo in scrittura: mai restituiti; le risposte dicono solo se sono impostati e gli ultimi caratteri | |
| Diff | JSON Patch sul documento di export | RFC 6902 |
| Autorizzazione | Ogni operazione dichiara il ruolo minimo in `x-required-role`; il PDP può restringere con regole ABAC | |

Analogia: `ETag` e `If-Match` sono il controllo ottimistico di una form Oracle che rilegge la
riga prima dell'update e avvisa se qualcun altro l'ha cambiata nel frattempo.

## Risorse

| Risorsa | Percorso | Ruolo minimo in scrittura |
| --- | --- | --- |
| Utente corrente | `/me` | (sola lettura) |
| Token di accesso personali | `/me/access-tokens` ([ADR-0019](../adr/0019-token-di-accesso-admin-api.md)) | L'utente stesso |
| Setup iniziale | `/setup` | Token monouso, solo prima del primo admin |
| Impostazioni di installazione | `/installation/settings` (lista delle destinazioni interne consentite, limite senza contatto dei nodi, URL del gateway per i client, mesi di conservazione del ledger, proxy fidati e intestazione con l'indirizzo del client) | Admin di installazione |
| Accesso dei client | `/installation/client-access`: l'URL a cui i client chiamano il gateway, per configurare CLI e applicazioni ([ADR-0033](../adr/0033-endpoint-e-documentazione-nella-console.md)) | Ogni utente collegato |
| Nodi del piano dati e chiave di firma degli snapshot | `/installation/nodes`, `/installation/snapshot-signing-key` ([ADR-0020](../adr/0020-firma-snapshot-e-credenziale-dei-nodi.md)) | Admin di installazione |
| Chiavi delle ricevute | `/receipt-keys` (pubblico), `/installation/receipt-keys`, con `/{kid}/revoke`, e `/installation/nodes/{id}/receipt-key/rotate` ([sotto](#chiavi-delle-ricevute)) | Admin di installazione; niente versione della configurazione, una voce d'audit per ogni modifica. Fase 9.1 |
| Domini email dell'organizzazione | `/organizations/{org}/email-domains`; un dominio appartiene a una sola organizzazione | Admin di installazione |
| Organizzazioni | `/organizations` | Admin di installazione per creare ([ADR-0009](../adr/0009-admin-di-installazione.md)); admin di organizzazione per modificare |
| Progetti | `/organizations/{org}/projects` | Admin di organizzazione |
| Chiavi | `.../projects/{project}/keys`, con `/rotate` e `/revoke` | Membro di progetto, se l'organizzazione non lo riserva agli admin di progetto (`members_can_create_keys`) |
| Membri e inviti | `/organizations/{org}/members`, `/invitations` | Admin di organizzazione |
| Sessioni della console | `/me/sessions` le proprie; `/organizations/{org}/sessions` e `.../members/{user}/sessions` quelle dell'organizzazione | Ognuno per sé; admin di organizzazione |
| Identity provider | `/organizations/{org}/identity-providers` | Admin di organizzazione |
| Directory | `/organizations/{org}/directory`, con `/tokens` e `/groups` ([sotto](#la-directory)) | Admin di organizzazione; niente versione della configurazione. Fase 10.3 |
| Nomina di un admin | `/organizations/{org}/administrators` ([sotto](#la-directory)) | Admin di installazione |
| Provider | `/organizations/{org}/providers`, test con `/provider-tests` e `/providers/{id}/test` | Admin di organizzazione |
| Deployment | `.../providers/{provider}/deployments`, con le capacità osservate (`observed_capabilities`) e `/observed-capabilities/apply` | Admin di organizzazione |
| Prove di capacità | `/organizations/{org}/capability-tests`, con `/estimate` ([sotto](#prove-di-capacità)) | Admin di organizzazione; niente versione della configurazione, una voce d'audit per prova |
| Server MCP | `/organizations/{org}/mcp-servers`, con `/catalog`, `/catalog/read`, `/catalog/approve` e `/catalog/revoke` ([sotto](#server-mcp)) | Admin di organizzazione. Fase 9.3 |
| Modelli logici e rotte | `/organizations/{org}/models` | Admin di organizzazione |
| Listini prezzi | `/organizations/{org}/price-lists` | Admin di organizzazione; un listino non si modifica, se ne crea uno nuovo con data di validità successiva |
| Limiti | `.../limits` su organizzazione, progetto, chiave | Admin del livello; `ETag` `"0"` finché il livello non ha mai avuto limiti, `PUT {}` li toglie ([ADR-0024](../adr/0024-limiti-e-budget-sui-nodi.md)) |
| Politica di logging | `.../logging-policy` su organizzazione, progetto, chiave | Admin del livello |
| Guardrail | `.../guardrails` su organizzazione, progetto, chiave: le regole del livello e, in lettura, quelle ereditate ([specifica](guardrails.md)). | Admin del livello; `PUT` con un elenco vuoto toglie quelle del livello |
| Impostazioni effettive | `.../keys/{key}/effective-settings` | (sola lettura) Budget e rate limit di chiave, progetto e organizzazione, ognuno con il livello di origine; per ogni budget la spesa del periodo dal ledger; la politica di logging risolta, con il livello che decide ogni parametro |
| Anteprima | `/organizations/{org}/settings-previews` | Admin di progetto |
| Policy di accesso | `/organizations/{org}/policies`, con `/validate` (diagnosi mentre si scrive) e `/evaluate` (prova di una richiesta, anche con una bozza) | Admin di organizzazione; solo regole `forbid` sullo schema `spec/cedar/gateway.cedarschema` ([ADR-0026](../adr/0026-policy-cedar-sulle-destinazioni.md)) |
| Versioni, confronto, ritorno | `/organizations/{org}/config/versions`, con `/{version}/diff` e `/{version}/rollback` ([sotto](#confronto-e-ritorno-a-una-versione)) | Admin di organizzazione. Fase 10.1 |
| Propagazione | `/organizations/{org}/config/propagation` | (sola lettura) |
| Esportazione e importazione | `/organizations/{org}/config/export`, in JSON, di una versione o di quella corrente; `/import` non ancora implementato | Admin di organizzazione |
| Audit | `/audit-events` (JSON o NDJSON per l'export) | Sola lettura: admin, auditor |
| Consumi | `/usage` (JSON o CSV) | Sola lettura, sul proprio perimetro (organizzazione intera per admin e auditor, altrimenti i progetti del proprio ruolo); periodi in UTC con `from` arrotondato all'unità, al massimo 31 giorni a granularità oraria e 1100 giorni nelle altre (`422 range_too_large`) |
| Ricevute | `/usage/receipts` | Fase 8.1, dalla 0.6.0 ([ADR-0054](../adr/0054-vincoli-della-richiesta-e-ricevuta.md)): una ricevuta per richiesta dal ledger, la più recente prima, con lo stesso perimetro di `/usage`. Tentativi con `local`, traduzione, vincoli, modalità, avvisi e versione della configurazione; filtri per progetto, chiave, finestra di tempo (al massimo 31 giorni, `422 range_too_large`) e `local`. Il filtro facoltativo `request_id` cerca una corrispondenza esatta nello stesso perimetro. Il campo facoltativo `attempts[].trace_id` identifica una traccia campionata. `local_jaeger` sulla pagina indica la configurazione locale. Dalla fase 9.1 il campo facoltativo `signed_receipt` è la [ricevuta firmata](inference-api.md#ricevuta-firmata), così come l'ha avuta il client. La usa `lgw confine` ([ADR-0055](../adr/0055-prova-di-confinamento.md)) |
| Chiamate MCP | `/usage/mcp` (aggregate), `/usage/mcp-calls` (una per una) | Sola lettura, con il perimetro di `/usage`. Fase 9.3 |
| Payload | `/organizations/{org}/payloads` (solo metadati), `/payloads/{request_id}` | Lettore di payload; ogni lettura di un contenuto è auditata, anche se rifiutata |
| Token della chat | `/organizations/{org}/chat-tokens` ([sotto](#chat-della-console)) | Membro di progetto (non l'auditor); niente versione né audit |

Rispetto alla prima bozza, versioni ed export stanno **sotto l'organizzazione**: con più
tenant, un rollback deve toccare solo l'organizzazione che lo chiede.

I **provider appartengono a un'organizzazione** e nel primo rilascio non si condividono
(scelta di Michele, 2026-12-12): la condivisione si potrà aggiungere a livello di
installazione senza rompere l'API.

## Implementazione

Il piano di controllo implementa tutto il contratto tranne l'importazione
(`config/import`), che risponde `404` e non ha ancora una fase
([ADR-0066](../adr/0066-versioni-confronto-e-rollback.md)).

Note sull'implementazione:

- Autenticazione: token di accesso personali (`Authorization: Bearer`) oppure cookie di
  sessione della console; se ci sono entrambi vale il token. Con il cookie le scritture
  senza header `X-Gateway-CSRF` ricevono `403 csrf_header_missing`
  ([ADR-0022](../adr/0022-login-oidc-e-sessione-della-console.md)).
- Ruoli: un `org_admin` è admin di tutti i progetti, un `auditor` ne è viewer. Chi non è
  membro riceve `404`, chi è membro senza il ruolo richiesto `403`. Un progetto indicato
  insieme a un'organizzazione diversa dalla sua risponde `404`.
- Membri, inviti e ruoli non creano versioni della configurazione: non entrano nello
  snapshot dei nodi, ma ogni modifica è nell'audit. Identity provider e domini email invece
  sì.
- Chi crea un'organizzazione ne diventa il primo `org_admin`; l'audit registra la nomina.
- Togliere o disattivare un membro, o disattivare un identity provider, chiude subito le
  sessioni collegate.
- Un membro disattivato (`active: false`) resta nell'elenco con i suoi ruoli, che non valgono
  più: ogni richiesta sull'organizzazione riceve `404`, come per chi non è membro, e il login
  finisce con `member_deactivated` ([ADR-0068](../adr/0068-persone-dalla-directory-aziendale.md)).
- Ogni chiave dice se chi l'ha creata è ancora un membro attivo (`creator_active`), ogni membro
  quante chiavi attive ha creato per progetto (`active_keys`).

## Operazioni speciali

- **Test di connessione** di un provider prima del salvataggio (`provider-tests`, non salva
  nulla) e dopo (`providers/{id}/test`). Il risultato elenca anche i modelli del provider e,
  nel `catalog`, ciò che il server dichiara di ciascuno (per Ollama strumenti, immagini,
  ragionamento, embeddings, il contesto fissato dal file del modello e il massimo del
  modello; per vLLM la finestra di contesto): la console lo carica all'apertura del modulo
  del deployment per precompilarlo. Per Ollama legge anche i modelli caricati e ne deduce
  il contesto predefinito del server, da copiare sul provider
  ([finestra di contesto](inference-api.md#finestra-di-contesto)). La chiamata
  parte dal piano di controllo con la credenziale del provider, mandata come la mandano i
  nodi ([ADR-0032](../adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md)): verso un
  server ospitato in casa come `Authorization: Bearer`, con gli header statici, le regole
  di uscita ricontrollate e gli indirizzi risolti fissati per la connessione (niente DNS
  rebinding); per le famiglie dei fornitori verso Bifrost come chiave diretta. Senza
  credenziale elenca Bifrost (nomi, finestra di contesto e output massimo); con la
  credenziale l'elenco passa dalla passthrough del fornitore, perché a una chiave diretta
  Bifrost risponde con un elenco suo vuoto: Anthropic e Google danno nomi e limiti di
  token, OpenAI solo i nomi, xAI non ha passthrough e l'elenco resta vuoto. Se la
  risposta non conferma che Bifrost ha usato la chiave mandata, il test fallisce con
  `direct_keys_disabled` ([regola 10](bifrost.md#regole-per-ladattatore-bifrost)).
  Sempre senza redirect, con un limite alla dimensione della risposta e restituendo solo i
  campi letti, mai il corpo.
  Con l'[ADR-0035](../adr/0035-prova-di-connessione-eseguita-da-un-nodo.md) la prova passa a
  un nodo collegato, che la esegue con la sua rete, il suo DNS e il suo Bifrost
  ([distribuzione](configuration.md#prove-di-connessione-dai-nodi)). Se nessun nodo può
  eseguirla, la fa il piano di controllo come sopra. `tested_from` dice dove è stata
  eseguita. Solo l'admin d'installazione vede id e nome del nodo, e solo lui può sceglierne
  uno con `node_id`.
- **Rotazione** di una chiave con periodo di sovrapposizione (default 24 ore): la vecchia
  passa allo stato `expiring` e scade alla fine del periodo. La nuova ha le stesse
  impostazioni: nome, scadenza, modelli ammessi, limiti, politica di logging e guardrail. I
  limiti contano ogni chiave per conto suo: la nuova parte da zero, e durante la
  sovrapposizione possono spendere tutte e due. Il tetto che una rotazione non sposta è
  quello del progetto o dell'organizzazione.
- **Anteprima dell'impostazione effettiva**: dato un cambio proposto di limiti o logging,
  mostra le impostazioni effettive prima e dopo sul livello e su quelli sotto che hanno
  limiti o una politica di logging propri (al massimo 200), più gli errori che il
  salvataggio darebbe.
- **Confronto** fra due versioni e **ritorno** a una precedente, che crea una versione nuova
  senza riscrivere la storia ([sotto](#confronto-e-ritorno-a-una-versione)).
- **Propagazione**: dopo ogni salvataggio la console mostra quanti nodi hanno applicato la
  versione.

### Confronto e ritorno a una versione

Dalla fase 10.1 ogni versione conserva la configurazione a cui corrisponde, in un
[documento senza segreti](configuration.md#documento-di-una-versione)
([ADR-0066](../adr/0066-versioni-confronto-e-rollback.md)). Le versioni nate prima hanno
`has_content: false`: restano in elenco, ma ogni operazione che ne chiede il contenuto risponde
`409 version_without_content`.

- **Confronto:** `GET .../versions/{version}/diff?against={altra}` dice che cosa porta da
  `against` a `version`, due volte: `patch` è una JSON Patch (RFC 6902) sul documento, `changes`
  le stesse differenze per risorsa, con ogni campo prima e dopo. Le liste cambiano intere.
- **Il piano:** `POST .../versions/{version}/rollback` con `dry_run=true`, il valore
  predefinito, non cambia niente. È il ritorno vero, eseguito in una transazione e annullato.
- **Il ritorno:** con `dry_run=false` crea una versione sola, con `rolled_back_from`, e un solo
  evento d'audit `config.rolled_back`. `If-Match` porta il numero della versione corrente, fra
  virgolette come un `ETag`: se qualcuno ha salvato nel frattempo è `412`.

| Nel piano | Che cosa dice |
| --- | --- |
| `problems`, `valid` | Che cosa impedisce il ritorno. Valgono i controlli di un salvataggio di oggi, regole di uscita comprese: con un problema non cambia niente (`422 rollback_refused`, con il piano in `plan`) |
| `protections` | Modifiche a policy, guardrail, limiti, politica di logging e `project_ids` di un modello: un ritorno può togliere una protezione aggiunta dopo |
| `changes` | Modifiche a provider, deployment, modelli e server MCP |
| `disabled`, `detached_credentials`, `unroutable_models` | Che cosa resta spento, chi perde la credenziale, quali modelli accesi restano senza una destinazione accesa |
| `not_restored` | Che cosa resta diverso da quella versione: `before` è il valore che resta, `after` quello di allora |
| `changed_keys` | Chiavi cambiate da allora e lasciate come sono, al massimo 100; `changed_keys_total` le conta tutte |

Un ritorno **non riapre accessi**: chiavi, membri, identity provider, domini, organizzazione,
progetti, listini, e progetti e approvazioni dei server MCP restano quelli di oggi. Chi cerca un
guasto fra questi li trova in `not_restored` e nell'audit, e li corregge a mano.

Gli eventi d'audit di una chiave portano in `details.changes` i campi cambiati, prima e dopo: le
chiavi non sono nel documento, quindi il confronto non le mostra. Mai il segreto né il suo hash.

### Prove di capacità

Fase 8.3 ([ADR-0056](../adr/0056-prove-di-capacita.md), [specifica](capability-tests.md)).
Tre passi:

1. `POST capability-tests/estimate` calcola dal listino in vigore il tetto del costo di ogni
   deployment e dice quale conferma serve: `none` per un deployment locale, `max_cost`, o
   `accept_unknown_cost` senza prezzo. Non salva niente.
2. `POST capability-tests` lancia una prova per deployment e risponde subito `202`, con le
   prove in stato `queued`. Le esegue sempre un nodo collegato che conosce la suite, mai il
   piano di controllo (`409 node_not_connected`). Rifiuta un deployment non pubblicato
   (`409 deployment_not_published`), uno con una prova in corso
   (`409 capability_test_in_progress`) e una conferma mancante o minore della stima
   (`422 cost_confirmation_required`). Un nodo esegue una prova alla volta: le prove di un
   lancio aspettano il loro turno.
3. `GET capability-tests/{id}` segue la prova fino a `completed` o `expired`, con gli esiti
   di ogni prova: esito, codice, richieste, durata, avvisi, uso e costo, mai il testo delle
   risposte.

Gli esiti diventano le `observed_capabilities` del deployment, accanto alle capacità
dichiarate, e non cambiano il routing. `observed-capabilities/apply` li scrive nelle
capacità come valori dell'admin, con `If-Match`, una versione della configurazione e la
voce d'audit `deployment.capabilities_applied`. Solo l'admin d'installazione sceglie il
nodo (`node_id`) e vede quale nodo ha eseguito la prova.

### Chiavi delle ricevute

Fase 9.1 ([ADR-0061](../adr/0061-ricevute-firmate.md)). Ogni nodo firma le ricevute con una
chiave sua, che registra da solo
([configuration.md](configuration.md#chiavi-delle-ricevute-firmate)).

- **Elenco pubblico.** `GET /receipt-keys`, senza login, dà il JWK Set di tutte le chiavi, per
  chi verifica una ricevuta. Una chiave ritirata ha `exp`; una revocata anche
  `revoked {revoked_at, reason}`: sono i campi delle chiavi storiche di
  [OpenID Federation 1.0](https://openid.net/specs/openid-federation-1_0.html). Non dice nomi né
  id dei nodi, e nessuna chiave ne esce mai.
- **Elenco per gli admin.** `GET /installation/receipt-keys` dice in più di quale nodo è ogni
  chiave e il suo stato: `active`, `retired`, `revoked`. La chiave attiva di un nodo è anche in
  `receipt_key` di `GET /installation/nodes`.
- **Rotazione.** `POST /installation/nodes/{id}/receipt-key/rotate` risponde `202`: la chiave
  nuova la crea il nodo, alla sua prossima richiesta dello snapshot. Fino ad allora il nodo ha
  `receipt_key_rotation_requested`. Le ricevute firmate prima restano valide.
- **Revoca.** `POST /installation/receipt-keys/{kid}/revoke`, quando la chiave privata può
  essere stata copiata. Da lì nessuna sua ricevuta è valida, nemmeno le vecchie: chi ha la
  chiave può scrivere la data che vuole. Non si annulla. Il motivo (`compromised` o
  `unspecified`) è pubblico; il testo libero di `x-gateway-change-reason` va solo nell'audit.
- **Dopo il ripristino di un backup** più vecchio di una revoca, la revoca non c'è più: va
  ripetuta, altrimenti le ricevute false firmate con quella chiave tornano valide.
- **Dopo una revoca** il nodo smette di firmare, e il piano di controllo rifiuta ogni sua chiave
  nuova: chi ha copiato quella revocata può avere anche il token del nodo. Quando il nodo è di
  nuovo affidabile, l'admin chiede una rotazione; una chiesta prima della revoca non conta.
- **Revocare un nodo** ritira la sua chiave nello stesso momento.
- **Nell'audit** ci sono `receipt_key.registered`, con il nodo come attore e la chiave che
  sostituisce nel motivo, `receipt_key.rotation_requested` e `receipt_key.revoked`. Ripetere una
  registrazione, una richiesta di rotazione o una revoca non cambia niente e non scrive niente.

### Chat della console

Regole di [ADR-0036](../adr/0036-chat-nella-console.md). `POST
/organizations/{org}/chat-tokens` dà alla console il token con cui la chat chiama i nodi
([inference-api.md](inference-api.md#token-della-chat)).

- **Chi.** Un membro del progetto con ruolo `project_member` o superiore; l'auditor no,
  perché è in sola lettura. Il progetto si sceglie con `project_id`; se manca è quello
  predefinito dell'organizzazione (`is_default`).
- **Risposta.** `201` con il token, la scadenza (15 minuti) e il progetto, con
  `Cache-Control: no-store`. Il token non si conserva sul server: se ne chiede uno nuovo
  prima della scadenza.
- **Niente versioni né audit.** Il token non tocca la configurazione e non entra nello
  snapshot, quindi vale subito. Le richieste fatte con il token finiscono nel ledger dei
  consumi, con l'utente.
- **Interruttore.** `chat_enabled` nelle impostazioni dell'organizzazione, acceso di
  default. Spento, l'Admin API risponde `403 chat_disabled` e i nodi rifiutano i token già
  dati al primo snapshot nuovo. Cambiarlo crea una versione, come ogni impostazione
  dell'organizzazione.

### Server MCP

Fase 9.3 ([ADR-0064](../adr/0064-gateway-mcp.md), [specifica](mcp.md)).

- Un server appena registrato non ha progetti né elementi approvati: nessun client lo vede.
- `catalog/read` chiama il server e aggiorna quello che dichiara. Non cambia quello che i client
  vedono, quindi non crea una versione, salvo quando cambia il protocollo del server: allora
  l'audit ha `mcp_server.protocol_changed`, con attore `system` se la lettura era quella
  quotidiana. La prima lettura riuscita è sempre un cambio.
- `catalog/approve` porta l'impronta di ogni definizione vista. Se una lettura l'ha cambiata nel
  frattempo, `409 mcp_definition_changed` e non si approva niente.
- `catalog/revoke` toglie gli elementi agli elenchi dei client.
- Approvazioni e ritiri creano una versione e una voce d'audit, con elementi e impronte in
  `details`. Ritirare qualcosa che non è approvato non crea niente.
- Nomi, descrizioni e schemi li scrive il server: si mostrano come testo, mai come HTML o
  Markdown.
- `applies_to` di `/policies/validate` dice se le regole valgono per i modelli, per MCP o per
  tutti e due.

### La directory

Un'organizzazione può collegare **una** directory aziendale, che le manda persone e gruppi con SCIM 2.0
([ADR-0068](../adr/0068-persone-dalla-directory-aziendale.md)). Qui c'è la configurazione; che cosa la
directory può chiedere è nella [specifica SCIM](scim.md).

- `POST .../directory` la collega (`409 directory_exists` se c'è già). `base_url` è l'indirizzo da
  scrivere nella directory.
- `POST .../directory/tokens` crea un token, mostrato una volta. Al massimo due insieme
  (`409 too_many_tokens`): per cambiarlo si crea il secondo, si aggiorna la directory e si revoca il
  primo. `last_used_at` dice se la directory sta chiamando.
- `PATCH .../directory` con `group_role_mappings` sostituisce le associazioni fra gruppi e ruoli, che
  valgono subito per tutte le persone gestite. `GET .../directory/groups` elenca i gruppi arrivati e dice
  quali sono associati.
- `DELETE .../directory` la scollega: i token smettono di valere, le persone restano come sono e si
  gestiscono a mano.
- `only_managed_administrators` è vero quando ogni admin attivo viene dalla directory: conviene averne
  uno d'emergenza gestito a mano.

Un membro con `managed: true` prende ruoli e progetti dai gruppi. Cambiarli, riattivarlo o rimuoverlo dà
`409 member_managed`; `payload_reader` e `active: false` si possono scrivere.

`POST .../administrators` dà un admin a un'organizzazione che non ne ha, per email. Un membro attivo
riceve `org_admin` (`granted`), chiunque altro un invito con quel ruolo (`invited`). L'email deve essere
in un dominio dell'organizzazione (`422 domain_not_allowed`). Un membro disattivato
(`409 member_deactivated`) o gestito dalla directory (`409 member_managed`) si rifiuta. La nomina finisce
nell'audit come `organization.administrator_nominated`.

## Regole di sicurezza

| Rischio | Regola nel contratto |
| --- | --- |
| Un admin di organizzazione configura un identity provider ostile e si impossessa di utenti di altre organizzazioni | L'identità di una persona è la coppia (`issuer`, `sub`) del token, mai l'email. Un identity provider fa entrare solo nella sua organizzazione, solo con email verificata e in domini che l'organizzazione possiede; i domini li assegna solo l'admin di installazione, ognuno appartiene a una sola organizzazione, e si confrontano solo in forma canonica (minuscolo, IDNA A-label). Rollback e import non toccano mai domini e lista di uscita, e rivalidano gli identity provider. La stessa persona da un altro provider è un utente diverso, salvo collegamento esplicito e auditato. Al primo login un account esistente si collega per email solo da Google o da un provider configurato da un admin di installazione; un provider configurato da un admin di organizzazione collega solo account che appartengono soltanto alla sua organizzazione e non sono admin di installazione |
| Il test di connessione o il traffico usati per raggiungere servizi interni (SSRF) | Destinazione controllata dopo la risoluzione DNS e a ogni connessione, redirect non seguiti, metadati cloud e link-local sempre vietati. Reti private e loopback solo se presenti nella lista di installazione, gestita dall'admin di installazione: serve per vLLM, Ollama e LM Studio interni. La lista arriva ai nodi con lo snapshot e vale anche per il client OIDC del piano di controllo, senza il proxy delle variabili d'ambiente ([ADR-0038](../adr/0038-controlli-di-rete-a-ogni-connessione.md)). Errori con codici fissi, mai il corpo della risposta remota |
| Un modello esterno fatto passare per locale, per aggirare una policy «solo modelli locali» | `on_premises` lo imposta l'admin sul provider ed è sempre falso per le famiglie dei fornitori; `remote_execution` del deployment può solo togliere la qualifica, mai darla. Le modifiche passano dall'audit di provider e deployment ([ADR-0039](../adr/0039-modelli-ospitati-in-casa.md)) |
| Un client finge un altro indirizzo per aggirare i limiti sul login o sporcare l'audit | L'indirizzo viene da un'intestazione solo se la connessione arriva da un proxy di `trusted_proxies`, che non può contenere una rete di prefisso 0, e solo dall'intestazione scelta in `client_address_header` (`X-Forwarded-For` di default, o `Forwarded`): l'altra si ignora, perché il proxy la lascia passare dal client. Limiti per indirizzo su `POST /auth/login` (10 al minuto), `GET /auth/callback` (30) e `POST /setup` (10), con `429 rate_limited` e `Retry-After` ([ADR-0040](../adr/0040-ip-del-client-e-limiti-sul-login.md), [ADR-0041](../adr/0041-intestazione-dell-indirizzo-del-client.md)) |
| Una credenziale salvata viene spedita a un host diverso cambiando `base_url` | Cambiare `base_url` o `family` richiede una nuova credenziale nella stessa richiesta. Un ritorno a una versione che cambia la destinazione stacca la credenziale e spegne il provider, o il server MCP |
| Un ritorno a una versione riapre un accesso chiuso apposta (un login spento, una chiave revocata, uno strumento non più approvato), o toglie in silenzio una protezione | Gli accessi non fanno parte del ritorno: restano quelli di oggi e il piano li elenca. Le protezioni che cambiano sono a parte nel piano, e la console chiede di confermarle ([ADR-0066](../adr/0066-versioni-confronto-e-rollback.md)) |

## Regole di validazione importanti

| Regola | Errore |
| --- | --- |
| Un limite di progetto o chiave supera quello del livello superiore | `422 limit_exceeds_parent` |
| Una politica di logging allarga quella del padre | `422 policy_widens_parent` |
| Si modifica un parametro bloccato dall'organizzazione | `422 parameter_locked` |
| Si elimina un provider o un deployment ancora usato da una rotta | `409 provider_in_use`, `409 deployment_in_use` |
| Si elimina l'ultimo identity provider con cui un admin può entrare | `409 last_identity_provider` |
| Si toglie il ruolo o si rimuove l'ultimo admin dell'organizzazione | `409 last_org_admin` |
| Si invita chi è già membro, o chi ha già un invito in attesa | `409 already_member`, `409 invitation_pending` |
| Si toglie a un'organizzazione un dominio usato da un suo identity provider | `409 domain_in_use` |
| Si torna a una versione senza contenuto, o che lascerebbe tutto com'è | `409 version_without_content`, `409 nothing_to_roll_back` |
| Si torna a una versione con una risorsa che oggi non si potrebbe salvare | `422 rollback_refused`, con il piano in `plan` |
| Login per un'email il cui dominio non ha identity provider | `422 no_identity_provider` |
| Scrittura con il cookie di sessione senza header `X-Gateway-CSRF` | `403 csrf_header_missing` |
| Token della chat chiesto per un'organizzazione che ha spento la chat | `403 chat_disabled` |
| Una policy di accesso non compila | `422 policy_invalid` |
| Un'espressione di un guardrail non si compila, è troppo grande o trova il testo vuoto; due regole con lo stesso nome; più di 64 espressioni diverse nell'organizzazione | `422 guardrail_invalid` |
| Nome di un server MCP già usato nell'organizzazione; più di 50 server | `409 mcp_server_name_taken`, `422 mcp_server_limit` |
| Definizione di un elemento MCP cambiata dopo che l'admin l'ha vista | `409 mcp_definition_changed` |
| Elemento MCP sconosciuto o con un `problem`; oltre 200 elementi o 512 KiB approvati | `422 mcp_element_not_approvable`, `422 mcp_catalog_too_large` |
| Header della credenziale di un server MCP riservato al trasporto o al protocollo | `422 credential_header_not_allowed` |
| Destinazione di un provider o di un server MCP non consentita dalle regole di uscita | `422 egress_denied` |
| `on_premises: true` su un provider di una famiglia dei fornitori | `422 on_premises_not_allowed` |
| Provider `openai_compatible` creato senza `on_premises` | `422 on_premises_required` |
| `trusted_proxies` con una rete di prefisso 0 (`0.0.0.0/0`, `::/0`) | `422 trusted_proxy_too_wide` |
| Troppi tentativi da uno stesso indirizzo su login, callback o setup | `429 rate_limited`, con `Retry-After` |
| `base_url` o `family` di un provider, `url` o `credential_header` di un server MCP cambiati senza nuova credenziale | `422 credential_destination_changed` |
| Domini di un identity provider fuori da quelli dell'organizzazione | `422 domain_not_allowed` |
| Dominio già di un'altra organizzazione | `409 domain_claimed` |
| Dominio non in forma canonica (minuscolo, IDNA A-label, senza punto finale) | `422 domain_not_canonical` |
| Import con domini o lista di uscita diversi da quelli attuali | `403 installation_scope` |
| Un nome o un nome visualizzato (organizzazione, progetto, chiave, token, nodo, provider, deployment, modello logico, listino, policy, identity provider, setup) contiene un carattere di controllo (U+0000–U+001F, U+007F–U+009F) o un controllo bidirezionale (U+200E, U+200F, U+202A–U+202E, U+2066–U+2069); il controllo vale sul valore ricevuto, prima di togliere gli spazi ai bordi, e le descrizioni restano testo libero | `400 validation_failed` |

## Verifica

- Linter standard (Redocly, regole `recommended`, configurazione in
  [redocly.yaml](../../redocly.yaml)): 0 errori, 0 avvisi.
- Controllo strutturale di [check_openapi.py](../../spec/tools/check_openapi.py): 0 errori.
- Client TypeScript generato con `openapi-typescript` e compilato con `tsc --strict` insieme a
  un esempio d'uso con `openapi-fetch`. Va generato con `--default-non-nullable=false`:
  altrimenti i campi con un valore di default diventano obbligatori anche nelle richieste
  (comandi in [spec/README.md](../../spec/README.md#client-typescript)).

## Da decidere

Vedi [open-questions.md](../open-questions.md), sezione "Admin API".
