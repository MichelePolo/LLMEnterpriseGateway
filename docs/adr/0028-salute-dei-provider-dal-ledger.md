# ADR-0028: Stato di salute dei provider calcolato dal ledger

- **Stato:** Accettato; punto 7 superato da [ADR-0029](0029-metriche-del-nodo-convenzioni-genai.md)
  (i nomi delle metriche seguono le convenzioni GenAI correnti)
- **Data:** 2026-12-16
- **Decisori:** Michele Polo

## Contesto

Il contratto dell'Admin API ha già lo stato di salute di un provider (`Provider.health`:
`healthy`, `degraded`, `down`, `unknown`), e la console lo mostra nell'elenco dei provider,
nella loro pagina e nella panoramica. Oggi il piano di controllo risponde sempre `unknown`:
non ha da dove ricavarlo, e in console ogni provider resta «Sconosciuto» anche con il
traffico ([domanda aperta](../open-questions.md#dashboard)).

I vincoli sono quelli delle invarianti: l'Admin API è l'unica fonte di quello che la
console mostra (invariante 3), il piano dati non interroga database (4) e il piano di
controllo resta fuori dal percorso critico (5). In più una scelta di Michele del
2026-12-16: lo stato in console si ricava da dati di cui il gateway è responsabile, e
OpenTelemetry serve solo a esportare tracce e metriche verso il monitoraggio di chi
installa, che il piano di controllo non interroga.

I dati ci sono già. Ogni evento di consumo porta l'elenco dei tentativi, uno per deployment
provato, con esito e categoria d'errore canonica
([schema](../../spec/schemas/events/0.1/usage.schema.json)). Un provider che non risponde
lascia quindi la sua traccia in ogni richiesta che lo prova, anche quando il fallback la
salva. Il ledger però oggi conserva solo il numero dei tentativi (`usage_events.attempts`),
non il loro esito.

## Decisione

Il piano di controllo calcola lo stato di salute di un provider dagli esiti dei tentativi
registrati nel ledger negli ultimi 15 minuti, quando il provider viene letto. Nessun
controllo attivo, nessun nuovo protocollo con i nodi, nessuna lettura di OpenTelemetry.

È il traffico vero a misurare il provider, come la vista di Enterprise Manager che giudica
un listener dalle connessioni riuscite e fallite invece che da un `tnsping`.

1. **Dati.** Il ledger conserva l'elenco dei tentativi di ogni evento, così come arriva
   (`deployment_id`, `status`, `error_category`), accanto al conteggio che c'è già. Gli
   eventi registrati prima non hanno l'elenco e non contano.
2. **Calcolo alla lettura.** `GET /providers` e `GET /providers/{id}` aggregano i
   tentativi dell'organizzazione degli ultimi 15 minuti, per provider, attraverso il
   deployment. Nessuna tabella di stato e nessun processo in background: con i volumi del
   primo rilascio l'indice per organizzazione e tempo del ledger basta. Se diventasse
   lento si aggiunge un riepilogo per minuto, senza cambiare il contratto.
3. **Che cosa conta.** Ogni tentativo ricade in una classe secondo la categoria canonica:

   | Classe | Categorie | Perché |
   | --- | --- | --- |
   | Riuscito | nessun errore | Il provider ha risposto |
   | Guasto | `provider_error`, `provider_overloaded`, `timeout` | Il provider non risponde o risponde male; comprende l'errore di connessione |
   | Configurazione | `authentication`, `permission`, `not_found` | Il provider risponde ma non ci serve: chiave revocata, modello sparito |
   | Limitato | `rate_limited`, `quota_exceeded` | Il provider funziona ma ci frena |
   | Neutro | `invalid_request`, `unsupported_feature`, `context_exceeded`, `content_filter`, `internal` | Dipende dalla richiesta o dal gateway, non dal provider |

   Guasti e configurazione sono i fallimenti. I tentativi neutri non contano. Le richieste
   fermate prima del provider (chiave, limiti, policy) non hanno tentativi.
4. **Stati.** Sui tentativi che contano nella finestra:
   - `unknown`: nessuno;
   - `down`: gli ultimi tre sono fallimenti, oppure nessun successo e almeno tre
     fallimenti;
   - `degraded`: almeno un fallimento ogni dieci tentativi, oppure almeno un tentativo
     limitato;
   - `healthy`: altrimenti.

   Finestra e soglie sono costanti del piano di controllo, in una sola funzione: si
   tarano senza toccare il contratto. Diventeranno impostazioni solo se servirà.
5. **Esposizione.** `ProviderHealth` aggiunge i numeri da cui lo stato deriva:
   finestra, tentativi contati, fallimenti, tentativi limitati, ultima categoria di
   fallimento e momento dell'ultimo successo. La console compone la frase nella lingua
   dell'utente da questi campi; `detail` resta un riassunto in inglese per i client
   dell'API. `checked_at` è il momento dell'ultimo tentativo contato.
6. **Non va ai nodi.** Lo stato serve a chi guarda la console. Il routing dei nodi non lo
   usa: lo snapshot è configurazione, e cambierebbe a ogni oscillazione. Un controllo
   passivo locale al nodo (circuit breaker sui tentativi recenti), che la SPI prevede già
   con `Candidate.health`, sarà un'altra decisione.
7. **Metriche in parallelo.** Il nodo esporta via OTLP, solo se
   `OTEL_EXPORTER_OTLP_ENDPOINT` è impostata, le metriche delle convenzioni GenAI
   (`gen_ai.client.operation.duration` e `gen_ai.client.token.usage`, con `error.type`
   sui tentativi falliti) e le nostre (`lgw.*`): servono ad allarmi e grafici esterni. La
   console e il piano di controllo non le leggono.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Controlli attivi dal piano di controllo (per esempio `GET /v1/models` ogni minuto) | Il piano di controllo non vede i provider come li vedono i nodi: Bifrost è sul nodo, le regole di uscita e la rete possono essere diverse. Misura la raggiungibilità, non il percorso dell'inferenza. La prova manuale dalla console resta per il caso in cui non c'è traffico |
| Rapporti di salute dei nodi con un nuovo endpoint di distribuzione | Un protocollo e uno stato in più per un dato che gli eventi di consumo portano già |
| Leggere le metriche OpenTelemetry (Prometheus o un ricevitore OTLP nel piano di controllo) | Contro la scelta di lasciare il monitoraggio a chi installa; richiede un backend che l'installazione può non avere |
| Tabella di stato aggiornata all'arrivo degli eventi | Più scritture e uno stato da tenere coerente con il ledger. Leggere 15 minuti di eventi costa poco ai volumi del primo rilascio; si rivede con un riepilogo se serve |
| Stato per deployment invece che per provider | Più preciso (un modello sparito non ferma gli altri), ma il contratto e la console oggi lo hanno sul provider. Il dettaglio per deployment si aggiunge dopo, con gli stessi dati |

## Conseguenze

- La console mostra uno stato vero senza nuovi componenti né protocolli, e lo stesso dato
  vale per tutti i nodi dell'installazione.
- Lo stato è passivo: un provider senza traffico negli ultimi 15 minuti è `unknown`, anche
  se funziona. La console lo dice («nessun tentativo negli ultimi 15 minuti») e offre la
  prova di connessione.
- Lo stato arriva con il ritardo degli eventi di consumo: i nodi li inviano in lotti,
  quindi pochi secondi, di più se il piano di controllo è stato irraggiungibile.
- Il ledger cresce di una colonna con l'elenco dei tentativi. La conservazione resta
  quella delle partizioni mensili.
- Documenti da aggiornare: `spec/openapi/admin.yaml` (`ProviderHealth`, in questo stesso
  cambiamento), [open-questions.md](../open-questions.md), [dashboard.md](../dashboard.md),
  [observability.md](../observability.md), [roadmap.md](../roadmap.md) (fase 6.6).
