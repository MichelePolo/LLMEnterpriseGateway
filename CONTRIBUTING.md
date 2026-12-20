# Contribuire

Grazie dell'interesse. **Per ora il codice da fuori non entra**: le pull request di chi
non è il manutentore vengono chiuse senza revisione. Il progetto ha un solo manutentore, e
i diritti sul codice restano di una persona ([ADR-0049](docs/adr/0049-licenza-agpl.md),
[ADR-0051](docs/adr/0051-licenza-apache.md)). Se un giorno i contributi si apriranno, un
nuovo ADR dirà come.

## Cosa è benvenuto

- **Issue**: un difetto, con i passi per riprodurlo, la versione (`lgw version --json`) e
  cosa ti aspettavi. Per un errore di `lgw`, il suo `error.code`.
- **Domande e proposte**, anche come issue: un caso d'uso che il gateway non copre, un
  passo della [guida d'installazione](INSTALL.md) poco chiaro.
- **Vulnerabilità**: non in una issue pubblica. Segui [SECURITY.md](SECURITY.md).

## Come lavora il repository

Per chi legge il codice, o tiene una copia per conto suo:
- la documentazione parte da [docs/README.md](docs/README.md), le decisioni stanno negli
  [ADR](docs/adr/README.md), struttura e verifiche del codice in
  [docs/development.md](docs/development.md);
- GitHub Flow: ogni modifica passa da un branch e da una pull request verso `main`, con la
  CI verde, unita con squash. Il titolo è un Conventional Commit, che release-please legge
  per versione e changelog;
- documentazione e messaggi in italiano, codice e commenti in inglese
  ([AGENTS.md](AGENTS.md)).
