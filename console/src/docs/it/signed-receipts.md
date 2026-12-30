# Ricevute firmate

La [ricevuta](/docs/constraints) dice dove è andata una richiesta a chi si fida di chi gliela
mostra. Quella firmata lo dice anche a chi non si fida: un cliente, un revisore, un garante la
verificano dopo, con le chiavi pubbliche del gateway, senza rete e senza un accesso.

## Che cosa conservare

Ogni risposta che porta `x-gateway-receipt` ha anche due header:

| Header | Contenuto |
| --- | --- |
| `x-gateway-receipt-jws` | La ricevuta firmata dal nodo: un JWT, al massimo 2048 caratteri |
| `x-gateway-receipt-salt` | Il sale che lega la ricevuta al corpo della richiesta. Il gateway non lo conserva |

Per provare che una ricevuta parla di un certo documento servono tre cose, da conservare
insieme:

1. la ricevuta;
2. il sale;
3. **i byte esatti del corpo mandato**. Lo stesso JSON scritto con altri spazi, o con le chiavi
   in un altro ordine, ha un'altra impronta.

Senza il sale e il corpo la ricevuta resta autentica, e dice comunque dove è andata la
richiesta: non dice quale documento conteneva. Gli amministratori la ritrovano nella pagina
Osservabilità, senza il sale.

> [!NOTE]
> Se gli header mancano, il nodo non ha ancora una chiave registrata, o è precedente alla
> versione 0.14.0. L'anteprima non ha mai una ricevuta firmata: la richiesta non è partita.

## Python, SDK OpenAI e Anthropic

L'SDK scrive il corpo da solo, quindi conviene prenderlo dalla richiesta HTTP. Una funzione sola
vede ogni risposta, anche in streaming e con un errore. Il corpo contiene il prompt:
conservalo dove conservi gli altri dati della richiesta.

```python
import os
from pathlib import Path

import openai

folder = Path("ricevute")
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
    model="<modello>", messages=[{"role": "user", "content": "Ciao!"}]
)
print(reply.choices[0].message.content)
```

Con l'SDK Anthropic cambia solo il client:

```python
import anthropic

client = anthropic.Anthropic(
    base_url="{{gateway_url}}",
    api_key=os.environ["LGW_API_KEY"],
    http_client=anthropic.DefaultHttpxClient(event_hooks={"response": [keep_receipt]}),
)
message = client.messages.create(
    model="<modello>", max_tokens=1024, messages=[{"role": "user", "content": "Ciao!"}]
)
print(message.content[0].text)
```

I client asincroni vogliono una funzione `async` e `DefaultAsyncHttpxClient`.

## JavaScript e TypeScript, SDK OpenAI e Anthropic

Qui il punto unico è `fetch`, che i due SDK accettano come opzione:

```ts
import { mkdir, writeFile } from 'node:fs/promises'
import OpenAI from 'openai'

await mkdir('ricevute', { recursive: true, mode: 0o700 })

const keepReceipt: typeof fetch = async (url, init) => {
  const response = await fetch(url, init)
  const receipt = response.headers.get('x-gateway-receipt-jws')
  if (receipt) {
    const name = `ricevute/${response.headers.get('x-gateway-request-id')}`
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
  model: '<modello>',
  messages: [{ role: 'user', content: 'Ciao!' }],
})
console.log(reply.choices[0].message.content)
```

Con l'SDK Anthropic, la stessa funzione:

```ts
import Anthropic from '@anthropic-ai/sdk'

const claude = new Anthropic({
  baseURL: '{{gateway_url}}',
  apiKey: process.env.LGW_API_KEY,
  fetch: keepReceipt,
})
const message = await claude.messages.create({
  model: '<modello>',
  max_tokens: 1024,
  messages: [{ role: 'user', content: 'Ciao!' }],
})
console.log(message.content[0].type === 'text' ? message.content[0].text : message.content[0])
```

## Con curl

`--data-binary` manda il file così com'è; `-d @file` toglierebbe gli a capo, e l'impronta
sarebbe di un altro corpo.

```bash
echo '{"model": "<modello>", "messages": [{"role": "user", "content": "Ciao!"}]}' > richiesta.json

curl -sS {{gateway_url}}/v1/chat/completions \
  -H "Authorization: Bearer $LGW_API_KEY" \
  -H 'Content-Type: application/json' \
  -D header.txt --data-binary @richiesta.json

sed -n 's/^x-gateway-receipt-jws: //Ip' header.txt | tr -d '\r' > ricevuta.jws
sed -n 's/^x-gateway-receipt-salt: //Ip' header.txt | tr -d '\r' > ricevuta.salt
```

## Verificare

Chi verifica scarica una volta l'elenco delle chiavi pubbliche, dall'indirizzo della console che
conosce già, e lo conserva. Mai da un indirizzo letto nella ricevuta: un falsario ci scriverebbe
il suo.

```bash
curl -fsS <URL-della-console>/admin/v1/receipt-keys -o chiavi.json

lgw receipt verify ricevuta.jws --keys chiavi.json \
  --issuer <URL-della-console> \
  --body richiesta.json --salt "$(cat ricevuta.salt)" \
  --require-local
```

| Opzione | Che cosa controlla |
| --- | --- |
| nessuna | Solo che la ricevuta sia autentica |
| `--issuer` | Che venga da questa installazione, carattere per carattere |
| `--body` e `--salt` | Che parli proprio di quel corpo |
| `--require-local` | Che la richiesta sia andata solo a destinazioni ospitate in casa, almeno una |

Il comando non usa la rete e non serve un'installazione. Esce con `0` se tutto torna e con `9`
se la ricevuta non è valida o una condizione non è soddisfatta; con `--json` dice quale.

### Con una libreria

Una ricevuta è un JWT firmato EdDSA, e ogni libreria JOSE ne controlla la firma. Restano a te tre
controlli, perché revoca e ritiro stanno nella chiave e non nel token:

```python
import base64, hashlib, json
from pathlib import Path

import jwt  # pip install "pyjwt[crypto]"

receipt = Path("ricevuta.jws").read_text().strip()
header = jwt.get_unverified_header(receipt)
keys = json.loads(Path("chiavi.json").read_text())["keys"]
key = next(k for k in keys if k["kid"] == header["kid"])

if header["typ"] != "lgw-receipt+jwt" or "revoked" in key:
    raise SystemExit("ricevuta non valida")
claims = jwt.decode(receipt, jwt.PyJWK(key, algorithm="EdDSA"), algorithms=["EdDSA"],
                    issuer="<URL-della-console>", options={"verify_iat": False})
if claims["iat"] > key.get("exp", claims["iat"]) + 60:
    raise SystemExit("firmata dopo il ritiro della chiave")

salt = base64.urlsafe_b64decode(Path("ricevuta.salt").read_text().strip() + "=")
digest = hashlib.sha256(salt + Path("richiesta.json").read_bytes()).digest()
same_body = base64.urlsafe_b64encode(digest).rstrip(b"=").decode() == claims["body"]["hash"]
print(same_body, claims["local"] and claims["attempts"] > 0)
```

## Che cosa non prova

- **Che la configurazione sia vera.** «In casa» vuol dire che un amministratore ha dichiarato
  così quella destinazione.
- **Che cosa ha risposto il modello.** Gli header partono prima della risposta.
- **Che non ci siano state altre richieste**, o altre strade che non passano dal gateway.

Se una chiave può essere stata copiata, un amministratore la revoca e nessuna sua ricevuta vale
più, nemmeno quelle vecchie. Una rotazione normale invece non toglie valore a niente. Per questo
conviene riscaricare l'elenco delle chiavi prima di una verifica importante.
