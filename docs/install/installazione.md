# Installazione

**Scopo:** scaricare `lgw`, controllare l'host e installare il gateway.

## Prima di cominciare

- L'host ha i [prerequisiti](prerequisiti.md).
- Hai le risposte della persona al punto di sosta **H1** ([INSTALL.md](../../INSTALL.md)):
  - la versione da installare, per esempio `0.3.0` dall'indirizzo del rilascio
    `.../releases/tag/v0.3.0`;
  - l'URL pubblico, con il DNS che già punta all'host se il TLS è `acme`;
  - il TLS: `acme` (Caddy chiede il certificato a Let's Encrypt), `files` (certificato e
    chiave in due file sull'host) o `off` (solo HTTP: dietro un altro proxy che fa il TLS,
    o per una prova);
  - l'email dell'amministratore, con cui entrerà nella console;
  - la cartella dell'installazione: `/opt/lgw`, salvo scelta diversa;
  - finché il repository è privato, i due token, scritti dalla persona nei file di
    `~/lgw-input/` ([sotto](#i-token)).

## Le scelte

Scrivi le risposte di H1 in `~/lgw-guida/scelte.env`, sostituendo i valori di esempio.
Il file non contiene segreti.

<!-- prova: scelte -->
```sh
mkdir -p ~/lgw-guida ~/lgw-input
chmod 700 ~/lgw-input
cat > ~/lgw-guida/scelte.env <<'EOF'
LGW_VERSION=0.3.0
LGW_DIR=/opt/lgw
LGW_URL=https://gateway.example.com
LGW_TLS=acme
LGW_ADMIN_EMAIL=admin@example.com
LGW_EXTRA=""
EOF
```

`LGW_EXTRA` porta le opzioni facoltative di `install`, separate da spazi e tra virgolette
doppie, con percorsi senza spazi: per esempio `LGW_EXTRA="--valkey"`.

| Caso | Da aggiungere a `LGW_EXTRA` |
| --- | --- |
| TLS `files` | `--tls-cert /percorso/del/certificato.pem --tls-key /percorso/della/chiave.pem` |
| TLS `acme`, con un'email per gli avvisi di Let's Encrypt | `--acme-email persona@example.com` |
| Un PostgreSQL esterno invece di quello della compose | `--database-url-file $HOME/lgw-input/database-url`, con l'URL scritto dalla persona in quel file |
| Più nodi, o limiti esatti durante gli aggiornamenti | `--valkey` |

Poi crea `~/lgw-guida/lgw.sh`, uguale per tutti. Ogni blocco di comandi della guida
comincia leggendolo: rilegge le scelte e definisce `lgw`, che prima dell'installazione è
il binario scaricato e dopo è quello della versione in esercizio.

```sh
cat > ~/lgw-guida/lgw.sh <<'EOF'
# Read at the start of every block of the guide: the choices and the lgw command.
. ~/lgw-guida/scelte.env
lgw() {
  if [ -x "$LGW_DIR/bin/lgw" ]; then "$LGW_DIR/bin/lgw" --dir "$LGW_DIR" "$@"
  else ~/lgw-guida/lgw --dir "$LGW_DIR" "$@"; fi
}
EOF
```

Se `LGW_DIR` non si può creare con l'utente che usi, per esempio `/opt/lgw` senza root,
chiedi alla persona (H1) di crearla per te:
`sudo install -d -m 750 -o "$(id -un)" -g "$(id -gn)" /opt/lgw`.

## I token

Finché repository, rilasci e immagini sono privati servono due token GitHub, tutti e due
di sola lettura ([ADR-0046](../adr/0046-due-token-di-sola-lettura.md)). Li crea la
persona e li scrive sull'host, ognuno nel suo file: tu non li vedi. Dalle impostazioni
del suo account GitHub, in **Developer settings → Personal access tokens**:

| File | Token | Come si crea |
| --- | --- | --- |
| `~/lgw-input/registry-token` | Classico, per le immagini | **Tokens (classic) → Generate new token (classic)**, con il solo scope `read:packages` |
| `~/lgw-input/releases-token` | Fine-grained, per scaricare `lgw` e per gli aggiornamenti | **Fine-grained tokens → Generate new token**: proprietario del repository, **Only select repositories** con solo questo repository, e in **Repository permissions** solo **Contents: Read-only** |

Per scrivere un file senza che il token passi dalla conversazione, la persona usa il suo
terminale: `umask 077; cat > ~/lgw-input/registry-token`, incolla il token, poi `Ctrl-D`.

Controlla che i file ci siano, senza aprirli:

```sh
stat -c '%a %s %n' ~/lgw-input/registry-token ~/lgw-input/releases-token
```

Ogni riga deve dire `600` e una dimensione maggiore di zero. Un repository pubblico non ha
bisogno di token: allora togli le due opzioni `--...-token-file` dai comandi di questa
pagina.

## Scaricare `lgw`

Il binario viene dal rilascio della versione scelta, insieme alla guida della stessa
versione (`guida.tar.gz`) e a `SHA256SUMS`: li usi solo se i checksum corrispondono. Il
token passa a `curl` da stdin, mai nella riga di comando, e `curl` non lo porta all'host
dei file dove GitHub rinvia il download.

```sh
. ~/lgw-guida/lgw.sh
cd ~/lgw-guida && (
  set -eu
  repo=MichelePolo/LLMEnterpriseGateway
  github() {
    printf 'header = "Authorization: Bearer %s"\n' "$(cat ~/lgw-input/releases-token)" |
      curl --config - -fsSL "$@"
  }
  github -H 'Accept: application/vnd.github+json' -o release.json \
    "https://api.github.com/repos/$repo/releases/tags/v$LGW_VERSION"
  # The API URL of an asset, from its name: in each asset "url" comes before "name".
  asset() {
    awk -v want="\"name\": \"$1\"," '
      /"url": ".*\/releases\/assets\/[0-9]+"/ { url = $2 }
      index($0, want) && url != "" { gsub(/[",]/, "", url); print url; exit }' release.json
  }
  for name in lgw guida.tar.gz SHA256SUMS; do
    github -H 'Accept: application/octet-stream' -o "$name" "$(asset "$name")"
  done
  sha256sum -c SHA256SUMS
  chmod 755 lgw
  tar -xzf guida.tar.gz
)
~/lgw-guida/lgw version --json
```

**Risultato atteso:** `sha256sum` stampa `lgw: OK` e `guida.tar.gz: OK`, e `lgw version`
risponde con `"ok": true` e `result.lgw` uguale alla versione scelta. La guida di quella
versione è in `~/lgw-guida/guida-<versione>/`, ed è quella da seguire.

## Controllare l'host

`check` prova tutto senza cambiare nulla, con le stesse opzioni di `install`, e riporta
ogni controllo anche dopo il primo che non passa.

```sh
. ~/lgw-guida/lgw.sh
lgw check --json --public-url "$LGW_URL" --tls "$LGW_TLS" \
  --admin-email "$LGW_ADMIN_EMAIL" \
  --registry-token-file ~/lgw-input/registry-token \
  --releases-token-file ~/lgw-input/releases-token $LGW_EXTRA
```

**Risultato atteso:** `"ok": true`. Altrimenti `result.checks` elenca ogni controllo con
il suo esito: sistema quelli falliti con [diagnosi.md](diagnosi.md), dal codice di ognuno,
e ripeti `check` finché passa.

## Installare

```sh
. ~/lgw-guida/lgw.sh
lgw install --json --public-url "$LGW_URL" --tls "$LGW_TLS" \
  --admin-email "$LGW_ADMIN_EMAIL" \
  --registry-token-file ~/lgw-input/registry-token \
  --releases-token-file ~/lgw-input/releases-token $LGW_EXTRA
```

`install` scarica le immagini, genera i segreti in `$LGW_DIR/secrets/`, avvia i servizi e
fa il primo avvio. Può durare qualche minuto. Si può ripetere: su un'installazione a metà
riprende da dove si era fermato, su una completa non rifà nulla.

**Risultato atteso:** `"ok": true`, con `result.version` uguale alla versione scelta e
`result.setup_completed` a `true`. Con `--tls off` l'uscita ha l'avviso `tls.off`, che
ricorda di usarlo solo dietro un proxy che fa il TLS o per una prova.

## Verifica

```sh
. ~/lgw-guida/lgw.sh
lgw status --json
```

Ogni servizio di `result.services` è `running`, e quelli con un controllo di prontezza
hanno `ready: true`. Fanno eccezione il nodo e il Bifrost dello slot spento, `missing`
(dopo un aggiornamento `stopped`): lo slot acceso è `result.active_slot`. Bifrost può
restare `starting` fino a mezzo minuto dopo l'avvio: ripeti il blocco. L'URL pubblico risponde: con un browser mostra la console.

## Se fallisce

- Il comando risponde con un `error.code`: segui la sua riga in [diagnosi.md](diagnosi.md),
  poi ripeti lo stesso comando.
- `install.options_differ`: la cartella ha già un'installazione con opzioni diverse. Non
  cambiare le opzioni per farlo passare: chiedi alla persona quale installazione vuole.
- Il download di `lgw` fallisce con `404`: la versione non esiste, o il token dei rilasci
  non vede il repository. Con `401`: il token non è valido o è scaduto, e la persona ne
  scrive uno nuovo nello stesso file.

Dopo: [primo-avvio.md](primo-avvio.md).
