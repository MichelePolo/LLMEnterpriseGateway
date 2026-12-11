# ADR-0006: Admin API unica fonte di verità, tutto dalla dashboard

- **Stato:** Accettato
- **Data:** 2026-12-11
- **Decisori:** Michele Polo

## Contesto

Molti gateway si configurano con file YAML, variabili d'ambiente e console di terze parti.
Questo rende difficile l'audit, obbliga a riavvii e richiede competenze sistemistiche per
operazioni quotidiane come aggiungere un provider.

## Decisione

Il prodotto si configura al 100% dalla dashboard web: nessun file YAML da editare, nessuna
console di terze parti, nessun riavvio.

- L'**Admin API** è l'unica fonte di verità e l'unica porta per cambiare lo stato.
- La **dashboard React** è un client puro dell'Admin API; le stesse API servono per
  automazioni ed export/import.
- Ogni modifica crea una nuova versione, finisce nell'audit log e arriva ai nodi tramite
  snapshot in pochi secondi.
- **Fuori dalla dashboard** restano solo tre parametri di avvio: indirizzo del database,
  chiave di cifratura master, URL pubblico.
- **Primo avvio:** procedura guidata protetta da un token monouso stampato nei log, che crea
  il primo amministratore e configura il login Google.
- Bifrost non è mai visibile all'utente: la sua configurazione è generata dal nostro
  catalogo.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Configurazione da file (GitOps puro) | Non adatta agli utenti target; resta possibile tramite export/import |
| Dashboard più file per le opzioni avanzate | Due fonti di verità, conflitti e drift |

## Conseguenze

- Ogni funzione configurabile richiede prima l'endpoint Admin API, poi la schermata.
- Export/import, diff e rollback tra versioni diventano requisiti dell'Admin API.
- Vedi [dashboard.md](../dashboard.md), [spec/admin-api.md](../spec/admin-api.md),
  [spec/configuration.md](../spec/configuration.md).
