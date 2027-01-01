# Changelog

## [0.21.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.20.0...v0.21.0) (2027-01-01)


### Novità

* disattivazione di chi esce, chiavi segnalate e sessioni da chiudere ([#243](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/243)) ([31f6b4e](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/31f6b4e7e48f4c549d4f77a6feea29899b9fb100))
* persone e gruppi dalla directory aziendale con SCIM 2.0 ([#245](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/245)) ([d220016](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/d22001661defb8a857c162716050eb22947ddddb))


### Correzioni

* salvare un identity provider non perde i progetti dei gruppi ([#246](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/246)) ([603c09f](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/603c09f57918bffc27b18bacace0399d333a8158))

## [0.20.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.19.0...v0.20.0) (2027-01-01)


### Novità

* installazione e traffico attraverso un proxy aziendale in uscita ([#241](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/241)) ([a008e6c](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/a008e6c739f8654da139df43c2210df64ca70b3c))

## [0.19.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.18.1...v0.19.0) (2027-01-01)


### Novità

* versioni della configurazione, con confronto, esportazione e ritorno a una precedente ([#238](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/238)) ([99f8430](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/99f84306554a0b8914358b65fca7803145a23fa7))

## [0.18.1](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.18.0...v0.18.1) (2027-01-01)


### Correzioni

* opencode-gw resta sul gateway anche con OpenCode 2 e l'app desktop ([#236](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/236)) ([b4d15c5](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/b4d15c54653d72b03a7cacabc6cc8de6a0c70614))

## [0.18.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.17.0...v0.18.0) (2027-01-01)


### ⚠ BREAKING CHANGES

* una sola famiglia di lanciatori *-gw, con i modelli del gateway nel menu ([#234](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/234))

### Novità

* una sola famiglia di lanciatori *-gw, con i modelli del gateway nel menu ([#234](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/234)) ([91822e8](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/91822e832511185879fe27b15aa9634523fc87af))

## [0.17.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.16.1...v0.17.0) (2026-12-31)


### Novità

* chiamate ai server MCP dal nodo (fase 9.3) ([#228](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/228)) ([86e5093](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/86e50931e3bfe2d19276f4fd3d7a4b2dda9ac593))
* console, guida e lgw client per i server MCP (fase 9.3) ([#231](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/231)) ([4f389e9](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/4f389e9932150b7d30ddaf1cde8f61de8e1c56d8))
* guardrail, limiti ed eventi sulle chiamate MCP (fase 9.3) ([#230](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/230)) ([ad1db36](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/ad1db361d4169252a538d3d6687b21215fe457da))
* lettura dei cataloghi MCP da un nodo (fase 9.3) ([#227](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/227)) ([a0b744a](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/a0b744abb1314558d937a61349cb23bc7f067c99))
* regole del gateway MCP e policy sugli strumenti (fase 9.3) ([#224](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/224)) ([e52858b](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/e52858b5a17a309598ab7b736ee3accfbc5e5074))
* server MCP, catalogo e consumi nel piano di controllo (fase 9.3) ([#226](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/226)) ([3f9b282](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/3f9b28217fae36b680a97b7f2e50f9eb3621218e))


### Correzioni

* strumenti in un namespace verso i provider che non lo conoscono ([#229](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/229)) ([290351b](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/290351b4b0988cc50ce87b416d9f068b016d9399))

## [0.16.1](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.16.0...v0.16.1) (2026-12-31)


### Correzioni

* Codex non ripete una risposta fermata da un guardrail ([#220](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/220)) ([02da538](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/02da53874d43e89b1783ba6fb2d72491d92c2ca7))

## [0.16.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.15.0...v0.16.0) (2026-12-31)


### Novità

* guardrail del nodo sulle richieste (fase 9.2) ([#216](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/216)) ([03fe768](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/03fe768b4a9463fa6fb2e7de0669fdea5ee21c92))
* guardrail del nodo sulle risposte (fase 9.2) ([#217](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/217)) ([2bb24c9](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/2bb24c9c005972f44f2160dc340c6e69cce9679c))
* guardrail nel piano di controllo (fase 9.2) ([#214](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/214)) ([af08176](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/af08176c2c9450271b13f5e1ac28ada64741a377))
* guardrail nella console e nella guida (fase 9.2) ([#213](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/213)) ([1287227](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/12872277b81d3b25cc0ca7eea9fa142c7432b47e))
* regole e riconoscitori dei guardrail (fase 9.2) ([#212](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/212)) ([62bc648](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/62bc648ac604c258e32916fd65424ccb852155c1))


### Correzioni

* la rotazione di una chiave conserva limiti e politica di logging ([#219](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/219)) ([41a0aeb](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/41a0aeb8372bb634166b3328ef8946b718d62223))

## [0.15.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.14.0...v0.15.0) (2026-12-31)


### Novità

* ragionamento leggibile su Chat Completions (ADR-0062) ([#209](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/209)) ([9b210af](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/9b210af011a826f9168987446dae776bb9229d4e))


### Correzioni

* **gateway:** il log dice quale indirizzo sconosciuto è stato chiamato ([#207](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/207)) ([00cc645](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/00cc6455b482d5300b0dc0cd4d0d68e132c75064))

## [0.14.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.13.0...v0.14.0) (2026-12-31)


### Novità

* chiavi delle ricevute firmate nel piano di controllo ([#200](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/200)) ([68bd226](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/68bd22619fec9e7b60894d0438adeaf3d1dac3a9))
* **console:** chiavi delle ricevute firmate e guida d'uso ([#204](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/204)) ([91ba439](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/91ba4390f43df2f1eadc07791bb40d39d82ded19))
* lgw receipt verify, la verifica delle ricevute firmate ([#203](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/203)) ([664eefa](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/664eefa5be451f7561978eb507bbdca23e39a837))
* ricevute firmate dal nodo ([#202](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/202)) ([5dfdb4b](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/5dfdb4ba9cc25f390b7843f97344e9964ac13a47))

## [0.13.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.12.0...v0.13.0) (2026-12-30)


### Novità

* OpenTelemetry in lgw-local e tracce Jaeger per tentativo nella console ([#194](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/194)) ([00443fc](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/00443fc7a8ca0d2697e2cc42699ec58fe8ce8e67))

## [0.12.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.11.0...v0.12.0) (2026-12-28)


### Novità

* **lgw:** configura le tracce OTLP di gateway e Bifrost su richiesta ([#191](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/191)) ([2e9b4c3](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/2e9b4c39d65a3039c497c7762124176f7d4cb2da))

## [0.11.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.10.0...v0.11.0) (2026-12-26)


### Novità

* il nodo propaga il contesto della traccia verso Bifrost (fase 7.6) ([#186](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/186)) ([a13a3f7](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/a13a3f754211241da2191e98a0e6401253ed520e))

## [0.10.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.9.0...v0.10.0) (2026-12-25)


### Novità

* il nodo inoltra logprobs e top_logprobs su Chat Completions (fase 8.5) ([#184](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/184)) ([ca65a99](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/ca65a99c2d6be1350a46781520cfc7bff3881eea))
* snapshot 0.11 con la capacità logprobs dei deployment (fase 8.5) ([#183](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/183)) ([ef6c969](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/ef6c969651b032ae3d9c62e7a6e816b1fc242fc8))


### Correzioni

* i nomi dell'Admin API rifiutano i caratteri di controllo e di direzione del testo ([#177](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/177)) ([7bb073e](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/7bb073e2561c270eadf77cd69bde6ca7baafbcfd))
* verbosity e service_tier di Chat Completions non si perdono più senza avviso ([#181](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/181)) ([a8df70a](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/a8df70a00651f3c305046c6c50f3350ede7f2948))

## [0.9.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.8.1...v0.9.0) (2026-12-25)


### Novità

* lgw diagnose raccoglie lo stato in un documento senza segreti (fase 8.4) ([#173](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/173)) ([98f0629](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/98f06293bf0c766b868d6268fdff7810c66d47ac))
* lgw verify prova ogni modello e lo confronta con la volta prima (fase 8.4) ([#175](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/175)) ([0e9f160](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/0e9f16025b69062743a267dc27783f599dd6670e))

## [0.8.1](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.8.0...v0.8.1) (2026-12-25)


### Correzioni

* il nodo che ha appena preso una prova di capacità conta come occupato ([#166](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/166)) ([b9ce339](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/b9ce339b6f7d9a6567ad74a8c673f6a77c4ad5ce))

## [0.8.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.7.0...v0.8.0) (2026-12-25)


### Novità

* capacità streaming_tools e snapshot 0.10 (fase 8.3) ([#158](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/158)) ([966d3b0](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/966d3b00eb44d81483dd0767ff5a1b07180abc6b))
* il nodo esegue le prove di capacità (fase 8.3) ([#160](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/160)) ([8e04eba](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/8e04eba8183ea5da603407a992270a46f1d8efb7))
* il piano di controllo affida le prove di capacità (fase 8.3) ([#161](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/161)) ([42c2397](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/42c2397a1b503966f57adbbccef1bce05e4f7f47))
* la console mostra e lancia le prove di capacità (fase 8.3) ([#163](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/163)) ([10a9f0c](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/10a9f0ca358ccf2d9072e38a8afa769e26fceb5c))


### Correzioni

* il nodo torna a chiedere le prove di capacità appena è libero ([#165](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/165)) ([2fc4420](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/2fc4420d776335817197449f4e0020b00e1cf324))
* limiti di dimensione sulle risposte dei provider ([#162](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/162)) ([fc4c5e1](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/fc4c5e166f8d4abfe83540575a7ac8a13f9f8b4e))

## [0.7.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.6.0...v0.7.0) (2026-12-24)


### Novità

* ricevute dal ledger in lgw confine, con --require-local (fase 8.2) ([#151](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/151)) ([18b0305](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/18b0305867224107b19533b0f71fdad235555d08))

## [0.6.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.5.2...v0.6.0) (2026-12-24)


### Novità

* anteprima del piano con x-gateway-dry-run (fase 8.1) ([#143](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/143)) ([6562823](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/65628237aad1d578b508dfbfa98ed944b254c46a))
* avvisi per i campi sconosciuti, anche in strict (fase 8.1) ([#144](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/144)) ([ba96975](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/ba96975178f4ed38d044627dbc23ce8f51695aac))
* ricevuta della richiesta in x-gateway-receipt (fase 8.1) ([#141](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/141)) ([60175b7](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/60175b71a382b3deaecc71272b41b469b1959cb2))
* ricevute nel ledger e GET /usage/receipts (fase 8.1) ([#142](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/142)) ([65cffe9](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/65cffe962b98d6b2e4bde88ffda4c7102cf8420c))
* sentinella e comando lgw confine, parte di rete (fase 8.2) ([#148](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/148)) ([1e42638](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/1e42638f143e6195d0a20444e19b941a13916428))
* vincoli della richiesta e modalità nel router (fase 8.1) ([#139](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/139)) ([ea0d7b6](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/ea0d7b6bd67ee25618db9714812b9b9a05415f4d))

## [0.5.2](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.5.1...v0.5.2) (2026-12-22)


### Correzioni

* aider-lgw si ferma davanti a un progetto con una sua configurazione di Aider ([#134](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/134)) ([e0b2e8a](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/e0b2e8ab25da56a40dad7719149baa1f442a619b))
* la guida porta negli esempi la versione del suo rilascio ([#136](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/136)) ([548e000](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/548e00092005f6fe711271e9289d1540353db61c))

## [0.5.1](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.5.0...v0.5.1) (2026-12-22)


### Correzioni

* aider-lgw fissa l'indirizzo del gateway anche nelle model settings ([#133](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/133)) ([16bc897](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/16bc897f07e557be8813a1427162615d6164319a))
* il dialetto Messages allineato al contratto (request-id, error.code, output strutturato) ([#130](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/130)) ([0fe0923](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/0fe092391d31c3f2632ccfb6cc606091f13087eb))

## [0.5.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.4.1...v0.5.0) (2026-12-21)


### Documentazione

* la documentazione allineata al primo rilascio pubblico (0.5.0) ([#128](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/128)) ([a24836e](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/a24836ea8061129283e47718c1c13cf90a077fc3))

## [0.4.1](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.4.0...v0.4.1) (2026-12-21)


### Correzioni

* la guida in locale dopo la prova con un agente (7.7 passo 7) ([#126](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/126)) ([f6e9415](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/f6e9415ccb1cf34f2a0843859a555b0dd4faaf1e))

## [0.4.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.3.1...v0.4.0) (2026-12-21)


### Novità

* lgw client per le CLI di coding (ADR-0052) ([#120](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/120)) ([f2f668a](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/f2f668a026d878ff88743bb5d8f92fb69810cb3a))
* lgw field e i modelli dal catalogo della prova (7.7) ([#121](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/121)) ([509b940](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/509b940ba1db7cd254d702311cc6d90ef4e69dcd))


### Correzioni

* la guida dell'aggiornamento e i log del nodo dopo la prova con un agente ([#117](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/117)) ([debb757](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/debb757addf02fe7895814e9f1b9eb22ad7b4712))
* lgw client provato con le CLI vere (7.7) ([#125](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/125)) ([446d956](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/446d9560138ffbb75bdb20a34dad368e932034a3))

## [0.3.1](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.3.0...v0.3.1) (2026-12-20)


### Correzioni

* la guida e lgw logs dopo la prova con un agente (7.5 passo 8) ([#115](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/115)) ([230c170](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/230c170a095f3e2e016460cb85dba1b546e6b8d7))

## [0.3.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.2.0...v0.3.0) (2026-12-20)


### Novità

* due token di sola lettura per immagini e rilasci (ADR-0046, 7.5 passo 7) ([#98](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/98)) ([3b41e0d](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/3b41e0d50df74b476fa1530cf6567bf41f841133))
* la guida installa senza token, dai link diretti del rilascio (ADR-0050) ([#112](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/112)) ([3565bda](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/3565bdaa67f6b49cc0ae3a2b08cf3c5e25d19146))
* lgw api --field e --set per i comandi della guida (7.5 passo 7) ([#100](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/100)) ([8aa3f93](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/8aa3f93a0bf4876bf1c4dff1cb7c8886fb48d26f))
* lgw reconfigure cambia URL pubblico e TLS (ADR-0048) ([#107](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/107)) ([b15bff6](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/b15bff6c212088776a6fa19f2fd839a14129b220))
* lgw reload ricarica Caddy senza riavviarlo (ADR-0048) ([#106](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/106)) ([ce3679b](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/ce3679b8869f3f9e09b9219c92c929f1545fbb65))
* note di terze parti in immagini e rilasci (ADR-0051) ([#113](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/113)) ([2391bde](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/2391bde32ee5f334bb36db6be497836f9758d006))


### Correzioni

* Caddy passa la catena degli indirizzi, decide il piano di controllo (ADR-0047) ([#102](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/102)) ([818a87e](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/818a87e2a9fd4264722b528306c3b4420d593905))
* la propagazione conta solo i nodi attivi ([#104](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/104)) ([ee32821](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/ee3282178e672be4a4ad72dd16a3ffc44cd3ec72))
* le porte interne di lgw fuori dall'intervallo delle porte effimere ([#105](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/105)) ([67f9588](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/67f958804fffb0fb5cf2bd47522975ea61fb5834))

## [0.2.0](https://github.com/MichelePolo/LLMEnterpriseGateway/compare/v0.1.0...v0.2.0) (2026-12-20)


### Novità

* chat della console nel piano di controllo e nel nodo (ADR-0036) ([#70](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/70)) ([2933230](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/2933230b00cadcc7abb262523034cb0af5d5a089))
* comando lgw con version, check e api (7.5, passo 5, prima parte) ([#89](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/89)) ([3d50ad9](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/3d50ad9afbfa03a38b24e304599746f76b58d973))
* console servita dal control-plane con le intestazioni di sicurezza (7.3, passo 7) ([#81](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/81)) ([d6c46f8](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/d6c46f837132041f63f00d286fcee53c5d4d1696))
* credenziali dei provider dal nodo con chiavi dirette e snapshot 0.7 (7.2, passo 2) ([#60](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/60)) ([88c7a3b](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/88c7a3bc49d79799384d4d249d8c03329574ecc2))
* endpoint e documentazione d'uso nella console (ADR-0033) ([#62](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/62)) ([aaa24cf](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/aaa24cfab4d82738f107a2ab7b1cd3be963ca40b))
* il nodo può usare il proprio Bifrost con GATEWAY_BIFROST_URL ([#90](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/90)) ([ce264c1](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/ce264c18f21d39f2e6f694fd422b9b19127ea750))
* immagini di control-plane e gateway con la prova in CI (7.5, passo 4) ([#88](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/88)) ([3bfd8b5](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/3bfd8b556b80a1b20bac654ab2e6c58f38a62b26))
* installazione con Bifrost senza stato, senza chiavi e senza registro (7.2, passo 3) ([#63](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/63)) ([3e5e138](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/3e5e13876a7fdb0ca4bbdfb092af4f004f1dcc77))
* lgw backup e restore con il passaggio a un nodo nuovo (7.5, passo 5, terza parte) ([#92](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/92)) ([2c5a5d7](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/2c5a5d70dcfae1c1dca20cefa1a85ad8f18f5c54))
* lgw install, status, logs e uninstall con compose e Caddy (7.5, passo 5, seconda parte) ([#91](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/91)) ([f17e0d5](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/f17e0d5968efdebb6b3550bd3b29ca833b7653a8))
* lgw upgrade e rollback con gli slot (7.5, passo 5, quarta parte) ([#93](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/93)) ([8f873fa](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/8f873fa6022cc3ca6a590d2d2d93868807fe32a0))
* modelli ospitati in casa dal provider e dal deployment (7.3, passo 4) ([#78](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/78)) ([e19c478](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/e19c4783dcf2f76889668880e6bd3deb555e9d1d))
* pagina Chat della console (ADR-0036) ([#71](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/71)) ([b3dd5df](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/b3dd5dff4aa051e3058be35170442d7089e715eb))
* prova di connessione eseguita da un nodo (ADR-0035, 7.2 passo 5) ([#66](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/66)) ([e13fd6a](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/e13fd6ab78ae77099347607f3a99c86612c05422))
* proxy fidati, indirizzo del client e limiti sul login (7.3, passo 5) ([#79](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/79)) ([2675b4e](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/2675b4ee18735eb5f87cb9f3f2c9f215d164c7eb))
* redazione degli stream ricomposti (7.3, passo 6) ([#80](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/80)) ([6a09ed3](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/6a09ed30c086ce1157c3d583a3da750d84393cd7))
* regole di uscita a ogni connessione del client OIDC (7.3, passo 3) ([#77](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/77)) ([0c2bc9b](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/0c2bc9b47eced36851b18b3c7032223626184922))
* regole di uscita a ogni connessione del nodo e snapshot 0.9 (7.3, passo 3) ([#76](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/76)) ([490d884](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/490d8845ea8eca4282ec3288fb15fe891f088d61))
* retention del ledger, token di setup in un file e ritiro ordinato del nodo (7.5, passo 3) ([#87](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/87)) ([478cc9b](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/478cc9b43b4824db42164fab4b6b01b8b26471dd))
* richieste e richieste contemporanee contate nello store all'ammissione (7.4, passi 2 e 3) ([#84](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/84)) ([2f20ab1](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/2f20ab1cf21d81f1978563027175a56c097980b6))
* snapshot compatibile tra versioni minori e limite senza contatto dei nodi (7.1) ([#57](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/57)) ([286890c](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/286890c76619b333b81aba20e8e7dbf62f04a20c))


### Correzioni

* Bifrost senza il vecchio volume e promote con lo script nuovo ([#64](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/64)) ([8a9e558](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/8a9e5588ac438b9556743aed6bf26d690f27174f))
* chat a tutta larghezza con le conversazioni a destra ([#73](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/73)) ([9c9340d](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/9c9340d6ca42695f96376b999fa03dd11c823848))
* elenco dei modelli con la chiave diretta e credenziale mascherata nel modulo del provider ([#61](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/61)) ([05def0c](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/05def0c26ec79196df35ddb042b45a91c34a9a86))
* il piano di controllo si ferma senza aspettare i long poll; 7.1 fatta ([#58](https://github.com/MichelePolo/LLMEnterpriseGateway/issues/58)) ([3b452e7](https://github.com/MichelePolo/LLMEnterpriseGateway/commit/3b452e7ae85ff3736b56004c91ebb77fb7acfec5))
