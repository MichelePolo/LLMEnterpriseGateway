# CLI e SDK OpenAI-compatibili

Aider, OpenCode, Continue e molte altre CLI, come gli SDK OpenAI, accettano un indirizzo
base e una chiave in stile OpenAI. Si configurano con l'URL del gateway **con** `/v1`:

```text
{{gateway_url}}/v1
```

## Aider

Aider legge indirizzo e chiave da `OPENAI_API_BASE` e `OPENAI_API_KEY`; il modello si indica
con il prefisso `openai/`:

```bash
export LGW_API_KEY='<chiave del gateway>'

OPENAI_API_BASE={{gateway_url}}/v1 OPENAI_API_KEY="$LGW_API_KEY" \
  aider --model 'openai/<modello>' --no-show-model-warnings
```

## SDK OpenAI per Python

```python
import os
from openai import OpenAI

client = OpenAI(base_url="{{gateway_url}}/v1", api_key=os.environ["LGW_API_KEY"])

reply = client.chat.completions.create(
    model="<modello>",
    messages=[{"role": "user", "content": "Ciao!"}],
)
print(reply.choices[0].message.content)
```

## SDK OpenAI per JavaScript e TypeScript

```ts
import OpenAI from 'openai'

const client = new OpenAI({ baseURL: '{{gateway_url}}/v1', apiKey: process.env.LGW_API_KEY })

const reply = await client.chat.completions.create({
  model: '<modello>',
  messages: [{ role: 'user', content: 'Ciao!' }],
})
console.log(reply.choices[0].message.content)
```

## Con curl

```bash
curl {{gateway_url}}/v1/chat/completions \
  -H "Authorization: Bearer $LGW_API_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"model": "<modello>", "messages": [{"role": "user", "content": "Ciao!"}]}'
```

## Embeddings

`POST /v1/embeddings` serve i modelli logici che hanno un deployment di embedding:

```python
vectors = client.embeddings.create(model="<modello di embedding>", input=["primo testo", "secondo testo"])
```

## Responses

Gli SDK OpenAI possono usare anche `POST /v1/responses`, solo senza stato: `store: true` e
`previous_response_id` vengono rifiutati con `400 unsupported_feature`, quindi la cronologia
va mandata a ogni richiesta.
