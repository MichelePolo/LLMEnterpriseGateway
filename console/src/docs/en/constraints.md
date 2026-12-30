# Constraints, receipt and dry run

Three tools for an application that needs to know where its data goes:

- **constraints** say where the request may go;
- **the receipt** says where it went and what the gateway adapted;
- **the dry run** shows the plan before sending it.

They are three HTTP headers: the SDKs send and read them with their own options, with no
extra library. They apply to Chat Completions, Responses, Messages, `count_tokens` and
embeddings.

## Constraints

The `x-gateway-constraints` header is an
[RFC 9651](https://www.rfc-editor.org/rfc/rfc9651) dictionary with these keys:

| Key | Effect |
| --- | --- |
| `local` | Only destinations hosted on premises, fallbacks included |
| `families=(anthropic openai)` | Only destinations of these families: `anthropic`, `openai`, `xai`, `google`, `openai_compatible`, `ollama`, `vllm`, `lmstudio` |
| `fallback=?0` | One attempt only, no fallback to another deployment |
| `mode=strict` | Only destinations the request reaches without losses ([below](#doc-modes)) |

```http
x-gateway-constraints: local, mode=strict
```

- Constraints can only remove destinations, never add any: the organization's policies
  still apply.
- A malformed header is not ignored: the request gets `400` with the code
  `constraints_invalid`, and the message gives the reason. An empty header counts too:
  usually an application that saved its name without the value.
- When no destination is left, the request gets `400` with the code
  `constraints_unsatisfiable`, and the message says how many destinations each constraint
  removed.

## Modes

| Mode | What the gateway may do |
| --- | --- |
| `compatible` | The default: translates between dialects, and reports what it drops or approximates in the warnings of the receipt |
| `strict` | Uses only the destinations whose translation produces no warning |
| `native` | Like `strict`, and only destinations that speak the client's dialect |

A field the gateway does not understand counts as a loss too, towards every destination
that does not receive the original body. On Chat Completions that means all of them: with
`mode=strict` an unknown field always gives `constraints_unsatisfiable`, with the name of
the field in the message.

## Receipt

The `x-gateway-receipt` header comes with every response for which the gateway computed a
plan, errors included. It comes when streaming too, because the headers leave before the
first token.

```http
x-gateway-receipt: attempts=1, local=?1, translated=?0, mode=strict, warnings=(), config=1, deployment="dep_ollamanimble"
```

| Key | Meaning |
| --- | --- |
| `attempts` | How many destinations received the request, failed ones included |
| `local` | `?1` only if all of them were hosted on premises |
| `translated` | `?1` if the response is a translation from another dialect |
| `mode` | The mode applied |
| `warnings` | The warnings of the request, as `code:field`; `()` when there are none |
| `config` | The version of the configuration in force |
| `deployment` | The deployment that answered, only if the organization discloses it |

Today's values contain no commas: splitting on `, ` and on the first `=` is enough to read
them, as in the examples below. A general reader needs an RFC 9651 library. Administrators
find the same receipts in the usage ledger. To show one to someone who does not trust the
gateway there is a signed version: [Signed receipts](/docs/signed-receipts).

## Dry run

With `x-gateway-dry-run: ?1` the request goes the same way as the real one (key, policies,
constraints, translation towards every destination) and stops before calling a provider.
The answer is a `200` with the plan, the same in every dialect:

```json
{
  "object": "gateway.plan",
  "model": "<model>",
  "mode": "compatible",
  "destinations": [
    {"position": 1, "local": true, "planned": true, "attempt": 1, "translated": false, "warnings": []},
    {"position": 2, "local": false, "planned": false, "removed_by": {"reason": "local"}}
  ],
  "error": null
}
```

- Every destination left out names the step that removed it in `removed_by.reason`: for
  example `policy`, `local`, `families`, `strict` (with the warnings), `fallback`.
- When no destination is left, `error` carries the code the real request would get, but
  the answer is still a `200`.
- Deployments are named only if the organization discloses them.
- A dry run uses no tokens and costs nothing. It does count in the rate limits when the
  plan has at least one attempt, as the real request would.
- The errors that come before the plan (key, model, body) are those of the real request.

## OpenAI SDK for Python

`default_headers` puts the constraints on every request of the client, `extra_headers` on
one. `with_raw_response` gives access to the headers; `parse()` then returns the usual
response.

```python
import json
import os

import openai
from openai import OpenAI

client = OpenAI(
    base_url="{{gateway_url}}/v1",
    api_key=os.environ["LGW_API_KEY"],
    default_headers={"x-gateway-constraints": "local, mode=strict"},
)
messages = [{"role": "user", "content": "Hello!"}]

plan = client.chat.completions.with_raw_response.create(
    model="<model>", messages=messages, extra_headers={"x-gateway-dry-run": "?1"}
)
for d in json.loads(plan.text)["destinations"]:
    print(d["position"], d.get("attempt"), d.get("removed_by"))

try:
    raw = client.chat.completions.with_raw_response.create(model="<model>", messages=messages)
except openai.BadRequestError as e:
    print(e.code, e.response.headers.get("x-gateway-receipt"))
    raise
receipt = dict(m.split("=", 1) for m in raw.headers["x-gateway-receipt"].split(", "))
print(receipt["attempts"], receipt["local"], receipt["warnings"])
print(raw.parse().choices[0].message.content)
```

## Anthropic SDK for Python

Here the raw response reads the plan with `json()`.

```python
import os

from anthropic import Anthropic

client = Anthropic(
    base_url="{{gateway_url}}",
    api_key=os.environ["LGW_API_KEY"],
    default_headers={"x-gateway-constraints": "local"},
)
request = {
    "model": "<model>",
    "max_tokens": 1024,
    "messages": [{"role": "user", "content": "Hello!"}],
}

plan = client.messages.with_raw_response.create(**request, extra_headers={"x-gateway-dry-run": "?1"})
print(plan.json()["destinations"])

raw = client.messages.with_raw_response.create(**request)
print(raw.headers["x-gateway-receipt"])
print(raw.parse().content[0].text)
```

## OpenAI SDK for JavaScript and TypeScript

`defaultHeaders` applies to the client, the second argument of `create` to one request.
`withResponse()` returns the response together with the headers; `asResponse()` the HTTP
response as it is, which the plan needs.

```ts
import OpenAI from 'openai'

const client = new OpenAI({
  baseURL: '{{gateway_url}}/v1',
  apiKey: process.env.LGW_API_KEY,
  defaultHeaders: { 'x-gateway-constraints': 'local, mode=strict' },
})
const request = { model: '<model>', messages: [{ role: 'user' as const, content: 'Hello!' }] }

const plan = await client.chat.completions
  .create(request, { headers: { 'x-gateway-dry-run': '?1' } })
  .asResponse()
console.log((await plan.json()).destinations)

const { data: reply, response } = await client.chat.completions.create(request).withResponse()
console.log(response.headers.get('x-gateway-receipt'))
console.log(reply.choices[0].message.content)
```

## Anthropic SDK for JavaScript and TypeScript

```ts
import Anthropic from '@anthropic-ai/sdk'

const client = new Anthropic({
  baseURL: '{{gateway_url}}',
  apiKey: process.env.LGW_API_KEY,
  defaultHeaders: { 'x-gateway-constraints': 'local' },
})
const request = {
  model: '<model>',
  max_tokens: 1024,
  messages: [{ role: 'user' as const, content: 'Hello!' }],
}

const plan = await client.messages.create(request, { headers: { 'x-gateway-dry-run': '?1' } }).asResponse()
console.log((await plan.json()).destinations)

const { data: message, response } = await client.messages.create(request).withResponse()
console.log(response.headers.get('x-gateway-receipt'))
console.log(message.content[0].type === 'text' ? message.content[0].text : message.content[0])
```

## With curl

The plan, then the real request with the response headers:

```bash
curl {{gateway_url}}/v1/chat/completions \
  -H "Authorization: Bearer $LGW_API_KEY" \
  -H 'Content-Type: application/json' \
  -H 'x-gateway-constraints: local, mode=strict' \
  -H 'x-gateway-dry-run: ?1' \
  -d '{"model": "<model>", "messages": [{"role": "user", "content": "Hello!"}]}'

curl -i {{gateway_url}}/v1/chat/completions \
  -H "Authorization: Bearer $LGW_API_KEY" \
  -H 'Content-Type: application/json' \
  -H 'x-gateway-constraints: local, mode=strict' \
  -d '{"model": "<model>", "messages": [{"role": "user", "content": "Hello!"}]}'
```
