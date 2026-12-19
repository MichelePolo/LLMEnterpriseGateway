# ADR-0044: Il comando `lgw` per installare e gestire, scritto in Rust

- **Stato:** Accettato
- **Data:** 2026-12-19
- **Decisori:** Michele Polo (scelta del 2026-12-19 alle domande della fase 7.5; accettato il
  2026-12-19)

## Contesto

L'[ADR-0030](0030-installazione-eseguibile-da-un-agente.md) chiede comandi per macchine,
perché chi installa sarà con ogni probabilità un agente:
- non fanno domande e si possono rieseguire;
- hanno un'uscita `--json`, codici d'uscita documentati e codici d'errore stabili;
- non stampano segreti.

`lgw-local` fa già molto di questo per il PC di Michele, ma:
- compila dai sorgenti;
- in Bash, l'uscita JSON e i codici d'errore stabili sono fragili e difficili da provare;
- legge il token di setup dal log del piano di controllo, dove lo scrive la fase 6.3. Un
  agente che apre quel log per una diagnosi se lo ritrova nella conversazione.

## Decisione

**Un binario Rust, `lgw`, installa e gestisce un'installazione su un host
([ADR-0043](0043-installazione-di-produzione-con-caddy-e-slot.md)). Non fa domande, si può
rieseguire, ha `--json` e codici stabili, e non stampa mai un segreto.**

**Forma.**
- Un crate nuovo, `lgw-cli`, con il binario `lgw`, compilato statico. Ogni release lo
  allega con il suo checksum ([ADR-0045](0045-rilasci-release-please-e-immagini.md)).
- Sul server serve solo Docker con il plugin compose, e un utente che possa usarlo.
- `lgw` lancia `docker compose` e chiama l'Admin API; non apre altre strade.
- `lgw-local` resta per il PC di Michele, che compila dai sorgenti.

**Comandi della 7.5.**

| Comando | Cosa fa |
| --- | --- |
| `check` | Verifica i prerequisiti: Docker, compose, porte libere, spazio, accesso al registro. Per ogni mancanza dice come rimediare |
| `install` | Scrive compose e segreti, avvia tutto, completa il primo avvio dall'Admin API |
| `status` | Versione, slot attivo, stato di ogni servizio, prontezza del nodo e del piano di controllo |
| `upgrade` | Aggiorna alla versione indicata, come nell'ADR-0043 |
| `rollback` | Torna alla versione precedente (H5) |
| `backup`, `restore` | Copia del database; il ripristino è H5 |
| `logs` | Il log di un servizio, che non contiene segreti |
| `api` | Una chiamata all'Admin API con il token dell'installazione, letto dal file e mai mostrato |
| `uninstall` | Ferma e toglie tutto; i dati solo con un'opzione esplicita (H5) |
| `version` | Versione di `lgw` e delle immagini che installa |

La configurazione del gateway (provider, chiavi, limiti) passa dall'Admin API
(invariante 3). La guida la fa con `lgw api`, così il token non compare né nella
conversazione né negli argomenti visibili con `ps`.

**Nessuna domanda.**
- Tutto arriva da opzioni o da file. Se manca qualcosa, il comando esce con un codice
  d'errore che dice cosa manca.
- Le operazioni irreversibili (punto di sosta H5) senza `--confirm` non fanno nulla:
  spiegano cosa farebbero ed escono con un codice dedicato. L'agente lo riporta alla
  persona e riprova solo con il suo consenso.

**Rieseguibile.**
- `install` su un'installazione già completa non rifà nulla. Su una installazione a metà
  riprende dal punto in cui si era fermato.
- Con opzioni diverse da quelle dell'installazione esistente si ferma con un errore, senza
  cambiare nulla.
- `upgrade` alla versione già in esercizio non fa nulla.

**Uscita.**
- Per le persone, testo in italiano.
- Con `--json`, un solo oggetto JSON su stdout, sempre con la stessa forma: esito, comando,
  versione, risultato, ed eventualmente l'errore con codice, messaggio e rimedio. La forma
  è un JSON Schema in `spec/`, come gli altri contratti.

**Codici d'uscita.** Pochi, per classe:
- `0`: riuscito, anche quando non c'era nulla da fare;
- uso sbagliato;
- conferma necessaria (H5);
- prerequisito mancante;
- servizio non pronto entro il tempo massimo;
- conflitto con lo stato dell'installazione;
- errore interno.

I numeri esatti stanno nella pagina di diagnosi della guida e nel contratto.

**Codici d'errore.**
- Stringhe stabili nella forma `area.motivo`, per esempio `docker.missing`,
  `port.in_use`, `registry.unauthorized`, `node.not_ready`.
- Un codice pubblicato non cambia significato. Se il significato cambia, si crea un codice
  nuovo.
- La pagina di diagnosi li elenca tutti, con la correzione. Un test confronta l'elenco del
  codice con la pagina.

**Segreti.**
- `lgw` genera e scrive in `secrets/`, nella cartella dell'installazione (mode 700, file
  600): chiave master, password del database e di Bifrost, token del nodo, token di
  amministrazione.
- Il token di sola lettura del registro, finché il repository è privato, lo scrive la
  persona in un file indicato dalla guida (come H2).
- I container ricevono i segreti da file d'ambiente o da file montati, mai dalla riga di
  comando.
- Nessuna uscita di `lgw`, testo o JSON, contiene un segreto.

**Token di setup in un file.**
- Il piano di controllo riceve un parametro d'avvio nuovo, `GATEWAY_SETUP_TOKEN_FILE`. Se
  c'è, ci scrive il token di setup (mode 600) e nel log annota solo che il setup è in
  attesa e dove si trova il token.
- `lgw install` lo usa per il primo avvio dall'Admin API, poi cancella il file.
- Senza il parametro resta il comportamento di oggi, per lo sviluppo.

**Cartella dell'installazione.**
- Si sceglie con `--dir`; il default è `/opt/lgw`.
- Dentro ci sono `compose.yaml`, `state.json` (versione, slot attivo, opzioni), `secrets/`,
  `backups/` e i dati dei servizi.
- Tutto lo scrive solo `lgw`.

**Versioni.**
- Il binario `lgw` della versione X conosce le immagini della X per digest (ADR-0045):
  installa sempre quelle.
- `lgw upgrade --to Y` scarica `lgw` della Y, ne verifica il checksum e gli passa la mano,
  come fa oggi `lgw-local promote`.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Uno script Bash, partendo da `lgw-local` | Uscita JSON e codici d'errore stabili fragili, test difficili |
| Uno script Python | Richiede `python3` sul server, con versioni diverse da una distribuzione all'altra |
| Un installatore interattivo | Un agente gestisce male un terminale che aspetta risposte ([ADR-0030](0030-installazione-eseguibile-da-un-agente.md)) |
| Configurazione del gateway dentro `lgw` (provider, chiavi) | Duplicherebbe l'Admin API, che è la porta unica (invariante 3). `lgw api` le fa da tramite senza replicarla |
| Token di setup letto dal log, come `lgw-local` | Chi apre il log per una diagnosi vede il token. Un file con permessi stretti no |
| Immagini scelte a ogni esecuzione per tag | Un tag si può spostare, un digest no. E la guida della versione X deve installare esattamente la X |

## Conseguenze

- Un agente può installare e gestire senza leggere segreti e senza improvvisare: ogni
  errore ha un codice e una correzione scritta.
- Il crate `lgw-cli` va mantenuto come il resto del codice: test unitari, e in CI
  un'installazione vera con le immagini appena costruite.
- La guida e la pagina di diagnosi cambiano nella stessa pull request di un comando o di un
  codice d'errore.
- Contratti nuovi: lo schema JSON dell'uscita, l'elenco dei codici e
  `GATEWAY_SETUP_TOKEN_FILE` in [configuration.md](../spec/configuration.md).
- [development.md](../development.md) e [daily-use.md](../daily-use.md) spiegano la
  differenza fra `lgw` e `lgw-local`.
