# OpenAI-compatible CLIs and SDKs

Aider, OpenCode, Pi and many other CLIs, like the OpenAI SDKs, accept a base address
and an OpenAI-style key. Configure them with the gateway URL **with** `/v1`:

```text
{{gateway_url}}/v1
```

## Aider

Aider reads the key from `OPENAI_API_KEY` and the address from `OPENAI_API_BASE`; the model
takes the `openai/` prefix. Under Aider, litellm looks at `OPENAI_BASE_URL` first: set it
too, so an `OPENAI_BASE_URL` already in your environment does not send the gateway key
elsewhere.

```bash
export LGW_API_KEY='<gateway key>'

OPENAI_API_BASE={{gateway_url}}/v1 OPENAI_BASE_URL={{gateway_url}}/v1 \
  OPENAI_API_KEY="$LGW_API_KEY" \
  aider --model 'openai/<model>' --no-show-model-warnings
```

> [!WARNING]
> Aider also loads the `.env` files of your home and of the project, and they win over the
> variables above. In a project you don't know, use the command from `lgw client`, below.

## With the `lgw` command

The `lgw` command of a release prepares a dedicated command for Aider, OpenCode and Pi, for
example `aider-gw`, with a configuration of its own: the CLI's own stays as it is. For
Aider, the gateway address comes last, after the `.env` files.

```bash
lgw client aider --url {{gateway_url}} --key-file <file with the key>
```

## The OpenCode desktop app

The app reads `~/.config/opencode/opencode.json`. With `enabled_providers` the menu shows only
the gateway's models:

```json
{
  "$schema": "https://opencode.ai/config.json",
  "enabled_providers": ["lgw"],
  "provider": {
    "lgw": {
      "npm": "@ai-sdk/openai-compatible",
      "name": "LLM Gateway",
      "options": {
        "baseURL": "{{gateway_url}}/v1",
        "apiKey": "{file:<path of the file with the key>}"
      },
      "models": { "<model>": { "name": "<model>" } }
    }
  }
}
```

Then close the app and open it again.

## OpenAI SDK for Python

```python
import os
from openai import OpenAI

client = OpenAI(base_url="{{gateway_url}}/v1", api_key=os.environ["LGW_API_KEY"])

reply = client.chat.completions.create(
    model="<model>",
    messages=[{"role": "user", "content": "Hello!"}],
)
print(reply.choices[0].message.content)
```

## OpenAI SDK for JavaScript and TypeScript

```ts
import OpenAI from 'openai'

const client = new OpenAI({ baseURL: '{{gateway_url}}/v1', apiKey: process.env.LGW_API_KEY })

const reply = await client.chat.completions.create({
  model: '<model>',
  messages: [{ role: 'user', content: 'Hello!' }],
})
console.log(reply.choices[0].message.content)
```

## With curl

```bash
curl {{gateway_url}}/v1/chat/completions \
  -H "Authorization: Bearer $LGW_API_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"model": "<model>", "messages": [{"role": "user", "content": "Hello!"}]}'
```

## Embeddings

`POST /v1/embeddings` serves the logical models that have an embedding deployment:

```python
vectors = client.embeddings.create(model="<embedding model>", input=["first text", "second text"])
```

## Responses

The OpenAI SDKs can use `POST /v1/responses` too, stateless only: `store: true` and
`previous_response_id` are refused with `400 unsupported_feature`, so the history goes with
every request.
