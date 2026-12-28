# ADR-0059: Tracce del nodo e di Bifrost verso lo stesso collector

- **Stato:** Accettato
- **Data:** 2026-12-28 (accettato lo stesso giorno)
- **Decisori:** Michele Polo (scelta del 2026-12-28: un solo endpoint HTTPS con nome DNS,
  scelto esplicitamente da chi installa, per le tracce del nodo e di Bifrost)

## Contesto

La [PR 186](https://github.com/MichelePolo/LLMEnterpriseGateway/pull/186) ha verificato
il 26 dicembre la parentela fra gli span di dieci richieste. Il nodo manda il contesto
W3C a Bifrost quando esporta le tracce. Per vedere gli span del sidecar serve anche il
plugin `otel`. Il gateway usa la rete dell'host, Bifrost quella di Compose. Il loopback
di uno non raggiunge l'altro.

L'[ADR-0034](0034-bifrost-configurato-da-file-senza-chiavi-e-senza-registro.md)
prescrive un solo file, nessuna chiave memorizzata e nessun registro delle richieste.
Il [plugin della versione fissata](https://github.com/maximhq/bifrost/blob/transports/v2.9.1/plugins/otel/main.go)
ha un proprio controllo dei contenuti. La sola impostazione del client non basta.

## Decisione

Chi installa sceglie esplicitamente un endpoint OTLP/HTTP per le tracce di entrambi i
servizi. Senza questa scelta nessuno dei due esporta tracce. La scelta
vale per l'installazione, senza modifiche al piano di controllo o allo SPI.

- `lgw` accetta un URL HTTPS con nome DNS, porta facoltativa e percorso `/v1/traces`.
  Il collector deve essere fidato, raggiungibile da entrambe le reti, con certificato
  valido per entrambe le immagini. Nessuna credenziale nell'URL o negli header.
- `state.json` conserva la destinazione in `options.otel_traces_endpoint`. Il nodo di
  ogni slot riceve solo la variabile specifica delle tracce. Il file di Bifrost deriva
  dalla base inclusa in `lgw` con il solo plugin aggiunto. Senza endpoint si scrivono
  i byte della base. Sviluppo e ambiente quotidiano mantengono lo stesso file.
- Il profilo esclude contenuti, carichi grezzi, intestazioni e metriche. Restano
  l'autenticazione amministrativa, le chiavi dirette, il montaggio in sola lettura
  e SQLite su tmpfs. Trattare gli identificativi e i metadati come informazioni interne.
- `upgrade` mantiene l'opzione salvo richiesta esplicita. Per cambiarla anche alla
  stessa versione ricrea la coppia nello slot libero e attende che sia pronta.
  Il piano di `rollback` mostra l'eventuale ritorno al collector precedente.
  Uno stato precedente senza campo equivale all'esportazione spenta.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Ereditare le variabili OTEL della shell | Un agente o la CI potrebbe inviare dati a una destinazione implicita o attivare anche le metriche. |
| Accendere il plugin nel JSON condiviso | Cambierebbe anche gli ambienti locali e il comportamento delle installazioni esistenti. |
| Due indirizzi indipendenti o un collector incluso | Si potrebbero separare gli span. Un servizio aggiuntivo richiederebbe gestione delle versioni, delle porte e della fiducia. |
| Riscrivere il solo JSON a caldo | Il bind mount può continuare a vedere il vecchio inode e il nodo conserva il suo ambiente fino alla ricreazione. |

## Conseguenze

Il passaggio di slot riusa l'[ADR-0043](0043-installazione-di-produzione-con-caddy-e-slot.md).
Durante il passaggio le richieste già avviate possono ancora produrre span verso la
destinazione di prima. Senza Valkey i limiti sono per nodo finché convivono i due slot.
La disponibilità del collector non condiziona la readiness. Un guasto può perdere span.

Ogni aggiornamento di Bifrost richiede la [prova dei contenuti](../observability.md#tracce-nellinstallazione)
oltre alla prova delle chiavi dirette. Rivedere la propagazione verso i provider prima
di accettare un contesto del client. Vedi [sicurezza](../security.md#payload-e-dati-personali)
e [contratto del comando](../spec/lgw.md).
