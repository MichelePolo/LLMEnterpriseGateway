# ADR-0003: API esterne: Chat Completions e Anthropic Messages

- **Stato:** Accettato, modificato da [ADR-0008](0008-client-cli-coding-e-responses.md) (Responses anticipata al primo rilascio)
- **Data:** 2026-12-11
- **Decisori:** Michele Polo

## Contesto

I software esterni usano soprattutto SDK OpenAI o Anthropic. Esporre i loro dialetti
permette di integrarli cambiando solo URL e chiave. OpenAI ha introdotto la Responses API
accanto a Chat Completions, ma Chat Completions resta il dialetto più diffuso tra client e
backend OpenAI-compatibili.

## Decisione

Dal primo rilascio la front door espone due dialetti, entrambi tradotti nel modello
canonico:

- OpenAI Chat Completions: `POST /v1/chat/completions`
- Anthropic Messages: `POST /v1/messages`

più `GET /v1/models` e `POST /v1/embeddings`. **OpenAI Responses** arriverà dopo come terzo
adattatore di ingresso, quando ci sarà domanda reale.

Requisiti:

- Il modello canonico rappresenta senza perdite le funzioni di entrambi: blocchi di
  contenuto, tool call, thinking, prompt caching esplicito, usage dettagliato.
- Una richiesta Anthropic verso un modello Claude passa senza traduzione lossy; verso altri
  provider si traduce con la miglior approssimazione e le funzioni non supportate sono
  documentate.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Solo Chat Completions | I client Anthropic perderebbero thinking, cache esplicita e blocchi di contenuto |
| Responses fin da subito | API stateful più complessa, adozione ancora parziale nei client |

## Conseguenze

- Due adattatori di ingresso da mantenere e testare in streaming.
- Una matrice di compatibilità funzione × provider da documentare in
  [spec/inference-api.md](../spec/inference-api.md).
