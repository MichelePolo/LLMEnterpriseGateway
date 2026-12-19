# ADR-0043: Installazione di produzione con Caddy davanti e il nodo nuovo accanto al vecchio

- **Stato:** Accettato
- **Data:** 2026-12-19
- **Decisori:** Michele Polo (scelte del 2026-12-19 alle domande della fase 7.5; accettato il
  2026-12-19)

## Contesto

La fase 7.5 rende il gateway installabile su un server da un agente
([ADR-0030](0030-installazione-eseguibile-da-un-agente.md)). Il criterio di uscita chiede di
aggiornare alla release successiva **senza perdere traffico**.

Oggi c'è solo l'installazione sul PC di Michele (`lgw-local`, [daily-use.md](../daily-use.md)):
- piano di controllo e nodo sono servizi systemd sull'host e si parlano su 127.0.0.1;
- PostgreSQL e Bifrost girano in container, con le porte pubblicate solo su 127.0.0.1;
- un aggiornamento riavvia il nodo. Nella prova della 7.1 una connessione su 93 è stata
  rifiutata mentre il processo ripartiva.

Due vincoli pesano sulla forma dell'installazione:
- **Un nodo solo non basta per non perdere traffico.** Allo spegnimento il nodo finisce le
  richieste in corso, ma uno stream può durare minuti. Fino all'uscita del vecchio processo
  il nuovo non può aprire la stessa porta, e le nuove connessioni vengono rifiutate.
- **Il nodo parla col piano di controllo in HTTP solo sul loopback**
  ([ADR-0038](0038-controlli-di-rete-a-ogni-connessione.md)). Un container che chiama un
  altro container sulla rete della compose non è sul loopback.

L'[ADR-0037](0037-console-servita-dal-control-plane.md) prevede già, in produzione, un
reverse proxy davanti al control-plane che termina il TLS.

## Decisione

**Su ogni host c'è una compose, scritta e gestita dal comando `lgw`
([ADR-0044](0044-comando-lgw.md)). Caddy riceve tutto il traffico. Piano di controllo, nodi
e Caddy usano la rete dell'host e si parlano su 127.0.0.1. Un aggiornamento avvia il nodo
nuovo accanto al vecchio e ritira il vecchio solo quando il nuovo è pronto.**

**Componenti.**
- `caddy`: l'immagine ufficiale, fissata per digest.
- `control-plane`: serve la console, l'Admin API e la distribuzione ai nodi.
- Due **slot** per il nodo, `a` e `b`. Ognuno ha il suo `gateway` e il suo `bifrost`, su
  porte proprie. A regime gira solo lo slot attivo.
- `postgres`: PostgreSQL 16, oppure un database esterno indicato all'installazione.
- `valkey`: facoltativo, solo con più nodi ([ADR-0042](0042-richieste-contate-nello-store-all-ammissione.md)).

**Rete.**
- `caddy`, `control-plane` e i `gateway` usano la rete dell'host (`network_mode: host`). Il
  piano di controllo e i nodi ascoltano solo su 127.0.0.1, ognuno su una porta sua. La
  regola dell'ADR-0038 non cambia: il nodo raggiunge il piano di controllo in HTTP sul
  loopback.
- `postgres`, `bifrost` e `valkey` stanno sulla rete della compose, con le porte pubblicate
  solo su 127.0.0.1.
- Dall'esterno si raggiunge solo Caddy. Le porte interne si scelgono all'installazione, e
  il comando di controllo verifica che siano libere.
- Vale solo su Linux, che è il bersaglio dei server.

**Un nome pubblico, due destinazioni.**
- Caddy manda `/v1/*` (l'API d'inferenza) al nodo dello slot attivo.
- Tutto il resto va al piano di controllo: console, Admin API e distribuzione ai nodi di
  altri host.
- L'URL pubblico è anche il `gateway_url` dell'installazione. Console e chat sono così sullo
  stesso origine del nodo: la CSP dell'ADR-0037 resta `connect-src 'self'`.
- Caddy è un proxy fidato su 127.0.0.1 ([ADR-0040](0040-ip-del-client-e-limiti-sul-login.md)):
  l'installazione lo dichiara dall'Admin API.

**TLS, punto di sosta H1.** La persona sceglie uno di tre modi all'installazione:
- `acme`: un nome pubblico con il DNS già configurato e le porte 80 e 443 raggiungibili.
  Caddy ottiene e rinnova il certificato da solo;
- `files`: certificato e chiave in due file indicati dalla persona;
- `off`: HTTP su una porta scelta. Serve dietro un proxy che fa già il TLS, oppure per una
  prova. La guida lo dice, e chiede di dichiarare quel proxy fra i proxy fidati.

**Caddy verso i nodi.**
- Conosce tutti e due gli slot, e controlla `/readyz` di ciascuno ogni secondo.
- Manda le richieste solo a uno slot pronto.
- Una connessione rifiutata la ritenta, sull'altro slot, per qualche secondo.

**Ritiro ordinato del nodo.** È un comportamento nuovo del nodo, che vale anche fuori
dalla compose.
- Al SIGTERM il nodo risponde subito `503` a `/readyz`, ma continua a servire per alcuni
  secondi, il tempo che Caddy se ne accorga.
- Poi smette di accettare connessioni e aspetta la fine delle richieste in corso, stream
  compresi.
- La compose gli dà, prima del SIGKILL, il tempo massimo di una richiesta verso un
  provider.

Senza la pausa, una richiesta mandata da Caddy su una connessione già aperta potrebbe
arrivare mentre il nodo la chiude. Una richiesta POST già spedita Caddy non la ritenta.

**Aggiornamento** (`lgw upgrade`).
1. Backup del database.
2. Il piano di controllo per primo, come vuole l'[ADR-0031](0031-compatibilita-snapshot-ed-eta-massima.md):
   si ferma, applica le migrazioni e riparte. Il traffico continua sull'ultimo snapshot
   (invariante 5); la console manca per qualche secondo.
3. Il nodo nuovo parte nello slot libero, con il suo Bifrost. Quando `/readyz` risponde
   `200`, cioè con lo snapshot applicato, Caddy comincia a mandargli richieste.
4. Lo slot vecchio riceve SIGTERM e si ritira come sopra.
5. Lo stato dell'installazione ricorda lo slot attivo e la versione.

Se il nodo nuovo non diventa pronto entro un tempo massimo, lo slot vecchio resta in
servizio, quello nuovo si ferma, e il comando esce con un codice d'errore.

**Ritorno indietro** (`lgw rollback`, punto di sosta H5). Usa gli slot allo stesso modo,
con le immagini della versione precedente. Se il piano di controllo nuovo ha migrato il
database, serve il ripristino del backup fatto prima dell'aggiornamento: è un'operazione
irreversibile, che la persona conferma.

È lo stesso schema di una switchover Data Guard: il nuovo primario è pronto prima che il
vecchio scenda.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Due nodi sempre, aggiornati uno alla volta | Il doppio delle risorse, e Valkey obbligatorio anche per chi ha poco traffico |
| Un nodo solo, accettando qualche secondo di rifiuti | Non soddisfa il criterio di uscita. Con uno stream lungo in corso, il buco dura quanto lo stream |
| Due processi sulla stessa porta con `SO_REUSEPORT` | Quando il vecchio chiude, le connessioni ancora nella sua coda vengono rifiutate. E la compose ferma il vecchio container prima di avviare il nuovo |
| TLS anche dentro la compose, con una CA generata all'installazione | Più codice (TLS nel piano di controllo, una CA da rinnovare, un parametro in più) per un traffico che non lascia l'host |
| Un container fermo che tiene la rete condivisa, come un pod | Schema insolito in una compose, più difficile da diagnosticare per chi installa |
| nginx o Traefik al posto di Caddy | nginx open source non controlla attivamente la salute delle destinazioni. Traefik scopre i servizi leggendo il socket di Docker, un accesso troppo ampio. Caddy ha certificati automatici, controlli di salute e ritentativi già pronti |
| Lasciare il TLS a un proxy di chi installa | Resta possibile con il modo `off`. Come default chiederebbe all'agente di configurare un software in più |

## Conseguenze

- Un aggiornamento non perde richieste: quelle nuove vanno al nodo nuovo, quelle in corso
  finiscono sul vecchio.
- Senza Valkey, durante la sovrapposizione dei due slot i limiti contano per nodo. Il nodo
  nuovo parte da zero nella finestra in corso e non vede gli stream del vecchio. Con
  Valkey la sovrapposizione è esatta.
- L'installazione vale solo su Linux, e Caddy occupa le porte 80 e 443 dell'host nei modi
  `acme` e `files`.
- Nodi su altri host raggiungono il piano di controllo all'URL pubblico, in HTTPS, e
  condividono un Valkey. Una pagina della guida su questo caso arriva dopo il primo
  rilascio.
- La compose la scrive `lgw` e non si modifica a mano: la configurazione passa dall'Admin
  API (invariante 3), i parametri d'avvio dalle opzioni di `lgw`.
- Documenti da aggiornare con il codice:
  - [configuration.md](../spec/configuration.md): il ritiro ordinato del nodo e il suo
    parametro;
  - [scalability.md](../architecture/scalability.md): l'aggiornamento senza perdere
    traffico;
  - [security.md](../security.md): l'esposizione dei servizi e i tre modi del TLS;
  - la guida d'installazione dell'[ADR-0030](0030-installazione-eseguibile-da-un-agente.md);
  - il [glossario](../glossary.md), con «slot».
