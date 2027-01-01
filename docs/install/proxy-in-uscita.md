# Uscire da un proxy aziendale

**Scopo:** installare o far funzionare il gateway in una rete da cui si esce solo attraverso
un proxy ([ADR-0067](../adr/0067-proxy-aziendale-in-uscita.md)).

Apri questa pagina se la persona dice che la rete ha un proxy, se `check` avvisa con
`outbound.env_ignored`, o se un comando esce con un codice `outbound.*`.

## Prima di cominciare

Chiedi alla persona (H1):

- **l'indirizzo del proxy**, per esempio `http://proxy.example.com:3128`. Deve raggiungersi
  anche dai container: non può essere `localhost`. SOCKS, file PAC, NTLM e Kerberos non sono
  supportati;
- **le credenziali**, se il proxy le chiede. Le scrive la persona in
  `~/lgw-input/proxy-auth`, nella forma `utente:password`, con permessi 600. Tu non apri il
  file;
- **se il proxy ispeziona il TLS.** In quel caso serve il certificato della CA aziendale, in
  un file PEM. Dillo alla persona: un proxy così **legge prompt, risposte e chiavi dei
  provider**. L'alternativa è che chi lo gestisce escluda i provider dall'ispezione.

Chi gestisce il proxy deve:

- lasciar passare in HTTPS i provider usati, l'identity provider e `getbifrost.ai`, da cui
  Bifrost scarica a ogni avvio le caratteristiche dei modelli: senza, non parte;
- lasciar passare `api.github.com` e `release-assets.githubusercontent.com` per gli
  aggiornamenti, e per le immagini `ghcr.io`, `pkg-containers.githubusercontent.com` e Docker
  Hub;
- **rifiutare le destinazioni interne**. Il nome di una destinazione lo risolve il proxy, e il
  gateway non vede a quale indirizzo si collega. Per lo stesso motivo l'host deve usare un DNS
  che conosce i nomi interni dell'azienda.

## Il proxy di Docker

Le immagini le scarica il demone Docker, che ha una configurazione sua. Cambiarla riavvia
Docker e tutti i container dell'host: lo decide la persona (H1). Con systemd:

```sh
sudo mkdir -p /etc/systemd/system/docker.service.d
printf '[Service]\nEnvironment="HTTPS_PROXY=http://proxy.example.com:3128"\n' \
  | sudo tee /etc/systemd/system/docker.service.d/proxy.conf
sudo systemctl daemon-reload && sudo systemctl restart docker
docker info --format '{{.HTTPSProxy}}'
```

L'ultimo comando stampa l'indirizzo del proxy. Se Docker non ne ha uno, `check` avvisa con
`docker.proxy_missing`.

## Installare

Aggiungi a `LGW_EXTRA`, in `~/lgw-guida/scelte.env`
([installazione.md](installazione.md#le-scelte)), le opzioni che servono:

| Opzione | Quando |
| --- | --- |
| `--outbound-proxy http://proxy.example.com:3128` | Sempre, senza credenziali nell'URL |
| `--outbound-proxy-auth-file $HOME/lgw-input/proxy-auth` | Il proxy chiede utente e password |
| `--outbound-ca /percorso/della/ca.pem` | Il proxy ispeziona il TLS. La CA si aggiunge a quelle di sistema |

Poi segui [installazione.md](installazione.md). `curl`, che scarica `lgw`, usa invece il
proxy delle variabili d'ambiente: `export HTTPS_PROXY=...` vale solo per lui.

**Risultato atteso:** fra i controlli di `check` c'è `proxy`, con `"ok":true`.

## Cambiarlo o toglierlo

Si cambia con `upgrade`, anche alla versione già installata. Nodo e Bifrost passano all'altro
slot senza fermare le richieste; piano di controllo e Caddy si riavviano, e per Caddy vuol
dire qualche secondo senza risposte. Concorda il momento con la persona.

- Impostare o cambiare il proxy:
  `lgw upgrade --to "$LGW_VERSION" --outbound-proxy http://proxy.example.com:3128 --json`.
  Un proxy diverso non riceve le credenziali di prima: aggiungi
  `--outbound-proxy-auth-file`.
- Cambiare solo la password: `lgw upgrade --to "$LGW_VERSION" --outbound-proxy-auth-file $HOME/lgw-input/proxy-auth --json`.
- Cambiare la CA: `--outbound-ca`. Toglierla: `--no-outbound-ca`.
- Tornare a uscire direttamente: `--no-outbound-proxy`.

Aggiorna anche `LGW_EXTRA`. Un aggiornamento senza queste opzioni conserva quelle registrate.

**Tornando a una versione precedente alla 0.20** nodo e piano di controllo non conoscono il
proxy e provano a uscire direttamente. Il piano di `rollback` lo dice.

## Chi passa dal proxy

- Dal proxy si passa **solo in HTTPS**.
- Una destinazione nella lista di uscita dell'installazione si raggiunge **direttamente**,
  anche se è pubblica. È il modo di escluderla dal proxy, e serve per i modelli in casa
  ([provider.md](provider.md#un-server-in-una-rete-privata)).
- Con il proxy spento o che rifiuta la richiesta fallisce: il gateway non prova mai a uscire
  direttamente.

## Se fallisce

- **`outbound.proxy_unreachable`**: l'indirizzo è sbagliato, o l'host non raggiunge il proxy.
- **`outbound.proxy_refused`**: credenziali sbagliate, o destinazione non permessa.
  `error.details.destination` la nomina: chi gestisce il proxy deve permetterla.
- **`outbound.destination_unreachable`**: il proxy risponde, ma la connessione si interrompe.
  Di solito il proxy ispeziona il TLS e manca `--outbound-ca`.
- **Un provider con `proxy_unreachable` o `proxy_refused`** nella prova di connessione o nelle
  ricevute: stessi motivi, per la destinazione di quel provider.
- **Un provider con `egress_denied`** e un proxy attivo: l'indirizzo è interno e manca la voce
  nella lista di uscita, oppure l'URL è `http://`.
