# ADR-0046: Due token di sola lettura finché il repository è privato

- **Stato:** Accettato
- **Data:** 2026-12-20
- **Decisori:** Michele Polo (indirizzo del 2026-12-20, su sua delega: la strada dei due token;
  accettato il 2026-12-20)

Supera solo il token unico dell'[ADR-0045](0045-rilasci-release-please-e-immagini.md),
nel paragrafo «Visibilità durante la 7.5». Rilasci, immagini e digest restano come sono.

## Contesto

Repository, release e immagini restano privati fino alla decisione della 7.6
([ADR-0045](0045-rilasci-release-please-e-immagini.md)). Chi installa ha quindi bisogno di
un token GitHub per due cose diverse:
- **scaricare `lgw`** dalla release, la prima volta con la guida e poi a ogni `upgrade`;
- **scaricare le immagini** da GHCR.

L'ADR-0045 prevedeva un solo token di sola lettura, per contenuti e pacchetti. Secondo la
documentazione di GitHub un token così non esiste:
- GHCR accetta solo token classici, con `read:packages`. I token fine-grained non hanno il
  permesso sui pacchetti;
- un token classico legge le release di un repository privato solo con `repo`, che dà
  anche la scrittura su tutti i repository privati della persona;
- un token fine-grained può leggere un solo repository, con Contents: read.

Il token finisce su una macchina dove lavora un agente. Un token che può scrivere è un
rischio che la guida non deve chiedere.

Due fatti verificati il 2026-12-20 con il primo rilascio di prova, la 0.2.0:
- GHCR accetta un nome utente qualsiasi con un token che ha `read:packages`: `lgw` entra
  come `lgw`;
- `lgw upgrade` scarica dalla release privata con un token che può leggerla.

## Decisione

**Due token, tutti e due di sola lettura, ognuno usato solo dove serve.**

| | Immagini | Rilasci |
| --- | --- | --- |
| Token | Classico, con il solo scope `read:packages` | Fine-grained, solo questo repository, Contents: read |
| Opzione di `lgw` | `--registry-token-file`, come oggi | `--releases-token-file`, nuova |
| Dove lo tiene `lgw` | `secrets/registry-token` | `secrets/releases-token` |
| Chi lo usa | `docker login` al registro, con una configurazione Docker in `secrets/docker` | L'API dei rilasci di GitHub: il primo `lgw` con la guida, poi `upgrade` |
| Codice d'errore se viene rifiutato | `registry.unauthorized` | `release.unauthorized`, nuovo |

- `install` e `upgrade` accettano tutte e due le opzioni. Un token passato di nuovo
  sostituisce quello tenuto, per esempio quando è scaduto.
- Il token delle immagini non va mai all'API dei rilasci, e quello dei rilasci non va mai
  al registro né nella configurazione Docker.
- `check` prova anche il token dei rilasci, se c'è: legge la release della propria
  versione. Un token sbagliato si scopre al primo comando, non al primo aggiornamento.
- `registry.unauthorized` vale ormai solo per il registro delle immagini. Il rifiuto
  dell'API dei rilasci ha il suo codice, `release.unauthorized`: il contratto di `lgw`
  vuole un codice nuovo quando un significato cambia.
- La guida chiede i due token alla persona nel punto di sosta H2, come le credenziali dei
  provider: la persona li scrive in due file, e l'agente li usa senza aprirli.
- Quando repository, release e immagini diventeranno pubblici (7.6), la guida perde
  questo passo. Le due opzioni restano, per chi tiene una copia privata.

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Un token classico con `repo` e `read:packages` | Un token solo, ma può scrivere in tutti i repository privati della persona: troppo per una macchina dove lavora un agente |
| Immagini pubbliche e repository privato | Basterebbe il token fine-grained, ma anticipa una parte della decisione della 7.6 sulla visibilità |
| Un file solo con i due token su due righe | Meno file, ma un formato in più da spiegare e da controllare, e un errore di riga manda un token nel posto sbagliato |
| Il token delle immagini anche per i rilasci, quando l'altro manca | Riporta il token che può fare tutto, e confonde quale token è stato rifiutato |

## Conseguenze

- Ogni token può fare una cosa sola, in sola lettura, e lo si capisce dal nome
  dell'opzione.
- Al punto di sosta H2 la persona crea due token invece di uno. Il passo sparisce quando
  tutto sarà pubblico.
- Un'installazione della 0.2.0 ha un token solo, usato anche per i rilasci: il suo `lgw`
  non scarica una versione più nuova con il solo token delle immagini. Le installazioni
  della 0.2.0 sono solo di prova, e nessuna deve aggiornarsi.
- Documenti da aggiornare:
  - [lgw.md](../spec/lgw.md): le opzioni e il codice nuovo;
  - [security.md](../security.md): dove va ogni token;
  - la guida d'installazione del passo 7 della 7.5;
  - [open-questions.md](../open-questions.md): la domanda si chiude.
