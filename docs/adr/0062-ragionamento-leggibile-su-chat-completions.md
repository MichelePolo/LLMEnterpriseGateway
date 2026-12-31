# ADR-0062: Ragionamento leggibile su Chat Completions, al client e di ritorno al modello

- **Stato:** Accettato
- **Data:** 2026-12-31
- **Decisori:** Michele Polo; proposta di PhotoAtomic, dettagli proposti dall'agente. In
  revisione si sono aggiunti il secondo nome del campo verso il provider e la regola sul
  ragionamento di un altro modello

## Contesto

Oggi su Chat Completions il ragionamento si perde in due punti:

- **Verso il client.** Il dialetto Chat non scrive i blocchi `reasoning` né gli eventi
  `reasoning_delta`: la tabella dei blocchi di
  [canonical-mappings.md](../spec/canonical-mappings.md#blocchi-di-contenuto) dice
  «✗ (scartato verso Chat)». L'adattatore del provider lo legge (`reasoning`,
  `reasoning_content`, `reasoning_details`) e lo conta, ma il client non lo riceve.
- **Di ritorno al modello.** Un client che rimanda `reasoning_content` sui messaggi
  `assistant` della cronologia lo vede ignorato in silenzio: il dialetto legge di quei
  messaggi solo `content`, `refusal` e `tool_calls`.

Non è solo una questione di visualizzazione. Per alcuni modelli il ragionamento dei turni
precedenti fa parte del contesto atteso:

- **DeepSeek** (V3.2, V4): con gli strumenti nella richiesta il ragionamento di ogni turno
  `assistant` precedente va rimandato in `reasoning_content`; l'API di DeepSeek risponde 400
  se manca ([guida](https://api-docs.deepseek.com/guides/thinking_mode)). Azure AI Foundry
  è più tollerante e risponde lo stesso, per questo il problema non si è visto subito.
- **Kimi** (K2 Thinking, K3): nelle catene di strumenti va conservato l'intero messaggio
  `assistant` con `reasoning_content`; Kimi K3 e K3.1 Pro lo pretendono sempre
  ([guida](https://platform.kimi.ai/docs/guide/use-thinking-models.md)).
- **I server in casa** (vLLM, llama.cpp, SGLang) passano `reasoning_content` ai template di
  chat di Qwen3, DeepSeek e simili.

Senza il proprio ragionamento il modello vede le azioni passate ma non il perché: in una
catena di strumenti ricostruisce il filo a ogni passo, può cambiare strada a metà e spende
più token di ragionamento.

Il caso che ha fatto emergere il problema: Pi, CLI di coding su Chat Completions, verso
DeepSeek-V4-Pro su Azure AI Foundry tramite un provider `openai_compatible`. Pi legge
`reasoning_content` dallo stream e lo rimanda nello stesso campo; lo stesso fanno OpenCode e
altre CLI OpenAI-compatibili ([clients.md](../clients.md#cli-openai-compatibili)).

`reasoning_content` non è un campo dell'API di OpenAI: è la forma di fatto dei server
compatibili (DeepSeek, Kimi, vLLM, llama.cpp). OpenAI su Chat Completions non restituisce il
ragionamento; xAI su Chat Completions lo conta ma non lo mostra.

## Decisione

Su Chat Completions il ragionamento **leggibile** viaggia nel campo `reasoning_content`, nei
due sensi: il nodo lo scrive nella risposta al client e lo legge sui messaggi `assistant`
della cronologia. Verso il provider lo riporta solo ai server compatibili che ragionano, anche
con il nome `reasoning`, il solo che Ollama legge. Il
ragionamento cifrato o firmato resta escluso, come oggi.

### 1. Verso il client

- **Risposta intera.** `choices[].message.reasoning_content` è il testo dei blocchi
  `reasoning` della scelta, in ordine: `text` e, se manca, le parti di `summary`. Se
  non c'è testo il campo non c'è.
- **Stream.** `reasoning_delta` e `reasoning_summary_delta` diventano
  `delta.reasoning_content`, nel pezzo della loro scelta.
- **Ragionamento firmato.** Il testo di un blocco `thinking` di Anthropic è leggibile e va
  al client, ma la firma no: Chat Completions non ha dove portarla. Se il client lo
  rimanda, torna senza firma e verso Anthropic si omette, come già fa l'uscita Messages per
  il ragionamento senza firma.
- **Messages e Responses tradotti** non cambiano: lì il ragionamento di un'altra famiglia
  resta fuori (sezioni «servito da un'altra famiglia» delle mappature).

### 2. Dal client

- Sui messaggi `assistant` il dialetto legge `reasoning_content`: una stringa non vuota
  diventa un blocco `reasoning` con `text` e senza parte opaca, primo del messaggio, prima
  del testo e delle chiamate a strumenti.
- Una stringa vuota o `null` non lascia blocchi: Pi manda `""` quando il turno non aveva
  ragionamento. Un altro tipo dà 400 con il campo, come per i campi noti.
- Il campo non è di primo livello: non tocca `unknown_fields` né l'elenco dei campi
  inoltrati ([ADR-0058](0058-elenco-dei-campi-inoltrati-su-chat-completions.md)).

### 3. Verso il provider

Il messaggio `assistant` del corpo Chat Completions porta il testo dei suoi blocchi
`reasoning` senza parte opaca quando, insieme:

- il deployment è servito dall'adattatore OpenAI-compatibile: le famiglie
  `openai_compatible`, `vllm`, `ollama` e `lmstudio`, che la SPI vede tutte come
  `openai_compatible`;
- il deployment ha la capacità `reasoning`.

Il testo va in due campi uguali, `reasoning_content` e `reasoning`, perché i server non
usano lo stesso nome e il nodo li vede tutti come una famiglia sola:

| Server | `reasoning_content` | `reasoning` |
| --- | --- | --- |
| DeepSeek, Kimi | Lo chiedono | Non documentato |
| llama.cpp | Lo legge | Lo passa al template di chat, come ogni campo in più |
| vLLM | Accettato, ma deprecato: lo rinomina `reasoning` | Lo legge; se ci sono tutti e due, vale questo |
| Ollama | Lo ignora | Lo legge |

Le righe di llama.cpp e vLLM vengono dal loro codice del 2026-12-31. Quella di Ollama è
misurata con la 0.40.26: con lo stesso testo di 200 parole i token di ingresso restano 88 con
`reasoning_content` e diventano 294 con `reasoning`. Un server che non conosce un campo di
solito lo ignora; se uno lo rifiuterà, la strada è la capacità scartata fra le alternative.

**Il ragionamento di un altro modello.** Senza firma il nodo non sa chi ha prodotto il testo.
Se il client cambia modello, o un ripiego cambia deployment, il ragionamento di un modello
arriva a un altro come se fosse suo: per esempio quello di Claude a DeepSeek. Il nodo lo
passa lo stesso, come già fa con `content` e con le chiamate a strumenti della cronologia,
che hanno lo stesso problema. Un vincolo sulla destinazione, come `local`, vale per l'intera
richiesta e quindi anche per il ragionamento.

Verso le rotte di Bifrost il ragionamento leggibile resta fuori senza avviso, come oggi:

- OpenAI e xAI non lo restituiscono su Chat Completions e non lo chiedono;
- verso Google la firma viaggia già nell'id della chiamata;
- Anthropic e Responses hanno le loro regole.

Il ragionamento cifrato verso Chat Completions continua a scartarsi con
`opaque_reasoning_dropped`.

### 4. Cosa non cambia

- **Metering.** Il consumo resta quello del provider. I token del ragionamento rimandato
  sono token di ingresso, contati e prezzati come gli altri.
- **Cache dei prompt.** La cronologia resta identica da un turno all'altro, quindi la cache
  dei prefissi del provider lavora come prima.
- **Payload.** Il payload salvato è il corpo verso il client, e da ora contiene anche il
  ragionamento. Vale la politica di logging della chiave, con la redazione che lavora su
  tutte le stringhe ([ADR-0005](0005-logging-payload-configurabile.md)). Il default resta
  solo metadati.
- **Modello canonico, snapshot e SPI**: nessuna modifica. Blocchi ed eventi di ragionamento
  esistono già.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Lasciare tutto com'è | DeepSeek e Kimi perdono il filo nelle catene di strumenti; l'API di DeepSeek rifiuta la richiesta |
| Solo verso il client, senza ritorno | Risolve la visualizzazione, non la qualità: il modello continua a non vedere il proprio ragionamento |
| Solo il campo `reasoning` (Ollama, OpenRouter) | Pi e OpenCode leggono prima `reasoning_content`, e DeepSeek e Kimi lo chiedono con questo nome. Verso il client c'è solo `reasoning_content`; verso il provider ci sono tutti e due. Il dialetto continua a leggere `reasoning` dai provider |
| Solo `reasoning_content` anche verso il provider | Ollama lo ignora senza dirlo: il ragionamento partirebbe e nessuno lo leggerebbe |
| Una capacità nuova del deployment per il ritorno | Una versione dello snapshot e una voce della console per un comportamento che dipende dall'adattatore, come le altre regole di `Target`. Resta la strada se un server rifiuterà il campo |
| Scriverlo solo su richiesta del client (un campo o un header) | Le CLI non lo chiederebbero: leggono il campo se c'è. I client che non lo conoscono lo ignorano |
| Solo verso `openai_compatible` e `vllm` | La SPI vede tutti i server in casa come `openai_compatible`: distinguerli chiederebbe la famiglia dello snapshot nella SPI, per un campo che gli altri ignorano |

## Conseguenze

- **Più facile.** Le CLI su Chat Completions mostrano il ragionamento. DeepSeek, Kimi e i
  modelli che ragionano sui server in casa ritrovano il proprio ragionamento nelle catene di
  strumenti.
- **Più difficile.** Le risposte e la cronologia crescono del testo del ragionamento, e i
  token di ingresso con loro. La cache dei prefissi ne assorbe la maggior parte.
- **Rischio.** Un client che mostra tutti i campi del messaggio mostrerà anche il
  ragionamento. È testo prodotto dal modello come `content`, con le stesse regole.
- **Aperto.** Con gli strumenti l'API di DeepSeek chiede `reasoning_content` su *ogni*
  messaggio `assistant` precedente, anche vuoto. Il nodo lo scrive solo quando c'è testo:
  una cronologia nata prima di questo cambio, o con turni senza ragionamento, verso
  `api.deepseek.com` può ancora dare 400. Si chiude con una riga di `Target` se servirà.
- **Documenti da aggiornare:**
  - [canonical-mappings.md](../spec/canonical-mappings.md): blocchi, eventi di stream e
    regole del ragionamento su Chat Completions;
  - [inference-api.md](../spec/inference-api.md#per-dialetto-di-ingresso): la riga del
    dialetto;
  - `spec/openapi/inference.yaml`: messaggi, risposta e pezzi dello stream;
  - [clients.md](../clients.md#cli-openai-compatibili): le CLI OpenAI-compatibili;
  - i casi del modello canonico: il caso 14.
