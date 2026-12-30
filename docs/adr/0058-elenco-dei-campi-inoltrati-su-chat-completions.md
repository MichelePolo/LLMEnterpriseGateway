# ADR-0058: Elenco dei campi inoltrati su Chat Completions

- **Stato:** Accettato
- **Data:** 2026-12-25 (accettato lo stesso giorno)
- **Decisori:** Michele Polo (scelte del 2026-12-25: l'elenco è fisso nel codice; le
  organizzazioni lo limitano con le policy Cedar; quello che il provider restituisce torna
  attraverso l'area di estensione; il payload salvato non contiene i campi restituiti; accettazione con «Accetto» dello
  stesso giorno); dettagli proposti dall'agente

## Contesto

La regola della 8.1 ([ADR-0054](0054-vincoli-della-richiesta-e-ricevuta.md),
[inference-api.md](../spec/inference-api.md#campi-sconosciuti)) dice dove arriva un campo
che il gateway non conosce:

- arriva solo dove il nodo inoltra il corpo originale: Messages verso Anthropic e Responses
  verso OpenAI, in inoltro fedele;
- verso ogni altra destinazione si perde, con l'avviso `parameter_dropped:<campo>`; in
  `strict` e `native` la destinazione esce dal piano.

Chat Completions non ha inoltro fedele: il nodo ricostruisce sempre la richiesta dal
modello canonico. Un campo sconosciuto si perde quindi verso tutte le destinazioni, anche
verso OpenAI o vLLM, che lo capirebbero. Una richiesta con `logprobs` non riceve i
logprobs, e in `strict` non passa.

Nel codice il campo si perde in più punti:

- **All'ingresso** il dialetto tiene solo il nome dei campi sconosciuti
  (`unknown_fields`, al più 16 più `*`). Il valore non arriva nel modello canonico.
- **L'area di estensione** `ext` esiste nei tipi canonici
  ([canonical-model.md](../spec/canonical-model.md#extensions)), ma nessuno la scrive né la
  legge.
- **All'uscita** la risposta canonica non ha posto per `choices[].logprobs`, né nella
  risposta intera né negli eventi dello stream.
- **La capacità `logprobs`** dei deployment esiste nell'Admin API, ma non arriva nello
  snapshot: nessun nodo la legge.

Le destinazioni non sono uguali, anche quando il client parla Chat Completions:

| Destinazione | Come la chiama il nodo | Un campo in più nel corpo |
| --- | --- | --- |
| Server in casa (`openai_compatible`, Ollama, vLLM, LM Studio) | Direttamente, con un corpo Chat Completions | Arriva al server |
| OpenAI | Rotta passthrough di Bifrost, con un corpo Chat Completions | Arriva a OpenAI ([bifrost.md](../spec/bifrost.md)) |
| OpenAI con ragionamento e strumenti | Rotta passthrough di Bifrost, con un corpo Responses | Responses non ha `logprobs` di primo livello |
| xAI, Google | Rotta unificata di Bifrost | Bifrost lo scarta |
| Anthropic | Rotta passthrough di Bifrost, con un corpo Messages | Nessun equivalente |

C'è anche un rischio. Un campo sconosciuto può accendere funzioni del provider che il
gateway non vede:

- `store: true` fa conservare i dati presso OpenAI, contro la politica dei payload e la
  residenza dei dati;
- una ricerca web a pagamento sfugge al metering (invariante 2);
- `service_tier` cambia il prezzo che il listino non conosce.

Il criterio d'uscita della [roadmap](../roadmap.md#fase-85-inoltro-dei-campi-sconosciuti-fatta):
`logprobs` arriva a un deployment OpenAI-compatibile e torna nella risposta, senza avviso.
Con `mode=strict` la stessa richiesta passa verso quel deployment e toglie Anthropic dal
piano. Un campo fuori dall'elenco resta un avviso.

## Decisione

Il nodo inoltra alle destinazioni che parlano Chat Completions i campi di un **elenco fisso
nel codice**, e riporta al client i campi di risposta che l'elenco dichiara. I valori
viaggiano nell'area di estensione del modello canonico, all'andata e al ritorno. Le
organizzazioni limitano l'uso con le policy Cedar. Il payload salvato non contiene i campi
restituiti.

### 1. L'elenco

L'elenco sta nel codice del nodo e in una tabella di
[inference-api.md](../spec/inference-api.md#campi-sconosciuti), una riga per campo. Ogni
riga dice:

- il tipo del valore;
- la capacità del deployment che serve;
- i campi che il provider restituisce;
- l'esame del campo: costo, dati conservati presso il provider, chiamate verso l'esterno.

Si allarga solo con un rilascio, dopo l'esame. Nessuna impostazione lo allarga.

I primi due campi:

| Campo | Valore | Capacità | Restituisce | Esame |
| --- | --- | --- | --- | --- |
| `logprobs` | booleano | `logprobs` | `choices[].logprobs` | Nessun costo in più, niente conservato, nessuna chiamata esterna |
| `top_logprobs` | intero da 0 a 20 | `logprobs` | Dentro `choices[].logprobs` | Come `logprobs` |

Regole:

- **Il valore si controlla all'ingresso.** Un tipo sbagliato dà `400 validation_failed` con
  il puntatore del campo, come per i campi noti.
- **Un campo dell'elenco non è sconosciuto**: non entra in `unknown_fields`. Ogni altro
  campo segue la regola di oggi.
- **Solo Chat Completions.** Messages e Responses hanno già l'inoltro fedele verso il loro
  fornitore.

### 2. Dove arrivano

Il valore entra nella richiesta canonica in `ext.chat_completions`: la chiave è il nome del
dialetto, come vuole la regola dell'area di estensione.

Quali destinazioni ricevono il campo lo decide l'adattatore, perché sa con quale corpo
chiama. Una funzione nuova della [SPI](../spec/spi.md) dice, per una destinazione e una
richiesta, quali campi dell'elenco porterà il corpo:

- **L'adattatore OpenAI-compatibile** (server in casa): li porta tutti, se il deployment ha
  la capacità richiesta.
- **L'adattatore Bifrost**: li porta solo sulla rotta passthrough di OpenAI per Chat
  Completions, con la capacità richiesta. Non li porta sulla rotta Responses, sulla rotta
  unificata (xAI, Google) né verso Anthropic.

La capacità `logprobs` entra nello snapshot, nella versione 0.11. È un'aggiunta, con le
regole di [ADR-0031](0031-compatibilita-snapshot-ed-eta-massima.md): se manca, il campo non
parte, cioè il comportamento di oggi. I valori di partenza restano quelli dell'Admin API: sì
per OpenAI e vLLM, no per gli altri. L'admin la cambia sul deployment.

### 3. Avvisi e modalità

- Verso una destinazione che porta il campo: nessun avviso.
- Verso le altre: `parameter_dropped:<campo>`, come oggi. In `strict` e `native` la
  destinazione esce dal piano.
- L'anteprima e la ricevuta lo mostrano destinazione per destinazione.

Esempio del criterio d'uscita: una rotta con vLLM e Anthropic riceve `logprobs: true` in
`strict`. vLLM resta nel piano; Anthropic esce, con `parameter_dropped:logprobs`.

### 4. Il ritorno

- **Il modello canonico** aggiunge `ext` alle scelte della risposta e un evento di stream
  `extension`, con l'indice della scelta e i valori. Sono solo aggiunte: la versione diventa
  la 0.2.2.
- **L'adattatore** copia solo i campi di risposta che l'elenco dichiara
  (`choices[].logprobs`), e solo se ha inoltrato il campo che li chiede.
- **Il dialetto Chat** li rimette dove il provider li aveva messi: nella scelta della
  risposta intera, nella scelta di ogni pezzo dello stream.
- Un altro campo della risposta che il gateway non conosce resta fuori, come oggi.
- I limiti di dimensione della risposta (64 MiB, 16 MiB per evento) valgono anche qui.

### 5. Le policy

Il contesto dell'azione `infer` riceve `extra_fields`: l'insieme dei campi dell'elenco
presenti nella richiesta. È un'aggiunta allo schema Cedar
([ADR-0026](0026-policy-cedar-sulle-destinazioni.md)). Per esempio, i logprobs solo verso i
modelli in casa:

```cedar
forbid (principal, action == Lgw::Action::"infer", resource)
when { context.extra_fields.contains("logprobs") && !resource.local };
```

- La simulazione (`POST .../policies/evaluate`) accetta lo stesso campo.
- Nessuna impostazione nuova per le organizzazioni.

### 6. Payload e metering

- **La richiesta** si salva intera, come oggi.
- **Dalla risposta salvata** escono i campi restituiti per l'elenco, e il record lo
  dichiara (`omitted: ["logprobs"]`), come fa già per i vettori degli embedding. Il motivo:
  la redazione lavora sul testo, mentre i token di `logprobs` spezzano le parole e i loro
  `bytes` sono numeri. Dai logprobs salvati si potrebbe ricostruire un testo redatto.
- **Il metering** non cambia: l'usage resta quello del provider.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Inoltrare tutti i campi sconosciuti | `store: true`, ricerche a pagamento, `service_tier`: funzioni che il gateway non vede, contro gli invarianti 2 e 7 |
| Catalogo nel codice, acceso dall'installazione | Un'impostazione in più senza un caso che la chieda: l'elenco è corto e ogni campo è già esaminato |
| Elenco libero, scelto dall'admin | Lo stesso rischio del primo, spostato su chi configura |
| Impostazione dell'organizzazione che restringe l'elenco | Le policy Cedar fanno già questo lavoro, destinazione per destinazione. Sarebbero una pagina della console e un campo dello snapshot in più |
| `logprobs` subito nel modello canonico | Vale solo per `logprobs` e chiede traduzioni verso Responses e Messages. Resta la strada per un campo che passa stabilmente dall'estensione ([canonical-model.md](../spec/canonical-model.md#extensions)) |
| Inoltro fedele del corpo Chat Completions verso OpenAI | Porterebbe a OpenAI tutti i campi sconosciuti, non solo quelli esaminati, e non varrebbe per i server in casa, che sono il caso del criterio d'uscita |
| Salvare i logprobs nel payload | La redazione non li copre |

## Conseguenze

- **Più facile.** `logprobs`, e i campi che verranno, arrivano a OpenAI, a vLLM e ai server
  in casa che li capiscono, e la ricevuta lo dice. `strict` funziona anche con questi campi.
- **Più difficile.** Ogni campo nuovo chiede un esame e un rilascio. Cambiano il modello
  canonico (0.2.2), lo snapshot (0.11) e lo schema Cedar, con sole aggiunte. Come sempre si
  aggiorna prima il piano di controllo, poi i nodi.
- **Trovato durante l'analisi.** Quattro campi noti di Chat Completions si perdono verso
  ogni destinazione senza avviso: `verbosity`, `prompt_cache_key`, `metadata`,
  `service_tier`. Inoltre `inference.yaml` dichiara `logprobs`, che il nodo poi scarta. La
  correzione va a parte (`fix:`), prima del codice della 8.5: dove un campo noto non parte,
  il nodo dà l'avviso `parameter_dropped`.
- **Documenti da aggiornare:**
  - [inference-api.md](../spec/inference-api.md#campi-sconosciuti): l'elenco e la regola;
    `inference.yaml`;
  - [canonical-model.md](../spec/canonical-model.md) e gli schemi canonici: la 0.2.2;
  - [configuration.md](../spec/configuration.md#snapshot) e lo schema dello snapshot: la
    0.11;
  - [spi.md](../spec/spi.md): la funzione nuova dell'adattatore;
  - `spec/cedar/gateway.cedarschema` e `admin.yaml`: `extra_fields`;
  - [security.md](../security.md): la minaccia dei campi che accendono funzioni del
    provider;
  - la [roadmap](../roadmap.md#fase-85-inoltro-dei-campi-sconosciuti-fatta).
- **Lavoro, in pull request separate:**
  1. i contratti;
  2. la correzione dei campi noti;
  3. il codice del nodo;
  4. il piano di controllo: snapshot e simulazione delle policy;
  5. la prova del criterio d'uscita con un server finto in CI e una sessione con un modello
     in casa.
