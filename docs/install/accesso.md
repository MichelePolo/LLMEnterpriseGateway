# Accesso

**Scopo:** far entrare le persone nella console con il loro account aziendale (OIDC),
invitarle o riceverle dalla directory aziendale (SCIM), toglierle quando escono, e gestire i token
di accesso personali.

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

## Quando una persona esce

Una persona che lascia l'azienda si **disattiva**, non si rimuove: se il suo gruppo è mappato in un
identity provider, una persona rimossa rientra al login successivo.

```sh
. ~/lgw-guida/lgw.sh
org=$(cat ~/lgw-guida/org)
lgw api GET "/organizations/$org/members" --json
lgw api GET "/organizations/$org/sessions" --json
```

Il primo elenco dà lo `user_id` della persona e, in `active_keys`, quante chiavi API attive ha creato
in ogni progetto; il secondo chi ha la console aperta adesso. Chiedi conferma alla persona che ti ha
dato l'incarico, poi:

```text
lgw api GET "/organizations/$org/members/<user_id>" --field /etag
lgw api PATCH "/organizations/$org/members/<user_id>" --set /active=false --if-match '<etag>' --json
```

Le sue sessioni finiscono subito, e di solito anche i suoi token personali. **Le chiavi API restano
attive:** se la persona può averne una copia, vanno ruotate o revocate, con chi gestisce le
applicazioni che le usano ([chiavi-e-client.md](chiavi-e-client.md)). Per farla rientrare:
`--set /active=true`.

Se la persona arriva dalla directory (`managed: true`), va disattivata **nella directory**. Il comando
qui sopra serve per un'uscita urgente, perché la directory può avvisare dopo molti minuti; per farla
rientrare, invece, può solo la directory.

Per chiudere solo una sessione: `lgw api DELETE "/organizations/$org/sessions/<id>" --json`. La persona
può entrare di nuovo.

## Le persone dalla directory aziendale

Facoltativo. Con SCIM 2.0 è la directory (Entra ID, Okta...) a dire chi entra, in quali gruppi sta e chi
esce. Serve comunque il login OIDC di sopra: SCIM crea i membri, non li fa entrare. Prima controlla con
la persona:

- **L'indirizzo.** La directory chiama `<URL pubblico>/scim/v2`. Se sta nel cloud, l'URL pubblico deve
  essere raggiungibile da Internet, con un certificato di una CA nota: con quello interno di Caddy non
  funziona. Basta esporre quel percorso.
- **Il dominio.** Le persone con l'email fuori dai
  [domini dell'organizzazione](#il-dominio-dellorganizzazione) sono rifiutate.
- **Un admin d'emergenza.** Almeno un admin va tenuto fuori dalle persone assegnate all'applicazione
  nella directory: se la directory si guasta, entra lui.
- **Chi c'è già.** Una persona già membro che arriva dalla directory passa sotto il suo controllo, e i
  ruoli che aveva lasciano il posto a quelli dei suoi gruppi. Per questo le associazioni si scrivono
  **prima** di avviare la directory.

```sh
. ~/lgw-guida/lgw.sh
org=$(cat ~/lgw-guida/org)
lgw api POST "/organizations/$org/directory" --set '/display_name="Directory aziendale"' \
  --set '/group_role_mappings=[{"group": "LGW Admin", "roles": ["org_admin"]}]' \
  --field /body/base_url
lgw api POST "/organizations/$org/directory/tokens" \
  --secret-out "/secret=$HOME/lgw-input/scim-token" --field /body/id
```

**Risultato atteso:** l'indirizzo da scrivere nella directory e l'ID del token. `LGW Admin` è il nome del
gruppo **nella directory**: mettici quello vero. Un'associazione può dare anche progetti:
`{"group": "LGW Dev", "projects": [{"project_id": "<id>", "role": "project_member"}]}`. Per cambiarle dopo
si usa `PATCH` con `--if-match`, o la console, in **Utenti e accessi**.

Poi la persona, nella directory:

- scrive l'indirizzo e il token, che legge da `~/lgw-input/scim-token`, e prova il collegamento. Dopo,
  quel file si cancella;
- in **Entra ID**: un'applicazione aziendale non della raccolta, poi *Provisioning*, *Automatic*; in
  `userName` deve arrivare un nome unico e in `emails[type eq "work"].value` l'email;
- in **Okta**: un'applicazione con SCIM 2.0 e *HTTP Header*, campo unico `userName`, con creazione,
  aggiornamento e disattivazione accese, e i gruppi in *Push Groups*;
- assegna all'applicazione le persone e i gruppi, e avvia.

Per vedere se la directory sta chiamando, e quali gruppi sono arrivati:

```sh
. ~/lgw-guida/lgw.sh
org=$(cat ~/lgw-guida/org)
lgw api GET "/organizations/$org/directory" --json
lgw api GET "/organizations/$org/directory/groups" --json
```

Nel primo, `last_used_at` del token è l'ultima chiamata; nel secondo, `mapped: false` segnala un gruppo
senza associazione. Entra aggiorna circa ogni 40 minuti, Okta a ogni modifica.

Il token non scade. Per cambiarlo: se ne crea un secondo, si aggiorna la directory, e si revoca il
primo con `lgw api DELETE "/organizations/$org/directory/tokens/<id>" --json`.

Se un'organizzazione resta senza admin, l'admin di installazione ne nomina uno:
`lgw api POST "/organizations/$org/administrators" --set '/email="persona@example.com"' --json`.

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
- La directory riceve `401`: il token è sbagliato o revocato. `400 invalidValue` su una persona: la sua
  email è fuori dai domini dell'organizzazione. `409 uniqueness`: email o `userName` sono già di
  un'altra persona.
- Il login nel browser torna alla pagina di accesso con un motivo: di solito l'URI di
  reindirizzamento registrato presso l'identity provider non è esattamente quello di
  sopra.
