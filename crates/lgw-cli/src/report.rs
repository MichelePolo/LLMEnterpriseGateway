//! What a command reports: text for people, or with `--json` the one object of
//! docs/spec/lgw.md for agents. Error codes, warning codes and exit codes are the
//! contract's; a test compares them with the tables of that page.

use serde_json::{Map, Value, json};

/// Version of the output schema, spec/schemas/lgw/0.1.
pub const SCHEMA_VERSION: &str = "0.1.7";
/// Version of this `lgw`: the one of the workspace, which release-please moves. The test
/// of `upgrade` builds two versions from the same sources with `LGW_BUILD_VERSION`.
pub const LGW_VERSION: &str = match option_env!("LGW_BUILD_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

macro_rules! codes {
    ($($variant:ident = $text:literal => $exit:literal,)*) => {
        /// A stable error code, `area.reason` (docs/spec/lgw.md, "Codici d'errore").
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[allow(dead_code, reason = "the whole list of the contract; the commands still to come use the rest")]
        pub enum Code { $($variant,)* }

        impl Code {
            #[cfg(test)]
            pub const ALL: &[Code] = &[$(Code::$variant,)*];

            pub fn as_str(self) -> &'static str {
                match self { $(Code::$variant => $text,)* }
            }

            /// The exit code of the process: the class of the error.
            pub fn exit(self) -> u8 {
                match self { $(Code::$variant => $exit,)* }
            }
        }
    };
}

codes! {
    InternalError = "internal.error" => 1,
    UsageInvalid = "usage.invalid" => 2,
    UsageOptionMissing = "usage.option_missing" => 2,
    ReleaseNotFound = "release.not_found" => 2,
    BackupNotFound = "backup.not_found" => 2,
    SecretFileUnreadable = "secret.file_unreadable" => 2,
    SecretFileExposed = "secret.file_exposed" => 2,
    ClientModelUnknown = "client.model_unknown" => 2,
    ClientMcpServerUnknown = "client.mcp_server_unknown" => 2,
    ApiRequestRefused = "api.request_refused" => 2,
    ApiFieldMissing = "api.field_missing" => 2,
    FieldMissing = "field.missing" => 2,
    VerifyBaselineInvalid = "verify.baseline_invalid" => 2,
    ReceiptFileUnreadable = "receipt.file_unreadable" => 2,
    ReceiptKeysInvalid = "receipt.keys_invalid" => 2,
    ConfirmationRequired = "confirmation.required" => 3,
    OsUnsupported = "os.unsupported" => 4,
    DockerMissing = "docker.missing" => 4,
    DockerUnreachable = "docker.unreachable" => 4,
    ComposeMissing = "compose.missing" => 4,
    PortInUse = "port.in_use" => 4,
    DiskInsufficient = "disk.insufficient" => 4,
    DirNotWritable = "dir.not_writable" => 4,
    RegistryTokenMissing = "registry.token_missing" => 4,
    RegistryUnauthorized = "registry.unauthorized" => 4,
    RegistryUnreachable = "registry.unreachable" => 4,
    ReleaseUnauthorized = "release.unauthorized" => 4,
    ReleaseChecksumMismatch = "release.checksum_mismatch" => 4,
    OutboundProxyUnreachable = "outbound.proxy_unreachable" => 4,
    OutboundProxyRefused = "outbound.proxy_refused" => 4,
    OutboundDestinationUnreachable = "outbound.destination_unreachable" => 4,
    TlsFilesInvalid = "tls.files_invalid" => 4,
    DatabaseUnreachable = "database.unreachable" => 4,
    ClientUnreachable = "client.unreachable" => 4,
    ClientUnauthorized = "client.unauthorized" => 4,
    ClientNoModels = "client.no_models" => 4,
    ConfineImageUnavailable = "confine.image_unavailable" => 4,
    ConfineNetworkUnavailable = "confine.network_unavailable" => 4,
    ConfineGatewayUnreachable = "confine.gateway_unreachable" => 4,
    ConfineKeyRefused = "confine.key_refused" => 4,
    ControlPlaneNotReady = "control_plane.not_ready" => 5,
    NodeNotReady = "node.not_ready" => 5,
    CaddyNotReady = "caddy.not_ready" => 5,
    DatabaseNotReady = "database.not_ready" => 5,
    ApiUnavailable = "api.unavailable" => 5,
    ConfineReceiptsNotReady = "confine.receipts_not_ready" => 5,
    InstallNotFound = "install.not_found" => 6,
    InstallOptionsDiffer = "install.options_differ" => 6,
    InstallForeignFiles = "install.foreign_files" => 6,
    InstallLocked = "install.locked" => 6,
    SetupDoneElsewhere = "setup.done_elsewhere" => 6,
    UpgradeOlderVersion = "upgrade.older_version" => 6,
    RollbackNoPrevious = "rollback.no_previous" => 6,
    ClientFileConflict = "client.file_conflict" => 6,
    VerifyUnsupported = "verify.unsupported" => 6,
    ConfineEscaped = "confine.escaped" => 7,
    ConfineNotLocal = "confine.not_local" => 7,
    ConfineNoReceipts = "confine.no_receipts" => 7,
    VerifyRegression = "verify.regression" => 8,
    ReceiptInvalid = "receipt.invalid" => 9,
    ReceiptKeyUnknown = "receipt.key_unknown" => 9,
    ReceiptConditionUnmet = "receipt.condition_unmet" => 9,
}

/// A warning: the command succeeds anyway (docs/spec/lgw.md, "Codici degli avvisi").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WarningCode {
    TlsOff,
    OutboundEnvIgnored,
    DockerProxyMissing,
    LimitsPerNodeDuringUpgrade,
    OidcRedirectUriChanged,
    ClientCliMissing,
    ClientBinDirNotInPath,
    ClientSmallContext,
    ClientPlainHttp,
    ConfineNoRequests,
    DiagnoseServiceNotReady,
    DiagnoseNodeSilent,
    DiagnoseNodeWithoutCredentials,
    DiagnoseConfigNotApplied,
    DiagnoseProviderUnhealthy,
    DiagnoseDeploymentFailing,
    DiagnoseApiUnavailable,
    VerifyNoModels,
    VerifyRemoteSkipped,
    VerifyReceiptsMissing,
    VerifyChanged,
    VerifyModelFailing,
    VerifyNoBaseline,
}

impl WarningCode {
    #[cfg(test)]
    pub const ALL: &[WarningCode] = &[
        WarningCode::TlsOff,
        WarningCode::OutboundEnvIgnored,
        WarningCode::DockerProxyMissing,
        WarningCode::LimitsPerNodeDuringUpgrade,
        WarningCode::OidcRedirectUriChanged,
        WarningCode::ClientCliMissing,
        WarningCode::ClientBinDirNotInPath,
        WarningCode::ClientSmallContext,
        WarningCode::ClientPlainHttp,
        WarningCode::ConfineNoRequests,
        WarningCode::DiagnoseServiceNotReady,
        WarningCode::DiagnoseNodeSilent,
        WarningCode::DiagnoseNodeWithoutCredentials,
        WarningCode::DiagnoseConfigNotApplied,
        WarningCode::DiagnoseProviderUnhealthy,
        WarningCode::DiagnoseDeploymentFailing,
        WarningCode::DiagnoseApiUnavailable,
        WarningCode::VerifyNoModels,
        WarningCode::VerifyRemoteSkipped,
        WarningCode::VerifyReceiptsMissing,
        WarningCode::VerifyChanged,
        WarningCode::VerifyModelFailing,
        WarningCode::VerifyNoBaseline,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            WarningCode::TlsOff => "tls.off",
            WarningCode::OutboundEnvIgnored => "outbound.env_ignored",
            WarningCode::DockerProxyMissing => "docker.proxy_missing",
            WarningCode::LimitsPerNodeDuringUpgrade => "limits.per_node_during_upgrade",
            WarningCode::OidcRedirectUriChanged => "oidc.redirect_uri_changed",
            WarningCode::ClientCliMissing => "client.cli_missing",
            WarningCode::ClientBinDirNotInPath => "client.bin_dir_not_in_path",
            WarningCode::ClientSmallContext => "client.small_context",
            WarningCode::ClientPlainHttp => "client.plain_http",
            WarningCode::ConfineNoRequests => "confine.no_requests",
            WarningCode::DiagnoseServiceNotReady => "diagnose.service_not_ready",
            WarningCode::DiagnoseNodeSilent => "diagnose.node_silent",
            WarningCode::DiagnoseNodeWithoutCredentials => "diagnose.node_without_credentials",
            WarningCode::DiagnoseConfigNotApplied => "diagnose.config_not_applied",
            WarningCode::DiagnoseProviderUnhealthy => "diagnose.provider_unhealthy",
            WarningCode::DiagnoseDeploymentFailing => "diagnose.deployment_failing",
            WarningCode::DiagnoseApiUnavailable => "diagnose.api_unavailable",
            WarningCode::VerifyNoModels => "verify.no_models",
            WarningCode::VerifyRemoteSkipped => "verify.remote_skipped",
            WarningCode::VerifyReceiptsMissing => "verify.receipts_missing",
            WarningCode::VerifyChanged => "verify.changed",
            WarningCode::VerifyModelFailing => "verify.model_failing",
            WarningCode::VerifyNoBaseline => "verify.no_baseline",
        }
    }
}

/// Text from outside `lgw`, such as names from the Admin API, made safe for a terminal:
/// control characters and the bidirectional overrides become `\u{…}`.
pub fn printable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control()
            || matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        {
            out.push_str(&format!("\\u{{{:04X}}}", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    out
}

/// The commands of the contract, by the name the output carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Check,
    Install,
    Status,
    Reload,
    Reconfigure,
    Upgrade,
    Rollback,
    Backup,
    Restore,
    Logs,
    Api,
    Uninstall,
    Field,
    Client,
    Confine,
    Diagnose,
    Verify,
    ReceiptVerify,
    Version,
}

impl Command {
    pub const ALL: &[Command] = &[
        Command::Check,
        Command::Install,
        Command::Status,
        Command::Reload,
        Command::Reconfigure,
        Command::Upgrade,
        Command::Rollback,
        Command::Backup,
        Command::Restore,
        Command::Logs,
        Command::Api,
        Command::Uninstall,
        Command::Field,
        Command::Client,
        Command::Confine,
        Command::Diagnose,
        Command::Verify,
        Command::ReceiptVerify,
        Command::Version,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Command::Check => "check",
            Command::Install => "install",
            Command::Status => "status",
            Command::Reload => "reload",
            Command::Reconfigure => "reconfigure",
            Command::Upgrade => "upgrade",
            Command::Rollback => "rollback",
            Command::Backup => "backup",
            Command::Restore => "restore",
            Command::Logs => "logs",
            Command::Api => "api",
            Command::Uninstall => "uninstall",
            Command::Field => "field",
            Command::Client => "client",
            Command::Confine => "confine",
            Command::Diagnose => "diagnose",
            Command::Verify => "verify",
            Command::ReceiptVerify => "receipt verify",
            Command::Version => "version",
        }
    }

    /// The command that starts with `word`: `receipt` has only `receipt verify`.
    pub fn from_word(word: &str) -> Option<Command> {
        Command::ALL
            .iter()
            .copied()
            .find(|c| c.as_str().split(' ').next() == Some(word))
    }
}

/// Why a command failed: the code an agent decides on, and for the person a message and
/// the remedy, in Italian. `details` never holds a secret.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub code: Code,
    pub message: String,
    pub remedy: String,
    /// Boxed: a `Failure` travels in every `Err`, and stays small.
    pub details: Option<Box<Value>>,
}

impl Failure {
    pub fn new(code: Code, message: impl Into<String>, remedy: impl Into<String>) -> Failure {
        Failure {
            code,
            message: message.into(),
            remedy: remedy.into(),
            details: None,
        }
    }

    pub fn with_details(mut self, details: Value) -> Failure {
        self.details = Some(Box::new(details));
        self
    }

    /// Something that should not happen; `reason` is what is known, without secrets.
    pub fn internal(reason: impl std::fmt::Display) -> Failure {
        Failure::new(
            Code::InternalError,
            "Errore imprevisto di lgw.",
            "Riprova; se si ripete, riporta il messaggio e i dettagli a chi mantiene il gateway.",
        )
        .with_details(json!({ "reason": reason.to_string() }))
    }

    fn to_json(&self) -> Value {
        let mut error = Map::new();
        error.insert("code".into(), self.code.as_str().into());
        error.insert("message".into(), self.message.clone().into());
        error.insert("remedy".into(), self.remedy.clone().into());
        if let Some(details) = &self.details {
            error.insert("details".into(), (**details).clone());
        }
        Value::Object(error)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Warning {
    pub code: WarningCode,
    pub message: String,
}

/// The outcome of one command.
#[derive(Clone, Debug)]
pub struct Report {
    pub command: Command,
    pub changed: bool,
    pub result: Option<Value>,
    /// The result for people; the form of this text is not a contract.
    pub text: String,
    pub error: Option<Failure>,
    pub warnings: Vec<Warning>,
    /// The exit code of a success that is not `0`: only `confine`, which exits with the
    /// code of the application's command.
    pub exit: Option<u8>,
}

impl Report {
    pub fn success(
        command: Command,
        changed: bool,
        result: Value,
        text: impl Into<String>,
    ) -> Report {
        Report {
            command,
            changed,
            result: Some(result),
            text: text.into(),
            error: None,
            warnings: Vec::new(),
            exit: None,
        }
    }

    /// A success that exits with `code`.
    pub fn with_exit(mut self, code: u8) -> Report {
        self.exit = Some(code);
        self
    }

    pub fn failure(command: Command, failure: Failure) -> Report {
        Report {
            command,
            changed: false,
            result: None,
            text: String::new(),
            error: Some(failure),
            warnings: Vec::new(),
            exit: None,
        }
    }

    /// The exit code of the process, the same as `exit_code` in the output.
    pub fn exit_code(&self) -> u8 {
        self.error
            .as_ref()
            .map_or(self.exit.unwrap_or(0), |f| f.code.exit())
    }

    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("schema_version".into(), SCHEMA_VERSION.into());
        out.insert("ok".into(), self.error.is_none().into());
        out.insert("command".into(), self.command.as_str().into());
        out.insert("lgw_version".into(), LGW_VERSION.into());
        out.insert("changed".into(), self.changed.into());
        out.insert("exit_code".into(), self.exit_code().into());
        if let Some(result) = &self.result {
            out.insert("result".into(), result.clone());
        }
        if let Some(error) = &self.error {
            out.insert("error".into(), error.to_json());
        }
        if !self.warnings.is_empty() {
            let warnings = self
                .warnings
                .iter()
                .map(|w| json!({ "code": w.code.as_str(), "message": w.message }))
                .collect();
            out.insert("warnings".into(), Value::Array(warnings));
        }
        Value::Object(out)
    }

    /// For people: the result on stdout, warnings and the error on stderr.
    pub fn to_text(&self) -> (String, String) {
        let mut stderr = String::new();
        for w in &self.warnings {
            stderr.push_str(&format!("avviso [{}]: {}\n", w.code.as_str(), w.message));
        }
        if let Some(e) = &self.error {
            stderr.push_str(&format!(
                "errore [{}]: {}\nrimedio: {}\n",
                e.code.as_str(),
                e.message,
                e.remedy
            ));
        }
        let mut stdout = self.text.clone();
        if !stdout.is_empty() && !stdout.ends_with('\n') {
            stdout.push('\n');
        }
        (stdout, stderr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const CONTRACT: &str = include_str!("../../../docs/spec/lgw.md");
    const DIAGNOSIS: &str = include_str!("../../../docs/install/diagnosi.md");

    /// The rows of the first table after `heading` in lgw.md.
    fn table(heading: &str) -> BTreeMap<String, String> {
        table_in(CONTRACT, heading)
    }

    /// The rows of the first table after `heading`: first cell without backticks, and the
    /// second cell.
    fn table_in(doc: &str, heading: &str) -> BTreeMap<String, String> {
        let section = &doc[doc.find(heading).expect("the heading is in the page")..];
        section
            .lines()
            .skip(1)
            .skip_while(|l| !l.starts_with('|'))
            .take_while(|l| l.starts_with('|'))
            .skip(2)
            .map(|l| {
                let cells: Vec<&str> = l.trim_matches('|').split(" | ").map(str::trim).collect();
                (cells[0].trim_matches('`').to_string(), cells[1].to_string())
            })
            .collect()
    }

    #[test]
    fn the_error_codes_are_the_contracts() {
        let contract = table("## Codici d'errore");
        let ours: BTreeMap<String, String> = Code::ALL
            .iter()
            .map(|c| (c.as_str().to_string(), c.exit().to_string()))
            .collect();
        assert_eq!(
            ours, contract,
            "codes and exit codes as in docs/spec/lgw.md"
        );
    }

    #[test]
    fn the_diagnosis_page_of_the_guide_has_every_code() {
        // docs/install/diagnosi.md tells the agent what to do for each code: none missing,
        // none invented, the same exit codes.
        assert_eq!(
            table_in(DIAGNOSIS, "## Codici d'errore"),
            table("## Codici d'errore"),
            "codes and exit codes of docs/install/diagnosi.md as in docs/spec/lgw.md"
        );
        let warnings: Vec<String> = table_in(DIAGNOSIS, "## Avvisi").into_keys().collect();
        let contract: Vec<String> = table("## Codici degli avvisi").into_keys().collect();
        assert_eq!(warnings, contract, "warnings of docs/install/diagnosi.md");
    }

    #[test]
    fn the_warning_codes_are_the_contracts() {
        let contract: Vec<String> = table("## Codici degli avvisi").into_keys().collect();
        let mut ours: Vec<String> = WarningCode::ALL
            .iter()
            .map(|w| w.as_str().to_string())
            .collect();
        ours.sort();
        assert_eq!(ours, contract);
    }

    #[test]
    fn the_exit_codes_are_the_contracts_classes() {
        let classes: Vec<u8> = table("## Codici d'uscita")
            .keys()
            .map(|k| k.parse().unwrap())
            .collect();
        assert_eq!(classes, (0..=9).collect::<Vec<u8>>());
        for code in Code::ALL {
            assert!((1..=9).contains(&code.exit()), "{}", code.as_str());
        }
    }

    #[test]
    fn printable_text_has_no_control_characters_or_bidi_overrides() {
        assert_eq!(printable("Ollama"), "Ollama");
        assert_eq!(printable("a\x1b[31mb\nc"), "a\\u{001B}[31mb\\u{000A}c");
        assert_eq!(printable("x\u{202E}y"), "x\\u{202E}y");
        assert_eq!(printable("città"), "città");
    }

    #[test]
    fn a_failure_carries_its_code_in_the_output_and_the_exit_code() {
        let failure = Failure::new(Code::PortInUse, "La porta 443 è occupata.", "Liberala.")
            .with_details(json!({"port": 443}));
        let report = Report::failure(Command::Check, failure);
        assert_eq!(report.exit_code(), 4);
        let out = report.to_json();
        assert_eq!(out["ok"], false);
        assert_eq!(out["exit_code"], 4);
        assert_eq!(out["error"]["code"], "port.in_use");
        assert_eq!(out["error"]["details"]["port"], 443);
        let (stdout, stderr) = report.to_text();
        assert!(stdout.is_empty());
        assert!(stderr.contains("errore [port.in_use]") && stderr.contains("rimedio: Liberala."));
    }
}
