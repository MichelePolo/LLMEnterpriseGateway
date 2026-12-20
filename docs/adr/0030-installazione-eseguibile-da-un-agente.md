# ADR-0030: Installazione e gestione eseguibili da un agente

- **Stato:** Accettato, integrato dall'ADR-0052 (punto di sosta H6)
- **Data:** 2026-12-16 (accettato il 2026-12-17)
- **Decisori:** Michele Polo (indicazioni del 2026-12-16, all'apertura della fase 7)

## Contesto

La fase 7 rende il gateway installabile da altri. Michele ha dato due indicazioni:
- è probabile che a installarlo sia un'IA, cioè un agente di coding come Claude Code o
  Codex che lavora su un server per conto di una persona;
- le istruzioni devono essere precise, in Markdown, di prima classe e a strati
  (progressive disclosure), come `AGENTS.md` per chi sviluppa.

Oggi le cose stanno così:
- l'installazione sul PC di Michele (`lgw-local`, [daily-use.md](../daily-use.md)) compila
  dai sorgenti ed è pensata per una macchina sola;
- le chiavi dei provider remoti si inseriscono ancora nell'interfaccia web di Bifrost;
- la prima configurazione passa dalla procedura guidata della console, oppure dagli script
  di sviluppo.

Un agente sa eseguire comandi e leggere file. Però:
- non vede una pagina web senza strumenti appositi;
- gestisce male un terminale che aspetta risposte;
- con istruzioni vaghe improvvisa;
- quello che legge o stampa finisce nella conversazione, quindi anche nei log del servizio
  che esegue il modello;
- ha un contesto limitato: un documento unico e lungo lo riempie.

## Decisione

**L'installazione e la gestione del gateway sono progettate perché le esegua un agente,
seguendo istruzioni in Markdown che fanno parte del prodotto.** Una persona può seguire le
stesse istruzioni.

1. **Una guida a strati.**
   - `INSTALL.md`, alla radice del repository, è l'ingresso. Resta sotto gli 8 KB circa,
     come `AGENTS.md`, e contiene: cosa si installa, i prerequisiti con i comandi che li
     verificano, le regole sui segreti, i punti di sosta e la mappa dei passi.
   - Ogni passo è un file in `docs/install/`, e l'agente legge solo quelli che gli servono:
     prerequisiti, installazione, primo avvio, provider, accesso (OIDC e token personali),
     URL pubblico e TLS, aggiornamento, backup e ripristino, diagnosi, disinstallazione.
   - Ogni passo ha la stessa forma: scopo, condizioni di partenza, comandi esatti, risultato
     atteso, comando di verifica, cosa fare se fallisce.
   - `AGENTS.md` resta l'ingresso di chi sviluppa, `INSTALL.md` quello di chi installa.

2. **Versionata e provata.**
   - La guida cambia nella stessa pull request del comportamento che descrive.
   - Viaggia con il rilascio: la guida della versione X installa la versione X, con i
     rimandi fissati al tag.
   - I comandi dei passi si eseguono in CI in un ambiente pulito: un passo che non gira
     rompe la build.

3. **Nessun passo solo da browser.**
   - Installazione, primo avvio, configurazione, aggiornamento, backup e diagnosi si fanno
     con comandi o con l'Admin API (invariante 3).
   - La console resta per le persone. La procedura guidata ha un equivalente via API,
     descritto nella guida.
   - Le chiavi dei provider remoti arrivano a Bifrost dall'Admin API, non dalla sua
     interfaccia.

4. **Comandi per macchine.**
   - I comandi non fanno domande e si possono rieseguire senza danni.
   - Hanno un'uscita `--json` e codici di uscita documentati.
   - Ogni errore ha un codice stabile, che la pagina di diagnosi associa alla correzione.
   - Un comando di controllo dice cosa manca e come rimediare.

5. **I segreti non entrano nella conversazione.**
   - L'installazione scrive i segreti che genera (chiave master, token del nodo, token di
     amministrazione) in file leggibili solo dall'utente del servizio.
   - I comandi li leggono da quei file e non li stampano mai.
   - La guida vieta all'agente di aprirli o stamparli.
   - Le credenziali dei provider le scrive la persona nel file che la guida indica:
     l'agente le usa senza leggerle e senza chiederle nella conversazione.

6. **Punti di sosta dichiarati.** `INSTALL.md` elenca i soli momenti in cui l'agente si
   ferma e chiede alla persona:
   - **H1:** host, URL pubblico, DNS e certificato TLS;
   - **H2:** credenziali dei provider (la persona le scrive nel file indicato);
   - **H3:** registrazione del client OIDC presso il provider di identità. È facoltativa:
     senza OIDC si entra con un token personale
     ([ADR-0021](0021-accesso-console-con-token-personale.md));
   - **H4:** listini e budget, che sono scelte di business (l'agente propone, la persona
     conferma);
   - **H5:** operazioni irreversibili: ripristino di un backup, ritorno a una versione
     precedente, disinstallazione con i dati.

   Fuori da questi punti l'agente non chiede conferme e non improvvisa. Se un passo non va
   come scritto, segue la pagina di diagnosi, oppure si ferma e riporta il codice d'errore.

7. **Prova con un agente vero.** Il criterio di uscita dell'installazione è una prova:
   - un agente di coding, in una macchina pulita, parte con il solo indirizzo del rilascio;
   - installa il gateway, configura un provider e una chiave, fa una richiesta e aggiorna
     alla versione successiva;
   - chiede alla persona solo nei punti di sosta.

   Ogni deviazione dell'agente diventa una correzione della guida.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Guida per persone, con l'agente che si arrangia | Una guida per persone salta i passaggi «ovvi» e mostra schermate. L'agente improvvisa, ed è lì che stampa segreti o modifica file a mano |
| Installatore interattivo, con domande sul terminale | Un agente gestisce male un terminale che aspetta input, e le risposte passerebbero comunque dalla conversazione |
| Un solo documento lungo | Riempie il contesto dell'agente e mescola i casi. La lettura a strati è già la regola del repository |
| Un file di stato desiderato, applicato dall'installatore come fa Terraform | Contro l'invariante 3: lo stato passa dall'Admin API. Un file del genere può arrivare dopo, come client dell'API (export e import, [configuration.md](../spec/configuration.md)) |
| Un server MCP per l'installazione | Lega l'installazione a un protocollo e a un tipo di client. Comandi e Markdown funzionano con qualunque agente e anche con una persona |

## Conseguenze

- La fase 7 consegna `INSTALL.md`, `docs/install/`, i comandi con `--json` e codici
  d'errore, l'esecuzione in CI dei comandi della guida e la prova con un agente vero
  ([roadmap](../roadmap.md#fase-7-primo-rilascio-in-corso)).
- Le credenziali dei provider devono arrivare ai nodi e a Bifrost dall'Admin API (fase
  7.2). Senza, l'agente dovrebbe aprire l'interfaccia web di Bifrost.
- Una pull request che cambia installazione, comandi o codici d'errore aggiorna la guida
  nello stesso commit, come già vale per la documentazione.
- Anche le persone usano la stessa guida, e istruzioni precise servono anche a loro.
