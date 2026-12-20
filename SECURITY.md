# Sicurezza

## Segnalare una vulnerabilità

Non aprire una issue pubblica. Usa la segnalazione privata di GitHub: nella scheda
**Security** del repository, **Report a vulnerability**. La segnalazione la vede solo il
manutentore.

Scrivi, se puoi:
- la versione (`lgw version --json`, o il tag del rilascio);
- il componente: nodo `gateway`, `control-plane`, console, `lgw`, immagini;
- come riprodurla, e cosa permette a chi la sfrutta.

Il progetto ha un solo manutentore: la prima risposta arriva di solito entro qualche
giorno. Una correzione esce come rilascio `fix:`, e la segnalazione diventa un avviso di
sicurezza del repository, con il tuo nome se lo vuoi.

## Versioni coperte

Il progetto è nella serie 0.x: le correzioni escono solo sull'ultima versione. Per
aggiornare: `lgw upgrade` ([guida](docs/install/aggiornamento.md)).

## Il modello di minaccia

Cosa il gateway protegge e come, minaccia per minaccia, con i test che lo verificano:
[docs/security.md](docs/security.md).
