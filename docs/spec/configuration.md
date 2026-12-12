# Specifica: configurazione, snapshot e primo avvio

**Stato: snapshot v0.1 definito** ([JSON Schema](../../spec/schemas/snapshot/0.1/snapshot.schema.json),
[esempio](../../spec/fixtures/snapshot/0.1/example.json)). Da specificare: schema
dell'export della configurazione e protocollo di distribuzione.

## Tre tipi di configurazione

| Tipo | Dove vive | Chi la cambia |
| --- | --- | --- |
| Parametri di avvio | Variabili d'ambiente o file minimo | Chi installa |
| Stato desiderato | Config Store (DB relazionale), versionato | Dashboard tramite Admin API |
| Snapshot | Memoria dei nodi del piano dati | Config Distributor |

### Parametri di avvio (gli unici fuori dalla dashboard)

| Parametro | Esempio di nome | Note |
| --- | --- | --- |
| Indirizzo del database | `GATEWAY_DATABASE_URL` | |
| Chiave di cifratura master | `GATEWAY_MASTER_KEY` | Oppure riferimento a un KMS |
| URL pubblico | `GATEWAY_PUBLIC_URL` | Serve per i redirect OIDC e i link |

Nomi confermati dallo scheletro ([`crates/config`](../../crates/config/src/lib.rs)). Il
`control-plane` legge anche `GATEWAY_ADMIN_LISTEN` (predefinito `0.0.0.0:8081`).

Un nodo `gateway` non legge il database: gli servono solo `GATEWAY_CONTROL_PLANE_URL`, da
cui scarica lo snapshot, `GATEWAY_LISTEN` (predefinito `0.0.0.0:8080`) e
`GATEWAY_SNAPSHOT_PATH`, il percorso della copia locale dello snapshot. La credenziale con
cui il nodo si presenta al piano di controllo e la chiave pubblica per verificare la firma
degli snapshot sono da definire con il protocollo di distribuzione.

## Stato desiderato e versioni

- Ogni modifica dall'Admin API crea una versione immutabile con autore, data e motivo.
- Rollback = applicare una versione precedente come nuova versione.
- Export in YAML o JSON validato da JSON Schema; import con anteprima del diff.
- I segreti non compaiono mai nell'export: solo riferimenti al vault.

## Snapshot

Il Config Distributor compila lo stato desiderato in uno snapshot per il piano dati:

- Immutabile e identificato da versione e hash.
- Contiene solo ciò che serve al percorso caldo: hash delle chiavi, rotte risolte,
  limiti effettivi per chiave, politica di logging effettiva, policy compilate, listini.
- I limiti e le politiche ereditate sono già risolti: il piano dati non risale la catena.
- I nodi lo sostituiscono in modo atomico; un nodo senza snapshot valido non si dichiara
  pronto.
- Lo stesso processo genera la configurazione di Bifrost per il sidecar di ogni nodo.

Contenuto della versione 0.1, quanto basta alla fetta verticale della fase 5: indirizzo del
sidecar Bifrost, provider (famiglia, adattatore `bifrost` o `openai_compatible`, URL,
timeout), deployment (modello del provider e capacità con i nomi dell'Admin API), modelli
logici (rotta con strategia, bersagli, `fallback_on`, `max_attempts`), chiavi (hash
`sha256:<hex>`, tenant, stato, scadenza, modelli ammessi). Limiti, politica di logging,
policy e listini si aggiungeranno come campi nuovi in versioni minori successive.

Il nodo valida lo snapshot contro lo schema e controlla i riferimenti interni (ogni
deployment punta a un provider esistente, ogni bersaglio a un deployment): uno snapshot non
valido viene rifiutato e il nodo resta non pronto.

Finché la distribuzione non esiste, il nodo legge la sua copia su disco da
`GATEWAY_SNAPSHOT_PATH`; in sviluppo la genera `deploy/dev/make_snapshot.py`
([sviluppo](../development.md#prova-del-poc)). È la stessa copia locale che ADR-0014 prevede
per ripartire senza piano di controllo: con la distribuzione cambierà solo chi la scrive.

Distribuzione: pull con attesa lunga su HTTP (`If-None-Match` con l'`ETag` dello snapshot,
fino a 30 secondi), snapshot firmato e conservato su disco dal nodo
([ADR-0014](../adr/0014-distribuzione-snapshot-pull.md)).

## Primo avvio

1. Il `control-plane` parte con i tre parametri e applica le migrazioni del database.
2. Se non esiste un amministratore, genera un **token monouso** e lo stampa nei log.
3. La dashboard mostra la procedura guidata, accessibile solo con quel token.
4. La procedura crea il primo amministratore, l'organizzazione e il progetto `default`, e
   configura il login Google (client id, secret, domini ammessi).
5. Il token viene invalidato. Da qui tutto passa dalla dashboard.
