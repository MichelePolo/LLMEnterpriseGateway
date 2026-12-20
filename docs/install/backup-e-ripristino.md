# Backup e ripristino

**Scopo:** copiare il database, e riportarlo al contenuto di un backup.

## Prima di cominciare

- L'installazione è avviata: `backup` non avvia servizi.
- Il database contiene tutta la configurazione, le chiavi (solo la loro impronta), i
  consumi e l'audit. Le chiavi dei provider sono cifrate con la chiave master
  dell'installazione, che sta in `$LGW_DIR/secrets/` e non nel backup: un backup si
  ripristina su questa installazione.

## Un backup

```sh
. ~/lgw-guida/lgw.sh
f="$LGW_DIR/backups/$(date -u +%Y%m%dT%H%M%SZ)-guida.dump"
lgw backup --out "$f" --json && printf '%s\n' "$f" > ~/lgw-guida/backup
```

**Risultato atteso:** `"ok": true`, con il file in `result.file` e permessi `600`.
`~/lgw-guida/backup` ricorda il file, per il ripristino. `backup` non sovrascrive mai un
file che esiste.

Il backup resta sull'host: copiarlo altrove, e quando, è una scelta della persona. Anche
`upgrade` ne fa uno, prima di cambiare il database, e `restore` uno di sicurezza prima di
ripristinare: tutti stanno in `$LGW_DIR/backups/`.

## Il ripristino

Riporta il database al contenuto di un backup: le modifiche fatte dopo si perdono. È un
punto di sosta **H5**: prima mostri il piano, poi esegui solo con il sì della persona.
Il backup deve essere di questa versione o di una precedente.

Il file da ripristinare è quello di `~/lgw-guida/backup`, l'ultimo fatto con la guida.
Se la persona ne vuole un altro, mostrale l'elenco:

```sh
. ~/lgw-guida/lgw.sh
ls -lt "$LGW_DIR"/backups/
```

e scrivi quello che sceglie al posto dell'ultimo:
`printf '%s\n' "<file>" > ~/lgw-guida/backup`, con il percorso intero. Poi il piano:

<!-- prova: conferma -->
```sh
. ~/lgw-guida/lgw.sh
lgw restore "$(cat ~/lgw-guida/backup)" --json
```

L'uscita è `confirmation.required` (codice 3), con il piano in `error.details.plan`.
Mostralo alla persona; con il suo sì:

```sh
. ~/lgw-guida/lgw.sh
lgw restore "$(cat ~/lgw-guida/backup)" --confirm --json
```

`restore` fa prima una copia di sicurezza del database com'è. Poi sostituisce il
contenuto in una sola transazione: se qualcosa va storto, il database resta com'era.
Infine riavvia il piano di controllo e passa a un nodo nuovo. Il traffico continua per
tutto il tempo, con la configurazione di prima fino al passaggio.

**Risultato atteso:** `"ok": true`, con il file ripristinato in `result.file` e la copia
di sicurezza in `result.safety_backup`.

## Verifica

```sh
. ~/lgw-guida/lgw.sh
lgw status --json
```

I servizi sono `running`, tranne quelli dello slot spento, e i dati sono quelli del
backup.

## Se fallisce

- `backup.not_found`: il file non esiste o non è un backup di `lgw`.
- `database.not_ready`: il PostgreSQL della compose è fermo o non è pronto. Guarda
  `lgw status --json` e i log di `postgres`.
- `node.not_ready`: il nodo nuovo non è diventato pronto. Ripetere lo stesso `restore`,
  con lo stesso file, dà lo stesso database.
