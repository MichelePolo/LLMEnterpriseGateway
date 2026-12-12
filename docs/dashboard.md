# Dashboard (Management Console)

Il prodotto si configura al 100% dalla dashboard web
([ADR-0006](adr/0006-admin-api-fonte-di-verita.md)). La console è un'app React +
TypeScript, client puro dell'[Admin API](spec/admin-api.md): non ha logica di dominio
propria e non parla mai con il database o con Bifrost. Componenti, palette semantica, temi e
traduzioni seguono l'[ADR-0017](adr/0017-console-shadcn-palette-semantica.md); le regole
pratiche sono in [development.md](development.md#console).

## Aree

| Area | Cosa si gestisce | Chi può farlo |
| --- | --- | --- |
| Provider ed endpoint | Tipo di provider, URL base (anche Ollama, vLLM, LM Studio), credenziali, timeout, test di connessione, stato di salute | Admin di organizzazione |
| Modelli e rotte | Modelli logici, deployment, pesi, fallback, prezzi per token, capacità (tool, vision, thinking, più risposte...), interruttori per modello logico come "consenti più risposte" e comportamento con strumenti a testo libero ("traduci" o "rifiuta") | Admin di organizzazione |
| Organizzazioni, progetti, chiavi | Creazione, budget e rate limit a cascata, modelli consentiti, emissione, rotazione e revoca delle chiavi | Admin di organizzazione e di progetto |
| Utenti e accessi | Inviti, ruoli, IdP OIDC (Google), mappatura gruppi → ruoli, domini ammessi | Admin di organizzazione |
| Policy e logging | Regole di accesso, politica dei payload con ereditarietà e blocchi | Admin di organizzazione e di progetto |
| Consumi | Cruscotti per organizzazione, progetto, chiave, modello; esportazione | Tutti i ruoli, sul proprio perimetro |
| Audit | Ricerca su modifiche di configurazione, login, letture di payload; esportazione | Admin e auditor |
| Versioni | Storico, diff, rollback, export/import | Admin di organizzazione |

## Comportamenti trasversali

- **Organizzazione e progetto `default` nascosti** finché sono gli unici: chi installa per
  un solo team non vede la gerarchia.
- **Anteprima dell'effetto:** prima di salvare un limite o una politica, la console mostra
  l'impostazione effettiva risultante sui livelli sottostanti.
- **Campi bloccati** dall'organizzazione appaiono in sola lettura con il motivo.
- **Chiavi mostrate una volta sola** alla creazione; poi solo prefisso e ultimi caratteri.
- **Ogni salvataggio** mostra la nuova versione e il tempo di propagazione ai nodi.

## Bifrost è invisibile

Quando un admin aggiunge o modifica un provider, il Config Distributor genera la
configurazione di Bifrost dal catalogo e la applica al sidecar di ogni nodo. Le credenziali
vanno nel vault cifrate e raggiungono il sidecar solo alla sincronizzazione. Se Bifrost
viene sostituito, la dashboard non cambia.

## Primo avvio

Procedura guidata protetta da token monouso stampato nei log: crea il primo
amministratore e configura il login Google. Dettagli in
[spec/configuration.md](spec/configuration.md#primo-avvio).

## Da definire

- Design system e libreria di componenti.
- Strumento di build e routing lato client.
- Internazionalizzazione (italiano e inglese?).

Vedi [open-questions.md](open-questions.md).
