# ADR-0029: Metriche del nodo con le convenzioni GenAI correnti

- **Stato:** Accettato
- **Data:** 2026-12-16
- **Decisori:** Michele Polo (scelta del 2026-12-16, all'inizio del passo 3 della fase 6.6)

Supera il solo punto 7 di [ADR-0028](0028-salute-dei-provider-dal-ledger.md); il resto
di quell'ADR resta valido.

## Contesto

[ADR-0028](0028-salute-dei-provider-dal-ledger.md) ha deciso che lo stato dei provider in
console si calcola dal ledger, e che il nodo esporta in parallelo metriche OpenTelemetry
per il monitoraggio di chi installa. Il punto 7 le nominava: `gen_ai.client.operation.duration`
e `gen_ai.client.token.usage`, con l'attributo `gen_ai.token.type`.

Quando si è passati al codice, le convenzioni GenAI non erano più dove l'ADR le aveva
lette. Sono uscite dal repository generale di OpenTelemetry e vivono in
[semantic-conventions-genai](https://github.com/open-telemetry/semantic-conventions-genai).
La prima release separata, la v0.1.0 (stato *Development*, basata su semantic-conventions
1.45.0), le ha sostituite:

- metriche distinte per inferenza (`gen_ai.client.inference.*`) ed embedding
  (`gen_ai.client.embeddings.*`);
- i token in due istogrammi separati, senza `gen_ai.token.type`;
- tolta, per GenAI, la guida di transizione `OTEL_SEMCONV_STABILITY_OPT_IN`.

Nessuno legge ancora le metriche del nodo: è il momento meno costoso per allinearsi.

## Decisione

**Il nodo segue la v0.1.0 di semantic-conventions-genai e aggiunge due metriche
nostre.** Scelte di Michele del 2026-12-16.

1. **Metriche GenAI, una osservazione per tentativo verso un provider.**

   | Metrica | Tipo | Unità | Quando |
   | --- | --- | --- | --- |
   | `gen_ai.client.inference.duration` | istogramma | `s` | ogni tentativo di chat (Chat Completions, Messages, Responses): dall'invio alla risposta completa o all'errore; per uno stream, fino all'ultimo evento |
   | `gen_ai.client.inference.operation.input_tokens` | istogramma | `{token}` | ogni tentativo di chat; `0` se è fallito senza risposta; comprende la cache letta e scritta, come negli span |
   | `gen_ai.client.inference.operation.output_tokens` | istogramma | `{token}` | come sopra |
   | `gen_ai.client.inference.time_to_first_chunk` | istogramma | `s` | solo tentativi in streaming che hanno ricevuto un frammento con contenuto |
   | `gen_ai.client.embeddings.duration` | istogramma | `s` | ogni tentativo di embedding |
   | `gen_ai.client.embeddings.operation.input_tokens` | istogramma | `{token}` | ogni tentativo di embedding; `0` se è fallito |

   Attributi: `gen_ai.operation.name` (`chat` o `embeddings`), `gen_ai.provider.name`,
   `gen_ai.request.model` (il modello del provider), `error.type` (la categoria canonica)
   sui tentativi falliti e sugli stream interrotti da un errore. I confini dei bucket sono
   quelli della specifica.

   `gen_ai.provider.name` usa i valori noti della specifica: `anthropic`, `openai`,
   `x_ai`, `gcp.gemini`, `ollama`. Le altre famiglie usano il proprio nome (`vllm`,
   `lmstudio`, `openai_compatible`). Gli span seguono la stessa corrispondenza.

2. **Metriche nostre.**
   - `lgw.requests`, contatore (`{request}`), una per richiesta, comprese quelle fermate
     prima del provider (chiave, limiti, policy). Attributi: `lgw.dialect`, `lgw.outcome`
     (`success`, `error`, `client_aborted`), `error.type`, `lgw.model` (il modello
     logico; `_OTHER` se la richiesta non ne ha risolto uno, perché il nome arriva dal
     client e non deve far crescere le serie).
   - `lgw.config.sync.age`, gauge (`s`): i secondi dall'ultimo contatto riuscito con il
     piano di controllo (snapshot applicato o invariato), o dall'avvio del nodo se non
     c'è ancora stato. Serve all'allarme «piano di controllo irraggiungibile»: per
     l'invariante 5 il traffico continua, ma chi installa deve saperlo.

3. **Nessun attributo di tenant.** Il numero di serie resta legato alla configurazione,
   non al traffico. I consumi per organizzazione, progetto e chiave stanno nel ledger.

4. **Export.** OTLP su HTTP, solo se è impostata `OTEL_EXPORTER_OTLP_ENDPOINT` o
   `OTEL_EXPORTER_OTLP_METRICS_ENDPOINT`, con temporalità cumulativa e l'intervallo
   standard `OTEL_METRIC_EXPORT_INTERVAL` (60 secondi se non impostato). Senza
   variabile il meter è vuoto e registrare non costa nulla.

5. **Convenzioni in sviluppo.** Quando la specifica cambierà i nomi, il nodo si adegua
   con una nota nella documentazione. Non emette mai i nomi vecchi e quelli nuovi insieme.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| I nomi del punto 7 di ADR-0028 | Già sostituiti dallo standard prima del primo rilascio; l'invariante 8 chiede le convenzioni GenAI, non una loro versione passata |
| Emettere i nomi vecchi e quelli nuovi | Raddoppia le serie e il codice; la specifica ha tolto la guida di transizione per GenAI |
| I contatori `gen_ai.client.inference.usage.*` | Totali e costi hanno già una fonte di verità, il ledger; si aggiungono se chi installa li chiede |
| `time_per_output_chunk` | Una misura per ogni frammento costa più del valore che dà oggi; si aggiunge se serve |
| Attributi di tenant sulle metriche | Le serie crescerebbero con chiavi e progetti; per quel dettaglio c'è il ledger |

## Conseguenze

- Chi ha dashboard costruite sui nomi vecchi le deve rifare. Oggi nessuno le ha.
- Un collector OpenTelemetry nel compose di sviluppo riceve metriche e tracce: le tracce
  vanno a Jaeger, le metriche si leggono in formato Prometheus.
- Documenti aggiornati: [observability.md](../observability.md),
  [development.md](../development.md), [roadmap](../roadmap.md), ADR-0028 (stato).
