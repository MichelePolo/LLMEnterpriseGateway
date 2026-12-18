# ADR-0035: Prova di connessione eseguita da un nodo

- **Stato:** Accettato
- **Data:** 2026-12-18
- **Decisori:** Michele Polo (scelta del 2026-12-18: la prova la fa un nodo, che la scarica
  come lo snapshot); dettagli proposti dall'agente e accettati il 2026-12-18

## Contesto

La prova di connessione di un provider (`POST /organizations/{org}/providers/{id}/test`)
parte dal piano di controllo. Elenca i modelli per precompilare i deployment e dice se
credenziale e indirizzo funzionano. Però vede la rete del piano di controllo, non quella dei
nodi:

- un vLLM raggiungibile solo dalla rete dei nodi risulta irraggiungibile, anche se il
  traffico vero funzionerebbe;
- un nome che il DNS dei nodi risolve diversamente (split DNS) dà un esito diverso;
- per le famiglie dei fornitori la prova chiama Bifrost all'indirizzo
  `GATEWAY_BIFROST_URL` del piano di controllo, non il sidecar di un nodo.

La 7.2 chiede una prova che veda quello che vede il nodo. Il piano di controllo non chiama
i nodi: sono loro a scaricare lo snapshot con un long poll
([ADR-0014](0014-distribuzione-snapshot-pull.md)).

Due fatti del codice attuale pesano sulla scelta:

- il long poll degli snapshot si sveglia con un canale in memoria del piano di controllo;
- una credenziale salvata arriva al nodo con lo snapshot circa un secondo dopo. La console
  lancia la prova appena si apre il modulo del deployment, spesso subito dopo il
  salvataggio.

## Decisione

**Il piano di controllo affida la prova a un nodo collegato. Il nodo la scarica con un
long poll come lo snapshot, la esegue nella sua rete e con il suo Bifrost, e restituisce
il risultato.** La chiamata dell'Admin API resta sincrona e la console non cambia flusso.

1. **Canale.**
   - Il nodo tiene aperto un secondo long poll, `GET /distribution/v1/provider-tests`.
     Riceve una prova alla volta, oppure `204` dopo l'attesa (fino a 30 secondi).
   - Restituisce l'esito con `POST /distribution/v1/provider-tests/{id}/result`.
   - Entrambe le chiamate si autenticano con il token del nodo.
   - Le prove in attesa stanno nella memoria del piano di controllo, come il long poll
     degli snapshot. Non si salvano nel database e non creano versioni della
     configurazione.
2. **Scelta del nodo.**
   - Va bene un nodo attivo che legge le credenziali (ha la chiave derivata dell'ADR-0032)
     e ha chiesto prove negli ultimi 35 secondi. Tra questi il piano di controllo sceglie
     quello sentito più di recente.
   - Il parametro facoltativo `node_id` dell'Admin API sceglie un nodo preciso, senza
     ripiego. I nodi sono risorse dell'installazione, quindi lo usa solo l'admin
     d'installazione, come l'elenco dei nodi: gli altri ricevono `403`.
   - Un id che non è un nodo e un nodo non collegato ricevono la stessa risposta,
     `409 node_not_connected`: il parametro non dice quali id esistono.
3. **Ripiego.** Senza un nodo adatto, o se il nodo scelto non prende la prova entro 5
   secondi, la prova la fa il piano di controllo, come oggi. Il risultato dice sempre dove
   è stata eseguita: `tested_from`, con `node` o `control_plane`. Id e nome del nodo li
   vede solo l'admin d'installazione.
4. **La richiesta porta tutto, cifrata per quel nodo.**
   - Il contenuto: famiglia, strada (diretta o Bifrost), indirizzo, credenziale, header
     statici, timeout di connessione e regole di uscita che valgono per l'organizzazione.
   - Viaggia in un JWE con un solo destinatario, come `secrets` dello snapshot: A256GCM,
     chiave avvolta con A256KW e con la chiave del nodo derivata dal suo token.
   - Lo schema del contenuto è `spec/schemas/distribution/0.1/provider-test-request.schema.json`.
   - Così il nodo non dipende dalla versione di snapshot che ha applicato. La stessa
     strada serve alla prova prima del salvataggio (`provider-tests`), che ha una
     credenziale non ancora salvata.
5. **Sul nodo valgono le regole di oggi.**
   - Le regole di uscita si ricontrollano con il DNS del nodo e gli indirizzi risolti si
     fissano per la connessione.
   - Nessun redirect, limiti di dimensione e di tempo (30 secondi in tutto).
   - Al piano di controllo tornano solo i campi letti, mai il corpo del server.
   - Il codice della prova e delle regole di uscita esce dal piano di controllo in un crate
     condiviso. Servirà anche al controllo DNS a ogni connessione dei nodi (7.3).
   - Una prova alla volta per nodo, fuori dal percorso delle richieste.
   - Per le famiglie dei fornitori il nodo chiama il suo Bifrost, all'indirizzo dello
     snapshot.
6. **Esito.**
   - Il piano di controllo valida il risultato (schema e dimensioni) e lo restituisce alla
     chiamata dell'Admin API, che aspetta al massimo 45 secondi.
   - Se il nodo ha preso la prova ma non risponde in tempo, l'esito è `timeout` con
     `tested_from` uguale al nodo.
   - Un risultato arrivato dopo la scadenza, o da un nodo diverso, riceve `404`.
7. **Compatibilità** ([ADR-0031](0031-compatibilita-snapshot-ed-eta-massima.md): prima il
   piano di controllo, poi i nodi).
   - Un nodo vecchio non chiede prove, quindi la prova la fa il piano di controllo.
   - Un nodo nuovo con un piano di controllo vecchio riceve `404`: riprova ogni 5 minuti e
     lo scrive nel log una volta.
8. **Console.** Accanto all'elenco dei modelli dice da dove è stato letto: «da un nodo»
   (con il nome, per l'admin d'installazione) o «dal piano di controllo». Nessun controllo
   nuovo.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Prova sul piano di controllo, e la raggiungibilità vera dallo stato di salute del ledger | Scelta di Michele: serve una prova che veda la rete dei nodi prima del traffico |
| Il piano di controllo chiama un endpoint del nodo | Contro l'[ADR-0014](0014-distribuzione-snapshot-pull.md): il piano di controllo dovrebbe raggiungere i nodi, che avrebbero una porta in più in ascolto |
| La prova dentro lo snapshot | Lo snapshot è configurazione firmata e versionata, non un canale di comandi: ogni prova creerebbe una versione |
| La richiesta indica solo il provider, e il nodo lo legge dal suo snapshot | Dopo un salvataggio il nodo può avere ancora la credenziale vecchia. Non servirebbe alla prova prima del salvataggio |
| La prova da tutti i nodi collegati, con un esito per nodo | Utile con nodi in reti diverse, ma complica esito e console. `node_id` permette di provare da un nodo preciso: si può aggiungere dopo |
| Solo dai nodi, senza ripiego | Un'installazione senza nodi collegati, per esempio durante la procedura guidata, non potrebbe elencare i modelli |
| Prove in attesa nel database (LISTEN/NOTIFY) | Oggi il piano di controllo è uno solo e il long poll degli snapshot è in memoria. Con più repliche si sposteranno insieme |

## Conseguenze

- **Rete dei nodi.** La prova vede la rete, il DNS e il Bifrost di un nodo: un server
  raggiungibile solo da lì risulta raggiungibile.
- **Credenziale non salvata.** Nella prova prima del salvataggio arriva al nodo, cifrata
  solo per lui, anche se poi l'admin non salva. Il nodo la tiene in memoria per la durata
  della prova. È lo stesso nodo che riceverebbe la credenziale salvata.
- **Nodo compromesso.** Può mentire sull'esito, ma l'esito serve solo a precompilare un
  modulo. Le credenziali quel nodo le ha già.
- **Contratti.**
  - `distribution.yaml` 0.6: due operazioni nuove e lo schema dell'esito.
  - Lo schema del contenuto della richiesta, con un esempio cifrato per un nodo d'esempio.
  - `admin.yaml`: `tested_from` nel risultato, `node_id` e `node_not_connected` nelle due
    prove.
- **Codice, nel passo successivo:**
  - il crate condiviso con prova e regole di uscita;
  - le due operazioni e la scelta del nodo nel piano di controllo;
  - il long poll delle prove nel nodo;
  - la riga nella console.
- **Documenti da aggiornare:**
  - [admin-api.md](../spec/admin-api.md);
  - [configuration.md](../spec/configuration.md) (distribuzione);
  - [security.md](../security.md) (SSRF dal nodo);
  - la roadmap.
