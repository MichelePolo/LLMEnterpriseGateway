# ADR-0032: Credenziali dei provider iniettate dal nodo, cifrate per nodo nello snapshot

- **Stato:** Accettato
- **Data:** 2026-12-17
- **Decisori:** Michele Polo (scelte del 2026-12-17, all'inizio della fase 7.2: iniezione per
  richiesta e cifratura per nodo)

## Contesto

Dalla 6.1 la credenziale di un provider si salva cifrata nel database, ma i nodi non la
ricevono.

- **Famiglie servite da Bifrost.** Bifrost aggiunge la chiave inserita a mano nella sua
  interfaccia: una sola per famiglia, uguale per tutte le organizzazioni. È contro
  l'invariante 6, e i costi finiscono sull'account sbagliato presso il fornitore. Anche la
  prova di connessione verifica la chiave di Bifrost, non quella salvata.
- **Provider ospitati in casa** (adattatore `openai_compatible`). Non ricevono né la
  credenziale né gli `extra_headers`, quindi un vLLM avviato con `--api-key` non si può
  usare.

Bifrost è un sidecar di ogni nodo, e il piano di controllo non chiama i nodi
([ADR-0014](0014-distribuzione-snapshot-pull.md)): in ogni soluzione la credenziale deve
arrivare sul nodo. Deve stare anche nella copia su disco, perché un nodo riparte da lì senza
piano di controllo ([ADR-0031](0031-compatibilita-snapshot-ed-eta-massima.md)). Su disco non
deve mai essere in chiaro.

**Verifica di Bifrost v2.9.1** (2026-12-17). Dietro un Bifrost di prova c'era un server finto
che registra la credenziale ricevuta. In Bifrost erano memorizzate chiavi `stored-*`, nelle
richieste c'erano chiavi dirette `direct-*`.

| Rotta usata dal gateway | Con `x-bf-direct-key: true` |
| --- | --- |
| `/openai_passthrough/v1/chat/completions`, `/responses`, `/embeddings` | Arriva la chiave diretta (`Authorization: Bearer`) |
| `/anthropic_passthrough/v1/messages` | Arriva la chiave diretta (`x-api-key`) |
| `/v1/chat/completions` con `openai/`, `xai/`, `gemini/` | Arriva la chiave diretta; per Gemini Bifrost converte anche un `Bearer` in `x-goog-api-key` |
| `GET /v1/models?provider=` per le quattro famiglie | Arriva la chiave diretta |

Gli header `x-bf-*` non arrivano al fornitore. Sulle rotte di inferenza, con la chiave
diretta Bifrost risponde `x-bifrost-routing-info-key: header-provided`, con una chiave
memorizzata ne dà il nome; l'elenco dei modelli quell'header non lo manda. La verifica ha
mostrato anche due comportamenti da tenere fuori:

- con `allow_direct_keys` spento e chiavi memorizzate, Bifrost ignora la chiave diretta e
  usa la sua **senza dirlo**;
- senza chiavi memorizzate, una richiesta senza chiave diretta riceve
  `400 no_key_supports_model`.

Le chiavi dirette sono state tolte da Bifrost nella v1.5 e rimesse nella v1.5.6
([changelog](https://docs.getbifrost.ai/changelogs/v1.5.6)).

## Decisione

1. **Il nodo inietta la credenziale a ogni richiesta.** Scelta di Michele.
   - Verso Bifrost l'adattatore manda `x-bf-direct-key: true` e la chiave nell'header della
     famiglia:
     - `Authorization: Bearer` per OpenAI e xAI;
     - `x-api-key` per Anthropic;
     - `x-goog-api-key` per Google.
   - Bifrost non conserva chiavi: `client.allow_direct_keys: true` e nessuna chiave
     memorizzata per le famiglie servite dal gateway. La sua interfaccia non serve più per le
     chiavi.
   - Quando ha mandato una chiave diretta su una rotta di inferenza, l'adattatore controlla
     che la risposta porti `x-bifrost-routing-info-key: header-provided`. Un altro valore
     vuol dire che Bifrost ha usato una chiave sua. In quel caso l'adattatore non passa la
     risposta: risponde con l'errore del provider `bifrost_direct_keys_disabled` e lo scrive
     nel log. Il controllo avviene sugli header, prima di inoltrare lo stream.
   - L'elenco dei modelli, usato solo dalla prova di connessione, non porta quell'header.
     Lì protegge la configurazione di Bifrost senza chiavi memorizzate, che rifiuta invece di
     usare una chiave sua.
   - `no_key_supports_model` diventa `provider_not_configured`, come i rifiuti di Bifrost
     della regola 9 di [bifrost.md](../spec/bifrost.md).
   - Verso un provider ospitato in casa l'adattatore manda la credenziale come
     `Authorization: Bearer` e gli `extra_headers` a ogni richiesta.
   - Un provider senza credenziale non riceve chiavi dal nodo. Passando da Bifrost funziona
     solo se Bifrost ha chiavi proprie, condivise da tutta l'installazione: la console lo
     dice, e la guida d'installazione configura Bifrost senza chiavi.
   - La prova di connessione del piano di controllo usa la stessa credenziale, quella salvata
     o quella appena scritta nel modulo, con gli stessi header del nodo.
   - Il fallback resta nostro: Bifrost usa la chiave diretta anche per i suoi tentativi sullo
     stesso provider, e i suoi fallback il gateway non li usa.

2. **Le credenziali viaggiano nello snapshot cifrate per ogni nodo.** Scelta di Michele.
   - Lo snapshot 0.7 aggiunge `secrets`, un JWE (RFC 7516) in serializzazione JSON generale.
     È un solo contenuto cifrato con `A256GCM` e una chiave del contenuto, con un destinatario
     per ogni nodo attivo: `alg: A256KW`, `kid` uguale all'id del nodo.
   - Il contenuto è un documento JSON con il suo JSON Schema: la credenziale di ogni provider
     dello snapshot, per id del provider.
   - Gli `extra_headers` vanno nello snapshot in chiaro, in `providers[].extra_headers`:
     l'Admin API li definisce come valori non segreti.
   - La chiave con cui il nodo apre il JWE deriva dal suo token: HKDF-SHA256 (RFC 5869) sul
     token, con salt e `info` fissi. Il piano di controllo la calcola alla creazione del
     nodo, l'unico momento in cui vede il token in chiaro, e la conserva cifrata con la chiave
     master accanto all'hash del token. Il nodo la calcola da `GATEWAY_NODE_TOKEN`: nessun
     parametro di avvio nuovo.
   - Il nodo non conosce il proprio id: trova la sua voce provando i destinatari, perché
     A256KW (RFC 3394) verifica l'integrità e con un'altra chiave fallisce. Il `kid` serve al
     piano di controllo e ai log.
   - Il nodo apre `secrets` quando carica lo snapshot, dal disco o dal piano di controllo, e
     tiene le credenziali solo in memoria. La copia su disco le conserva cifrate, quindi un
     riavvio senza piano di controllo serve con le credenziali.
   - Un nodo che non riesce ad aprire `secrets` (non è tra i destinatari, o ha un token
     diverso) applica comunque lo snapshot. I provider con credenziale rispondono
     `provider_not_configured` su quel nodo, gli altri funzionano, e il nodo lo scrive nel log
     a ogni snapshot.
   - Un nodo revocato non è più tra i destinatari, quindi non legge le credenziali degli
     snapshot successivi. Quelle degli snapshot che ha già restano leggibili: chi revoca un
     nodo forse compromesso deve anche ruotare le credenziali.
   - La chiave del contenuto cambia solo quando cambiano le credenziali o i destinatari:
     ricompilare senza cambiamenti non pubblica uno snapshot nuovo.
   - Registrare o revocare un nodo ricompila lo snapshot.
   - I nodi registrati prima della 0.7 non hanno la chiave derivata e vanno registrati di
     nuovo, con un token nuovo. Fino ad allora ricevono gli snapshot ma non leggono le
     credenziali.

3. **Compatibilità** ([ADR-0031](0031-compatibilita-snapshot-ed-eta-massima.md)). L'assenza di
   `secrets` e di `extra_headers` vale il comportamento della 0.6: nessuna chiave dal nodo e
   nessun header in più.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Configurazione del sidecar generata dal piano di controllo: il nodo scrive le chiavi in Bifrost con la sua API di gestione | Bifrost ragiona per famiglia, non per provider di un'organizzazione: servirebbero provider personalizzati o chiavi virtuali di Bifrost per ogni nostro provider. Lo stato va riconciliato, la chiave ha una seconda copia nel database di Bifrost (in chiaro di default) e la strada non serve ai provider ospitati in casa |
| Una chiave dell'installazione come parametro di avvio di ogni nodo | Un segreto in più per nodo; un nodo revocato che la conserva legge anche gli snapshot successivi; ruotarla tocca tutti i nodi |
| Segreti scaricati a parte e tenuti solo in memoria | Un nodo riavviato senza piano di controllo resterebbe senza credenziali, contro l'ADR-0031 e l'invariante 5 |
| Chiave del nodo derivata dall'hash del token, che il piano di controllo già conserva | Chi legge il database senza la chiave master potrebbe derivarla e, con una copia dello snapshot, leggere le credenziali |
| La chiave del nodo derivata anche dal suo id | Il nodo non conosce il proprio id: dovrebbe riceverlo dal piano di controllo e ricordarlo su disco. Provare i destinatari costa pochi microsecondi |
| Un formato di cifratura nostro | Contro l'invariante 8: JWE è lo standard per un contenuto cifrato per più destinatari |
| Fidarsi di Bifrost senza controllare quale chiave ha usato | La verifica ha mostrato che con le chiavi dirette spente Bifrost usa la sua senza dirlo |

## Conseguenze

- Ogni provider di un'organizzazione usa la sua chiave, e i costi finiscono sul suo account.
  I provider ospitati in casa con `--api-key`, e i proxy che vogliono un header, funzionano.
- Snapshot 0.7 con `secrets` e `providers[].extra_headers`, più lo schema del contenuto di
  `secrets`. Una migrazione aggiunge ai nodi la chiave derivata.
- Configurazione di Bifrost: `allow_direct_keys` acceso e nessuna chiave, sia nel compose di
  sviluppo sia nel pacchetto della 7.5.
- Sul PC il passaggio va fatto in ordine:
  1. credenziali salvate dall'Admin API;
  2. nodo registrato di nuovo;
  3. chiavi dirette accese in Bifrost;
  4. chiavi tolte dall'interfaccia di Bifrost.

  Lo descrive [daily-use.md](../daily-use.md).
- La verifica delle chiavi dirette entra in `spec/tools/` e si ripete a ogni aggiornamento di
  Bifrost (regola 8 di [bifrost.md](../spec/bifrost.md)), perché le chiavi dirette sono già
  state tolte una volta.
- Documenti da aggiornare:
  - [bifrost.md](../spec/bifrost.md) (regole 6 e 9, nuova regola sulle chiavi dirette);
  - [configuration.md](../spec/configuration.md);
  - [security.md](../security.md);
  - la descrizione della credenziale in `spec/openapi/admin.yaml`;
  - [open-questions.md](../open-questions.md) (le due voci della 7.2 sulle credenziali);
  - la roadmap.
