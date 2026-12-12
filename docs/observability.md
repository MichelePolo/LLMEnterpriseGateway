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
- L'export è attivo solo se è impostata la variabile standard `OTEL_EXPORTER_OTLP_ENDPOINT`
  (OTLP su HTTP). In sviluppo il profilo `observability` del compose avvia Jaeger.
- Uno span per richiesta con figli per filtri, routing e chiamata al provider; la
  propagazione verso il sidecar Bifrost è da verificare.
- Metriche principali: richieste, errori per categoria, latenza al primo token, durata
  totale, token al secondo, fallback eseguiti, circuit breaker aperti, età dello snapshot.
- Export via OTLP verso un collector; il backend è scelta di chi installa.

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
| Modello | modello logico, deployment, provider |
| Usage | token input, output, cache read, cache write, reasoning, unità non testuali |
| Costo | costo calcolato dal listino della versione di configurazione attiva |
| Esito | successo o categoria di errore, fallback eseguiti |
| Tempi | latenza al primo token, durata totale |

Il costo non è ancora nello schema 0.1: arriva con i listini. Se il client chiude lo stream
prima della fine, l'evento si registra comunque con esito `client_aborted` e consumo stimato
(circa quattro caratteri per token, `source = estimated`).

Nel PoC il nodo scrive gli eventi come righe JSON su stdout (i log vanno su stderr), tramite
un `EventSink` alimentato da una coda in memoria che non blocca mai la richiesta. Il buffer
su disco e la consegna HTTP di [ADR-0013](adr/0013-eventi-senza-broker.md) arrivano dopo.

## Usage ledger

Registro append-only alimentato dagli eventi, su database colonnare. Base per:

- Cruscotti della dashboard per organizzazione, progetto, chiave, modello.
- Chargeback ed esportazioni.
- Riconciliazione dei budget (i contatori in memoria sono la verità veloce, il ledger la
  verità contabile).

## Payload store

Separato dai metadati, cifrato per organizzazione, con retention propria. Scritto solo se
l'impostazione effettiva lo consente
([ADR-0005](adr/0005-logging-payload-configurabile.md)).

## Audit log

Descritto in [security.md](security.md#audit). Viaggia sullo stesso bus degli eventi di
consumo ma su un tipo di evento distinto e con retention propria.
