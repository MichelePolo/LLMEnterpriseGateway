# Chiavi e client

**Scopo:** dare una chiave a un'applicazione, fare la prima richiesta attraverso l'URL
pubblico e collegare Claude Code o Codex.

## Prima di cominciare

- [provider.md](provider.md) è fatto: c'è almeno un modello logico.
- `~/lgw-guida/project` contiene l'ID del progetto predefinito.

Una chiave appartiene a un progetto e vale per i suoi modelli; limiti e consumi si
contano per chiave, progetto e organizzazione.

## Una chiave

Il nome dice a chi serve la chiave, per esempio `claude-code-anna` o `app-fatture`. La
chiave va in un file di `~/lgw-input/`: la persona la passa all'applicazione, tu non la
apri.

```sh
. ~/lgw-guida/lgw.sh
org=$(cat ~/lgw-guida/org)
project=$(cat ~/lgw-guida/project)
name=prima-chiave
lgw api POST "/organizations/$org/projects/$project/keys" --set "/name=\"$name\"" \
  --secret-out "/secret=$HOME/lgw-input/key-$name" \
  --idempotency-key "key-$name" --field /body/secret
```

**Risultato atteso:** `{"saved_to":".../lgw-input/key-prima-chiave"}`. La chiave si vede
una volta sola: se il file si perde, se ne crea un'altra e si revoca questa
(`POST .../keys/{id}/revoke`).

## La prima richiesta

Una chiave nuova è una nuova versione della configurazione, che arriva ai nodi in pochi
secondi. Prima aspetta che i nodi attivi l'abbiano applicata:

```sh
. ~/lgw-guida/lgw.sh
org=$(cat ~/lgw-guida/org)
for i in $(seq 1 30); do
  total=$(lgw api GET "/organizations/$org/config/propagation" --field /body/nodes_total)
  applied=$(lgw api GET "/organizations/$org/config/propagation" --field /body/nodes_applied)
  [ "$total" -ge 1 ] && [ "$applied" -eq "$total" ] && break
  sleep 1
done
echo "nodi con l'ultima configurazione: $applied su $total"
```

**Risultato atteso:** `1 su 1`. Nel minuto e mezzo dopo un aggiornamento il conto
comprende anche il nodo dello slot spento, e `2 su 2` è normale. Con `0 su 1` dopo mezzo
minuto, guarda i log del nodo:
`lgw logs gateway --lines 100`; con `0 su 0` nessun nodo chiede la configurazione, e
`lgw status` dice quale servizio non è pronto.

Poi la richiesta, attraverso Caddy e l'URL pubblico, come farà un client. La chiave passa
a `curl` da stdin; il modello è il primo di `MODELS`. Una richiesta a un fornitore remoto
ha un costo, minimo con una risposta di poche parole.

```sh
. ~/lgw-guida/lgw.sh
. ~/lgw-guida/provider.env
model=${MODELS%% *}
printf 'header = "Authorization: Bearer %s"\n' "$(cat ~/lgw-input/key-prima-chiave)" |
  curl --config - -sS -w '\nHTTP %{http_code}\n' "$LGW_URL/v1/chat/completions" \
    -H 'Content-Type: application/json' \
    -d "{\"model\": \"$model\", \"max_tokens\": 20,
         \"messages\": [{\"role\": \"user\", \"content\": \"Rispondi solo: ok\"}]}"
```

**Risultato atteso:** `HTTP 200` e un JSON con `choices[0].message.content`, la risposta
del modello. Gli errori hanno la forma di OpenAI, `{"error": {...}}`, e si riconoscono
dallo stato ([inference-api.md](../spec/inference-api.md)):

| Stato | Cosa fare |
| --- | --- |
| `401` | La chiave non è ancora arrivata ai nodi: ripeti l'attesa sopra. Se resta, il file della chiave non è quello creato sopra, o la chiave è revocata |
| `404` | Il modello non c'è: la configurazione non è ancora arrivata ai nodi, e basta riprovare dopo qualche secondo. Se resta, il nome non è quello di un modello logico ([provider.md](provider.md#i-modelli)) |
| `403` | Il modello non è consentito a questa chiave |
| `429` | Un budget o un rate limit è esaurito ([listini-e-budget.md](listini-e-budget.md)) |
| `504` con `timeout` | Il provider non ha cominciato a rispondere entro il suo tempo, 60 secondi se nessuno l'ha cambiato. Con un server in casa succede di solito quando il modello si carica a freddo: [diagnosi.md](diagnosi.md#richieste-lente) |
| `502`, `503`, altri `504` | La richiesta è arrivata al provider, che ha risposto con un errore o non ha risposto: torna alla [prova di connessione](provider.md#la-prova-di-connessione) |

## Claude Code

Sul computer della persona, non sull'host. Claude Code parla il dialetto Messages di
Anthropic e vuole un modello Claude ([clients.md](../clients.md#claude-code)):

| Variabile | Valore |
| --- | --- |
| `ANTHROPIC_BASE_URL` | L'URL pubblico, senza `/v1` |
| `ANTHROPIC_AUTH_TOKEN` | Una chiave del gateway, creata come sopra |

La persona la imposta nel suo ambiente, per esempio in `~/.claude/settings.json` sotto
`env`; la chiave non passa dalla conversazione.

## Codex

In `~/.codex/config.toml` della persona ([clients.md](../clients.md#openai-codex-cli)):

```toml
model_provider = "gateway"
model = "gpt-5.4"

[model_providers.gateway]
name = "LLM Enterprise Gateway"
base_url = "https://gateway.example.com/v1"
wire_api = "responses"
env_key = "LGW_API_KEY"
```

`base_url` è l'URL pubblico con `/v1`, `model` un modello logico, e la variabile
`LGW_API_KEY` contiene una chiave del gateway.

## Verifica

La richiesta di prova compare fra i consumi di oggi, dopo qualche secondo: i nodi
mandano gli eventi al piano di controllo in blocchi.

```sh
. ~/lgw-guida/lgw.sh
lgw api GET "/usage?organization_id=$(cat ~/lgw-guida/org)&from=$(date -u +%Y-%m-%dT00:00:00Z)" \
  --json
```

## Se fallisce

- `curl: (6)` o `(7)`: l'URL pubblico non risolve o non risponde. Controlla il DNS e il
  TLS con [url-pubblico-e-tls.md](url-pubblico-e-tls.md).
- `curl: (60)`: il certificato non è valido per quel nome. Con `acme` il primo
  certificato può richiedere un minuto: guarda i log di `caddy`.

Il gateway è pronto. Le altre pagine si aprono quando servono: [accesso.md](accesso.md),
[listini-e-budget.md](listini-e-budget.md), [aggiornamento.md](aggiornamento.md),
[backup-e-ripristino.md](backup-e-ripristino.md).
