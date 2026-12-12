# ADR-0017: Console con shadcn/ui, palette semantica, i18n e temi

- **Stato:** Accettato
- **Data:** 2026-12-12
- **Decisori:** Michele Polo

## Contesto

L'[ADR-0002](0002-rust-e-react.md) fissa React e TypeScript per la console, client puro
dell'Admin API. Con lo scheletro del repository vanno scelti la libreria di componenti e le
regole visive. Requisiti indicati da Michele: shadcn/ui, una palette semantica, componenti
riusabili, predisposizione alle traduzioni e ai temi chiaro e scuro.

## Decisione

- **Build:** Vite, con Tailwind CSS 4.
- **Componenti:** [shadcn/ui](https://ui.shadcn.com) su Radix. Il codice dei componenti
  viene copiato nel repository (`src/components/ui`), non installato come dipendenza: si
  può adattare senza fork.
- **Palette semantica:** i colori sono ruoli definiti come variabili CSS in un solo file
  (`primary`, `muted`, `success`, `warning`, `info`, `destructive`, con `-foreground` e
  `-subtle`), in OKLCH. I componenti usano solo i ruoli. Un test verifica il contrasto WCAG
  AA di ogni coppia in entrambi i temi.
- **Temi:** chiaro, scuro e "sistema" con next-themes, classe `dark` su `<html>`.
- **Traduzioni:** i18next con react-i18next; italiano di riferimento, inglese come seconda
  lingua, chiavi tipizzate e test di parità tra lingue.
- **Navigazione:** React Router.
- **Client dell'Admin API:** generato dalla specifica con openapi-typescript e openapi-fetch.

I dettagli d'uso sono in [development.md](../development.md#console).

## Alternative considerate

| Alternativa | Perché scartata |
| --- | --- |
| Librerie a pacchetto (MUI, Ant Design, Mantine) | Personalizzare il tema oltre il previsto costa; lo stile resta riconoscibile e legato alla libreria |
| Colori diretti di Tailwind nei componenti | Un cambio di marchio o un tema nuovo tocca ogni file; il contrasto non è verificabile in un punto |
| react-intl (FormatJS) | Valido, ma i18next ha tipizzazione delle chiavi e rilevamento della lingua più semplici da integrare |

## Conseguenze

- Aggiornare un componente shadcn significa rigenerarlo e rivedere il diff, non aggiornare
  una versione.
- Un nuovo colore entra solo come ruolo della palette, con la sua coppia nel test di
  contrasto.
- Ogni testo visibile passa da una chiave di traduzione.
