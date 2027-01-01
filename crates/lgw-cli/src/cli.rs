//! Options and commands (docs/spec/lgw.md). The help is for people, in Italian.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};

#[derive(Debug, Parser)]
#[command(
    name = "lgw",
    version = crate::report::LGW_VERSION,
    about = "Installa e gestisce LLM Enterprise Gateway su questo host. Non fa domande: tutto arriva da opzioni e file.",
    disable_help_subcommand = true
)]
pub struct Cli {
    #[arg(
        long,
        global = true,
        default_value = "/opt/lgw",
        value_name = "CARTELLA",
        help = "La cartella dell'installazione"
    )]
    pub dir: PathBuf,

    #[arg(
        long,
        global = true,
        help = "Su stdout un solo oggetto JSON; l'avanzamento va su stderr"
    )]
    pub json: bool,

    #[arg(
        long,
        global = true,
        help = "Esegue un'operazione irreversibile; senza, il comando dice cosa farebbe"
    )]
    pub confirm: bool,

    #[arg(
        long,
        global = true,
        default_value_t = 300,
        value_name = "SECONDI",
        help = "Quanto aspettare un servizio pronto"
    )]
    pub timeout: u64,

    #[command(subcommand)]
    pub command: Cmd,
}

#[derive(Debug, Subcommand)]
pub enum Cmd {
    #[command(about = "Controlla i prerequisiti dell'installazione descritta dalle opzioni")]
    Check(InstallArgs),
    #[command(
        about = "Installa e avvia tutto, poi completa il primo avvio; rieseguito, riprende o non fa nulla"
    )]
    Install(InstallArgs),
    #[command(about = "Versione, slot attivo e stato di ogni servizio")]
    Status,
    #[command(
        about = "Fa rileggere a Caddy il Caddyfile e i certificati, senza interrompere le richieste; dopo il rinnovo di un certificato files"
    )]
    Reload,
    #[command(
        about = "Cambia URL pubblico e TLS dell'installazione (con --confirm); le opzioni non date restano"
    )]
    Reconfigure(ReconfigureArgs),
    #[command(
        about = "Aggiorna alla versione indicata, con un nodo nuovo nell'altro slot; rieseguito, riprende"
    )]
    Upgrade(UpgradeArgs),
    #[command(
        about = "Torna alla versione di prima dell'ultimo aggiornamento (irreversibile se ripristina il database, con --confirm)"
    )]
    Rollback,
    #[command(about = "Copia il database in un file")]
    Backup(BackupArgs),
    #[command(
        about = "Riporta il database al contenuto di un backup (irreversibile, con --confirm)"
    )]
    Restore(RestoreArgs),
    #[command(about = "Il log di un servizio")]
    Logs(LogsArgs),
    #[command(about = "Chiama l'Admin API con il token dell'installazione, senza mostrare segreti")]
    Api(ApiArgs),
    #[command(about = "Ferma e toglie i container; con --purge-data anche dati, segreti e backup")]
    Uninstall(UninstallArgs),
    #[command(
        about = "Legge un documento JSON da stdin e stampa il valore al puntatore, come --field"
    )]
    Field(FieldArgs),
    #[command(
        about = "Configura una CLI di coding perché usi il gateway, con un lanciatore suo, senza toccare la configurazione della persona"
    )]
    Client(ClientArgs),
    #[command(
        about = "Esegue un comando in un container senza uscita, dove l'unica strada è il gateway, e riporta ogni altro tentativo"
    )]
    Confine(ConfineArgs),
    #[command(
        about = "Raccoglie lo stato dell'installazione in un documento senza segreti: nodi, configurazione, provider, errori recenti"
    )]
    Diagnose(DiagnoseArgs),
    #[command(
        about = "Controlla che ogni modello logico risponda, con un'anteprima e una richiesta piccola, e confronta l'esito con la volta prima"
    )]
    Verify(VerifyArgs),
    #[command(
        subcommand,
        disable_help_subcommand = true,
        about = "Le ricevute firmate dal gateway"
    )]
    Receipt(ReceiptCmd),
    #[command(about = "Versione di lgw e delle immagini che installa")]
    Version,
    /// The sentinel of `lgw confine`, inside its container: not for people.
    #[command(hide = true)]
    Sentinel(crate::confine::sentinel::SentinelArgs),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tls {
    /// Caddy gets and renews the certificate.
    Acme,
    /// Certificate and key in two files.
    Files,
    /// Plain HTTP, behind a proxy that does TLS, or for a test.
    Off,
}

/// The way out of a network without a direct one (ADR-0067).
#[derive(Clone, Debug, Default, Args)]
pub struct OutboundArgs {
    #[arg(
        long,
        value_name = "URL",
        help = "Il proxy da cui uscire, http://proxy.example.com:3128, senza credenziali"
    )]
    pub outbound_proxy: Option<String>,

    #[arg(
        long,
        value_name = "FILE",
        help = "Un file con le credenziali del proxy, utente:password"
    )]
    pub outbound_proxy_auth_file: Option<PathBuf>,

    #[arg(
        long,
        value_name = "FILE",
        help = "Il certificato PEM di una CA da aggiungere a quelle di sistema, per un proxy che ispeziona il TLS"
    )]
    pub outbound_ca: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, Args)]
pub struct InstallArgs {
    #[command(flatten)]
    pub outbound: OutboundArgs,

    #[arg(
        long,
        value_name = "URL",
        help = "Tracce del nodo e di Bifrost a https://collector.example.org:4318/v1/traces, senza credenziali"
    )]
    pub otel_traces_endpoint: Option<String>,

    #[arg(
        long,
        value_name = "URL",
        help = "L'URL pubblico del gateway; decide anche la porta di Caddy"
    )]
    pub public_url: Option<String>,

    #[arg(
        long,
        value_name = "EMAIL",
        help = "L'amministratore dell'installazione, creato al primo avvio"
    )]
    pub admin_email: Option<String>,

    #[arg(long, value_enum, help = "Il TLS: acme, files o off")]
    pub tls: Option<Tls>,

    #[arg(long, value_name = "FILE", help = "Il certificato, con --tls files")]
    pub tls_cert: Option<PathBuf>,

    #[arg(
        long,
        value_name = "FILE",
        help = "La chiave del certificato, con --tls files"
    )]
    pub tls_key: Option<PathBuf>,

    #[arg(
        long,
        value_name = "EMAIL",
        help = "L'indirizzo per l'autorità di certificazione, con --tls acme"
    )]
    pub acme_email: Option<String>,

    #[arg(
        long,
        value_name = "FILE",
        help = "Un file con l'URL di un database esterno"
    )]
    pub database_url_file: Option<PathBuf>,

    #[arg(long, help = "Aggiunge Valkey, lo store dei contatori per più nodi")]
    pub valkey: bool,

    #[arg(
        long,
        value_name = "FILE",
        help = "Un file con il token di lettura del registro delle immagini"
    )]
    pub registry_token_file: Option<PathBuf>,

    #[arg(
        long,
        value_name = "FILE",
        help = "Un file con il token di lettura dei rilasci, per gli aggiornamenti"
    )]
    pub releases_token_file: Option<PathBuf>,
}

/// The options `reconfigure` changes: those of `install` about Caddy (ADR-0048).
#[derive(Clone, Debug, Default, Args)]
pub struct ReconfigureArgs {
    #[arg(
        long,
        value_name = "URL",
        help = "Il nuovo URL pubblico; decide anche le porte di Caddy"
    )]
    pub public_url: Option<String>,

    #[arg(long, value_enum, help = "Il nuovo TLS: acme, files o off")]
    pub tls: Option<Tls>,

    #[arg(
        long,
        value_name = "FILE",
        help = "Il certificato, con --tls files; senza, resta quello registrato"
    )]
    pub tls_cert: Option<PathBuf>,

    #[arg(
        long,
        value_name = "FILE",
        help = "La chiave del certificato, con --tls files; senza, resta quella registrata"
    )]
    pub tls_key: Option<PathBuf>,

    #[arg(
        long,
        value_name = "EMAIL",
        help = "L'indirizzo per l'autorità di certificazione, con --tls acme"
    )]
    pub acme_email: Option<String>,
}

#[derive(Clone, Debug, Args)]
pub struct ApiArgs {
    #[arg(value_name = "METODO", help = "GET, POST, PUT, PATCH o DELETE")]
    pub method: String,

    #[arg(
        value_name = "PERCORSO",
        help = "Il percorso dopo /admin/v1, per esempio /organizations"
    )]
    pub path: String,

    #[arg(
        long,
        value_name = "FILE",
        help = "Il corpo della richiesta, un file JSON"
    )]
    pub body_file: Option<PathBuf>,

    #[arg(
        long,
        value_name = "PUNTATORE=FILE",
        help = "Mette nel corpo, al puntatore JSON, il valore del file (un segreto)"
    )]
    pub secret_in: Vec<String>,

    #[arg(
        long,
        value_name = "PUNTATORE=FILE",
        help = "Salva il segreto della risposta a quel puntatore in quel file nuovo"
    )]
    pub secret_out: Vec<String>,

    #[arg(
        long,
        value_name = "CHIAVE",
        help = "L'intestazione Idempotency-Key, per ripetere una creazione senza doppioni"
    )]
    pub idempotency_key: Option<String>,

    #[arg(
        long,
        value_name = "ETAG",
        help = "L'intestazione If-Match, con l'etag dell'ultima lettura, per le modifiche che la chiedono"
    )]
    pub if_match: Option<String>,

    #[arg(
        long,
        value_name = "PUNTATORE",
        help = "Stampa solo quel campo del risultato, per esempio /body/id, da usare nel comando dopo"
    )]
    pub field: Option<String>,

    #[arg(
        long,
        value_name = "PUNTATORE=JSON",
        help = "Mette nel corpo, al puntatore, il valore JSON; /- in fondo aggiunge a un array"
    )]
    pub set: Vec<String>,
}

/// The services `lgw logs` knows: every name `lgw status` shows, plus `gateway` and
/// `bifrost`, those of the active slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Service {
    ControlPlane,
    Gateway,
    GatewayA,
    GatewayB,
    Bifrost,
    BifrostA,
    BifrostB,
    Caddy,
    Postgres,
    Valkey,
}

#[derive(Clone, Debug, Args)]
pub struct DiagnoseArgs {
    #[arg(
        long,
        default_value = "1h",
        value_name = "DURATA",
        help = "La finestra di consumi ed errori, per esempio 30m o 2h; al più 31 giorni"
    )]
    pub since: String,
}

#[derive(Clone, Debug, Args)]
pub struct VerifyArgs {
    #[arg(
        long,
        help = "Fa la richiesta vera anche ai modelli serviti fuori casa, che possono costare"
    )]
    pub allow_remote: bool,

    #[arg(
        long,
        value_name = "FILE",
        help = "Il riferimento del confronto: un esito salvato di lgw verify; senza, l'ultimo di verify/"
    )]
    pub baseline: Option<PathBuf>,
}

#[derive(Clone, Debug, Args)]
pub struct LogsArgs {
    #[arg(value_enum, value_name = "SERVIZIO")]
    pub service: Service,

    #[arg(
        long,
        default_value_t = 200,
        value_name = "N",
        help = "Quante righe, dalle ultime"
    )]
    pub lines: u32,

    #[arg(
        long,
        value_name = "DURATA",
        help = "Solo le righe più recenti di questa durata, per esempio 10m o 2h"
    )]
    pub since: Option<String>,
}

#[derive(Clone, Debug, Args)]
pub struct UpgradeArgs {
    #[command(flatten)]
    pub outbound: OutboundArgs,

    #[arg(
        long,
        conflicts_with_all = ["outbound_proxy", "outbound_proxy_auth_file"],
        help = "Torna a uscire senza proxy"
    )]
    pub no_outbound_proxy: bool,

    #[arg(
        long,
        conflicts_with = "outbound_ca",
        help = "Toglie la CA aggiunta con --outbound-ca"
    )]
    pub no_outbound_ca: bool,

    #[arg(
        long,
        value_name = "URL",
        help = "Tracce del nodo e di Bifrost a https://collector.example.org:4318/v1/traces, senza credenziali"
    )]
    pub otel_traces_endpoint: Option<String>,

    #[arg(
        long,
        conflicts_with = "otel_traces_endpoint",
        help = "Spegne le tracce del nodo e di Bifrost"
    )]
    pub no_otel_traces: bool,

    #[arg(
        long,
        value_name = "VERSIONE",
        help = "La versione a cui aggiornare, X.Y.Z"
    )]
    pub to: String,

    #[arg(
        long,
        value_name = "FILE",
        help = "Un file con un token nuovo per il registro delle immagini; sostituisce quello tenuto"
    )]
    pub registry_token_file: Option<PathBuf>,

    #[arg(
        long,
        value_name = "FILE",
        help = "Un file con un token nuovo per i rilasci; sostituisce quello tenuto"
    )]
    pub releases_token_file: Option<PathBuf>,
}

#[derive(Clone, Debug, Args)]
pub struct BackupArgs {
    #[arg(
        long,
        value_name = "FILE",
        help = "Il file da scrivere, che non deve esistere; predefinito backups/<data e ora>.dump"
    )]
    pub out: Option<PathBuf>,
}

#[derive(Clone, Debug, Args)]
pub struct RestoreArgs {
    #[arg(
        value_name = "FILE",
        help = "Il backup da ripristinare, scritto da lgw backup"
    )]
    pub file: PathBuf,
}

#[derive(Clone, Debug, Args)]
pub struct UninstallArgs {
    #[arg(
        long,
        help = "Toglie anche database, certificati, backup e segreti (irreversibile, con --confirm)"
    )]
    pub purge_data: bool,
}

/// The coding CLIs `lgw client` configures (ADR-0052).
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ClientKind {
    ClaudeCode,
    Codex,
    Aider,
    Opencode,
    Pi,
}

#[derive(Clone, Debug, Args)]
pub struct ClientArgs {
    #[arg(value_enum, value_name = "CLI", help = "La CLI da configurare")]
    pub cli: ClientKind,

    #[arg(
        long,
        value_name = "FILE",
        help = "Il file con una chiave del gateway, con permessi 600; il lanciatore lo rilegge a ogni avvio"
    )]
    pub key_file: PathBuf,

    #[arg(
        long,
        value_name = "URL",
        help = "L'URL del gateway, senza /v1; predefinito quello dell'installazione di --dir"
    )]
    pub url: Option<String>,

    #[arg(
        long = "model",
        value_name = "MODELLO",
        help = "Un modello da offrire alla CLI (ripetibile); predefiniti quelli con chat e strumenti"
    )]
    pub models: Vec<String>,

    #[arg(
        long,
        value_name = "MODELLO",
        help = "Il modello di partenza; predefinito il primo"
    )]
    pub default_model: Option<String>,

    #[arg(
        long = "mcp-server",
        value_name = "NOME",
        help = "Un server MCP del gateway da dare alla CLI (ripetibile); solo per claude-code e codex"
    )]
    pub mcp_servers: Vec<String>,

    #[arg(
        long,
        value_name = "CARTELLA",
        help = "Dove scrivere il lanciatore; predefinita ~/.local/bin"
    )]
    pub bin_dir: Option<PathBuf>,

    #[arg(
        long,
        value_name = "CARTELLA",
        help = "Dove scrivere i file della CLI; predefinita ~/.config/lgw/clients"
    )]
    pub config_dir: Option<PathBuf>,
}

#[derive(Clone, Debug, Args)]
pub struct FieldArgs {
    #[arg(
        value_name = "PUNTATORE",
        allow_hyphen_values = true,
        help = "Il puntatore JSON del valore, per esempio /catalog/0/id"
    )]
    pub pointer: String,
}

#[derive(Debug, Subcommand)]
pub enum ReceiptCmd {
    #[command(
        about = "Controlla una ricevuta firmata con le chiavi pubbliche del gateway, senza rete e senza installazione"
    )]
    Verify(ReceiptVerifyArgs),
}

#[derive(Clone, Debug, Args)]
pub struct ReceiptVerifyArgs {
    #[arg(
        value_name = "RICEVUTA",
        help = "Il file con il valore dell'header x-gateway-receipt-jws"
    )]
    pub file: PathBuf,

    #[arg(
        long,
        value_name = "FILE",
        help = "L'elenco delle chiavi, scaricato prima da /admin/v1/receipt-keys del gateway"
    )]
    pub keys: PathBuf,

    #[arg(
        long,
        value_name = "URL",
        help = "La ricevuta deve venire da questa installazione, carattere per carattere"
    )]
    pub issuer: Option<String>,

    #[arg(
        long,
        value_name = "FILE",
        help = "La ricevuta deve parlare di questo corpo, i byte esatti mandati al gateway; con --salt"
    )]
    pub body: Option<PathBuf>,

    #[arg(
        long,
        value_name = "VALORE",
        allow_hyphen_values = true,
        help = "Il valore dell'header x-gateway-receipt-salt; con --body"
    )]
    pub salt: Option<String>,

    #[arg(
        long,
        help = "La richiesta deve essere andata solo a destinazioni locali, almeno una"
    )]
    pub require_local: bool,
}

/// `lgw confine` (ADR-0055). The options about receipts come with step 4 of phase 8.2.
#[derive(Clone, Debug, Args)]
pub struct ConfineArgs {
    #[arg(
        long,
        value_name = "IMMAGINE",
        help = "L'immagine in cui gira il comando; se non c'è, lgw la scarica"
    )]
    pub image: String,

    #[arg(
        long,
        value_name = "FILE",
        help = "Il file con una chiave del gateway, con permessi 600"
    )]
    pub key_file: PathBuf,

    #[arg(
        long,
        value_name = "URL",
        help = "L'URL del gateway, senza /v1; predefinito quello dell'installazione di --dir"
    )]
    pub url: Option<String>,

    #[arg(
        long = "env",
        value_name = "NOME=VALORE",
        help = "Una variabile del comando (ripetibile); {gateway} e {key} diventano l'indirizzo del gateway e la chiave"
    )]
    pub env: Vec<String>,

    #[arg(
        long = "allow",
        value_name = "NOME:PORTA[=HOST:PORTA]",
        help = "Una destinazione ammessa oltre al gateway (ripetibile), per esempio db:5432=127.0.0.1:5432"
    )]
    pub allow: Vec<String>,

    #[arg(
        long,
        help = "Chiude anche le connessioni al gateway, per vedere dove vanno i ripieghi"
    )]
    pub gateway_unavailable: bool,

    #[arg(
        long,
        value_name = "FILE",
        help = "Il file con un token dell'Admin API che legga le ricevute della chiave (ruolo project_viewer), con permessi 600"
    )]
    pub token_file: Option<PathBuf>,

    #[arg(
        long,
        value_name = "ID",
        help = "L'id della chiave di --key-file, per leggerne le ricevute; obbligatoria con --token-file"
    )]
    pub key_id: Option<String>,

    #[arg(
        long,
        value_name = "URL",
        help = "L'URL dell'Admin API, senza /admin/v1; predefinito l'URL del gateway"
    )]
    pub admin_url: Option<String>,

    #[arg(
        long,
        help = "Fallisce anche se una richiesta non è rimasta in locale; richiede --token-file"
    )]
    pub require_local: bool,

    #[arg(
        last = true,
        required = true,
        value_name = "COMANDO",
        help = "Dopo --, il comando da eseguire nel container, senza shell"
    )]
    pub command: Vec<String>,
}
