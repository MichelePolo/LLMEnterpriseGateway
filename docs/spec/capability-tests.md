# Specifica: prove di capacità

**Stato: fatta nella fase 8.3 e rilasciata con la 0.8.0. Il nodo esegue le prove, il piano
di controllo le affida e ne salva gli esiti, la console mostra la matrice e le lancia; la CI
prova tutto con un Ollama finto, e una sessione con tre modelli Ollama veri ha chiuso il
criterio d'uscita**
([ADR-0056](../adr/0056-prove-di-capacita.md)). Suite 0.1:
[suite.json](../../spec/fixtures/capability-tests/0.1/suite.json), con i
[casi di valutazione](../../spec/fixtures/capability-tests/0.1/cases.json) e
l'implementazione di riferimento
[capability_tests.py](../../spec/tools/capability_tests.py). Contratti: le operazioni
`capability-tests` e `observed-capabilities/apply` dell'[Admin API](../../spec/openapi/admin.yaml),
il lavoro `CapabilityTestJob` e il risultato `CapabilityTestOutcome` della
[distribuzione](../../spec/openapi/distribution.yaml), l'esito di ogni prova in
[result.schema.json](../../spec/schemas/capability-tests/0.1/result.schema.json).
Il codice: il crate `lgw-capability-tests` (suite, richieste, valutazione, costo), che ripete
i casi del riferimento nei suoi test; l'esecuzione nel nodo, in
`crates/gateway/src/capability_tests.rs`; nel piano di controllo la coda e i risultati in
`crates/control-plane/src/capability_tests.rs` e l'Admin API in
`crates/control-plane/src/api/capability_tests.rs`.

Una prova di capacità manda a un deployment poche richieste fisse e guarda se la capacità
c'è davvero. L'esito diventa una **capacità osservata**, accanto a quella dichiarata. Il
piano delle richieste usa solo le capacità dichiarate: un esito ci entra quando l'admin lo
applica ([sotto](#applicare-gli-esiti)).

## La suite

La suite è un contratto versionato: prompt, schemi, immagini, limiti di output e regole di
valutazione. Il nodo la compila dentro di sé e il piano di controllo la usa per la stima del
costo. Una prova porta solo il nome delle prove e i colori delle immagini, mai un testo
([sicurezza](../security.md#prove-di-capacità)).

La versione segue le regole del modello canonico: una minore può aggiungere prove, ma non
cambiare le richieste o le regole di quelle che ci sono. Cambiare una richiesta o una regola
fa una suite nuova, e gli esiti delle suite diverse non si confrontano.

## Le prove

| Prova | Capacità | Richieste | Passa se |
| --- | --- | --- | --- |
| `tools` | `tools` | 1: una funzione `record_number` con un parametro intero `n`, e il prompt che chiede di chiamarla con 7 | Una sola chiamata, a `record_number`, con argomenti JSON validi per lo schema e `n` uguale a 7 |
| `streaming_tools` | `streaming_tools` | 1: la stessa, in streaming | Le stesse condizioni sullo stream ricomposto, e i frammenti degli argomenti uguali alla chiamata finale |
| `structured_output` | `structured_output` | 1: uno schema JSON con un campo `color` obbligatorio a valori fissi | Il testo è JSON valido per lo schema |
| `vision` | `vision` | 2: ciascuna con un'immagine PNG di un solo colore | Ogni risposta nomina uno solo dei quattro colori, quello giusto |
| `reasoning` | `reasoning` | 1: ragionamento con sforzo basso, e un prompt che chiede un passaggio | La risposta ha un blocco di ragionamento, anche cifrato, o token di ragionamento |

Regole comuni a tutte le richieste:

- **La strada.** La richiesta è canonica e va alla destinazione del deployment, con il suo
  adattatore, il suo Bifrost, la credenziale dello snapshot e le regole di uscita. Il
  dialetto del client è `chat_completions`, senza corpo originale: è la strada tradotta.
  L'inoltro fedele di Messages e Responses verso la stessa famiglia passa il corpo del
  client e non dipende dalle capacità.
- **Niente instradamento.** Nessun modello logico, nessun ripiego, nessuna policy Cedar,
  nessun vincolo: la prova chiama un solo deployment.
- **Temperatura.** Ogni richiesta, tranne quella di `reasoning`, manda temperatura 0. Se il
  provider la rifiuta con `invalid_request`, il nodo la rimanda una volta senza temperatura,
  e conta solo la seconda risposta.
- **Limiti.** Ogni richiesta ha il suo `max_output_tokens` nella suite. Il tempo massimo è
  quello del deployment nello snapshot, come per una richiesta normale.

## Esiti

Ogni prova finisce in uno di tre esiti, con un codice:

| Esito | Codice | Quando |
| --- | --- | --- |
| `passed` | `ok` | La condizione della prova è vera |
| `failed` | `dropped_by_adapter` | Il gateway toglie la funzione della prova: un avviso `parameter_dropped` sulla richiesta o sulla risposta, o l'errore `unsupported_feature` |
| `failed` | `rejected_by_provider` | Il provider rifiuta la richiesta con `invalid_request`, anche dopo il secondo invio senza temperatura |
| `failed` | `no_tool_call` | Nessuna chiamata a funzione (anche quando il modello la scrive nel testo) |
| `failed` | `extra_tool_calls` | Più di una chiamata |
| `failed` | `wrong_tool` | Una chiamata a una funzione che non è `record_number` |
| `failed` | `invalid_arguments` | Argomenti che non sono JSON, o non validi per lo schema |
| `failed` | `wrong_value` | `n` diverso da 7 |
| `failed` | `stream_mismatch` | I frammenti degli argomenti nello stream non danno la chiamata finale |
| `failed` | `invalid_json` | Il testo non è JSON |
| `failed` | `schema_mismatch` | JSON non valido per lo schema |
| `failed` | `wrong_color` | La risposta non nomina il colore, ne nomina un altro, o ne nomina più d'uno |
| `failed` | `no_reasoning` | Né blocchi né token di ragionamento |
| `inconclusive` | `truncated` | Il limite di output arriva prima di ciò che la prova guarda |
| `inconclusive` | `refused` | Il modello rifiuta di rispondere, o il filtro dei contenuti lo ferma |
| `inconclusive` | `credentials` | Il provider rifiuta la credenziale (`authentication`, `permission`) |
| `inconclusive` | `model_not_found` | Il provider non conosce il modello |
| `inconclusive` | `rate_limited` | `rate_limited` o `quota_exceeded` |
| `inconclusive` | `timeout` | Tempo scaduto |
| `inconclusive` | `provider_error` | Errore del provider o del gateway, connessione mancata, uscita negata |
| `inconclusive` | `context_exceeded` | Il contesto del modello non basta |
| `inconclusive` | `stream_interrupted` | Lo stream finisce senza la fine della risposta |
| `inconclusive` | `budget_exceeded` | Un budget dell'organizzazione o del progetto predefinito blocca |
| `inconclusive` | `cost_cap` | La richiesta successiva potrebbe superare l'importo confermato |
| `inconclusive` | `snapshot_behind` | Il nodo non ha ancora la versione della configurazione della prova |
| `inconclusive` | `deployment_missing` | Il deployment non è nello snapshot del nodo, o è di un'altra organizzazione |
| `inconclusive` | `expired` | La prova è scaduta prima di questa richiesta |
| `inconclusive` | `node_unavailable` | Nessun nodo ha preso la prova |

Un esito `inconclusive` non dice niente sulla capacità: non smentisce mai una dichiarazione e
non si applica.

### Come si valuta

L'ordine conta, ed è quello dei [casi](../../spec/fixtures/capability-tests/0.1/cases.json):

1. **Condizioni del nodo.** Budget, tetto di spesa, snapshot e scadenza fermano la
   richiesta prima dell'invio, con il loro codice.
2. **Avvisi della funzione.** Conta un avviso `parameter_dropped` con il campo di uno di
   quelli della prova (per esempio `tools` e `tool_choice` per gli strumenti,
   `output_format` per lo schema), di un campo dentro di loro, o senza campo. Il campo si
   confronta senza indici, come lo scrive la ricevuta: gli adattatori scrivono
   `messages[0].content[1]` o `tools[0].strict`, la prova cerca `messages[].content[]` e
   `tools`. Gli altri avvisi, come la temperatura tolta o una funzione approssimata, si
   registrano ma non decidono. Un avviso che conta sulla richiesta ferma la prova prima dell'invio: nessuna
   chiamata e nessun costo.
3. **Errori.** Un errore canonico, anche dentro uno stream, dà l'esito della tabella secondo
   la categoria.
4. **Lo stream**, solo per `streaming_tools`: senza `response_end` dà
   `stream_interrupted`; frammenti degli argomenti diversi dalla chiamata finale danno
   `stream_mismatch`.
5. **Avvisi sulla risposta**, con la regola del punto 2.
6. **Fine della risposta.** Un motivo di arresto `refusal` o `content_filter`, o un blocco di
   rifiuto, dà `refused`; `context_exceeded` dà `context_exceeded`.
7. **La condizione della prova**, guardata sulla prima scelta della risposta. Quando la
   condizione non è vera e il motivo di arresto è `max_tokens`, l'esito è `truncated`, non
   `failed`: il modello non ha avuto spazio per finire.

Lo stream di `streaming_tools` si ricompone con le regole del modello canonico: i blocchi di
`block_end` in ordine, il motivo di `choice_end`, l'uso e gli avvisi di `response_end`.

Gli argomenti della chiamata si leggono come JSON (RFC 8259, quindi niente `NaN`) e si
validano contro lo schema della funzione con JSON Schema 2020-12. Il testo di
`structured_output` è il testo della prima scelta, spazi intorno compresi, senza togliere
blocchi markdown.

La risposta di `vision` si legge così: si cercano le parole `red`, `green`, `blue` e
`yellow` come parole intere, senza distinguere maiuscole. Deve comparirne una sola, ed
essere quella dell'immagine. I due colori li estrae il piano di controllo, uno per
richiesta, con possibili ripetizioni: un modello che tira a indovinare passa una volta su
sedici.

Una prova con più richieste, come `vision`, prende l'esito peggiore: `failed` se una
richiesta fallisce, altrimenti `inconclusive` se una non è conclusiva, altrimenti `passed`.
Il codice è quello della prima richiesta con quell'esito. Il nodo ferma una prova alla prima
richiesta fallita, o a una condizione del nodo: l'esito non può migliorare, e le richieste
in più costerebbero.

## Costo

**La stima.** Il piano di controllo la calcola dal listino dell'organizzazione in vigore,
richiesta per richiesta: i token d'ingresso stimati della suite per il prezzo d'ingresso,
più `max_output_tokens` per il prezzo d'uscita, più il prezzo per richiesta. È un tetto,
non una previsione. Senza prezzo per quel deployment il costo è sconosciuto.

**La conferma.** Una prova su un deployment non locale (la regola di `resource.local`,
[ADR-0039](../adr/0039-modelli-ospitati-in-casa.md)) parte solo con:

- `max_cost_per_deployment` nella valuta del listino, non minore della stima di ciascun
  deployment, quando il costo è noto;
- `accept_unknown_cost: true`, quando il costo è sconosciuto. Allora il tetto non c'è.

Un deployment locale non chiede conferma.

**Il tetto sul nodo.** Il nodo tiene il conto della spesa della prova, dai costi dei suoi
eventi. Prima di ogni richiesta, se la spesa più il caso peggiore di quella richiesta supera
l'importo confermato, quella prova e le seguenti finiscono `inconclusive` con `cost_cap`. Il
secondo invio senza temperatura passa dalla stessa regola. Una richiesta che il provider può
aver addebitato senza dire quanto conta per il tetto il suo caso peggiore: tagliata dalla
scadenza o da un timeout, uno stream interrotto dopo l'inizio, una risposta senza uso, una
risposta che il gateway non sa leggere. Il suo evento porta l'uso stimato, come una
richiesta normale interrotta; una richiesta finita in errore non ne porta, come sul percorso
normale. Conta zero solo una richiesta che non è mai arrivata al provider (connessione
fallita, regole di uscita, credenziale mancante, traduzione rifiutata) o a cui il provider ha
risposto con uno stato d'errore, tranne 408 e 504, che un proxy davanti al provider può
mandare mentre il modello lavora. Il nodo legge al più 1 MiB di uno stream di una prova,
contando i byte di ogni evento serializzato, poi lo considera interrotto.

## Dove girano

1. **Il lancio** è asincrono: l'Admin API risponde `202` con le prove, una per deployment,
   in stato `queued`. Un deployment con una prova `queued` o `running` non ne accetta
   un'altra. Il deployment deve essere in uno snapshot pubblicato: abilitato, con il
   provider abilitato.
2. **Il canale** è il long poll delle prove di connessione
   ([configurazione](configuration.md#prove-di-capacità-dai-nodi)). Un nodo prende le prove
   di capacità solo se dichiara la versione della suite che conosce (`capability_suite`), e
   il piano di controllo gliele dà solo se è la sua. Il nodo si sceglie con le regole dell'ADR-0035; `node_id` lo sceglie
   l'admin d'installazione. Conta anche un nodo che sta eseguendo una prova di capacità: in
   quel momento chiede senza la suite (punto 5). Senza un nodo adatto il lancio risponde
   `409 node_not_connected`. Non c'è ripiego sul piano di controllo.
3. **L'attesa.** Un nodo riceve una prova di capacità alla volta, quindi le prove di un
   lancio aspettano il loro turno, in ordine di lancio. Una prova che nessun nodo prende
   entro 30 secondi da quando tocca a lei scade, con le prove `inconclusive` e
   `node_unavailable`. Un nodo che la prende ha 15 minuti (`expires_at`):
   alla scadenza manda ciò che ha, e le prove non fatte sono `expired`. Il piano di
   controllo accetta il risultato fino a 60 secondi dopo `expires_at`.
4. **Lo snapshot.** La prova porta la versione del primo snapshot che pubblica il deployment
   come la prova l'ha visto (`snapshot_version`). Un nodo con uno snapshot più vecchio aspetta fino a 30 secondi quello nuovo,
   poi risponde `snapshot_behind`. Il nodo usa il deployment del suo snapshot, che deve
   appartenere all'organizzazione della prova.
5. **Una alla volta.** Il nodo esegue le richieste in fila e una prova di capacità alla
   volta. Mentre ne esegue una, chiede solo prove di connessione, con un long poll di 5
   secondi invece di 30: finita la prova, torna a chiedere quelle di capacità entro pochi
   secondi. Lo stesso vale all'avvio, finché non ha uno snapshot.
6. **Fuori dal percorso delle richieste**, come la prova di connessione: le prove non
   passano dall'ammissione e non contano nei rate limit. I budget invece valgono: prima di
   ogni richiesta il nodo controlla quelli dell'organizzazione e del progetto predefinito.

## Eventi di consumo

Ogni richiesta di una prova manda un evento di consumo
([osservabilità](../observability.md#eventi-di-consumo)), con:

- `tenant.project_id`: il progetto predefinito dell'organizzazione;
- `tenant.api_key_id`: `cpt_` seguito dalla parte dell'id della prova dopo il prefisso
  (`ctest_ab12…` → `cpt_ab12…`), che non corrisponde a nessuna chiave;
- `tenant.user_id`: l'admin che ha lanciato la prova;
- `model`: l'`upstream_model` del deployment, perché non c'è un modello logico;
- `dialect`: `chat_completions`, la strada della prova;
- `capability_test`: l'id della prova e il nome della prova (dalla 0.1.5).

Gli eventi entrano nel ledger e nei budget come gli altri. I payload non si salvano: il
contenuto è fisso.

## Risultati

Il nodo restituisce, per ogni prova: esito, codice, numero di richieste, durata, avvisi
(codice e campo), uso e costo, e gli id delle richieste, che sono quelli degli eventi. Mai
il testo della risposta. In più, per tutta la prova: versione della suite, versione del
gateway del nodo, versione dello snapshot e `upstream_model` usato.

Il piano di controllo salva ogni esecuzione e tiene, per deployment e capacità, l'ultimo
esito di una prova arrivata al provider: le **capacità osservate** (`observed_capabilities`
del deployment nell'Admin API). Un esito per una condizione del nodo (`budget_exceeded`,
`cost_cap`, `snapshot_behind`, `deployment_missing`, `expired`, `node_unavailable`) resta
nell'esecuzione, ma non sostituisce l'esito di prima: non dice niente del deployment. Un
esito diventa `stale` quando l'`upstream_model` del deployment non è più quello provato, o
quando sono cambiati il provider, la sua famiglia o il suo indirizzo. Il nodo che l'ha
eseguita lo vede solo l'admin d'installazione.

### Applicare gli esiti

`POST …/deployments/{id}/observed-capabilities/apply` scrive gli esiti nelle capacità del
deployment: `passed` diventa vero, `failed` falso, come valori impostati dall'admin. Senza
elenco applica tutti gli esiti applicabili; con un elenco solo quelli.

- Si applicano solo esiti `passed` e `failed` che non sono `stale`. Un nome con un esito
  diverso, o senza esito, dà `422 observed_capability_not_applicable`; nessun esito
  applicabile dà `409 nothing_to_apply`.
- È una modifica normale: chiede `If-Match`, crea una versione della configurazione e una
  voce d'audit `deployment.capabilities_applied`, e cambia lo snapshot.

### La matrice

La console mostra gli esiti di tutti i deployment di un provider: è la matrice dei modelli di
un'installazione, per esempio dei modelli Ollama. Nella pagina del provider, ogni cella mette
la capacità dichiarata sopra il verdetto dell'ultima prova: confermata, assente, **smentita**
(dichiarata ma fallita, con il codice), in più (non dichiarata ma riuscita), non conclusiva,
superata (`stale`) o non provata. Le smentite si contano in un avviso sopra la matrice.
«Applica» manda solo gli esiti che cambiano un valore dichiarato: applicare un esito uguale
fisserebbe soltanto il valore della famiglia. Il lancio mostra prima la stima di ogni
deployment e lancia ciascuno da solo, con la propria stima come tetto; un costo sconosciuto
va accettato esplicitamente. La
[matrice pubblicata](inference-api.md#matrice-di-compatibilità) cambia una cella solo con
un'esecuzione su un deployment di riferimento, citando data, versione del gateway e suite.
