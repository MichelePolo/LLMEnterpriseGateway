# Una CLI di coding

**Scopo:** configurare la CLI di coding che la persona sceglie perché usi il gateway, con
`lgw client`, senza toccare la sua configurazione
([ADR-0052](../adr/0052-configurazione-iniziale-in-locale.md)).

## Prima di cominciare

- [provider.md](provider.md) è fatto, con almeno un modello che sa usare gli strumenti
  (`strumenti=true` nel catalogo).
- Lavori sul computer dove la persona usa la CLI, con il suo utente. In locale è lo stesso
  computer dell'installazione. Altrimenti, su quel computer serve il `lgw` del rilascio
  ([installazione.md](installazione.md#scaricare-lgw)), e a `lgw client` va dato l'URL del
  gateway con `--url`.

`lgw client` scrive un lanciatore, per esempio `aider-gw` in `~/.local/bin`, e i file
della CLI in `~/.config/lgw/clients/<cli>/`. Il comando di tutti i giorni della persona,
`aider` o `claude`, resta com'era, con la sua configurazione e i suoi login
([lgw.md](../spec/lgw.md#lgw-client)).

Nel menu della CLI (`/model`) la persona trova i modelli del gateway, quelli di quando gira
`lgw client`: dopo averne aggiunto uno, riesegui lo stesso comando.

## Le CLI installate

```sh
for cli in claude codex aider opencode pi; do
  if command -v "$cli" >/dev/null; then
    echo "$cli: $(timeout 10 "$cli" --version 2>/dev/null | head -n 1)"
  else
    echo "$cli: non installata"
  fi
done
```

## La scelta della persona (H6)

È il punto di sosta **H6** ([INSTALL.md](../../INSTALL.md)). Mostra alla persona le CLI
installate e questa tabella, e chiedi quale vuole:

| CLI | `lgw client` | Nota |
| --- | --- | --- |
| [Aider](https://aider.chat) | `aider` | Aperta, con qualunque provider. Chiede conferma prima di eseguire un comando del modello. Il lanciatore si ferma davanti a un progetto con una sua configurazione di Aider: la persona decide se fidarsi (`LGW_AIDER_TRUST_PROJECT=1`), non tu |
| [OpenCode](https://opencode.ai) | `opencode` | Aperta, con qualunque provider. Il lanciatore usa la riga di comando: per l'app desktop vedi [sotto](#lapp-desktop-di-opencode). Con OpenCode 2 si ferma davanti a un progetto con una sua configurazione di OpenCode: la persona decide se fidarsi (`LGW_OPENCODE_TRUST_PROJECT=1`), non tu |
| [Pi](https://github.com/earendil-works/pi) | `pi` | Aperta, con qualunque provider, piccola ed estendibile |
| Claude Code | `claude-code` | Di Anthropic, pensata per i modelli Claude. Funziona con altri modelli, con meno garanzie |
| Codex | `codex` | Di OpenAI, pensata per i modelli GPT. Funziona con altri modelli, con meno garanzie |

Consiglia una delle prime tre: sono fatte per scegliere il modello, e non legano la
persona a un fornitore. Se la CLI scelta non è installata, installarla è un'azione della
persona, con le istruzioni del suo sito: `lgw client` prepara il lanciatore lo stesso.

Scrivi la scelta in `~/lgw-guida/cli.env`, con il nome della colonna `lgw client`:

<!-- prova: cli -->
```sh
cat > ~/lgw-guida/cli.env <<'EOF'
CLI="aider"
EOF
```

## Una chiave per la CLI

Una chiave sua, così i consumi della CLI si vedono a parte e la chiave si revoca senza
toccare le altre. Poi l'attesa che arrivi ai nodi, come in
[chiavi-e-client.md](chiavi-e-client.md#la-prima-richiesta).

```sh
. ~/lgw-guida/lgw.sh
. ~/lgw-guida/cli.env
org=$(cat ~/lgw-guida/org)
project=$(cat ~/lgw-guida/project)
lgw api POST "/organizations/$org/projects/$project/keys" --set "/name=\"cli-$CLI\"" \
  --secret-out "/secret=$HOME/lgw-input/key-cli-$CLI" \
  --idempotency-key "key-cli-$CLI" --field /body/secret
for i in $(seq 1 30); do
  total=$(lgw api GET "/organizations/$org/config/propagation" --field /body/nodes_total)
  applied=$(lgw api GET "/organizations/$org/config/propagation" --field /body/nodes_applied)
  [ "$total" -ge 1 ] && [ "$applied" -eq "$total" ] && break
  sleep 1
done
echo "nodi con l'ultima configurazione: $applied su $total"
```

**Risultato atteso:** `{"saved_to":".../lgw-input/key-cli-aider"}` e `1 su 1`. La chiave
resta nel suo file: il lanciatore la rilegge a ogni avvio, e tu non la apri.

## Il lanciatore

<!-- prova: lanciatore -->
```sh
. ~/lgw-guida/lgw.sh
. ~/lgw-guida/cli.env
lgw client "$CLI" --json --key-file ~/lgw-input/key-cli-"$CLI"
```

Se la persona vuole anche un server MCP del gateway, con `claude-code` o `codex` aggiungi
`--mcp-server <nome>`, dopo averlo preparato con [mcp.md](mcp.md).

Senza `--url`, `lgw client` usa l'URL pubblico dell'installazione di `LGW_DIR`. Prende i
modelli che sanno usare gli strumenti; per sceglierne altri, o il modello di partenza,
ripeti con `--model` e `--default-model`.

**Risultato atteso:** `"ok": true`, con `result.run`, il comando da dare alla persona, e
in `result.models` i modelli che la CLI vede. Gli avvisi dicono cosa resta da fare
([diagnosi.md](diagnosi.md#avvisi)):

| Avviso | Cosa fare |
| --- | --- |
| `client.cli_missing` | La persona installa la CLI; il lanciatore funziona da quel momento |
| `client.bin_dir_not_in_path` | `result.run` è il percorso intero: dallo così alla persona, o lei aggiunge `~/.local/bin` al suo `PATH` |
| `client.small_context` | Un modello ha meno di 64k token di contesto, o un contesto che il gateway non conosce: con Ollama, [Il contesto](in-locale.md#il-contesto), poi ripeti il blocco |

Se il blocco esce con `client.file_conflict`, un file con quel nome c'è già e non l'ha
scritto `lgw`: non toccarlo, e riporta il percorso alla persona.

## Verifica

Prima la provi tu, senza interazione, in una cartella temporanea: la CLI crea un file
attraverso il gateway. Le CLI leggono stdin, per questo `< /dev/null`. Con un `--bin-dir`
diverso, cambia `bin`.

<!-- prova: salta -->
```sh
. ~/lgw-guida/cli.env
bin=~/.local/bin
dir=$(mktemp -d) && cd "$dir" || exit 1
p='Crea il file ciao.txt con dentro solo la parola ciao. Poi rispondi solo FATTO.'
case "$CLI" in
  aider) "$bin/aider-gw" --yes-always --no-git --no-pretty --message "$p" ciao.txt ;;
  opencode) "$bin/opencode-gw" run "$p" ;;
  pi) "$bin/pi-gw" -p "$p" ;;
  claude-code) "$bin/claude-gw" -p --permission-mode acceptEdits "$p" ;;
  codex) "$bin/codex-gw" exec --skip-git-repo-check -s workspace-write "$p" ;;
esac < /dev/null > risposta.txt 2> avvisi.txt
echo "uscita $?; ciao.txt: $(cat ciao.txt 2>/dev/null || echo manca)"
grep -v '^[[:space:]]*$' avvisi.txt | cut -c1-160 | head -n 5
cd && rm -r "$dir"
```

**Risultato atteso:** `uscita 0; ciao.txt: ciao`. Fra gli avvisi, questi non sono errori:

| CLI | Avviso | Perché |
| --- | --- | --- |
| Aider | `Input is not a terminal` | Lo stdin è `/dev/null` |
| OpenCode | I passi che fa, come `Read` ed `Edit` | Li scrive su stderr |
| Claude Code | `[claude-code:unrecognized_model]` | Non conosce il nome del modello |
| Codex | `Model metadata for ... not found` | Non conosce il modello e ne usa i valori generici |
| Codex | `could not find bubblewrap on PATH` | Usa la sua copia di `bwrap` |
| Codex | `configured to ask a human for approval` | Con `exec`, che non chiede conferme |

Non consigliare di installare `bubblewrap` per togliere l'avviso di Codex: su Ubuntu,
Codex userebbe quello del sistema al posto del suo, e la sandbox può smettere di
funzionare ([clients.md](../clients.md#i-lanciatori-di-lgw-client-con-un-modello-ollama)).

Poi di' alla persona di aprire `result.run` in un suo progetto e di chiedere una piccola
modifica. Con Claude Code, la prima volta, il lanciatore chiede il tema e se fidarsi della
cartella: la sua configurazione è nuova, separata da quella della persona. Non chiede il
login. Dopo qualche secondo le richieste compaiono fra i consumi di oggi:

```sh
. ~/lgw-guida/lgw.sh
lgw api GET "/usage?organization_id=$(cat ~/lgw-guida/org)&from=$(date -u +%Y-%m-%dT00:00:00Z)" \
  --field /body/buckets
```

La prima richiesta a un modello di Ollama spento può metterci un minuto, il tempo di
caricarlo: se scade, [diagnosi.md](diagnosi.md#richieste-lente).

## L'app desktop di OpenCode

L'app legge la configurazione della persona, `~/.config/opencode/opencode.json`, e si installa
anche lei come `opencode`: se c'è solo lei, `opencode-gw` si ferma e lo dice. Per usarla con il
gateway il file lo cambia la persona, o tu con il suo consenso e dopo averne fatto una copia:

```json
{
  "$schema": "https://opencode.ai/config.json",
  "enabled_providers": ["lgw"],
  "provider": {
    "lgw": {
      "npm": "@ai-sdk/openai-compatible",
      "name": "LLM Gateway",
      "options": {
        "baseURL": "<URL del gateway>/v1",
        "apiKey": "{file:<percorso intero del file con la chiave>}"
      },
      "models": { "<modello>": { "name": "<modello>" } }
    }
  }
}
```

`enabled_providers` toglie dal menu gli altri provider, e vale per tutto l'OpenCode della
persona, anche nel terminale: se vuole tenerli, lascia fuori quella riga. Poi la persona chiude
e riapre l'app.

## Se fallisce

- `lgw client` esce con un `error.code`: la sua riga è in [diagnosi.md](diagnosi.md).
- La CLI dice che la chiave del gateway manca o è vuota: il file di `--key-file` non c'è
  più. Crea un'altra chiave con il blocco sopra e un nome nuovo, poi ripeti il lanciatore.
- Codex risponde ma non legge né scrive file, e cita `bwrap: loopback: Failed
  RTM_NEWADDR: Operation not permitted`: su Ubuntu 23.10 e successive la sua sandbox ha
  bisogno di un profilo AppArmor, che la persona carica con `sudo`
  ([clients.md](../clients.md#i-lanciatori-di-lgw-client-con-un-modello-ollama)). Non
  dipende dal gateway: riportalo alla persona.
- Per un'altra CLI, riscrivi `cli.env` e ripeti la pagina da
  [Una chiave per la CLI](#una-chiave-per-la-cli). Ogni CLI ha il suo lanciatore, e
  stanno bene insieme.
