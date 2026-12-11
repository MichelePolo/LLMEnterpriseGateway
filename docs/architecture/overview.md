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
    bifrost --> providers([Anthropic, OpenAI, xAI, Google, vLLM, Ollama, LM Studio])
    adapter -.alternativa nativa.-> providers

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
        bus[(Event bus)]
        otel[(Telemetry pipeline)]
        ledger[(Usage ledger)]
        payload[(Payload store)]
        audit[(Audit log)]
    end

    console --> admin
    admin --> dist
    catalog --> dist
    dist -- snapshot --> DP
    pep -. decisioni in cache .-> pdp
    adapter -. credenziali a tempo .-> vault
    metering -- eventi --> bus
    bus --> ledger
    bus --> audit
    DP -. tracce .-> otel
```

## Come si parlano i piani

| Da → A | Cosa passa | Sincrono? |
| --- | --- | --- |
| Controllo → Dati | Snapshot di configurazione immutabili | No: push o pull, ricarica a caldo |
| Identità → Dati | Hash delle chiavi nello snapshot, decisioni di policy in cache, credenziali dei vendor a tempo | Solo al cache miss |
| Dati → Osservabilità | Eventi di consumo, audit, tracce OpenTelemetry | No: bus asincrono con buffer locale |
| Console → Controllo | Chiamate all'Admin API | Sì, ma fuori dal percorso delle richieste |

La colonna del piano dati è l'unica che una richiesta attraversa. Per questo nessun altro
piano può rallentare il traffico: se il piano di controllo cade, i nodi continuano con
l'ultimo snapshot; se cade il bus, gli eventi vanno su disco e ripartono dopo.

## Dove leggere i dettagli

- Responsabilità di ogni componente: [components.md](components.md)
- Passo per passo di una richiesta: [request-flow.md](request-flow.md)
- Stato, storage e resilienza: [scalability.md](scalability.md)
- Standard sui confini e SPI: [extensibility.md](extensibility.md)
- Perché Bifrost e perché come sidecar: [ADR-0001](../adr/0001-piano-dati-ibrido-bifrost.md), [ADR-0002](../adr/0002-rust-e-react.md)
