# Architettura: vista d'insieme

Il gateway si divide in quattro piani: il piano dati serve le richieste, gli altri tre lo
configurano, lo autorizzano e lo osservano senza stare nel suo percorso.

```mermaid
flowchart LR
    client([Software esterno]) --> edge

    subgraph DP[Piano dati]
        edge[1 Edge / Ingress] --> api[2 Inference API]
        api --> pep[3 PEP]
        pep --> filters[4 Pipeline di filtri]
        filters --> router[5 Router]
        router --> adapter[6 Provider Adapter]
        metering[7 Metering e quote]
        health[8 Health checker]
    end

    adapter --> bifrost[[Bifrost sidecar]]
    bifrost --> remote([Anthropic, OpenAI, xAI, Google])
    adapter -- adattatore nativo --> local([vLLM, Ollama, LM Studio])
    metering -. con più nodi .-> counters[(Store dei contatori)]

    subgraph ID[Piano identità]
        pdp[9 PDP]
        idb[10 Identity Broker]
        cred[11 Credential Service]
        vault[12 Secret Vault Port]
    end

    subgraph CP[Piano di controllo]
        catalog[13 Catalogo]
        admin[14 Admin API e Config Store]
        dist[15 Config Distributor]
        console[16 Console React]
    end

    subgraph OBS[Piano osservabilità]
        spool[(Buffer su disco)]
        otel[(Telemetry pipeline)]
        ledger[(Usage ledger)]
        payload[(Payload store)]
        audit[(Audit log)]
    end

    console --> admin
    admin --> dist
    catalog --> dist
    pdp -. policy Cedar .-> dist
    vault -. credenziali cifrate per nodo .-> dist
    dist -- snapshot firmato --> DP
    metering -- eventi --> spool
    spool -- HTTP a lotti --> ledger
    spool --> payload
    admin --> audit
    DP -. tracce e metriche .-> otel
```

I componenti 4 e 8 sono punti previsti, non ancora nel nodo:
[components.md](components.md) dice cosa c'è nel primo rilascio.

## Come si parlano i piani

| Da → A | Cosa passa | Sincrono? |
| --- | --- | --- |
| Controllo → Dati | Snapshot di configurazione immutabili e firmati | No: i nodi lo scaricano in pull con attesa lunga e lo sostituiscono a caldo ([ADR-0014](../adr/0014-distribuzione-snapshot-pull.md)) |
| Identità → Dati | Hash delle chiavi, policy Cedar e credenziali dei provider cifrate per ogni nodo, tutto nello snapshot | No: arrivano con lo snapshot ([ADR-0026](../adr/0026-policy-cedar-sulle-destinazioni.md), [ADR-0032](../adr/0032-credenziali-dei-provider-iniettate-dal-nodo.md)) |
| Dati → Osservabilità | Eventi di consumo e payload verso il piano di controllo; tracce e metriche OpenTelemetry verso il collector | No: buffer su disco e invio a lotti in HTTP, senza broker ([ADR-0013](../adr/0013-eventi-senza-broker.md)) |
| Dati → Store dei contatori | Con più nodi, il conto delle richieste all'ammissione | Sì, con 100 ms al massimo; se lo store non risponde, il nodo usa i propri conteggi ([ADR-0042](../adr/0042-richieste-contate-nello-store-all-ammissione.md)) |
| Console → Controllo | Chiamate all'Admin API | Sì, ma fuori dal percorso delle richieste |

La colonna del piano dati è l'unica che una richiesta attraversa. Per questo nessun altro
piano può rallentare il traffico: se il piano di controllo cade, i nodi continuano con
l'ultimo snapshot e tengono gli eventi su disco finché non torna. L'unica attesa ammessa è
lo store dei contatori, con più nodi, e ha un tempo massimo.

## Dove leggere i dettagli

- Responsabilità di ogni componente: [components.md](components.md)
- Passo per passo di una richiesta: [request-flow.md](request-flow.md)
- Stato, storage e resilienza: [scalability.md](scalability.md)
- Standard sui confini e SPI: [extensibility.md](extensibility.md)
- Perché Bifrost e perché come sidecar: [ADR-0001](../adr/0001-piano-dati-ibrido-bifrost.md), [ADR-0002](../adr/0002-rust-e-react.md)
