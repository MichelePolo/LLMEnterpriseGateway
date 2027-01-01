# ADR-0067: Proxy aziendale in uscita

- **Stato:** Accettato
- **Data:** 2027-01-01 (accettato lo stesso giorno)
- **Decisori:** Michele Polo (scelte del 2027-01-01: opzione dell'installazione e non della
  console; una regola sola per chi passa dal proxy; dal proxy solo in `https`); dettagli
  proposti dall'agente

## Contesto

Da molte reti aziendali si esce solo attraverso un proxy HTTP. Oggi un'installazione lì
dentro non funziona: l'[ADR-0038](0038-controlli-di-rete-a-ogni-connessione.md) fa ignorare
le variabili d'ambiente del proxy ai client verso indirizzi scelti da un admin, perché con un
proxy la connessione la fa lui, fuori dal controllo dopo il DNS. Lo stesso ADR rimanda a
un'impostazione esplicita.

Fatti che limitano le scelte:

- **Serve prima dell'Admin API.** `lgw` scarica rilasci e controlla le immagini prima che
  esista un piano di controllo. Il proxy è un fatto della rete dell'host, e due nodi in due
  reti possono averne due diversi.
- **Il nome lo risolve il proxy.** In queste reti il DNS interno spesso non conosce i nomi
  pubblici, quindi il nostro controllo sugli indirizzi può non avere niente da controllare.
- **I client non sono coerenti.** Quelli verso il piano di controllo, il collector e gli
  scaricamenti di `lgw` seguono già le variabili d'ambiente, senza che nessuno l'abbia deciso.

Su Bifrost v2.9.1, provato il 2027-01-01 in contenitori usa e getta su una rete senza uscita:

| Prova | Esito |
| --- | --- |
| Solo `HTTPS_PROXY` nell'ambiente | I provider **ignorano il proxy** e provano a uscire diretti. Lo usa solo il download del listino |
| `proxy_config: {"type": "environment"}` su ogni provider, con `HTTPS_PROXY` | Passthrough di Anthropic e OpenAI, xAI e Google passano dal proxy, credenziali comprese. Provato lo streaming di Anthropic e xAI |
| Lo stesso file, senza variabili | Uscita diretta, come oggi: il file può restare uno solo |
| Nessun DNS esterno | Bifrost **non parte**: scarica il listino da `getbifrost.ai` e, se non riesce, si ferma |
| `framework.pricing` con un listino minimo di tipo `file://` | Parte senza rete, ma **cambia le richieste**: il listino porta anche le capacità dei modelli. A Gemini arrivano le penalità che altrimenti Bifrost toglie, e a xAI non arriva più un budget di ragionamento tradotto |
| Listino vero, con `HTTPS_PROXY` e il nome `getbifrost.ai` scritto negli host del container | Lo scarica attraverso il proxy e parte. Il DNS locale serve solo a un controllo che Bifrost fa prima: la connessione la apre il proxy, con il nome |
| `SSL_CERT_FILE` con una CA privata | Accetta i certificati di quella CA e ancora quelli pubblici |

## Decisione

Il proxy è un'**opzione dell'installazione**, data a `lgw`, che la scrive a tutti i
componenti. Le regole di uscita decidono prima chi passa dal proxy e chi no.

**1. Dove si imposta.** `lgw install` e `lgw check` accettano `--outbound-proxy <URL>`
(`http` o `https`, senza credenziali), `--outbound-proxy-auth-file <file>` (`utente:password`)
e `--outbound-ca <file>`. `lgw upgrade` conserva i valori registrati e permette di cambiarli
o toglierli, come per il collector delle tracce. Le credenziali stanno solo in `secrets/`.
Nodo e piano di controllo le ricevono con parametri d'avvio propri, non con `HTTPS_PROXY`.
È un'eccezione dichiarata all'invariante 3: come l'URL pubblico, è un dato che serve prima
che la dashboard esista. La console non lo modifica.

**2. Chi passa dal proxy.** Una regola sola, per tutti i client del nodo e del piano di
controllo, compresi il client OIDC, i server MCP e il collector:

| Destinazione | Strada |
| --- | --- |
| Metadati cloud e link-local | Rifiutata, sempre |
| Indirizzo interno ammesso dalla lista di uscita | Diretta, con il resolver dell'ADR-0038 |
| Indirizzo interno non in lista | Rifiutata |
| Indirizzo pubblico | Proxy, solo in `https` |
| Nome che il DNS locale non conosce | Proxy, solo in `https` e salvo i nomi del punto 3 |

La lista di uscita fa quindi anche da `no_proxy`: una voce in lista, anche pubblica, si
raggiunge diretta. Non c'è un secondo elenco da tenere allineato. Se un nome risolve a più
indirizzi e anche uno solo è vietato, non passa dal proxy. Il piano di controllo e il
collector non li sceglie un admin dalla console: per loro un indirizzo interno è diretto
anche senza voce in lista.

**3. Che cosa resta vietato quando il nome lo risolve il proxy.** Il proxy fa una ricerca DNS
sua, e noi non vediamo a quale indirizzo si collega. Chi controlla un dominio può dare un
indirizzo pubblico a noi e uno interno al proxy, quindi il controllo del nome non basta.
Valgono insieme tre regole:

- **Dal proxy si passa solo in `https`.** Il server deve dimostrare con un certificato di
  essere quel nome. Un server interno non può farlo per il dominio di un altro, e la
  connessione si interrompe prima che partano richiesta e credenziali. Un server pubblico in `http` si può ancora
  raggiungere direttamente, con una voce nella lista di uscita.
- **Gli indirizzi si controllano lo stesso**, prima del `CONNECT`: quelli scritti nell'URL e,
  se il DNS locale risponde, quelli del nome.
- **I nomi chiaramente interni si rifiutano** se il DNS locale non li conosce: quelli senza
  punto e quelli che finiscono in `.internal`, `.local`, `.localhost` o `.home.arpa`.

Restano scoperti due casi. Dagli errori un admin può capire se un indirizzo interno risponde
al proxy. E un servizio interno con un nome dell'azienda (`vault.azienda.example`) e un
certificato valido, magari della CA aggiunta con `--outbound-ca`, si raggiunge dal proxy se il
DNS locale non conosce quel nome o non risponde in due secondi. Non rifiutiamo i nomi senza
risposta, perché in queste reti il DNS spesso non risponde proprio per quelli pubblici.
Servono quindi due condizioni, scritte nella guida: l'host usa un DNS che conosce i nomi
interni, e il proxy rifiuta le destinazioni interne. Se il proxy ispeziona il TLS, il certificato del server lo controlla lui, e ci si fida
di quel controllo. Lo dichiariamo in [security.md](../security.md).

**4. Mai un ripiego diretto.** Con il proxy spento o che rifiuta, la richiesta fallisce con
un codice suo (`proxy_unreachable`, `proxy_refused`) e vale il fallback normale fra i
bersagli. L'indirizzo del proxy non finisce nella risposta al client.

**5. Bifrost.** Il file della configurazione porta sempre `proxy_config` di tipo
`environment` su ogni provider, e le variabili si scrivono solo quando c'è un proxy. Un nuovo provider
nel file senza `proxy_config` fa fallire un test. Il listino resta quello vero, perché decide
anche come Bifrost traduce le richieste per Google e xAI, e passa dal proxy: con un proxy il
container riceve per `getbifrost.ai` un indirizzo riservato alla documentazione (RFC 5737),
che supera il controllo di Bifrost e a cui non si collega nessuno. Il proxy deve lasciar
passare `getbifrost.ai`, e `lgw check` lo prova.

**6. CA aziendale.** I proxy che ispezionano il TLS presentano certificati di una CA
dell'azienda. `--outbound-ca` la **aggiunge** a quelle di sistema, per tutti i componenti.
Non esiste un'opzione per saltare la verifica. La guida dice che un proxy del genere legge
prompt, risposte e credenziali dei provider.

**7. `lgw` e quello che non è nostro.** `lgw` usa il proxy registrato per rilasci e registry.
Le chiamate all'installazione stessa, su loopback, sono sempre dirette. Le immagini le scarica
Docker, che ha la sua configurazione del proxy: `lgw check` lo dice e la guida spiega come
impostarla. Se l'ambiente ha `HTTPS_PROXY` e manca `--outbound-proxy`, `check` e `install`
avvisano invece di indovinare. Un proxy su loopback si rifiuta, perché il container di
Bifrost non lo raggiunge.

**Fuori da questa fase:** SOCKS, file PAC, autenticazione NTLM o Kerberos, un proxy diverso per
organizzazione.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Impostazione nell'Admin API, portata ai nodi con lo snapshot | Arriva troppo tardi per `lgw`; Bifrost legge il proxy solo all'avvio, quindi servirebbe comunque `lgw` per riscriverlo; due nodi in due reti avrebbero lo stesso proxy |
| Rispettare `HTTP_PROXY`, `HTTPS_PROXY` e `NO_PROXY` | Basta una variabile rimasta nell'ambiente per spostare il traffico fuori dai controlli, e `NO_PROXY` è un secondo elenco accanto alla lista di uscita |
| Tutto dal proxy, anche le destinazioni interne | I modelli in casa passerebbero da un punto in più, che spesso rifiuta gli indirizzi interni, e si perderebbe il controllo a ogni connessione |
| Mandare al proxy l'indirizzo IP già controllato | Chiude il caso scoperto del punto 3, ma richiede un DNS locale che conosca i nomi pubblici, e molti proxy filtrano per nome e rifiutano gli IP |
| Rifiutare i nomi che il DNS locale non risolve | Esclude proprio le reti per cui esiste questa fase, e non basta: chi controlla un dominio può rispondere diversamente a noi e al proxy |
| Dare a Bifrost un listino nostro minimo | Non dipenderebbe da `getbifrost.ai`, ma cambierebbe le richieste verso Google e xAI (prova del 2027-01-01) |
| Permettere `http` dal proxy | Un admin di un'organizzazione potrebbe leggere un servizio interno raggiunto dal proxy |

## Conseguenze

- Un'installazione funziona in una rete senza uscita diretta.
- Bifrost continua a dipendere da `getbifrost.ai` per partire, con o senza proxy: una rete del
  tutto isolata resta non servita.
- Con un proxy il controllo a ogni connessione vale per le destinazioni dirette. Per le altre
  si divide fra noi, prima del `CONNECT`, e il proxy.
- Cambiare proxy riavvia nodi e Bifrost, e il passaggio fra i due slot evita l'interruzione.
  Si riavvia anche Caddy, che per qualche secondo non risponde.
- Chi oggi raggiunge il piano di controllo o il collector grazie a `HTTPS_PROXY` nell'ambiente
  deve passare all'opzione: va scritto nelle note del rilascio.
- Caddy chiede i certificati ACME attraverso il proxy, con `HTTPS_PROXY` nel suo ambiente
  (prova del 2027-01-01): il Caddyfile non ha un'impostazione per farlo. La verifica del
  dominio resta una connessione in entrata.
- Prova in CI: su una rete senza uscita diretta l'installazione raggiunge un provider finto e
  l'identity provider solo dal proxy, e le destinazioni vietate restano vietate.
- Documenti da aggiornare: [lgw.md](../spec/lgw.md), [configuration.md](../spec/configuration.md),
  [bifrost.md](../spec/bifrost.md), [inference-api.md](../spec/inference-api.md),
  [security.md](../security.md), [open-questions.md](../open-questions.md), la guida
  d'installazione e l'invariante 3 in `AGENTS.md`.
