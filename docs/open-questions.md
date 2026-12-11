# Domande aperte

Decisioni non ancora prese. Quando una domanda si chiude, la risposta va nel documento
pertinente (o in un ADR, se architetturale) e la riga si rimuove da qui.

## Modello canonico

Proposte della [bozza v0.1](spec/canonical-model.md#scelte-di-fondo) in attesa di conferma.
Già deciso con Michele (2026-12-11): `n > 1` solo nativo, dove il deployment ha la capacità
`supports_n` e l'admin lo abilita sul modello logico.

| Domanda | Proposta in bozza | Blocca |
| --- | --- | --- |
| Ruolo `tool` separato o risultati come blocchi del messaggio `user`? | Ruolo `tool`, fuso in `user` verso Anthropic | Fase 1 |
| Parametri non supportati da un deployment | Campionamento scartato con avviso; funzioni che cambiano il significato in errore | Fase 1 |
| Valore iniziale della capacità `supports_n` per Ollama, LM Studio, xAI, Google | Da verificare sulla documentazione di ciascuno | Fase 1 |
| Versionamento | Versione dello schema nello snapshot e negli eventi, non nei messaggi | Fase 1 |
| Strumenti a testo libero verso provider che non li supportano | Funzione con un solo parametro stringa | Fase 1 |
| Scala unificata di `effort` e corrispondenza con budget di token Anthropic | Da tarare per modello nel catalogo | Fase 1 |

## Inference API

| Domanda | Blocca | Note |
| --- | --- | --- |
| Fallback dopo il primo token già inviato al client: vietato, o ripartenza con errore esplicito? | Fase 5 | |
| Esporre al client il deployment effettivo? Sempre, mai, per policy? | Fase 2 | |
| Alias con lo stesso nome dei modelli del provider: ammessi? | Fase 2 | Utile per client con nomi fissi |

## Client CLI

| Domanda | Blocca | Note |
| --- | --- | --- |
| Bifrost preserva corpo e header `anthropic-*` per l'inoltro fedele di Claude Code, o serve un adattatore Anthropic nativo? | Fase 4 | Da verificare sul codice e con test |
| Bifrost supporta Responses in ingresso e in uscita, con ragionamento cifrato e strumenti a testo libero? | Fase 4 | Determina se Codex passa da Bifrost o da un adattatore OpenAI nativo |
| Quale CLI Chat Completions usare come riferimento (Aider, OpenCode, Continue)? | Fase 5b | |
| Supporto a Antigravity e Gemini CLI: quale dialetto usano verso un gateway? | Fase 6 | |
| Codex verso modelli non OpenAI: lo permettiamo, con quale avviso di qualità? | Fase 5b | |

## Admin API

| Domanda | Blocca | Note |
| --- | --- | --- |
| Esiste un ruolo "super admin" sopra le organizzazioni? | Fase 2 | Necessario per creare organizzazioni |
| I provider sono per organizzazione o condivisibili tra organizzazioni? | Fase 2 | |
| Un membro di progetto può creare chiavi? | Fase 2 | |

## Infrastruttura

| Domanda | Blocca | Candidati |
| --- | --- | --- |
| Database relazionale | Fase 3 | PostgreSQL |
| Store dei contatori di quota | Fase 3 | Redis, Valkey, oppure solo PostgreSQL nel primo rilascio |
| Event bus | Fase 3 | NATS JetStream, Kafka/Redpanda, oppure tabella outbox nel primo rilascio |
| Database del ledger | Fase 3 | ClickHouse, oppure PostgreSQL nel primo rilascio |
| Motore di policy | Fase 3 | Cedar (Rust nativo), OPA/Rego, regole interne nel primo rilascio |
| Caricamento dei plugin SPI | Fase 3 | Compilati nel binario, WebAssembly, processi gRPC |
| Distribuzione degli snapshot: push o pull? | Fase 3 | |
| Raggruppamento dei componenti in processi | Fase 4 | Proposta in [architecture/components.md](architecture/components.md) |

## Dashboard

| Domanda | Blocca | Note |
| --- | --- | --- |
| Libreria di componenti e design system | Fase 4 | |
| Lingue dell'interfaccia | Fase 6 | Italiano e inglese? |

## Obiettivi non funzionali

| Domanda | Blocca | Note |
| --- | --- | --- |
| Overhead massimo accettato al primo token (p50, p99) | Fase 5 | Da misurare sul PoC |
| Tempo massimo di propagazione di una modifica | Fase 5 | Indicativo: pochi secondi |
