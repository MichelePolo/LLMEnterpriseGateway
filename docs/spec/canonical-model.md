# Specifica: modello canonico

**Stato: da specificare (priorità 1).** Questo documento fissa requisiti, entità e
domande aperte. La specifica completa (JSON Schema e tipi Rust) è il primo deliverable
della [roadmap](../roadmap.md): tutto il resto ne dipende, ed è il contratto che rende
Bifrost sostituibile ([ADR-0001](../adr/0001-piano-dati-ibrido-bifrost.md)).

Analogia: è il formato interno dei blocchi Oracle. I client parlano SQL*Net o JDBC, i
datafile stanno su ASM o filesystem, ma dentro il motore esiste un solo formato di riga.

## Requisiti

1. **Nostro e versionato.** Versione semantica dello schema; ogni messaggio dichiara la
   versione. Nessun tipo di Bifrost, OpenAI o Anthropic compare nel modello.
2. **Superset senza perdite** delle funzioni di Chat Completions, Anthropic Messages e
   Responses ([ADR-0003](../adr/0003-api-esterne-chat-e-messages.md),
   [ADR-0008](../adr/0008-client-cli-coding-e-responses.md)): una richiesta tradotta in
   canonico e ritradotta nello stesso dialetto deve essere equivalente (round-trip).
3. **Streaming di prima classe.** Gli eventi di stream sono parte del modello, non una
   variante della risposta.
4. **Estendibile senza rotture.** Campi sconosciuti specifici di un provider viaggiano in
   un'area di estensione con namespace, senza rompere i consumatori.
5. **Usage dettagliato.** Token di input, output, cache in lettura e scrittura, ragionamento,
   e unità diverse dai token (immagini, secondi audio) per il calcolo del costo.
6. **Neutrale rispetto al trasporto.** Lo stesso modello serve HTTP, test di conformità e
   replay da log.
7. **Contenuti opachi.** Blocchi di ragionamento cifrati o oscurati e firme del provider
   viaggiano intatti e tornano al provider d'origine al turno successivo.
8. **Inoltro fedele.** Quando dialetto di ingresso e provider coincidono (Claude Code verso
   Claude), il canonico serve a policy e metering ma non sostituisce il corpo originale, che
   resta disponibile per l'inoltro ([clients.md](../clients.md#claude-code)).

## Entità da definire

| Entità | Contenuto minimo | Note |
| --- | --- | --- |
| `Request` | modello logico, messaggi, istruzioni di sistema, strumenti, scelta dello strumento, parametri di generazione, formato di output, metadati del chiamante, estensioni | Il sistema è separato dai messaggi (stile Anthropic) |
| `Message` | ruolo, lista di blocchi di contenuto | Ruoli: `user`, `assistant`, `tool` (da confermare) |
| `ContentBlock` | variante tipizzata: testo, immagine, documento, uso di strumento, risultato di strumento, thinking, thinking oscurato | Marcatori di cache applicabili per blocco |
| `ToolDefinition` | nome, descrizione, schema JSON dei parametri, oppure strumento a testo libero con grammatica o formato | Gli strumenti a testo libero servono a Codex |
| `GenerationParams` | max token, temperatura, top-p, stop, seed, budget di ragionamento | Parametri non supportati da un provider: errore o ignorati? (domanda aperta) |
| `Response` | id, deployment effettivo, blocchi di contenuto, motivo di arresto, usage | |
| `StreamEvent` | inizio messaggio, inizio blocco, delta (testo, JSON parziale degli argomenti, testo libero di uno strumento, thinking), fine blocco, delta di usage, fine messaggio, keep-alive, errore | Modellato sulla granularità di Anthropic e degli eventi Responses |
| `StopReason` | fine naturale, limite token, sequenza di stop, uso di strumento, rifiuto, filtro di contenuto | Mappatura verso i valori di entrambi i dialetti |
| `Usage` | token input, output, cache read, cache write, reasoning; unità non testuali | Calcolato dal nostro metering |
| `EmbeddingRequest` / `EmbeddingResponse` | input, dimensioni, formato; vettori e usage | |
| `CanonicalError` | categoria (autenticazione, quota, validazione, provider, timeout...), ritentabile sì/no, messaggio, dettaglio del provider | Base per fallback e codici HTTP |

## Mappature da produrre

Per ogni entità, una tabella campo per campo verso:

- OpenAI Chat Completions (richiesta, risposta, chunk di stream)
- Anthropic Messages (richiesta, risposta, eventi SSE)
- OpenAI Responses senza stato (elementi di input e output, eventi di stream)
- Formato atteso da Bifrost

Ogni campo senza corrispondente indica il comportamento: tradotto per approssimazione,
ignorato con avviso, oppure errore `unsupported_feature`.

## Deliverable

1. JSON Schema del modello in `spec/schemas/canonical/` (cartella da creare).
2. Tipi Rust nel crate `canonical` (con lo scheletro del repository).
3. Tabelle di mappatura per i due dialetti di ingresso e per Bifrost.
4. Casi di test di round-trip, inclusi stream con tool call e thinking.

## Domande aperte

Tracciate in [open-questions.md](../open-questions.md), sezione "Modello canonico".
