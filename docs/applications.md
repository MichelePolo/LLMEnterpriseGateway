# Per chi sviluppa applicazioni

Un'applicazione che usa il gateway può fare due cose in più rispetto a un client qualunque:
dichiarare dove possono andare i suoi dati, e provare che non usa altre strade. Può anche
conservare la prova di dove sono andati. Questa pagina è per chi la sviluppa.

| Cosa | Dove |
| --- | --- |
| Vincoli, ricevuta e anteprima di una richiesta | La guida «Vincoli, ricevuta e anteprima» nella console, e [clients.md](clients.md#applicazioni-vincoli-ricevuta-e-anteprima) ([ADR-0054](adr/0054-vincoli-della-richiesta-e-ricevuta.md)) |
| La ricevuta firmata, da mostrare a chi non si fida del gateway | La guida «Ricevute firmate» nella console, e [clients.md](clients.md#conservare-e-verificare-una-ricevuta-firmata) ([ADR-0061](adr/0061-ricevute-firmate.md)) |
| La prova che l'applicazione parla solo con il gateway | Questa pagina, con il comando [`lgw confine`](spec/lgw.md#lgw-confine) ([ADR-0055](adr/0055-prova-di-confinamento.md)) |

## Perché una prova dal lato dell'applicazione

Il gateway governa solo quello che passa da lui. Non vede una richiesta che va dritta al
provider: un ripiego scritto nel codice, un SDK che prende l'URL da una variabile
dimenticata, una libreria che manda telemetria al suo servizio. `lgw confine` esegue i test
dell'applicazione in un container dove l'unica strada è il gateway, e fallisce se
l'applicazione ne cerca un'altra.

## Una chiave per la prova

Conviene una chiave dedicata: le ricevute della prova si leggono per chiave, e un'altra
applicazione con la stessa chiave le mescolerebbe. Su un'installazione con `lgw`, con
progetto e organizzazione già noti:

```sh
lgw api POST "/organizations/$ORG/projects/$PRJ/keys" --set '/name="app-ci"' \
  --secret-out "/secret=$HOME/.config/lgw/keys/app-ci" --field /body/id
```

Il comando stampa l'id della chiave, che serve a `--key-id`; il segreto va solo nel file,
con permessi `600` ([lgw api e i segreti](spec/lgw.md#lgw-api-e-i-segreti)).
Per leggere le ricevute serve anche un token dell'Admin API con il ruolo `project_viewer`
sul progetto, in un file suo, anche lui con permessi `600` e fuori dalla cartella del
progetto, che il container vede. `lgw confine` prova token e Admin API prima di far girare
i test: un token sbagliato ferma la prova subito.

## Sul proprio computer

```sh
lgw confine --image node:22 --key-file ~/.config/lgw/keys/app-ci \
  --url https://gateway.example.com \
  --env OPENAI_BASE_URL={gateway}/v1 --env OPENAI_API_KEY={key} \
  --token-file ~/.config/lgw/viewer-token --key-id key_… \
  -- npm test
```

- La cartella corrente è montata in `/work`. Le dipendenze conviene installarle prima,
  fuori dalla prova: dentro, anche il registro dei pacchetti è un'altra strada, e andrebbe
  ammesso con `--allow registry.npmjs.org:443`.
- `{gateway}` e `{key}` diventano l'indirizzo del gateway visto dal container e la chiave.
  La chiave arriva al container con un file temporaneo, mai sulla riga di comando.
- Se l'applicazione legge `OPENAI_API_KEY` anche per un suo provider diretto, la variabile
  accende pure quello. In quel caso passa indirizzo e chiave con nomi tuoi, per esempio
  `--env LGW_API_KEY={key}`, e configura con quelli l'endpoint del gateway.
- Un database o un altro servizio che i test usano si ammette con `--allow`, per esempio
  `--allow db:5432=127.0.0.1:5432`: il nome `db` dentro il container, la porta 5432 del
  computer fuori.

Poi una seconda esecuzione con `--gateway-unavailable`: il gateway chiude le connessioni,
scattano i ripieghi dell'applicazione, e la prova vede dove vanno. È il caso che ha
motivato la prova: con la policy che fermava il gateway, un'applicazione ripiegava sul
provider con una sua chiave.

Un'applicazione d'esempio, con un ripiego da far trovare alla prova, è in
[examples/confine/](../examples/confine/README.md): la CI del gateway la prova così contro
un'installazione vera.

## In CI

Un esempio per GitHub Actions. Il gateway deve essere raggiungibile dal runner: un
gateway pubblico, o un runner nella rete dell'azienda. La chiave e il token stanno nei
segreti del repository.

```yaml
confinement:
  runs-on: ubuntu-24.04
  permissions:
    contents: read
  env:
    LGW_VERSION: <versione>
    LGW_SHA256: <la riga di lgw nel SHA256SUMS di quel rilascio>
  steps:
    - uses: actions/checkout@<commit>
      with:
        persist-credentials: false
    - run: npm ci
    - name: lgw
      run: |
        curl -fsSLo lgw "https://github.com/MichelePolo/LLMEnterpriseGateway/releases/download/v$LGW_VERSION/lgw"
        echo "$LGW_SHA256  lgw" | sha256sum --check && chmod +x lgw
    - name: Segreti in file
      env:
        LGW_KEY: ${{ secrets.LGW_CI_KEY }}
        LGW_TOKEN: ${{ secrets.LGW_VIEWER_TOKEN }}
      run: |
        install -m 600 /dev/null "$RUNNER_TEMP/key" && printf '%s' "$LGW_KEY" > "$RUNNER_TEMP/key"
        install -m 600 /dev/null "$RUNNER_TEMP/token" && printf '%s' "$LGW_TOKEN" > "$RUNNER_TEMP/token"
    - name: Prova di confinamento
      run: |
        ./lgw confine --json --image node:22 --key-file "$RUNNER_TEMP/key" \
          --url https://gateway.example.com \
          --env OPENAI_BASE_URL={gateway}/v1 --env OPENAI_API_KEY={key} \
          --token-file "$RUNNER_TEMP/token" --key-id ${{ vars.LGW_CI_KEY_ID }} \
          --require-local -- npm test > confine.json
    - name: Prova con il gateway irraggiungibile
      run: |
        ./lgw confine --json --image node:22 --key-file "$RUNNER_TEMP/key" \
          --url https://gateway.example.com --gateway-unavailable \
          --env OPENAI_BASE_URL={gateway}/v1 --env OPENAI_API_KEY={key} \
          -- npm test > confine-fallback.json || [ "$(jq .exit_code confine-fallback.json)" != 7 ]
    - uses: actions/upload-artifact@<commit>
      if: always()
      with:
        name: confinement
        path: confine*.json
```

- La prima prova fallisce il job se l'applicazione cerca un'altra strada (uscita `7`), se
  una richiesta arriva a una destinazione non locale o nessuna ricevuta lo prova
  (`--require-local`), o se i test falliscono: con la prova passata, `lgw` esce con il
  loro codice. Con `--require-local` la lettura delle ricevute dura almeno 70 secondi.
- Nella seconda, con il gateway chiuso, i test di solito falliscono. Lì conta solo che non
  ci siano fughe: il job si ferma solo con l'uscita `7`.
- Le azioni vanno fissate a un commit, come nella CI del gateway.
- L'hash di `lgw` si fissa nel workflow insieme alla versione, e si aggiornano insieme. Un
  `SHA256SUMS` scaricato dallo stesso rilascio protegge solo da un download rotto. `lgw`, a
  sua volta, fissa per digest le immagini che scarica.
- Il job non ha bisogno di scrivere nel repository: token in sola lettura, e un checkout
  che non conserva le credenziali, perché il job esegue un binario scaricato.

Se il runner non raggiunge un gateway, la CI può installarne uno usa e getta, con i comandi
della [guida](install/installazione.md) e un modello finto dietro, per esempio un Ollama
finto come provider. Il gateway vive pochi minuti e sparisce con il runner. Chiave e token
si creano nel job, come in [Una chiave per la prova](#una-chiave-per-la-prova), quindi non
servono segreti nel repository. La CI del gateway e quella di un'applicazione di Michele
fanno così.

## Leggere il rapporto

Con `--json` il rapporto è un oggetto con lo schema di
[spec/schemas/lgw/](../spec/schemas/lgw/0.1/output.schema.json):

| Campo di `result` | Cosa dice |
| --- | --- |
| `blocked` | I tentativi fuori dal gateway e dalle destinazioni ammesse: nome, porta, protocollo, nome TLS (SNI) e quante volte. Se non è vuoto, la prova è fallita |
| `names` | Tutti i nomi che l'applicazione ha cercato, anche quelli a cui non si è collegata |
| `gateway.connections` | Le connessioni verso il gateway |
| `receipts` | Con `--token-file`: le richieste arrivate al gateway con la chiave, quante con `local` falso, e gli avvisi |
| `command.exit_code` | Il codice d'uscita del comando dell'applicazione |

Un tentativo in `blocked` di solito è uno di questi:

- un ripiego verso il provider, nel codice o in una libreria;
- un SDK che prende l'URL da un'altra variabile, per esempio `OPENAI_BASE_URL` contro
  `OPENAI_API_BASE`;
- telemetria di una libreria, che di solito si spegne con una variabile d'ambiente;
- un controllo che l'applicazione fa da sola all'avvio, per esempio se il login di un
  provider funziona: è una richiesta al provider anche quando i modelli passano tutti dal
  gateway.

## Cosa la prova non vede

È una prova per un'applicazione distratta, non per una ostile:

- un indirizzo IP scritto nel codice non passa dal DNS della prova: la connessione fallisce,
  ma il rapporto non la nomina;
- la prova vede la rete, non i dati scritti su disco o nei log;
- vede solo i percorsi che i test esercitano.
