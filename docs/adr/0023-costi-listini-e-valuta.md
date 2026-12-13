# ADR-0023: Costi dai listini, una valuta per organizzazione, calcolo sul nodo

- **Stato:** Accettato
- **Data:** 2026-12-13
- **Decisori:** Michele Polo

## Contesto

Budget, chargeback e pagina Consumi hanno bisogno del costo di ogni richiesta. I prezzi
cambiano nel tempo e vanno applicati al momento della richiesta, non a quello della
lettura; i budget (fase 6.4b) devono conoscere il costo sul nodo, senza chiedere al piano di
controllo (invarianti 4 e 5). I provider fatturano in valute diverse e i contratti interni
possono usare un'altra valuta ancora.

## Decisione

**Il costo lo calcola il metering del nodo con i listini dello snapshot, in un'unica valuta
per organizzazione.**

- Ogni organizzazione ha una valuta ISO 4217 (`settings.currency`, predefinita `USD`).
  Listini e budget devono usarla; non si cambia più dopo il primo listino
  (`409 currency_in_use`). Niente tassi di cambio.
- Un listino non si modifica: un prezzo nuovo è un listino nuovo con `effective_from`
  successivo. Per ogni deployment vale la voce del listino più recente già in vigore, quindi
  un listino può contenere solo i deployment il cui prezzo cambia.
- Lo snapshot porta, per deployment, la voce in vigore e quelle future: il nodo sceglie
  all'ammissione della richiesta, senza attendere un nuovo snapshot.
- Prezzi per milione di token di input, input letto dalla cache, input scritto in cache e
  output (ragionamento compreso), più un prezzo per richiesta. Senza prezzo della cache vale
  quello dell'input.
- Importi come decimali in stringa, al massimo dieci cifre decimali; nel nodo interi in
  unità da 10^-10, nel ledger `NUMERIC(24, 10)`. Mai virgola mobile.
- L'evento di consumo porta `cost` con importo, valuta e listino; senza prezzo il ledger
  registra costo zero.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Costo calcolato dal piano di controllo all'ingestione | I budget sul nodo non lo conoscerebbero; un ritardo di consegna sposterebbe il listino applicato |
| Più valute con tassi di cambio | Serve una fonte dei tassi e una data di cambio per evento; nessuna esigenza oggi |
| Listini modificabili | Un costo passato non sarebbe più riproducibile dal listino che lo ha prodotto |

## Conseguenze

- Il costo di una richiesta è riproducibile dal suo `price_list_id`.
- Cambiare valuta richiede una nuova organizzazione o, più avanti, una procedura esplicita.
- Snapshot 0.3 ([spec/configuration.md](../spec/configuration.md#snapshot)), evento di
  consumo 0.1.1 ([observability.md](../observability.md#eventi-di-consumo)).
