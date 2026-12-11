# ADR-0005: Logging dei payload configurabile con ereditarietà a tetto

- **Stato:** Accettato
- **Data:** 2026-12-11
- **Decisori:** Michele Polo

## Contesto

Registrare prompt e risposte aiuta debug e valutazione, ma espone dati personali e
segreti. Team diversi hanno esigenze diverse; la compliance vuole un tetto deciso in alto.

## Decisione

La politica si imposta su organizzazione, progetto e chiave. Ogni livello eredita dal
superiore e può solo restare uguale o diventare **più restrittivo**. L'impostazione
effettiva è la più restrittiva lungo la catena.

| Parametro | Valori, dal più aperto al più restrittivo | Regola di ereditarietà | Default organizzazione |
| --- | --- | --- | --- |
| Modalità | completo → campionato → solo metadati | Il figlio sceglie un valore uguale o più restrittivo | solo metadati |
| Percentuale di campionamento | 100% → 0% | Mai superiore a quella del padre | 5% (se campionato) |
| Retention dei payload | giorni | Mai più lunga di quella del padre | 30 giorni |
| Redazione PII e segreti | spenta → attiva | Se attiva nel padre, il figlio non può spegnerla | attiva |
| Blocco | libero → bloccato | Un admin di organizzazione blocca un parametro per i livelli sotto | libero |

Inoltre:

- I metadati (soggetto, modello, token, costo, latenza, esito) si registrano sempre.
- I payload stanno nel payload store separato, cifrati con una chiave per organizzazione:
  distruggere la chiave cancella tutto (crypto-shredding).
- Leggere i payload è un permesso a sé, distinto dal vedere i consumi; ogni lettura finisce
  nell'audit log.
- Il Config Distributor calcola l'impostazione effettiva per ogni chiave nello snapshot.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Interruttore globale | Troppo rigido: o tutti registrano o nessuno |
| Ereditarietà libera (il figlio può allargare) | Un progetto potrebbe aggirare la politica dell'organizzazione |

## Conseguenze

- Serve un motore di redazione nella pipeline di filtri prima della scrittura.
- La gestione delle chiavi per organizzazione entra nel Secret Vault Port.
- Vedi [security.md](../security.md) e [observability.md](../observability.md).
