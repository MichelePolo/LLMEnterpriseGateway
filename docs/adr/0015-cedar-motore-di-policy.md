# ADR-0015: Cedar come motore di policy

- **Stato:** Accettato
- **Data:** 2026-12-12
- **Decisori:** Michele Polo

## Contesto

Sopra i ruoli, il PDP valuta regole ABAC scritte come policy as code
([security.md](../security.md)), per esempio "questo progetto usa solo modelli locali". Le
regole si valutano a ogni richiesta sul nodo, in memoria, senza chiamate esterne
(invariante 4).

## Decisione

Il linguaggio e il motore di policy sono **Cedar** (libreria Rust `cedar-policy`, licenza
Apache 2.0), incorporato nel processo.

- L'Admin API valida ogni policy contro lo **schema Cedar** del gateway (entità: utente,
  chiave, progetto, organizzazione, modello logico; azioni: inferenza e operazioni di
  amministrazione) e rifiuta quelle non valide con `422 policy_invalid` e la diagnosi.
- Il piano di controllo inserisce nello snapshot le policy già analizzate; il nodo le valuta
  senza interpretare testo a ogni richiesta.
- Il campo `language` delle policy nell'Admin API vale `cedar`.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Rego (OPA) tramite regorus | Più diffuso, ma più difficile da validare prima del salvataggio; implementazione Rust meno completa dell'originale in Go |
| Regole predefinite compilate da form | Contraddice la policy as code prevista dagli invarianti |

## Conseguenze

- Nessun processo in più; valutazione nell'ordine dei microsecondi.
- Lo schema Cedar del gateway diventa un contratto da versionare insieme all'Admin API.
- Le funzioni sperimentali di Cedar non si usano: possono cambiare anche in una patch.
