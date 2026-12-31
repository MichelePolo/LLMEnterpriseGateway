# Introduzione

LLM Enterprise Gateway offre un'unica API per usare i modelli di più provider (Anthropic,
OpenAI, xAI, Google) e quelli ospitati in casa (vLLM, Ollama, LM Studio). Software e agenti
lo chiamano come chiamerebbero OpenAI o Anthropic: cambiano solo l'indirizzo e la chiave.
Identità, quote, policy, audit e consumi restano nel gateway.

## Indirizzo e chiave

Ogni client ha bisogno di due cose:

1. **l'URL del gateway**, lo stesso per tutti:

   ```text
   {{gateway_url}}
   ```

2. **una chiave API del gateway**, creata nella pagina [Chiavi API](/keys). La chiave si
   vede una sola volta: conservala in un gestore di segreti, non nel codice.

La chiave viaggia in uno dei due header, a scelta del client:

```http
Authorization: Bearer <chiave>
x-api-key: <chiave>
```

Negli esempi di queste guide la chiave sta nella variabile d'ambiente `LGW_API_KEY`.

## Quale guida leggere

| Client | Dialetto | Indirizzo da configurare | Guida |
| --- | --- | --- | --- |
| Claude Code | Anthropic Messages | `{{gateway_url}}` | [Claude Code](/docs/claude-code) |
| Codex CLI | OpenAI Responses | `{{gateway_url}}/v1` | [Codex](/docs/codex) |
| Aider, OpenCode, Pi, SDK OpenAI | OpenAI Chat Completions | `{{gateway_url}}/v1` | [CLI e SDK OpenAI-compatibili](/docs/openai-compatible) |
| SDK Anthropic | Anthropic Messages | `{{gateway_url}}` | [SDK Anthropic](/docs/anthropic-sdk) |

Claude Code e l'SDK Anthropic vogliono l'URL senza `/v1`, perché lo aggiungono loro; i
client OpenAI lo vogliono con `/v1`. Tutti gli endpoint, raggruppati per caso d'uso e
pronti da copiare, sono nella pagina [Endpoint](/endpoints).

## Modelli logici

Il campo `model` di ogni richiesta indica un **modello logico** del gateway, non un modello
del provider: il gateway lo instrada verso uno dei suoi deployment e, se uno fallisce, verso
il successivo. I modelli che una chiave può usare li elenca `GET /v1/models` o la pagina
[Modelli](/models). Errori, limiti e header di risposta sono in
[Modelli, chiavi e limiti](/docs/keys-and-limits).

## Strumenti

Un agente può usare anche i server MCP registrati nel gateway, con la stessa chiave: ogni server
ha il suo indirizzo, `{{gateway_url}}/mcp/<nome>`. Come si configurano i client è in
[Server MCP](/docs/mcp-servers).

## Dove vanno i dati

Un'applicazione può dire dove una richiesta può andare (per esempio solo verso modelli
ospitati in casa), vedere il piano prima di mandarla e ricevere la prova di dove è andata.
Come si fa con ogni SDK è in [Vincoli, ricevuta e anteprima](/docs/constraints).
