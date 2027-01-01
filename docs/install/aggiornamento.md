# Aggiornamento

**Scopo:** passare a una versione nuova senza fermare il traffico, controllare che i
modelli rispondano come prima, e tornare indietro se serve.

## Prima di cominciare

<!-- x-release-please-start-version -->
- La persona ti ha indicato la versione nuova, nella forma `X.Y.Z`, per esempio `0.20.0`.
  Si aggiorna solo in avanti.
- Hai letto le note del rilascio nuovo, sulla sua pagina GitHub: dicono se cambia
  qualcosa per chi installa. Se chiedono una scelta o un'azione della persona, chiedila
  prima di aggiornare.
- L'installazione è in salute: in `lgw status --json` ogni servizio dello slot acceso,
  e quelli fuori dagli slot, sono `running`.

<!-- x-release-please-end -->

## Cosa fa `upgrade`

1. Se il `lgw` in esercizio è di un'altra versione, scarica dal rilascio quello della
   versione nuova, ne verifica il checksum e gli passa il comando.
2. Scarica le immagini nuove e fa un backup del database in `$LGW_DIR/backups/`.
3. Aggiorna il piano di controllo, che applica le migrazioni del database, poi avvia un
   nodo della versione nuova nello slot libero. Quando è pronto, il traffico passa a
   quello, e lo slot vecchio si ferma. Nessuna richiesta va persa.

## Tracce opzionali

Un aggiornamento senza opzioni per le tracce conserva il collector registrato.
Nelle vecchie installazioni rimangono spente. Se il vecchio `lgw` non conosce le
opzioni, completa prima l'aggiornamento ordinario. Poi, solo su richiesta della
persona, usa il nuovo `bin/lgw` con la versione installata in `LGW_VERSION`.

Dopo `. ~/lgw-guida/lgw.sh` scegli il comando secondo la richiesta della persona.

- Per attivare le tracce o cambiare collector usa
  `lgw upgrade --to "$LGW_VERSION" --otel-traces-endpoint https://collector.example.org:4318/v1/traces --json`
  con l'URL [scelto all'installazione](installazione.md#le-scelte).
- Per spegnerle usa `lgw upgrade --to "$LGW_VERSION" --no-otel-traces --json`.

Aggiorna anche `LGW_EXTRA` nelle scelte per le successive esecuzioni di `install`.
Il cambio passa all'altro slot senza un nuovo backup alla stessa versione. Se si
interrompe, ripeti il comando. Fino al ritiro dello slot precedente possono ancora
arrivare span al vecchio collector. Controlla in `lgw status` lo slot attivo e nel
collector i due servizi `lgw-gateway` e `lgw-bifrost`. Se il piano di `rollback`
indica un collector precedente, verifica con la persona che sia ancora autorizzato
prima di confermare. Uno stato precedente senza collector spegne le tracce.

Il proxy aziendale si cambia allo stesso modo: [proxy-in-uscita.md](proxy-in-uscita.md#cambiarlo-o-toglierlo).

## Aggiornare

Prima scrivi la versione nuova fra le scelte, al posto di quella installata:

<!-- x-release-please-start-version -->
<!-- prova: versione -->
```sh
sed -i 's/^LGW_VERSION=.*/LGW_VERSION=0.20.0/' ~/lgw-guida/scelte.env
```
<!-- x-release-please-end -->

Poi scarica la guida e `lgw` della versione nuova: ripeti il blocco di
[Scaricare `lgw`](installazione.md#scaricare-lgw). Se li hai già scaricati con il blocco
delle note del rilascio, ripeti solo `~/lgw-guida/lgw version --json`. Se la pagina
`aggiornamento.md` di `~/lgw-guida/guida-<versione>/` dice altro, segui quella.

Prima di aggiornare, prova i modelli e fissa il riferimento del confronto. `lgw verify`
manda a ogni modello logico abilitato un'anteprima e una richiesta piccola, con una
chiave temporanea che revoca alla fine, e salva l'esito in `$LGW_DIR/verify/`. Usa il
`lgw` appena scaricato: quello in esercizio può essere di una versione senza `verify`.

<!-- prova: verifica-prima -->
```sh
. ~/lgw-guida/lgw.sh
~/lgw-guida/lgw --dir "$LGW_DIR" verify --json
```

**Risultato atteso:** `"ok": true`, un elemento di `result.models` per modello, e l'esito
salvato in `result.saved_to`. Alla prima verifica c'è `verify.no_baseline`, normale.
`verify.remote_skipped` vuol dire che un modello servito fuori casa ha avuto solo
l'anteprima: la richiesta vera costa qualche token, e parte solo con `--allow-remote`,
se la persona lo chiede. Con `verify.model_failing` un modello fallisce già prima
dell'aggiornamento: riportalo alla persona, che decide se aggiornare lo stesso.
`verify.unsupported` (codice 6) vuol dire un'installazione precedente alla 0.6.0: vai
avanti, la prima verifica sarà quella dopo. `verify.regression` (codice 8) confronta con
una verifica più vecchia: qualcosa si è rotto da allora, e non per l'aggiornamento.
Fermati e riporta alla persona `error.details.models`.

Poi aggiorna:

```sh
. ~/lgw-guida/lgw.sh
lgw upgrade --to "$LGW_VERSION" --json
```

**Risultato atteso:** `"ok": true`, con `result.from`, `result.to`, lo slot ora attivo
(`result.active_slot`) e il backup fatto (`result.backup`). `lgw_version` è la versione
nuova: l'uscita è del `lgw` nuovo. Senza Valkey c'è l'avviso
`limits.per_node_during_upgrade`, normale. Con la versione già installata il comando non
fa nulla e risponde `changed: false`. Un aggiornamento interrotto si riprende ripetendo
lo stesso comando.

## Verifica

```sh
. ~/lgw-guida/lgw.sh
lgw status --json
```

`result.version` è la versione nuova, e i servizi sono `running`, tranne quelli dello
slot spento. Poi confronta i modelli con la verifica di prima dell'aggiornamento:

<!-- prova: verifica-dopo -->
```sh
. ~/lgw-guida/lgw.sh
lgw verify --json
```

**Risultato atteso:** `"ok": true`. `result.baseline` è la verifica di prima, con la
versione vecchia in `installation_version`, e ogni modello ha `comparison.status`
`same`. Subito dopo l'aggiornamento il comando può aspettare un minuto e mezzo: il nodo
dello slot spento conta fra i nodi attivi finché non sparisce. Con `verify.changed` un
modello è diverso senza regressioni, per esempio una destinazione che ora traduce:
riporta alla persona `comparison.changes`. Con `verify.regression` (codice 8) un modello
che prima riusciva, o restava in casa, ora no: riporta alla persona modelli e campi di
`error.details.models`, e proponi di [tornare indietro](#tornare-indietro).

Per vedere il gateway rispondere a un client, rifai anche la
[prima richiesta](chiavi-e-client.md#la-prima-richiesta).

Le richieste fallite si contano nei [consumi di oggi](chiavi-e-client.md#verifica): ogni
periodo ha `requests` ed `errors`, il più fine è l'ora (`&granularity=hour`). Gli errori
dell'ora dell'aggiornamento comprendono anche quelli che non dipendono da lui, come un
`504` di un modello lento. Mentre il nodo vecchio si ritira, `lgw logs` mostra le
righe `retiring:`, e alla fine `every event delivered to the control plane before
stopping`: anche i consumi delle sue ultime richieste sono arrivati.

## Tornare indietro

`rollback` torna alla versione di prima dell'ultimo `upgrade`. Se il piano di controllo
nuovo ha migrato il database, ripristina anche il backup fatto da `upgrade`: le modifiche
fatte dopo, come chiavi create o consumi, si perdono. È un punto di sosta **H5**: prima
mostri il piano, poi esegui solo con il sì della persona.

<!-- prova: salta -->
```sh
. ~/lgw-guida/lgw.sh
lgw rollback --json
```

L'uscita è `confirmation.required` (codice 3). `error.message` dice se il database
verrà ripristinato, e `error.details.plan` elenca i passi. Mostrali alla persona; con il
suo sì:

<!-- prova: salta -->
```sh
. ~/lgw-guida/lgw.sh
lgw rollback --confirm --json
```

**Risultato atteso:** `"ok": true`, con `result.to` alla versione di prima e
`result.database_restored`. Riporta anche `LGW_VERSION` in `~/lgw-guida/scelte.env` a
quella versione, come sopra. Un secondo `rollback` risponde `rollback.no_previous`: per
tornare avanti si usa di nuovo `upgrade`.

## Se fallisce

- `node.not_ready`: il nodo nuovo non è diventato pronto, e il traffico è rimasto sullo
  slot vecchio. Guarda i log dello slot di `error.details.slot`, poi ripeti lo stesso
  `upgrade`. Da `lgw verify`, i nodi non hanno applicato in tempo la configurazione con
  le chiavi della verifica: guarda `lgw diagnose --json`, poi ripeti.
- `verify.regression`: sopra, in [Verifica](#verifica). Tornare indietro è una decisione
  della persona.
- `release.not_found`, `release.unauthorized`, `release.checksum_mismatch`,
  `registry.unauthorized`: [diagnosi.md](diagnosi.md).
- `upgrade.older_version`: per tornare indietro si usa `rollback`, sopra.
