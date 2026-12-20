# URL pubblico e TLS

**Scopo:** scegliere con la persona URL pubblico e TLS (punto di sosta **H1**), e sapere
cosa fare per DNS, certificati e un proxy davanti a Caddy.

Caddy è l'unico servizio raggiungibile da fuori. L'URL pubblico si sceglie
all'installazione e decide anche le porte di Caddy; `lgw` oggi non lo cambia dopo:
`install` con un altro URL risponde `install.options_differ`.

## Le tre scelte

| TLS | Quando | Cosa serve |
| --- | --- | --- |
| `acme` | L'host è raggiungibile da Internet con un nome DNS | Un record DNS (A o AAAA) del nome dell'URL verso l'host, e le porte 80 e 443 aperte da Internet: Let's Encrypt verifica il nome da lì. Caddy chiede e rinnova il certificato da solo |
| `files` | Il certificato viene da un'autorità aziendale, o l'host non è raggiungibile da Internet | Due file PEM sull'host: il certificato con la catena e la chiave privata. Li indicano `--tls-cert` e `--tls-key` |
| `off` | Davanti c'è un altro proxy che fa il TLS, o è una prova | Niente certificati. `install` avvisa con `tls.off` |

Prima di installare con `acme`, controlla che il nome risolva verso l'host:

```sh
. ~/lgw-guida/lgw.sh
getent hosts "$(printf %s "$LGW_URL" | sed -E 's#^[a-z]+://([^/:]+).*#\1#')"
```

Con `acme` l'indirizzo stampato deve essere quello pubblico dell'host. Con `off` e un URL
locale, come in una prova, va bene anche `127.0.0.1`.

## Il certificato con `files`

I due file restano dove sono: Caddy li legge da lì, in sola lettura. Per un certificato
rinnovato la persona sostituisce il contenuto dei due file allo stesso percorso, per
esempio con `cp`, poi Caddy va riavviato perché li rilegga. `lgw` oggi non ha un comando
per riavviare un servizio: si usa Docker, sul container di Caddy di questa installazione.

<!-- prova: caddy -->
```sh
. ~/lgw-guida/lgw.sh
docker ps --format '{{.Names}}' \
  --filter "label=com.docker.compose.project.working_dir=$LGW_DIR" \
  --filter label=com.docker.compose.service=caddy
```

Il comando stampa il nome di un solo container. Per riavviarlo, dopo aver sostituito i
file: `docker restart <nome>`. Le richieste in corso in quel momento si interrompono:
fallo in un momento tranquillo.

## Dietro un altro proxy

Con un proxy aziendale davanti (che fa il TLS) l'installazione usa `--tls off` e un URL
che il proxy raggiunge, per esempio `http://10.0.0.5:8080`. Poi servono due impostazioni:
- il proxy fra i **proxy fidati**, perché la console legga l'indirizzo vero dei client da
  quello che il proxy scrive, e non da quello che un client potrebbe scrivere;
- l'**indirizzo del gateway** che i client usano, cioè l'URL pubblico del proxy, che la
  console mostra nelle istruzioni per i client.

<!-- prova: proxy -->
```sh
. ~/lgw-guida/lgw.sh
proxy=10.0.0.1/32
gateway_url=https://gateway.example.com
lgw api GET /installation/settings --field /body > ~/lgw-guida/settings.json
lgw api PUT /installation/settings --body-file ~/lgw-guida/settings.json \
  --set "/trusted_proxies/-=\"$proxy\"" --set "/gateway_url=\"$gateway_url\"" \
  --if-match "$(lgw api GET /installation/settings --field /etag)" --field /status
```

**Risultato atteso:** `200`. `proxy` è l'indirizzo da cui il proxy si collega a Caddy,
con la sua rete (`/32` per un indirizzo solo). Il proxy deve aggiungere il client a
`X-Forwarded-For`, come fanno quasi tutti. Se scrive solo l'intestazione standard
`Forwarded`, aggiungi `--set '/client_address_header="forwarded"'`. Caddy mette in fondo
a entrambe l'indirizzo di chi si collega a lui, e il piano di controllo crede a quello che
sta prima solo se viene da un proxy fidato
([ADR-0047](../adr/0047-caddy-passa-la-catena-degli-indirizzi.md)).

## Verifica

L'URL pubblico risponde con la console:

```sh
. ~/lgw-guida/lgw.sh
curl -sS -o /dev/null -w '%{http_code}\n' "$LGW_URL/"
```

Stampa `200`.

## Se fallisce

- Con `acme`, `curl: (35)` o `(60)` nei primi minuti: il certificato non c'è ancora.
  I log di `caddy` dicono se Let's Encrypt non raggiunge l'host: DNS sbagliato, o porte 80
  e 443 chiuse da un firewall.
- `tls.files_invalid` durante `install`: certificato o chiave mancanti, scaduti o che non
  combaciano. La persona controlla i file.
- `port.in_use`: un altro servizio usa la porta di Caddy. Liberarla, o scegliere un'altra
  porta nell'URL, è una scelta della persona.
