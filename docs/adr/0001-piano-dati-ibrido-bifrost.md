# ADR-0001: Piano dati ibrido con Bifrost incapsulato

- **Stato:** Accettato
- **Data:** 2026-12-11
- **Decisori:** Michele Polo

## Contesto

Scrivere da zero adattatori, routing e streaming per decine di provider è molto lavoro e
richiede manutenzione continua. I proxy open source (Bifrost, LiteLLM) lo fanno già, ma
legarsi a uno di essi come nucleo porterebbe il suo formato, i suoi limiti free/enterprise
e il suo modello di configurazione dentro il prodotto.

## Decisione

Il piano dati è composto. **Nostri:** Inference API, policy enforcement, metering, quote e
modello canonico. **Bifrost** (Apache 2.0, Go) fa da motore solo per adattatori verso i
provider, routing a basso livello e streaming, come implementazione della SPI
`ProviderAdapter`. Identità, RBAC, SSO e console restano interamente nostri.

Regole vincolanti per mantenere Bifrost sostituibile:

1. Il modello canonico è nostro e versionato; Bifrost non è mai il formato di riferimento.
2. Nessun componente parla direttamente con Bifrost: solo l'adattatore che lo incapsula.
3. Token, costi e quote si calcolano nel nostro metering, mai dalle statistiche del proxy.
4. La configurazione di Bifrost è generata dal nostro catalogo, mai editata a mano; la sua
   interfaccia e la sua API di gestione non sono esposte.
5. Una suite di conformità sulla SPI verifica ogni adattatore; chi la supera può sostituire
   Bifrost.
6. La migrazione può avvenire un provider alla volta (strangler fig): il router sceglie
   l'adattatore per ogni deployment.

LiteLLM resta un possibile secondo adattatore per provider che Bifrost non copre.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| LiteLLM come nucleo | Python sul percorso caldo, funzioni enterprise (SSO, RBAC) a pagamento, formato non nostro |
| Solo implementazione nostra | Tempo di arrivo lungo per coprire tutti i provider; si può raggiungere dopo, adattatore per adattatore |
| Bifrost come nucleo esposto | Lock-in sul suo formato e sulla sua console |

## Conseguenze

- Copertura ampia di provider dal primo rilascio.
- Serve mantenere la traduzione canonico ↔ formato Bifrost e la generazione della sua
  configurazione.
- La suite di conformità della SPI diventa un artefatto di primo livello.
- Vedi [spec/spi.md](../spec/spi.md), [spec/canonical-model.md](../spec/canonical-model.md).
