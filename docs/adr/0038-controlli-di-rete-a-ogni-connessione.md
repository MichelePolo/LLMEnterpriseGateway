# ADR-0038: Controlli di rete a ogni connessione

- **Stato:** Accettato
- **Data:** 2026-12-18
- **Decisori:** Michele Polo (scelta e accettazione del 2026-12-18: il nodo parla col piano di controllo
  solo in HTTPS, salvo loopback)

## Contesto

Le regole di uscita valgono per gli indirizzi verso cui il gateway si collega. Sono il
controllo dopo il DNS, i metadati cloud e il link-local sempre vietati, e le reti private
solo dalla lista dell'installazione ([security.md](../security.md)). Oggi le applica il
piano di controllo, con il suo DNS, in due momenti: quando si salva un provider e a ogni
compilazione dello snapshot. Quello che succede dopo resta scoperto:

- **Il nodo.** Si collega ai provider ospitati in casa con un client HTTP qualunque, che
  risolve il nome a ogni connessione. Un nome che al salvataggio puntava a un indirizzo
  pubblico può puntare dopo a `127.0.0.1` o a `169.254.169.254` (DNS rebinding). Il nodo
  può anche stare in un'altra rete, con un altro DNS.
- **Il proxy d'ambiente.** Il client rispetta le variabili `HTTP_PROXY` e `HTTPS_PROXY`:
  con un proxy, la connessione la fa lui, fuori da ogni controllo.
- **Il client OIDC.** Il piano di controllo controlla l'emittente prima di ogni chiamata,
  ma poi il client risolve di nuovo il nome, e la risposta viene letta tutta prima di
  controllarne la dimensione.
- **La distribuzione.** La conferma `304` del long poll non è firmata. Su HTTP in chiaro
  chi sta in mezzo può rispondere `304` all'infinito, e il limite
  `node_max_disconnected_seconds` non scatta mai. Sullo stesso HTTP viaggia anche il token
  del nodo.

La prova di connessione eseguita da un nodo
([ADR-0035](0035-prova-di-connessione-eseguita-da-un-nodo.md)) fa già la cosa giusta: con
il DNS del nodo risolve, controlla e fissa gli indirizzi per la connessione.

## Decisione

**1. Un resolver che applica le regole.** I client che escono verso indirizzi scelti da
un admin usano un resolver DNS loro. Il resolver:
- risolve il nome;
- controlla ogni indirizzo con le regole di uscita (`provider-probe::egress`) per
  l'organizzazione del provider;
- restituisce solo gli indirizzi ammessi.

Il client si collega solo a quelli, senza una seconda risoluzione. Se non ne resta
nessuno, la connessione fallisce con `egress_denied`.

Un indirizzo IP scritto nell'URL non passa dal resolver, quindi si controlla prima della
richiesta con le stesse regole.

**2. Dove vale.**
- Nel nodo, verso i provider ospitati in casa.
- Nel piano di controllo, verso l'emittente OIDC: discovery, JWKS e token.
- La prova di connessione può restare con gli indirizzi fissati o passare al resolver: le
  regole sono le stesse.
- Il sidecar Bifrost è escluso: ha un indirizzo dell'installazione, non scelto da un admin
  di organizzazione. Gli indirizzi dei fornitori non arrivano al nodo, perché Bifrost usa
  quelli suoi.

**3. Le regole arrivano al nodo con lo snapshot.** Lo snapshot porta la lista di uscita
dell'installazione, con le organizzazioni di ogni voce, come già la richiesta della prova.
Uno snapshot che non la porta, cioè di un piano di controllo più vecchio, lascia il nodo
senza controllo, come oggi.

**4. Niente proxy dall'ambiente.** Questi client ignorano le variabili del proxy. Un proxy
d'uscita per le reti aziendali diventerà un'impostazione esplicita, controllata a sua
volta ([open-questions.md](../open-questions.md)).

**5. Redirect e dimensioni.** I redirect restano non seguiti. Le risposte dell'emittente
OIDC si leggono con un tetto di 1 MiB, controllato mentre arrivano.

**6. Nodo e piano di controllo solo in HTTPS, salvo il loopback.** Un nodo con un URL del
piano di controllo in `http://` rifiuta di partire, con un messaggio chiaro. Fanno
eccezione `localhost`, `127.0.0.0/8` e `::1`. Con HTTPS il `304` arriva dal piano di
controllo autenticato, e il token del nodo non viaggia in chiaro.

**Nelle richieste d'inferenza** una connessione rifiutata dalle regole conta come un
errore del provider: categoria `provider_error`, codice `egress_denied`. Il fallback passa
al bersaglio successivo. Il client riceve l'errore normale del dialetto, senza indirizzi né
dettagli della rete.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Indirizzi fissati nello snapshot dal piano di controllo | Fotografa il DNS del piano di controllo: si rompe quando un indirizzo cambia, e un nodo in un'altra rete può risolvere diversamente |
| Controllo solo al salvataggio e alla compilazione | È lo stato attuale, scoperto al DNS rebinding |
| Firmare la conferma `304` | Cambia il contratto della distribuzione e lascia comunque in chiaro il token del nodo e il resto del traffico |
| Rispettare il proxy d'ambiente | Il proxy si collega al posto nostro: il controllo sugli indirizzi non vale più |

## Conseguenze

- Il DNS rebinding verso servizi interni non passa più, né dal nodo né dal piano di
  controllo.
- Una risoluzione DNS per ogni connessione nuova. Il pool delle connessioni ne limita il
  costo, come oggi.
- I server in casa su loopback o in rete locale richiedono ancora una voce nella lista
  dell'installazione.
- Una rete che obbliga a uscire da un proxy non è servita, finché il proxy d'uscita non
  diventa un'impostazione.
- In sviluppo il piano di controllo è su loopback, quindi non cambia niente. Un nodo su
  un'altra macchina richiede HTTPS anche in prova.
- Documenti da aggiornare:
  - [security.md](../security.md), alla riga SSRF;
  - [configuration.md](../spec/configuration.md), per lo snapshot e l'avvio del nodo;
  - [inference-api.md](../spec/inference-api.md), per l'errore;
  - [open-questions.md](../open-questions.md): si chiudono le domande sul DNS rebinding del
    nodo e dell'emittente OIDC e sul `304` non firmato, e si aggiunge quella sul proxy
    d'uscita.
