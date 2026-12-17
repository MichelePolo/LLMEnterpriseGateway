# ADR-0031: Compatibilità dello snapshot tra versioni ed età massima della configurazione

- **Stato:** Accettato
- **Data:** 2026-12-17
- **Decisori:** Michele Polo (scelte del 2026-12-17, all'inizio della fase 7.1)

## Contesto

Il nodo accetta solo la propria `schema_version` dello snapshot
([configurazione](../spec/configuration.md#snapshot)). Dopo un aggiornamento rifiuta la
copia su disco, che ha la versione precedente, e resta non pronto finché il piano di
controllo non ripubblica. Alla promozione della 6.5e, il 2026-12-16, questo ha prodotto
circa un secondo di risposte 503 sul PC, dove nodo e piano di controllo ripartono insieme.
Con il piano di controllo giù l'attesa non avrebbe fine, contro l'invariante 5.

C'è anche il problema opposto: un nodo che non raggiunge il piano di controllo continua a
servire per sempre con l'ultimo snapshot. Questo vale anche per una chiave revocata nel
frattempo, che su quel nodo resta valida.

Le versioni minori fatte finora (0.2 → 0.5) hanno aggiunto solo campi facoltativi, e
l'assenza di ognuno vale il comportamento della versione precedente. Per esempio, senza
`policies` un nodo 0.3 si comporta come un nodo 0.2, che le policy non le aveva. Mancava
una regola che lo garantisse.

Il rischio da tenere d'occhio è la finestra in cui piano di controllo e nodi hanno
versioni diverse. In quella finestra un nodo vecchio rifiuta gli snapshot nuovi e non vede,
per esempio, le policy create nel frattempo.

## Decisione

1. **Una versione minore aggiunge soltanto.**
   - I campi nuovi sono facoltativi, e l'assenza di un campo vale esattamente il
     comportamento della versione precedente.
   - Togliere o rinominare un campo, aggiungerne uno obbligatorio, o dare all'assenza un
     significato diverso fa una nuova versione maggiore.
   - [configuration.md](../spec/configuration.md#snapshot) scrive per ogni versione cosa
     vale l'assenza dei campi nuovi.
   - In CI gli esempi della versione minore precedente devono essere validi per lo schema
     corrente, dopo aver sostituito `schema_version`.

2. **Il nodo legge la versione minore precedente solo dalla propria copia su disco.**
   Scelta di Michele.
   - All'avvio il nodo accetta la propria versione e la minore precedente: riparte con lo
     snapshot che serviva prima, senza aspettare il piano di controllo.
   - Dal piano di controllo accetta solo la propria versione. Uno snapshot di un'altra
     versione viene rifiutato, il nodo lo scrive nel log e continua con quello che ha.
   - Il nodo non legge più indietro di una minore, né una versione maggiore diversa. Con
     una copia così il nodo resta non pronto finché il piano di controllo non pubblica la
     sua versione, come oggi.

3. **Si aggiorna prima il piano di controllo, poi i nodi.**
   - All'avvio il piano di controllo ricompila lo snapshot nella propria versione, come già
     fa.
   - Un nodo aggiornato dopo riparte dalla copia su disco e passa allo snapshot nuovo al
     primo contatto.
   - Un nodo aggiornato prima resta in servizio con la sua copia, ma non riceve modifiche
     finché il piano di controllo non è aggiornato.
   - Se una release fa avanzare lo schema di più di una minore, i nodi si aggiornano solo
     dopo che il piano di controllo ha pubblicato la nuova versione. La guida
     d'aggiornamento lo dice e il comando di controllo lo verifica
     ([ADR-0030](0030-installazione-eseguibile-da-un-agente.md)).

4. **Un'età massima senza contatto, facoltativa, impostata dall'Admin API.** Scelta di
   Michele.
   - È un'impostazione dell'installazione, `node_max_disconnected_seconds`, con un minimo
     di 300 secondi. Arriva ai nodi nello snapshot (versione 0.6).
   - Di default non c'è limite, quindi l'invariante 5 resta intatta.
   - Con il limite impostato, un nodo che non ha un contatto riuscito con il piano di
     controllo da più di quel tempo smette di servire le richieste di inferenza con 503 e
     non è più pronto.
   - Riprende appena torna il contatto. Così una revoca vale ovunque entro il limite.
   - Un contatto riuscito è uno snapshot applicato o la conferma che quello in uso è
     ancora il corrente. Un piano di controllo che risponde con uno snapshot che il nodo
     rifiuta non conta come contatto.
   - Il nodo ricorda su disco il momento dell'ultimo contatto, così un riavvio non azzera
     il conteggio. Senza quell'informazione conta dal momento in cui ha scritto la copia su
     disco.
   - Un nodo senza piano di controllo (solo sviluppo) ignora il limite.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Accettare la minore precedente anche dal piano di controllo | Permetterebbe di aggiornare i nodi per primi senza perdere le modifiche. Scelta di Michele: il ripiego vale solo per ripartire, e l'ordine di aggiornamento resta uno |
| Il piano di controllo compila lo snapshot in due versioni, una per i nodi vecchi e una per i nuovi | Due compilatori da mantenere per ogni versione, e un nodo vecchio non applicherebbe comunque i campi nuovi |
| Solo un avviso sull'età della configurazione | Già oggi c'è il log e c'è la metrica `lgw.config.sync.age` ([ADR-0029](0029-metriche-del-nodo-convenzioni-genai.md)). Ma un'installazione che vuole revoche sicure entro un tempo deve poterlo imporre ai nodi |
| Il limite come parametro di avvio di ogni nodo | Va impostato nodo per nodo e fuori dalla console, contro l'invariante 3 |
| Un limite sempre attivo | Contro l'invariante 5: per chi non lo imposta il piano di controllo resta fuori dal percorso critico |

## Conseguenze

- Snapshot 0.6 con `installation.node_max_disconnected_seconds`, e lo stesso campo nelle
  impostazioni di installazione dell'Admin API. Salvarlo ricompila lo snapshot.
- Il nodo accetta la minore precedente dal disco. Ricorda l'ultimo contatto in un file
  accanto alla copia, e smette di servire oltre il limite.
- La metrica `lgw.config.sync.age` conta dall'ultimo contatto ricordato su disco, come il
  limite.
- `validate_documents.py` controlla gli esempi della minore precedente contro lo schema
  corrente.
- Le promozioni sul PC non danno più 503 quando nodo e piano di controllo ripartono
  insieme.
- La guida d'aggiornamento della fase 7.5 parte dall'ordine del punto 3.
