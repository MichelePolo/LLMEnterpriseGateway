# Specifica: uso di Bifrost

**Stato: verificato su Bifrost v2.9.1** (immagine `maximhq/bifrost:v2.9.1`, digest
`sha256:f258ac00…`), il 2026-12-12, con chiavi reali Anthropic e OpenAI e con un Ollama locale (v0.40.18, modello `nimble`). La scelta delle
rotte è nell'[ADR-0018](../adr/0018-bifrost-rotte-passthrough.md).

Bifrost è il motore dietro l'adattatore `bifrost` ([ADR-0001](../adr/0001-piano-dati-ibrido-bifrost.md)).
Questo documento dice che cosa Bifrost lascia passare intatto, quali rotte usa
l'adattatore e quali regole deve rispettare.

## Le due famiglie di rotte

| Rotta | Esempio | Cosa fa Bifrost |
| --- | --- | --- |
| Integrazione | `/anthropic/v1/messages`, `/openai/v1/responses` | Rilegge la richiesta nei propri tipi e la riscrive verso il provider |
| Passthrough | `/anthropic_passthrough/v1/messages`, `/openai_passthrough/v1/responses` | Inoltra corpo e header del client, aggiunge solo la chiave del provider |

## Risultati della verifica

Ogni controllo "negativo" (firma alterata, campo sconosciuto, beta inesistente) deve
tornare con l'errore del provider: se torna 200, Bifrost ha cambiato la richiesta.

| Controllo | Integrazione | Passthrough |
| --- | --- | --- |
| **Anthropic Messages** (`claude-haiku-4-5`) | | |
| Blocco `thinking` con firma nella risposta | Sì | Sì |
| Ciclo di strumenti con il blocco firmato rimandato | Accettato | Accettato |
| Firma alterata | **Accettata**: Bifrost ripete la chiamata senza il ragionamento, senza dirlo | Rifiutata dal provider |
| Firma mancante | **Accettata** | Rifiutata dal provider |
| Campo sconosciuto nel corpo | **Scartato** | Rifiutato dal provider |
| Header `anthropic-beta` | **Non inoltrato** | Inoltrato |
| Stream con `thinking_delta` e `signature_delta` | Sì, nomi degli eventi intatti | Sì |
| `cache_control` sui blocchi (lettura dalla cache alla seconda chiamata) | Sì | Sì |
| `count_tokens` | Sì | Non provato |
| **OpenAI Responses** (`gpt-5.4-nano`, `store: false`) | | |
| `reasoning.encrypted_content` nella risposta | Sì | Sì |
| Ragionamento cifrato rimandato al turno dopo | Accettato | Accettato |
| Ragionamento cifrato alterato | **Accettato**: ripetuta senza il ragionamento, senza dirlo | Rifiutato dal provider |
| Strumento a testo libero (`custom`) | Sì | Sì |
| Campo sconosciuto nel corpo | **Scartato** | Rifiutato dal provider |
| **OpenAI Chat Completions** (`gpt-4o-mini`) | | |
| `n: 2` | Due scelte | Due scelte |
| Stream con `include_usage` | Usage nell'ultimo pezzo | Usage nell'ultimo pezzo |
| Campo sconosciuto nel corpo | **Scartato** | Rifiutato dal provider |
| Usage | Riscritto nella forma di Bifrost | Quello del provider |

Il ripiego silenzioso compare solo nei log di Bifrost, come avviso "retrying once without
it". Per il client la risposta sembra normale, ma il modello ha perso il proprio
ragionamento precedente. Il modello canonico chiede invece che una perdita del genere sia
esplicita (`opaque_reasoning_dropped`).

**Header di risposta.** Entrambe le rotte restituiscono al chiamante gli header del
provider e di Bifrost: limiti di frequenza, `anthropic-organization-id`,
`anthropic-workspace-id`, `x-bifrost-routing-info-key` (il nome della chiave usata) e
altri. Sono informazioni interne che non devono arrivare ai client del gateway.

### Ollama

Bifrost **non ha una rotta passthrough per Ollama**: `/ollama_passthrough/...` non esiste e
`/openai_passthrough` non lo raggiunge (risponde OpenAI con "invalid model ID"). Restano la
rotta unificata e quelle di integrazione con il nome `ollama/<modello>`.

| Controllo | Ollama diretto | Attraverso Bifrost |
| --- | --- | --- |
| Formati capiti | Chat Completions, Messages e Responses | Gli stessi, tutti riscritti da Bifrost |
| Ragionamento in Chat Completions | `reasoning` | `reasoning` più due copie aggiunte da Bifrost (`reasoning_content`, `reasoning_details`) |
| Chiamata di funzione | Sì | Sì |
| `n: 2` | **Una sola scelta**, senza errore | Una sola scelta, senza errore |
| Strumento a testo libero (`custom`) in Responses | Errore 500 | Non provato |
| Ragionamento in Responses | `encrypted_content` presente | **Perso**: diventa testo in chiaro |
| Ragionamento sulla rotta `/anthropic` | `thinking` senza firma | `thinking` con una **firma inventata da Bifrost** |
| Usage | Quello di Ollama | Riscritto nella forma di Bifrost |
| Campo sconosciuto nel corpo | Ignorato da Ollama | Non provato |

Per i modelli locali Bifrost non porta valore (non ci sono chiavi da custodire) e cambia
quello che passa. I tre server locali previsti (Ollama, vLLM, LM Studio) parlano tutti Chat
Completions, quindi l'adattatore nativo `openai-compatible` già previsto dall'[SPI](spi.md)
li copre direttamente. Che `n` venga ignorato è un limite di Ollama, non di Bifrost: le
capacità del deployment devono dichiararlo (`n > 1` solo nativo).

**Rete in sviluppo.** Se Ollama ascolta solo su `127.0.0.1` dell'host, il container di
Bifrost non lo raggiunge. Per provarlo comunque c'è `deploy/dev/compose.ollama.yaml`, che
mette Bifrost nella rete dell'host (solo Linux); nel provider Ollama di Bifrost l'URL base
diventa `http://127.0.0.1:11434`.

**Non verificato:** Google, xAI, vLLM e LM Studio (nessuna chiave o server in questa prova), header
`anthropic-beta` sulla rotta di integrazione con la lista di header ammessi di Bifrost,
blocchi `redacted_thinking`.

## Regole per l'adattatore `bifrost`

1. **Anthropic e OpenAI solo sulle rotte passthrough.** L'adattatore traduce dal modello
   canonico al formato nativo del provider con le
   [mappature](canonical-mappings.md) già specificate (Messages, Responses, Chat
   Completions) e invia a `/<famiglia>_passthrough/...`.
2. **Le altre famiglie remote** (Google, xAI...) passano dalla rotta unificata
   `/v1/chat/completions` con il nome `<provider>/<modello>`. Per ciascuna va verificata la
   fedeltà prima di dichiararne le capacità.
3. **I modelli locali non passano da Bifrost**: Ollama, vLLM e LM Studio usano l'adattatore
   nativo `openai-compatible`.
4. **Mai le rotte di integrazione `/anthropic` e `/openai`**, per via del ripiego
   silenzioso.
5. **Header di risposta in lista bianca.** Verso il client passano solo gli header che il
   gateway decide (`content-type`, i nostri `x-request-id` e `retry-after`); tutto il resto
   si scarta. I limiti di frequenza del provider si leggono nell'adattatore per l'health
   checker, non si inoltrano.
6. **Header di richiesta.** L'adattatore inoltra solo gli header del provider ammessi
   dalla politica di inoltro (per esempio `anthropic-beta` per Claude Code) e non manda
   mai credenziali del client: la chiave la aggiunge Bifrost.
7. **Usage dalla risposta del provider**, letto dal nostro metering (invariante 2).
8. **Versione fissata.** Il docker compose usa una versione precisa. A ogni aggiornamento
   si ripete la verifica con lo script qui sotto prima di cambiare versione.
9. **I rifiuti di Bifrost hanno il loro nome.** Un errore di Bifrost stesso, che arriva
   prima del provider, porta i suoi `extra_fields` e un `type` con il motivo (per esempio
   `virtual_key_required` se la governance di Bifrost esige le sue chiavi virtuali).
   L'adattatore lo riconosce e lo nomina nel messaggio e nel codice dell'errore, invece
   del generico «the provider returned HTTP 401» che fa sospettare la chiave del
   fornitore. Gli errori del provider inoltrati da Bifrost restano generici.
10. **Elenco dei modelli solo per i nomi.** La prova di connessione del piano di controllo
    chiede a Bifrost `GET /v1/models?provider=<nome>` (`gemini` per Google) e ne legge nome,
    `context_length`, `max_output_tokens` e `is_deprecated`, per precompilare i deployment.
    Percorso, nomi dei fornitori e forma della risposta stanno in
    `lgw-adapter-bifrost::catalog`. Bifrost elenca anche i prezzi: non si leggono, perché i
    costi vengono dai nostri listini (invariante 2).
11. **Verso OpenAI, ragionamento e strumenti su Responses.** Su `/v1/chat/completions`
    OpenAI rifiuta `reasoning_effort` insieme agli strumenti funzione sui suoi modelli di
    ragionamento (400, «use /v1/responses or set reasoning_effort to 'none'»), e Claude
    Code chiede il ragionamento a ogni turno. Quando una richiesta tradotta verso OpenAI ha
    ragionamento e strumenti, l'adattatore la traduce in Responses e la manda a
    `/openai_passthrough/v1/responses`, senza stato
    ([regole](canonical-mappings.md#responses-verso-openai); scelta di Michele del
    2026-12-15); senza strumenti o senza ragionamento resta su Chat Completions. Fa
    eccezione `n > 1`, che solo Chat Completions conosce: lì il ragionamento si toglie con
    un avviso `parameter_dropped` sul campo `reasoning`.

**Stato dell'adattatore (2026-12-15).** Con traduzione dal modello canonico: Anthropic verso
`/anthropic_passthrough/v1/messages` e OpenAI verso
`/openai_passthrough/v1/chat/completions` (lo stesso codice di traduzione dell'adattatore
`openai-compatible`), o verso `/openai_passthrough/v1/responses` quando la richiesta ha
ragionamento e strumenti (regola 11). In inoltro fedele: Messages verso Anthropic e
Responses verso OpenAI.
Google e xAI non sono ancora collegati: il nodo risponde `unsupported_feature`.

## Ripetere la verifica

Servono un Bifrost locale con le chiavi inserite dalla sua interfaccia
([development.md](../development.md#bifrost-in-locale)) e l'obbligo di chiavi virtuali spento:

```bash
python3 spec/tools/probe_bifrost.py
```

Lo script fa una ventina di chiamate a modelli piccoli (pochi centesimi), stampa la tabella
dei controlli per le due rotte e fallisce se la rotta passthrough non è fedele. Non legge
né stampa chiavi. Con `--ollama-model nimble:latest` aggiunge i controlli su un modello
Ollama configurato in Bifrost.
