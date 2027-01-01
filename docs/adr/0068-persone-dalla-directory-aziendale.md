# ADR-0068: Persone dalla directory aziendale, uscita e sessioni

- **Stato:** Accettato
- **Data:** 2027-01-01 (accettato lo stesso giorno)
- **Decisori:** Michele Polo (scelte del 2027-01-01: la directory comanda solo sulle persone che
  gestisce lei; le chiavi di chi esce restano attive e si segnalano; chi esce si disattiva, non si
  cancella; elenco delle sessioni con il modo di chiuderle); dettagli proposti dall'agente

## Contesto

In un'azienda le persone stanno in una directory (Entra, Okta...). Con SCIM 2.0 (RFC 7643 e 7644)
è la directory ad avvisare le applicazioni quando una persona entra, cambia gruppo o esce. La parte
che conta è l'uscita: chi lascia l'azienda perde l'accesso subito.

Che cosa succede oggi:

- **I gruppi contano solo al primo login.** Una mappatura di gruppo fa entrare chi non è ancora
  membro. Se poi la persona cambia gruppo, il ruolo resta.
- **Chi viene tolto può rientrare.** Se l'identity provider lo accetta ancora e il suo gruppo è
  mappato, al login successivo torna membro.
- **Le chiavi API di chi esce restano attive**, e niente lo dice. Appartengono al progetto.
- **Le sessioni non si vedono.** Finiscono con il logout, la scadenza o la rimozione del membro.
- **Nessuno può nominare un admin da fuori.** L'[ADR-0009](0009-admin-di-installazione.md) lo
  promette all'admin di installazione, ma l'operazione non c'è. Un'organizzazione senza admin
  resta senza.

## Decisione

**Una persona si disattiva, non si cancella. SCIM pilota persone, ruoli e uscita di chi arriva
dalla directory; tutti gli altri restano come oggi. Le chiavi di chi esce si segnalano, e decide un
admin.**

Si fa in due parti. La prima vale per tutti, anche senza una directory: disattivazione, chiavi
segnalate, sessioni (punti 1-3). La seconda è SCIM (punti 4-8).

### 1. Disattivare

Un membro è attivo o disattivato. Chi è disattivato in un'organizzazione:

- non ci entra più, né con il login né con un token personale, e un gruppo mappato o un invito non
  lo fa rientrare (`member_deactivated`);
- perde subito le sessioni aperte lì e il permesso di leggere i payload;
- perde tutti i suoi token personali, se non gli resta un'altra organizzazione attiva e non è admin
  di installazione. Altrimenti i token restano, ma lì non valgono;
- resta nell'elenco, con nome e storico. I suoi ruoli si conservano ma non valgono.

Riattivarlo gli ridà i ruoli, non le sessioni, i token revocati o la lettura dei payload. L'ultimo
admin attivo non si disattiva dalla console. Rimuovere un membro si può ancora: serve quando
l'aggiunta era un errore, non quando la persona esce.

Un token della chat ([ADR-0036](0036-chat-nella-console.md)) già emesso vale fino a
15 minuti: i nodi lo verificano senza chiedere al piano di controllo.

### 2. Le chiavi di chi esce

Restano attive. Revocarle da sole potrebbe fermare un'applicazione in produzione. Ogni chiave dice se
chi l'ha creata è ancora un membro attivo (`creator_active`), e ogni membro quante chiavi attive ha
creato, per progetto. La console le mostra sulla persona e sulla chiave.

**Il limite:** se la persona si è copiata una chiave, quella funziona finché un admin non la revoca o
la ruota.

### 3. Le sessioni

- Ognuno vede le proprie sessioni aperte e le chiude, una o tutte le altre.
- Un admin dell'organizzazione vede quelle aperte nella sua organizzazione e le chiude, una o tutte
  quelle di una persona.
- Si vedono ora di inizio, ultimo uso, scadenza, indirizzo e browser. Mai il cookie, che nel
  database c'è solo come hash.

Chiudere una sessione non impedisce di entrare di nuovo: per quello c'è la disattivazione.

### 4. La directory

- Un'organizzazione ha al massimo **una directory**. La configura un admin dell'organizzazione.
- Gli endpoint sono in `/scim/v2`, sul piano di controllo. L'organizzazione la dice il token, mai
  l'indirizzo.
- **Il token** (`lgw_scim_...`) si vede una volta, si conserva come hash e vale solo per SCIM. Non
  scade: un token scaduto fermerebbe in silenzio proprio le uscite. Se ne possono avere due, per
  cambiarlo senza interruzioni, e la console mostra l'ultimo uso.
- Come membri, inviti e ruoli, la directory non entra nelle versioni della configurazione
  ([ADR-0066](0066-versioni-confronto-e-rollback.md)): un ritorno indietro non riapre accessi.

### 5. Chi entra

- Solo persone con l'email in un **dominio dell'organizzazione**, che assegna l'admin di
  installazione. La directory di un'organizzazione non può quindi creare persone di un'altra.
- Se la persona esiste già, la directory la **adotta**: da quel momento la gestisce lei.
- La directory gestisce l'appartenenza alla sua organizzazione, non l'account. Nome ed email
  dell'account li cambia solo se la persona non appartiene ad altre organizzazioni e non è admin di
  installazione.
- L'identità resta la coppia (`issuer`, `sub`) del login. SCIM non apre sessioni e non collega
  identità.

### 6. Da dove vengono i ruoli

- Un admin associa un **gruppo della directory, per nome**, a ruoli e progetti, come nelle mappature
  del login. L'associazione si può scrivere prima che il gruppo arrivi.
- Di una persona gestita i ruoli sono la somma di quelli dei suoi gruppi, ricalcolata a ogni modifica
  della directory o delle associazioni. Nella console non si cambiano (`member_managed`), salvo la
  lettura dei payload, che non viene da nessun gruppo.
- Le mappature del login non contano per le persone gestite.

### 7. Chi esce

`active: false` e `DELETE` disattivano, come al punto 1. Dopo un `DELETE` la risorsa SCIM non c'è più,
ma il membro resta, disattivato: se la directory lo ricrea, torna attivo.

Una persona gestita si riattiva solo dalla directory.

### 8. L'ultimo admin

- **Un'uscita passa sempre**, anche se era l'ultimo admin: tenere aperto l'accesso di chi è uscito è
  peggio.
- **Un cambio di gruppi non toglie l'ultimo admin attivo.** Il caso tipico è il primo allineamento, in
  cui le persone arrivano prima dei gruppi: chi sta configurando si chiuderebbe fuori. Quel ruolo
  resta, l'audit lo registra, e cade appena un altro admin c'è.
- **L'admin di installazione nomina un admin** di un'organizzazione, per email, come prometteva
  l'ADR-0009. Resta nell'audit, e non gli fa vedere i dati dell'organizzazione.
- La console avvisa se tutti gli admin sono gestiti dalla directory: conviene averne uno d'emergenza.

Togliere la directory lascia le persone come sono, attive o disattivate, e da quel momento si
gestiscono a mano.

## Alternative considerate

| Alternativa | Perché no |
| --- | --- |
| Ruoli dalla directory e ruoli aggiunti a mano sulla stessa persona | Un ruolo messo a mano resta dopo un cambio di gruppo: è il difetto da chiudere |
| La directory comanda su tutti | Un guasto della directory chiude fuori anche gli admin |
| Revocare le chiavi di chi esce | Può fermare un'applicazione in produzione |
| Ogni organizzazione sceglie che cosa fare delle chiavi | Si può aggiungere se qualcuno lo chiede: oggi sarebbe un'opzione in più per un'esigenza non vista |
| Cancellare il membro | Il login con un gruppo mappato lo farebbe rientrare, e si perde chi era |
| Ricalcolare i ruoli a ogni login, senza SCIM | Cancellerebbe i ruoli dati a mano a chi non usa una directory, e chi non rientra non si aggiorna |
| Scadenza obbligatoria del token SCIM | Alla scadenza le uscite smettono di arrivare, senza che nessuno se ne accorga |
| Una directory per identity provider | Un'organizzazione con due login non ha due elenchi del personale |

## Conseguenze

- Ogni controllo dei ruoli passa dall'appartenenza attiva. Una query nuova su `memberships` che non
  guarda lo stato riaprirebbe l'accesso: un test lo copre.
- Il ciclo di vita si fida della directory. Chi può scrivere nella directory, o ha il token SCIM,
  può nominare admin dell'organizzazione, attraverso i gruppi associati.
- L'effetto dipende da quando la directory avvisa: Entra di solito ogni 40 minuti circa. Per
  un'uscita urgente si disattiva la persona nella directory e si chiudono le sue sessioni dalla
  console.
- L'admin di installazione, se esce, perde l'accesso all'organizzazione ma non i poteri
  sull'installazione: la directory di un'organizzazione non può toccarli. Oggi è uno solo, creato al
  setup, e nessun altro può sostituirlo: resta una [domanda aperta](../open-questions.md).
- Di SCIM si supporta un sottoinsieme, scritto in una specifica: utenti, gruppi, filtri di uguaglianza
  e modifiche parziali, come li usano Entra e Okta.

## Collegamenti

- [Fase 10.3](../roadmap.md#fase-103-provisioning-con-scim-fatta), [sicurezza](../security.md)
- [ADR-0009](0009-admin-di-installazione.md), [ADR-0019](0019-token-di-accesso-admin-api.md),
  [ADR-0022](0022-login-oidc-e-sessione-della-console.md)
