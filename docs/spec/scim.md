# Specifica: persone dalla directory aziendale (SCIM 2.0)

**Stato: contratto 1.0 (fase 10.3)** ([ADR-0068](../adr/0068-persone-dalla-directory-aziendale.md)).

La directory aziendale (Entra, Okta...) avvisa il gateway quando una persona entra, cambia gruppo o
esce. Il protocollo è SCIM 2.0 ([RFC 7643](https://www.rfc-editor.org/rfc/rfc7643),
[RFC 7644](https://www.rfc-editor.org/rfc/rfc7644)): qui c'è il sottoinsieme che il gateway accetta e
quello che decide da sé. La directory si configura dall'Admin API
([admin-api.md](admin-api.md#la-directory)).

## Accesso

- Indirizzo: `<URL pubblico>/scim/v2`, sul piano di controllo. Nessun altro percorso serve alla
  directory.
- `Authorization: Bearer lgw_scim_...`. Il token dice l'organizzazione e vale solo qui: l'Admin API lo
  rifiuta, e SCIM rifiuta token personali, chiavi API e cookie. Non scade. Se ne possono avere due.
- Le risposte sono `application/scim+json`. Le richieste possono essere anche `application/json`.
- Gli errori hanno la forma della RFC 7644: `status` (testo), `detail` e, dove previsto, `scimType`.

## Operazioni

| Percorso | Metodi | Risposta |
| --- | --- | --- |
| `/Users` | `GET`, `POST` | `200` elenco, `201` |
| `/Users/{id}` | `GET`, `PUT`, `PATCH`, `DELETE` | `200` con la persona; `204` per `DELETE` |
| `/Groups` | `GET`, `POST` | `200` elenco, `201` |
| `/Groups/{id}` | `GET`, `PUT`, `PATCH`, `DELETE` | `200` con il gruppo; `204` per `PATCH` e `DELETE` |
| `/ServiceProviderConfig`, `/ResourceTypes`, `/Schemas` | `GET` | `200` |

Non ci sono `/Bulk`, `/Me`, `/.search`, l'ordinamento e gli ETag: `/ServiceProviderConfig` lo dice.

Gli elenchi hanno un ordine stabile. `startIndex` parte da 1; `count` vale 100 se manca e 200 al
massimo; `count=0` dà solo il totale. `excludedAttributes=members` toglie i membri dai gruppi.

### Filtri

Solo `eq`, anche più di uno uniti da `and`. I nomi degli attributi e gli operatori non distinguono
maiuscole e minuscole.

| Risorsa | Attributi |
| --- | --- |
| Persone | `id`, `userName`, `externalId`, `active`, `emails`, `emails.value`, `emails[type eq "work"].value` |
| Gruppi | `id`, `displayName`, `externalId`, `members`, `members.value` |

`userName`, `displayName` e le email si confrontano senza distinguere maiuscole e minuscole; `id` ed
`externalId` esatti. Un filtro che il gateway non capisce dà `400 invalidFilter`, mai l'elenco intero:
la directory abbinerebbe la persona sbagliata.

## Persone

Si conservano `userName`, `externalId`, `displayName`, `name` (`formatted`, `givenName`,
`familyName`), `emails` e `active`. Il resto, `password` compresa, si ignora e non si salva. L'`id`
è quello del membro nell'Admin API.

| Regola | Risposta se non vale |
| --- | --- |
| `userName` è obbligatorio e unico nell'organizzazione | `400 invalidValue`, `409 uniqueness` |
| L'email è quella `primary`, altrimenti quella `work`, altrimenti la prima, altrimenti `userName` | |
| L'email è in un dominio dell'organizzazione | `400 invalidValue` |
| Un'email, una persona | `409 uniqueness` |

- **Creare** una persona la fa membro. Se l'email è di un account che esiste già, la directory lo
  **adotta**: i ruoli che aveva lasciano il posto a quelli dei gruppi.
- **`active`** accetta un booleano o il testo `"True"`/`"False"`, che Entra manda di norma. Un valore
  diverso è un errore, mai ignorato.
- **`active: false`** e `DELETE` disattivano il membro. Un'uscita passa sempre: dominio e
  unicità dell'email non si controllano, e non importa se era l'ultimo admin.
- Dopo un `DELETE` la persona qui non c'è più (`404`). Il membro resta disattivato e non è più
  gestito dalla directory. Se la directory lo ricrea, torna attivo.
- **Nome ed email dell'account** seguono la directory solo se la persona non appartiene ad altre
  organizzazioni e non è admin di installazione. Altrimenti cambia solo la risorsa SCIM.
- Con `PUT`, `active` ed `externalId` mancanti restano come sono.

SCIM non apre sessioni e non collega identità: la persona entra con il login OIDC, come tutti.

## Gruppi

Si conservano `displayName`, `externalId` e i membri, che sono `id` di persone della directory.
`displayName` è obbligatorio e unico nell'organizzazione (`409 uniqueness`). Un membro sconosciuto dà
`400 invalidValue`; toglierne uno che non c'è non è un errore. I gruppi dentro altri gruppi non sono
ammessi. Con `PUT`, se manca `members`, i membri restano come sono.

## Modifiche parziali

`PATCH` accetta `add`, `replace` e `remove`, in maiuscolo o minuscolo, con e senza `path`. Le
operazioni di una richiesta valgono tutte o nessuna.

| Forma | Esempio |
| --- | --- |
| Attributo | `{"op": "Replace", "path": "active", "value": "False"}` |
| Sotto-attributo | `{"op": "Replace", "path": "name.familyName", "value": "Rossi"}` |
| Valore scelto per tipo | `{"op": "Replace", "path": "emails[type eq \"work\"].value", "value": "..."}`; se manca, si crea |
| Senza `path` | `{"op": "replace", "value": {"active": false, "name.givenName": "Ada"}}` |
| Membri | `{"op": "Add", "path": "members", "value": [{"value": "usr_..."}]}` |
| Togliere un membro | `{"op": "Remove", "path": "members", "value": [{"value": "usr_..."}]}` oppure `{"op": "remove", "path": "members[value eq \"usr_...\"]"}` |

Un attributo che il gateway non conserva si ignora. `remove` su `members` senza valore svuota il gruppo.

## Da dove vengono i ruoli

`group_role_mappings` della directory associa un gruppo, **per nome** e senza distinguere maiuscole e
minuscole, a ruoli di organizzazione e di progetto. L'associazione si può scrivere prima che il gruppo
arrivi.

- I ruoli di una persona gestita sono la somma di quelli dei suoi gruppi. Se due gruppi danno ruoli
  diversi sullo stesso progetto vale il più alto.
- Si ricalcolano a ogni modifica di persone, gruppi e associazioni. Un progetto cancellato si salta.
- **L'ultimo admin attivo** non perde il ruolo per un cambio di gruppi o di associazioni, né per
  un'adozione (`member.last_admin_kept` nell'audit). Lo perde appena c'è un altro admin attivo.
- Le mappature dell'identity provider non contano per le persone gestite.

Nell'Admin API una persona gestita ha `managed: true`. Ruoli, progetti, riattivazione e rimozione danno
`409 member_managed`. Un admin può darle `payload_reader` e può disattivarla, per un'uscita urgente:
resta fuori finché la directory non la dichiara di nuovo attiva.

## Audit

L'attore è `directory`, con l'`id` del token. Le azioni sono `member.provisioned`, `member.adopted`,
`member.updated`, `member.deactivated`, `member.reactivated`, `member.last_admin_kept`,
`directory_user.updated`, `directory_user.deleted` e `directory_group.created`, `.updated`, `.deleted`.
Una richiesta che non cambia nulla non lascia eventi.

## Le richieste di Entra e Okta

Le prove usano le forme documentate da
[Microsoft](https://learn.microsoft.com/en-us/entra/identity/app-provisioning/use-scim-to-provision-users-and-groups)
e da [Okta](https://developer.okta.com/docs/api/openapi/okta-scim/guides/scim-20/), lette il
2027-01-01. Le differenze che contano:

| | Entra | Okta |
| --- | --- | --- |
| Uscita | `PATCH` con `active` `"False"` o `false`; `DELETE` quando la persona sparisce dalla directory | `PATCH` senza `path`, o `PUT`, con `active: false`; mai `DELETE` |
| Profilo | Un'operazione per attributo | `PUT` della risorsa intera |
| Gruppi | Cerca per `displayName` con `excludedAttributes=members`, poi `PATCH` | `PATCH` con `members[value eq "..."]`, o `PUT` |
| Quando | Ogni 40 minuti circa | Alla modifica |
