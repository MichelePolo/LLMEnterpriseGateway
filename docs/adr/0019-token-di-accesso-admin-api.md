# ADR-0019: Token di accesso all'Admin API

- **Stato:** Accettato
- **Data:** 2026-12-13
- **Decisori:** Michele Polo (accettato il 2026-12-13, già in uso dalla fase 6.1)

## Contesto

L'Admin API prevede un solo modo di autenticarsi: il token breve che l'Identity Broker
rilascia dopo il login OIDC. Il piano di controllo minimo (fase 6.1) arriva prima del login
OIDC (fase 6.3), e serve comunque un modo di usare l'Admin API senza un browser: script, CI,
strumenti di infrastruttura come codice. Un token fisso in una variabile d'ambiente
violerebbe l'invariante 3 (nessuna configurazione fuori dall'Admin API).

## Decisione

L'Admin API accetta, oltre al token OIDC, **token di accesso personali**, legati a un utente
e con i suoi stessi permessi, mai di più.

- Formato `lgw_adm_<segreto casuale>`; il piano di controllo ne conserva solo l'hash SHA-256
  e mostra prefisso e ultime quattro cifre, come per le chiavi del gateway.
- Si creano e revocano dall'Admin API (`/me/access-tokens`); il segreto si vede una volta
  sola, alla creazione. Scadenza obbligatoria, al massimo 365 giorni (default 90).
- Un token creato autenticandosi con un altro token personale **non può scadere dopo di
  lui**: un token non può allungarsi la vita da solo creando successori. Con l'OIDC il
  limite resta la scadenza massima. Un'operazione revoca in un colpo tutti i token
  dell'utente.
- Il setup iniziale crea l'amministratore di installazione e gli rilascia il **primo token**
  nella risposta. Configurare l'identity provider nel setup diventa facoltativo finché
  il login OIDC non esiste.
- Ogni uso aggiorna `last_used_at`; creazione, revoca e uso da un indirizzo nuovo vanno
  nell'audit.
- Un'organizzazione potrà vietarli ai propri membri (impostazione da aggiungere con
  l'OIDC); quelli dell'admin di installazione restano sempre possibili, come accesso di
  emergenza se l'identity provider non risponde.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Anticipare il login OIDC alla fase 6.1 | Il passo diventa molto più grande e serve un client OAuth configurato prima di poter provare qualunque cosa |
| Token fisso letto da una variabile d'ambiente, solo in sviluppo | Configurazione fuori dall'Admin API e codice da buttare al passo 3 |
| Account di servizio senza utente | Utili, ma introducono un nuovo tipo di identità e di permessi: si valuteranno dopo l'RBAC |

## Conseguenze

- Script e CI usano l'Admin API dal primo giorno, con lo stesso modello di permessi.
- Un token rubato vale quanto la sessione dell'utente fino alla scadenza: scadenza
  obbligatoria, revoca immediata (lo snapshot non c'entra, li verifica il piano di
  controllo) e audit sugli usi.
- Da aggiornare: `spec/openapi/admin.yaml` (schema di sicurezza `accessToken`, risorse
  `/me/access-tokens`, setup), [security.md](../security.md), [spec/admin-api.md](../spec/admin-api.md).
