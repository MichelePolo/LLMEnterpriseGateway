# ADR-0020: Firma degli snapshot e credenziale dei nodi

- **Stato:** Accettato
- **Data:** 2026-12-13
- **Decisori:** Michele Polo (accettato il 2026-12-13, già in uso dalla fase 6.1)

## Contesto

[ADR-0014](0014-distribuzione-snapshot-pull.md) stabilisce che i nodi scaricano lo snapshot
in pull, firmato, e lo conservano su disco. Restavano da fissare l'algoritmo di firma, come
il nodo conosce la chiave pubblica e con quale credenziale il nodo si presenta al piano di
controllo. Lo snapshot contiene gli hash delle chiavi e le rotte di tutti i tenant: chi lo
legge non ottiene segreti, ma impara molto sull'installazione.

## Decisione

- **Firma Ed25519** sui byte esatti del corpo dello snapshot, nell'header
  `x-gateway-snapshot-signature: ed25519=<base64>`. La copia su disco conserva corpo e
  firma insieme, e il nodo la riverifica a ogni avvio.
- La **chiave di firma** nasce al primo avvio del piano di controllo e sta nel database
  cifrata con la chiave master (AES-256-GCM). La chiave pubblica si legge dall'Admin API
  (`/installation/snapshot-signing-key`), dove l'admin di installazione la copia nel
  parametro di avvio del nodo `GATEWAY_SNAPSHOT_PUBLIC_KEY`. Un nodo senza questo
  parametro non applica nessuno snapshot.
- La **credenziale del nodo** è un token `lgw_node_<segreto>` creato dall'admin di
  installazione con l'Admin API (`/installation/nodes`), visibile una volta sola e
  conservato come hash. Il nodo lo legge dal parametro di avvio `GATEWAY_NODE_TOKEN`. Un
  nodo revocato riceve `401` e continua a servire con l'ultimo snapshot, come se il piano
  di controllo fosse giù (invariante 5).
- Lo snapshot è **uno per installazione**: un nodo serve tutti i tenant. La sua `version` è
  un contatore dell'installazione, distinto dalle versioni della configurazione di ogni
  organizzazione.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| mTLS tra nodi e piano di controllo al posto del token | Richiede una PKI interna già nel primo rilascio; resta possibile in aggiunta |
| Chiave pubblica scoperta al primo scaricamento (fiducia al primo uso) | Un piano di controllo falso al primo avvio del nodo verrebbe creduto per sempre |
| Firma JWS sullo snapshot | Annida o codifica il corpo; Ed25519 sui byte grezzi è più semplice da verificare e da conservare |
| HMAC con un segreto condiviso | Chi possiede un nodo potrebbe firmare snapshot per gli altri |

## Conseguenze

- Un nodo applica solo snapshot del suo piano di controllo, anche se la rete o il disco
  vengono manomessi.
- Due parametri di avvio in più per il nodo, entrambi non segreti tranne il token.
- Ruotare la chiave di firma richiede di aggiornare il parametro su tutti i nodi: la
  rotazione con due chiavi valide in parallelo è rinviata.
- Da aggiornare: [spec/configuration.md](../spec/configuration.md), il contratto della
  distribuzione (`spec/openapi/distribution.yaml`), `spec/openapi/admin.yaml`.
