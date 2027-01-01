# Claude Code

Claude Code parla il dialetto Anthropic Messages. Verso i modelli Anthropic il gateway
inoltra le richieste così come arrivano (inoltro fedele): streaming, ragionamento, cache dei
prompt e strumenti funzionano come con Anthropic. Verso le altre famiglie la richiesta viene
tradotta, senza garanzie: dipende da quanto il modello sa usare gli strumenti di Claude Code.

## Configurazione

Claude Code legge due variabili d'ambiente:

| Variabile | Valore |
| --- | --- |
| `ANTHROPIC_BASE_URL` | l'URL del gateway, **senza** `/v1` |
| `ANTHROPIC_AUTH_TOKEN` | la chiave del gateway, inviata come `Authorization: Bearer` |

> [!WARNING]
> Se hai fatto il login di Claude Code con un account claude.ai, Claude Code manda il token
> di quell'account al posto della chiave del gateway. Il gateway lo rifiuta senza
> registrarlo, ma il token esce comunque dalla macchina. Usa una cartella di configurazione
> separata, senza login, con `CLAUDE_CONFIG_DIR`.

```bash
export LGW_API_KEY='<chiave del gateway>'

env -u ANTHROPIC_API_KEY \
  CLAUDE_CONFIG_DIR="$HOME/.claude-gateway" \
  ANTHROPIC_BASE_URL={{gateway_url}} \
  ANTHROPIC_AUTH_TOKEN="$LGW_API_KEY" \
  claude --model '<modello>'
```

`env -u ANTHROPIC_API_KEY` evita che una chiave Anthropic presente nell'ambiente parta
insieme a quella del gateway.

> [!TIP]
> Con il comando `lgw` di un rilascio,
> `lgw client claude-code --url {{gateway_url}} --key-file <file con la chiave>` prepara il
> comando `claude-gw`, con una cartella di configurazione sua e senza login: la tua resta
> com'è, e `/model` mostra i modelli del gateway.

## Il nome del modello

Claude Code sceglie i parametri della richiesta dal nome del modello. Con un nome che non
conosce manda i parametri dei modelli più recenti, che i modelli più vecchi rifiutano.
Conviene quindi che i modelli logici per Claude Code abbiano il nome del modello Claude che
servono (per esempio `claude-haiku-4-5`).

La scoperta dei modelli di Claude Code scarta i nomi che non contengono `claude` o
`anthropic`: un modello logico chiamato in un altro modo si usa solo indicandolo con
`--model`.

## Endpoint usati

| Endpoint | Uso |
| --- | --- |
| `POST /v1/messages` | ogni turno della conversazione, in streaming |
| `POST /v1/messages/count_tokens` | conteggio del contesto; verso modelli non Anthropic il gateway restituisce una stima |
| `GET /v1/models` | solo se la scoperta dei modelli è attiva |

All'avvio Claude Code prova anche `HEAD /api/hello`: il gateway risponde 501 e Claude Code
prosegue normalmente.

## Cosa non è supportato

Le funzioni che lasciano stato nell'account del provider, condiviso da tutti i tenant,
vengono rifiutate con `400 unsupported_feature`: `container`, `mcp_servers` e i riferimenti
a file caricati sul provider. Claude Code non le usa.
