# In locale, con Ollama

**Scopo:** installare il gateway sul computer della persona e collegarlo al suo Ollama,
per usarne i modelli da una CLI di coding, con consumi e limiti
([ADR-0052](../adr/0052-configurazione-iniziale-in-locale.md),
[ADR-0053](../adr/0053-ollama-sullo-stesso-computer-dal-loopback.md)).

Il percorso è quello di sempre. Questa pagina dà le risposte dei punti di sosta per
questo caso, e le pagine della [mappa](../../INSTALL.md#la-mappa) fanno il resto:

1. [prerequisiti.md](prerequisiti.md), poi qui sotto [Ollama c'è?](#ollama-cè);
2. [installazione.md](installazione.md), con le [risposte di H1](#le-risposte-di-h1);
3. [primo-avvio.md](primo-avvio.md): la persona entra nella console con il token;
4. [provider.md](provider.md), con le [risposte di H2](#le-risposte-di-h2), poi qui sotto
   [Il contesto](#il-contesto);
5. [chiavi-e-client.md](chiavi-e-client.md), fino alla prima richiesta. La chiave di
   quella pagina resta, per un altro programma della persona: alla fine dille che c'è, e
   che se non le serve la revoca dalla console;
6. [cli.md](cli.md): la CLI di coding, con il punto di sosta H6.

Le CLI installate si vedono subito, con il blocco di
[cli.md](cli.md#le-cli-installate): la domanda di H6 può andare nella stessa sosta di H2,
così la persona sceglie modelli e CLI insieme.

Il login con Google è facoltativo, ed è il punto di sosta H3 di
[accesso.md](accesso.md): se la persona lo vuole, fallo dopo il primo avvio.

## Ollama c'è?

Ollama ascolta di solito su `127.0.0.1:11434`. Scrivi l'indirizzo in
`~/lgw-guida/ollama.env`: le pagine dopo lo rileggono.

<!-- prova: ollama -->
```sh
mkdir -p ~/lgw-guida
cat > ~/lgw-guida/ollama.env <<'EOF'
OLLAMA_URL="http://127.0.0.1:11434"
EOF
```

```sh
. ~/lgw-guida/ollama.env
curl -fsS -m 5 "$OLLAMA_URL/api/version"; echo
curl -fsS -m 5 "$OLLAMA_URL/api/tags" | grep -o '"name": *"[^"]*"' || echo "nessun modello"
```

**Risultato atteso:** la versione di Ollama, come `{"version":"0.40.22"}`, e i nomi dei
suoi modelli. Se non va come scritto:

| Cosa vedi | Cosa fare |
| --- | --- |
| `curl: (7)` | Ollama è spento o ascolta altrove. `ss -ltn \| grep 11434` dice dove: se è un altro indirizzo, riscrivi `ollama.env` con quello. Se non c'è, avviare o installare Ollama è un'azione della persona ([ollama.com](https://ollama.com/download)) |
| `nessun modello` | Scaricare i modelli è un'azione della persona, con `ollama pull`. Per una CLI di coding servono modelli che sanno usare gli strumenti |

Ollama non ha autenticazione: lascialo dov'è. Il gateway lo raggiunge sul loopback, perché
i suoi nodi stanno sulla rete dell'host, e la persona non deve cambiare `OLLAMA_HOST`.

## Le risposte di H1

In [installazione.md](installazione.md#le-scelte), per un'installazione che serve solo
questo computer:

| Variabile di `scelte.env` | Valore |
| --- | --- |
| `LGW_URL` | `http://127.0.0.1:<porta>`, con una porta libera, per esempio `http://127.0.0.1:18080` |
| `LGW_TLS` | `off`: il traffico non esce dal computer. L'avviso `tls.off` di `install` è atteso |
| `LGW_ADMIN_EMAIL` | L'email della persona: entra nella console come amministratrice |
| `LGW_DIR` | `/opt/lgw`, come sempre, creata dalla persona con il comando di quella pagina |

La console poi è all'URL di `LGW_URL`, e ci si entra con il token di
[primo-avvio.md](primo-avvio.md#entrare-nella-console).

## Le risposte di H2

In [provider.md](provider.md#le-scelte-del-provider), con l'indirizzo di `ollama.env`
(qui quello solito):

| Variabile di `provider.env` | Valore |
| --- | --- |
| `PROVIDER`, `FAMILY` | `ollama` |
| `NAME` | `Ollama` |
| `BASE_URL` | `OLLAMA_URL` di `ollama.env`, per esempio `http://127.0.0.1:11434` |
| `ON_PREMISES` | vuoto |
| `ALLOW_HOST`, `ALLOW_PORT` | host e porta di `BASE_URL`, per esempio `127.0.0.1` e `11434`: la voce ammette solo quella porta |
| `MODELS` | vuoto: la persona li sceglie dal [catalogo](provider.md#il-catalogo), dopo la prova |

Ollama non ha una chiave: il file `~/lgw-input/ollama-key` non serve.

## Il contesto

Il catalogo di [provider.md](provider.md#il-catalogo) dice con quale contesto Ollama
serve ogni modello. Una CLI di coding manda prompt lunghi, e Ollama ne consiglia almeno
64k token ([docs.ollama.com](https://docs.ollama.com/context-length)). Se un modello
scelto ha meno di 65536 token, o `contesto=-` con un contesto predefinito più basso o non
visto, proponi alla persona di alzarlo. È un'azione sua, con sudo. Con il servizio che
installa [ollama.com](https://ollama.com/download) su Linux:

```text
sudo systemctl edit ollama.service
    [Service]
    Environment="OLLAMA_CONTEXT_LENGTH=65536"
sudo systemctl restart ollama
```

Se `systemctl status ollama.service` non trova il servizio, o lo dà inattivo mentre Ollama
risponde, Ollama parte in un altro modo: in un container, a mano con `ollama serve`, da
un'altra macchina. La variabile va dove parte: dillo alla persona, senza cercarlo tu.

Più contesto vuol dire più memoria: se il modello non ci sta più nella GPU, Ollama lo
carica in parte sulla CPU, e risponde più piano. Il valore cambia solo i modelli con
`contesto=-`. Un modello con un contesto suo, fissato nel suo file come in `qwen4:64k`, lo
tiene: per cambiarlo, la persona ne crea una variante con `ollama create` e
`PARAMETER num_ctx`.

Poi dillo al gateway, con lo stesso valore che la persona ha scritto:

```sh
. ~/lgw-guida/lgw.sh
. ~/lgw-guida/provider.env
context=65536
org=$(cat ~/lgw-guida/org)
path="/organizations/$org/providers/$(cat ~/lgw-guida/provider-"$PROVIDER")"
lgw api PATCH "$path" --set "/default_context_window=$context" \
  --if-match "$(lgw api GET "$path" --field /etag)" --field /body/default_context_window
```

**Risultato atteso:** `65536`. I deployment senza un contesto loro lo prendono, mai oltre
il massimo del modello, e le CLI configurate con [cli.md](cli.md) lo ricevono.

Dopo: [chiavi-e-client.md](chiavi-e-client.md), poi [cli.md](cli.md).
