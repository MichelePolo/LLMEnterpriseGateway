# Osservabilità

Ogni richiesta produce tracce, metriche ed eventi di consumo in formati standard, inviabili
a qualunque backend. Niente di tutto questo sta nel percorso sincrono della richiesta.

## Tracce e metriche

- **OpenTelemetry** con le convenzioni semantiche GenAI (attributi `gen_ai.*`: provider,
  modello richiesto e di risposta, token di input e output, motivo di arresto).
- Già nel nodo (fase 5): uno span `chat {modello del provider}` di tipo client per ogni
  tentativo verso un provider, con `gen_ai.operation.name`, `gen_ai.provider.name`,
  `gen_ai.request.model`, `gen_ai.request.max_tokens`, `gen_ai.request.temperature`,
  `gen_ai.response.model`, `gen_ai.response.id` (risposte non in streaming),
  `gen_ai.response.finish_reasons`, `gen_ai.usage.input_tokens` (cache comprese),
  `gen_ai.usage.output_tokens` ed `error.type` con la categoria canonica. Attributi nostri:
  `lgw.request.id`, `lgw.deployment.id`, `lgw.model`. Un fallback produce due span, il primo
  in errore.
- Dalla 0.6.0 (fase 8.1) lo span di ogni tentativo porta `lgw.attempt.local`, vero se la
  destinazione è ospitata in casa. Lo span dell'intera
  richiesta, quando ci sarà, porterà la [ricevuta](spec/inference-api.md#ricevuta) come
  attributi `lgw.receipt.attempts`, `lgw.receipt.local`, `lgw.receipt.translated`,
  `lgw.receipt.mode` e `lgw.receipt.warnings`. Le convenzioni GenAI non hanno attributi
  per questi fatti.
- Con la 6.5e gli embedding hanno lo span `embeddings {modello del provider}`, con
  `gen_ai.operation.name = embeddings` e i soli token di ingresso.
- `gen_ai.provider.name` usa i valori noti delle convenzioni (`anthropic`, `openai`,
  `x_ai`, `gcp.gemini`, `ollama`); le altre famiglie il proprio nome (`vllm`, `lmstudio`,
  `openai_compatible`) ([ADR-0029](adr/0029-metriche-del-nodo-convenzioni-genai.md)).
- L'export è attivo solo se è impostata la variabile standard `OTEL_EXPORTER_OTLP_ENDPOINT`,
  o quella di un solo segnale (`OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`,
  `OTEL_EXPORTER_OTLP_METRICS_ENDPOINT`), con OTLP su HTTP. In sviluppo il profilo `observability` del compose avvia un collector
  OpenTelemetry, che manda le tracce a Jaeger e mostra le metriche in formato Prometheus.
- Oggi c'è uno span per ogni tentativo verso un provider. Uno span per l'intera richiesta,
  con figli per filtri, routing e tentativi, verrà dopo.
- Dalla fase 7.6 le richieste al sidecar Bifrost portano il contesto W3C dello span del
  tentativo (`traceparent`, `tracestate`), solo con l'export delle tracce acceso. Con il
  suo plugin `otel` acceso, Bifrost aggancia le sue span a quella del nodo: lo span HTTP
  della rotta, quello della chiamata al modello (`chat …`, `passthrough …`,
  `passthrough_stream …`) e uno per ogni plugin, circa venti per richiesta. Verificato il
  2026-12-26 con Bifrost v2.9.1, sulle tre strade (passthrough Chat Completions di
  OpenAI, rotta unificata, passthrough Messages di Claude Code in inoltro fedele), con
  richieste intere, in streaming e rifiutate da Bifrost prima del provider. La
  [PR 186](https://github.com/MichelePolo/LLMEnterpriseGateway/pull/186) documenta la
  prova. Verso le altre destinazioni il nodo non manda il contesto.
- Le rotte passthrough di Bifrost passano `traceparent` e `tracestate` al provider così
  come arrivano; la rotta unificata no. Il provider vede un identificativo casuale per
  tentativo, perché ogni tentativo è la radice di una traccia nuova: nessun dato, nessun
  legame tra richieste diverse ([sicurezza](security.md#minacce-principali-prima-lista)).
  Lo script delle chiavi dirette controlla che Bifrost continui così
  ([bifrost.md](spec/bifrost.md#ripetere-la-verifica)).
- Export via OTLP verso un collector; il backend è scelta di chi installa.
- Le metriche servono al monitoraggio di chi installa: la console e il piano di controllo
  non le leggono. Lo stato di salute dei provider in console si calcola dal ledger
  ([ADR-0028](adr/0028-salute-dei-provider-dal-ledger.md)).

### Dalla ricevuta alla traccia

Con [lgw-local](daily-use.md#osservabilità-locale), la pagina **Osservabilità**
legge le ricevute da `GET /usage/receipts`. Dallo schema degli eventi 0.1.6 il
campo facoltativo `attempts[].trace_id` contiene l'ID della traccia del
tentativo campionato, anche quando fallisce. Le sue 32 cifre esadecimali
identificano la traccia, distinta dallo span e dalla richiesta. Il campo
manca per i tentativi precedenti e senza esportazione. Il ledger conserva già
il JSON dei tentativi. I link puntano al solo Jaeger locale quando il piano
di controllo segnala `local_jaeger` e la console è aperta su loopback.

Per la prova isolata, esegui `deploy/local/test-otel.sh`. Con `--docker`
il test avvia il sidecar, Jaeger e il Collector in un progetto temporaneo,
simula systemd e verifica una richiesta rifiutata senza chiamare provider.

### Tracce nell'installazione

Con `lgw check` e `lgw install` l'opzione facoltativa
`--otel-traces-endpoint https://collector.example.org:4318/v1/traces` indica l'URL
completo per OTLP/HTTP protobuf. Il nodo e il plugin usano lo stesso percorso una sola
volta. Il primo riceve `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`, il secondo `collector_url`.
I servizi si chiamano `lgw-gateway` e `lgw-bifrost`. Le metriche restano spente.
La sola presenza di variabili OTEL nella shell di chi esegue `lgw` non abilita nulla.

Scegli un collector controllato dall'organizzazione. Il nome DNS deve risolversi
sull'host e nella rete Compose e il certificato deve essere attendibile in entrambe
le immagini. Il collector deve accettare direttamente POST su quel percorso, senza
redirect o token. Limita la ricezione alle reti autorizzate. Nessuna porta aggiunta
sull'host e nessun collector installato da `lgw`. Il controllo dell'URL è sintattico.
Un servizio pronto non prova la consegna degli span.

**Verifica in un ambiente temporaneo.** Usa provider finti e un ricevitore OTLP
in memoria. Invia richieste intere, in streaming e rifiutate, con marcatori distinti
nel prompt, nella risposta, nella chiave finta e nell'errore. Verifica nel ricevitore
il medesimo trace ID e lo span HTTP di Bifrost figlio del tentativo. Cerca i marcatori
anche negli eventi e nello stato degli span, oltre che nei log. Se ne trovi uno,
disattiva l'export e blocca l'adozione di quell'immagine. Non stampare i corpi.
Una richiesta di servizio senza contesto può produrre una traccia separata.

Il 28 dicembre 2026 la prova del solo sidecar con il binario dell'immagine fissata
v2.9.1, contesto W3C sintetico, provider locali e ricevitore HTTPS temporaneo ha dato
otto esportazioni con l'ID atteso per sei risposte riuscite sulle tre rotte della PR 186,
intere e in streaming, e due errori HTTP 400. Nessun marcatore nelle esportazioni.
La gestione anonima ha risposto 401 e `/api/logs` con autenticazione 404.
Per il cambio di destinazione vedi [aggiornamento](install/aggiornamento.md#tracce-opzionali).

### Metriche del nodo

Seguono la v0.1.0 di
[semantic-conventions-genai](https://github.com/open-telemetry/semantic-conventions-genai)
([ADR-0029](adr/0029-metriche-del-nodo-convenzioni-genai.md)). Si esportano solo con
`OTEL_EXPORTER_OTLP_ENDPOINT` o `OTEL_EXPORTER_OTLP_METRICS_ENDPOINT`, con temporalità
cumulativa, ogni `OTEL_METRIC_EXPORT_INTERVAL` millisecondi (60 secondi se non impostato).

Una osservazione per **tentativo** verso un provider: un fallback ne produce due, il primo
con `error.type`.

| Metrica | Tipo, unità | Quando |
| --- | --- | --- |
| `gen_ai.client.inference.duration` | istogramma, `s` | ogni tentativo di chat, fino alla risposta completa (per uno stream, all'ultimo evento) o all'errore |
| `gen_ai.client.inference.operation.input_tokens` | istogramma, `{token}` | ogni tentativo di chat: token di ingresso con la cache letta e scritta; `0` se il tentativo è fallito senza risposta |
| `gen_ai.client.inference.operation.output_tokens` | istogramma, `{token}` | come sopra, token di uscita |
| `gen_ai.client.inference.time_to_first_chunk` | istogramma, `s` | tentativi in streaming, al primo frammento con contenuto (testo, ragionamento o argomenti di uno strumento) |
| `gen_ai.client.embeddings.duration` | istogramma, `s` | ogni tentativo di embedding |
| `gen_ai.client.embeddings.operation.input_tokens` | istogramma, `{token}` | ogni tentativo di embedding; `0` se è fallito |

Attributi: `gen_ai.operation.name` (`chat` o `embeddings`), `gen_ai.provider.name`,
`gen_ai.request.model` (il modello del provider) ed `error.type` (la categoria canonica)
quando il tentativo fallisce o lo stream si interrompe con un errore; uno stream chiuso dal
client non ha `error.type`. Confini dei bucket: per le durate `0.01, 0.025, 0.05, 0.1,
0.25, 0.5, 1, 2.5, 5, 10, 30, 60` secondi, per i token le potenze di 4 da 1 a 67108864.

Metriche nostre:

| Metrica | Tipo, unità | Significato |
| --- | --- | --- |
| `lgw.requests` | contatore, `{request}` | una per richiesta di inferenza (non `count_tokens` né l'elenco dei modelli), anche quelle fermate prima del provider o rifiutate per chiave e corpo; attributi `lgw.dialect`, `lgw.outcome` (`success`, `error`, `client_aborted`), `error.type` ed `lgw.model` (`_OTHER` se la richiesta non ha risolto un modello logico) |
| `lgw.counter_store.admission.duration` | istogramma, `s` | solo sui nodi con lo store dei contatori: durata della chiamata allo store all'ammissione, per le chiavi con un limite di richieste o di richieste contemporanee ([ADR-0042](adr/0042-richieste-contate-nello-store-all-ammissione.md)); attributo `lgw.outcome`: `admitted`, `refused`, oppure `fallback` quando lo store non ha risposto in 100 ms e il nodo ha deciso con i propri conteggi. Confini dei bucket da 0,1 ms a 100 ms |
| `lgw.config.sync.age` | gauge, `s` | solo sui nodi collegati a un piano di controllo: secondi dall'ultimo contatto riuscito (snapshot applicato o invariato), ricordato su disco in `<copia>.contact` così un riavvio non lo azzera, altrimenti dall'ultima modifica della copia o dall'avvio; è lo stesso conteggio del limite `node_max_disconnected_seconds` ([ADR-0031](adr/0031-compatibilita-snapshot-ed-eta-massima.md)); un valore che cresce oltre qualche intervallo di polling segnala il piano di controllo irraggiungibile |

Nessuna metrica porta attributi di tenant: il dettaglio per organizzazione, progetto e
chiave sta nel ledger.

## Eventi di consumo

Emessi dal metering a fine chiamata come **CloudEvents** di tipo `lgw.usage.recorded`.
Schema: [spec/schemas/events/0.1/usage.schema.json](../spec/schemas/events/0.1/usage.schema.json),
con un esempio in [spec/fixtures/events/0.1/](../spec/fixtures/events/0.1/). Ogni evento porta
`dataschema` con la versione dello schema e `subject` uguale all'id della richiesta, lo
stesso dell'intestazione `x-gateway-request-id` e dell'attributo `lgw.request.id` delle tracce.

| Campo | Contenuto |
| --- | --- |
| Identità | id evento, id richiesta, timestamp |
| Tenant | organizzazione, progetto, chiave, utente se presente |
| Modello | modello logico, deployment, provider, dialetto (`embeddings` dalla 0.1.3) |
| Usage | token input, output, cache read, cache write, reasoning, unità non testuali |
| Costo | costo calcolato dal listino della versione di configurazione attiva |
| Esito | successo o categoria di errore, fallback eseguiti, traduzione (`translated`, dalla 0.1.2) |
| Ricevuta | dalla 0.1.4, fase 8.1: `local` in ogni tentativo, i vincoli della richiesta (`constraints`) e gli avvisi (`warnings`, con codice e campo) |
| Ricevuta firmata | dalla 0.1.7, fase 9.1: `signed_receipt`, il valore di `x-gateway-receipt-jws` così com'è uscito |
| Prova di capacità | dalla 0.1.5, fase 8.3: `capability_test`, con l'id della prova e il nome della prova, solo sulle richieste di una prova di capacità |
| Tempi | latenza al primo token, durata totale |

`translated: true` segna una risposta tradotta: Messages o Responses serviti da un
deployment che non parla il dialetto del client, la stessa condizione dell'header
`x-gateway-translated`. Il ledger la conta negli aggregati e i Consumi mostrano quante
richieste sono state tradotte. Un campo nuovo nello schema richiede di aggiornare il piano di
controllo prima dei nodi: il ledger rifiuta gli eventi con campi che non conosce.

I campi della 0.1.4 sono la [ricevuta](spec/inference-api.md#ricevuta) della richiesta nel
ledger: `local` di un tentativo segue la regola di `resource.local`
([ADR-0039](adr/0039-modelli-ospitati-in-casa.md)), e un tentativo fallito conta, perché
ha ricevuto il prompt. `constraints` c'è solo se il client ha mandato
`x-gateway-constraints`; `warnings` comprende anche gli avvisi nati sulla risposta, che in
streaming arrivano dopo gli header. Il nodo li scrive dalla 0.6.0.

`signed_receipt` (dalla 0.1.7, [ADR-0061](adr/0061-ricevute-firmate.md)) è la
[ricevuta firmata](spec/inference-api.md#ricevuta-firmata) che ha avuto il client. Il piano di
controllo la conserva com'è: non la controlla, non la corregge e non la rifà. Contiene
un'impronta del corpo della richiesta, ma non il sale: con il solo ledger non si può indovinare
un testo né riconoscere due richieste uguali. Il sale non va nemmeno nei log e nelle tracce. Ogni
riga del ledger cresce di circa 1 KB.

Una richiesta di una [prova di capacità](spec/capability-tests.md#eventi-di-consumo)
(dalla 0.1.5, [ADR-0056](adr/0056-prove-di-capacita.md)) manda un evento come le altre, ma
non ha una chiave né un modello logico: la chiave è `cpt_` seguito dalla parte dell'id della
prova dopo il prefisso, che non corrisponde a nessuna chiave, il progetto è quello
predefinito dell'organizzazione, l'utente è l'admin che ha lanciato la prova, il modello è
l'`upstream_model` del deployment e il dialetto è `chat_completions`. Entra nel ledger e nei
budget come le altre; il payload non si salva mai.

Un evento di embedding (dialetto `embeddings`, dalla 0.1.3) ha `stream` falso, nessun
motivo di arresto e solo token di ingresso: il costo usa il prezzo di ingresso del listino.

Il costo (`cost`, dalla 0.1.1) lo calcola il nodo con la voce di listino in vigore per il
deployment quando la richiesta è stata ammessa: token di input, letti e scritti in cache e di
output per i rispettivi prezzi al milione, più l'eventuale prezzo per richiesta. Senza prezzo
della cache vale quello dell'input; senza listino il campo manca e il ledger registra costo
zero nella valuta dell'organizzazione ([ADR-0023](adr/0023-costi-listini-e-valuta.md)).
Se il client chiude lo stream
prima della fine, l'evento si registra comunque con esito `client_aborted` e consumo stimato
(circa quattro caratteri per token, `source = estimated`).

Il metering mette gli eventi in una coda in memoria che non blocca mai la richiesta; un
compito in background li consegna agli `EventSink`. Con un piano di controllo configurato il
sink è il buffer su disco di [ADR-0013](adr/0013-eventi-senza-broker.md): ogni lotto diventa
un file in `GATEWAY_SPOOL_DIR` (scritto a parte e rinominato), e un altro compito invia i file
più vecchi a `POST /distribution/v1/events`, fino a 1000 eventi per chiamata, e li cancella
alla conferma. A piano di controllo spento i file aspettano su disco, fino a 1 GiB; oltre, i
nuovi eventi si scartano con un errore nei log. Un lotto rifiutato come non valido finisce in
`rejected/` invece di essere ritentato per sempre. Senza piano di controllo, in sviluppo, gli
eventi vanno come righe JSON su stdout.

### Chiamate MCP

Ogni chiamata a un server MCP registrato, anche rifiutata, produce un evento di tipo diverso,
`lgw.mcp.called`
([schema](../spec/schemas/events/0.1/mcp-call.schema.json),
[prosa](spec/mcp.md#che-cosa-resta-scritto)): server, elemento, esito, durata e dimensioni, mai
argomenti o risultati. Non ha token né costo. Passa dalla stessa coda, e una riga di log
`MCP call` riassume la chiamata. Se il client se ne va, l'esito è `client_aborted`.

## Usage ledger

Registro append-only alimentato dagli eventi, in PostgreSQL dietro un'interfaccia
([ADR-0012](adr/0012-ledger-consumi-postgresql.md)):

- `usage_events`, una riga per richiesta, partizionata per mese UTC; le partizioni si creano
  alla prima scrittura del mese e si eliminano intere passati i mesi di
  `ledger_retention_months`, un'impostazione dell'installazione (da 2 a 120, predefinita 13,
  oltre al mese in corso). Il controllo gira all'avvio e ogni ora. Un evento più vecchio
  della retention, per esempio da un nodo con l'orologio sbagliato, si registra all'ora in
  cui arriva.
- `usage_event_ids` scarta i doppioni della consegna almeno una volta (35 giorni).
- `usage_hourly` e `usage_daily`, aggregati aggiornati nella stessa transazione degli eventi:
  `GET /usage` e la pagina Consumi leggono solo questi. `GET /usage/receipts` (fase 8.1)
  legge invece `usage_events`, una ricevuta per richiesta, per chiave e finestra di tempo. Gli orari seguono la retention degli
  eventi, i giornalieri non scadono.
- L'ingestione aggiorna anche `last_used_at` delle chiavi.

Base per:

- Cruscotti della dashboard per organizzazione, progetto, chiave, modello.
- Chargeback ed esportazioni.
- Riconciliazione dei budget (i contatori in memoria sono la verità veloce, il ledger la
  verità contabile).

## Payload store

Separato dai metadati, cifrato per organizzazione, con retention propria. Scritto solo se
l'impostazione effettiva lo consente
([ADR-0005](adr/0005-logging-payload-configurabile.md)). Il nodo cattura il corpo della
richiesta e della risposta nel dialetto del client (al più 1 MiB per lato), lo redige se la
politica lo chiede e lo manda come CloudEvent `lgw.payload.captured` a
`POST /distribution/v1/payloads` da un buffer su disco separato; il piano di controllo lo
cifra con la chiave dati dell'organizzazione e lo cancella alla scadenza
([ADR-0025](adr/0025-cattura-e-archivio-dei-payload.md)). Di una risposta di embedding si
salvano solo quanti vettori e di quante dimensioni, mai i vettori (`omitted: ["vectors"]`,
schema 0.1.1 del payload; scelta di Michele del 2026-12-16). Allo stesso modo una risposta
di Chat Completions si salva senza `choices[].logprobs`, quelli dei
[campi inoltrati](spec/inference-api.md#campi-inoltrati) (`omitted: ["logprobs"]`, schema
0.1.3 del payload; scelta di Michele del 2026-12-25): la redazione lavora sul testo e non
copre i token spezzati e i loro `bytes`.

La risposta di uno stream si registra ricomposta (schema 0.1.2 del payload, fase 7.3): a
fine risposta il nodo rimette insieme dagli eventi catturati il corpo che il dialetto
darebbe senza stream, con il testo dei delta unito, lo redige come JSON valore per valore e
lo salva con `encoding: "json"` e `reassembled: true`. Così la redazione vale anche per un
dato spezzato fra più eventi. Se la redazione è attiva e lo stream non si può ricomporre, la
risposta non si salva: il testo SSE grezzo non si redige in modo affidabile. I payload dei
nodi precedenti restano testo SSE (`encoding: "text"`).

Gli eventi sono quelli arrivati al client, nostri o del provider in inoltro fedele, letti
secondo il vocabolario pubblico di ogni dialetto:
- Messages: `message_start`, i blocchi con i loro delta (testo, ragionamento, firma, input
  degli strumenti, citazioni), poi `message_delta` con il motivo di fine e i conteggi;
- Chat Completions: i delta di ogni scelta, chiamate agli strumenti comprese, e l'uso
  dell'ultimo chunk;
- Responses: la risposta che porta l'evento finale (`response.completed`, `.incomplete`,
  `.failed`); senza, la si ricostruisce da `response.created` e dagli elementi con i loro
  delta.

I tipi di evento sconosciuti si saltano. Uno stream tagliato si ricompone dagli eventi
arrivati interi: l'input di uno strumento rimasto a metà resta una stringa, che la
redazione legge intera. Uno stream che porta solo un errore si salva come il corpo d'errore
del dialetto. Senza redazione, uno stream che non si ricompone si salva come testo.

## Audit log

Descritto in [security.md](security.md#audit). Non passa dal buffer degli eventi: lo
scrive il piano di controllo in PostgreSQL, nella stessa transazione della modifica. Fa
eccezione il rifiuto di una policy sul nodo, `inference.denied` per i modelli e `mcp.denied` per
i server MCP, che il piano di controllo ricava dagli eventi quando arrivano. Non ha ancora una retention: le voci restano.
