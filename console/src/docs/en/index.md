# Introduction

LLM Enterprise Gateway offers a single API to use the models of several providers
(Anthropic, OpenAI, xAI, Google) and self-hosted ones (vLLM, Ollama, LM Studio). Software and
agents call it as they would call OpenAI or Anthropic: only the address and the key change.
Identity, quotas, policies, audit and usage stay in the gateway.

## Address and key

Every client needs two things:

1. **the gateway URL**, the same for everyone:

   ```text
   {{gateway_url}}
   ```

2. **a gateway API key**, created on the [API keys](/keys) page. The key is shown only
   once: keep it in a secret manager, not in the code.

The key travels in either header, as the client prefers:

```http
Authorization: Bearer <key>
x-api-key: <key>
```

In the examples of these guides the key is in the `LGW_API_KEY` environment variable.

## Which guide to read

| Client | Dialect | Address to configure | Guide |
| --- | --- | --- | --- |
| Claude Code | Anthropic Messages | `{{gateway_url}}` | [Claude Code](/docs/claude-code) |
| Codex CLI | OpenAI Responses | `{{gateway_url}}/v1` | [Codex](/docs/codex) |
| Aider, OpenCode, Pi, OpenAI SDK | OpenAI Chat Completions | `{{gateway_url}}/v1` | [OpenAI-compatible CLIs and SDKs](/docs/openai-compatible) |
| Anthropic SDK | Anthropic Messages | `{{gateway_url}}` | [Anthropic SDK](/docs/anthropic-sdk) |

Claude Code and the Anthropic SDK want the URL without `/v1`, because they add it
themselves; OpenAI clients want it with `/v1`. Every endpoint, grouped by use case and
ready to copy, is on the [Endpoints](/endpoints) page.

## Logical models

The `model` field of each request names a **logical model** of the gateway, not a provider
model: the gateway routes it to one of its deployments and, when one fails, to the next.
The models a key may use are listed by `GET /v1/models` and on the [Models](/models) page.
Errors, limits and response headers are in [Models, keys and limits](/docs/keys-and-limits).

## Tools

An agent can also use the MCP servers registered in the gateway, with the same key: each server
has its own address, `{{gateway_url}}/mcp/<name>`. How to configure the clients is in
[MCP servers](/docs/mcp-servers).

## Where the data goes

An application can say where a request may go (for example only to models hosted on
premises), see the plan before sending it and get the proof of where it went. How to do it
with each SDK is in [Constraints, receipt and dry run](/docs/constraints).
