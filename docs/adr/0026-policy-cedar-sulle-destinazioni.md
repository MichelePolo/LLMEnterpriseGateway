# ADR-0026: Policy Cedar solo restrittive, valutate su ogni destinazione della rotta

- **Stato:** Accettato
- **Data:** 2026-12-13
- **Decisori:** Michele Polo (scelta «Cedar solo restrittivo» della fase 6.4; scelte 1B, 2A,
  3A e 4B della 6.4d)

## Contesto

[ADR-0015](0015-cedar-motore-di-policy.md) sceglie Cedar e chiede uno schema del gateway,
validazione prima del salvataggio e valutazione in memoria sul nodo, ma non fissa che cosa
sia una richiesta per Cedar. Un modello logico ha una rotta con più destinazioni, anche
miste (un modello locale con un fallback remoto): una regola come «solo modelli locali»
deve poter togliere il fallback senza chiudere il modello. Nella fase 6.4 Michele ha scelto
policy che possono solo restringere.

## Decisione

1. **Schema versionato** in `spec/cedar/gateway.cedarschema`, spazio `Lgw`: entità
   `Organization`, `Project` (in organizzazione), `ApiKey` (in progetto) e `Deployment`
   (attributi `model`, `provider`, `local`, `upstream_model`); azione `infer` con contesto
   `dialect`, `stream`, `tools`, `images`, `hour` e `weekday` in UTC, `max_output_tokens`
   facoltativo. Sono locali le famiglie `ollama`, `vllm`, `lmstudio` e `openai_compatible`.
2. **Solo `forbid`.** Il permesso di base è implicito; una regola `permit`, un template o
   una sorgente che non passa la validazione stretta contro lo schema danno
   `422 policy_invalid` con le diagnosi (riga e colonna). Al massimo 100 regole e 64 KiB per
   policy, 200 policy per organizzazione.
3. **Una valutazione per destinazione.** Dopo i filtri di capacità il nodo valuta ogni
   destinazione della rotta: quelle vietate escono dal piano, prima del numero massimo di
   tentativi. Se non ne resta nessuna la richiesta riceve `403` (`permission`) con gli id
   delle policy. Vale anche per `count_tokens`, che manda il prompt al provider.
4. **Audit dal ledger.** Il nodo mette gli id delle policy nell'evento di consumo
   (`outcome.policy_ids`); il piano di controllo, quando registra l'evento per la prima
   volta, scrive una voce di audit `inference.denied` per policy, con la chiave come attore.
5. **Snapshot.** Il piano di controllo inserisce le policy abilitate delle organizzazioni
   attive e le compila prima di firmare; una policy salvata che non compila più (schema
   cambiato) resta fuori, con un avviso nei log e `valid: false` nell'Admin API. Il nodo
   le compila una volta per snapshot e rifiuta uno snapshot che non riesce a compilare.
6. **Solo inferenza.** Le operazioni di amministrazione restano governate dai ruoli; lo
   schema potrà aggiungere azioni in una versione successiva.
7. **Editor e prova.** La console usa un editor CodeMirror con evidenziazione di Cedar,
   colori della palette semantica e gli errori sottolineati sulla riga; CodeMirror sta in
   un chunk a parte, caricato solo con la pagina Policy. `POST .../policies/validate` restituisce le diagnosi senza errori
   HTTP (la console lo chiama mentre si scrive); `POST .../policies/evaluate` simula una
   richiesta con le policy salvate e una bozza al posto di una di esse, destinazione per
   destinazione, senza chiamare provider.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Valutare il modello logico intero | Una rotta mista verrebbe chiusa per il solo fallback remoto |
| Permit e forbid liberi | Una policy potrebbe allargare quello che ruoli e chiavi negano; più difficile da ragionare |
| Evento di rifiuto separato dall'evento di consumo | Un secondo flusso da consegnare e deduplicare per lo stesso fatto |
| Area di testo semplice al posto di CodeMirror | Più leggera, ma senza evidenziazione né errori sulla riga (scelta 4B di Michele) |
| Policy anche sulle operazioni di amministrazione subito | Raddoppia schema e prove senza un caso d'uso chiesto per l'MVP |

## Conseguenze

- Una policy cambia il comportamento dei nodi in pochi secondi, come il resto dello
  snapshot; la prova nella console legge il database, non lo snapshot già distribuito.
- Il messaggio d'errore e l'audit dicono quale policy ha negato, non quale regola.
- Lo schema è un contratto: un attributo tolto rende non valide le policy che lo usano, che
  escono dallo snapshot finché non si correggono.
- Ora e giorno sono in UTC: una regola d'orario va scritta in UTC.
