# Anthropic SDK

The Anthropic SDKs take the gateway URL **without** `/v1`, because they add it themselves,
and the gateway key in place of the Anthropic one.

## Python

```python
import os
from anthropic import Anthropic

client = Anthropic(base_url="{{gateway_url}}", api_key=os.environ["LGW_API_KEY"])

message = client.messages.create(
    model="<model>",
    max_tokens=1024,
    messages=[{"role": "user", "content": "Hello!"}],
)
print(message.content[0].text)
```

## JavaScript and TypeScript

```ts
import Anthropic from '@anthropic-ai/sdk'

const client = new Anthropic({ baseURL: '{{gateway_url}}', apiKey: process.env.LGW_API_KEY })

const message = await client.messages.create({
  model: '<model>',
  max_tokens: 1024,
  messages: [{ role: 'user', content: 'Hello!' }],
})
```

`api_key` sends the key in the `x-api-key` header; `auth_token` (`authToken` in TypeScript)
would send it as `Authorization: Bearer`. The gateway accepts both.

## With curl

```bash
curl {{gateway_url}}/v1/messages \
  -H "x-api-key: $LGW_API_KEY" \
  -H 'anthropic-version: 2023-06-01' \
  -H 'Content-Type: application/json' \
  -d '{"model": "<model>", "max_tokens": 1024, "messages": [{"role": "user", "content": "Hello!"}]}'
```

## What differs from Anthropic

- `model` is a logical model of the gateway; when it leads to another family, the response
  is translated and carries the `x-gateway-translated: true` header;
- `POST /v1/messages/count_tokens` towards non-Anthropic models returns an estimate, flagged
  by the `x-gateway-token-count: estimated` header;
- `container`, `mcp_servers` and references to files uploaded to the provider are refused
  with `400 unsupported_feature`.
