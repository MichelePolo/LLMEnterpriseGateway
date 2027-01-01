# Claude Code

Claude Code speaks the Anthropic Messages dialect. Towards Anthropic models the gateway
forwards requests as they arrive (faithful forwarding): streaming, reasoning, prompt caching
and tools work as they do with Anthropic. Towards other families the request is translated,
with no guarantees: it depends on how well the model uses Claude Code's tools.

## Configuration

Claude Code reads two environment variables:

| Variable | Value |
| --- | --- |
| `ANTHROPIC_BASE_URL` | the gateway URL, **without** `/v1` |
| `ANTHROPIC_AUTH_TOKEN` | the gateway key, sent as `Authorization: Bearer` |

> [!WARNING]
> If you signed in to Claude Code with a claude.ai account, Claude Code sends that
> account's token instead of the gateway key. The gateway refuses it without recording it,
> but the token still leaves the machine. Use a separate configuration folder, with no
> sign-in, through `CLAUDE_CONFIG_DIR`.

```bash
export LGW_API_KEY='<gateway key>'

env -u ANTHROPIC_API_KEY \
  CLAUDE_CONFIG_DIR="$HOME/.claude-gateway" \
  ANTHROPIC_BASE_URL={{gateway_url}} \
  ANTHROPIC_AUTH_TOKEN="$LGW_API_KEY" \
  claude --model '<model>'
```

`env -u ANTHROPIC_API_KEY` keeps an Anthropic key in the environment from being sent along
with the gateway's.

> [!TIP]
> With the `lgw` command of a release,
> `lgw client claude-code --url {{gateway_url}} --key-file <file with the key>` prepares the
> `claude-gw` command, with a configuration folder of its own and no login: yours stays as
> it is, and `/model` shows the gateway's models.

## The model name

Claude Code picks the request parameters from the model name. With a name it does not know
it sends the parameters of the latest models, which older models refuse. Logical models
meant for Claude Code should therefore carry the name of the Claude model they serve (for
example `claude-haiku-4-5`).

Claude Code's model discovery drops names that contain neither `claude` nor `anthropic`: a
logical model named otherwise can only be used by passing it with `--model`.

## Endpoints used

| Endpoint | Use |
| --- | --- |
| `POST /v1/messages` | every turn of the conversation, streamed |
| `POST /v1/messages/count_tokens` | context counting; towards non-Anthropic models the gateway returns an estimate |
| `GET /v1/models` | only with model discovery turned on |

At startup Claude Code also tries `HEAD /api/hello`: the gateway answers 501 and Claude Code
carries on as usual.

## What is not supported

Features that leave state in the provider account, shared by every tenant, are refused with
`400 unsupported_feature`: `container`, `mcp_servers` and references to files uploaded to the
provider. Claude Code does not use them.
