# Codex

Codex CLI speaks the OpenAI Responses dialect, always streamed and stateless: every turn
sends the whole history. Towards OpenAI models the gateway forwards requests as they arrive,
encrypted reasoning included, and prompt caching works. Towards other families the request
is translated and the response carries the `x-gateway-translated: true` header.

## Configuration

Codex reads its providers from the `config.toml` file in its folder (`CODEX_HOME`, by default
`~/.codex`). Add a provider that points to the gateway:

```toml
model = "<model>"
model_provider = "lgw"

[model_providers.lgw]
name = "LLM Enterprise Gateway"
base_url = "{{gateway_url}}/v1"
env_key = "LGW_API_KEY"
wire_api = "responses"
```

- `base_url` is the gateway URL **with** `/v1`;
- `env_key` is the name of the environment variable holding the gateway key;
- `wire_api = "responses"` is the only value Codex supports.

> [!TIP]
> If you also use Codex with a ChatGPT sign-in, keep the gateway configuration in a
> separate folder and point to it with `CODEX_HOME`.

```bash
export LGW_API_KEY='<gateway key>'

env -u OPENAI_API_KEY CODEX_HOME="$HOME/.codex-gateway" codex
```

> [!NOTE]
> With the `lgw` command of a release,
> `lgw client codex --url {{gateway_url}} --key-file <file with the key>` prepares the
> `codex-gw` command, with a folder of its own: your `config.toml` and your login stay as they
> were, and `/model` shows the gateway's models.

## Endpoints used

| Endpoint | Use |
| --- | --- |
| `POST /v1/responses` | every turn, streamed |

## What is not supported

Responses works stateless only: `store: true`, `previous_response_id`, `conversation`,
`background` and `prompt` are refused with `400 unsupported_feature`. Codex does not use them.

With non-OpenAI models Codex warns that it does not know their metadata and uses fallback
values; quality depends on how well the model uses its tools.
