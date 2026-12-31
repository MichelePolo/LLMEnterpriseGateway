# Guardrail

**Scopo:** mettere regole sul contenuto di richieste e risposte: segnalare un dato personale,
tenerlo sui modelli in casa, bloccare un segreto o uno strumento.

## Prima di cominciare

- [chiavi-e-client.md](chiavi-e-client.md) è fatto: c'è una chiave e il gateway risponde.
- Quali regole mettere è una scelta di business, punto di sosta **H4**
  ([INSTALL.md](../../INSTALL.md)): proponi, e usa solo quelle che la persona conferma.

Senza regole il gateway non guarda il contenuto. Le regole valgono insieme su organizzazione,
progetto e chiave: un livello può solo aggiungerne. Tutti i controlli e i loro limiti sono in
[guardrails.md](../spec/guardrails.md).

## Le regole

Comincia con `flag`, che registra e lascia passare, e passa a `block` o `local` dopo aver visto
che cosa scatta. `email` e `phone` scattano quasi sempre con le CLI di coding. Questo esempio
blocca le chiavi e segnala IBAN e carte:

```sh
cat > ~/lgw-guida/guardrail.json <<'EOF'
{"rules": [
  {"name": "segreti", "on": ["request"], "action": "block",
   "check": {"type": "detectors", "detectors": ["secret"]}},
  {"name": "iban-e-carte", "on": ["request", "response"], "action": "flag",
   "check": {"type": "detectors", "detectors": ["iban", "card"]}}
]}
EOF
```

Il nome di una regola lo legge chi riceve l'errore: niente dati riservati. `local` tiene la
richiesta sui modelli in casa, e se il modello logico non ne ha la rifiuta.

```sh
. ~/lgw-guida/lgw.sh
org=$(cat ~/lgw-guida/org)
lgw api PUT "/organizations/$org/guardrails" --body-file ~/lgw-guida/guardrail.json \
  --if-match "$(lgw api GET "/organizations/$org/guardrails" --field /etag)" --field /status
```

**Risultato atteso:** `200`. La scrittura sostituisce tutte le regole del livello: un elenco
vuoto le toglie. Per un progetto o una chiave il percorso è `.../projects/{id}/guardrails` o
`.../keys/{id}/guardrails`, con lo stesso corpo.

## Verifica

La configurazione arriva ai nodi in pochi secondi. Poi una richiesta con la prima riga di una
chiave privata si ferma sul nodo, e nessun fornitore la riceve:

```sh
. ~/lgw-guida/lgw.sh
. ~/lgw-guida/provider.env
model=${MODELS%% *}
org=$(cat ~/lgw-guida/org)
for i in $(seq 1 30); do
  total=$(lgw api GET "/organizations/$org/config/propagation" --field /body/nodes_total)
  applied=$(lgw api GET "/organizations/$org/config/propagation" --field /body/nodes_applied)
  [ "$total" -ge 1 ] && [ "$applied" -eq "$total" ] && break
  sleep 1
done
printf 'header = "Authorization: Bearer %s"\n' "$(cat ~/lgw-input/key-prima-chiave)" |
  curl --config - -sS -w '\nHTTP %{http_code}\n' "$LGW_URL/v1/chat/completions" \
    -H 'Content-Type: application/json' \
    -d "{\"model\": \"$model\", \"max_tokens\": 20,
         \"messages\": [{\"role\": \"user\", \"content\": \"-----BEGIN PRIVATE KEY-----\"}]}"
```

**Risultato atteso:** `HTTP 400` e il codice `guardrail_blocked`, con il nome della regola
(`org/segreti`) e mai il testo.

L'anteprima dice che cosa farebbero le regole senza chiamare nessuno, quindi senza costo:

```sh
. ~/lgw-guida/lgw.sh
. ~/lgw-guida/provider.env
model=${MODELS%% *}
printf 'header = "Authorization: Bearer %s"\n' "$(cat ~/lgw-input/key-prima-chiave)" |
  curl --config - -sS "$LGW_URL/v1/chat/completions" \
    -H 'Content-Type: application/json' -H 'x-gateway-dry-run: ?1' \
    -d "{\"model\": \"$model\", \"max_tokens\": 20,
         \"messages\": [{\"role\": \"user\", \"content\": \"IT60X0542811101000000123456\"}]}"
```

**Risultato atteso:** il piano, con `iban-e-carte` in `guardrails.matches`. Le regole scattate
sulle richieste vere si vedono nella console, alla pagina Osservabilità.

## Se fallisce

- `422 guardrail_invalid`: `error.details.problem` nomina la regola e il campo. Un'espressione
  regolare usa la sintassi della crate `regex` di Rust, senza backreference né lookaround, e
  non può trovare il testo vuoto.
- `412`: le regole sono cambiate fra lettura e scrittura. Ripeti il blocco.
- `HTTP 200` invece di `400`: la configurazione non è ancora arrivata ai nodi. Ripeti la
  verifica.
- Una conversazione resta bloccata: il client rimanda tutta la storia, testo vietato compreso.
  Si apre una sessione nuova.
