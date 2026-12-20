# ADR-0047: Caddy passa la catena degli indirizzi, decide il piano di controllo

- **Stato:** Accettato
- **Data:** 2026-12-20
- **Decisori:** Michele Polo (richiesta del 2026-12-20: correggere prima di allegare la
  guida al rilascio; accettato il 2026-12-20)

Completa l'[ADR-0041](0041-intestazione-dell-indirizzo-del-client.md) per l'installazione
dell'[ADR-0043](0043-installazione-di-produzione-con-caddy-e-slot.md), in cui Caddy sta
sempre davanti al piano di controllo. Le regole dell'ADR-0041 restano come sono.

## Contesto

Il piano di controllo ricava l'indirizzo del client per i limiti sul login, l'audit e le
sessioni ([ADR-0040](0040-ip-del-client-e-limiti-sul-login.md)). Crede alle intestazioni
solo da un proxy fidato (`trusted_proxies`), e legge solo quella che l'installazione ha
scelto (`client_address_header`, ADR-0041). `lgw install` mette Caddy, su 127.0.0.1, fra
i proxy fidati.

Scrivendo la guida d'installazione, una prova con l'immagine di Caddy dell'installazione
(2.11.9, il 2026-12-20) ha mostrato che Caddy tratta le due intestazioni in modo diverso:
- **`X-Forwarded-For`**: da un indirizzo che Caddy non considera fidato, cioè da tutti con
  la configurazione predefinita, Caddy la sostituisce con quell'indirizzo. Dietro un proxy
  aziendale, quindi, ogni client ha l'indirizzo del proxy, anche se l'installazione lo ha
  dichiarato fidato: Caddy non lo sa.
- **`Forwarded`**: Caddy la lascia passare così come arriva. Con `client_address_header`
  a `forwarded`, un client che raggiunge Caddy scrive `Forwarded: for=<qualunque>` e il
  piano di controllo, che crede a Caddy, gli crede. È proprio la scelta dell'indirizzo
  da parte del client che l'ADR-0041 voleva impedire.

I proxy fidati sono un'impostazione dell'installazione, che si cambia dalla console in
ogni momento. Il Caddyfile invece lo scrive `lgw`, solo con `install` e `upgrade`.

## Decisione

**Caddy non decide di chi fidarsi.** Mette in coda a entrambe le catene l'indirizzo di chi
si collega a lui, e il piano di controllo, che legge i proxy fidati dalle impostazioni,
applica le regole dell'ADR-0041. Nel Caddyfile:

- `trusted_proxies static 0.0.0.0/0 ::/0` fra le opzioni dei server: per Caddy ogni
  indirizzo è fidato, quindi aggiunge chi si collega in fondo a `X-Forwarded-For` invece
  di sostituirla;
- una riga `Forwarded: for=<chi si collega>` aggiunta in fondo, con l'IPv6 fra virgolette
  e parentesi quadre come vuole RFC 7239;
- `X-Forwarded-Host` e `X-Forwarded-Proto` scritte dal client vengono tolte, e Caddy mette
  le sue, come faceva prima per chi non era fidato. Oggi nessuno le legge.

La riga in fondo la scrive sempre Caddy, con l'indirizzo vero. Il piano di controllo va
da destra a sinistra e si ferma al primo indirizzo non fidato: quello che il client ha
scritto resta a sinistra, e conta solo se tutti quelli alla sua destra sono proxy fidati.
L'idea che Caddy ha del client (`{client_ip}`) non è usata da nessuna parte.

Così chi sta dietro un proxy aggiunge il proxy fra i proxy fidati dalla console o
dall'Admin API, e vale subito, con l'una o l'altra intestazione.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| `lgw` scrive nel Caddyfile anche i proxy fidati, e Caddy toglie `Forwarded` a chi non lo è | Due copie dello stesso elenco: una modifica dalla console arriva a Caddy solo quando `lgw` riscrive il file e lo riavvia. L'Admin API non sarebbe più l'unica fonte ([ADR-0006](0006-admin-api-fonte-di-verita.md)) |
| Caddy ricava il client (`client_ip_headers`) e passa solo quello | Caddy non legge la sintassi di `Forwarded`, e resta la doppia copia dell'elenco |
| Caddy toglie sempre `Forwarded` | Con `forwarded`, ogni client collegato direttamente avrebbe l'indirizzo di Caddy: un solo limite sul login per tutti |
| Togliere `forwarded` dalle scelte | Esclude i proxy che scrivono solo `Forwarded`, lo standard; e non risolve `X-Forwarded-For` dietro un proxy |

## Conseguenze

- Un client non sceglie il proprio indirizzo con nessuna delle due intestazioni, e dietro
  un proxy dichiarato fidato conta il client vero.
- Il Caddyfile non dipende dalle impostazioni: cambia solo con `lgw`. Un `upgrade` che lo
  cambia ricrea Caddy, come già faceva per ogni modifica del file.
- I test: `render.rs` controlla il Caddyfile, `access.rs` legge la catena come Caddy la
  scrive, e `install_check.py` la prova attraverso Caddy vero, da un indirizzo dell'host
  non fidato e poi fidato.
- Documenti da aggiornare: [security.md](../security.md), la pagina della guida
  [url-pubblico-e-tls.md](../install/url-pubblico-e-tls.md), le
  [domande aperte](../open-questions.md), la [specifica di `lgw`](../spec/lgw.md).
