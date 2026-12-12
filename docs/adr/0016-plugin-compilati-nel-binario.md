# ADR-0016: Plugin compilati nel binario nel primo rilascio

- **Stato:** Accettato
- **Data:** 2026-12-12
- **Decisori:** Michele Polo

## Contesto

Provider, filtri, strategie di routing e destinazioni di eventi si aggiungono implementando
le SPI `ProviderAdapter`, `Filter`, `RoutingStrategy`, `EventSink`, senza toccare il nucleo
(invariante 9, [spec/spi.md](../spec/spi.md)). Restava da decidere come il codice di un
plugin entra nel gateway. I filtri girano su ogni pezzo di ogni stream: il loro costo pesa
direttamente sulla latenza.

## Decisione

Nel primo rilascio i plugin sono **crate Rust compilati nel binario**.

- Ogni plugin implementa un trait SPI e si registra in un registro interno; le *feature* di
  Cargo decidono quali plugin entrano nella build.
- La configurazione (snapshot) decide quali plugin compilati sono attivi e con quali
  parametri: niente file da editare a mano.
- Ogni plugin passa la suite di conformità della sua SPI.
- Per i plugin di terze parti la strada dichiarata è **WebAssembly** (Component Model), a
  partire dai filtri, come fa Envoy. Si deciderà con un nuovo ADR quando ci sarà un caso
  reale.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| WebAssembly da subito | Interfacce di streaming da progettare e costo su ogni pezzo di risposta, senza un caso reale che lo richieda |
| Processi esterni via gRPC | Una chiamata di rete per filtro e per pezzo di stream è troppo lenta sul percorso caldo; adatto al massimo alle destinazioni di eventi |

## Conseguenze

- Massime prestazioni e test semplici: un plugin è codice Rust come il resto.
- Aggiungere un plugin richiede di ricompilare il gateway.
- I trait SPI vanno tenuti stabili e versionati fin da subito, per non chiudere la strada a
  WebAssembly.
