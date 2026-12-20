# Disinstallazione

**Scopo:** togliere il gateway dall'host, tenendo i dati o no.

## Prima di cominciare

- La persona ti ha chiesto di disinstallare, e ti ha detto se i dati vanno tenuti.
- Se i dati vanno buttati ma servono altrove, fai prima un backup
  ([backup-e-ripristino.md](backup-e-ripristino.md)) e copialo fuori dalla cartella:
  `--purge-data` toglie anche `$LGW_DIR/backups/`.

## Tenere i dati

Ferma e toglie i container. Database, segreti e backup restano: `install` con le stesse
opzioni riporta l'installazione com'era.

```sh
. ~/lgw-guida/lgw.sh
lgw uninstall --json
```

**Risultato atteso:** `"ok": true` e `result.data_removed` a `false`.

## Togliere tutto

Toglie anche database, volumi, backup e segreti: non si torna indietro. È un punto di
sosta **H5**. Un database esterno, scelto con `--database-url-file`, non lo tocca.

<!-- prova: conferma -->
```sh
. ~/lgw-guida/lgw.sh
lgw uninstall --purge-data --json
```

L'uscita è `confirmation.required` (codice 3), con il piano in `error.details.plan`.
Mostralo alla persona; con il suo sì:

```sh
. ~/lgw-guida/lgw.sh
lgw uninstall --purge-data --confirm --json
```

**Risultato atteso:** `"ok": true` e `result.data_removed` a `true`. La cartella
`$LGW_DIR` resta, vuota: anche `bin/lgw` è tolto, e i comandi della guida tornano a usare
`~/lgw-guida/lgw`.

Restano anche i file della guida, `~/lgw-guida/`, e quelli della persona,
`~/lgw-input/`, con i token: toglierli è una scelta della persona, che può anche
revocare i token su GitHub.

## Se fallisce

- `install.not_found`: nella cartella non c'è un'installazione, o è già stata tolta del
  tutto.
- `install.locked`: un altro `lgw` lavora sull'installazione. Aspetta che finisca.
