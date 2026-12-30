# Signed receipts

The [receipt](/docs/constraints) tells where a request went to someone who trusts whoever shows
it. The signed one tells it also to someone who does not: a customer, an auditor or a regulator
verifies it later, with the public keys of the gateway, without a network and without an account.

## What to keep

Every response that carries `x-gateway-receipt` also has two headers:

| Header | Content |
| --- | --- |
| `x-gateway-receipt-jws` | The receipt signed by the node: a JWT, at most 2048 characters |
| `x-gateway-receipt-salt` | The salt that links the receipt to the request body. The gateway does not keep it |

To prove that a receipt is about a given document you need three things, kept together:

1. the receipt;
2. the salt;
3. **the exact bytes of the body you sent**. The same JSON with other spaces, or with its keys
   in another order, has another fingerprint.

Without the salt and the body the receipt is still genuine, and still tells where the request
went: it does not tell which document it held. Administrators find it in the Observability page,
without the salt.

> [!NOTE]
> If the headers are missing, the node has no registered key yet, or it is older than version
> 0.14.0. A dry run never has a signed receipt: the request did not leave.

## Python, OpenAI and Anthropic SDKs

The SDK writes the body on its own, so take it from the HTTP request. A single function sees
every response, streaming and errors included. The body holds the prompt: keep it where you keep
the other data of the request.

```python
import os
from pathlib import Path

import openai

folder = Path("receipts")
folder.mkdir(mode=0o700, exist_ok=True)


def keep_receipt(response):
    receipt = response.headers.get("x-gateway-receipt-jws")
    if receipt:
        name = response.headers["x-gateway-request-id"]
        (folder / f"{name}.jws").write_text(receipt)
        (folder / f"{name}.salt").write_text(response.headers["x-gateway-receipt-salt"])
        (folder / f"{name}.json").write_bytes(response.request.content)


client = openai.OpenAI(
    base_url="{{gateway_url}}/v1",
    api_key=os.environ["LGW_API_KEY"],
    http_client=openai.DefaultHttpxClient(event_hooks={"response": [keep_receipt]}),
)
reply = client.chat.completions.create(
    model="<model>", messages=[{"role": "user", "content": "Hello!"}]
)
print(reply.choices[0].message.content)
```

With the Anthropic SDK only the client changes:

```python
import anthropic

client = anthropic.Anthropic(
    base_url="{{gateway_url}}",
    api_key=os.environ["LGW_API_KEY"],
    http_client=anthropic.DefaultHttpxClient(event_hooks={"response": [keep_receipt]}),
)
message = client.messages.create(
    model="<model>", max_tokens=1024, messages=[{"role": "user", "content": "Hello!"}]
)
print(message.content[0].text)
```

Async clients want an `async` function and `DefaultAsyncHttpxClient`.

## JavaScript and TypeScript, OpenAI and Anthropic SDKs

Here the single place is `fetch`, which both SDKs take as an option:

```ts
import { mkdir, writeFile } from 'node:fs/promises'
import OpenAI from 'openai'

await mkdir('receipts', { recursive: true, mode: 0o700 })

const keepReceipt: typeof fetch = async (url, init) => {
  const response = await fetch(url, init)
  const receipt = response.headers.get('x-gateway-receipt-jws')
  if (receipt) {
    const name = `receipts/${response.headers.get('x-gateway-request-id')}`
    await writeFile(`${name}.jws`, receipt)
    await writeFile(`${name}.salt`, response.headers.get('x-gateway-receipt-salt') ?? '')
    await writeFile(`${name}.json`, String(init?.body))
  }
  return response
}

const client = new OpenAI({
  baseURL: '{{gateway_url}}/v1',
  apiKey: process.env.LGW_API_KEY,
  fetch: keepReceipt,
})
const reply = await client.chat.completions.create({
  model: '<model>',
  messages: [{ role: 'user', content: 'Hello!' }],
})
console.log(reply.choices[0].message.content)
```

With the Anthropic SDK, the same function:

```ts
import Anthropic from '@anthropic-ai/sdk'

const claude = new Anthropic({
  baseURL: '{{gateway_url}}',
  apiKey: process.env.LGW_API_KEY,
  fetch: keepReceipt,
})
const message = await claude.messages.create({
  model: '<model>',
  max_tokens: 1024,
  messages: [{ role: 'user', content: 'Hello!' }],
})
console.log(message.content[0].type === 'text' ? message.content[0].text : message.content[0])
```

## With curl

`--data-binary` sends the file as it is; `-d @file` would drop the line breaks, and the
fingerprint would be the one of another body.

```bash
echo '{"model": "<model>", "messages": [{"role": "user", "content": "Hello!"}]}' > request.json

curl -sS {{gateway_url}}/v1/chat/completions \
  -H "Authorization: Bearer $LGW_API_KEY" \
  -H 'Content-Type: application/json' \
  -D headers.txt --data-binary @request.json

sed -n 's/^x-gateway-receipt-jws: //Ip' headers.txt | tr -d '\r' > receipt.jws
sed -n 's/^x-gateway-receipt-salt: //Ip' headers.txt | tr -d '\r' > receipt.salt
```

## Verify

Whoever verifies downloads the list of public keys once, from the console address they already
know, and keeps it. Never from an address read in the receipt: a forger would write their own.

```bash
curl -fsS <console-URL>/admin/v1/receipt-keys -o keys.json

lgw receipt verify receipt.jws --keys keys.json \
  --issuer <console-URL> \
  --body request.json --salt "$(cat receipt.salt)" \
  --require-local
```

| Option | What it checks |
| --- | --- |
| none | Only that the receipt is genuine |
| `--issuer` | That it comes from this installation, character by character |
| `--body` and `--salt` | That it is about that very body |
| `--require-local` | That the request went only to destinations hosted on premises, at least one |

The command uses no network and needs no installation. It exits with `0` when everything holds
and with `9` when the receipt is not valid or a condition is not met; `--json` says which one.

### With a library

A receipt is a JWT signed with EdDSA, and any JOSE library checks its signature. Three checks are
left to you, because revocation and retirement are in the key and not in the token:

```python
import base64, hashlib, json
from pathlib import Path

import jwt  # pip install "pyjwt[crypto]"

receipt = Path("receipt.jws").read_text().strip()
header = jwt.get_unverified_header(receipt)
keys = json.loads(Path("keys.json").read_text())["keys"]
key = next(k for k in keys if k["kid"] == header["kid"])

if header["typ"] != "lgw-receipt+jwt" or "revoked" in key:
    raise SystemExit("receipt not valid")
claims = jwt.decode(receipt, jwt.PyJWK(key, algorithm="EdDSA"), algorithms=["EdDSA"],
                    issuer="<console-URL>", options={"verify_iat": False})
if claims["iat"] > key.get("exp", claims["iat"]) + 60:
    raise SystemExit("signed after its key was retired")

salt = base64.urlsafe_b64decode(Path("receipt.salt").read_text().strip() + "=")
digest = hashlib.sha256(salt + Path("request.json").read_bytes()).digest()
same_body = base64.urlsafe_b64encode(digest).rstrip(b"=").decode() == claims["body"]["hash"]
print(same_body, claims["local"] and claims["attempts"] > 0)
```

## What it does not prove

- **That the configuration is true.** "On premises" means that an administrator declared that
  destination so.
- **What the model answered.** The headers leave before the response.
- **That there were no other requests**, or other ways that do not go through the gateway.

If a key may have been copied, an administrator revokes it and none of its receipts is valid any
more, not even the old ones. A normal rotation takes value away from nothing. So it is worth
downloading the list of keys again before a verification that matters.
