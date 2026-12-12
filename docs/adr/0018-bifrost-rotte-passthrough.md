# ADR-0018: Adattatore Bifrost sulle rotte passthrough, modelli locali senza Bifrost

- **Stato:** Accettato
- **Data:** 2026-12-12
- **Decisori:** Michele Polo

## Contesto

L'[ADR-0001](0001-piano-dati-ibrido-bifrost.md) usa Bifrost come motore dell'adattatore
verso i provider, e lasciava aperto se Bifrost preserva quello che serve all'inoltro fedele
di Claude Code e Codex: ragionamento firmato o cifrato, header `anthropic-beta`, campi nuovi
dei provider.

La verifica su Bifrost v2.9.1 ([spec/bifrost.md](../spec/bifrost.md)) mostra due
comportamenti. Le rotte di **integrazione** riscrivono la richiesta: scartano i campi che
non conoscono e non inoltrano `anthropic-beta`. Soprattutto, se il provider rifiuta il
ragionamento rimandato, ripetono la chiamata senza ragionamento e senza dirlo. Le rotte
**passthrough** inoltrano invece corpo e header come li ha scritti il client e aggiungono
solo la chiave.

Per Ollama Bifrost non ha una rotta passthrough. Sulle rotte che ha, perde il ragionamento
cifrato di Responses, aggiunge campi e sulla rotta `/anthropic` inventa una firma per il
ragionamento. E per i modelli locali non c'è nessuna chiave da custodire.

## Decisione

- Per le famiglie `anthropic` e `openai` l'adattatore `bifrost` usa **solo le rotte
  passthrough**. La traduzione dal modello canonico al formato nativo la fa l'adattatore,
  con le mappature già specificate per Messages, Responses e Chat Completions.
- Per le altre famiglie remote usa la rotta unificata `/v1/chat/completions`, dopo averne
  verificato la fedeltà famiglia per famiglia.
- I modelli locali (Ollama, vLLM, LM Studio) non passano da Bifrost: li serve l'adattatore
  nativo `openai-compatible`, già previsto dall'SPI.
- Le rotte di integrazione `/anthropic` e `/openai` non si usano.
- Gli header di risposta di Bifrost e del provider non arrivano mai al client: passano solo
  quelli in lista bianca.
- La versione di Bifrost è fissata e la verifica (`spec/tools/probe_bifrost.py`) si ripete
  a ogni aggiornamento.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Rotte di integrazione di Bifrost | Ripiego silenzioso sul ragionamento, campi e header persi: l'inoltro fedele di Claude Code e Codex non è possibile |
| Modelli locali attraverso Bifrost | Nessuna rotta passthrough, ragionamento riscritto o perso, nessuna chiave da custodire: costo senza beneficio |
| Adattatori nativi Anthropic e OpenAI senza Bifrost | Fattibili e previsti dall'SPI, ma oggi ci farebbero gestire da soli chiavi, nuovi tentativi e connessioni verso i provider; restano l'uscita se Bifrost non porta più valore |

## Conseguenze

- Il bordo verso Anthropic e OpenAI usa lo stesso formato dei nostri dialetti in ingresso:
  le mappature canonico ↔ nativo servono in entrambe le direzioni e i casi di andata e
  ritorno le coprono già.
- Per queste due famiglie Bifrost si riduce a custodia delle chiavi, connessioni e nuovi
  tentativi. Il proof of concept dovrà dire se basta a giustificarlo. Se no, un adattatore
  nativo lo sostituisce famiglia per famiglia senza toccare il nucleo.
- L'adattatore `openai-compatible` entra nel primo proof of concept, insieme a `bifrost`.
- Per Google, xAI, vLLM e LM Studio la fedeltà resta da verificare.
