# Provider e modelli

**Scopo:** collegare un provider, remoto o in casa, e offrire i suoi modelli ai client.

## Prima di cominciare

- [primo-avvio.md](primo-avvio.md) è fatto: `~/lgw-guida/org` contiene l'ID
  dell'organizzazione.
- Hai le risposte della persona al punto di sosta **H2** ([INSTALL.md](../../INSTALL.md)):
  - il provider: un fornitore remoto (`anthropic`, `openai`, `xai`, `google`) o un server
    in casa (`vllm`, `ollama`, `lmstudio`, oppure `openai_compatible` per un altro server
    con l'API di OpenAI);
  - per un server in casa, il suo indirizzo, per esempio `http://192.168.1.20:8000`, senza
    `/v1`;
  - i modelli da offrire, con il nome che usa il provider;
  - la chiave del provider, scritta dalla persona in `~/lgw-input/<nome breve>-key`, per
    esempio `~/lgw-input/anthropic-key`. Un server in casa senza chiave non ha il file.

Ogni modello offerto passa da tre oggetti dell'Admin API: il **provider** (dove e con
quale chiave), un **deployment** (un modello di quel provider) e un **modello logico** (il
nome che i client chiedono, con la rotta verso uno o più deployment).

## Le scelte del provider

Scrivi le risposte di H2 in `~/lgw-guida/provider.env`. Senza segreti: la chiave resta nel
file della persona.

<!-- prova: provider -->
```sh
cat > ~/lgw-guida/provider.env <<'EOF'
PROVIDER="anthropic"
FAMILY="anthropic"
NAME="Anthropic"
BASE_URL=""
ON_PREMISES=""
ALLOW_HOST=""
ALLOW_PORT=""
MODELS="claude-sonnet-5-5 claude-haiku-5-5"
EOF
```

Ogni valore resta fra virgolette doppie: il file è letto dalla shell, e un valore con uno
spazio senza virgolette diventerebbe un comando.

| Variabile | Cosa contiene |
| --- | --- |
| `PROVIDER` | Un nome breve, in minuscolo: dà il nome ai file e alla chiave in `~/lgw-input/` |
| `FAMILY` | La famiglia del provider, fra quelle sopra |
| `NAME` | Il nome mostrato nella console, senza virgolette |
| `BASE_URL` | Vuoto per un fornitore remoto; l'indirizzo per un server in casa |
| `ON_PREMISES` | Solo con `openai_compatible`: `true` se il server gira in casa, `false` se lo gestisce un terzo |
| `ALLOW_HOST`, `ALLOW_PORT` | Solo se il server è in una rete privata o sull'host stesso: host e porta di `BASE_URL` ([sotto](#un-server-in-una-rete-privata)) |
| `MODELS` | I modelli da offrire, separati da spazi, come li chiama il provider |

## Un server in una rete privata

Il gateway non chiama indirizzi privati, salvo quelli ammessi dall'installazione: è la
difesa contro chi userebbe un provider per raggiungere servizi interni. Se `ALLOW_HOST` è
vuoto, salta questo passo.

Le impostazioni si sostituiscono intere: leggile, aggiungi la voce e riscrivile con
l'etag della lettura.

```sh
. ~/lgw-guida/lgw.sh
. ~/lgw-guida/provider.env
lgw api GET /installation/settings --field /body/egress_allowlist
```

Se fra le voci c'è già `ALLOW_HOST` con la sua porta, il passo è fatto. Altrimenti:

```sh
. ~/lgw-guida/lgw.sh
. ~/lgw-guida/provider.env
lgw api GET /installation/settings --field /body > ~/lgw-guida/settings.json
lgw api PUT /installation/settings --body-file ~/lgw-guida/settings.json \
  --set "/egress_allowlist/-={\"cidr_or_host\": \"$ALLOW_HOST\", \"ports\": [$ALLOW_PORT], \"note\": \"$NAME\"}" \
  --if-match "$(lgw api GET /installation/settings --field /etag)" --field /status
```

**Risultato atteso:** `200`. Un `api.request_refused` con `412` vuol dire che le
impostazioni sono cambiate fra le due letture: ripeti il blocco.

## Il provider

```sh
. ~/lgw-guida/lgw.sh
. ~/lgw-guida/provider.env
org=$(cat ~/lgw-guida/org)
set -- --set "/name=\"$NAME\"" --set "/family=\"$FAMILY\""
if [ -n "$BASE_URL" ]; then set -- "$@" --set "/base_url=\"$BASE_URL\""; fi
if [ -n "$ON_PREMISES" ]; then set -- "$@" --set "/on_premises=$ON_PREMISES"; fi
if [ -s ~/lgw-input/"$PROVIDER"-key ]; then
  set -- "$@" --secret-in "/credential=$HOME/lgw-input/$PROVIDER-key"
fi
lgw api POST "/organizations/$org/providers" "$@" \
  --idempotency-key "provider-$PROVIDER" --field /body/id > ~/lgw-guida/provider-"$PROVIDER"
cat ~/lgw-guida/provider-"$PROVIDER"
```

**Risultato atteso:** l'ID del provider. La chiave è arrivata al piano di controllo
dal file, ed è salvata cifrata: nessuna risposta la mostra.

## La prova di connessione

La prova parte da un nodo del gateway, con le regole di rete dell'installazione, e
legge i modelli che il provider offre.

```sh
. ~/lgw-guida/lgw.sh
. ~/lgw-guida/provider.env
org=$(cat ~/lgw-guida/org)
lgw api POST "/organizations/$org/providers/$(cat ~/lgw-guida/provider-"$PROVIDER")/test" \
  --field /body
```

**Risultato atteso:** `"ok":true`, con i nomi dei modelli in `models`. Controlla che ci
siano tutti quelli di `MODELS`: un nome che manca è scritto in modo diverso dal provider,
e va corretto in `provider.env` prima di andare avanti. La prova legge l'elenco dei
modelli e non ne fa girare nessuno: un modello lento a caricarsi la passa, e la prima
richiesta può scadere lo stesso ([diagnosi.md](diagnosi.md#richieste-lente)). Con
`"ok":false`, `error.code` dice perché:

| `error.code` | Cosa fare |
| --- | --- |
| `unauthorized` | La chiave è sbagliata o scaduta: la persona scrive quella giusta nello stesso file, poi `PATCH` del provider con `--secret-in "/credential=..."` |
| `egress_denied` | Il server è in una rete privata e manca la voce di [sopra](#un-server-in-una-rete-privata) |
| `unreachable`, `dns_error`, `timeout` | L'indirizzo è sbagliato, o il server non è raggiungibile dall'host: verifica `BASE_URL` con la persona |
| `tls_error` | Il server ha un certificato che l'host non riconosce: riportalo alla persona |

## I modelli

Per ogni modello di `MODELS`: un deployment con le capacità della famiglia, e un modello
logico con lo stesso nome, che i client useranno.

```sh
. ~/lgw-guida/lgw.sh
. ~/lgw-guida/provider.env
org=$(cat ~/lgw-guida/org)
provider=$(cat ~/lgw-guida/provider-"$PROVIDER")
for model in $MODELS; do
  file=~/lgw-guida/deployment-$(printf %s "$model" | tr '/:' '__')
  lgw api POST "/organizations/$org/providers/$provider/deployments" \
    --set "/name=\"$model\"" --set "/upstream_model=\"$model\"" \
    --idempotency-key "deployment-$PROVIDER-$model" --field /body/id > "$file"
  cat > ~/lgw-guida/model.json <<EOF
{"name": "$model", "route": {"strategy": "priority",
 "targets": [{"deployment_id": "$(cat "$file")", "priority": 0}]}}
EOF
  lgw api POST "/organizations/$org/models" --body-file ~/lgw-guida/model.json \
    --idempotency-key "model-$model" --field /body/name
done
```

**Risultato atteso:** il nome di ogni modello, uno per riga.

Le capacità del deployment (strumenti, immagini, ragionamento, finestra di contesto)
vengono dai valori della famiglia. Per un server in casa che serve un contesto più corto
del modello, come Ollama, la finestra si corregge nella console o con un `PATCH` del
deployment ([admin-api.md](../spec/admin-api.md)).

## Verifica

La configurazione arriva ai nodi come snapshot firmato, in pochi secondi.

```sh
. ~/lgw-guida/lgw.sh
org=$(cat ~/lgw-guida/org)
lgw api GET "/organizations/$org/models" --json
lgw api GET "/organizations/$org/config/propagation" --field /body
```

`result.body.data` elenca i modelli. La propagazione dice su quanti nodi attivi
(`nodes_total`) quanti hanno applicato l'ultima versione della configurazione
(`nodes_applied`). Attivo vuol dire che il nodo ha chiesto la configurazione negli ultimi
90 secondi. Un'installazione fatta con `lgw` registra due nodi, uno per slot, e ne tiene
acceso uno: `nodes_total` è 1. Subito dopo un aggiornamento può essere 2 per un minuto e
mezzo, finché il nodo dello slot spento esce dal conto. La configurazione è arrivata
dappertutto quando `nodes_applied` è uguale a `nodes_total`; se è minore, ripeti il blocco
dopo qualche secondo.

## Se fallisce

- `api.request_refused`: `error.details.problem` riporta il campo sbagliato e il motivo.
  `422 base_url_required` vuol dire `BASE_URL` vuoto per un server in casa;
  `422 on_premises_required` vuol dire `ON_PREMISES` vuoto con `openai_compatible`.
- Un blocco interrotto si ripete così com'è: le `--idempotency-key` fanno trovare gli
  oggetti già creati invece di farne dei doppioni.
- Per un altro provider, scrivi un altro `provider.env` e ripeti la pagina da
  [Il provider](#il-provider).

Dopo: [chiavi-e-client.md](chiavi-e-client.md).
