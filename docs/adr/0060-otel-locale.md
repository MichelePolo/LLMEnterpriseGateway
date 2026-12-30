# ADR-0060: Tracce per tentativo sul PC dello sviluppatore

- **Stato:** Proposto
- **Data:** 2026-12-30
- **Decisori:** manutentore del progetto, in attesa di revisione

## Contesto

Nell'ambiente quotidiano il nodo gira su systemd e Bifrost nella rete Compose.
Ogni tentativo ha una propria traccia. Una ricerca per ID richiesta può quindi
restituire più risultati, oppure nessuno dopo il riavvio di Jaeger.

## Decisione

Solo su richiesta, `lgw-local` aggiunge Collector e Jaeger al progetto del PC. Il
nodo esporta su loopback, il plugin del sidecar verso il medesimo Collector su
rete Docker. L'HTTP locale è riservato a questo ambiente personale con un solo
utente fidato. Resta in vigore il vincolo HTTPS dell'[ADR-0059](0059-tracce-del-nodo-e-di-bifrost.md)
per `lgw install` e `lgw upgrade`. Il profilo di esclusione dei contenuti è comune.

Conserviamo l'ID W3C di ogni tentativo campionato nel JSON degli eventi di
consumo. Lo restituiamo attraverso le ricevute, nello stesso perimetro di lettura.
La console apre solo su richiesta un link locale costruito da un ID valido,
quando il piano di controllo segnala Jaeger locale. Il segnale è la variabile
d'ambiente `LGW_LOCAL_JAEGER=1`, scritta da `lgw-local` in `~/.config/lgw/otel.env`
e mai da `lgw install`: descrive l'ambiente del PC come l'endpoint OTLP, non è uno
stato dell'Admin API. Nessuna chiamata a Jaeger sul percorso di inferenza. Nessuna modifica alle intestazioni per i client.

## Alternative considerate

| Alternativa | Motivo della scelta |
| --- | --- |
| Riutilizzare lo stack di sviluppo | Un arresto in sviluppo interromperebbe l'osservazione del lavoro quotidiano |
| ID di traccia unico per richiesta | Correlerebbe presso i provider anche tentativi che oggi sono indipendenti |
| URL arbitrario per evento | Consentirebbe a un nodo di scegliere il sito aperto dalla console |

## Conseguenze

Il ledger può sopravvivere alle tracce. Un ID indica il campionamento, senza
garantire la consegna. Jaeger in memoria è accessibile agli utenti del PC e
non applica i ruoli della console. Escludiamo host condivisi e accesso remoto.
