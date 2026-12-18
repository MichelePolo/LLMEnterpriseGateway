# ADR-0040: IP del client dietro un proxy e limiti sul login

- **Stato:** Accettato; in parte superato da [ADR-0041](0041-intestazione-dell-indirizzo-del-client.md)
  (l'intestazione da cui si legge l'indirizzo del client)
- **Data:** 2026-12-18
- **Decisori:** Michele Polo (scelta e accettazione del 2026-12-18: i proxy fidati come impostazione
  dell'Admin API)

## Contesto

`/auth/login` e `/auth/callback` non hanno limiti. Ogni avvio del login scrive una riga
nel database e può chiamare la discovery dell'emittente. Lo `state` vale una volta e scade
in 10 minuti, ma nessuno limita quante volte un indirizzo ci prova.

Per limitare per indirizzo serve l'indirizzo vero del client. Dietro un reverse proxy,
cioè quasi sempre in produzione, il piano di controllo vede solo quello del proxy. Lo
stesso indirizzo finisce nell'audit («da dove») e nelle sessioni.

L'invariante 3 ammette solo tre parametri di avvio: database, chiave master e URL pubblico.

## Decisione

**I proxy fidati sono un'impostazione dell'installazione:** `trusted_proxies`, un elenco di
reti CIDR gestito dall'admin di installazione con l'Admin API, con l'audit. È vuoto per
default. `0.0.0.0/0` e `::/0` si rifiutano: farebbero credere a qualunque client.

**L'indirizzo del client:**
- è quello della connessione, se la connessione non viene da un proxy fidato;
- se viene da un proxy fidato, si legge `Forwarded` (RFC 7239), o in mancanza
  `X-Forwarded-For`. Si va da destra a sinistra saltando gli indirizzi dei proxy fidati:
  il primo che resta è il client;
- un'intestazione assente o malformata fa valere l'indirizzo della connessione.

Lo stesso indirizzo vale per i limiti, per l'audit e per le sessioni.

**Limiti per indirizzo**, tenuti nella memoria del piano di controllo:

| Percorso | Limite |
| --- | --- |
| `POST /auth/login` | 10 al minuto |
| `GET /auth/callback` | 30 al minuto |
| `POST /setup` | 10 al minuto |

Oltre il limite la risposta è `429 rate_limited`, con `Retry-After`. Va nel log, non
nell'audit, perché sarebbe rumore. Il limite sul login vale anche come tetto alle righe
delle richieste di login.

Con più istanze del piano di controllo i limiti valgono per istanza. Oggi l'istanza è una.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Solo l'indirizzo della connessione | Dietro un proxy il limite diventa uno per tutti, e l'audit registra sempre il proxy |
| Proxy fidati come parametro di avvio | Viola l'invariante dei tre parametri di avvio |
| Limite globale o per dominio email, non per indirizzo | Chi attacca blocca il login di tutti, o di un'intera organizzazione |
| Fidarsi sempre di `X-Forwarded-For` | Qualunque client si sceglierebbe l'indirizzo, aggirando il limite e falsando l'audit |

## Conseguenze

- I tentativi di login da un indirizzo sono limitati, e l'audit registra il client vero
  anche dietro un proxy.
- Chi installa dietro un proxy deve dichiararlo: la guida d'installazione della 7.5 lo
  dice. Senza, il limite vale per il proxy intero.
- Sul PC la console la serve il control-plane senza proxy
  ([ADR-0037](0037-console-servita-dal-control-plane.md)), quindi l'elenco resta vuoto.
- Documenti da aggiornare:
  - [admin-api.md](../spec/admin-api.md) e [security.md](../security.md);
  - [open-questions.md](../open-questions.md): la domanda sui limiti del login si chiude.
