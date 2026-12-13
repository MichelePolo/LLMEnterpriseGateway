# ADR-0021: Accesso alla console con il token di accesso personale

- **Stato:** Accettato; in parte superato da [ADR-0022](0022-login-oidc-e-sessione-della-console.md)
  (la sessione dopo il login OIDC è un cookie `HttpOnly`, non il «token breve del gateway»)
- **Data:** 2026-12-13
- **Decisori:** Michele Polo (accettato il 2026-12-13; l'incolla-token resta nella pagina di
  accesso come alternativa, aperta da subito finché non c'è un identity provider)

## Contesto

La console (fase 6.2) arriva prima del login OIDC (fase 6.3). L'Admin API oggi accetta solo
i token di accesso personali di [ADR-0019](0019-token-di-accesso-admin-api.md). Serviva
decidere come la console autentica chi la usa in questo intervallo, senza introdurre un
meccanismo da buttare al passo 3 e senza configurazione fuori dall'Admin API (invariante 3).
Michele ha scelto di usare i token di accesso personali (opzione A, 2026-12-13); restavano
da fissare dove il browser li conserva e come si comporta la sessione.

## Decisione

- **Si entra incollando un token di accesso personale** (`lgw_adm_...`). La console lo
  verifica con `GET /me` prima di tenerlo; identità, ruoli e organizzazioni si rileggono
  sempre da `/me`, mai dal browser.
- **Il primo token nasce dalla procedura guidata**: la risposta del setup lo mostra una
  volta sola, l'utente conferma di averlo salvato e la console entra con quello.
- **Conservazione:** per default in `sessionStorage`, quindi solo nella scheda e fino alla
  sua chiusura. Solo se l'utente sceglie "Ricorda su questo dispositivo" va in
  `localStorage`. Nessun cookie: l'Admin API resta senza stato di sessione lato server e
  senza superficie CSRF.
- **Fine della sessione:** un `401` dell'Admin API con il token conservato lo cancella e
  riporta alla pagina di accesso. "Esci" lo cancella dal browser ma non lo revoca; la
  pagina Account permette di revocarlo, o di revocarli tutti.
- **Con l'OIDC (6.3)** il login passa al flusso dell'Identity Broker e il token breve del
  gateway prende il posto di questo meccanismo; l'incolla-token resta come accesso di
  emergenza dell'admin di installazione, coerente con ADR-0019.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Token sempre in `localStorage` | Resta sul disco anche quando non serve: un furto del dispositivo o un'estensione malevola lo trovano più facilmente |
| Token solo in memoria | Si perde a ogni ricarica della pagina: troppo scomodo anche per lo sviluppo |
| Cookie `HttpOnly` emesso dal piano di controllo | Più sicuro contro l'XSS, ma introduce sessioni e protezione CSRF nell'Admin API proprio prima che l'OIDC le ridisegni |

## Conseguenze

- Un XSS nella console potrebbe leggere il token: la console non usa HTML grezzo né script
  in linea, e la Content-Security-Policy rigida resta un requisito del deploy
  ([open-questions.md](../open-questions.md#dashboard)).
- Il token vale quanto la persona fino alla scadenza: scadenza obbligatoria, revoca
  immediata e audit di ADR-0019 si applicano anche all'uso dalla console.
- Da aggiornare con la 6.3: [dashboard.md](../dashboard.md), [security.md](../security.md).
