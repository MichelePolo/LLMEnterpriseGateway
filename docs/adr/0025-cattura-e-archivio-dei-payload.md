# ADR-0025: Cattura dei payload sul nodo, redazione prima del disco, cifratura sul piano di controllo

- **Stato:** Accettato
- **Data:** 2026-12-13
- **Decisori:** Michele Polo (scelta 6A della fase 6.4; scelte 1A, 2A e 3A della 6.4c,
  confermate il 2026-12-13)

## Contesto

[ADR-0005](0005-logging-payload-configurabile.md) fissa la politica (modalità,
campionamento, retention, redazione, blocchi) e la sua ereditarietà a tetto, ma non dice
dove si cattura un payload, in che forma, come arriva al payload store e chi tiene le
chiavi. Il nodo non ha database (invariante 4); le rotte Messages e Responses inoltrano il
corpo del client senza passare dal modello canonico
([ADR-0008](0008-client-cli-coding-e-responses.md)); la scelta 6A della fase 6.4 vuole i payload in
PostgreSQL cifrati per organizzazione con redazione a espressioni regolari.

## Decisione

1. **Si registra quello che vede il client, nel suo dialetto.** Il nodo tiene il corpo
   della richiesta e quello che rimanda (uno stream SSE ricomposto come testo), fino a 1 MiB
   per lato, con la dimensione originale e un segno di taglio. Il payload porta il
   dialetto, il modello logico, l'esito e il tenant. Si cattura solo dopo l'ammissione
   (chiave, modello, limiti): le richieste rifiutate non riempiono l'archivio.
2. **Il nodo decide e redige.** La politica effettiva di ogni chiave è nello snapshot; il
   nodo estrae il campione e, se la redazione è attiva, sostituisce email, telefoni con
   prefisso internazionale, IBAN (con controllo del checksum), numeri di carta (con
   controllo di Luhn) e segreti in formati noti con `[REDACTED:<regola>]`, prima di
   scrivere su disco. In JSON si redigono solo i valori stringa.
3. **Un secondo buffer su disco e un endpoint a parte.** Il payload diventa un CloudEvent
   `lgw.payload.captured` (schema `spec/schemas/events/0.1/payload.schema.json`) e va nella
   cartella `payloads/` dentro `GATEWAY_SPOOL_DIR`, leggibile solo dall'utente del nodo, poi
   a lotti di al più 20 a `POST /distribution/v1/payloads`, con la stessa consegna «almeno
   una volta» degli eventi di consumo ([ADR-0013](0013-eventi-senza-broker.md)). Senza
   piano di controllo (sviluppo con snapshot da file) non c'è archivio e le catture si
   scartano.
4. **Il piano di controllo cifra.** Ogni organizzazione ha una chiave dati AES-256-GCM,
   creata al primo payload e conservata cifrata con la chiave master. Richiesta, risposta e
   conteggi della redazione sono cifrati con quella chiave, legati all'id della richiesta;
   i metadati restano in chiaro per elencare e far scadere. Cancellare la chiave dati rende
   illeggibile tutto (crypto-shredding). Le chiavi non lasciano mai il piano di controllo.
5. **Scadenza e lettura.** Ogni payload scade dopo i giorni della politica in vigore alla
   cattura; un compito del piano di controllo cancella gli scaduti ogni 10 minuti. Si
   leggono con `GET /organizations/{org}/payloads` (solo metadati) e
   `GET /payloads/{request_id}` (contenuto), con il permesso di lettore di payload; ogni
   lettura di un contenuto, riuscita o rifiutata, va nell'audit come `payload.read`.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Registrare la forma canonica | Messages e Responses non la producono: resterebbero fuori proprio Claude Code e Codex |
| Il nodo cifra con la chiave dell'organizzazione | Le chiavi dati dovrebbero viaggiare nello snapshot e stare su ogni nodo |
| Redazione sul piano di controllo | Il testo in chiaro starebbe su disco nel buffer del nodo e passerebbe in rete |
| Payload nello stesso buffer degli eventi di consumo | Corpi grandi rallenterebbero il ledger; lotti e limiti diversi |

## Conseguenze

- La politica di una chiave cambia in pochi secondi su tutti i nodi, come il resto dello
  snapshot; una richiesta già ammessa segue la politica con cui è entrata.
- Una risposta in streaming si redige evento per evento: un dato spezzato fra due eventi
  SSE può sfuggire (in [open-questions.md](../open-questions.md)).
- Il buffer dei payload ha lo stesso tetto di 1 GiB di quello dei consumi; oltre, i
  payload nuovi si perdono e il nodo lo scrive nei log.
