# ADR-0066: Versioni della configurazione: contenuto, confronto e rollback

- **Stato:** Accettato
- **Data:** 2027-01-01 (accettato lo stesso giorno)
- **Decisori:** Michele Polo (scelte del 2027-01-01: l'importazione non entra nella fase 10.1;
  gli accessi restano fuori dal rollback; il piano elenca gli accessi cambiati; prima e dopo
  nell'audit delle chiavi); dettagli proposti dall'agente

## Contesto

Ogni modifica della configurazione crea una versione, ma `config_versions` conserva solo il
riassunto: chi, quando, quale risorsa. Chi rompe una rotta vede **che** è cambiata, non **che
cosa**, e non può tornare indietro. I contratti di confronto, rollback ed esportazione sono in
`admin.yaml` dalla v0.1, senza codice.

I fatti che limitano le scelte:

- **La configurazione sta in tabelle**, una per tipo di risorsa. Non c'è un documento unico da
  cui ripartire; lo snapshot dei nodi non va bene, perché contiene credenziali cifrate, hash
  delle chiavi e tutte le organizzazioni.
- **Le versioni nascono in un punto solo**, `audit::config_change_as`, che blocca la riga
  dell'organizzazione nella stessa transazione della modifica.
- **I segreti non si possono ripristinare.** Cancellare un provider cancella la sua credenziale.
- **Le chiavi possono essere migliaia.** Nel gateway quotidiano 18 versioni su 105 riguardano
  solo chiavi.
- **Nella configurazione ci sono anche accessi:** chiavi revocate, identity provider spenti,
  approvazioni di strumenti MCP ritirate. Tornare indietro alla lettera li riaprirebbe.

A che cosa serve il rollback: annullare un errore recente e chiudere un esperimento. Per
cercare un guasto serve il confronto, per sapere chi ha cambiato che cosa l'audit, per un
database perso `lgw backup` e `restore`, che riportano anche gli accessi.

## Decisione

**Ogni versione conserva un documento senza segreti della configurazione dell'organizzazione.
Il rollback ne riapplica la parte che riguarda il traffico, come versione nuova, e non riapre
accessi a persone, chiavi o strumenti. Prima di applicarlo mostra che cosa farà.**

### 1. Che cosa si conserva

Il documento si scrive nella transazione della modifica, dopo le sue scritture. Documenti
uguali si salvano una volta sola, per digest: una versione che riguarda solo una chiave non ne
aggiunge uno.

| Nel documento | Fuori |
| --- | --- |
| Organizzazione, progetti, provider, deployment, modelli e rotte, policy, listini, identity provider, server MCP con i digest degli elementi approvati | Chiavi e tutto ciò che è agganciato a una chiave, membri, inviti |
| Limiti, politica di logging e guardrail di organizzazione e progetti | Salute, capacità osservate, consumi |

- **Niente segreti.** Di una credenziale c'è solo `has_credential`.
- **Risorse per identificativo**, non in elenco: `/resources/models/mdl_.../route`. Con un
  elenco, una risorsa in più sposterebbe tutte le altre nel confronto.
- **`schema_version`** e un JSON Schema in `spec/schemas/`.
- **Da quando.** All'avvio il piano di controllo salva il documento della versione corrente di
  ogni organizzazione che non ce l'ha: dopo l'aggiornamento si può tornare subito a quello
  stato. Le versioni precedenti restano senza contenuto, e l'elenco lo dice (`has_content`).
- **Conservazione:** tutte, come oggi.

### 2. Confronto ed esportazione

- `GET .../versions/{version}/diff?against=` risponde con la JSON Patch del contratto e con
  `changes`, leggibile: risorsa, nome, campo, prima e dopo. La console usa `changes`.
- `GET .../config/export?version=` restituisce il documento in JSON. Il YAML del contratto si
  toglie: servirà, se servirà, con l'importazione.

### 3. Che cosa tocca il rollback

| Risorsa | Il rollback |
| --- | --- |
| Modelli e rotte, policy, limiti, logging e guardrail di organizzazione e progetti | Tornano com'erano; quelli nati dopo si cancellano, perché una versione sa ricrearli |
| Provider, deployment | Tornano com'erano; quelli nati dopo **si spengono**, non si cancellano |
| Server MCP | Tornano indirizzo, tempi e stato; quelli nati dopo si spengono. Progetti assegnati, permesso di fare domande e approvazioni restano quelli di adesso |
| Chiavi, membri, identity provider, domini email, listini, organizzazione, progetti | Non si toccano |

- **Una risorsa cancellata rinasce con lo stesso identificativo**, così le rotte la ritrovano. Un
  provider che aveva una credenziale rinasce spento e senza. Un server MCP rinasce spento, senza
  progetti e senza approvazioni.
- **Destinazione cambiata.** Se il rollback cambia `family` o `base_url` di un provider, oppure
  indirizzo o header della credenziale di un server MCP, la credenziale si stacca e la risorsa
  resta spenta finché un admin non ne mette una nuova. Un provider che non ne ha, né adesso né
  nella versione scelta, resta acceso.
- **Un rollback si annulla con un altro rollback.** Spegnere invece di cancellare serve a
  questo: la credenziale di un provider nato dopo non si perde. Si perde solo quella staccata
  per un cambio di destinazione.

### 4. Come si applica

`POST .../versions/{version}/rollback`, per l'admin di organizzazione, con `If-Match` sulla
versione corrente.

- **`dry_run=true` è il valore predefinito**, come per l'importazione. Risponde con il piano:
  modifiche, risorse spente, credenziali staccate, modelli che restano senza una destinazione
  accesa e problemi che lo impediscono.
- **Le protezioni sono a parte nel piano:** ogni modifica a policy, guardrail, limiti e politica
  di logging. Un rollback può toglierne una aggiunta dopo, e chi conferma deve vederlo.
- **Il piano dice anche che cosa non ripristina:** gli accessi cambiati dalla versione scelta a
  oggi e lasciati come sono, cioè identity provider, organizzazione, progetti, domini, chiavi,
  approvazioni e assegnazioni dei server MCP. Chi cerca un guasto li corregge a mano, se serve.
- **Il piano e l'applicazione usano lo stesso codice:** la prova esegue il rollback in una
  transazione e la annulla.
- **Valgono i controlli di oggi.** Ogni risorsa passa dalle stesse verifiche di un salvataggio,
  comprese le regole di uscita. Basta un problema e non cambia niente (`422`).
- **Una sola versione nuova**, con `rolled_back_from`, e un solo evento d'audit
  `config.rolled_back` con l'elenco delle risorse. La storia non si riscrive.
- **Errori:** `409 version_without_content`, `409 nothing_to_roll_back`, `412` se nel frattempo
  qualcuno ha salvato.

Per i nodi non cambia niente: ricevono uno snapshot nuovo, come dopo ogni modifica.

### 5. Il prima e il dopo delle chiavi, nell'audit

Le chiavi non sono nel documento, quindi il confronto non le mostra. Gli eventi d'audit che
riguardano una chiave (creazione, modifica, rotazione, revoca e i suoi limiti, logging e
guardrail) portano in `details.changes` i campi cambiati, con il valore di prima e di dopo.
Mai il segreto, né il suo hash. Gli eventi già scritti restano senza.

### 6. La console

Una pagina **Versioni**, per l'admin di organizzazione: elenco, confronto fra due versioni,
piano del rollback, conferma con motivo, poi la propagazione ai nodi.

### Ordine del lavoro

1. Contratti: `admin.yaml`, JSON Schema del documento, casi di prova.
2. Documento salvato a ogni versione, esportazione, confronto; prima e dopo nell'audit delle
   chiavi.
3. Rollback con il piano.
4. Console, documentazione e prova del criterio di uscita della
   [fase 10.1](../roadmap.md#fase-101-versioni-e-rollback-della-configurazione-fatta).

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Conservare solo la differenza di ogni modifica | Per tornare indietro bisogna riapplicarle tutte; un solo errore rovina ogni versione precedente. Il documento è piccolo: lo snapshot intero del gateway quotidiano è di 35 KB |
| Usare gli snapshot dei nodi | Contengono credenziali e hash, sono di tutta l'installazione e cambiano formato con il nodo |
| Ripristinare tutto, identity provider compresi, come dice il contratto v0.1 | Riaccenderebbe un login spento, con i ruoli che assegna ai gruppi, o chiuderebbe fuori l'admin che fa il rollback. Il contratto si corregge |
| Mettere le chiavi nel documento | Crescerebbe a ogni chiave creata, e il rollback non le tocca. La loro storia è nell'audit, con il prima e il dopo |
| Una scelta per ripristinare anche gli accessi | Un accesso chiuso apposta potrebbe riaprirsi senza che nessuno se ne accorga; un login spento per errore si vede subito e si riaccende a mano |
| Cancellare provider e server MCP nati dopo | Perderebbe credenziali e approvazioni: il rollback non si potrebbe annullare |
| Ripristinare una risorsa sola | Una rotta torna indietro senza il deployment che usa. Il confronto mostra il valore di prima, e per una risorsa sola si corregge a mano |
| Includere l'importazione | Accetta un documento da fuori, con conflitti e riferimenti mancanti. Userà lo stesso documento e lo stesso piano |

## Conseguenze

- Un errore di configurazione si vede e si annulla in pochi passi, senza ricostruire a memoria.
- Dopo un rollback la configurazione può non essere identica alla versione scelta: restano
  risorse spente, chiavi e accessi di oggi. Il piano lo dice prima, il confronto dopo.
- Un rollback può togliere una protezione aggiunta dopo la versione scelta. È una scelta
  dell'admin, resa visibile dal piano e dall'audit.
- Un tipo di risorsa nuovo va aggiunto anche al documento e al rollback: un test confronta le
  tabelle della configurazione con quelle previste, così non si dimentica.
- Ogni salvataggio legge tutta la configurazione dell'organizzazione. È il piano di controllo,
  non il percorso delle richieste.
- Da aggiornare con il codice: [admin-api.md](../spec/admin-api.md),
  [configuration.md](../spec/configuration.md), [security.md](../security.md),
  [dashboard.md](../dashboard.md), [roadmap](../roadmap.md).
