# Visione e principi

Costruiamo un gateway che mette un'unica API standard tra i software dell'azienda e
qualunque modello linguistico, remoto o in casa, e che governa chi lo usa, quanto costa e
cosa passa, senza legarci a un vendor.

Analogia: è il listener Oracle Net. I client conoscono solo un nome di servizio (il nostro
*modello logico*). Il listener (piano dati) li instrada all'istanza giusta, il catalogo dei
servizi (piano di controllo) sa dove sta ogni istanza, e se un'istanza cade il client non
cambia una riga di configurazione.

## Problema

- Ogni software che usa un LLM oggi integra direttamente un provider: chiavi sparse, costi
  invisibili, nessuna policy comune, cambiare vendor costa una riscrittura.
- I modelli ospitati in casa (vLLM, Ollama, LM Studio) parlano dialetti simili ma non
  identici a quelli dei provider remoti.
- Sicurezza e compliance chiedono audit, controllo su cosa viene registrato e login
  aziendale.
- Un'applicazione che manda dati riservati a un modello non sa dimostrare dove sono
  andati: le regole stanno nel gateway, i ripieghi nel codice dell'applicazione.

## Obiettivi

1. **Un'API, molti provider.** I client, comprese le CLI di coding come Claude Code e
   Codex, usano gli SDK e gli strumenti esistenti cambiando solo URL e chiave.
2. **Governo centralizzato.** Organizzazioni, progetti, chiavi, budget, rate limit e
   policy in un solo posto.
3. **Tutto dalla dashboard.** Provider, utenti, SSO, policy, consumi e audit si gestiscono
   dal web; fuori restano solo DB, chiave master e URL pubblico.
4. **Nessun lock-in.** Standard aperti su ogni confine; anche il proxy interno (Bifrost) è
   sostituibile.
5. **Prestazioni da infrastruttura.** Overhead trascurabile sul percorso caldo, scala
   orizzontale, resilienza ai guasti dei provider e del piano di controllo.
6. **Verificabilità.** Un'applicazione dichiara dove possono andare i suoi dati e riceve,
   per ogni richiesta, la prova di dove sono andati e di che cosa il gateway ha adattato.
   Una prova di confinamento mostra che non ha altre strade verso i provider (fase 8,
   [ADR-0054](adr/0054-vincoli-della-richiesta-e-ricevuta.md) e
   [ADR-0055](adr/0055-prova-di-confinamento.md)).

## Posizionamento

Instradare, contare e limitare sono le fondamenta, costruite nelle fasi da 0 a 7, e molti
gateway lo fanno. La differenza che cerchiamo è la prova: un gateway che non chiede di
fidarsi, ma mostra che cosa ha fatto. Per un'applicazione vuol dire poter mettere nei test
«questi dati non escono di casa» e «nessun parametro è stato scartato». In inglese, per chi
arriva al repository:

> Build AI features with cloud and local models. Prove where your data goes and what your
> models can do.

## Principi

| Principio | Cosa significa in pratica |
| --- | --- |
| Contratti prima dei componenti | Ogni confine ha una specifica scritta (OpenAPI, JSON Schema, eventi); il codice la implementa |
| Modello canonico interno | Un solo formato dentro il gateway; i formati esterni si traducono ai bordi (porte e adattatori) |
| Piano dati senza stato | I nodi non tengono stato prezioso; si scala aggiungendo copie |
| Piano di controllo fuori dal percorso critico | Se cade, il traffico continua con l'ultima configurazione nota (static stability) |
| Configurazione dichiarativa e versionata | Lo stato desiderato è versionato e applicato per riconciliazione, gestito dalla dashboard |
| Policy separata dal codice | Chi può fare cosa è una regola valutata da un motore di policy |
| Estendibilità per plugin | Nuovi provider, filtri e strategie tramite SPI, senza toccare il nucleo |
| Telemetria di prima classe | Ogni richiesta produce tracce, metriche ed eventi di consumo in formati standard |
| Verificabile, non solo affidabile | Ogni richiesta porta la prova di quello che il gateway ha fatto: destinazioni tentate, località, adattamenti |
| Installabile da un agente | Installazione e gestione si fanno con comandi e Admin API, seguendo una guida in Markdown a strati che fa parte del prodotto ([ADR-0030](adr/0030-installazione-eseguibile-da-un-agente.md)) |

## Perimetro

**Dentro (primo rilascio):**

- API di inferenza: OpenAI Chat Completions, Anthropic Messages, OpenAI Responses senza
  stato, `/v1/models`, `/v1/embeddings`
  ([ADR-0003](adr/0003-api-esterne-chat-e-messages.md), [ADR-0008](adr/0008-client-cli-coding-e-responses.md)).
- CLI di coding come client di prima classe: Claude Code, Codex CLI, CLI OpenAI-compatibili
  ([clients.md](clients.md)).
- Provider: Anthropic, OpenAI, xAI, Google, endpoint OpenAI-compatibili (vLLM, Ollama,
  LM Studio).
- Tenancy Organizzazione → Progetto → Chiave con budget a cascata.
- Login umani via OIDC (Google o qualunque altro provider OIDC) con RBAC e ruolo auditor.
- Logging dei payload configurabile, metering, quote, audit, OpenTelemetry.
- Dashboard web e procedura guidata al primo avvio.
- Installazione, aggiornamento e backup con il comando `lgw`, e una guida in Markdown che
  anche un agente può eseguire ([ADR-0030](adr/0030-installazione-eseguibile-da-un-agente.md)).
- Una chat nella console per usare i modelli configurati, con le regole di qualunque client
  ([ADR-0036](adr/0036-chat-nella-console.md)).

**Dopo** (le fasi sono nella [roadmap](roadmap.md)):

- Ricevute firmate, guardrail avanzati e gateway di tool tramite MCP: fase 9, fatta.
- Confronto, rollback ed esportazione della configurazione: fase 10.1, fatta. Proxy aziendali
  in uscita e SCIM per il provisioning automatico: fasi 10.2 e 10.3.
- Cache semantica e routing per qualità misurata: fase 11.
- Senza una fase:
  - funzioni con stato della Responses API (risposte salvate lato server);
  - endpoint audio, immagini, rerank;
  - esportazione dell'audit; importazione della configurazione.

**Fuori:**

- Addestramento o fine-tuning di modelli.
- Hosting dei modelli: vLLM, Ollama e simili sono backend, non parte del prodotto.
- Funzioni applicative sopra i modelli (assistenti per utenti finali, RAG, agenti). La
  chat della console serve a usare i modelli del gateway, non è un prodotto per utenti
  finali.
