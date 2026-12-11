# ADR-0002: Rust per il nostro codice, React per la console

- **Stato:** Accettato
- **Data:** 2026-12-11
- **Decisori:** Michele Polo

## Contesto

Il piano dati è infrastruttura: latenza aggiunta e uso di memoria contano, e un gateway
gestisce migliaia di stream concorrenti. Il piano di controllo è meno critico ma
condivide il modello di dominio con il piano dati.

## Decisione

Tutto il nostro codice, **piano dati e piano di controllo**, è in **Rust**. La
**Management Console** è in **React con TypeScript**. Bifrost, scritto in Go, gira come
**processo sidecar** accanto a ogni nodo del piano dati, raggiunto via HTTP locale o
socket Unix.

Stack indicativo: Tokio, Axum/Hyper, Reqwest, SQLx, OpenTelemetry per Rust; il client
della console è generato dalla specifica OpenAPI dell'Admin API.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Go per tutto | Allineato a Bifrost, ma meno garanzie a compile time sul modello canonico; preferenza del team per Rust |
| Control plane in un linguaggio diverso (Java, TypeScript) | Due linguaggi per lo stesso dominio, tipi del modello duplicati |
| Bifrost come libreria linkata | Non possibile tra Go e Rust senza FFI fragile; il confine di processo è anche un pregio |

## Conseguenze

- Il confine di processo rende fisico il contratto con il proxy: sostituirlo con un
  adattatore Rust nativo significa cambiare un indirizzo, non il codice.
- Costo accettato: un salto di rete locale (sotto il millisecondo) e un processo in più da
  monitorare per nodo.
- Tipi del dominio condivisi tra piano dati e piano di controllo in crate comuni.
