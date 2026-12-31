# Server MCP

Un server MCP dà strumenti, risorse e prompt a un agente. Quelli registrati nel gateway si
raggiungono con la stessa chiave API dei modelli: la credenziale vera del server resta nel
gateway, e il client non la vede mai.

## Indirizzo

Ogni server ha il suo:

```text
{{gateway_url}}/mcp/<nome>
```

Il trasporto è HTTP (Streamable HTTP) e la chiave viaggia come sempre, in
`Authorization: Bearer` o in `x-api-key`. Il nome te lo dice l'amministratore, che lo trova
nella pagina [Server MCP](/mcp-servers).

## Claude Code

Nel file `.mcp.json` del progetto. La chiave resta nella variabile d'ambiente, quindi il file
si può condividere:

```json
{
  "mcpServers": {
    "<nome>": {
      "type": "http",
      "url": "{{gateway_url}}/mcp/<nome>",
      "headers": { "Authorization": "Bearer ${LGW_API_KEY}" }
    }
  }
}
```

Funziona anche se i modelli non passano dal gateway: questa chiave serve solo al server MCP.

## Codex

Nel `config.toml` di Codex:

```toml
[mcp_servers.<nome>]
url = "{{gateway_url}}/mcp/<nome>"
bearer_token_env_var = "LGW_API_KEY"
```

> [!TIP]
> Con `lgw client claude-code --url {{gateway_url}} --key-file <file> --mcp-server <nome>`, o `lgw client codex`,
> il lanciatore riceve anche il server, e la chiave si legge dal file.

## Che cosa si vede

- Solo gli elementi che un amministratore ha **approvato**. Se il server ne cambia uno, il
  client continua a vedere la definizione approvata finché non viene approvata quella nuova.
- Solo se il server è assegnato al progetto della chiave.
- Senza gli elementi vietati alla chiave da una policy o da una regola sul contenuto.

Le regole sul contenuto leggono anche gli argomenti e i risultati degli strumenti.

## Quando una chiamata viene fermata

Uno strumento fermato dal gateway risponde con un risultato che ha `isError: true` e il motivo
nel testo, così il modello lo può leggere e cambiare strada.

| Che cosa succede | Risposta |
| --- | --- |
| Il server non esiste, è spento o non è assegnato al progetto | HTTP 404 |
| Chiave mancante o non valida | HTTP 401 |
| Lo strumento non esiste, non è approvato o è vietato | errore JSON-RPC `-32602`, «Unknown tool» |
| Una regola sul contenuto ferma la chiamata o il risultato | `isError: true` |
| Limite di chiamate superato | `isError: true`, con i secondi da aspettare |
| Il server non risponde o rifiuta la credenziale | `isError: true` |

> [!WARNING]
> Se una regola ferma il **risultato**, lo strumento ha già fatto il suo lavoro. Prima di
> ripetere una chiamata che scrive o cancella, controlla se l'effetto c'è già.
