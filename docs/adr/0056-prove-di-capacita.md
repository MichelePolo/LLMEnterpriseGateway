# ADR-0056: Prove di capacità eseguite da un nodo, applicate dall'admin

- **Stato:** Accettato
- **Data:** 2026-12-24 (accettato il 2026-12-25)
- **Decisori:** Michele Polo (scelte del 2026-12-24: i risultati si mostrano e li applica
  l'admin; le prove partono solo su richiesta; misurano il percorso del gateway;
  accettazione con «Accetto» del 2026-12-25); dettagli proposti dall'agente

## Contesto

Il piano di una richiesta si fida delle capacità dei deployment. Lo stadio `capability`
toglie le destinazioni che non hanno ciò che la richiesta usa. Le modalità `strict` e
`native` dell'[ADR-0054](0054-vincoli-della-richiesta-e-ricevuta.md) promettono che niente
si perde per strada. Oggi però le capacità sono **dichiarate**, e possono arrivare da due
fonti:

- i [valori di partenza della famiglia](../spec/inference-api.md#valori-di-partenza-delle-capacità),
  scritti a mano dalla matrice di compatibilità, che ha ancora celle «?»;
- ciò che un server in casa dice di sé: per Ollama, il `catalog` della prova di
  connessione, che la console copia nel modulo del deployment.

Una dichiarazione può essere sbagliata in tutte e due le direzioni. Due casi visti sul PC
di Michele: un modello Ollama che, con gli strumenti, scrive le chiamate nel testo invece
di farle; un altro che dichiara la capacità `decision` invece di `completion`. Anche la traduzione
può perdere una capacità che il provider ha. Un «sì» sbagliato fa promettere a `strict`
una richiesta che poi fallisce, o che perde una parte. Un «no» sbagliato toglie dal piano
un deployment che andava bene.

La [roadmap](../roadmap.md#fase-83-prove-di-capacità-fatta) pone tre limiti: le prove partono
solo su richiesta dell'admin, si stima il costo prima, e non partono mai da sole verso un
provider a pagamento.

## Decisione

**Un admin lancia una serie fissa di prove brevi su un deployment salvato. Le esegue un
nodo, dal modello canonico in giù, attraverso l'adattatore vero. I risultati diventano
capacità osservate, accanto a quelle dichiarate, con data, versione e nodo. Il piano usa
solo le capacità dichiarate: un risultato ci entra quando l'admin lo applica.**

### Le prove

| Prova | Capacità | Richiesta | Passa se |
| --- | --- | --- | --- |
| `tools` | `tools` | Una funzione `record_number` con parametro intero `n`; il prompt chiede di chiamarla con 7 | C'è una sola chiamata a `record_number`, gli argomenti sono JSON valido per lo schema e `n` vale 7 |
| `streaming_tools` | `streaming_tools` (nuova) | La stessa, in streaming | Le stesse condizioni, sullo stream ricomposto |
| `structured_output` | `structured_output` | Uno schema JSON con un campo obbligatorio a valori fissi | Il testo è JSON valido per lo schema |
| `vision` | `vision` | Due richieste, ciascuna con un'immagine di un solo colore, estratto fra quattro | La risposta nomina il colore giusto in tutte e due (chi tira a indovinare passa una volta su sedici) |
| `reasoning` | `reasoning` | Ragionamento acceso con sforzo basso, e un prompt che chiede un passaggio | La risposta ha un blocco di ragionamento, o token di ragionamento |

1. **Esiti.** Ogni prova finisce in uno di tre esiti, ognuno con un codice:
   - `passed`: la capacità c'è;
   - `failed`: il provider rifiuta la funzione, la risposta non ce l'ha o ha la forma
     sbagliata, oppure l'adattatore la toglie con un avviso. L'ultimo caso è proprio
     quello che `strict` scarterebbe;
   - `inconclusive`: timeout, `429`, `5xx`, errore di connessione, budget esaurito.
     L'esito non dice niente sulla capacità, quindi non smentisce mai una dichiarazione.
2. **Una sola esecuzione per prova**, con temperatura 0 dove il modello la accetta. Per
   ripetere, l'admin rilancia.
3. **Suite versionata.** Prompt, schemi, immagini e regole di valutazione sono un contratto
   in `spec/` (suite 0.1), con casi d'esempio per ogni esito, così la matrice si può
   rifare.
4. **Capacità nuova `streaming_tools`.** Se non è impostata, vale come `tools`: oggi non
   cambia niente. Lo stadio `capability` la guarda per le richieste in streaming con
   strumenti.

### Chi le lancia e quanto costano

1. **Chi.** Chi può modificare il deployment. Le prove partono da un pulsante sul
   deployment, oppure sul provider per tutti i suoi deployment. Mai da sole, nemmeno a
   orari fissi.
2. **Stima prima.** Il piano di controllo calcola un tetto di spesa dal listino
   dell'organizzazione: i token in ingresso della richiesta fissa, più il limite di
   output di ogni prova, per il prezzo. Verso un provider non ospitato in casa, il lancio
   va confermato con un importo massimo non minore della stima. Senza prezzo nel listino,
   il costo è «sconosciuto» e serve una conferma esplicita. Ospitato in casa vuol dire
   costo 0, senza conferma.
3. **La spesa conta.** Ogni prova manda eventi di consumo come una richiesta, segnati come
   prova. Vanno al progetto predefinito dell'organizzazione, con `api_key_id` uguale a
   `cpt_` più l'id della prova, e con lo `user_id` dell'admin. Contano nel ledger e nei
   budget: un budget esaurito che blocca ferma anche le prove. I rate limit non si
   applicano, perché un admin ha già confermato il lancio.

### Dove girano

1. **Asincrone.** Il lancio risponde subito con l'id della prova. Un modello locale a
   freddo può impiegare minuti; la console segue lo stato.
2. **Il canale è quello dell'[ADR-0035](0035-prova-di-connessione-eseguita-da-un-nodo.md),
   esteso.** Il nodo prende le prove con lo stesso long poll, e il nodo si sceglie con le
   stesse regole, compreso `node_id` per l'admin d'installazione. Non c'è ripiego sul
   piano di controllo, che non ha adattatori né Bifrost: senza un nodo adatto la risposta
   è `409`.
3. **Il deployment dello snapshot.** La prova porta la versione della configurazione in
   cui il deployment è pubblicato. Un nodo che ha uno snapshot più vecchio la rimanda con
   esito `inconclusive`.
4. **Il percorso.** La richiesta canonica va alla destinazione del deployment: adattatore,
   Bifrost, credenziale dello snapshot, regole di uscita. La risposta torna canonica.
   Restano fuori:
   - l'ingresso del dialetto, uguale per tutti i deployment;
   - instradamento, ripiego e policy Cedar, perché nessun client chiede niente.

   I payload delle prove non si salvano: il contenuto è fisso, non c'è niente di privato.

### I risultati

1. **Salvati nel database**, per deployment e capacità: l'ultimo esito, e la storia delle
   esecuzioni. Ogni esecuzione registra id, esito, codice, data, versione del gateway del
   nodo, nodo, `upstream_model`, versione della suite e costo. Un esito diventa `stale`
   quando cambiano l'`upstream_model` o il provider del deployment.
2. **Nell'Admin API**, il deployment mostra `observed_capabilities`, e le esecuzioni hanno
   risorse loro.
3. **Nella console**, dichiarate e osservate stanno affiancate. Un «sì» dichiarato con
   esito `failed`, o un «no» con esito `passed`, è una smentita, ben visibile. «Applica»
   scrive gli esiti `passed` e `failed` nelle capacità del deployment, con `If-Match`.
   È una modifica normale dell'Admin API: nuova versione dello snapshot, voce d'audit
   `deployment.capabilities_applied`. Un esito `inconclusive` non si applica mai.
4. **La matrice.** Una vista mostra gli esiti di tutti i deployment di un provider: è la
   matrice dei modelli Ollama di un'installazione. La matrice pubblicata in
   [inference-api.md](../spec/inference-api.md#matrice-di-compatibilità) si aggiorna con
   esecuzioni su deployment di riferimento, citando data, versione e suite. Una cella «?»
   cambia solo dopo un'esecuzione.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| L'esito osservato vince da solo nello snapshot | Scelta di Michele. Una prova capricciosa cambierebbe i piani senza che nessuno lo veda. La modifica deve passare dall'Admin API, con l'audit ([ADR-0006](0006-admin-api-fonte-di-verita.md)) |
| Solo le smentite entrano da sole | Ha lo stesso problema, nella direzione più delicata: un modello piccolo che sbaglia una volta sparirebbe dai piani `strict` |
| Prove automatiche quando si crea un deployment in casa | Scelta di Michele, per ora. Anche gratis, una prova carica la GPU e può durare minuti. Si può aggiungere come opzione |
| Prove dirette verso il provider, senza traduzione | Scelta di Michele. Misurerebbero il modello da solo, ma non direbbero se la traduzione conserva la capacità, che è ciò di cui si fida `strict` |
| Prove dal piano di controllo | Non ha adattatori né Bifrost, e vede un'altra rete (lo stesso motivo dell'[ADR-0035](0035-prova-di-connessione-eseguita-da-un-nodo.md)) |
| Leggere le capacità da ciò che il provider dichiara | Lo fa già la prova di connessione: è la parte dichiarata, e non prova niente |

## Conseguenze

- **Più facile:**
  - `strict` e `native` poggiano su capacità misurate, quando l'admin le applica;
  - le smentite si vedono;
  - le celle «?» della matrice si riempiono con dati.
- **Più difficile:**
  - Le prove verso i provider a pagamento costano token. Lo mitigano la stima, la
    conferma e i limiti di output bassi.
  - Giudicare immagini e ragionamento dal contenuto è approssimato. Lo mitigano i colori
    estratti a caso, e `inconclusive` al posto di `failed` quando l'esito è dubbio.
  - La suite va tenuta aggiornata quando i provider cambiano.
- **Contratti che cambiano:**
  - `streaming_tools` nelle capacità e nello snapshot, con una versione minore nuova;
  - il segno di prova nell'evento di consumo;
  - un tipo di lavoro nuovo nel canale dei nodi;
  - le risorse dell'Admin API e l'audit;
  - una tabella nuova nel database.
- **Documenti da aggiornare:** [inference-api.md](../spec/inference-api.md) (matrice e
  `streaming_tools`), [admin-api.md](../spec/admin-api.md), la specifica della
  distribuzione, [security.md](../security.md) (le prove come voce di costo e come uso
  delle credenziali da parte del nodo), il [glossario](../glossary.md) e la
  [roadmap](../roadmap.md#fase-83-prove-di-capacità-fatta).
