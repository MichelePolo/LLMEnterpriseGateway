# ADR-0014: Distribuzione degli snapshot in pull con attesa lunga

- **Stato:** Accettato
- **Data:** 2026-12-12
- **Decisori:** Michele Polo

## Contesto

Il Config Distributor compila lo stato desiderato in uno snapshot immutabile che ogni nodo
sostituisce in memoria in modo atomico ([spec/configuration.md](../spec/configuration.md#snapshot)).
Se il piano di controllo è giù, il nodo continua con l'ultimo snapshot (invariante 5).
Restava aperto se distribuirlo in push o in pull.

## Decisione

I nodi scaricano lo snapshot in **pull con attesa lunga** (long polling) su HTTP.

- Il nodo invia la versione che possiede (`If-None-Match` con l'`ETag` dello snapshot).
- Se c'è una versione più nuova la riceve subito; altrimenti la richiesta resta aperta fino a
  30 secondi e si chiude con `304` se non arriva nulla. Poi il nodo ripete.
- Lo snapshot è **firmato** dal piano di controllo; il nodo verifica la firma e l'hash prima
  di applicarlo e rifiuta snapshot più vecchi di quello in uso.
- Il nodo conserva su disco l'ultimo snapshot valido, così può ripartire anche con il piano
  di controllo giù.
- La versione applicata da ogni nodo alimenta `GET /organizations/{org}/config/propagation`.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Push in streaming (stile xDS di Envoy) | Il piano di controllo deve gestire connessioni aperte verso tutti i nodi; serve gRPC |
| Polling semplice ogni N secondi | Ritardo fino a N secondi su ogni modifica e molte richieste a vuoto |

## Conseguenze

- Propagazione attesa nell'ordine di un secondo, da misurare nel proof of concept.
- Passa da proxy e firewall come una normale chiamata HTTP.
- La chiave di firma degli snapshot entra nella gestione dei segreti del piano di controllo.
