# ADR-0048: Ricaricare Caddy e cambiare l'URL pubblico dopo l'installazione

- **Stato:** Accettato
- **Data:** 2026-12-20
- **Decisori:** Michele Polo (richiesta del 2026-12-20: sistemare i limiti rimasti della
  guida d'installazione; accettato il 2026-12-20)

Aggiunge due comandi a quelli dell'[ADR-0044](0044-comando-lgw.md), per l'installazione
dell'[ADR-0043](0043-installazione-di-produzione-con-caddy-e-slot.md). Il resto dei due ADR
resta com'è.

## Contesto

La guida d'installazione ha lasciato due limiti fra le
[domande aperte](../open-questions.md#installazione):

- **Un certificato `files` rinnovato non entra in uso da solo.** Caddy legge i file
  all'avvio, e il Caddyfile ha `admin off`: niente lo fa rileggere, se non riavviare il
  container con `docker restart`, che interrompe le richieste in corso. In più `lgw` monta
  i due file uno per uno, e Docker lega un file montato al suo inode: chi rinnova
  scrivendo un file nuovo e rinominandolo, o spostando un link simbolico come fa certbot,
  lascia al container il certificato vecchio, finché non viene ricreato.
- **L'URL pubblico non cambia dopo l'installazione.** `install` con un altro URL risponde
  `install.options_differ`. L'URL decide il Caddyfile e le sue porte, l'ambiente del
  piano di controllo (`GATEWAY_PUBLIC_URL`: redirect URI dell'OIDC, cookie sicuri,
  origine della console e della chat) e, la prima volta, `gateway_url`. Rifare
  l'installazione non è una strada: le chiavi dei provider sono cifrate con la chiave
  master, che sta in `secrets/` e non nel backup.

Una prova con l'immagine di Caddy dell'installazione (2.11.9, il 2026-12-20) ha mostrato
che `caddy reload --force`, verso un'API di amministrazione su un socket Unix dentro il
container, rilegge i certificati senza interrompere una risposta in streaming già in corso.

## Decisione

**`lgw` copia i certificati in una cartella sua e fa ricaricare Caddy dal socket di
amministrazione. Due comandi nuovi usano questo meccanismo: `reload` rilegge i certificati,
`reconfigure` cambia URL pubblico e TLS.**

**Caddy.**
- Il Caddyfile ha `admin unix//<percorso nel container>` al posto di `admin off`. Il
  socket sta nel filesystem del container: lo raggiunge solo chi può fare `docker exec`,
  cioè chi potrebbe già fare tutto. Nessuna porta in più.
- Con `files`, `lgw` controlla i due file come oggi (`tls.files_invalid`), poi li copia in
  `secrets/tls/`, scrivendo un file temporaneo e rinominandolo. Caddy monta la cartella,
  non i singoli file, e vede sempre le copie nuove. I file originali restano dove sono e
  `state.json` ne ricorda il percorso: sono la fonte da cui `reload` ricopia.
- Un certificato che non passa il controllo non arriva a Caddy, che continua con quello
  che ha.
- Anche `upgrade` ricarica Caddy invece di ricrearlo, quando cambiano solo il Caddyfile o
  le copie dei certificati. Caddy riparte solo se cambiano la sua immagine o i suoi
  volumi; un Caddy che non accetta la ricarica, come quello delle versioni con
  `admin off`, viene ricreato come prima.

**`lgw reload`.** Nessuna opzione, nessuna conferma, si può ripetere.
- Con `files` ricontrolla e ricopia i certificati.
- Fa ricaricare a Caddy il Caddyfile e i certificati (`caddy reload --force` dentro il
  container). Le connessioni aperte finiscono le loro richieste con la configurazione di
  prima.
- È il comando da mettere nel hook di rinnovo, per esempio il `--deploy-hook` di certbot.
- Un Caddy fermo, o che rifiuta la configurazione, è `caddy.not_ready` (uscita 5).

**`lgw reconfigure`.** Opzioni: `--public-url`, `--tls`, `--tls-cert`, `--tls-key`,
`--acme-email`, con le regole di `install`. Quelle non date restano come sono.
- Senza `--confirm` mostra il piano ed esce con `confirmation.required`, come un punto di
  sosta H5. Il cambio è reversibile, ma tocca chi sta fuori: i client con l'URL vecchio,
  l'identity provider, le sessioni della console. La persona lo deve approvare.
- Il piano dice: URL e porte prima e dopo; se `gateway_url` cambia; il nuovo redirect URI
  dell'OIDC, da registrare nell'identity provider; che il piano di controllo riparte
  mentre il traffico continua.
- Con `--confirm`:
  - controlla le opzioni come `check`, con le porte nuove libere o già di Caddy;
  - scrive il Caddyfile, i certificati e l'ambiente del piano di controllo;
  - riavvia il piano di controllo e ne aspetta la prontezza; intanto i nodi servono con
    l'ultimo snapshot (invariante 5);
  - fa ricaricare Caddy, che apre le porte nuove e chiude le vecchie senza riavviarsi;
  - porta `gateway_url` al nuovo URL se era quello vecchio. Un valore diverso, scelto
    dalla console, resta;
  - scrive `state.json` per ultimo. Un `reconfigure` interrotto si riprende ripetendo lo
    stesso comando.
- Opzioni uguali a quelle in esercizio: `changed: false`, nulla da fare.
- Con un identity provider configurato, il risultato porta l'avviso
  `oidc.redirect_uri_changed` con il nuovo redirect URI.
- `install` con opzioni diverse continua a rispondere `install.options_differ`. Quando le
  differenze sono solo fra queste opzioni, il rimedio indica `reconfigure`.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| `docker restart` di Caddy, come oggi nella guida | Interrompe le richieste in corso, anche gli stream lunghi delle CLI di coding. Con i file montati uno per uno, inoltre, un rinnovo per rinomina o con link simbolico arriva solo ricreando il container |
| API di amministrazione di Caddy su una porta di loopback | Con la rete dell'host, ogni utente locale potrebbe riconfigurare Caddy. Il socket nel container non apre nulla |
| Montare la cartella dei certificati della persona invece di copiarla | Cert e chiave possono stare in cartelle diverse, e i link di certbot puntano fuori dalla cartella montata. Senza la copia, poi, un file scritto a metà o non valido arriverebbe a Caddy prima del controllo |
| `install` con opzioni diverse cambia l'installazione dopo una conferma | `install` resterebbe rieseguibile solo a metà: un errore di battitura nell'URL diventerebbe un piano invece di un errore. Due comandi con un significato ciascuno sono più semplici per un agente |
| Un solo comando, `reconfigure` senza opzioni che rilegge i certificati | Mescola un'operazione che chiede la conferma e una che non la chiede. Un hook di rinnovo con `lgw reload` si legge da solo |

## Conseguenze

- Rinnovare un certificato `files` non interrompe più nulla, comunque sia stato scritto il
  file. La guida mette `lgw reload` al posto di `docker restart`, anche nel hook di
  rinnovo.
- L'URL pubblico e il TLS si cambiano dopo l'installazione, con un'interruzione solo
  dell'Admin API e della console, il tempo di riavviare il piano di controllo. La guida
  ha una sezione per farlo, con il punto di sosta e l'aggiornamento di `scelte.env`.
- La chiave privata del certificato ha una seconda copia in `secrets/tls/` (permessi 700,
  come la chiave master). `uninstall --purge-data` la toglie con il resto.
- Il primo `upgrade` alla versione con questo ADR cambia il Caddyfile e i volumi di Caddy:
  `lgw` copia i certificati e ricrea Caddy, una volta sola, con l'interruzione breve che
  ogni modifica del Caddyfile dava già. Dopo, i cambi di URL, di certificato e di
  Caddyfile non ricreano più Caddy, nemmeno durante un aggiornamento.
- Un `restore` o un `rollback` non toccano l'URL, che non sta nel database né nella
  versione. Un backup fatto prima del cambio, però, riporta il `gateway_url` di allora:
  la guida lo ricorda.
- Codici nuovi in [lgw.md](../spec/lgw.md): l'errore `caddy.not_ready` e l'avviso
  `oidc.redirect_uri_changed`, con lo schema e i casi dell'uscita in `spec/`.
- Le prove: `render.rs` per Caddyfile e compose; `install_check.py` installa con `files` e
  un certificato fatto al momento, lo sostituisce e chiama `reload` mentre uno stream è in
  corso; `guide_check.py` esegue la nuova sezione della guida, cambiando la porta
  dell'URL.
- Documenti da aggiornare: [lgw.md](../spec/lgw.md), la pagina
  [url-pubblico-e-tls.md](../install/url-pubblico-e-tls.md), le
  [domande aperte](../open-questions.md#installazione), la [roadmap](../roadmap.md).
