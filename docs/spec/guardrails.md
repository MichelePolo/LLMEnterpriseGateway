# Specifica: guardrail

**Stato: fatta con la fase 9.2. Le regole si configurano dall'Admin API e dalla console,
e i nodi le applicano alle richieste e alle risposte**
([ADR-0063](../adr/0063-guardrail-sul-contenuto.md),
[schema](../../spec/schemas/guardrails/0.1/vectors.schema.json),
[valutatore di riferimento](../../spec/tools/guardrails.py),
[casi di prova](../../spec/fixtures/guardrails/0.1/vectors.json)). Il nodo deve dare la
risposta del valutatore di riferimento per ogni caso.

Un guardrail è una regola che cerca qualcosa nella richiesta o nella risposta e, se lo trova,
segnala, tiene la richiesta in casa o blocca. Non modifica mai il testo e non chiama modelli.
Le policy Cedar dicono chi va dove; i guardrail dicono che cosa passa.

## La regola

```json
{
  "name": "iban-in-casa",
  "check": {"type": "detectors", "detectors": ["iban", "card"]},
  "on": ["request"],
  "action": "local"
}
```

| Campo | Contenuto |
| --- | --- |
| `name` | Minuscole, cifre e trattini, al massimo 48 caratteri; unico nel suo livello. Lo legge chi riceve l'errore: niente dati riservati |
| `check` | Che cosa cerca ([sotto](#i-controlli)) |
| `on` | `request`, `response` o tutti e due |
| `action` | `flag`, `local` (solo con `on: ["request"]`) o `block` |

Un livello ha al massimo 32 regole. A una richiesta si applicano insieme quelle di
organizzazione, progetto e chiave; alla chat della console quelle di organizzazione e
progetto. Se ne scattano più d'una vale l'azione più severa: `block`, poi `local`, poi `flag`.
Un livello può quindi solo aggiungere controlli, mai toglierne.

## I controlli

**`detectors`**: riconoscitori predefiniti.

| Nome | Che cosa riconosce |
| --- | --- |
| `secret` | Prima riga di una chiave privata PEM, JWT, `Bearer` con un token, chiavi API di formati noti (OpenAI, Anthropic, AWS, Google, GitHub, GitLab, Slack e quelle del gateway) |
| `email` | Indirizzi email |
| `iban` | IBAN con le cifre di controllo giuste |
| `card` | Da 13 a 19 cifre con la cifra di controllo giusta, e con prefisso e lunghezza di Visa, Mastercard, American Express, Diners, Discover, JCB o UnionPay. Tutte attaccate, o a gruppi come sulla carta: quattro cifre, poi gruppi da tre a sei. La riconosce anche in mezzo ad altri numeri, per esempio seguita dalla scadenza |
| `phone` | Numeri con prefisso internazionale, da 8 a 15 cifre |

Sono quelli della [redazione dei payload](../security.md), con due differenze volute: per una
chiave privata basta la prima riga, e una carta deve appartenere a un circuito. La redazione
resta più larga, perché un falso positivo lì non ferma niente.

**`pattern`**: un'espressione regolare dell'organizzazione, al massimo 512 caratteri, nella
sintassi della crate `regex` di Rust: tempo lineare, niente backreference né lookaround.
L'Admin API rifiuta con `422 guardrail_invalid` quella che non si compila, che compilata
supera 1 MiB o che trova anche il testo vuoto. Un'organizzazione ne ha al massimo 64 diverse,
sommando i livelli: ogni nodo le tiene in memoria tutte, per tutte le organizzazioni. È configurazione in chiaro: non va usata per
elencare i dati da proteggere.

**`tools`**: con `allow`, scatta per ogni strumento fuori dall'elenco; con `deny`, per ogni
strumento dentro. Al massimo 64 nomi, e un nome può finire con `*`. Sulla richiesta guarda gli
strumenti dichiarati, sulla risposta quelli che il modello chiama. Per uno strumento eseguito
dal provider `deny` guarda sia il nome sia il tipo, con le sue versioni: `web_search` vieta
anche `web_search_20260318` e `web_search_preview`.
`allow` guarda il tipo, e accetta il nome solo se è il tipo senza la data: il nome lo
scrive il client, ma è il tipo a dire che cosa farà il provider.

Uno strumento in un `namespace` di Responses ha il nome appiattito, `namespace__nome`, come
negli altri dialetti: `mcp__github__*` vale per Claude Code e per Codex. Codex però scrive `_` al
posto di `-` nel nome del server: per un server `my-wiki` servono `mcp__my-wiki__*` e
`mcp__my_wiki__*`.

Un server MCP remoto di Responses (`type: "mcp"`) offre tutti gli strumenti
`mcp__<server_label>__…`, e `deny` scatta se ne vieta anche uno solo. Ma l'etichetta la scrive il
client, accanto all'indirizzo che vuole: per vietare davvero i server remoti si vieta `mcp`, e
`allow` li accetta solo con `mcp`. I server MCP di Messages il gateway li rifiuta già.

Le CLI di coding dichiarano sempre tutti i loro strumenti: per loro un divieto ha senso solo
sulla risposta.

## La richiesta

Il nodo valuta le regole dopo aver letto la richiesta e prima di calcolare il piano, su Chat
Completions, Messages, Responses, embedding, `count_tokens` e
[anteprima](inference-api.md#anteprima). Un corpo oltre 64 KiB si legge su un thread a parte, al
massimo uno ogni due core: il controllo viene prima dei rate limit e non deve rallentare gli altri.

**Che testo legge.** `detectors` e `pattern` leggono il corpo **come è arrivato**, non la forma
canonica: ogni valore stringa del JSON, uno per uno, e ogni numero intero scritto come testo.
Quindi anche istruzioni di sistema, risultati e argomenti degli strumenti, descrizioni e i
campi che il gateway non conosce, che nell'inoltro fedele partono lo stesso. I nomi dei campi
non si leggono. Gli argomenti degli strumenti, e spesso i loro risultati, sono JSON dentro una stringa: un testo
con una `\` si legge sia com'è sia con gli escape decodificati, e vale il numero più alto di
corrispondenze. In `"\nIT60…"` la `n` non deve nascondere l'IBAN. Si decodifica una volta sola.

**Che cosa non può leggere.** Se il corpo ne contiene, e c'è una regola sul testo, il nodo lo
dichiara:

| `unread` | Contenuto |
| --- | --- |
| `image`, `document` | Byte o indirizzo del file. L'indirizzo, il titolo e il nome si leggono; un documento di solo testo si legge tutto |
| `encrypted` | Contenuto cifrato dal provider: firma dei blocchi di ragionamento, `redacted_thinking`, `encrypted_content` |
| `tokens` | Token già calcolati, sugli embedding |

**Che cosa succede.**

| Azione | Effetto |
| --- | --- |
| `flag` | La richiesta prosegue |
| `local` | Come il vincolo [`local`](inference-api.md#vincoli-della-richiesta): il piano perde le destinazioni remote. Se non ne resta nessuna, `400 guardrail_blocked` |
| `block` | `400 guardrail_blocked`. Nessun provider riceve niente |

`guardrail_blocked` è un codice della categoria `content_filter`. Non è ritentabile
(`x-should-retry: false` nel dialetto Anthropic) e non fa fallback. Il messaggio dice livello e
nome della regola, mai il testo trovato. La richiesta bloccata non consuma rate limit né
budget.

## La risposta

Le regole leggono testo, ragionamento, rifiuti, argomenti degli strumenti (con gli escape
decodificati) e quello che entra ed esce dagli strumenti eseguiti dal provider, da qualunque
destinazione arrivino. Il riassunto del ragionamento è un testo a sé. Di uno strumento
chiamato si conosce solo il nome, quindi una regola sul tipo (`web_search_20260318`) ha senso
solo sulla richiesta.

- **Risposta intera:** si controlla prima di mandarla. Un blocco dà `400 guardrail_blocked`;
  consumo e costo si contano, perché il provider ha lavorato.
  La ricevuta ha `attempts=1`, e non si prova un'altra destinazione.
- **Stream:** si controlla ogni evento prima di mandarlo. Quello che completa la violazione non
  parte. Al suo posto parte l'evento d'errore del dialetto, con lo stesso codice, e il nodo
  chiude la connessione verso il provider. Quello che era già partito resta al client. Il
  consumo si stima come per uno stream interrotto dal client.

Nello stream di Responses l'evento è `response.failed` con il codice `invalid_prompt`, non
`guardrail_blocked`: il `200` è già partito, e Codex ripete fino a cinque volte la richiesta
dopo un codice che non conosce. `invalid_prompt` è di OpenAI e per Codex è definitivo. Il
messaggio dice comunque la regola, ed evento di consumo e ledger non cambiano.

Per ogni blocco e ogni regola il nodo tiene gli ultimi 4096 caratteri: una corrispondenza più
lunga sfugge. Dopo una corrispondenza ricomincia da lì, così un indirizzo che cresce con
l'evento dopo conta una volta sola.

Nell'inoltro fedele, se una regola guarda le risposte, il nodo manda al client solo eventi SSE
interi, con gli stessi byte del provider. Senza regole sulle risposte passa i pezzi come
arrivano. Con una regola sulle risposte, quello che il nodo non sa leggere (un corpo o un
evento che non è JSON) non passa: `provider_error`.

## Le chiamate MCP

Le stesse regole valgono sulle chiamate ai server MCP registrati
([fase 9.3](../roadmap.md#fase-93-gateway-mcp-fatta)): `request` legge gli argomenti, `response` il
risultato, `local` ammette solo i server in casa e `tools` toglie uno strumento dall'elenco e ne
ferma la chiamata ([mcp.md](mcp.md#guardrail)). Una regola `tools` con `on: ["response"]`, quella
adatta alle CLI, vale quindi due volte: quando il modello chiede lo strumento e quando la CLI lo
chiama.

## Che cosa resta scritto

- **[Ricevuta](inference-api.md#ricevuta)**, anche firmata: in `guardrails` le regole scattate
  sulla richiesta e quello che non è stato letto. Una richiesta bloccata ha la ricevuta, con
  `attempts=0`.
- **Evento di consumo** (0.1.8) e **ledger**: `guardrails.matches`, con livello, regola, azione,
  lato e numero di corrispondenze, comprese quelle sulla risposta, e `guardrails.unread`.
- **Mai:** il testo trovato, la sua posizione, la sua impronta.

## Configurazione

`GET` e `PUT` su `.../guardrails` di organizzazione, progetto e chiave
([Admin API](admin-api.md#risorse)). La risposta ha in `rules` le regole del livello e in
`inherited` quelle dei livelli sopra, che non si cambiano da lì. La chiave che nasce da una rotazione ha le regole di quella che sostituisce.
Arrivano ai nodi con lo snapshot 0.12 ([configurazione](configuration.md#snapshot)).

## Limiti da conoscere

- **Le conversazioni restano segnate.** Un client rimanda ogni volta tutta la storia: un testo
  che blocca una richiesta blocca anche le successive, finché non si apre una sessione nuova.
  Allo stesso modo `local` tiene in casa il resto della conversazione.
- **Non ferma chi vuole aggirarlo:** base64, lettere separate, testo spezzato fra due blocchi,
  un campo JSON ripetuto.
- **Uno stream interrotto si può riprovare.** `guardrail_blocked` non è ritentabile, ma a
  stream iniziato il `200` è già partito e alcuni client rimandano da soli la richiesta:
  ogni volta il provider lavora, e il consumo si conta. Claude Code 2.1.358 riprova due
  volte senza stream; Codex 0.180 si ferma alla prima ([sopra](#la-risposta)).
- **Le citazioni non si leggono:** il testo che il provider riporta da una fonte dentro
  `citations` (Messages) o `annotations` (Responses). La risposta che le contiene sì.
- **Un tipo di blocco o di evento che il gateway non conosce ancora** passa senza essere
  letto, nell'inoltro fedele: è la regola di quella modalità.
- **Un server MCP remoto di Responses**, sulla risposta, è lo strumento `mcp`: si vieta con
  quel nome.
- **`email` e `phone` scattano spesso** nel codice sorgente, e `email` quasi sempre con le CLI
  di coding, che mettono indirizzi nelle istruzioni di sistema.
- Conviene cominciare con `flag`, guardare i numeri e poi passare a `local` o `block`.
