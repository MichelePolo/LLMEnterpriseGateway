# Architecture Decision Record

Un ADR fissa una decisione architetturale: il contesto, la scelta, le alternative scartate
e le conseguenze. Serve a chi arriva dopo per capire il *perché* senza riaprire la
discussione.

## Regole

- Un file per decisione: `NNNN-titolo-breve.md`, numerazione progressiva, partendo dal
  [template](0000-template.md).
- Stati: `Proposto` → `Accettato` → eventualmente `Superato da ADR-NNNN` o `Ritirato`.
- Un ADR accettato non si riscrive. Se la decisione cambia, si scrive un nuovo ADR e si
  aggiorna solo lo stato del vecchio.
- Le decisioni piccole e reversibili non servono un ADR: bastano commit e documentazione.

## Indice

| ADR | Titolo | Stato |
| --- | --- | --- |
| [0001](0001-piano-dati-ibrido-bifrost.md) | Piano dati ibrido con Bifrost incapsulato | Accettato |
| [0002](0002-rust-e-react.md) | Rust per il nostro codice, React per la console | Accettato |
| [0003](0003-api-esterne-chat-e-messages.md) | API esterne: Chat Completions e Anthropic Messages | Accettato, modificato da 0008 |
| [0004](0004-tenancy-org-progetto-chiave.md) | Tenancy Organizzazione → Progetto → Chiave | Accettato |
| [0005](0005-logging-payload-configurabile.md) | Logging dei payload configurabile con ereditarietà a tetto | Accettato |
| [0006](0006-admin-api-fonte-di-verita.md) | Admin API unica fonte di verità, tutto dalla dashboard | Accettato |
| [0007](0007-documentazione-per-agenti.md) | Documentazione a progressive disclosure con AGENTS.md unico | Accettato |
| [0008](0008-client-cli-coding-e-responses.md) | CLI di coding come client di prima classe, Responses nel primo rilascio | Accettato |
| [0009](0009-admin-di-installazione.md) | Admin di installazione sopra le organizzazioni | Accettato |
