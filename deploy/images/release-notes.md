## Installazione

Per installare o aggiornare segui la guida di questa versione, scritta anche per un agente
di coding. Scaricala in `~/lgw-guida` con `lgw` e `SHA256SUMS`, controllala ed estraila:

```sh
mkdir -p ~/lgw-guida && cd ~/lgw-guida
base=https://github.com/MichelePolo/LLMEnterpriseGateway/releases/download/v{version}
for name in lgw guida.tar.gz SHA256SUMS; do curl -fsSL -o "$name" "$base/$name"; done
sha256sum -c SHA256SUMS && chmod 755 lgw && tar -xzf guida.tar.gz
```

Poi comincia da `~/lgw-guida/guida-{version}/INSTALL.md`. Il download della guida è questo
stesso: non serve ripeterlo.

