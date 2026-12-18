# ADR-0037: Console servita dal control-plane, con le intestazioni di sicurezza

- **Stato:** Accettato
- **Data:** 2026-12-18
- **Decisori:** Michele Polo (scelta e accettazione del 2026-12-18: la console dentro il binario del
  control-plane)

## Contesto

Oggi la console sul PC la serve Caddy, che inoltra anche `/admin` al piano di controllo;
in sviluppo la serve Vite. Nessuno dei due manda intestazioni di sicurezza: niente
Content-Security-Policy, niente protezione dall'incorporamento in altri siti.

La console tiene in memoria segreti che un attacco XSS potrebbe leggere: il token
d'accesso personale nella scheda ([ADR-0021](0021-accesso-console-con-token-personale.md))
e il token della chat ([ADR-0036](0036-chat-nella-console.md)). L'ADR-0021 chiede una
console senza script in linea, e l'ADR-0036 conta sulla CSP della 7.3. Il piano della 7.5
dice già che le immagini del control-plane servono anche la console.

Restavano aperte due domande: come si serve la console in produzione, e con quale CSP.

## Decisione

**Il control-plane serve la console dallo stesso origine dell'Admin API.** La build della
console entra nel binario con una feature di compilazione (`console`). Senza la feature il
control-plane serve solo le API, così lo sviluppo e i test Rust non richiedono npm.

**Rotte.**
- `/admin/v1/`, `/distribution/v1/` e `/healthz` restano come sono. Un percorso
  sconosciuto sotto questi prefissi riceve il `404` delle API, mai la console.
- Ogni altra richiesta `GET` riceve il file della console, se esiste. Altrimenti, per le
  rotte della console come `/chat`, riceve `index.html`.
- I file con l'hash nel nome (`/assets/`) hanno `Cache-Control: public, max-age=31536000,
  immutable`. `index.html` e gli altri file hanno `no-cache`.

**Content-Security-Policy**, su ogni risposta della console:

```
default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline';
img-src 'self' data: blob:; font-src 'self'; connect-src 'self' <origine di gateway_url>;
object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'
```

- **Script solo dai file della console.** Niente script in linea, niente `eval`. È la
  difesa che conta contro l'XSS. Il tema si applica già da un file esterno
  (`theme-init.js`).
- **Stili in linea ammessi.** Sonner, Radix, next-themes e CodeMirror inseriscono elementi
  `<style>` senza nonce, e Recharts e React scrivono stili negli attributi. Uno stile non
  esegue codice.
- **`connect-src` comprende l'origine di `gateway_url`**, perché la chat chiama il nodo.
  Si legge dall'impostazione dell'installazione, quindi un cambio vale subito. Senza URL del
  gateway resta solo `'self'`.

**Altre intestazioni**, su tutte le risposte:
- `X-Content-Type-Options: nosniff`;
- `Referrer-Policy: no-referrer`;
- `Cross-Origin-Opener-Policy: same-origin`;
- `X-Frame-Options: DENY`, per i browser che non leggono `frame-ancestors`;
- `Permissions-Policy: camera=(), microphone=(), geolocation=()`;
- `Strict-Transport-Security: max-age=31536000`, solo se l'URL pubblico è in https.

**Pulizia della console.** next-themes rende uno script in linea che React non esegue: il
lavoro lo fa già `theme-init.js`, quindi lo script esce dalla console. Un test controlla
che `index.html` non abbia script in linea.

**Installazione sul PC (`lgw-local`).** Caddy esce. Il control-plane ascolta
sull'indirizzo della console e serve tutto: l'URL pubblico resta `http://localhost:9173`,
quindi l'indirizzo di ritorno registrato in Google non cambia.

**In produzione** un reverse proxy davanti al control-plane termina il TLS e inoltra
tutto. L'indirizzo vero del client si legge solo dai proxy fidati
([ADR-0040](0040-ip-del-client-e-limiti-sul-login.md)).

**In sviluppo** Vite resta com'è, senza queste intestazioni. Le verificano i test del
control-plane.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Console in una cartella accanto al binario | Due pezzi che possono andare fuori sincrono, e un percorso da conoscere in ogni installazione |
| Server statico separato (Caddy, nginx) davanti a tutto | La CSP vivrebbe fuori dall'Admin API: `connect-src` andrebbe allineato a mano con `gateway_url` |
| Nonce per gli stili | Sonner non lo accetta, e una console statica non ha un punto dove iniettarlo per ogni richiesta senza un template |
| `default-src 'none'` con l'elenco completo | Ogni tipo dimenticato rompe la console. Lo stesso origine basta, perché la difesa che conta è su script, oggetti e incorporamento |

## Conseguenze

- Console e Admin API sono sempre della stessa versione, in un solo artefatto. Per
  compilare il control-plane con la console serve prima `npm run build`: lo fanno
  `lgw-local`, le immagini della 7.5 e un job della CI che compila con la feature.
- Uno script iniettato non parte, quindi il token d'accesso e quello della chat sono meno
  esposti. Una CSP sbagliata però rompe la console: i test del control-plane controllano le
  intestazioni, e la prova sul PC usa la console servita dal control-plane.
- Sul PC il piano di controllo cambia porta, da 9081 all'indirizzo della console.
- Documenti da aggiornare:
  - [dashboard.md](../dashboard.md), [development.md](../development.md) e
    [security.md](../security.md);
  - la guida dell'installazione locale;
  - [open-questions.md](../open-questions.md): le domande sul modo di servire la console e
    sulla CSP si chiudono.
