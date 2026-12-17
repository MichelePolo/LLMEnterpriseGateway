# SDK Anthropic

Gli SDK Anthropic si configurano con l'URL del gateway **senza** `/v1`, perché lo aggiungono
loro, e con la chiave del gateway al posto di quella Anthropic.

## Python

```python
import os
from anthropic import Anthropic

client = Anthropic(base_url="{{gateway_url}}", api_key=os.environ["LGW_API_KEY"])

message = client.messages.create(
    model="<modello>",
    max_tokens=1024,
    messages=[{"role": "user", "content": "Ciao!"}],
)
print(message.content[0].text)
```

## JavaScript e TypeScript

```ts
import Anthropic from '@anthropic-ai/sdk'

const client = new Anthropic({ baseURL: '{{gateway_url}}', apiKey: process.env.LGW_API_KEY })

const message = await client.messages.create({
  model: '<modello>',
  max_tokens: 1024,
  messages: [{ role: 'user', content: 'Ciao!' }],
})
```

`api_key` manda la chiave nell'header `x-api-key`; `auth_token` (`authToken` in
TypeScript) la manderebbe come `Authorization: Bearer`. Il gateway accetta entrambi.

## Con curl

```bash
curl {{gateway_url}}/v1/messages \
  -H "x-api-key: $LGW_API_KEY" \
  -H 'anthropic-version: 2023-06-01' \
  -H 'Content-Type: application/json' \
  -d '{"model": "<modello>", "max_tokens": 1024, "messages": [{"role": "user", "content": "Ciao!"}]}'
```

## Cosa cambia rispetto ad Anthropic

- `model` è un modello logico del gateway; se porta a un'altra famiglia, la risposta è
  tradotta e porta l'header `x-gateway-translated: true`;
- `POST /v1/messages/count_tokens` verso modelli non Anthropic restituisce una stima,
  segnalata dall'header `x-gateway-token-count: estimated`;
- `container`, `mcp_servers` e i riferimenti a file caricati sul provider vengono rifiutati
  con `400 unsupported_feature`.
