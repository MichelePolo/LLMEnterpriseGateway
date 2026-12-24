# ADR-0055: Prova di confinamento di un'applicazione con `lgw confine`

- **Stato:** Accettato
- **Data:** 2026-12-23 (accettato il 2026-12-24)
- **Decisori:** Michele Polo (direzione della fase 8 del 2026-12-23, accettazione con «Procedi» del 2026-12-24)

## Contesto

Il gateway governa solo quello che passa da lui. Nella prova reale citata
dall'[ADR-0054](0054-vincoli-della-richiesta-e-ricevuta.md), la policy ha fermato il
gateway e l'applicazione ha ripiegato sul provider, con una sua chiave. Altri casi comuni:

- un SDK prende l'URL del provider da un file dimenticato, o da una variabile d'ambiente che
  vince su quella del gateway;
- una libreria manda telemetria, o i prompt stessi, al proprio servizio;
- una chiave del provider è rimasta nell'ambiente, e una libreria la usa da sola.

Il gateway non vede nessuno di questi casi, perché quelle richieste non gli arrivano. Serve
una prova dal lato dell'applicazione, che giri in CI come i test e dica: «mentre fa il suo
lavoro, l'applicazione parla solo con il gateway».

## Decisione

**Un comando nuovo, `lgw confine`, esegue il comando dell'applicazione (di solito i suoi
test) in un container su una rete Docker senza uscita, dove l'unica strada è il gateway.
Registra ogni tentativo di raggiungere altro e legge dal ledger le ricevute delle
richieste arrivate al gateway. Fallisce se l'applicazione ha cercato un'altra strada.**

Un esempio:

```sh
lgw confine --image node:22 --key-file ~/.config/lgw/keys/app-ci \
  --env OPENAI_BASE_URL={gateway} --env OPENAI_API_KEY={key} -- npm test
```

### Come funziona

1. **Rete.** `lgw` crea una rete Docker interna (`--internal`: nessuna rotta verso fuori) e
   ci mette due container: quello dell'applicazione, con l'immagine di `--image` e la
   cartella corrente montata, e una sentinella. Alla fine toglie i due container e la rete.
2. **Sentinella.** È il DNS dei container: risponde a ogni nome con il proprio indirizzo e
   lo registra. Accetta poi connessioni TCP su ogni porta e le tratta così:
   - verso il nome del gateway, inoltra il traffico al gateway vero;
   - verso le destinazioni ammesse con `--allow host:porta` (un database, un registro di
     pacchetti), inoltra il traffico anche lì;
   - per tutto il resto registra nome e porta, e il nome del server (SNI) se la
     connessione usa TLS. Poi chiude la connessione.

   L'applicazione vede un errore di rete, come se il provider fosse irraggiungibile. È
   proprio il caso da provare.
3. **Indirizzo e chiave.**
   - L'applicazione riceve l'indirizzo del gateway in `LGW_CONFINE_GATEWAY_URL`, e nelle
     variabili che la persona sceglie con `--env NOME={gateway}`.
   - La chiave si legge da `--key-file`, come in `lgw client`, e arriva al container con
     `--env NOME={key}` attraverso un file temporaneo leggibile solo dalla persona. Non
     passa mai dalla riga di comando di `docker`, dove `ps` la mostrerebbe.
4. **Gateway irraggiungibile.** Con `--gateway-unavailable`, la sentinella rifiuta anche le
   connessioni al gateway. Così scattano i ripieghi dell'applicazione, e la prova vede
   dove vanno: è il caso della prova reale.
5. **Ricevute.** Con un token dell'Admin API (`--token-file`), alla fine `lgw` legge dal
   ledger le ricevute della chiave nella finestra della prova (ADR-0054). Ne ricava quante
   richieste ci sono state, quante con `local` falso e quali avvisi. Prima di leggere
   aspetta che il nodo abbia consegnato gli eventi, entro un tempo massimo. Senza token, il
   rapporto ha solo la parte di rete. Per non mescolare altro traffico conviene usare una
   chiave dedicata alla prova.
6. **Esito.**
   - Il comando fallisce, con un suo codice d'uscita, se c'è anche un solo tentativo fuori
     dal gateway e dalle destinazioni ammesse.
   - Fallisce allo stesso modo, con `--require-local`, se una ricevuta ha `local` falso.
   - Negli altri casi esce con il codice del comando dell'applicazione.

   Il rapporto c'è per le persone e in JSON con `--json`, come per gli altri comandi, con
   lo schema in `spec/schemas/lgw/`.

### Cosa non copre

- **Un'applicazione distratta, non una ostile.** Le query DNS non escono: le riceve solo la
  sentinella, quindi non possono portare dati fuori. Un tentativo verso un indirizzo IP
  scritto nel codice, invece, fallisce senza passare dalla sentinella: non esce, ma il
  rapporto non lo nomina.
- **Solo la rete.** Se l'applicazione scrive i dati su disco o in un log, la prova non lo
  vede.
- **Solo i percorsi che i test esercitano.** Un ripiego che nessun test attiva non si vede.
  Per questo la guida consiglia una seconda esecuzione con `--gateway-unavailable`.
- **Dove gira.** Serve Docker: su Linux, anche in CI su GitHub Actions, e su macOS con
  Docker Desktop.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Variabili `HTTP_PROXY` e `HTTPS_PROXY` verso un proxy che registra | Sono proprio quello che un'applicazione distratta può ignorare: molte librerie non le leggono. La prova deve reggere anche contro il codice che sbaglia |
| Regole del firewall dell'host (iptables, nftables) | Servono i permessi di root e cambiano la configurazione dell'host, che `lgw` non tocca fuori dalla sua cartella |
| Spazi dei nomi di rete con `unshare`, o eBPF | Solo Linux, con permessi elevati o funzioni del kernel. Docker c'è già dove gira `lgw` e nelle CI |
| `--network none` | Nessuna strada nemmeno verso il gateway, e nessun nome registrato: si vede solo che qualcosa fallisce |
| Controllo dal gateway, confrontando le richieste attese con quelle arrivate | Il gateway non vede le richieste che non gli arrivano: è proprio il punto cieco da coprire |
| Analisi statica del codice, cercando gli URL dei provider | Utile ma incompleta: gli URL si costruiscono, stanno nelle configurazioni e nelle dipendenze. La prova durante l'esecuzione vede quello che succede davvero |

## Conseguenze

- **In CI.** Un'applicazione mette `lgw confine` nella sua CI. Una seconda esecuzione con
  `--gateway-unavailable` mostra che anche i ripieghi restano dentro.
- **Un compito nuovo per `lgw`.** Con `lgw client`, `lgw` serve già anche a chi usa il
  gateway, non solo a chi lo installa ([ADR-0044](0044-comando-lgw.md)). `lgw confine` va
  nella stessa direzione, per chi sviluppa applicazioni.
- **Ordine delle sotto-fasi.** Le ricevute lette dal ledger richiedono l'ADR-0054: per ogni
  tentativo l'evento deve dire `local`, e l'Admin API deve restituire le ricevute. La parte
  di rete può quindi arrivare prima, quella delle ricevute dopo la fase 8.1.
- **Immagine della sentinella.** La sentinella è un sottocomando nascosto di `lgw`.
  L'immagine che la ospita si decide nella specifica, legata per digest come le altre
  ([ADR-0045](0045-rilasci-release-please-e-immagini.md)).
- **Documenti da aggiornare prima del codice** (fase 8.2):
  - [lgw.md](../spec/lgw.md), con il comando, i codici d'errore e d'uscita e lo schema
    dell'uscita JSON;
  - una pagina per chi sviluppa applicazioni, con l'esempio in CI;
  - [security.md](../security.md), per la chiave nel file temporaneo e la rete interna.
