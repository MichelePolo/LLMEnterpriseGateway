# Vincoli, ricevuta e anteprima

Tre strumenti per un'applicazione che deve sapere dove vanno i suoi dati:

- **i vincoli** dicono dove la richiesta può andare;
- **la ricevuta** dice dove è andata e che cosa il gateway ha adattato;
- **l'anteprima** mostra il piano prima di mandarla.

Sono tre header HTTP: gli SDK li mandano e li leggono con le loro opzioni, senza librerie
in più. Valgono su Chat Completions, Responses, Messages, `count_tokens` ed embeddings.

## Vincoli

L'header `x-gateway-constraints` è un dizionario
[RFC 9651](https://www.rfc-editor.org/rfc/rfc9651), con queste chiavi:

| Chiave | Effetto |
| --- | --- |
| `local` | Solo destinazioni ospitate in casa, anche per i ripieghi |
| `families=(anthropic openai)` | Solo destinazioni di queste famiglie: `anthropic`, `openai`, `xai`, `google`, `openai_compatible`, `ollama`, `vllm`, `lmstudio` |
| `fallback=?0` | Un solo tentativo, senza ripiego su un altro deployment |
| `mode=strict` | Solo destinazioni dove la richiesta arriva senza perdite ([sotto](#doc-modalità)) |

```http
x-gateway-constraints: local, mode=strict
```

- I vincoli possono solo togliere destinazioni, mai aggiungerne: le policy
  dell'organizzazione valgono comunque.
- Un header scritto male non si ignora: la richiesta riceve `400` con il codice
  `constraints_invalid`, e il messaggio dice il motivo. Vale anche per un header vuoto,
  che di solito è un'applicazione che ne ha salvato il nome senza il valore.
- Se non resta nessuna destinazione, la richiesta riceve `400` con il codice
  `constraints_unsatisfiable`, e il messaggio dice quante destinazioni ha tolto ogni
  vincolo.

## Modalità

| Modalità | Cosa può fare il gateway |
| --- | --- |
| `compatible` | Il valore predefinito: traduce fra dialetti, e quello che scarta o approssima lo dice negli avvisi della ricevuta |
| `strict` | Usa solo le destinazioni per cui la traduzione non produce avvisi |
| `native` | Come `strict`, e solo destinazioni che parlano il dialetto del client |

Anche un campo che il gateway non conosce conta come perdita, verso ogni destinazione che
non riceve il corpo originale. Su Chat Completions vuol dire tutte: con `mode=strict` un
campo sconosciuto dà sempre `constraints_unsatisfiable`, con il nome del campo nel
messaggio.

## Ricevuta

L'header `x-gateway-receipt` arriva su ogni risposta per cui il gateway ha calcolato un
piano, errori compresi. Arriva anche in streaming, perché gli header partono prima del primo
token.

```http
x-gateway-receipt: attempts=1, local=?1, translated=?0, mode=strict, warnings=(), config=1, deployment="dep_ollamanimble"
```

| Chiave | Significato |
| --- | --- |
| `attempts` | Quante destinazioni hanno ricevuto la richiesta, comprese quelle fallite |
| `local` | `?1` solo se tutte erano ospitate in casa |
| `translated` | `?1` se la risposta è una traduzione da un altro dialetto |
| `mode` | La modalità applicata |
| `warnings` | Gli avvisi della richiesta, come `codice:campo`; `()` se non ce ne sono |
| `config` | La versione della configurazione in vigore |
| `deployment` | Il deployment che ha risposto, solo se l'organizzazione lo rende visibile |

I valori di oggi non contengono virgole: per leggerli basta dividere su `, ` e sul primo
`=`, come negli esempi sotto. Per una lettura generale serve una libreria RFC 9651. Gli
amministratori ritrovano le stesse ricevute nel registro dei consumi. Per mostrarne una a chi non
si fida del gateway c'è la versione firmata: [Ricevute firmate](/docs/signed-receipts).

## Anteprima

Con `x-gateway-dry-run: ?1` la richiesta fa lo stesso percorso di quella vera (chiave,
policy, vincoli, traduzione verso ogni destinazione) e si ferma prima di chiamare un
provider. La risposta è un `200` con il piano, uguale in ogni dialetto:

```json
{
  "object": "gateway.plan",
  "model": "<modello>",
  "mode": "compatible",
  "destinations": [
    {"position": 1, "local": true, "planned": true, "attempt": 1, "translated": false, "warnings": []},
    {"position": 2, "local": false, "planned": false, "removed_by": {"reason": "local"}}
  ],
  "error": null
}
```

- Ogni destinazione esclusa dice il passo che l'ha tolta in `removed_by.reason`: per
  esempio `policy`, `local`, `families`, `strict` (con gli avvisi), `fallback`.
- Se non resta nessuna destinazione, `error` porta lo stesso codice che darebbe la
  richiesta vera, ma la risposta resta un `200`.
- I deployment compaiono per nome solo se l'organizzazione li rende visibili.
- L'anteprima non consuma token e non costa. Conta però nei limiti di frequenza quando il
  piano ha almeno un tentativo, come la richiesta vera.
- Gli errori che vengono prima del piano (chiave, modello, corpo) sono quelli della
  richiesta vera.

## SDK OpenAI per Python

`default_headers` mette i vincoli su ogni richiesta del client, `extra_headers` su una sola.
`with_raw_response` dà accesso agli header; `parse()` restituisce poi la risposta di
sempre.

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
messages = [{"role": "user", "content": "Ciao!"}]

plan = client.chat.completions.with_raw_response.create(
    model="<modello>", messages=messages, extra_headers={"x-gateway-dry-run": "?1"}
)
for d in json.loads(plan.text)["destinations"]:
    print(d["position"], d.get("attempt"), d.get("removed_by"))

try:
    raw = client.chat.completions.with_raw_response.create(model="<modello>", messages=messages)
except openai.BadRequestError as e:
    print(e.code, e.response.headers.get("x-gateway-receipt"))
    raise
receipt = dict(m.split("=", 1) for m in raw.headers["x-gateway-receipt"].split(", "))
print(receipt["attempts"], receipt["local"], receipt["warnings"])
print(raw.parse().choices[0].message.content)
```

## SDK Anthropic per Python

Qui la risposta HTTP legge il piano con `json()`.

```python
import os

from anthropic import Anthropic

client = Anthropic(
    base_url="{{gateway_url}}",
    api_key=os.environ["LGW_API_KEY"],
    default_headers={"x-gateway-constraints": "local"},
)
request = {
    "model": "<modello>",
    "max_tokens": 1024,
    "messages": [{"role": "user", "content": "Ciao!"}],
}

plan = client.messages.with_raw_response.create(**request, extra_headers={"x-gateway-dry-run": "?1"})
print(plan.json()["destinations"])

raw = client.messages.with_raw_response.create(**request)
print(raw.headers["x-gateway-receipt"])
print(raw.parse().content[0].text)
```

## SDK OpenAI per JavaScript e TypeScript

`defaultHeaders` vale per il client, il secondo argomento di `create` per una richiesta.
`withResponse()` restituisce la risposta insieme agli header; `asResponse()` la risposta
HTTP così com'è, che serve per il piano.

```ts
import OpenAI from 'openai'

const client = new OpenAI({
  baseURL: '{{gateway_url}}/v1',
  apiKey: process.env.LGW_API_KEY,
  defaultHeaders: { 'x-gateway-constraints': 'local, mode=strict' },
})
const request = { model: '<modello>', messages: [{ role: 'user' as const, content: 'Ciao!' }] }

const plan = await client.chat.completions
  .create(request, { headers: { 'x-gateway-dry-run': '?1' } })
  .asResponse()
console.log((await plan.json()).destinations)

const { data: reply, response } = await client.chat.completions.create(request).withResponse()
console.log(response.headers.get('x-gateway-receipt'))
console.log(reply.choices[0].message.content)
```

## SDK Anthropic per JavaScript e TypeScript

```ts
import Anthropic from '@anthropic-ai/sdk'

const client = new Anthropic({
  baseURL: '{{gateway_url}}',
  apiKey: process.env.LGW_API_KEY,
  defaultHeaders: { 'x-gateway-constraints': 'local' },
})
const request = {
  model: '<modello>',
  max_tokens: 1024,
  messages: [{ role: 'user' as const, content: 'Ciao!' }],
}

const plan = await client.messages.create(request, { headers: { 'x-gateway-dry-run': '?1' } }).asResponse()
console.log((await plan.json()).destinations)

const { data: message, response } = await client.messages.create(request).withResponse()
console.log(response.headers.get('x-gateway-receipt'))
console.log(message.content[0].type === 'text' ? message.content[0].text : message.content[0])
```

## Con curl

Il piano, poi la richiesta vera con gli header della risposta:

```bash
curl {{gateway_url}}/v1/chat/completions \
  -H "Authorization: Bearer $LGW_API_KEY" \
  -H 'Content-Type: application/json' \
  -H 'x-gateway-constraints: local, mode=strict' \
  -H 'x-gateway-dry-run: ?1' \
  -d '{"model": "<modello>", "messages": [{"role": "user", "content": "Ciao!"}]}'

curl -i {{gateway_url}}/v1/chat/completions \
  -H "Authorization: Bearer $LGW_API_KEY" \
  -H 'Content-Type: application/json' \
  -H 'x-gateway-constraints: local, mode=strict' \
  -d '{"model": "<modello>", "messages": [{"role": "user", "content": "Ciao!"}]}'
```
