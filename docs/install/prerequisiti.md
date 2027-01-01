# Prerequisiti

**Scopo:** sapere, prima di scaricare qualcosa, se l'host può ospitare il gateway.

## Prima di cominciare

- Hai una shell sull'host, con l'utente che userà `lgw`. Va bene root, oppure un utente
  che può usare Docker (nel gruppo `docker`).
- La persona ti ha indicato l'host (punto di sosta H1 di [INSTALL.md](../../INSTALL.md)).

## Cosa serve

| Cosa | Perché | Codice se manca |
| --- | --- | --- |
| Linux su amd64 (`x86_64`) | Le immagini e `lgw` esistono solo per amd64 | `os.unsupported` |
| Docker, con il demone attivo e usabile dall'utente | Tutti i servizi girano in container | `docker.missing`, `docker.unreachable` |
| Il plugin compose, almeno 2.20.0 | `lgw` gestisce i servizi con `docker compose` | `compose.missing` |
| 2 GiB liberi nella cartella dell'installazione (`/opt/lgw`) e 3 GiB per Docker | Database, backup, log e immagini di una installazione piccola | `disk.insufficient` |
| Le porte di Caddy libere: 80 e 443 con TLS, quella dell'URL senza | Caddy è l'unico servizio raggiungibile da fuori | `port.in_use` |
| `curl`, `sha256sum` e `awk` | Per scaricare `lgw` e verificarlo | |

Se questa rete esce solo da un proxy aziendale, leggi prima
[proxy-in-uscita.md](proxy-in-uscita.md): il proxy va dato a `lgw` e anche a Docker.

## Comandi

```sh
uname -sm
docker version --format '{{.Server.Version}}'
docker compose version --short
command -v curl sha256sum awk
```

## Risultato atteso

- `uname -sm` stampa `Linux x86_64`.
- `docker version` stampa la versione del server, senza errori di permesso.
- `docker compose version --short` stampa una versione da 2.20.0 in su.
- `command -v` stampa tre percorsi.

## Verifica

Il controllo completo lo fa `lgw check`, dopo il download di `lgw`
([installazione.md](installazione.md#controllare-lhost)): prova anche porte, spazio e
registro delle immagini, e riporta tutto quello che manca in una volta.

## Se fallisce

- **Docker o compose mancano, o sono troppo vecchi.** Installare pacchetti cambia l'host:
  chiedi alla persona (H1). La procedura ufficiale per ogni distribuzione è su
  <https://docs.docker.com/engine/install/>, e porta anche il plugin compose.
- **`permission denied` sul socket di Docker.** L'utente non è nel gruppo `docker`.
  Aggiungerlo dà a quell'utente un accesso pari a root: è una scelta della persona (H1),
  con `sudo usermod -aG docker <utente>`.
  Il gruppo vale per le sessioni aperte dopo: se la tua era già aperta, chiedi alla
  persona di riavviarla, poi ripeti i comandi di questa pagina.
- **Un'architettura diversa da `x86_64`.** Non c'è un'installazione possibile: riportalo
  alla persona.
