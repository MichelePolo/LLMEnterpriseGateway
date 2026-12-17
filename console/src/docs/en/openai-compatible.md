# OpenAI-compatible CLIs and SDKs

Aider, OpenCode, Continue and many other CLIs, like the OpenAI SDKs, accept a base address
and an OpenAI-style key. Configure them with the gateway URL **with** `/v1`:

```text
{{gateway_url}}/v1
```

## Aider

Aider reads address and key from `OPENAI_API_BASE` and `OPENAI_API_KEY`; the model takes the
`openai/` prefix:

```bash
export LGW_API_KEY='<gateway key>'

OPENAI_API_BASE={{gateway_url}}/v1 OPENAI_API_KEY="$LGW_API_KEY" \
  aider --model 'openai/<model>' --no-show-model-warnings
```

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
