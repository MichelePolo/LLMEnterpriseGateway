# ADR-0009: Admin di installazione sopra le organizzazioni

- **Stato:** Accettato
- **Data:** 2026-12-12
- **Decisori:** Michele Polo

## Contesto

[ADR-0004](0004-tenancy-org-progetto-chiave.md) definisce i ruoli dentro un'organizzazione,
ma non dice chi crea le organizzazioni. Senza un ruolo sopra di loro, o ogni admin di
organizzazione può crearne altre, e allora le organizzazioni non sono davvero isolate, oppure
le organizzazioni nascono solo al primo avvio o per import, e questo contraddice "tutto dalla
dashboard" ([ADR-0006](0006-admin-api-fonte-di-verita.md)).

## Decisione

Esiste un ruolo **admin di installazione** (`installation_admin`) sopra le organizzazioni.
Questo ADR completa ADR-0004 senza sostituirlo.

- Lo crea la procedura guidata del primo avvio: il primo amministratore è sia admin di
  installazione sia admin dell'organizzazione `default`.
- Crea e disattiva le organizzazioni e ne nomina gli admin.
- **Non vede i dati interni** di un'organizzazione (configurazione di dettaglio, consumi per
  chiave, audit, payload) se non ne è anche membro con un ruolo. È come il DBA del CDB, che
  amministra i PDB senza leggerne le tabelle applicative.
- Ogni sua azione finisce nell'audit dell'installazione e in quello dell'organizzazione
  toccata.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Ogni admin di organizzazione può crearne altre | Le organizzazioni non sarebbero isolate tra loro |
| Organizzazioni solo al primo avvio o per import | Rigido; contraddice ADR-0006 |
| Admin di installazione che vede tutto | Un solo account compromesso esporrebbe tutti i tenant; chi ne ha bisogno si fa nominare membro, e questo resta nell'audit |

## Conseguenze

- L'Admin API ha un livello sopra le organizzazioni: creazione delle organizzazioni e, in
  futuro, impostazioni dell'installazione ([spec/admin-api.md](../spec/admin-api.md)).
- Il token emesso dall'Identity Broker porta anche il ruolo di installazione.
- Vedi [security.md](../security.md) per la tabella dei ruoli.
