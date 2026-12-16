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
- Con la 6.5e gli embedding hanno lo span `embeddings {modello del provider}`, con
  `gen_ai.operation.name = embeddings` e i soli token di ingresso.
- L'export è attivo solo se è impostata la variabile standard `OTEL_EXPORTER_OTLP_ENDPOINT`
  (OTLP su HTTP). In sviluppo il profilo `observability` del compose avvia Jaeger.
- Uno span per richiesta con figli per filtri, routing e chiamata al provider; la
  propagazione verso il sidecar Bifrost è da verificare.
- Metriche principali: richieste, errori per categoria, latenza al primo token, durata
  totale, token al secondo, fallback eseguiti, circuit breaker aperti, età dello snapshot.
- Export via OTLP verso un collector; il backend è scelta di chi installa.
- Le metriche servono al monitoraggio di chi installa: la console e il piano di controllo
  non le leggono. Lo stato di salute dei provider in console si calcola dal ledger
  ([ADR-0028](adr/0028-salute-dei-provider-dal-ledger.md)); con la fase 6.6 il nodo esporta
  `gen_ai.client.operation.duration` e `gen_ai.client.token.usage`, con `error.type` sui
  tentativi falliti.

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
| Tempi | latenza al primo token, durata totale |

`translated: true` segna una risposta tradotta: Messages o Responses serviti da un
deployment che non parla il dialetto del client, la stessa condizione dell'header
`x-gateway-translated`. Il ledger la conta negli aggregati e i Consumi mostrano quante
richieste sono state tradotte. Un campo nuovo nello schema richiede di aggiornare il piano di
controllo prima dei nodi: il ledger rifiuta gli eventi con campi che non conosce.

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

## Usage ledger

Registro append-only alimentato dagli eventi, in PostgreSQL dietro un'interfaccia
([ADR-0012](adr/0012-ledger-consumi-postgresql.md)):

- `usage_events`, una riga per richiesta, partizionata per mese UTC; le partizioni si creano
  alla prima scrittura del mese e si eliminano dopo 13 mesi.
- `usage_event_ids` scarta i doppioni della consegna almeno una volta (35 giorni).
- `usage_hourly` e `usage_daily`, aggregati aggiornati nella stessa transazione degli eventi:
  `GET /usage` e la pagina Consumi leggono solo questi. Gli orari si tengono 13 mesi, i
  giornalieri senza scadenza.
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
schema 0.1.1 del payload; scelta di Michele del 2026-12-16).

## Audit log

Descritto in [security.md](security.md#audit). Viaggia sullo stesso bus degli eventi di
consumo ma su un tipo di evento distinto e con retention propria.
