# Accesso

**Scopo:** far entrare le persone nella console con il loro account aziendale (OIDC),
invitarle, e gestire i token di accesso personali.

## Prima di cominciare

- [primo-avvio.md](primo-avvio.md) è fatto.
- Il login OIDC è facoltativo: senza, si entra con un token personale
  ([primo-avvio.md](primo-avvio.md#entrare-nella-console)).
- Per il login OIDC servono le risposte della persona al punto di sosta **H3**
  ([INSTALL.md](../../INSTALL.md)). La persona registra un client presso il suo identity
  provider (Google Workspace, Entra ID, Keycloak, Okta...):
  - tipo applicazione web;
  - URI di reindirizzamento: l'URL pubblico seguito da `/admin/v1/auth/callback`, per
    esempio `https://gateway.example.com/admin/v1/auth/callback`;
  - poi ti dice l'ID del client e il dominio email delle persone, e scrive il segreto del
    client in `~/lgw-input/oidc-client-secret`.

## Le scelte del login

```sh
cat > ~/lgw-guida/accesso.env <<'EOF'
KIND="google"
DISPLAY_NAME="Google"
ISSUER=""
CLIENT_ID="1234567890-abc.apps.googleusercontent.com"
DOMAIN="example.com"
EOF
```

| Variabile | Cosa contiene |
| --- | --- |
| `KIND` | `google` per Google, `oidc` per ogni altro identity provider |
| `DISPLAY_NAME` | Il nome sul pulsante «Accedi con ...» |
| `ISSUER` | Solo con `oidc`: l'issuer, per esempio `https://login.microsoftonline.com/<tenant>/v2.0` per Entra ID |
| `CLIENT_ID` | L'ID del client, che non è un segreto |
| `DOMAIN` | Il dominio email delle persone, in minuscolo |

## Il dominio dell'organizzazione

Un identity provider fa entrare solo email dei domini dell'organizzazione. Il dominio si
assegna una volta, con l'etag dell'organizzazione.

```sh
. ~/lgw-guida/lgw.sh
. ~/lgw-guida/accesso.env
org=$(cat ~/lgw-guida/org)
lgw api PUT "/organizations/$org/email-domains" \
  --set "/allowed_email_domains=[\"$DOMAIN\"]" \
  --if-match "$(lgw api GET "/organizations/$org" --field /etag)" --field /status
```

**Risultato atteso:** `200`. Con `409 domain_claimed` il dominio appartiene già a
un'altra organizzazione dell'installazione: riportalo alla persona.

## L'identity provider

```sh
. ~/lgw-guida/lgw.sh
. ~/lgw-guida/accesso.env
org=$(cat ~/lgw-guida/org)
set -- --set "/kind=\"$KIND\"" --set "/display_name=\"$DISPLAY_NAME\"" \
  --set "/client_id=\"$CLIENT_ID\"" --set "/allowed_email_domains=[\"$DOMAIN\"]"
if [ -n "$ISSUER" ]; then set -- "$@" --set "/issuer=\"$ISSUER\""; fi
lgw api POST "/organizations/$org/identity-providers" "$@" \
  --secret-in "/client_secret=$HOME/lgw-input/oidc-client-secret" \
  --idempotency-key "idp-$KIND-$DOMAIN" --field /body/id
```

**Risultato atteso:** l'ID dell'identity provider. Da questo momento la pagina di accesso della
console mostra il pulsante «Accedi con» e il nome scelto.

L'amministratore entra con la sua email, quella di `--admin-email`. Le altre persone
entrano solo se invitate.

## Invitare una persona

```sh
. ~/lgw-guida/lgw.sh
org=$(cat ~/lgw-guida/org)
email=persona@example.com
lgw api POST "/organizations/$org/invitations" --set "/email=\"$email\"" \
  --idempotency-key "invito-$email" --field /body/id
```

Senza ruoli la persona entra come membro. Per farne un'amministratrice
dell'organizzazione aggiungi `--set '/roles=["org_admin"]'`. Per darle un progetto,
aggiungi `--set "/projects=[{\"project_id\": \"$(cat ~/lgw-guida/project)\", \"role\": \"project_admin\"}]"`.
I ruoli di progetto sono `project_admin`, `project_member` e `project_viewer`. L'invito
scade dopo 14 giorni, e vale al primo login con quell'email.

## I token personali

Ogni persona può creare i suoi token dalla console, o con `POST /me/access-tokens`
([primo-avvio.md](primo-avvio.md#entrare-nella-console)). Quelli dell'amministratore si
elencano e si revocano così:

```sh
. ~/lgw-guida/lgw.sh
lgw api GET /me/access-tokens --json
```

Per revocarne uno: `lgw api DELETE /me/access-tokens/<id> --json`. Non revocare quello
che `lgw` usa, il token di amministrazione in `$LGW_DIR/secrets/admin-token`: senza,
`lgw api` non funziona più.

## Verifica

```sh
. ~/lgw-guida/lgw.sh
lgw api GET /auth/identity-providers --json
```

`result.body` elenca gli identity provider della pagina di accesso. Il login vero lo prova
la persona dal browser.

## Se fallisce

- `422 domain_not_allowed`: manca il passo [Il dominio dell'organizzazione](#il-dominio-dellorganizzazione).
- `422` su `/issuer`, o un errore di rete: l'issuer è sbagliato, o non raggiungibile
  dall'host.
- Il login nel browser torna alla pagina di accesso con un motivo: di solito l'URI di
  reindirizzamento registrato presso l'identity provider non è esattamente quello di
  sopra.
