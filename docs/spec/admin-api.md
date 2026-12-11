# Specifica: Admin API

**Stato: da specificare.** Deliverable: `spec/openapi/admin.yaml` (da creare), da cui si
genera il client TypeScript della console.

L'Admin API è l'unica porta per cambiare lo stato del sistema
([ADR-0006](../adr/0006-admin-api-fonte-di-verita.md)). La console la usa come qualunque
altro client.

## Principi

- REST su risorse, JSON, versionata nel percorso (`/admin/v1/...`).
- Ogni risorsa appartiene a un tenant; i percorsi riflettono la gerarchia
  ([ADR-0004](../adr/0004-tenancy-org-progetto-chiave.md)).
- Ogni scrittura produce una nuova versione della configurazione e una voce di audit.
- Concorrenza ottimistica con `ETag` / `If-Match`.
- Autenticazione con token del gateway emesso dall'Identity Broker; autorizzazione
  valutata dal PDP.
- Paginazione a cursore, filtri espliciti, nessuna query libera.

## Risorse (prima bozza)

| Risorsa | Percorso indicativo | Ruolo minimo in scrittura |
| --- | --- | --- |
| Organizzazioni | `/admin/v1/organizations` | Super admin (da definire) |
| Progetti | `/admin/v1/organizations/{org}/projects` | Admin di organizzazione |
| Chiavi | `.../projects/{project}/keys` | Admin di progetto |
| Utenti e membership | `/admin/v1/organizations/{org}/members` | Admin di organizzazione |
| Inviti | `/admin/v1/organizations/{org}/invitations` | Admin di organizzazione |
| Identity provider | `/admin/v1/organizations/{org}/identity-providers` | Admin di organizzazione |
| Provider ed endpoint | `/admin/v1/organizations/{org}/providers` | Admin di organizzazione |
| Deployment | `.../providers/{provider}/deployments` | Admin di organizzazione |
| Modelli logici e rotte | `/admin/v1/organizations/{org}/models` | Admin di organizzazione |
| Listini prezzi | `/admin/v1/organizations/{org}/pricing` | Admin di organizzazione |
| Budget e rate limit | sotto org, progetto, chiave | Admin del livello |
| Politica di logging | sotto org, progetto, chiave | Admin del livello |
| Policy di accesso | `/admin/v1/organizations/{org}/policies` | Admin di organizzazione |
| Versioni di configurazione | `/admin/v1/config/versions` | Lettura: admin; rollback: admin di organizzazione |
| Export / import | `/admin/v1/config/export`, `/import` | Admin di organizzazione |
| Audit | `/admin/v1/audit-events` | Solo lettura: admin, auditor |
| Consumi | `/admin/v1/usage` | Solo lettura, sul proprio perimetro |
| Payload | `/admin/v1/payloads/{request_id}` | Permesso dedicato, lettura auditata |
| Setup iniziale | `/admin/v1/setup` | Token monouso, solo prima del primo admin |

## Operazioni speciali

- **Test di connessione** di un provider prima del salvataggio.
- **Rotazione** di una chiave con periodo di sovrapposizione.
- **Anteprima dell'impostazione effettiva** (limiti e logging) per una chiave.
- **Diff** tra due versioni di configurazione.

## Da decidere

Vedi [open-questions.md](../open-questions.md), sezione "Admin API".
