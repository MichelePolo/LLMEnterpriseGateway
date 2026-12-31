# Modelli, chiavi e limiti

## Chiavi

Le chiavi API si creano nella pagina [Chiavi API](/keys), dentro un progetto. Una chiave:

- si vede **una sola volta**, alla creazione: il gateway ne conserva solo un'impronta;
- può avere una scadenza e un elenco di modelli consentiti;
- si può ruotare: la vecchia resta valida per un periodo di sovrapposizione (24 ore di
  default), poi scade. La nuova ha gli stessi limiti e le stesse regole, ma il suo consumo
  riparte da zero;
- si può revocare: smette di funzionare appena i nodi ricevono la nuova configurazione.

## Modelli

Il campo `model` indica un modello logico del gateway. `GET /v1/models` elenca solo i
modelli che la chiave può usare, in un corpo che leggono sia gli SDK OpenAI sia quelli
Anthropic:

```bash
curl {{gateway_url}}/v1/models -H "Authorization: Bearer $LGW_API_KEY"
```

## Limiti

Budget e limiti di frequenza valgono a cascata su organizzazione, progetto e chiave: ogni
richiesta deve rispettarli tutti e tre. Quando un limite è superato il gateway risponde
`429` con l'header `Retry-After`, sempre in secondi interi.

## Regole sul contenuto

Organizzazione, progetto e chiave possono avere regole su quello che passa: dati personali,
segreti, testi, strumenti. Una regola può segnalare, tenere la richiesta sui modelli in casa o
bloccarla. L'errore dice quale regola, mai il testo trovato. Uno stream già iniziato si
interrompe con un evento d'errore che ha lo stesso codice.

Ripetere la richiesta non serve. In una conversazione il testo vietato resta nella storia che il
client rimanda: conviene aprirne una nuova.

## Errori

Gli errori hanno il formato del dialetto chiamato (oggetto `error` di OpenAI o di Anthropic).
Il codice del gateway, quando c'è, sta in `error.code`.

| Situazione | HTTP |
| --- | --- |
| Chiave mancante o non valida | 401 |
| Modello non consentito alla chiave | 403 |
| Modello logico inesistente | 404 |
| Corpo non valido, funzione non supportata (`unsupported_feature`) | 400 |
| Vincoli non validi (`constraints_invalid`) o che non lasciano destinazioni (`constraints_unsatisfiable`) | 400 |
| Una regola sul contenuto ha fermato la richiesta o la risposta (`guardrail_blocked`) | 400 |
| Quota o limite di frequenza superati | 429, con `Retry-After` |
| Tutti i deployment del modello falliti | 502 o 503 |
| Timeout verso il provider | 504 |
| Provider sovraccarico (dialetto Anthropic) | 529 |

## Header di risposta

| Header | Significato |
| --- | --- |
| `x-gateway-request-id` | Id della richiesta, sempre presente: è lo stesso di audit e consumi, citalo quando chiedi supporto |
| `x-gateway-translated` | `true` quando la risposta è una traduzione da un'altra famiglia di modelli |
| `x-gateway-token-count` | `estimated` quando il conteggio dei token è una stima |
| `x-gateway-deployment` | Il deployment che ha risposto, solo se l'organizzazione lo rende visibile |
| `x-gateway-receipt` | La ricevuta: quante destinazioni hanno ricevuto la richiesta, se erano in casa, gli avvisi ([Vincoli, ricevuta e anteprima](/docs/constraints)) |
