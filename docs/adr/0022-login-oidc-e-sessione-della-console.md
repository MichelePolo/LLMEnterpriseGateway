# ADR-0022: Login OIDC e sessione della console

- **Stato:** Accettato
- **Data:** 2026-12-13
- **Decisori:** Michele Polo

## Contesto

La fase 6.3 porta il login delle persone tramite OIDC: Google per primo, ma qualunque
provider standard (Entra, Keycloak, Okta...) senza modifiche al codice. Gli identity
provider si configurano dall'Admin API, per organizzazione (invariante 3). I token di
accesso personali di [ADR-0019](0019-token-di-accesso-admin-api.md) restano per script e CI.

Servivano due scelte: come la console tiene la sessione dopo il login e come la pagina di
accesso sceglie l'identity provider. Il contratto della fase 2 immaginava un "token breve
del gateway" (JWT) emesso dall'Identity Broker; [ADR-0021](0021-accesso-console-con-token-personale.md)
rimandava il ridisegno della sessione proprio a questo momento.

## Decisione

**Sessione in un cookie opaco del piano di controllo, pagina di accesso con un pulsante per
ogni identity provider.** Scelte 1A e 2B di Michele del 2026-12-13: il pulsante
disambigua quando si aggiungeranno altri provider, per esempio Microsoft accanto a Google.

- **Flusso:** authorization code con PKCE (S256), `state` e `nonce`, tramite la libreria
  `openidconnect`. Il piano di controllo è un client confidenziale (con `client_secret`,
  cifrato con la chiave master come le credenziali dei provider). L'ID token si verifica
  per firma (chiavi JWKS del provider, ricaricate una volta se la firma non torna),
  emittente, audience, scadenza e nonce. Discovery e chiamate al provider seguono le
  regole di uscita dell'installazione e non seguono redirect.
- **Pagina di accesso:** un pulsante «Accedi con …» per ogni identity provider abilitato
  di un'organizzazione attiva, letto senza sessione da `GET /auth/identity-providers`
  (nome, tipo, nome dell'organizzazione; mai client id, emittente o domini). Il nome
  dell'organizzazione compare sotto il pulsante solo quando i provider sono di più
  organizzazioni. Senza nessun provider la pagina apre subito l'accesso con il token.
  `POST /auth/login` accetta anche un'email, con scoperta del dominio e `login_hint`, per
  i client che la preferiscono; la console non la usa.
- **Chi entra:** l'identità è la coppia (`iss`, `sub`). Servono email verificata e dominio
  ammesso sia dal provider sia dall'organizzazione. L'email serve solo a collegare
  l'identità a un utente che non ha mai fatto login OIDC (il primo admin, le persone create
  prima della 6.3) o a un invito in sospeso. Un'altra identità con la stessa email è
  rifiutata (`identity_conflict`): nessuna fusione silenziosa. Senza appartenenza, invito
  o mappatura di gruppo il login è rifiutato.
- **Sessione:** valore casuale in un cookie `lgw_session` `HttpOnly`, `Secure` (salvo
  http su loopback), `SameSite=Strict`, percorso `/admin/v1`; il piano di controllo ne
  tiene solo l'hash. Dura al massimo 12 ore, finisce dopo 2 ore senza richieste, al logout,
  alla rimozione del membro e alla disattivazione o cancellazione del provider.
- **Ambito:** una sessione vale solo nell'organizzazione dell'identity provider che l'ha
  aperta, coerente con la regola "un identity provider fa entrare solo nella sua
  organizzazione". Il ruolo di admin di installazione resta valido.
- **CSRF:** oltre a `SameSite=Strict`, ogni scrittura autenticata dal cookie deve portare
  l'header `x-gateway-csrf`, che una pagina di un altro sito non può aggiungere senza un
  preflight CORS che il piano di controllo non concede. Il login in corso è legato al
  browser da un cookie breve `lgw_login` (`SameSite=Lax`, 10 minuti) e lo `state` vale una
  volta sola.
- **Token di accesso personali:** invariati. Un token creato da una sessione ha come
  limite la scadenza massima di ADR-0019. L'incolla-token della console resta come accesso
  di emergenza e per chi non ha ancora un identity provider.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| JWT breve del gateway in memoria più refresh token in cookie | Un JWT serve quando più servizi lo verificano da soli; qui lo legge solo il piano di controllo. La revoca arriva in ritardo e il refresh richiede comunque un cookie |
| Token personale da 8 ore in `sessionStorage` dopo il login | Riuso massimo di ADR-0021, ma il token resta leggibile da JavaScript (XSS) e si mescola con i token creati a mano |
| Prima l'email, poi il provider del suo dominio | Non rivela quali organizzazioni e provider esistono, ma con più provider per lo stesso dominio (Google e Microsoft) serve comunque una scelta, e il pulsante è più chiaro. Il costo accettato è che la pagina mostra i nomi dei provider e delle organizzazioni |
| Implementare a mano discovery e verifica dei JWT | Meno dipendenze, ma è codice di sicurezza dove gli errori sono sottili; `openidconnect` copre PKCE, nonce e controlli dei claim |

## Conseguenze

- L'Admin API ha ora uno stato di sessione: tabella `sessions`, una lettura per richiesta
  dal cookie. Il piano di controllo è fuori dal percorso caldo, quindi il costo è
  irrilevante.
- La console deve essere servita dalla stessa origine dell'Admin API (in sviluppo il
  proxy di Vite, in produzione un reverse proxy o il piano di controllo stesso); l'URL
  pubblico è la base del `redirect_uri` da registrare presso il provider.
- I gruppi di Google Workspace non arrivano nell'ID token: con Google si mappa su `hd`
  (dominio) o si invita; i gruppi funzionano con provider che li mettono nel token.
- Per sviluppo e test esiste `crates/dev-oidc`, un provider OIDC finto solo su loopback.
- Aggiornati: [security.md](../security.md), [dashboard.md](../dashboard.md),
  [spec/admin-api.md](../spec/admin-api.md), [development.md](../development.md); sostituisce
  la parte di ADR-0021 sul "token breve del gateway".
