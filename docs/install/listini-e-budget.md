# Listini e budget

**Scopo:** dare un prezzo ai modelli, perché i consumi abbiano un costo, e mettere un
budget all'organizzazione.

## Prima di cominciare

- [provider.md](provider.md) è fatto: i file `~/lgw-guida/deployment-*` contengono gli ID
  dei deployment.
- Prezzi e budget sono scelte di business, punto di sosta **H4**
  ([INSTALL.md](../../INSTALL.md)): proponi i prezzi pubblici dei provider e un budget, e
  usa solo quelli che la persona conferma.

Senza listino il gateway funziona, ma i consumi hanno costo zero e un budget non si
esaurisce mai.

## La valuta

Listini, budget e costi usano la valuta dell'organizzazione, `USD` se non si cambia. Si
cambia solo prima del primo listino o budget: dopo, il cambio è rifiutato con
`409 currency_in_use`.

```sh
. ~/lgw-guida/lgw.sh
lgw api GET "/organizations/$(cat ~/lgw-guida/org)" --field /body/settings/currency
```

Se la persona vuole un'altra valuta, per esempio `EUR`:

```sh
. ~/lgw-guida/lgw.sh
org=$(cat ~/lgw-guida/org)
lgw api PATCH "/organizations/$org" --set '/settings={"currency": "EUR"}' \
  --if-match "$(lgw api GET "/organizations/$org" --field /etag)" --field /body/settings/currency
```

## Il listino

Scrivi i prezzi confermati in `~/lgw-guida/prezzi.txt`: una riga per modello, con il nome
del modello, il prezzo di un milione di token in ingresso e quello di un milione in
uscita, nella valuta dell'organizzazione.

<!-- prova: prezzi -->
```sh
cat > ~/lgw-guida/prezzi.txt <<'EOF'
# modello            ingresso  uscita
claude-sonnet-5-5    3         15
claude-haiku-5-5     0.10      0.50
EOF
```

Poi crea il listino, in vigore da subito:

```sh
. ~/lgw-guida/lgw.sh
org=$(cat ~/lgw-guida/org)
currency=$(lgw api GET "/organizations/$org" --field /body/settings/currency)
entries=
while read -r model input output; do
  case "$model" in ''|'#'*) continue ;; esac
  deployment=$(cat ~/lgw-guida/deployment-"$(printf %s "$model" | tr '/:' '__')")
  entries="$entries${entries:+, }{\"deployment_id\": \"$deployment\", \"currency\": \"$currency\", \"input_per_mtok\": \"$input\", \"output_per_mtok\": \"$output\"}"
done < ~/lgw-guida/prezzi.txt
cat > ~/lgw-guida/listino.json <<EOF
{"name": "Listino $(date -u +%Y-%m-%d)", "effective_from": "$(date -u +%Y-%m-%dT%H:%M:%SZ)",
 "entries": [$entries]}
EOF
lgw api POST "/organizations/$org/price-lists" --body-file ~/lgw-guida/listino.json \
  --idempotency-key "listino-$(date -u +%Y-%m-%d)" --field /body/id
```

**Risultato atteso:** l'ID del listino. Un listino non si modifica: per cambiare i
prezzi se ne crea uno nuovo, che sostituisce il precedente dalla sua data. I prezzi della
cache (`cached_input_per_mtok`, `cache_write_per_mtok`) si aggiungono alle voci nello
stesso modo, quando il provider li ha.

## Il budget

Scrivi il budget confermato in `~/lgw-guida/budget.env`:

```sh
cat > ~/lgw-guida/budget.env <<'EOF'
AMOUNT="50"
PERIOD="month"
ON_EXHAUSTED="block"
EOF
```

`PERIOD` è `day`, `week` o `month`. `ON_EXHAUSTED` è `block` (le richieste si fermano con
`429` quando il budget è finito) o `alert_only` (solo un avviso).

```sh
. ~/lgw-guida/lgw.sh
. ~/lgw-guida/budget.env
org=$(cat ~/lgw-guida/org)
currency=$(lgw api GET "/organizations/$org" --field /body/settings/currency)
lgw api PUT "/organizations/$org/limits" \
  --set "/budget={\"amount\": {\"amount\": \"$AMOUNT\", \"currency\": \"$currency\"}, \"period\": \"$PERIOD\", \"on_exhausted\": \"$ON_EXHAUSTED\"}" \
  --set '/rate_limits=[]' \
  --if-match "$(lgw api GET "/organizations/$org/limits" --field /etag)" --field /status
```

**Risultato atteso:** `200`. Il budget vale per tutta l'organizzazione. Progetti e chiavi
possono avere budget e rate limit propri, mai più larghi di quelli sopra: si mettono con
`PUT .../projects/{id}/limits` e `PUT .../keys/{id}/limits`, con lo stesso corpo
([admin-api.md](../spec/admin-api.md)).

## Verifica

```sh
. ~/lgw-guida/lgw.sh
org=$(cat ~/lgw-guida/org)
lgw api GET "/organizations/$org/price-lists" --json
lgw api GET "/organizations/$org/limits" --field /body/budget
```

## Se fallisce

- `api.request_refused` con `422`: `error.details.problem` nomina il campo. Un prezzo
  va scritto con il punto decimale, senza simboli di valuta.
- Un file `deployment-...` che manca: il nome in `prezzi.txt` non è quello di un modello
  creato in [provider.md](provider.md#i-modelli).
- `412`: i limiti sono cambiati fra lettura e scrittura. Ripeti il blocco.
