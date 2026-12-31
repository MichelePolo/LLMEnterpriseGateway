# MCP servers

An MCP server gives an agent tools, resources and prompts. The ones registered in the gateway
are reached with the same API key as the models: the real credential of the server stays in the
gateway, and the client never sees it.

## Address

Each server has its own:

```text
{{gateway_url}}/mcp/<name>
```

The transport is HTTP (Streamable HTTP) and the key travels as always, in
`Authorization: Bearer` or in `x-api-key`. The administrator tells you the name, which is in the
[MCP servers](/mcp-servers) page.

## Claude Code

In the `.mcp.json` file of the project. The key stays in the environment variable, so the file
can be shared:

```json
{
  "mcpServers": {
    "<name>": {
      "type": "http",
      "url": "{{gateway_url}}/mcp/<name>",
      "headers": { "Authorization": "Bearer ${LGW_API_KEY}" }
    }
  }
}
```

It works even when the models do not go through the gateway: this key is only for the MCP server.

## Codex

In the `config.toml` of Codex:

```toml
[mcp_servers.<name>]
url = "{{gateway_url}}/mcp/<name>"
bearer_token_env_var = "LGW_API_KEY"
```

> [!TIP]
> With `lgw client claude-code --url {{gateway_url}} --key-file <file> --mcp-server <name>`, or `lgw client codex`,
> the launcher gets the server too, and the key is read from the file.

## What you see

- Only the elements an administrator **approved**. If the server changes one, the client keeps
  seeing the approved definition until the new one is approved.
- Only if the server is assigned to the project of the key.
- Without the elements a policy or a content rule forbids to the key.

Content rules read the arguments and the results of the tools too.

## When a call is stopped

A tool stopped by the gateway answers with a result that has `isError: true` and the reason in
its text, so that the model can read it and try something else.

| What happens | Answer |
| --- | --- |
| The server does not exist, is off or is not assigned to the project | HTTP 404 |
| Missing or invalid key | HTTP 401 |
| The tool does not exist, is not approved or is forbidden | JSON-RPC error `-32602`, "Unknown tool" |
| A content rule stops the call or the result | `isError: true` |
| Call limit exceeded | `isError: true`, with the seconds to wait |
| The server does not answer or refuses the credential | `isError: true` |

> [!WARNING]
> If a rule stops the **result**, the tool has already done its work. Before repeating a call
> that writes or deletes, check whether the effect is already there.
