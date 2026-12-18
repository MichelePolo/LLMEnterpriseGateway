# ADR-0041: Intestazione dell'indirizzo del client scelta dall'installazione

- **Stato:** Proposto
- **Data:** 2026-12-18
- **Decisori:** Michele Polo (da accettare)

Supera solo la scelta dell'intestazione nell'ADR-0040
([0040](0040-ip-del-client-e-limiti-sul-login.md)); proxy fidati e limiti restano validi.

## Contesto

L'[ADR-0040](0040-ip-del-client-e-limiti-sul-login.md) legge l'indirizzo del client da
`Forwarded` (RFC 7239) e, in mancanza, da `X-Forwarded-For`, ma solo per le connessioni
che arrivano da un proxy fidato.

Un proxy però di solito aggiorna una sola delle due intestazioni. nginx, Caddy, Traefik,
HAProxy e i bilanciatori dei cloud aggiungono il client a `X-Forwarded-For`, di default o
con la configurazione più comune. Un `Forwarded` scritto dal client lo lasciano passare
senza toccarlo. Mandando `Forwarded: for=203.0.113.7`, un client si sceglie quindi
l'indirizzo. Il proxy aggiunge quello vero solo a `X-Forwarded-For`, che noi non leggiamo
più. Così il limite sul login si aggira e l'audit registra un indirizzo falso.

La lettura da destra a sinistra non basta. Nell'intestazione che il proxy non tocca c'è
solo il valore del client, e il primo indirizzo non fidato è proprio quello.

Il difetto l'ha trovato la revisione di sicurezza dei contratti della 7.3, prima del
codice.

## Decisione

**L'intestazione la sceglie l'installazione:** `client_address_header`, con valore
`x-forwarded-for` (default) o `forwarded`. Sta con `trusted_proxies` fra le impostazioni
dell'installazione, gestite dall'admin di installazione con l'audit.

**Si legge solo quell'intestazione.** L'altra si ignora anche quando c'è.

Per una connessione da un proxy fidato:
- più righe della stessa intestazione valgono come un solo elenco, nell'ordine in cui
  arrivano;
- si va da destra a sinistra saltando gli indirizzi dei proxy fidati: il primo che resta
  è il client. Se sono tutti fidati, vale quello più a sinistra;
- con l'intestazione assente vale l'indirizzo della connessione;
- vale l'indirizzo della connessione anche se si incontra una voce che non è un indirizzo
  IP: un valore malformato, `unknown`, un identificatore offuscato di RFC 7239. Il caso
  va nel log.

Il default è `x-forwarded-for` perché è l'intestazione che i proxy più diffusi
aggiungono. `forwarded` serve a chi ha un proxy che scrive solo quella.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| `Forwarded`, o in mancanza `X-Forwarded-For` (ADR-0040) | Il client sceglie l'indirizzo scrivendo l'intestazione che il proxy non tocca |
| Rifiutare la richiesta se le due intestazioni non concordano | Blocca richieste legittime, per esempio quando un'applicazione scrive già una delle due. E la regola resta implicita: dipende da cosa fa il proxy |
| Solo `X-Forwarded-For` | Esclude i proxy che scrivono solo `Forwarded`, che è lo standard RFC |
| Un'intestazione per ogni proxy fidato | Più configurazione per un caso raro: una catena di proxy di solito segue una sola convenzione |

## Conseguenze

- Un client non sceglie più il proprio indirizzo scrivendo l'intestazione che il proxy
  non aggiorna.
- Chi installa dietro un proxy dichiara i proxy fidati e, se serve, l'intestazione. La
  guida d'installazione della 7.5 lo dice. Con un proxy che scrive solo `Forwarded` e il
  default lasciato com'è, l'indirizzo resta quello del proxy: il limite vale per il proxy
  intero, ma nessuno si sceglie l'indirizzo.
- Documenti da aggiornare:
  - [admin-api.md](../spec/admin-api.md) (`client_address_header` nel contratto), e
    [security.md](../security.md);
  - il [glossario](../glossary.md);
  - lo stato dell'[ADR-0040](0040-ip-del-client-e-limiti-sul-login.md) quando questo è
    accettato.
