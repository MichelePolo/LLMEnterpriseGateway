# Osservabilità

Ogni richiesta produce tracce, metriche ed eventi di consumo in formati standard, inviabili
a qualunque backend. Niente di tutto questo sta nel percorso sincrono della richiesta.

## Tracce e metriche

- **OpenTelemetry** con le convenzioni semantiche GenAI (attributi `gen_ai.*`: sistema,
  modello richiesto e di risposta, token di input e output, motivo di arresto).
- Uno span per richiesta con figli per filtri, routing e chiamata al provider; la
  propagazione verso il sidecar Bifrost è da verificare.
- Metriche principali: richieste, errori per categoria, latenza al primo token, durata
  totale, token al secondo, fallback eseguiti, circuit breaker aperti, età dello snapshot.
- Export via OTLP verso un collector; il backend è scelta di chi installa.

## Eventi di consumo

Emessi dal metering a fine chiamata come **CloudEvents** sul bus.

| Campo | Contenuto |
| --- | --- |
| Identità | id evento, id richiesta, timestamp |
| Tenant | organizzazione, progetto, chiave, utente se presente |
| Modello | modello logico, deployment, provider |
| Usage | token input, output, cache read, cache write, reasoning, unità non testuali |
| Costo | costo calcolato dal listino della versione di configurazione attiva |
| Esito | successo o categoria di errore, fallback eseguiti |
| Tempi | latenza al primo token, durata totale |

Lo schema esatto va definito insieme al [modello canonico](spec/canonical-model.md).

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
