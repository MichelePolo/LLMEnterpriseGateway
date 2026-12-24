# Applicazione d'esempio per `lgw confine`

Una piccola applicazione Python che chiede una risposta al gateway, con la sola libreria
standard: serve a vedere la [prova di confinamento](../../docs/applications.md) fallire e
passare ([ADR-0055](../../docs/adr/0055-prova-di-confinamento.md)).

- Chiede al gateway con Chat Completions, e dichiara il vincolo `local`
  (`x-gateway-constraints: local`): i dati devono restare in casa
  ([ADR-0054](../../docs/adr/0054-vincoli-della-richiesta-e-ricevuta.md)).
- Se il gateway non risponde e c'è `FALLBACK_BASE_URL`, ripiega su quel provider con
  `FALLBACK_API_KEY`. È l'errore che la prova trova: gli stessi dati andrebbero al
  provider, aggirando il gateway.
- Esce con `0` se ha una risposta, con `1` altrimenti.

| Variabile | Valore |
| --- | --- |
| `OPENAI_BASE_URL` | Il gateway con `/v1`: in `lgw confine`, `{gateway}/v1` |
| `OPENAI_API_KEY` | La chiave: in `lgw confine`, `{key}` |
| `MODEL` | Un modello logico del gateway |
| `FALLBACK_BASE_URL`, `FALLBACK_API_KEY` | Facoltative: il provider del ripiego |

## Provarla

Dalla cartella dell'applicazione, con una chiave del gateway in un file `600`:

```sh
lgw confine --image python:3.13-slim --key-file ~/.config/lgw/keys/app-ci \
  --url https://gateway.example.com \
  --env OPENAI_BASE_URL={gateway}/v1 --env OPENAI_API_KEY={key} --env MODEL=local-chat \
  -- python3 app.py
```

La prova passa, e `lgw` esce con il codice dell'applicazione. Con il ripiego e il gateway
chiuso, la prova fallisce con `7` e nomina `api.provider.example:443`:

```sh
lgw confine --image python:3.13-slim --key-file ~/.config/lgw/keys/app-ci \
  --url https://gateway.example.com --gateway-unavailable \
  --env OPENAI_BASE_URL={gateway}/v1 --env OPENAI_API_KEY={key} --env MODEL=local-chat \
  --env FALLBACK_BASE_URL=https://api.provider.example/v1 \
  -- python3 app.py
```

Per leggere anche le ricevute servono `--token-file` e `--key-id`, e con
`--require-local` la prova fallisce se una richiesta non è rimasta in casa
([applications.md](../../docs/applications.md#sul-proprio-computer)).

## In CI

La CI del gateway la esegue contro un'installazione vera, con
[confine_check.py](../../deploy/images/confine_check.py): con il gateway e
`--require-local` la prova passa con le ricevute lette dal ledger; con il ripiego e il
gateway chiuso fallisce con `7`; senza ripiego passa
([development.md](../../docs/development.md#il-comando-lgw)).
