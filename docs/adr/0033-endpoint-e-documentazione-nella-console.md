# ADR-0033: Endpoint e documentazione d'uso nella console

- **Stato:** Accettato
- **Data:** 2026-12-17
- **Decisori:** Michele Polo (richiesta e scelte del 2026-12-17)

## Contesto

Chi usa il gateway deve sapere a quale indirizzo puntare le CLI e le applicazioni, con
quale percorso e con quale chiave. Oggi la console non lo dice da nessuna parte: gli
endpoint stanno nel contratto ([inference.yaml](../../spec/openapi/inference.yaml)) e la
configurazione dei client in [clients.md](../clients.md), due documenti del repository
scritti per chi sviluppa il gateway.

La console non può dedurre l'indirizzo dei nodi. Console e nodi stanno su indirizzi
diversi: sul PC la console è su `localhost:9173` e il nodo su `127.0.0.1:9088`, e con più
nodi (fase 7.4) i client chiamano un bilanciatore. `GATEWAY_PUBLIC_URL` è l'indirizzo del
piano di controllo, per i redirect OIDC, non quello dei nodi.

## Decisione

**L'indirizzo a cui i client chiamano il gateway è un'impostazione d'installazione,
`gateway_url`.** La console lo mostra in una pagina Endpoint, alla creazione di una chiave e
negli esempi di una documentazione d'uso integrata, resa con mdlib-pure.

- **Impostazione.** `gateway_url` sta nelle impostazioni d'installazione: solo l'admin
  d'installazione la scrive. Deve essere un URL assoluto `http` o `https`, senza credenziali,
  query o frammento, e si salva senza la barra finale. Può contenere un percorso, per un
  gateway pubblicato dietro un prefisso. Non entra nello snapshot: ai nodi non serve.
- **Lettura per tutti.** `GET /installation/client-access` la restituisce a ogni utente
  collegato, che deve poter configurare i propri client. Se non è impostata il valore è
  `null`: la console mostra un segnaposto al posto dell'indirizzo e un avviso che dice chi
  la imposta.
- **Installazione.** `lgw-local` la imposta all'installazione con l'indirizzo del nodo.
- **Pagina Endpoint.** Gli endpoint sono raggruppati per caso d'uso:
  - Claude Code e SDK Anthropic;
  - Codex e Responses;
  - CLI e applicazioni OpenAI-compatibili;
  - embeddings;
  - scoperta dei modelli.

  Ogni gruppo mostra l'indirizzo base da configurare e gli URL completi, ognuno con il suo
  tasto copia. L'elenco vive nella console. I percorsi sono controllati in compilazione
  contro i tipi generati da `inference.yaml`: un percorso che il contratto non ha non
  compila.
- **Creazione di una chiave.** Accanto alla chiave, mostrata una volta sola, compaiono l'URL
  del gateway e gli indirizzi per Claude Code, Codex e i client OpenAI-compatibili, ognuno
  copiabile, con il collegamento alla pagina Endpoint. La chiave non viene copiata dentro
  blocchi di configurazione: resta in un solo punto dello schermo.
- **Documentazione d'uso.** È una pagina della console, aperta dall'icona in alto a destra
  accanto a lingua, tema e account. Le guide sono file Markdown in italiano e inglese,
  inclusi nella build della console. Sono scritte per chi usa il gateway, non per chi lo
  sviluppa:
  - introduzione;
  - Claude Code;
  - Codex;
  - CLI e SDK OpenAI-compatibili;
  - SDK Anthropic;
  - modelli, chiavi, limiti ed errori.

  Gli esempi contengono l'URL vero al posto del segnaposto `{{gateway_url}}`, che le guide
  scrivono solo dentro il codice, così un URL non viene mai letto come Markdown.
- **mdlib-pure.** Le guide le rende mdlib-pure: zero dipendenze, CommonMark e GFM, HTML
  grezzo spento, URL `javascript:` bloccati. L'uscita sono elementi React, senza
  `dangerouslySetInnerHTML`, quindi compatibile con la Content-Security-Policy della 7.3.
  mdlib-pure scrive HTML semantico senza classi; gli stili stanno sul contenitore della
  guida, come varianti Tailwind sui discendenti, con i soli ruoli della palette semantica
  ([ADR-0017](0017-console-shadcn-palette-semantica.md)). Gli avvisi GFM (`> [!NOTE]`)
  passano da un renderer della console, per titoli tradotti e colori della palette.
  La libreria sta in un chunk suo, che si carica con la pagina della documentazione. Non è
  ancora sul registro npm: si installa dal tarball della release GitHub, con l'impronta nel
  `package-lock.json`.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Indirizzo dedotto dal browser | Sbagliato appena console e nodi non stanno sullo stesso indirizzo, cioè sul PC e dietro un bilanciatore |
| Parametro d'avvio della console o del nodo | Un file di configurazione in più, contro l'invariante 3; con più nodi l'indirizzo giusto è quello del bilanciatore |
| `gateway_url` dentro `GET /me` | `/me` descrive l'utente e i suoi permessi; l'indirizzo è un fatto dell'installazione |
| Documentazione renderizzata dalla cartella `docs/` del repo | Scritta per chi sviluppa il gateway, solo in italiano, con dettagli interni |
| Riferimento API generato dal contratto (Redoc, Swagger UI) | Michele ha scelto le guide d'uso; un riferimento completo pesa sulla console e si può aggiungere dopo |
| react-markdown e l'ecosistema unified | Decine di dipendenze transitive contro le zero di mdlib-pure, che fa lo stesso lavoro |
| Blocchi di configurazione con la chiave dentro, alla creazione | La chiave comparirebbe in più punti dello schermo; Michele ha scelto solo gli URL |

## Conseguenze

- Una CLI si configura dalla console: indirizzo, percorsi e guida stanno nello stesso posto.
- Le guide nella console sono un secondo testo da tenere allineato a
  [clients.md](../clients.md). Quando cambia il modo di configurare un client si aggiornano
  entrambi, nello stesso commit.
- Finché mdlib-pure non è sul registro npm, un aggiornamento passa da un nuovo tarball.
- Documenti aggiornati: [admin-api.md](../spec/admin-api.md),
  [dashboard.md](../dashboard.md), [daily-use.md](../daily-use.md),
  [clients.md](../clients.md), [development.md](../development.md#console),
  [roadmap](../roadmap.md).
