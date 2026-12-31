# Models, keys and limits

## Keys

API keys are created on the [API keys](/keys) page, inside a project. A key:

- is shown **only once**, when created: the gateway keeps only a fingerprint of it;
- can have an expiry date and a list of allowed models;
- can be rotated: the old one stays valid for an overlap period (24 hours by default), then
  expires. The new one has the same limits and rules, but its usage starts again from zero;
- can be revoked: it stops working as soon as the nodes receive the new configuration.

## Models

The `model` field names a logical model of the gateway. `GET /v1/models` lists only the
models the key may use, in a body that both the OpenAI and the Anthropic SDKs read:

```bash
curl {{gateway_url}}/v1/models -H "Authorization: Bearer $LGW_API_KEY"
```

## Limits

Budgets and rate limits cascade over organization, project and key: every request must
respect all three. When a limit is exceeded the gateway answers `429` with the
`Retry-After` header, always in whole seconds.

## Content rules

Organization, project and key can have rules on what goes through: personal data, secrets,
texts, tools. A rule can flag, keep the request on models hosted on premises, or block it. The
error names the rule, never the text it found. A stream that has already started ends with an
error event with the same code.

Sending the request again does not help. In a conversation the forbidden text stays in the
history the client sends back: start a new one.

## Errors

Errors take the format of the called dialect (the OpenAI or Anthropic `error` object). The
gateway's code, when there is one, is in `error.code`.

| Situation | HTTP |
| --- | --- |
| Missing or invalid key | 401 |
| Model not allowed for the key | 403 |
| Unknown logical model | 404 |
| Invalid body, unsupported feature (`unsupported_feature`) | 400 |
| Invalid constraints (`constraints_invalid`) or constraints that leave no destination (`constraints_unsatisfiable`) | 400 |
| A content rule stopped the request or the response (`guardrail_blocked`) | 400 |
| Quota or rate limit exceeded | 429, with `Retry-After` |
| Every deployment of the model failed | 502 or 503 |
| Provider timeout | 504 |
| Provider overloaded (Anthropic dialect) | 529 |

## Response headers

| Header | Meaning |
| --- | --- |
| `x-gateway-request-id` | Request id, always present: the same as in audit and usage, quote it when asking for support |
| `x-gateway-translated` | `true` when the response is translated from another model family |
| `x-gateway-token-count` | `estimated` when the token count is an estimate |
| `x-gateway-deployment` | The deployment that answered, only if the organization discloses it |
| `x-gateway-receipt` | The receipt: how many destinations received the request, whether they were on premises, the warnings ([Constraints, receipt and dry run](/docs/constraints)) |
