# ADR-0027: LiteLLM come secondo adattatore accanto a Bifrost (rinviato)

- **Stato:** Proposto, rinviato: si riprende quando serve un provider che né Bifrost né i
  nostri adattatori coprono
- **Data:** 2026-12-13
- **Decisori:** Michele Polo

## Contesto

L'[ADR-0001](0001-piano-dati-ibrido-bifrost.md) mette Bifrost dietro la SPI
`ProviderAdapter` e lascia LiteLLM come «possibile secondo adattatore per provider che
Bifrost non copre». Questo ADR valuta che cosa vorrebbe dire farlo davvero, per decidere
oggi le condizioni e lasciare pronto il lavoro per quando servirà.

L'analogia è quella dei driver JDBC: il gateway parla solo `ProviderAdapter`, come
un'applicazione parla solo JDBC; sotto si può avere il driver Oracle o quello PostgreSQL
senza cambiare l'applicazione. LiteLLM sarebbe un secondo driver, non un nuovo motore.

### Dove siamo oggi

- Bifrost (v2.9.1, fissato per digest) serve solo le rotte passthrough di Anthropic e
  OpenAI ([ADR-0018](0018-bifrost-rotte-passthrough.md)): custodia delle chiavi,
  connessioni e nuovi tentativi. La traduzione la facciamo noi.
- Ollama, vLLM e LM Studio passano dall'adattatore nativo `openai-compatible`, senza
  sidecar.
- Le famiglie del catalogo sono `anthropic`, `openai`, `xai`, `google`,
  `openai_compatible`, `ollama`, `vllm`, `lmstudio`. Bedrock, Vertex, Azure OpenAI,
  Mistral, Cohere e simili non ci sono.

### Che cosa offre LiteLLM (verificato a dicembre 2026)

- Un proxy compatibile OpenAI verso più di cento provider, con rotte passthrough native
  per Anthropic, Bedrock, Vertex AI e altri.
- Nucleo con licenza MIT; la cartella `enterprise/` (SSO oltre 5 utenti, ruoli di
  organizzazione, routing per chiave verso gli strumenti di osservabilità, guardrail con
  nome, multi-regione) è sotto licenza commerciale. A noi servirebbe solo il nucleo:
  identità, chiavi, budget e log restano nostri.
- Rilasci molto frequenti: circa due versioni stabili a settimana, con la linea 1.108
  già oltre la patch 27.
- Configurazione in due modi: file `config.yaml` caricato all'avvio, oppure API di
  gestione (`/model/new` e simili) che però richiede un suo PostgreSQL.

### La storia di sicurezza nel 2026

| Data | Versioni | Canali | Come | Effetto |
| --- | --- | --- | --- | --- |
| 24 marzo | 1.82.7, 1.82.8 | Solo PyPI, per circa 40 minuti; immagine Docker ufficiale non colpita | Account del manutentore su PyPI compromesso, a partire dalla compromissione di Trivy nella CI | Furto di credenziali, file `.pth` eseguito all'avvio di Python |
| 21 ottobre | 1.107.0 | PyPI, GHCR e Docker Hub, compresi i tag `latest`, `main-latest`, `main-stable`; rimossi dopo circa due ore | Token GitHub di tre sviluppatori rubati; la pipeline di rilascio ufficiale è stata fatta girare su un fork sosia (`Berri-AI/litellm`) | Furto di credenziali cloud, chiavi SSH, variabili d'ambiente e, sul proxy, delle credenziali dei provider salvate nel suo database |

Dopo marzo LiteLLM firma le immagini con cosign e ha rifatto la pipeline. Ottobre mostra
però il limite della sola firma: l'immagine malevola usciva dalla pipeline vera, quindi
una verifica «è firmata da LiteLLM» sarebbe passata. Avrebbe fermato l'attacco solo un
controllo sul repository sorgente registrato nella provenienza, che indicava il fork.

È come un fornitore di serrature a cui hanno rubato due volte le chiavi del magazzino:
le serrature restano buone, ma prima di montarne una si controlla il lotto, non solo il
marchio sulla scatola.

## Decisione

**Oggi non aggiungiamo LiteLLM.** Lo aggiungeremo come adattatore `litellm` dietro la
SPI quando ci sarà un provider concreto che serve a Michele o a un tenant e che non
conviene scrivere come adattatore nativo. Fino ad allora questo ADR resta Proposto.

Quando si riprende, valgono queste regole vincolanti:

1. **Solo adattatore, mai nucleo.** LiteLLM vive dietro `ProviderAdapter` come Bifrost.
   Il router sceglie l'adattatore per deployment, quindi LiteLLM serve solo le famiglie
   nuove (Bedrock, Vertex, Azure...). Anthropic, OpenAI e i modelli locali restano dove
   sono.
2. **Rotte passthrough quando esistono**, come per Bifrost: la traduzione dal modello
   canonico la facciamo noi. Dove LiteLLM offre solo la sua rotta unificata
   `/v1/chat/completions`, la fedeltà va verificata famiglia per famiglia con una sonda
   come `spec/tools/probe_bifrost.py` prima di dichiarare il deployment supportato.
3. **Metering nostro.** Token e costi vengono dalla risposta del provider e dai nostri
   listini ([ADR-0023](0023-costi-listini-e-valuta.md)). Gli header di costo di LiteLLM
   (`x-litellm-*`) si scartano e non arrivano al client.
4. **Sidecar senza stato e senza interfaccia esposta.** Niente database di LiteLLM,
   niente sua interfaccia web, niente chiavi virtuali sue. La configurazione è un
   `config.yaml` generato dal piano di controllo a partire dal catalogo e distribuito con
   lo snapshot ([ADR-0006](0006-admin-api-fonte-di-verita.md),
   [ADR-0014](0014-distribuzione-snapshot-pull.md)): nessuno lo scrive a mano. Le
   credenziali dei provider seguono la stessa strada che sceglieremo per Bifrost (domanda
   aperta in [open-questions.md](../open-questions.md)).
5. **Catena di fornitura blindata.**
   - immagine fissata per digest, mai per tag; aggiornamento solo con una PR che cambia il
     digest;
   - verifica cosign dell'identità del workflow di rilascio **e** del repository sorgente
     nella provenienza (`BerriAI/litellm`, ramo `main`);
   - attesa di almeno 7 giorni dall'uscita di una versione prima di adottarla, perché le
     due compromissioni del 2026 sono state ritirate in poche ore;
   - il sidecar non vede altre credenziali che quelle dei provider che serve: nessun
     segreto del gateway nel suo ambiente, file system in sola lettura, uscita di rete
     limitata agli host dei provider configurati.
6. **Conformità prima dell'adozione.** L'adattatore `litellm` entra solo se supera la
   suite di conformità della SPI ([spec/spi.md](../spec/spi.md)) per le famiglie che
   dichiara.

### Il lavoro che servirà

| Pezzo | Dimensione | Note |
| --- | --- | --- |
| Crate `adapter-litellm` | Media | Gran parte del codice di `adapter-openai-compatible` e `adapter-common` si riusa: LiteLLM parla già il formato OpenAI. Nuovi: traduzione degli errori e degli header di LiteLLM, lista bianca degli header |
| Famiglie nuove nel catalogo e nello snapshot | Media | Contratto prima del codice: `spec/schemas`, OpenAPI dell'Admin API, console |
| Generatore del `config.yaml` sul piano di controllo | Media | Stessa forma del lavoro previsto per Bifrost; si fa una volta per entrambi |
| Sidecar in `deploy/` e nella CI | Piccola | Immagine per digest, verifica cosign, sonda di fedeltà |
| Specifica `spec/litellm.md` | Piccola | Come `spec/bifrost.md`: cosa passa intatto, per famiglia |

## Pro e contro

**Pro**

- **Molti provider subito.** Bedrock, Vertex, Azure OpenAI, Mistral, Cohere e decine di
  altri arrivano con un adattatore solo, invece di uno per provider.
- **Nessun cambio al nucleo.** È il caso per cui esiste la SPI: chiavi, budget, policy,
  logging e console non se ne accorgono.
- **Strada reversibile.** Si può partire con un provider e, se cresce l'uso, sostituirlo
  con un adattatore nativo (strangler fig), senza toccare i client.
- **Nucleo MIT.** La parte che useremmo non ha vincoli commerciali.

**Contro**

- **Superficie di attacco.** Due compromissioni in sette mesi, la seconda attraverso la
  pipeline di rilascio vera. Il sidecar custodisce chiavi dei provider, cioè proprio quello
  che gli attaccanti cercavano.
- **Peso e latenza.** È Python: più memoria e più latenza aggiunta di Bifrost (Go) o di un
  adattatore Rust. Sul percorso caldo è il componente più lento.
- **Due sidecar da curare.** Due versioni da fissare, verificare e aggiornare, due sonde
  di fedeltà da ripetere a ogni rilascio, con un ritmo di rilasci molto alto.
- **Fedeltà da dimostrare.** Sulle rotte unificate LiteLLM riscrive le richieste come fa
  Bifrost sulle rotte di integrazione; per l'inoltro fedele di Claude Code e Codex non
  serve, perché quelle famiglie restano su Bifrost.
- **Valore reale oggi basso.** Le famiglie che usiamo sono già coperte.

## Alternative considerate

| Alternativa | Perché scartata (per ora) |
| --- | --- |
| Aggiungere LiteLLM subito | Costo di un sidecar e rischio di catena di fornitura senza un provider che lo richieda |
| LiteLLM al posto di Bifrost | Python sul percorso caldo e storia di sicurezza peggiore; Bifrost sulle passthrough funziona ed è verificato |
| Adattatori nativi Rust per ogni provider nuovo | Resta la scelta migliore per uno o due provider molto usati; diventa costosa se servono molte famiglie insieme |
| Usare la sua API di gestione invece del file generato | Richiede un PostgreSQL di LiteLLM, cioè stato e un secondo posto dove vivono le credenziali |

## Conseguenze

- Nessun codice ora. La SPI e la suite di conformità restano la garanzia che l'aggiunta
  sarà locale.
- Il generatore di configurazione per i sidecar va progettato pensando a più motori, non
  solo a Bifrost: costa poco ora e evita di rifarlo.
- Quando si riprende: nuovo ADR o aggiornamento di questo a «Accettato», poi
  `spec/litellm.md`, famiglie nel contratto, adattatore, sidecar.
- Fonti della valutazione: avvisi di sicurezza di LiteLLM (marzo 2026), analisi di
  Microsoft Security e Datadog Security Labs sull'incidente di ottobre 2026, note di
  rilascio e documentazione di LiteLLM consultate il 2026-12-13.
