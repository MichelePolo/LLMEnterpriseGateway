# ADR-0063: Guardrail sul contenuto: segnala, tieni in casa, blocca

- **Stato:** Accettato
- **Data:** 2026-12-31 (accettato lo stesso giorno)
- **Decisori:** Michele Polo (scelte del 2026-12-31: tre azioni che non modificano mai il
  testo; controlli su dati, testo e strumenti eseguiti sul nodo, senza modelli; lo stream si
  controlla al volo e si interrompe; regole su organizzazione, progetto e chiave, che i
  livelli sotto possono solo aggiungere o inasprire); dettagli proposti dall'agente

## Contesto

Oggi il gateway decide **chi** va **dove**: le policy Cedar
([ADR-0015](0015-cedar-motore-di-policy.md)), i vincoli della richiesta
([ADR-0054](0054-vincoli-della-richiesta-e-ricevuta.md)). Nessuno guarda **che cosa** c'è
scritto. Un'organizzazione non può dire «gli IBAN non escono dall'azienda»: può solo vietare i
provider remoti a tutti, o fidarsi.

Quattro fatti limitano le scelte:

- **Nell'inoltro fedele parte il corpo del client.** Con Claude Code e Codex il provider
  riceve i byte originali, salvo il nome del modello. Cambiare la richiesta canonica non
  cambia quello che parte.
- **Nell'inoltro fedele lo stream passa a pezzi di byte,** come arrivano. Un evento può essere
  spezzato fra due pezzi: il primo esce prima che si sappia che cosa dice l'evento.
- **Il modello canonico non trattiene gli eventi**
  ([canonical-model.md](../spec/canonical-model.md)). Una risposta già partita si può solo
  interrompere.
- **I payload non si registrano,** salvo scelta diversa (invariante 7). Ricevuta ed evento
  possono dire quale regola è scattata, non su quale testo.

Che cosa c'è già:

- i riconoscitori della redazione dei payload
  ([ADR-0025](0025-cattura-e-archivio-dei-payload.md)): segreti, email, IBAN, carte, telefoni,
  con le cifre di controllo per IBAN e carte;
- il vincolo `local`, applicato dal router in tutti i dialetti;
- l'interfaccia `Filter` della SPI, definita e mai chiamata dal nucleo;
- la categoria d'errore `content_filter`, con la sua forma nei tre dialetti.

## Decisione

**Un guardrail è una regola che cerca qualcosa nella richiesta o nella risposta e, se lo
trova, segnala, tiene la richiesta in casa oppure blocca. Non modifica mai il testo e gira sul
nodo, senza chiamare modelli. Senza regole il comportamento resta quello di oggi.**

### 1. La regola

| Campo | Contenuto |
| --- | --- |
| `name` | Nome breve, unico nel suo livello (`iban-in-casa`). Compare in errori, ricevute ed eventi: non deve contenere dati riservati |
| `check` | Che cosa cerca: uno dei tre controlli qui sotto |
| `on` | `request`, `response` o tutti e due |
| `action` | `flag`, `local` o `block` |

I controlli:

| `check.type` | Che cosa trova |
| --- | --- |
| `detectors` | Uno o più riconoscitori: `secret`, `email`, `iban`, `card`, `phone` |
| `pattern` | Un'espressione regolare dell'organizzazione |
| `tools` | Strumenti fuori da un elenco `allow`, oppure dentro un elenco `deny`. Un nome può finire con `*` (`mcp__github__*`). Per gli strumenti eseguiti dal provider vale anche il tipo |

Le azioni, dalla più leggera alla più severa:

| Azione | Sulla richiesta | Sulla risposta |
| --- | --- | --- |
| `flag` | Prosegue; lo dicono la ricevuta e l'evento | Prosegue; lo dice l'evento |
| `local` | Vale come se il client avesse chiesto il vincolo `local` | Non ammessa: la risposta è già arrivata |
| `block` | Errore, nessuna destinazione chiamata | Errore, o stream interrotto |

Se scattano più regole valgono tutte, quindi conta la più severa.

**Limiti:** 32 regole per livello, 512 caratteri per espressione, 64 nomi per elenco.
L'Admin API rifiuta un'espressione che non si compila, che supera il limite di memoria o che
trova anche il testo vuoto. Il motore è quello della crate `regex`, a tempo lineare:
un'espressione scritta male può costare, non bloccare il nodo.

### 2. Dove si configurano

Una risorsa `.../guardrails` su organizzazione, progetto e chiave, accanto a
`.../logging-policy` e con gli stessi permessi. Ogni modifica finisce nell'audit.

**Le regole in vigore sono l'unione di quelle dei tre livelli.** Un progetto vede le regole
dell'organizzazione, non le può cambiare, e ne aggiunge di sue. Aggiungere una regola può solo
restringere: due elenchi `allow` lasciano passare solo gli strumenti presenti in entrambi, e
la stessa ricerca con un'azione più severa vince. Quindi qui non servono né il controllo
`policy_widens_parent` né i blocchi che ha la politica di logging.

Le richieste della chat della console seguono organizzazione e progetto.

Lo snapshot passa alla 0.12 con un elenco facoltativo, `guardrails`: ogni voce ha il livello e
le sue regole, scritte una volta sola. Il nodo le unisce e compila le espressioni quando
carica lo snapshot. Un nodo ancora alla 0.11 rifiuta lo snapshot nuovo e continua con quello
che ha ([ADR-0031](0031-compatibilita-snapshot-ed-eta-massima.md)): non riceve regole che poi
ignorerebbe, ma finché non è aggiornato **non le applica**. La guida lo dice, e la console
mostra già quale versione della configurazione ha applicato ogni nodo.

### 3. La richiesta

Il controllo sta dopo l'autenticazione e la lettura della richiesta, e **prima del routing**,
perché `local` cambia le destinazioni possibili. Vale per Chat Completions, Messages,
Responses, embedding, `count_tokens` (anche lì il prompt va al provider) e per l'anteprima
`x-gateway-dry-run`, che dice quali regole scattano.

- **Riconoscitori ed espressioni leggono il corpo ricevuto,** non la forma canonica: tutti i
  valori stringa del JSON. Così vedono istruzioni di sistema, messaggi, argomenti e risultati
  degli strumenti e anche i campi che il gateway non conosce, che nell'inoltro fedele partono
  lo stesso.
- **Gli elenchi di strumenti leggono la forma canonica,** cioè gli strumenti dichiarati.
- **Quello che non si legge si dichiara.** Immagini, audio, documenti binari, indirizzi di
  file, token già calcolati per gli embedding e ragionamento cifrato non sono testo. Se ce ne
  sono, e una regola avrebbe dovuto guardarli, la ricevuta porta `unread:<tipo>`. Non blocca.

Una richiesta bloccata riceve **400**, categoria `content_filter`, codice nuovo
`guardrail_blocked`, non ritentabile e senza fallback. Il messaggio porta il nome della
regola, mai il testo trovato. Se `local` non lascia destinazioni l'errore è lo stesso, e dice
che per quel modello non ce n'è una in casa.

I limiti di frequenza si contano dopo: una richiesta bloccata non consuma quota, come oggi una
richiesta fermata da una policy.

### 4. La risposta

- **Risposta intera:** si controlla prima di mandarla. Se una regola blocca, il client riceve
  lo stesso `400 guardrail_blocked`. Il provider ha già lavorato: consumo e costo si contano.
- **Stream:** si controlla ogni evento prima di mandarlo. L'evento che completa la violazione
  non parte; al suo posto parte l'evento d'errore del dialetto, e la connessione verso il
  provider si chiude. Il consumo si stima come quando è il client a interrompere.

**Che cosa può uscire prima.** Il testo arriva a frammenti e nessuno viene trattenuto: di un
IBAN su sei frammenti il client può averne ricevuti cinque. La regola interrompe, non cancella.
Chi non lo accetta chiama senza stream.

Dettagli che servono perché funzioni:

- Per ogni blocco (testo, ragionamento, argomenti di uno strumento) il nodo tiene gli ultimi
  4 KB, e cerca lì a ogni frammento. Una corrispondenza più lunga di 4 KB può sfuggire. Di una
  chiave privata basta quindi la riga iniziale.
- **Nell'inoltro fedele, se c'è una regola sulle risposte, il nodo manda solo eventi interi.**
  I byte restano identici; cambia solo dove si tagliano. Senza regole sulle risposte tutto
  resta com'è.
- Un numero di carta deve avere anche il prefisso e la lunghezza di un circuito. Oggi bastano
  da 13 a 19 cifre con la cifra di controllo giusta. In uno stream il numero cresce una cifra
  alla volta, e un codice qualsiasi di 16 cifre scatterebbe per caso una volta su tre; con il
  prefisso e la lunghezza, 4 su 100. La redazione dei payload resta larga: lì un falso positivo non
  ferma niente.
- Un elenco di strumenti sulla risposta guarda le **chiamate** che il modello fa. È utile con
  le CLI di coding, che dichiarano sempre tutti i loro strumenti: vietarne uno sulla richiesta
  le fermerebbe del tutto.

### 5. Che cosa resta scritto

- **Ricevuta** (`x-gateway-receipt` e quella firmata): una chiave nuova, `guardrails`, con
  elementi `azione:livello/nome`, per esempio `local:org/iban-in-casa`, e `unread:<tipo>`. C'è
  solo se c'è qualcosa da dire. Una richiesta bloccata **ha** la ricevuta, con `attempts=0`: è
  la prova che non è uscito niente. Non usa `warnings`, perché in modalità `strict` un avviso
  toglie destinazioni.
- **Evento di consumo:** le regole scattate, con livello, azione, lato (richiesta o risposta) e
  numero di corrispondenze. Anche quelle nate in uno stream, che nella ricevuta non possono
  stare perché gli header sono già partiti. Il ledger le conserva e la console le mostra.
- **Traccia e metriche:** gli stessi fatti sullo span, e un contatore per azione e lato.
- **Mai,** da nessuna parte: il testo trovato, la sua posizione, la sua impronta.

### 6. La SPI

I guardrail sono il primo `Filter` del nucleo. L'interfaccia non ha ancora né chi la
implementa né chi la chiama, quindi si corregge adesso
([extensibility.md](../architecture/extensibility.md)):

- riceve la richiesta di chat **o di embedding**, e il corpo originale;
- può rispondere «prosegui», «tieni in casa», «rispondi tu» (serve alla cache semantica della
  fase 11) o «rifiuta», con l'elenco delle regole scattate;
- **non può più restituire una richiesta o una risposta modificata.** Nell'inoltro fedele la
  modifica non avrebbe effetto, e un filtro che vale solo in metà dei casi inganna.

Riconoscitori e regole stanno in una crate a parte, usata dal nodo e dal piano di controllo:
l'espressione che l'Admin API accetta è la stessa che il nodo compila.

### 7. Quanto costa

Misurato sul PC di sviluppo con i riconoscitori di oggi, tutti accesi, su documenti e sorgenti
di questo repository:

| Testo | Tempo |
| --- | --- |
| 10 KB | 0,14 ms |
| 100 KB | 2 ms |
| 1 MB | 20 ms |
| Una coda di 1 KB a ogni frammento di stream | 0,014 ms |

Il nodo esegue solo i controlli che una regola usa. Sopra i 64 KB il controllo gira fuori dai
thread che servono le connessioni, per non fermare le altre richieste. La misura si ripete
sul codice finito, con la coda da 4 KB e le espressioni dell'organizzazione.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Mascherare il dato e proseguire | Nell'inoltro fedele andrebbe riscritto il corpo del client, compresi blocchi firmati dal provider e cache del prompt. Il modello lavorerebbe su un testo diverso senza saperlo |
| Un modello che classifica il testo | Costo e attesa su ogni richiesta, e un'altra destinazione che vede il prompt. Potrà arrivare con un altro ADR, come nuovo tipo di `check` |
| Trattenere lo stream, tutto o una finestra | Tutto: si perde lo streaming. Una finestra: ritardo su ogni risposta, e una corrispondenza più lunga esce lo stesso |
| Regole solo sull'organizzazione | Un progetto che tratta dati sanitari dovrebbe imporre le sue regole a tutti |
| Regole sul modello logico | La stessa richiesta passerebbe cambiando modello. Per dire «questo modello solo in casa» c'è già Cedar |
| Condizioni sul contenuto dentro Cedar | Cedar decide su attributi, non cerca nel testo. Le due cose restano separate: Cedar dice chi va dove, i guardrail che cosa passa |
| Controllare solo la forma canonica | Un campo sconosciuto partirebbe in inoltro fedele senza che nessuno l'abbia letto |
| Bloccare quello che non si può leggere | Fermerebbe ogni immagine appena esiste una regola sulle email. Può diventare un'opzione della regola, se qualcuno la chiede |

## Conseguenze

- Un'organizzazione può dire «questi dati non escono» e averne la prova per ogni richiesta,
  firmata.
- **Una conversazione bloccata resta bloccata.** Le CLI di coding rimandano ogni volta tutta la
  storia: un IBAN scritto al terzo messaggio ferma anche il quarto. Serve una sessione nuova.
  Per lo stesso motivo `local` tiene in casa tutto il resto della conversazione. La guida lo
  dice, e consiglia di cominciare con `flag` e guardare i numeri prima di bloccare.
- **Non è una difesa contro chi vuole aggirarla.** Un dato scritto in base64, a lettere o in
  un'immagine passa. Serve contro la distrazione. La prompt injection resta fuori perimetro
  ([security.md](../security.md)).
- I falsi positivi esistono, soprattutto con `phone` e `email` nel codice sorgente.
- Le espressioni dell'organizzazione stanno nella configurazione e nello snapshot, in chiaro:
  non vanno usate per elencare i dati da proteggere, per esempio i nomi dei clienti.
- Chi riceve l'errore legge il nome della regola: conviene sceglierne uno che spieghi.
- **Criterio di uscita** ([roadmap](../roadmap.md#fase-92-guardrail-fatta)): in CI, con un provider
  finto, una richiesta bloccata non arriva a nessun provider, tradotta o fedele, e la ricevuta
  lo dice; uno stream che viola una regola si interrompe con un errore leggibile nei tre
  dialetti.
- **Da aggiornare prima del codice:** `spi.md`, `configuration.md` con lo snapshot 0.12,
  `inference-api.md`, `canonical-model.md` e `canonical-mappings.md` per il codice d'errore,
  `admin-api.md` con l'OpenAPI, gli schemi di evento, ricevuta e anteprima. Con il codice:
  `security.md`, `dashboard`, `clients.md`, la guida di installazione e il glossario.
