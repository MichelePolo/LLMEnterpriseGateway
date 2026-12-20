# Primo avvio

**Scopo:** sapere cosa ha già fatto `install` al primo avvio, prendere gli ID di
organizzazione e progetto, e far entrare la persona nella console.

## Prima di cominciare

- [installazione.md](installazione.md) è finita con `"ok": true`.

## Cosa c'è già

Al primo avvio `install` ha:
- creato l'amministratore dell'installazione, con l'email di `--admin-email`;
- creato l'organizzazione e il progetto predefiniti;
- tenuto il token di amministrazione in `$LGW_DIR/secrets/admin-token`, che `lgw api` usa
  da solo per chiamare l'Admin API;
- messo Caddy fra i proxy fidati e l'URL pubblico come indirizzo del gateway.

Il resto si configura con l'Admin API, tramite `lgw api`
([lgw.md](../spec/lgw.md#lgw-api-e-i-segreti)). Le risposte sono nel campo `result.body`
dell'uscita `--json`; `--field` stampa un solo valore, da tenere in un file per i comandi
dopo.

## Organizzazione e progetto

```sh
. ~/lgw-guida/lgw.sh
lgw api GET /organizations --field /body/data/0/id > ~/lgw-guida/org
lgw api GET "/organizations/$(cat ~/lgw-guida/org)/projects" \
  --field /body/data/0/id > ~/lgw-guida/project
cat ~/lgw-guida/org ~/lgw-guida/project
```

**Risultato atteso:** due ID, uno per riga, come `org_...` e `prj_...`. Le pagine dopo li
rileggono da questi file.

## Entrare nella console

La console è all'URL pubblico. Si entra in due modi:
- con un identity provider OIDC, come Google o Entra ID: va configurato prima, con il
  punto di sosta H3 ([accesso.md](accesso.md));
- con un token di accesso personale, subito.

Per il secondo, crea un token per l'amministratore. Il token va in un file di
`~/lgw-input/`, dove la persona lo legge per incollarlo nella pagina di accesso: tu non lo
apri.

```sh
. ~/lgw-guida/lgw.sh
lgw api POST /me/access-tokens --set '/name="console"' --set '/expires_in_days=30' \
  --secret-out "/secret=$HOME/lgw-input/console-token" \
  --idempotency-key primo-avvio-console-token --field /body/secret
```

**Risultato atteso:** `{"saved_to":".../lgw-input/console-token"}`. Di' alla persona di
aprire l'URL pubblico, scegliere l'accesso con un token e incollare il contenuto di quel
file. Il token scade dopo 30 giorni, e si revoca dalla console o con
`DELETE /me/access-tokens/{id}`.

## Verifica

```sh
. ~/lgw-guida/lgw.sh
lgw api GET /me --field /body/email
```

Stampa l'email dell'amministratore.

## Se fallisce

- `api.request_refused` con `401`: il token di amministrazione non vale più, per esempio
  dopo un ripristino da un'altra installazione. Riporta il codice alla persona.
- `api.unavailable`: il piano di controllo non risponde. Guarda `lgw status --json` e i
  log del servizio `control-plane` ([diagnosi.md](diagnosi.md#i-log)).
- Un file di `~/lgw-guida/` vuoto: il comando che lo scrive è fallito, e il motivo è
  nell'errore che ha stampato. Ripetilo.

Dopo: [provider.md](provider.md).
