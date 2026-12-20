# ADR-0053: Ollama sullo stesso computer raggiunto dal loopback

- **Stato:** Accettato
- **Data:** 2026-12-21 (accettato lo stesso giorno)
- **Decisori:** Michele Polo

Supera solo il punto 2, «Ollama sullo stesso computer», dell'[ADR-0052](0052-configurazione-iniziale-in-locale.md),
con la riga «Il gateway in `network_mode: host`» delle sue alternative e la conseguenza
su `host.docker.internal`. Il resto di quell'ADR resta com'è.

## Contesto

Il punto 2 dell'ADR-0052 parte da una premessa: il nodo gira in Docker, e il suo
`127.0.0.1` non è quello dell'host. Ne seguivano due passi:
- il nome `host.docker.internal` nel compose dei nodi;
- un cambio di `OLLAMA_HOST` con sudo, fatto dalla persona. Ollama, senza autenticazione,
  si sarebbe aperto al bridge di Docker o a `0.0.0.0` con un firewall.

La premessa è falsa per l'installazione di `lgw`. Dall'[ADR-0043](0043-installazione-di-produzione-con-caddy-e-slot.md)
i nodi stanno sulla rete dell'host (`network_mode: host`), come il piano di controllo e
Caddy. Ogni slot ha la sua porta su `127.0.0.1`. Per questo è sbagliata anche la riga delle
alternative dell'ADR-0052 che scartava la rete dell'host perché «rompe gli slot».

La prova sul PC di Michele, il 2026-12-21, con Ollama 0.40.22 in ascolto su `127.0.0.1:11434`:

| Container | `GET http://127.0.0.1:11434/api/version` |
| --- | --- |
| sulla rete dell'host, come i nodi | `{"version":"0.40.22"}` |
| sul bridge | non raggiungibile |

Le regole di uscita ([ADR-0038](0038-controlli-di-rete-a-ogni-connessione.md)) trattano
il loopback come un indirizzo interno: serve una voce nella lista dell'installazione, e
la guida la sa già aggiungere ([provider.md](../install/provider.md#un-server-in-una-rete-privata)).

## Decisione

**Il nodo raggiunge l'Ollama dello stesso computer su `http://127.0.0.1:11434/v1`, con la
voce `127.0.0.1` e la porta `11434` fra gli indirizzi ammessi in uscita. Ollama resta
dov'è, e la persona non cambia niente.**

- Il compose di `lgw` non cambia: niente `extra_hosts`, niente `host.docker.internal`.
- `OLLAMA_HOST` resta com'è: niente sudo, niente firewall.
- Se Ollama non ascolta sul loopback, perché la persona l'ha legato a un altro indirizzo,
  la guida usa quello. Lo legge da `ss -ltn` o da `OLLAMA_HOST`, e la voce fra gli
  indirizzi ammessi segue.
- La voce porta la sola porta di Ollama. Le altre porte dell'host, compresi piano di
  controllo e nodi, restano vietate ai provider.
- La verifica resta la prova del provider, che parte da un nodo. `unreachable` vuol dire
  che Ollama è spento o ascolta altrove.
- Il contesto di Ollama (`OLLAMA_CONTEXT_LENGTH`) resta un'azione della persona, come
  dice il punto 3 dell'ADR-0052.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| `host.docker.internal` e `OLLAMA_HOST` sul bridge di Docker (ADR-0052) | Inutile con i nodi sulla rete dell'host. Chiede sudo, e Ollama deve partire dopo Docker |
| `host.docker.internal` e `OLLAMA_HOST=0.0.0.0` con un firewall | Inutile anch'esso; Ollama non ha autenticazione, e un firewall sbagliato lo apre alla rete locale |
| I nodi sul bridge, come Bifrost | Romperebbe la scelta dell'ADR-0043 e i suoi slot su `127.0.0.1` |

## Conseguenze

- Più facile: per collegare Ollama la persona non fa niente. Il punto di sosta H2 perde
  un'azione con sudo.
- Più sicuro: Ollama resta raggiungibile solo dal computer stesso, come lo installa il
  suo pacchetto.
- Da ricordare: se un giorno i nodi lasciassero la rete dell'host, questa decisione va
  rivista con un ADR nuovo.
- Documenti da aggiornare:
  - lo stato dell'ADR-0052;
  - la [roadmap](../roadmap.md), passi 1 e 2 della 7.7;
  - la pagina `docs/install/in-locale.md`, che nasce con questa regola.
