//! Options and commands (docs/spec/lgw.md). The help is for people, in Italian.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};

#[derive(Debug, Parser)]
#[command(
    name = "lgw",
    version,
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
    #[command(about = "Chiama l'Admin API con il token dell'installazione, senza mostrare segreti")]
    Api(ApiArgs),
    #[command(about = "Versione di lgw e delle immagini che installa")]
    Version,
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

#[derive(Clone, Debug, Default, Args)]
pub struct InstallArgs {
    #[arg(
        long,
        value_name = "URL",
        help = "L'URL pubblico del gateway; decide anche la porta di Caddy"
    )]
    pub public_url: Option<String>,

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
}
