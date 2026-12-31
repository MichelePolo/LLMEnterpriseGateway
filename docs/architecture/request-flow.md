# Architettura: flusso di una richiesta

Una chiamata attraversa il piano dati in otto passi e non interroga mai un database in
modo sincrono: tutto ciò che serve è nello snapshot in memoria o nei contatori delle quote.
L'unica attesa ammessa è lo store dei contatori quando i nodi sono più di uno, con un
tempo massimo e il ripiego sui conteggi del nodo
([ADR-0042](../adr/0042-richieste-contate-nello-store-all-ammissione.md)).

```mermaid
sequenceDiagram
    autonumber
    participant C as Client
    participant E as Edge
    participant A as Inference API
    participant P as PEP
    participant M as Metering
    participant F as Filtri
    participant R as Router
    participant AD as Adapter (Bifrost)
    participant V as Provider
    participant B as Buffer su disco

    C->>E: POST /v1/chat/completions (model: coding-top, API key)
    E->>A: inoltro a un nodo qualunque
    A->>A: valida su OpenAPI, traduce nel modello canonico
    A->>P: richiesta canonica
    P->>P: hash chiave vs snapshot, policy Cedar sulle destinazioni
    P->>M: verifica budget e rate limit
    M-->>C: 429 + Retry-After se quota esaurita
    M->>F: filtri in ingresso (nessuno nel primo rilascio)
    F->>R: richiesta
    R->>R: coding-top → deployment candidati in ordine di priorità
    R->>AD: deployment scelto
    AD->>V: formato del provider, credenziale dallo snapshot, stream
    V-->>AD: token in streaming
    AD-->>F: eventi di stream canonici
    F-->>C: SSE nel dialetto del client
    M->>B: evento di consumo (token, costo, latenza, esito)
    B-->>B: invio a lotti al piano di controllo
```

## I passi

1. **Ingresso.** Il client chiama con il modello logico e la sua API key. L'edge termina
   TLS e inoltra a un nodo qualunque.
2. **Normalizzazione.** L'Inference API valida il corpo contro la specifica e lo traduce
   nel [modello canonico](../spec/canonical-model.md).
3. **Identità e permesso.** Il PEP confronta l'hash della chiave con lo snapshot, ottiene
   soggetto, tenant e ruoli, e valuta le policy Cedar dello snapshot sulle destinazioni
   possibili ([ADR-0026](../adr/0026-policy-cedar-sulle-destinazioni.md)). Nessuna
   chiamata al piano di controllo.
4. **Quote.** Il metering verifica budget e rate limit: in memoria con un nodo solo, nello
   store dei contatori con più nodi. Se la quota è esaurita risponde subito 429 con il
   tempo di attesa.
5. **Filtri in ingresso.** Il punto d'estensione esiste, ma nessuno lo usa ancora. I
   [guardrail](../spec/guardrails.md) della fase 9.2 gireranno prima dei passi 3 e 4, perché
   possono togliere destinazioni e una richiesta bloccata non deve consumare quota.
6. **Routing.** Il router traduce il modello logico nella lista dei deployment della
   rotta, in ordine di priorità. Non c'è ancora un circuit breaker: un provider che non
   risponde si scopre al tentativo.
7. **Chiamata al provider.** L'adattatore traduce, prende la credenziale dallo snapshot e
   apre lo stream. Su un errore ammesso dalla rotta (`fallback_on`: connessione, timeout,
   429, sovraccarico, 5xx) *prima del primo token* il router passa al candidato
   successivo, fino a `max_attempts`.
8. **Ritorno.** I token tornano in streaming al client. A fine stream il metering calcola
   token e costo e scrive l'evento di consumo nel buffer su disco, da cui parte a lotti
   verso il piano di controllo; la traccia OpenTelemetry del tentativo si chiude con
   modello, provider, latenza e token.

Il fallback dopo che il primo token è già arrivato al client non è possibile senza
duplicare output: il nodo lo vieta e chiude lo stream con un errore. Se serva qualcosa di
diverso è una domanda aperta ([open-questions.md](../open-questions.md)).

## Il percorso degli amministratori

1. Login alla console con l'identity provider dell'organizzazione (Google o altro OIDC),
   oppure con un token d'accesso personale.
2. Il piano di controllo verifica l'ID token, decide ruoli da membri, inviti e mappature di
   gruppo e apre una sessione in un cookie `HttpOnly`.
3. La console chiama l'Admin API; ogni modifica crea una nuova versione e una voce di audit.
4. Il Config Distributor compila un nuovo snapshot; i nodi, in attesa con una richiesta
   lunga, lo scaricano entro pochi secondi
   ([ADR-0014](../adr/0014-distribuzione-snapshot-pull.md)).
