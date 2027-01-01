# Architecture Decision Record

Un ADR fissa una decisione architetturale: il contesto, la scelta, le alternative scartate
e le conseguenze. Serve a chi arriva dopo per capire il *perché* senza riaprire la
discussione.

## Regole

- Un file per decisione: `NNNN-titolo-breve.md`, numerazione progressiva, partendo dal
  [template](0000-template.md).
- Stati: `Proposto` → `Accettato` → eventualmente `Superato da ADR-NNNN` o `Ritirato`.
- Un ADR accettato non si riscrive. Se la decisione cambia, si scrive un nuovo ADR e si
  aggiorna solo lo stato del vecchio.
- Le decisioni piccole e reversibili non servono un ADR: bastano commit e documentazione.

## Indice

| ADR | Titolo | Stato |
| --- | --- | --- |
| [0001](0001-piano-dati-ibrido-bifrost.md) | Piano dati ibrido con Bifrost incapsulato | Accettato |
| [0002](0002-rust-e-react.md) | Rust per il nostro codice, React per la console | Accettato |
| [0003](0003-api-esterne-chat-e-messages.md) | API esterne: Chat Completions e Anthropic Messages | Accettato, modificato da 0008 |
| [0004](0004-tenancy-org-progetto-chiave.md) | Tenancy Organizzazione → Progetto → Chiave | Accettato |
| [0005](0005-logging-payload-configurabile.md) | Logging dei payload configurabile con ereditarietà a tetto | Accettato |
| [0006](0006-admin-api-fonte-di-verita.md) | Admin API unica fonte di verità, tutto dalla dashboard | Accettato |
| [0007](0007-documentazione-per-agenti.md) | Documentazione a progressive disclosure con AGENTS.md unico | Accettato |
| [0008](0008-client-cli-coding-e-responses.md) | CLI di coding come client di prima classe, Responses nel primo rilascio | Accettato |
| [0009](0009-admin-di-installazione.md) | Admin di installazione sopra le organizzazioni | Accettato |
| [0010](0010-postgresql-database-configurazione.md) | PostgreSQL come unico database della configurazione | Accettato |
| [0011](0011-store-contatori-protocollo-redis.md) | Store dei contatori con protocollo Redis, opzionale | Accettato |
| [0012](0012-ledger-consumi-postgresql.md) | Ledger dei consumi su PostgreSQL, dietro un'interfaccia | Accettato |
| [0013](0013-eventi-senza-broker.md) | Eventi senza broker nel primo rilascio | Accettato |
| [0014](0014-distribuzione-snapshot-pull.md) | Distribuzione degli snapshot in pull con attesa lunga | Accettato |
| [0015](0015-cedar-motore-di-policy.md) | Cedar come motore di policy | Accettato |
| [0016](0016-plugin-compilati-nel-binario.md) | Plugin compilati nel binario nel primo rilascio | Accettato |
| [0017](0017-console-shadcn-palette-semantica.md) | Console con shadcn/ui, palette semantica, i18n e temi | Accettato |
| [0018](0018-bifrost-rotte-passthrough.md) | Adattatore Bifrost sulle rotte passthrough, modelli locali senza Bifrost | Accettato |
| [0019](0019-token-di-accesso-admin-api.md) | Token di accesso all'Admin API | Accettato |
| [0020](0020-firma-snapshot-e-credenziale-dei-nodi.md) | Firma degli snapshot e credenziale dei nodi | Accettato |
| [0021](0021-accesso-console-con-token-personale.md) | Accesso alla console con il token di accesso personale | Accettato, in parte superato da 0022 |
| [0022](0022-login-oidc-e-sessione-della-console.md) | Login OIDC e sessione della console | Accettato |
| [0023](0023-costi-listini-e-valuta.md) | Costi dai listini, una valuta per organizzazione, calcolo sul nodo | Accettato |
| [0024](0024-limiti-e-budget-sui-nodi.md) | Limiti e budget applicati sui nodi, spesa ricalcolata dal ledger | Accettato, in parte superato da 0042 |
| [0025](0025-cattura-e-archivio-dei-payload.md) | Cattura dei payload sul nodo, redazione prima del disco, cifratura sul piano di controllo | Accettato |
| [0026](0026-policy-cedar-sulle-destinazioni.md) | Policy Cedar solo restrittive, valutate su ogni destinazione della rotta | Accettato |
| [0027](0027-litellm-secondo-adattatore.md) | LiteLLM come secondo adattatore accanto a Bifrost | Proposto, rinviato |
| [0028](0028-salute-dei-provider-dal-ledger.md) | Stato di salute dei provider calcolato dal ledger | Accettato, in parte superato da 0029 |
| [0029](0029-metriche-del-nodo-convenzioni-genai.md) | Metriche del nodo con le convenzioni GenAI correnti | Accettato |
| [0030](0030-installazione-eseguibile-da-un-agente.md) | Installazione e gestione eseguibili da un agente, con una guida in Markdown a strati | Accettato, integrato da 0052 |
| [0031](0031-compatibilita-snapshot-ed-eta-massima.md) | Compatibilità dello snapshot tra versioni ed età massima della configurazione | Accettato |
| [0032](0032-credenziali-dei-provider-iniettate-dal-nodo.md) | Credenziali dei provider iniettate dal nodo, cifrate per nodo nello snapshot | Accettato |
| [0033](0033-endpoint-e-documentazione-nella-console.md) | Endpoint e documentazione d'uso nella console, con l'URL del gateway come impostazione | Accettato |
| [0034](0034-bifrost-configurato-da-file-senza-chiavi-e-senza-registro.md) | Bifrost dell'installazione senza stato, configurato da un file, senza chiavi e senza registro | Accettato |
| [0035](0035-prova-di-connessione-eseguita-da-un-nodo.md) | Prova di connessione eseguita da un nodo | Accettato |
| [0036](0036-chat-nella-console.md) | Chat nella console, con un token breve verificato dai nodi e le conversazioni nel browser | Accettato |
| [0037](0037-console-servita-dal-control-plane.md) | Console servita dal control-plane, con le intestazioni di sicurezza | Accettato |
| [0038](0038-controlli-di-rete-a-ogni-connessione.md) | Controlli di rete a ogni connessione | Accettato |
| [0039](0039-modelli-ospitati-in-casa.md) | Modelli ospitati in casa, dal provider e dal deployment | Accettato |
| [0040](0040-ip-del-client-e-limiti-sul-login.md) | IP del client dietro un proxy e limiti sul login | Accettato, in parte superato da 0041 |
| [0041](0041-intestazione-dell-indirizzo-del-client.md) | Intestazione dell'indirizzo del client scelta dall'installazione | Accettato |
| [0042](0042-richieste-contate-nello-store-all-ammissione.md) | Richieste e richieste contemporanee contate nello store all'ammissione, con lease che scadono | Accettato |
| [0043](0043-installazione-di-produzione-con-caddy-e-slot.md) | Installazione di produzione con Caddy davanti e il nodo nuovo accanto al vecchio | Accettato |
| [0044](0044-comando-lgw.md) | Il comando `lgw` per installare e gestire, scritto in Rust | Accettato |
| [0045](0045-rilasci-release-please-e-immagini.md) | Rilasci con release-please, immagini su GHCR e `lgw` legato alle immagini per digest | Accettato, in parte superato da 0046 |
| [0046](0046-due-token-di-sola-lettura.md) | Due token di sola lettura finché il repository è privato | Accettato |
| [0047](0047-caddy-passa-la-catena-degli-indirizzi.md) | Caddy passa la catena degli indirizzi, decide il piano di controllo | Accettato |
| [0048](0048-ricaricare-caddy-e-cambiare-l-url-pubblico.md) | Ricaricare Caddy e cambiare l'URL pubblico dopo l'installazione | Accettato |
| [0049](0049-licenza-agpl.md) | Licenza AGPL-3.0 per il primo rilascio pubblico, Apache-2.0 per i contratti | Accettato, in parte superato da 0050 e 0051 |
| [0050](0050-repository-pubblico-da-subito.md) | Repository, release e immagini pubblici da subito | Accettato |
| [0051](0051-licenza-apache.md) | Licenza Apache-2.0 per tutto il progetto | Accettato |
| [0052](0052-configurazione-iniziale-in-locale.md) | Configurazione iniziale in locale, con Ollama e le CLI di coding | Accettato, punto 2 superato da 0053, punto 4 modificato da 0065 |
| [0053](0053-ollama-sullo-stesso-computer-dal-loopback.md) | Ollama sullo stesso computer raggiunto dal loopback | Accettato |
| [0054](0054-vincoli-della-richiesta-e-ricevuta.md) | Vincoli dichiarati dall'applicazione e ricevuta di ogni richiesta | Accettato |
| [0055](0055-prova-di-confinamento.md) | Prova di confinamento di un'applicazione con `lgw confine` | Accettato |
| [0056](0056-prove-di-capacita.md) | Prove di capacità eseguite da un nodo, applicate dall'admin | Accettato |
| [0057](0057-diagnosi-e-verifica-con-lgw.md) | Diagnosi e verifica dopo un aggiornamento con `lgw` | Accettato |
| [0058](0058-elenco-dei-campi-inoltrati-su-chat-completions.md) | Elenco dei campi inoltrati su Chat Completions | Accettato |
| [0059](0059-tracce-del-nodo-e-di-bifrost.md) | Tracce del nodo e di Bifrost verso lo stesso collector | Accettato |
| [0060](0060-otel-locale.md) | Tracce per tentativo sul PC dello sviluppatore | Accettato |
| [0061](0061-ricevute-firmate.md) | Ricevute firmate dal nodo, verificabili fuori dal gateway | Accettato |
| [0062](0062-ragionamento-leggibile-su-chat-completions.md) | Ragionamento leggibile su Chat Completions, al client e di ritorno al modello | Accettato |
| [0063](0063-guardrail-sul-contenuto.md) | Guardrail sul contenuto: segnala, tieni in casa, blocca | Accettato |
| [0064](0064-gateway-mcp.md) | Gateway MCP: server registrati, catalogo approvato | Accettato |
| [0065](0065-una-famiglia-di-lanciatori-con-i-modelli-del-gateway.md) | Una sola famiglia di lanciatori, con i modelli del gateway nel menu | Accettato |
| [0066](0066-versioni-confronto-e-rollback.md) | Versioni della configurazione: contenuto, confronto e rollback | Accettato |
| [0067](0067-proxy-aziendale-in-uscita.md) | Proxy aziendale in uscita | Accettato |
| [0068](0068-persone-dalla-directory-aziendale.md) | Persone dalla directory aziendale, uscita e sessioni | Accettato |
