# Architettura: flusso di una richiesta

Una chiamata attraversa il piano dati in otto passi e non tocca mai un database in modo
sincrono: tutto ciò che serve è nello snapshot in memoria o nel contatore locale delle
quote.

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
    participant B as Event bus

    C->>E: POST /v1/chat/completions (model: coding-top, API key)
    E->>A: inoltro a un nodo qualunque
    A->>A: valida su OpenAPI, traduce nel modello canonico
    A->>P: richiesta canonica
    P->>P: hash chiave vs snapshot, decisione PDP in cache
    P->>M: verifica budget e rate limit (bucket locale)
    M-->>C: 429 + Retry-After se quota esaurita
    M->>F: filtri in ingresso (guardrail, redazione, cache)
    F->>R: richiesta filtrata
    R->>R: coding-top → deployment candidati, salta circuit breaker aperti
    R->>AD: deployment scelto
    AD->>V: formato del provider, credenziale dal vault, stream
    V-->>AD: token in streaming
    AD-->>F: eventi di stream canonici (filtri in uscita)
    F-->>C: SSE nel dialetto del client
    M->>B: evento di consumo (token, costo, latenza, esito)
```

## I passi

1. **Ingresso.** Il client chiama con il modello logico e la sua API key. L'edge termina
   TLS e inoltra a un nodo qualunque.
2. **Normalizzazione.** L'Inference API valida il corpo contro la specifica e lo traduce
   nel [modello canonico](../spec/canonical-model.md).
3. **Identità e permesso.** Il PEP confronta l'hash della chiave con lo snapshot, ottiene
   soggetto, tenant e ruoli, e chiede al PDP se la chiamata è permessa. La decisione resta
   in cache per pochi secondi.
4. **Quote.** Il metering verifica budget e rate limit sul bucket locale. Se la quota è
   esaurita risponde subito 429 con il tempo di attesa.
5. **Filtri in ingresso.** Guardrail, redazione dati personali, cache: con un risultato in
   cache la risposta parte da qui.
6. **Routing.** Il router traduce il modello logico in una lista ordinata di deployment,
   scarta quelli con circuit breaker aperto e sceglie secondo la strategia della rotta.
7. **Chiamata al provider.** L'adattatore traduce, recupera la credenziale, apre lo
   stream. Su errore ritentabile (timeout, 429, 5xx) *prima del primo token* il router
   passa al candidato successivo.
8. **Ritorno.** I token tornano in streaming attraverso i filtri in uscita. A fine stream
   il metering calcola token e costo ed emette l'evento di consumo; la traccia
   OpenTelemetry si chiude con modello, provider, latenza e token.

Il fallback dopo che il primo token è già arrivato al client non è possibile senza
duplicare output: il comportamento esatto è una domanda aperta
([open-questions.md](../open-questions.md)).

## Il percorso degli amministratori

1. Login alla console con l'identity provider dell'organizzazione (Google o altro OIDC).
2. Il piano di controllo verifica l'ID token, decide ruoli da membri, inviti e mappature di
   gruppo e apre una sessione in un cookie `HttpOnly`.
3. La console chiama l'Admin API; ogni modifica crea una nuova versione e una voce di audit.
4. Il Config Distributor compila un nuovo snapshot e lo spinge ai nodi in pochi secondi.
