# ADR-0008: CLI di coding come client di prima classe, Responses nel primo rilascio

- **Stato:** Accettato
- **Data:** 2026-12-11
- **Decisori:** Michele Polo
- **Modifica:** [ADR-0003](0003-api-esterne-chat-e-messages.md) (anticipa OpenAI Responses)

## Contesto

Tra i casi d'uso principali c'è collegare al gateway le CLI e gli harness di coding
usati dal team: Claude Code, OpenAI Codex CLI e le CLI OpenAI-compatibili (Aider,
OpenCode, Continue e simili). Ognuna parla un dialetto preciso e ha requisiti stretti su
streaming, header e strumenti.

Stato verificato a dicembre 2026:

- **Codex CLI** configura i provider personalizzati con `wire_api`, e l'unico valore
  supportato è `responses` (il valore `chat` è stato prima deprecato e poi rimosso). Un
  gateway che espone solo Chat Completions non è utilizzabile da Codex.
- **Claude Code** usa Anthropic Messages puntando `ANTHROPIC_BASE_URL` sul gateway. Richiede
  streaming SSE non bufferizzato e header `anthropic-beta` inoltrati senza filtri, e usa
  `/v1/messages/count_tokens` se presente. Anthropic non supporta l'uso di Claude Code con
  modelli non Claude tramite gateway.

Dettagli e fonti in [clients.md](../clients.md).

## Decisione

1. Le CLI di coding sono **client di prima classe**: la compatibilità con Claude Code, Codex
   CLI e almeno una CLI Chat Completions è un criterio di accettazione del primo rilascio.
2. **OpenAI Responses** (`POST /v1/responses`) entra nel primo rilascio come terzo adattatore
   di ingresso, nella forma **senza stato** che serve a Codex. Le funzioni con stato lato
   server (`previous_response_id` con risposte salvate, `store=true`, recupero e
   cancellazione delle risposte) restano dopo il primo rilascio.
3. Si aggiunge `POST /v1/messages/count_tokens` alla front door Anthropic.
4. Il modello canonico deve trasportare senza perdite ciò che queste CLI usano: blocchi di
   ragionamento opachi o cifrati da restituire al provider, strumenti a testo libero oltre a
   quelli con schema JSON, campi e header specifici del provider da inoltrare intatti.
5. Per **Claude Code verso modelli Claude** si prevede una modalità di **inoltro fedele**:
   la richiesta passa comunque da autenticazione, policy, quote e metering, ma il corpo e gli
   header `anthropic-*` arrivano al provider come li ha inviati il client.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Responses dopo il primo rilascio (ADR-0003 originale) | Codex, caso d'uso confermato, resterebbe escluso |
| Responses completa, con stato, subito | Richiede uno store delle risposte e la gestione della loro retention; Codex non ne ha bisogno |
| Proxy dedicato separato per le CLI | Duplica identità, quote e audit, contro l'idea di un unico gateway |

## Conseguenze

- Tre adattatori di ingresso da mantenere, ciascuno con test di streaming.
- Il modello canonico va disegnato fin da subito anche sulla Responses API, non solo su Chat
  Completions e Messages.
- L'inoltro fedele crea tensione con l'incapsulamento di Bifrost: va verificato se Bifrost
  preserva corpo e header Anthropic, altrimenti serve un adattatore Anthropic nativo
  (domanda aperta in [open-questions.md](../open-questions.md)).
- La suite di conformità include sessioni reali registrate delle tre CLI.
