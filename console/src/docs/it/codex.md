# Codex

Codex CLI parla il dialetto OpenAI Responses, sempre in streaming e senza stato: a ogni turno
manda tutta la cronologia. Verso i modelli OpenAI il gateway inoltra le richieste così come
arrivano, compreso il ragionamento cifrato, e la cache dei prompt funziona. Verso le altre
famiglie la richiesta viene tradotta e la risposta porta l'header `x-gateway-translated: true`.

## Configurazione

Codex legge i provider dal file `config.toml` nella sua cartella (`CODEX_HOME`, di default
`~/.codex`). Aggiungi un provider che punta al gateway:

```toml
model = "<modello>"
model_provider = "lgw"

[model_providers.lgw]
name = "LLM Enterprise Gateway"
base_url = "{{gateway_url}}/v1"
env_key = "LGW_API_KEY"
wire_api = "responses"
```

- `base_url` è l'URL del gateway **con** `/v1`;
- `env_key` è il nome della variabile d'ambiente che contiene la chiave del gateway;
- `wire_api = "responses"` è l'unico valore che Codex supporta.

> [!TIP]
> Se usi Codex anche con il login ChatGPT, tieni la configurazione del gateway in una
> cartella separata e indicala con `CODEX_HOME`.

```bash
export LGW_API_KEY='<chiave del gateway>'

env -u OPENAI_API_KEY CODEX_HOME="$HOME/.codex-gateway" codex
```

> [!NOTE]
> Con il comando `lgw` di un rilascio,
> `lgw client codex --url {{gateway_url}} --key-file <file con la chiave>` prepara il comando
> `codex-lgw`, che passa la configurazione del gateway sulla riga di comando: il tuo
> `config.toml` e il tuo login restano com'erano.

## Endpoint usati

| Endpoint | Uso |
| --- | --- |
| `POST /v1/responses` | ogni turno, in streaming |

## Cosa non è supportato

Responses funziona solo senza stato: `store: true`, `previous_response_id`, `conversation`,
`background` e `prompt` vengono rifiutati con `400 unsupported_feature`. Codex non li usa.

Con modelli che non sono OpenAI Codex avvisa che non ne conosce i metadati e usa valori di
ripiego; la qualità dipende da quanto il modello sa usare i suoi strumenti.
