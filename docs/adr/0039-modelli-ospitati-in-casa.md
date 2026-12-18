# ADR-0039: Modelli ospitati in casa, dal provider e dal deployment

- **Stato:** Accettato
- **Data:** 2026-12-18
- **Decisori:** Michele Polo (scelta e accettazione del 2026-12-18: un attributo del provider più un flag
  del deployment)

## Contesto

Le policy Cedar distinguono i modelli ospitati in casa con `resource.local`: per esempio
«i dati sensibili solo verso modelli locali». Oggi `local` dipende dalla famiglia del
provider: `ollama`, `vllm`, `lmstudio` e `openai_compatible` sono locali, le altre no. Così
sbaglia in due casi:

- **`openai_compatible`** può puntare a un servizio esterno, per esempio un fornitore che
  espone l'API di OpenAI. Conta come locale lo stesso.
- **I modelli `:cloud` di Ollama** girano su ollama.com, anche se il server Ollama è in
  casa. La prova di connessione li riconosce (`remote_host`), ma la policy non lo sa.

Una policy che si fida di `local` può quindi mandare dati sensibili fuori.

## Decisione

**Provider: `on_premises`.** Un booleano impostato dall'admin dice se il server del
provider è ospitato in casa.

| Famiglia | `on_premises` |
| --- | --- |
| `anthropic`, `openai`, `google`, `xai` | Sempre falso; un `true` riceve `422` |
| `ollama`, `vllm`, `lmstudio` | Vero per default, modificabile: un server gestito da terzi si segna falso |
| `openai_compatible` | Obbligatorio alla creazione, senza default, perché può essere l'uno o l'altro |

**Deployment: `remote_execution`.** Un booleano, falso per default. Vero vuol dire che il
modello gira fuori anche se il provider è in casa, come i modelli `:cloud` di Ollama.

La console lo accende da sola quando un deployment nasce dall'elenco della prova di
connessione e il modello ha `remote_host`. L'admin lo può cambiare.

**Regola di `resource.local`:**

```
local = provider.on_premises && !deployment.remote_execution
```

Un deployment può solo togliere la qualifica di locale, mai darla a un provider esterno.

**Dove passa.**
- **Database.** I provider esistenti ricevono `on_premises` dalla regola di oggi, quindi
  vero per le quattro famiglie in casa, `openai_compatible` compreso: nessuna policy cambia
  comportamento alla migrazione. I deployment esistenti ricevono `remote_execution` falso.
- **Admin API.** Si leggono e si scrivono come gli altri campi, con l'audit delle modifiche
  di provider e deployment.
- **Snapshot.** Porta i due campi. Uno snapshot che non li ha vale la regola per famiglia
  di oggi.
- **Nodo e simulatore delle policy.** Calcolano `local` con la stessa regola.
- **Schema Cedar.** L'attributo resta `local`; cambia solo il commento che lo spiega.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Solo un attributo del provider | Per i modelli `:cloud` servirebbe un secondo provider Ollama segnato come esterno, che punta allo stesso server |
| Solo un attributo del deployment | Più preciso, ma l'admin lo dovrebbe dire a ogni deployment, anche quando tutto il provider è in casa o tutto fuori |
| Dedurlo dalla rete (un indirizzo privato vuol dire locale) | La posizione del server non dice dove gira il modello: un modello `:cloud` passa da un Ollama in casa |

## Conseguenze

- Le policy su `resource.local` diventano affidabili per `openai_compatible` e per Ollama.
- Un `openai_compatible` esistente verso un servizio esterno resta locale finché l'admin
  non lo corregge. La prova sul PC e le note del rilascio lo segnalano.
- La console mostra i due campi nei moduli di provider e deployment.
- Documenti da aggiornare:
  - lo schema Cedar (`spec/cedar/gateway.cedarschema`) e [admin-api.md](../spec/admin-api.md);
  - [configuration.md](../spec/configuration.md), per lo snapshot;
  - [dashboard.md](../dashboard.md);
  - [open-questions.md](../open-questions.md): la domanda su `openai_compatible` e sui modelli
    `:cloud` si chiude.
