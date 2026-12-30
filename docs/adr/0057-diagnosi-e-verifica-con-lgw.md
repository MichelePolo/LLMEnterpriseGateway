# ADR-0057: Diagnosi e verifica dopo un aggiornamento con `lgw`

- **Stato:** Accettato
- **Data:** 2026-12-25 (accettato lo stesso giorno)
- **Decisori:** Michele Polo (scelte del 2026-12-25: la diagnosi è un comando di `lgw`
  che compone ciò che esiste; la verifica fa richieste vere solo verso i modelli serviti
  in casa, salvo un'opzione esplicita; usa una chiave temporanea creata da `lgw`; salva
  l'esito e lo confronta con il precedente; accettazione con «Accetto» dello stesso giorno);
  dettagli proposti dall'agente

## Contesto

Chi installa e gestisce è con ogni probabilità un agente, che segue la guida in Markdown
([ADR-0030](0030-installazione-eseguibile-da-un-agente.md)). Per installare la guida
basta. Per quello che succede dopo, ancora no:

- **Quando qualcosa non va**, [diagnosi.md](../install/diagnosi.md) spiega i codici
  d'errore di `lgw`. Lo stato del gateway però è sparso: nodi, configurazione applicata,
  salute dei provider, consumi ed errori stanno in endpoint diversi dell'Admin API.
  L'agente deve sapere quali chiamare, una per volta, con `lgw api`.
- **Dopo un aggiornamento**, [aggiornamento.md](../install/aggiornamento.md) fa
  controllare `lgw status`, una richiesta e i consumi. Non dice se ogni modello logico
  viene servito come prima: stessa rotta, stesse destinazioni in casa, nessun errore
  nuovo.

I dati per rispondere esistono già:

- l'elenco dei nodi, con l'ultimo contatto e lo snapshot applicato;
- la propagazione della configurazione di ogni organizzazione;
- la salute dei provider, calcolata dal ledger
  ([ADR-0028](0028-salute-dei-provider-dal-ledger.md));
- i consumi con gli errori, raggruppati per deployment;
- dalla 0.6.0 ([ADR-0054](0054-vincoli-della-richiesta-e-ricevuta.md)):
  - l'anteprima del piano con `x-gateway-dry-run`, che non chiama il provider;
  - la ricevuta di ogni richiesta, con le destinazioni tentate e `local`.

La [roadmap](../roadmap.md#fase-84-operazioni-da-agente-fatta) chiede una diagnosi e una
verifica dopo un aggiornamento. Il criterio d'uscita: dopo `lgw upgrade`, un agente
segue la guida e verifica l'installazione con questi comandi, nella prova della guida in
CI.

## Decisione

Due comandi nuovi di `lgw`, **`diagnose`** e **`verify`**, che usano l'Admin API e l'API
d'inferenza così come sono. Né il piano di controllo né il nodo cambiano. Così i comandi
funzionano anche su un'installazione rimasta alla versione di prima, ed è proprio quella
che `verify` deve misurare prima di un aggiornamento.

### `lgw diagnose`

Raccoglie lo stato in un documento JSON, il `result` dell'uscita di `lgw`:

1. **L'host**, come `lgw status`: versione, slot attivo, URL pubblico, servizi e prontezza.
2. **I nodi**, da `/installation/nodes`:
   - nome, revocato, ultimo contatto e secondi da allora;
   - snapshot applicato e `reads_credentials`;
   - lo slot (`a`, `b` o nessuno), per i nodi di `lgw` (`gateway-a` e `gateway-b`).
3. **Per ogni organizzazione:**
   - la versione della configurazione, con i nodi attivi che l'hanno applicata;
   - i provider: nome, famiglia, collocazione, abilitato, salute con i suoi numeri;
   - i consumi della finestra per deployment e provider: richieste ed errori.
4. **Gli ultimi errori:** dalle ricevute della finestra, le 20 più recenti con stato
   `error`. Ognuna con:
   - id della richiesta, momento, modello, dialetto;
   - stato HTTP, categoria d'errore, deployment dell'ultimo tentativo.

   Per tenere la lettura breve, legge al più 1000 ricevute.

La finestra è l'ultima ora, oppure quella data con `--since <durata>`, con la sintassi di
`lgw logs`.

**Niente segreti, niente persone:**

- nessun token, nessuna chiave, nessun prompt o risposta;
- delle ricevute, nessun `user_id`;
- dell'URL di un provider solo schema, host, porta e percorso: niente credenziali
  nell'URL, niente query.

Il documento si può incollare in una segnalazione. I log restano fuori: per quelli c'è
`lgw logs`.

**Avvisi.** Ciò che va guardato diventa un avviso con un codice stabile:

| Codice | Quando |
| --- | --- |
| `diagnose.service_not_ready` | Un servizio non è in esecuzione o non è pronto |
| `diagnose.node_silent` | Un nodo non revocato non si fa sentire da più di 90 secondi. Il nodo dello slot inattivo di `lgw` è spento per scelta, e non conta |
| `diagnose.node_without_credentials` | Un nodo registrato prima dello snapshot 0.7 non riceve le credenziali dei provider |
| `diagnose.config_not_applied` | Un'organizzazione ha una configurazione che non tutti i nodi attivi hanno applicato, o non ha nodi attivi |
| `diagnose.provider_unhealthy` | Un provider è `degraded` o `down` |
| `diagnose.deployment_failing` | Un deployment ha avuto richieste nella finestra, e sono fallite tutte |
| `diagnose.api_unavailable` | L'Admin API non risponde |

La diagnosi serve soprattutto quando qualcosa è rotto. Per questo, se l'Admin API non
risponde, il comando riesce lo stesso: riporta la parte dell'host e l'avviso
`diagnose.api_unavailable`. Fallisce solo senza un'installazione. Non cambia nulla:
`changed` è sempre `false`.

### `lgw verify`

Per ogni modello logico abilitato di ogni organizzazione, `lgw verify` fa due cose:

1. **Un'anteprima** con `x-gateway-dry-run: ?1`, senza vincoli: il piano che il gateway
   seguirebbe davvero.
2. **Una richiesta vera piccola:**
   - in Chat Completions, con un messaggio fisso e `max_tokens` 16;
   - negli embeddings, con un testo fisso, se l'anteprima in Chat Completions toglie tutte
     le destinazioni perché manca la capacità `chat`. Allora anche l'anteprima si ripete
     negli embeddings. Così il dialetto lo decide il piano del gateway, con le capacità
     effettive dello snapshot, e `lgw` non le ricalcola.

**La cautela sui costi.** Senza `--allow-remote`, la richiesta vera:

- porta il vincolo `x-gateway-constraints: local`, così un ripiego non può uscire di casa;
- parte solo se l'anteprima ha almeno una destinazione pianificata in casa.

Un modello servito solo fuori casa resta con la sola anteprima, e c'è l'avviso
`verify.remote_skipped`. La cautela guarda `local`, non il prezzo, per due motivi: un
listino può mancare, e allora il costo è sconosciuto; e `local` è ciò che la ricevuta
dimostra. Con `--allow-remote` le richieste vanno anche fuori casa, pochi token per
modello.

**La chiave temporanea.**

- `lgw` crea via Admin API una chiave per ogni progetto che serve: il progetto
  predefinito, oppure, per un modello che quel progetto non vede, il primo dei suoi
  `project_ids`.
- La chiave si chiama `lgw verify <data e ora>` e scade dopo il `--timeout` più 5 minuti.
- Il segreto resta in memoria: mai su disco, mai nell'uscita.
- Prima delle richieste, `lgw` aspetta che i nodi attivi abbiano applicato la versione
  corrente della configurazione, che comprende la chiave.
- Alla fine revoca le chiavi, anche dopo un errore. Se `lgw` muore prima, le chiavi
  scadono da sole.
- Le chiavi revocate restano nell'elenco, con il loro audit.

**Dove vanno le richieste.** Al nodo dello slot attivo, su `127.0.0.1`, alla porta che
`lgw status` mostra. Così DNS e certificati dell'URL pubblico non entrano nella verifica.
Caddy lo controllano già `lgw status` e `lgw diagnose`.

**I rifiuti per limite.** Anteprima e richiesta contano nei rate limit del progetto. Su un
`429`, `lgw` aspetta il `retry-after` e riprova una volta, entro il `--timeout`.

**Le ricevute.** Dopo le richieste, `lgw` legge `GET /usage/receipts` per la chiave, ogni
2 secondi, finché ha la ricevuta di ogni richiesta, entro il `--timeout`. Le ricevute che
non arrivano lasciano vuoti i loro campi, con l'avviso `verify.receipts_missing`.

**L'esito**, per ogni modello:

- l'anteprima: il codice d'errore del piano, se c'è, e le destinazioni pianificate,
  ognuna con deployment, `local` e traduzione;
- la richiesta: stato (`success`, `error`, `skipped`), stato HTTP, categoria d'errore;
- dalla ricevuta: `local` e i codici degli avvisi.

L'esito si salva in `verify/<data e ora>.json` nella cartella dell'installazione, senza
segreti. `lgw` tiene gli ultimi 20 file.

**Il confronto.** Il riferimento è l'esito salvato più recente, oppure il file dato con
`--baseline <file>`. Per ogni modello si confrontano:

- l'errore dell'anteprima;
- l'**insieme** delle destinazioni pianificate. L'insieme, non l'ordine: con la strategia
  `weighted` l'ordine cambia da una richiesta all'altra;
- lo stato della richiesta e la categoria d'errore;
- `local` e gli avvisi della ricevuta.

Il deployment del tentativo non si confronta, per lo stesso motivo dell'ordine.

| Caso | Esito |
| --- | --- |
| Un modello prima riusciva, ora fallisce (anteprima o richiesta) | **Regressione** |
| Un modello prima restava in casa, ora non più (`local` da vero a falso, nel piano o nella ricevuta) | **Regressione** |
| Un'altra differenza, oppure un modello sparito o nuovo | Avviso `verify.changed`, con il campo, il prima e il dopo |
| Un modello fallisce ora come prima, o è nuovo e fallisce | Avviso `verify.model_failing` |
| Nessun riferimento | Avviso `verify.no_baseline`: questo esito diventa il riferimento della volta dopo |

Con almeno una regressione il comando fallisce con `verify.regression`, l'elenco dei
modelli nei `details`, e il codice d'uscita nuovo **`8`**. Tornare indietro resta una
decisione: `lgw rollback` è H5, e la guida lo propone, non lo esegue da solo.

`lgw verify` richiede un'installazione dalla 0.6.0 in su, per anteprima e ricevute. Su una
più vecchia si ferma prima di ogni richiesta con `verify.unsupported`: un nodo vecchio
ignorerebbe `x-gateway-dry-run` e farebbe una richiesta vera. La configurazione resta
quella di prima, e `changed` è `false`.

### La guida e la sua prova

- **[aggiornamento.md](../install/aggiornamento.md):**
  - in «Prima di cominciare», `lgw verify --json` fissa il riferimento;
  - in «Verifica», lo stesso comando dopo `lgw upgrade`, con cosa fare per
    `verify.regression` e per gli avvisi.
- **[diagnosi.md](../install/diagnosi.md)** parte da `lgw diagnose --json`, con una
  tabella dei codici degli avvisi e di cosa fare.
- **`guide_check.py`** esegue questi blocchi contro l'Ollama finto. È il criterio
  d'uscita. Lì l'aggiornamento è alla stessa versione: il confronto non deve trovare né
  regressioni né differenze.
- Le regressioni, i rifiuti per limite, le ricevute in ritardo e l'Admin API che non
  risponde li provano i test di `lgw-cli`, con server finti.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| La diagnosi come endpoint dell'Admin API (`GET /installation/diagnosis`) | Scelta di Michele. È un contratto nuovo sul piano di controllo, e quando il piano di controllo è giù non risponde: proprio quando serve. La console può arrivarci dopo con la stessa forma |
| Richieste vere verso tutti i modelli | Scelta di Michele. La guida le farebbe eseguire a un agente senza chiedere, anche verso provider a pagamento |
| Solo l'anteprima | Non prova che il provider risponda dopo l'aggiornamento: credenziali, adattatore, rete del nodo nuovo |
| Una chiave data dall'operatore (`--key-file`, come `lgw confine`) | Un passo in più nella guida, un segreto in più da custodire, e il rischio di mescolare altro traffico nelle ricevute |
| Richieste eseguite dal nodo, come le prove di capacità | Un meccanismo nuovo su piano di controllo e nodo. Salterebbe autenticazione e ammissione, il percorso dei client veri, che è quello da verificare |
| La verifica dentro `lgw upgrade`, con il ritorno indietro automatico | Scelta di Michele. L'aggiornamento diventerebbe più lento, con richieste fatte senza chiedere. Il ritorno indietro automatico è una scelta forte: un modello rotto per un motivo esterno farebbe tornare indietro tutta l'installazione |
| Confrontare il deployment del tentativo | Con la strategia `weighted` cambia a ogni richiesta, e darebbe differenze finte |

## Conseguenze

- **Più facile:**
  - un agente ha lo stato in un documento solo, che si può anche condividere;
  - un aggiornamento ha una verifica con un prima e un dopo, modello per modello, che si
    ferma con un codice preciso.
- **Più difficile:**
  - Ogni verifica lascia chiavi revocate nell'elenco, con il loro audit. Lo mitigano il
    nome riconoscibile e la scadenza breve.
  - Un modello in casa caricato a freddo può metterci minuti
    ([domande aperte](../open-questions.md)). Il `--timeout` vale per tutta la verifica.
  - Con `--allow-remote` la verifica costa qualche token per modello.
  - Il nodo dello slot inattivo non partecipa alla verifica: lo misura l'aggiornamento
    dopo, quando diventa attivo.
- **Contratti che cambiano:**
  - in [lgw.md](../spec/lgw.md), i due comandi, i codici d'errore e degli avvisi, il
    codice d'uscita `8`;
  - nello schema dell'uscita di `lgw`, i `result` di `diagnose` e `verify`, con una
    versione minore nuova;
  - nessun cambiamento all'Admin API, all'API d'inferenza o allo snapshot.
- **Documenti da aggiornare:**
  - [lgw.md](../spec/lgw.md), [diagnosi.md](../install/diagnosi.md) e
    [aggiornamento.md](../install/aggiornamento.md);
  - [security.md](../security.md): la chiave temporanea e la diagnosi senza segreti;
  - il [glossario](../glossary.md);
  - la [roadmap](../roadmap.md#fase-84-operazioni-da-agente-fatta).
