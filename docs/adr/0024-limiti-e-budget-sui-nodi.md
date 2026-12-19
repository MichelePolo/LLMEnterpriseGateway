# ADR-0024: Limiti e budget applicati sui nodi, spesa ricalcolata dal ledger

- **Stato:** Accettato; in parte superato da [ADR-0042](0042-richieste-contate-nello-store-all-ammissione.md)
- **Data:** 2026-12-13
- **Decisori:** Michele Polo (scelte 3A e 4A della fase 6.4)

## Contesto

La fase 6.4b porta budget e rate limit su organizzazione, progetto e chiave. Il controllo
deve stare sul nodo, in memoria, senza attese di rete sul percorso caldo (invarianti 4 e 5);
con più nodi i conteggi vanno condivisi ([ADR-0011](0011-store-contatori-protocollo-redis.md)).
Un budget deve sopravvivere al riavvio di un nodo e non può azzerarsi solo perché lo store
dei contatori è vuoto o assente. Il costo di ogni richiesta lo calcola già il nodo
([ADR-0023](0023-costi-listini-e-valuta.md)) e il ledger lo conserva
([ADR-0012](0012-ledger-consumi-postgresql.md)).

## Decisione

**Ogni livello conta per conto suo, il nodo decide da solo, la spesa del periodo viene dal
ledger più quello che i nodi hanno contato dopo.**

- **Cascata.** Una richiesta passa se c'è spazio nei limiti della chiave, del suo progetto e
  dell'organizzazione: il budget di un progetto è condiviso da tutte le sue chiavi. Un
  livello non può chiedere più del livello sopra a parità di periodo (budget) o di metrica e
  finestra (rate limit): l'Admin API rifiuta con `422 limit_exceeds_parent`. Un padre può
  scendere sotto i figli: vale comunque il suo limite.
- **Rate limit a finestra fissa** (`window_seconds`), per richieste e token in ingresso, in
  uscita e totali. Le richieste contano all'ammissione, i token a risposta finita. Le
  richieste contemporanee contano per nodo.
- **Budget per periodo di calendario in UTC**: giorno, settimana ISO (dal lunedì), mese. A
  spesa raggiunta la richiesta riceve `429` con `Retry-After` fino al periodo successivo
  (`on_exhausted: block`), oppure passa e il nodo lo registra nei log (`alert_only`). Le
  richieste già ammesse possono sforare: il costo si conosce solo alla fine.
- **Spesa di base dal ledger.** Ogni 15 secondi, e subito quando compare un budget nuovo,
  il nodo scarica `GET /distribution/v1/spend`: la spesa di ogni budget dall'inizio del
  periodo fino a `cutoff`, un minuto prima dell'ora del piano di controllo, allineato a 10
  secondi. Il nodo aggiunge quello che è stato speso dopo `cutoff`, in secchi da 10 secondi.
  Il minuto di margine copre gli eventi ancora nel buffer dei nodi: ogni costo si conta una
  volta sola, nel ledger o nei secchi.
- **Store condiviso facoltativo.** Con `GATEWAY_COUNTER_STORE_URL` un task di sfondo, ogni
  secondo, aggiunge allo store quello che il nodo ha contato e rilegge il totale di tutti i
  nodi: finestre dei rate limit e secchi di spesa (da 10 secondi e orari). Fra due
  sincronizzazioni il nodo somma al totale letto quello che ha contato lui. Se lo store cade,
  ogni nodo torna ai propri conteggi.
- Senza piano di controllo il nodo conta solo i propri secchi dall'inizio del periodo.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Spesa solo nello store dei contatori | Si azzera se lo store si svuota; con un nodo e senza store si azzererebbe a ogni riavvio |
| Controllo sincrono sullo store a ogni richiesta | Latenza di rete sul percorso caldo e dipendenza dura dallo store |
| Token bucket per i rate limit | Più difficile da sommare fra nodi; la finestra fissa si condivide con un solo `INCRBY` per finestra |
| Budget calcolato dal piano di controllo e spinto nello snapshot | Ritardo di almeno un ciclo di compilazione e uno snapshot nuovo per ogni richiesta che sposta la spesa |

## Conseguenze

- Sforamento accettato: le richieste in volo, quello che un nodo ammette prima della prima
  sincronizzazione su una chiave appena vista, e senza store il minuto fra `cutoff` e il
  riavvio di un nodo.
- Le soglie di avviso dei budget (`alert_thresholds`) sono salvate ma non producono ancora
  eventi ([open-questions.md](../open-questions.md)).
- Contratti: Admin API `Limits`, `EffectiveSettings`, `SettingsPreview`
  ([spec/admin-api.md](../spec/admin-api.md)), Distribution API 0.3.0 con
  `GET /distribution/v1/spend`.
