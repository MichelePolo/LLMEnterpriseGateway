//! `lgw client`: configures a coding CLI to use the gateway, with a launcher and files of
//! its own, never opening the person's configuration (docs/spec/lgw.md, ADR-0052), and
//! with the gateway's models, only those, in the menu of the CLI (ADR-0065).
//!
//! The models come from `/v1/models` with the gateway key alone, so the command needs no
//! installation and no administration token. The key is never copied: the launcher
//! reads its file at every start, and where the CLI can read a file or run a command for
//! it, the key does not even enter the process environment, which the commands the CLI
//! runs for the model inherit.

use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::blocking::Client;
use reqwest::header::ACCEPT;
use reqwest::redirect::Policy;
use serde_json::{Map, Value, json};
use url::{Host, Url};

use crate::cli::{ClientArgs, ClientKind};
use crate::dir::{InstallDir, Secret, private_dir, read_secret_file, write_file};
use crate::report::{Code, Command, Failure, Report, Warning, WarningCode};

/// The start of the second line of every launcher: `lgw client` rewrites only launchers
/// that carry it.
const MARKER: &str = "# Written by lgw client";
/// The list of the files `lgw client` wrote in the folder of a CLI.
const MANIFEST: &str = ".lgw-client";
/// Below this context the prompts of a coding CLI do not fit (Ollama advises 64k).
const SMALL_CONTEXT: u32 = 65_536;
/// The context Codex gives to a model it does not know, for one of unknown context.
const CODEX_CONTEXT: u32 = 272_000;
/// The output Claude Code asks of a model it does not know.
const CLAUDE_CODE_OUTPUT: u32 = 32_000;
/// The instructions Codex gives to a model it does not know (Codex 0.180.0, Apache-2.0,
/// Copyright 2025 OpenAI: codex-rs/models-manager/prompt.md, without the two sections on
/// `update_plan`, which Codex takes out when it does not offer that tool). Its catalog of
/// models wants them in every entry; with the same text, an entry changes nothing for the
/// model.
const CODEX_INSTRUCTIONS: &str = include_str!("codex-instructions.md");
/// Shows the gateway's models in Aider's menu: Python loads it by this name.
const AIDER_HOOK: &str = include_str!("aider-hook.py");
/// The name the gateway has in the files of the CLIs.
const PROVIDER_NAME: &str = "LLM Enterprise Gateway";

impl ClientKind {
    /// The name on the command line and of the folder.
    pub fn name(self) -> &'static str {
        match self {
            ClientKind::ClaudeCode => "claude-code",
            ClientKind::Codex => "codex",
            ClientKind::Aider => "aider",
            ClientKind::Opencode => "opencode",
            ClientKind::Pi => "pi",
        }
    }

    /// The executable of the CLI, which the launcher starts.
    fn executable(self) -> &'static str {
        match self {
            ClientKind::ClaudeCode => "claude",
            ClientKind::Codex => "codex",
            ClientKind::Aider => "aider",
            ClientKind::Opencode => "opencode",
            ClientKind::Pi => "pi",
        }
    }

    /// The name people know the CLI by.
    fn title(self) -> &'static str {
        match self {
            ClientKind::ClaudeCode => "Claude Code",
            ClientKind::Codex => "Codex",
            ClientKind::Aider => "Aider",
            ClientKind::Opencode => "OpenCode",
            ClientKind::Pi => "Pi",
        }
    }

    fn launcher(self) -> String {
        format!("{}-gw", self.executable())
    }

    /// The name of the launcher before ADR-0065.
    fn old_launcher(self) -> String {
        format!("{}-lgw", self.executable())
    }
}

/// A model as `/v1/models` describes it in its `gateway` field.
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub name: String,
    pub chat: bool,
    pub tools: bool,
    pub reasoning: bool,
    pub vision: bool,
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
}

impl Model {
    fn to_json(&self) -> Value {
        let mut v = json!({
            "name": self.name,
            "tools": self.tools,
            "reasoning": self.reasoning,
            "vision": self.vision,
        });
        if let Some(n) = self.context_window {
            v["context_window"] = json!(n);
        }
        if let Some(n) = self.max_output_tokens {
            v["max_output_tokens"] = json!(n);
        }
        v
    }

    /// What the model reads, in the words of the CLIs.
    fn input(&self) -> Value {
        if self.vision {
            json!(["text", "image"])
        } else {
            json!(["text"])
        }
    }
}

/// What the files of a CLI are made from.
pub struct Setup<'a> {
    pub kind: ClientKind,
    /// The gateway, without `/v1` and without a final slash.
    pub url: &'a str,
    /// Absolute path of the key file.
    pub key_file: &'a Path,
    pub models: &'a [Model],
    pub default: &'a Model,
    /// Names of the MCP servers of the gateway to give to the CLI.
    pub mcp_servers: &'a [String],
    /// The folder of this CLI's files: `<config-dir>/<cli>`.
    pub folder: &'a Path,
    /// Absolute path of the launcher.
    pub launcher: &'a Path,
}

/// One file to write.
#[derive(Debug)]
pub struct Planned {
    pub path: PathBuf,
    pub text: String,
    pub mode: u32,
}

/// The files of a CLI, the launcher last, and the folders the CLI needs that hold none of
/// them (the configuration folder of Claude Code).
pub fn render(s: &Setup) -> (Vec<Planned>, Vec<PathBuf>) {
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    let mut config = |name: &str, text: String| {
        files.push(Planned {
            path: s.folder.join(name),
            text,
            mode: 0o600,
        });
    };
    let body = match s.kind {
        ClientKind::ClaudeCode => {
            let settings = s.folder.join("settings.json");
            let home = s.folder.join("home");
            config("settings.json", pretty(&claude_settings(s)));
            // Written even without servers: a later run must find a file of its own.
            let mcp = s.folder.join("mcp.json");
            config("mcp.json", pretty(&claude_mcp(s)));
            let mcp = if s.mcp_servers.is_empty() {
                String::new()
            } else {
                format!("--mcp-config {} ", sh(&mcp.display().to_string()))
            };
            dirs.push(home.clone());
            format!(
                "unset ANTHROPIC_API_KEY ANTHROPIC_AUTH_TOKEN CLAUDE_CODE_OAUTH_TOKEN ANTHROPIC_MODEL\n\
                 CLAUDE_CONFIG_DIR={}\n\
                 export CLAUDE_CONFIG_DIR\n\
                 exec claude {mcp}--settings {} \"$@\"\n",
                sh(&home.display().to_string()),
                sh(&settings.display().to_string()),
            )
        }
        ClientKind::Codex => {
            let home = s.folder.join("home");
            let catalog = s.folder.join("models.json");
            config("models.json", pretty(&codex_catalog(s)));
            dirs.push(home.clone());
            codex_body(s, &home, &catalog)
        }
        ClientKind::Aider => {
            let conf = s.folder.join("conf.yml");
            let metadata = s.folder.join("metadata.json");
            config(
                "conf.yml",
                // `analytics: false` is for this session only: `analytics-disable` would
                // write the refusal in the person's ~/.aider/analytics.json, for good.
                format!(
                    "{}\nanalytics: false\ncheck-update: false\nshow-release-notes: false\n",
                    header(s.kind)
                ),
            );
            config("metadata.json", pretty(&aider_metadata(s)));
            // Aider loads the .env of the home, of the repository and of the folder over
            // the environment, then the one of --env-file: ours comes last. It sets every
            // variable litellm reads for the address, OPENAI_BASE_URL first, so neither
            // the person's environment nor a project's .env can take the key elsewhere.
            // A model can still get an address of its own from the model settings of the
            // home, of the repository or of the folder: our model settings come last.
            // Without either file Aider would not say anything: the launcher refuses.
            let env_file = s.folder.join("gateway.env");
            let settings = s.folder.join("model-settings.yml");
            let base = format!("{}/v1", s.url);
            config("gateway.env", aider_env(s.kind, s.url));
            config("sitecustomize.py", AIDER_HOOK.to_string());
            config("model-settings.yml", aider_model_settings(s.kind, &base));
            format!(
                "env_file={}\n\
                 settings_file={}\n\
                 for f in \"$env_file\" \"$settings_file\"; do\n  \
                   if [ ! -s \"$f\" ]; then\n    \
                     echo \"{}: il file con l'indirizzo del gateway manca: $f\" >&2\n    \
                     exit 1\n  \
                   fi\n\
                 done\n\
                 {}\
                 AIDER_OPENAI_API_KEY=$(cat \"$key_file\")\n\
                 export AIDER_OPENAI_API_KEY\n\
                 AIDER_OPENAI_API_BASE={}\n\
                 export AIDER_OPENAI_API_BASE\n\
                 PYTHONPATH={}${{PYTHONPATH:+:$PYTHONPATH}}\n\
                 export PYTHONPATH\n\
                 exec aider --config {} --env-file \"$env_file\" --model-settings-file \"$settings_file\" \
                 --model-metadata-file {} --model {} \"$@\"\n",
                sh(&env_file.display().to_string()),
                sh(&settings.display().to_string()),
                s.kind.launcher(),
                AIDER_PROJECT_CHECK.replace("{launcher}", &s.kind.launcher()),
                sh(&base),
                sh(&s.folder.display().to_string()),
                sh(&conf.display().to_string()),
                sh(&metadata.display().to_string()),
                sh(&format!("openai/{}", s.default.name)),
            )
        }
        ClientKind::Opencode => {
            // OPENCODE_CONFIG would come before the configuration of the project, which
            // could pick another provider: the inline one comes after it.
            let file = s.folder.join("opencode.json");
            let home = s.folder.join("home");
            dirs.push(home.clone());
            config("opencode.json", pretty(&opencode_config(s)));
            format!(
                "OPENCODE_CONFIG_CONTENT=$(cat {})\n\
                 export OPENCODE_CONFIG_CONTENT\n\
                 {}",
                sh(&file.display().to_string()),
                OPENCODE_START
                    .replace("{launcher}", &s.kind.launcher())
                    .replace("{home}", &sh(&home.display().to_string()))
                    .replace("{app}", OPENCODE_APP),
            )
        }
        ClientKind::Pi => {
            config("models.json", pretty(&pi_models(s)));
            config(
                "settings.json",
                pretty(&json!({
                    "defaultProvider": "lgw",
                    "defaultModel": s.default.name,
                })),
            );
            // PI_OFFLINE: no request to pi.dev at the start, neither the version check nor
            // the refresh of its catalog of models.
            format!(
                "PI_CODING_AGENT_DIR={}\n\
                 export PI_CODING_AGENT_DIR\n\
                 PI_OFFLINE=1\n\
                 export PI_OFFLINE\n\
                 exec pi \"$@\"\n",
                sh(&s.folder.display().to_string()),
            )
        }
    };
    if !files.is_empty() {
        let mut names: Vec<String> = files
            .iter()
            .filter_map(|f| f.path.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .collect();
        names.push(MANIFEST.to_string());
        files.push(Planned {
            path: s.folder.join(MANIFEST),
            text: pretty(&json!({
                "written_by": "lgw client",
                "cli": s.kind.name(),
                "files": names,
            })),
            mode: 0o600,
        });
    }
    files.push(Planned {
        path: s.launcher.to_path_buf(),
        text: launcher(s, &body),
        mode: 0o700,
    });
    (files, dirs)
}

/// The launcher: the marker on the second line, the refusal without a key, then the part
/// of the CLI.
fn launcher(s: &Setup, body: &str) -> String {
    format!(
        "#!/bin/sh\n\
         {}\n\
         # {} through {PROVIDER_NAME} at {}, without the person's own configuration (ADR-0052).\n\
         set -eu\n\
         key_file={}\n\
         if [ ! -s \"$key_file\" ]; then\n  \
           echo \"{}: la chiave del gateway manca o è vuota: $key_file\" >&2\n  \
           exit 1\n\
         fi\n\
         {body}",
        header(s.kind),
        s.kind.title(),
        s.url,
        sh(&s.key_file.display().to_string()),
        s.kind.launcher(),
    )
}

fn header(kind: ClientKind) -> String {
    format!(
        "{MARKER} (docs/spec/lgw.md): rerun `lgw client {}` to change it.",
        kind.name()
    )
}

/// The smallest of the known values: a CLI with one value for the whole session must not
/// go past any of its models.
fn smallest(models: &[Model], value: fn(&Model) -> Option<u32>) -> Option<u32> {
    models.iter().filter_map(value).min()
}

fn claude_settings(s: &Setup) -> Value {
    let mut env = Map::new();
    let mut set = |k: &str, v: String| {
        env.insert(k.to_string(), Value::String(v));
    };
    set("ANTHROPIC_BASE_URL", s.url.to_string());
    // Where sessions start, until the person saves another model with /model: ANTHROPIC_MODEL
    // would come before their choice, so it is emptied, whoever sets it.
    set("ANTHROPIC_DEFAULT_MODEL", s.default.name.clone());
    set("ANTHROPIC_MODEL", String::new());
    for (slot, family) in [
        ("ANTHROPIC_DEFAULT_OPUS_MODEL", "opus"),
        ("ANTHROPIC_DEFAULT_SONNET_MODEL", "sonnet"),
        ("ANTHROPIC_DEFAULT_HAIKU_MODEL", "haiku"),
        ("ANTHROPIC_DEFAULT_FABLE_MODEL", "fable"),
    ] {
        set(slot, claude_alias(s, family).to_string());
    }
    // Subagents follow the model of the session.
    set("CLAUDE_CODE_SUBAGENT_MODEL", "inherit".into());
    // An unknown model is taken for one with a million tokens of context. Claude Code
    // applies this to the models it does not know: the Claude ones keep their own.
    if let Some(n) = smallest(s.models, |m| m.context_window) {
        set("CLAUDE_CODE_MAX_CONTEXT_TOKENS", n.to_string());
    }
    // This one applies to every model: only when a model takes less than Claude Code asks.
    if let Some(n) = smallest(s.models, |m| m.max_output_tokens).filter(|n| *n < CLAUDE_CODE_OUTPUT)
    {
        set("CLAUDE_CODE_MAX_OUTPUT_TOKENS", n.to_string());
    }
    if !s.default.reasoning {
        set("MAX_THINKING_TOKENS", "0".into());
    }
    set("CLAUDE_CODE_DISABLE_EXPERIMENTAL_BETAS", "1".into());
    set("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1".into());
    // A cloud provider would come before the gateway's key.
    for provider in [
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
    ] {
        set(provider, String::new());
    }
    json!({
        "apiKeyHelper": format!("cat {}", sh(&s.key_file.display().to_string())),
        "env": env,
        // The menu of /model: the gateway's models instead of the built-in ones.
        "modelPicker": {
            "replaceBuiltInOptions": true,
            "options": s.models.iter().map(|m| json!({
                "model": m.name,
                "description": PROVIDER_NAME,
            })).collect::<Vec<_>>(),
        },
        "skipWebFetchPreflight": true,
    })
}

/// The gateway's model behind an alias of Claude Code, which also uses `haiku` for its
/// background tasks. Starting with a Claude model, the first of that family; otherwise the
/// starting model, so a session with a model at home does not reach a paid one on its own.
fn claude_alias<'a>(s: &'a Setup, family: &str) -> &'a str {
    let claude = |m: &&Model| m.name.starts_with("claude-");
    Some(s.default)
        .filter(claude)
        .and_then(|_| {
            s.models
                .iter()
                .filter(claude)
                .find(|m| m.name.contains(family))
        })
        .map_or(&s.default.name, |m| &m.name)
}

/// The MCP servers of the gateway. The key comes from its file at every connection, so it
/// is neither here nor in the environment.
fn claude_mcp(s: &Setup) -> Value {
    let headers = format!(
        r#"printf '{{"Authorization":"Bearer %s"}}' "$(cat {})""#,
        sh(&s.key_file.display().to_string())
    );
    let servers = s.mcp_servers.iter().map(|name| {
        let server = json!({
            "type": "http",
            "url": mcp_url(s.url, name),
            "headersHelper": headers,
        });
        (name.clone(), server)
    });
    json!({ "mcpServers": servers.collect::<Map<_, _>>() })
}

fn mcp_url(url: &str, name: &str) -> String {
    format!("{url}/mcp/{name}")
}

/// The catalog Codex takes instead of its own, for /model and for what it knows of each
/// model. Apart from the name, the context and the images, an entry is the one Codex makes
/// up for a model it does not know.
fn codex_catalog(s: &Setup) -> Value {
    let models = s.models.iter().enumerate().map(|(i, m)| {
        json!({
            "slug": m.name,
            "display_name": m.name,
            "description": PROVIDER_NAME,
            "priority": i,
            "visibility": "list",
            "supported_in_api": true,
            "supported_reasoning_levels": [],
            "shell_type": "unified_exec",
            "support_verbosity": false,
            "truncation_policy": {"mode": "bytes", "limit": 10_000},
            "experimental_supported_tools": [],
            "include_apps_usage_instructions": false,
            "context_window": m.context_window.unwrap_or(CODEX_CONTEXT),
            "input_modalities": m.input(),
            "base_instructions": CODEX_INSTRUCTIONS,
        })
    });
    json!({ "models": models.collect::<Vec<_>>() })
}

/// Codex gets a folder of its own, where it saves the model picked in /model: in the
/// person's, the choice would change their `codex` too.
fn codex_body(s: &Setup, home: &Path, catalog: &Path) -> String {
    let provider = format!(
        "model_providers.lgw={{name={}, base_url={}, env_key=\"LGW_CLIENT_KEY\", wire_api=\"responses\"}}",
        toml_str(PROVIDER_NAME),
        toml_str(&format!("{}/v1", s.url)),
    );
    let mut overrides = vec![
        "model_provider=\"lgw\"".to_string(),
        provider,
        format!(
            "model_catalog_json={}",
            toml_str(&catalog.display().to_string())
        ),
    ];
    for name in s.mcp_servers {
        overrides.push(format!(
            "mcp_servers.{name}={{url={}, bearer_token_env_var=\"LGW_CLIENT_KEY\"}}",
            toml_str(&mcp_url(s.url, name)),
        ));
    }
    // The person's saved ChatGPT login is not even read.
    overrides.push("cli_auth_credentials_store=\"ephemeral\"".into());
    overrides.push("check_for_update_on_startup=false".into());
    overrides.push("analytics.enabled=false".into());
    // A search the gateway cannot serve, and that would leave through OpenAI.
    overrides.push("web_search=\"disabled\"".into());
    // The model picked in /model comes before the starting one, as long as the gateway has
    // it. The names have no character that means something in TOML or in the shell.
    let mut body = format!(
        "LGW_CLIENT_KEY=$(cat \"$key_file\")\n\
         export LGW_CLIENT_KEY\n\
         CODEX_HOME={}\n\
         export CODEX_HOME\n\
         model={}\n\
         saved=$(sed -n '/^\\[/q; s/^model = \"\\([^\"]*\\)\"$/\\1/p' \"$CODEX_HOME/config.toml\" 2>/dev/null) || saved=\n\
         if [ -n \"$saved\" ] && grep -qF \"\\\"slug\\\": \\\"$saved\\\"\" {}; then\n  \
           model=$saved\n\
         fi\n\
         exec codex \\\n  -c \"model=\\\"$model\\\"\" \\\n",
        sh(&home.display().to_string()),
        sh(&s.default.name),
        sh(&catalog.display().to_string()),
    );
    for o in overrides {
        body.push_str(&format!("  -c {} \\\n", sh(&o)));
    }
    body.push_str("  \"$@\"\n");
    body
}

/// The .env Aider loads last: the address of the gateway in every variable litellm reads
/// for it (OPENAI_BASE_URL before OPENAI_API_BASE), and its proxy switch off. No key.
/// The URL is a parsed one: it has no `"`, `\` or `{`, so the quotes are enough.
/// A gateway on this computer is never behind a proxy, and a project's .env could name one
/// to read the key: NO_PROXY keeps it out.
fn aider_env(kind: ClientKind, url: &str) -> String {
    let mut text = header(kind);
    text.push('\n');
    for var in [
        "AIDER_OPENAI_API_BASE",
        "OPENAI_BASE_URL",
        "OPENAI_API_BASE",
    ] {
        text.push_str(&format!("{var}=\"{url}/v1\"\n"));
    }
    if let Some(host) = Url::parse(url)
        .ok()
        .filter(is_local)
        .as_ref()
        .and_then(Url::host_str)
    {
        let host = host.trim_matches(['[', ']']);
        text.push_str(&format!("NO_PROXY=\"{host}\"\nno_proxy=\"{host}\"\n"));
    }
    text.push_str("USE_LITELLM_PROXY=\"false\"\n");
    text
}

/// The part of the Aider launcher that stops before a project with an Aider configuration
/// of its own, before the key is read. `{launcher}` is the name of the launcher.
const AIDER_PROJECT_CHECK: &str = r#"# Aider reads .aider.conf.yml and .aider.model.settings.yml in the folder and in the root
# of the repository, also of the files passed, and they can run commands with the key in
# the environment (lint-cmd) or send the requests elsewhere (set-env, model_list). Every
# folder from here and from each argument up to / is looked at, the home excepted, and a
# git directory on the way stops too: its core.worktree can name any other folder.
# A .env is common, and stops only when it sets a name that can do the same: an option of
# Aider, a proxy, a certificate, or what git, Python and the shell run or load. The names
# are looked for anywhere, not only at the start of a line: a comment stops too, a .env
# written to hide one does not get through.
# LGW_AIDER_TRUST_PROJECT=1 says that the person trusts the project (docs/spec/lgw.md).
if [ "${LGW_AIDER_TRUST_PROJECT:-}" != 1 ]; then
  if ! realpath -m / >/dev/null 2>&1; then
    echo "{launcher}: per controllare il progetto serve realpath con -m (coreutils)" >&2
    exit 1
  fi
  home=$(cd "${HOME:-/nonexistent}" 2>/dev/null && pwd -P) || home=
  found=
  risky='(^|[^A-Za-z0-9_])(AIDER_[A-Z0-9_]*|LITELLM_[A-Z0-9_]*|GIT_[A-Z0-9_]*|LD_[A-Z0-9_]*|DYLD_[A-Z0-9_]*|PYTHON[A-Z0-9_]*|SSL_[A-Z0-9_]*|[A-Za-z0-9_]*_[Pp][Rr][Oo][Xx][Yy]|[A-Z0-9_]*_CA_BUNDLE|BASH_ENV|ENV|SHELL|PATH|HOME|XDG_CONFIG_HOME|EDITOR|VISUAL|PAGER|BROWSER|NODE_OPTIONS)[^A-Za-z0-9_=]*='
  for arg in "$(pwd -P)" "$@"; do
    d=$(realpath -m -- "${arg#--*=}" 2>/dev/null) || continue
    case $d in /*) ;; *) continue ;; esac
    while :; do
      if [ "$d" != "$home" ]; then
        for f in .aider.conf.yml .aider.model.settings.yml; do
          if [ -f "$d/$f" ]; then
            found="$found  $d/$f
"
          fi
        done
        if [ -f "$d/.env" ] && LC_ALL=C grep -aqE "$risky" "$d/.env"; then
          found="$found  $d/.env (imposta variabili che Aider o i suoi programmi usano)
"
        fi
        if [ -d "$d/refs" ] && { [ -f "$d/HEAD" ] || [ -L "$d/HEAD" ]; }; then
          found="$found  $d (cartella git)
"
        fi
      fi
      [ "$d" != / ] || break
      d=$(dirname -- "$d")
    done
  done
  if [ -n "$found" ]; then
    echo "{launcher}: il progetto ha una configurazione di Aider, che può eseguire comandi o mandare altrove le richieste:" >&2
    printf '%s' "$found" | sort -u >&2
    echo "Se ti fidi del progetto: LGW_AIDER_TRUST_PROJECT=1 {launcher} ..." >&2
    exit 1
  fi
fi
"#;

/// A string in the executable of OpenCode's desktop app, and not in its command line.
const OPENCODE_APP: &str = "ai.opencode.desktop";

/// The part of the OpenCode launcher that finds the command line and starts it.
const OPENCODE_START: &str = r#"# The desktop app installs itself as `opencode` too, and would only open its window.
cli=
app=
set -f
IFS=:
for dir in $PATH; do
  file=${dir:-.}/opencode
  if [ -f "$file" ] && [ -x "$file" ]; then
    if LC_ALL=C grep -qaF '{app}' "$file"; then
      app=$file
    else
      cli=$file
      break
    fi
  fi
done
unset IFS
set +f
if [ -z "$cli" ]; then
  if [ -n "$app" ]; then
    echo "{launcher}: $app è l'app desktop di OpenCode, che non passa da questo lanciatore." >&2
    echo "Installa la riga di comando di OpenCode, o collega l'app al gateway (docs/install/cli.md)." >&2
  else
    echo "{launcher}: OpenCode non è installato (manca opencode nel PATH)" >&2
  fi
  exit 1
fi
case $("$cli" --version 2>/dev/null </dev/null || true) in
  1.* | *v1.*) exec "$cli" "$@" ;;
esac
# From version 2 a server in the background, shared with the person's own OpenCode and the
# app, holds the configuration it started with: it would ignore this one, without a word, or
# keep it for them. --standalone starts a private server; the folder keeps the person's
# configuration out, which could enable other providers over ours. So could the project's;
# leaving it out would lose its AGENTS.md too: the launcher stops instead.
case ${1:-} in
  service | acp | pair)
    echo "{launcher}: «$1» usa il servizio di OpenCode in background, che non conosce il gateway: lancialo con opencode" >&2
    exit 1
    ;;
esac
OPENCODE_CONFIG_DIR={home}
export OPENCODE_CONFIG_DIR
if [ "${LGW_OPENCODE_TRUST_PROJECT:-}" != 1 ]; then
  # Any configuration stops, unread: a model added under our provider can have an address of
  # its own, and gets the key. Asking OpenCode would run the plugins before the person decides.
  # In .opencode an agent can allow every command: all of it counts, except the folder where
  # the installer of OpenCode puts the executable, in the home.
  found=
  for arg in . "$@"; do
    case $arg in --*=*) arg=${arg#*=} ;; esac
    [ -d "$arg" ] || continue
    for how in -L -P; do
      dir=$(CDPATH= cd -- "$arg" && pwd $how)
      while :; do
        # Without the permission to list it, its files still open by name.
        [ ! -d "$dir/.opencode" ] || [ -r "$dir/.opencode" ] || found="$found  $dir/.opencode
"
        for file in "$dir/opencode.json" "$dir/opencode.jsonc" "$dir/.opencode/"*; do
          case $file in */.opencode/bin) continue ;; esac
          [ ! -e "$file" ] || found="$found  $file
"
        done
        case $dir in / | //) break ;; esac
        dir=$(dirname -- "$dir")
      done
    done
  done
  if [ -n "$found" ]; then
    echo "{launcher}: il progetto ha una sua configurazione di OpenCode, che può mandare altrove le richieste e la chiave del gateway:" >&2
    printf '%s' "$found" | sort -u >&2
    echo "Se ti fidi del progetto: LGW_OPENCODE_TRUST_PROJECT=1 {launcher} ..." >&2
    exit 1
  fi
fi
case ${1:-} in
  serve | upgrade | update | uninstall) exec "$cli" "$@" ;;
esac
exec "$cli" --standalone "$@"
"#;

/// The model settings Aider reads last. `aider/extra_params` goes over the parameters of
/// every model, and Aider hands them to litellm: a project's model settings cannot give a
/// model another `api_base`, nor a `base_url`, which litellm takes over `api_base`. A
/// JSON string is a YAML one.
fn aider_model_settings(kind: ClientKind, base: &str) -> String {
    let base = Value::String(base.to_string());
    format!(
        "{}\n- name: aider/extra_params\n  extra_params:\n    api_base: {base}\n    base_url: {base}\n",
        header(kind)
    )
}

fn aider_metadata(s: &Setup) -> Value {
    let mut all = Map::new();
    for m in s.models {
        let mut v = json!({
            "litellm_provider": "openai",
            "mode": "chat",
            "input_cost_per_token": 0,
            "output_cost_per_token": 0,
            "supports_function_calling": m.tools,
            "supports_vision": m.vision,
            "supports_reasoning": m.reasoning,
        });
        if let Some(n) = m.context_window {
            v["max_input_tokens"] = json!(n);
        }
        if let Some(n) = m.max_output_tokens {
            v["max_output_tokens"] = json!(n);
            v["max_tokens"] = json!(n);
        }
        all.insert(format!("openai/{}", m.name), v);
    }
    Value::Object(all)
}

/// The format of OpenCode 1.x, the one `npm install opencode-ai` gives (1.19.6 when
/// tried, see docs/clients.md).
fn opencode_config(s: &Setup) -> Value {
    let mut models = Map::new();
    for m in s.models {
        let mut v = json!({
            "name": m.name,
            "tool_call": m.tools,
            "reasoning": m.reasoning,
            "attachment": m.vision,
            "modalities": {"input": m.input(), "output": ["text"]},
        });
        if let Some(limit) = opencode_limit(m) {
            v["limit"] = limit;
        }
        models.insert(m.name.clone(), v);
    }
    let default = format!("lgw/{}", s.default.name);
    json!({
        "$schema": "https://opencode.ai/config.json",
        "model": default,
        // Titles and summaries too: otherwise another provider of the person would get them.
        "small_model": default,
        // A model of another provider, chosen by an agent of the person or of the
        // project, fails instead of leaving the gateway; and no session is published.
        "enabled_providers": ["lgw"],
        "share": "disabled",
        "autoupdate": false,
        "provider": {
            "lgw": {
                "name": PROVIDER_NAME,
                "npm": "@ai-sdk/openai-compatible",
                "options": {
                    "baseURL": format!("{}/v1", s.url),
                    "apiKey": format!("{{file:{}}}", s.key_file.display()),
                },
                "models": models,
            },
        },
    })
}

/// OpenCode wants the context and the output together, or neither: without a context it
/// never compacts, and Ollama drops the start of a prompt that does not fit. The output
/// is the room OpenCode keeps free and the cap of an answer; when the gateway does not
/// know it, a quarter of the context, at most the 32000 OpenCode caps it to anyway.
fn opencode_limit(m: &Model) -> Option<Value> {
    let context = m.context_window?;
    let output = m.max_output_tokens.unwrap_or((context / 4).min(32_000));
    Some(json!({"context": context, "output": output}))
}

fn pi_models(s: &Setup) -> Value {
    let models: Vec<Value> = s
        .models
        .iter()
        .map(|m| {
            let mut v = json!({
                "id": m.name,
                "name": m.name,
                "reasoning": m.reasoning,
                "input": m.input(),
                "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0},
            });
            if let Some(n) = m.context_window {
                v["contextWindow"] = json!(n);
            }
            if let Some(n) = m.max_output_tokens {
                v["maxTokens"] = json!(n);
            }
            v
        })
        .collect();
    json!({
        "providers": {
            "lgw": {
                "name": PROVIDER_NAME,
                "baseUrl": format!("{}/v1", s.url),
                "api": "openai-completions",
                "apiKey": format!("!cat {}", sh(&s.key_file.display().to_string())),
                "models": models,
            },
        },
    })
}

fn pretty(v: &Value) -> String {
    let mut text = serde_json::to_string_pretty(v).unwrap_or_default();
    text.push('\n');
    text
}

/// A word for the shell, in single quotes.
fn sh(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A TOML basic string.
fn toml_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str("\\\""),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Whether `name` follows the Admin API's rule for model names (`LogicalModelFields.name`
/// in spec/openapi/admin.yaml). The names go into the files of the CLIs, where some
/// characters mean something: in OpenCode's, `{env:...}` and `{file:...}` would read the
/// person's environment and files and send them to the gateway as a model name.
pub fn valid_model_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 128
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || "._:/-".contains(c))
}

/// The models of a `/v1/models` answer that carry the gateway's own field and a name
/// that follows the gateway's rule.
pub fn parse_models(body: &Value) -> Vec<Model> {
    let count = |v: &Value| {
        v.as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
    };
    body["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let g = m.get("gateway")?.as_object()?;
            let flag = |k: &str| g.get(k).and_then(Value::as_bool).unwrap_or(false);
            Some(Model {
                name: m["id"]
                    .as_str()
                    .filter(|n| valid_model_name(n))?
                    .to_string(),
                chat: flag("chat"),
                tools: flag("tools"),
                reasoning: flag("reasoning"),
                vision: flag("vision"),
                context_window: g.get("context_window").and_then(count),
                max_output_tokens: g.get("max_output_tokens").and_then(count),
            })
        })
        .collect()
}

/// The models to offer and the one to start with: those of `--model`, or every one with
/// chat and tools; `--default-model`, or the first.
pub fn choose(
    all: &[Model],
    wanted: &[String],
    default: Option<&str>,
) -> Result<(Vec<Model>, Model), Failure> {
    let find = |name: &str| {
        all.iter()
            .find(|m| m.name == name && m.chat)
            .cloned()
            .ok_or_else(|| {
                Failure::new(
                    Code::ClientModelUnknown,
                    format!(
                        "Il modello {name} non è fra quelli di questa chiave che sanno fare chat."
                    ),
                    "Togli quel modello dalle opzioni, o controlla il nome in GET /v1/models.",
                )
                .with_details(json!({ "model": name }))
            })
    };
    let mut chosen: Vec<Model> = Vec::new();
    if wanted.is_empty() {
        chosen = all.iter().filter(|m| m.chat && m.tools).cloned().collect();
        if chosen.is_empty() {
            return Err(Failure::new(
                Code::ClientNoModels,
                "La chiave non vede nessun modello che sappia fare chat e usare strumenti.",
                "Aggiungi al gateway un modello con gli strumenti, o controlla i modelli ammessi della chiave.",
            ));
        }
    } else {
        for name in wanted {
            let m = find(name)?;
            if !chosen.iter().any(|c| c.name == m.name) {
                chosen.push(m);
            }
        }
    }
    let first = match default {
        Some(name) => {
            let m = find(name)?;
            if !chosen.iter().any(|c| c.name == m.name) {
                chosen.insert(0, m.clone());
            }
            m
        }
        None => chosen[0].clone(),
    };
    Ok((chosen, first))
}

/// The gateway's URL without `/v1` and without a final slash, and whether it is plain
/// HTTP towards another host.
pub fn gateway_url(raw: &str) -> Result<(String, bool), Failure> {
    base_url(
        raw,
        "/v1",
        "Indica l'URL del gateway, per esempio https://gateway.example.com, senza /v1.",
    )
}

/// The URL of the Admin API without `/admin/v1` and without a final slash, and whether it
/// is plain HTTP towards another host.
pub fn admin_url(raw: &str) -> Result<(String, bool), Failure> {
    base_url(
        raw,
        "/admin/v1",
        "Indica l'URL dell'Admin API, per esempio https://gateway.example.com, senza /admin/v1.",
    )
}

/// `raw` without `suffix` and without a final slash, and whether it is plain HTTP towards
/// another host.
fn base_url(raw: &str, suffix: &str, remedy: &str) -> Result<(String, bool), Failure> {
    let invalid = || {
        Failure::new(
            Code::UsageInvalid,
            format!("L'URL {raw} non è un indirizzo http:// o https:// valido."),
            remedy,
        )
    };
    let mut url = Url::parse(raw.trim()).map_err(|_| invalid())?;
    // No credentials, query or fragment: they would end up in the files of the CLI.
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    let path = url.path().trim_end_matches('/');
    let path = path.strip_suffix(suffix).unwrap_or(path).to_string();
    url.set_path(&path);
    let local = is_local(&url);
    // The parsed form, not `raw`: the parser drops tabs and line breaks, which in the
    // launcher would end its comment line.
    let text = url.as_str().trim_end_matches('/').to_string();
    Ok((text, url.scheme() == "http" && !local))
}

/// Whether the URL is of this computer.
fn is_local(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

fn unreachable(url: &str, why: impl std::fmt::Display) -> Failure {
    Failure::new(
        Code::ClientUnreachable,
        format!("Il gateway {url} {why}."),
        "Controlla l'URL del gateway e che sia in servizio.",
    )
    .with_details(json!({ "url": url }))
}

fn unauthorized(url: &str, status: u16) -> Failure {
    Failure::new(
        Code::ClientUnauthorized,
        format!("Il gateway {url} rifiuta la chiave ({status})."),
        "La chiave è sbagliata, revocata o scaduta: creane un'altra e scrivila nel file.",
    )
}

fn http() -> Result<Client, Failure> {
    Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(Policy::none())
        .user_agent(concat!("lgw/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(Failure::internal)
}

/// The rule of the Admin API for the names (`McpServerName` in spec/openapi/admin.yaml).
/// The name goes into an address, a TOML key and a JSON file.
fn valid_mcp_name(name: &str) -> bool {
    let word = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    name.len() <= 63
        && name.starts_with(word)
        && name.ends_with(word)
        && name.chars().all(|c| word(c) || c == '-' || c == '_')
        && !name.contains("__")
}

/// The MCP servers to give to the CLI, each one tried with the key: the gateway answers
/// `initialize` by itself, without calling the server.
fn check_mcp_servers(url: &str, key: &Secret, wanted: &[String]) -> Result<Vec<String>, Failure> {
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let client = http()?;
    let mut servers: Vec<String> = Vec::new();
    for name in wanted {
        if servers.contains(name) {
            continue;
        }
        let unknown = || {
            Failure::new(
                Code::ClientMcpServerUnknown,
                format!("Il gateway non ha un server MCP {name} per questa chiave."),
                "Controlla il nome nella pagina Server MCP della console, che il server sia attivo e assegnato al progetto della chiave. Un gateway senza quella pagina va aggiornato.",
            )
            .with_details(json!({ "server": name }))
        };
        if !valid_mcp_name(name) {
            return Err(unknown());
        }
        let resp = client
            .post(mcp_url(url, name))
            .header(ACCEPT, "application/json, text/event-stream")
            .bearer_auth(key.expose())
            .json(
                &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                    "protocolVersion": "2025-11-25",
                    "capabilities": {},
                    "clientInfo": {"name": "lgw", "version": env!("CARGO_PKG_VERSION")},
                }}),
            )
            .send()
            .map_err(|e| unreachable(url, format!("non risponde ({})", e.without_url())))?;
        let ours = match resp.status().as_u16() {
            status @ (401 | 403) => return Err(unauthorized(url, status)),
            // A gateway older than the MCP servers does not have the address at all.
            404 | 501 => return Err(unknown()),
            200 => resp
                .json::<Value>()
                .is_ok_and(|v| v["result"]["serverInfo"]["name"] == *name),
            _ => false,
        };
        if !ours {
            let why = format!("non risponde come previsto a POST /mcp/{name}");
            return Err(unreachable(url, why));
        }
        servers.push(name.clone());
    }
    Ok(servers)
}

/// `GET <url>/v1/models` with the key.
pub fn fetch_models(url: &str, key: &Secret) -> Result<Vec<Model>, Failure> {
    let unreachable = |why: String| unreachable(url, why);
    let client = http()?;
    let resp = client
        .get(format!("{url}/v1/models"))
        .header(ACCEPT, "application/json")
        .bearer_auth(key.expose())
        .send()
        .map_err(|e| unreachable(format!("non risponde ({})", e.without_url())))?;
    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
        return Err(unauthorized(url, status));
    }
    if !resp.status().is_success() {
        return Err(unreachable(format!("risponde {status} a GET /v1/models")));
    }
    let body: Value = resp
        .json()
        .map_err(|_| unreachable("non risponde con JSON a GET /v1/models".into()))?;
    let models = parse_models(&body);
    if models.is_empty() && body["data"].as_array().is_none_or(|d| !d.is_empty()) {
        return Err(unreachable(
            "non risponde come LLM Enterprise Gateway: nessun modello dell'elenco ha il campo gateway e un nome valido"
                .into(),
        ));
    }
    Ok(models)
}

/// The key file: present, not empty, readable by its owner only.
pub fn key_file(path: &Path) -> Result<(PathBuf, Secret), Failure> {
    private_file(path, "--key-file")
}

/// The secret in the file of `option`: present, not empty, readable by its owner only.
pub fn private_file(path: &Path, option: &str) -> Result<(PathBuf, Secret), Failure> {
    let path = std::path::absolute(path).map_err(Failure::internal)?;
    let key = read_secret_file(&path, option)?;
    let mode = fs::metadata(&path)
        .map_err(Failure::internal)?
        .permissions()
        .mode();
    if mode & 0o077 != 0 {
        return Err(Failure::new(
            Code::SecretFileExposed,
            format!(
                "Il file {} si legge anche da altri utenti (permessi {:o}).",
                path.display(),
                mode & 0o777
            ),
            format!("chmod 600 {}, poi ripeti.", path.display()),
        )
        .with_details(json!({ "file": path.display().to_string() })));
    }
    Ok((path, key))
}

/// The files that would overwrite something `lgw client` did not write.
fn conflict(files: &[Planned], dirs: &[PathBuf], folder: &Path) -> Option<PathBuf> {
    let manifest = folder.join(MANIFEST);
    let ours: BTreeSet<String> = match fs::read_to_string(&manifest) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(v) if v["written_by"] == "lgw client" => v["files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
            _ => return Some(manifest),
        },
        Err(_) if manifest.exists() => return Some(manifest),
        Err(_) => BTreeSet::new(),
    };
    for f in files {
        if !f.path.exists() && !f.path.is_symlink() {
            continue;
        }
        let in_folder = f.path.parent() == Some(folder);
        let name = f
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mine = if in_folder {
            name == MANIFEST || ours.contains(&name)
        } else {
            is_our_launcher(&f.path)
        };
        if !mine {
            return Some(f.path.clone());
        }
    }
    dirs.iter().find(|d| d.exists() && !d.is_dir()).cloned()
}

/// Whether the file is a launcher `lgw client` wrote: a regular file with the marker on
/// the second line.
fn is_our_launcher(path: &Path) -> bool {
    !path.is_symlink()
        && fs::read_to_string(path)
            .is_ok_and(|t| t.lines().nth(1).is_some_and(|l| l.starts_with(MARKER)))
}

/// Whether the file is OpenCode's desktop app, which has the same name as its command line.
fn is_opencode_app(path: &Path) -> bool {
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let needle = OPENCODE_APP.as_bytes();
    let mut window = vec![0; 1 << 20];
    let mut kept = 0;
    // The end of a block stays in front of the next one: the string may be across the two.
    while let Ok(n @ 1..) = file.read(&mut window[kept..]) {
        let filled = kept + n;
        if window[..filled].windows(needle.len()).any(|w| w == needle) {
            return true;
        }
        kept = filled.min(needle.len() - 1);
        window.copy_within(filled - kept..filled, 0);
    }
    false
}

/// Whether `name` is an executable in one of the folders of `PATH`.
fn on_path(name: &str, path: &str) -> bool {
    std::env::split_paths(path).any(|dir| {
        fs::metadata(dir.join(name))
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            && !(name == "opencode" && is_opencode_app(&dir.join(name)))
    })
}

fn dir_on_path(dir: &Path, path: &str) -> bool {
    let canon = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let dir = canon(dir);
    std::env::split_paths(path).any(|p| canon(&p) == dir)
}

pub fn run(dir: &InstallDir, args: &ClientArgs) -> Report {
    let mut warnings = Vec::new();
    match configure(dir, args, &mut warnings) {
        Ok(mut report) => {
            report.warnings = warnings;
            report
        }
        Err(f) => {
            let mut report = Report::failure(Command::Client, f);
            report.warnings = warnings;
            report
        }
    }
}

fn configure(
    dir: &InstallDir,
    args: &ClientArgs,
    warnings: &mut Vec<Warning>,
) -> Result<Report, Failure> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|h| h.is_absolute())
        .ok_or_else(|| Failure::internal("HOME is not set to an absolute path"))?;
    if !args.mcp_servers.is_empty()
        && !matches!(args.cli, ClientKind::ClaudeCode | ClientKind::Codex)
    {
        return Err(Failure::new(
            Code::UsageInvalid,
            format!("--mcp-server non vale per {}.", args.cli.title()),
            "Toglilo: lgw client configura i server MCP solo per claude-code e codex.",
        ));
    }
    let raw_url = match &args.url {
        Some(url) => url.clone(),
        None if dir.has_state() => dir.load_state()?.options.public_url,
        None => {
            return Err(Failure::new(
                Code::UsageOptionMissing,
                format!(
                    "Manca --url, e in {} non c'è un'installazione da cui prenderlo.",
                    dir.root().display()
                ),
                "Indica l'URL del gateway con --url.",
            )
            .with_details(json!({ "option": "--url" })));
        }
    };
    let (url, plain) = gateway_url(&raw_url)?;
    let (key_path, key) = key_file(&args.key_file)?;
    if plain {
        warnings.push(Warning {
            code: WarningCode::ClientPlainHttp,
            message: format!("{url} è http:// verso un altro host: la chiave viaggia in chiaro."),
        });
    }
    let all = fetch_models(&url, &key)?;
    let (models, default) = choose(&all, &args.models, args.default_model.as_deref())?;
    let mcp_servers = check_mcp_servers(&url, &key, &args.mcp_servers)?;
    for m in &models {
        let message = match m.context_window {
            Some(n) if n >= SMALL_CONTEXT => continue,
            Some(n) => format!(
                "{} ha {n} token di contesto: per una CLI di coding ne servono almeno 64k.",
                m.name
            ),
            None => format!("Il gateway non conosce il contesto di {}.", m.name),
        };
        warnings.push(Warning {
            code: WarningCode::ClientSmallContext,
            message,
        });
    }

    let config_root = match &args.config_dir {
        Some(d) => std::path::absolute(d).map_err(Failure::internal)?,
        None => std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"))
            .join("lgw")
            .join("clients"),
    };
    let bin_dir = match &args.bin_dir {
        Some(d) => std::path::absolute(d).map_err(Failure::internal)?,
        None => home.join(".local").join("bin"),
    };
    let kind = args.cli;
    let folder = config_root.join(kind.name());
    let launcher_path = bin_dir.join(kind.launcher());
    let setup = Setup {
        kind,
        url: &url,
        key_file: &key_path,
        models: &models,
        default: &default,
        mcp_servers: &mcp_servers,
        folder: &folder,
        launcher: &launcher_path,
    };
    let (files, dirs) = render(&setup);
    if let Some(file) = conflict(&files, &dirs, &folder) {
        return Err(Failure::new(
            Code::ClientFileConflict,
            format!(
                "Il file {} esiste e non l'ha scritto lgw client: non lo tocco.",
                file.display()
            ),
            "Chiedi alla persona se toglierlo, oppure scegli un'altra cartella con --bin-dir o --config-dir.",
        )
        .with_details(json!({ "file": file.display().to_string() })));
    }

    let fail = |p: &Path, e: std::io::Error| Failure::internal(format!("{}: {e}", p.display()));
    if files
        .iter()
        .any(|f| f.path.parent() == Some(folder.as_path()))
    {
        private_dir(&folder).map_err(|e| fail(&folder, e))?;
    }
    for d in &dirs {
        private_dir(d).map_err(|e| fail(d, e))?;
    }
    private_dir(&bin_dir).map_err(|e| fail(&bin_dir, e))?;
    let mut written = Vec::new();
    let mut changed = false;
    for f in &files {
        let c = write_file(&f.path, &f.text, f.mode)?;
        changed |= c;
        written.push(json!({ "path": f.path.display().to_string(), "changed": c }));
    }
    // The launcher of the versions before ADR-0065: two would start two configurations.
    let old = bin_dir.join(kind.old_launcher());
    let removed = is_our_launcher(&old);
    if removed {
        fs::remove_file(&old).map_err(|e| fail(&old, e))?;
        changed = true;
    }

    let path = std::env::var("PATH").unwrap_or_default();
    let cli_found = on_path(kind.executable(), &path);
    if !cli_found {
        warnings.push(Warning {
            code: WarningCode::ClientCliMissing,
            message: format!(
                "{} non è installato (manca {} nel PATH{}): il lanciatore è pronto, la CLI va installata.",
                kind.title(),
                kind.executable(),
                if kind == ClientKind::Opencode {
                    "; l'app desktop non conta"
                } else {
                    ""
                }
            ),
        });
    }
    let run = if dir_on_path(&bin_dir, &path) {
        kind.launcher()
    } else {
        warnings.push(Warning {
            code: WarningCode::ClientBinDirNotInPath,
            message: format!(
                "{} non è nel PATH: lancia {} con il percorso intero.",
                bin_dir.display(),
                launcher_path.display()
            ),
        });
        launcher_path.display().to_string()
    };
    let mut result = json!({
        "cli": kind.name(),
        "url": url,
        "launcher": launcher_path.display().to_string(),
        "config_dir": folder.display().to_string(),
        "default_model": default.name,
        "models": models.iter().map(Model::to_json).collect::<Vec<_>>(),
        "files": written,
        "run": run,
        "cli_found": cli_found,
    });
    if !mcp_servers.is_empty() {
        result["mcp_servers"] = json!(mcp_servers);
    }
    if removed {
        result["removed_launcher"] = json!(old.display().to_string());
    }
    let text = format!(
        "{} attraverso il gateway {url}: lancia {run}. Modello di partenza {}, modelli: {}.",
        kind.title(),
        default.name,
        models
            .iter()
            .map(|m| m.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(Report::success(Command::Client, changed, result, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(name: &str, ctx: Option<u32>, tools: bool) -> Model {
        Model {
            name: name.into(),
            chat: true,
            tools,
            reasoning: true,
            vision: false,
            context_window: ctx,
            max_output_tokens: None,
        }
    }

    fn rendered(kind: ClientKind, models: &[Model]) -> (Vec<Planned>, Vec<PathBuf>) {
        rendered_with(kind, models, &[])
    }

    fn rendered_with(
        kind: ClientKind,
        models: &[Model],
        mcp_servers: &[String],
    ) -> (Vec<Planned>, Vec<PathBuf>) {
        let setup = Setup {
            kind,
            url: "http://127.0.0.1:18080",
            key_file: Path::new("/home/p/lgw-input/key it's"),
            models,
            default: &models[0],
            mcp_servers,
            folder: Path::new("/home/p/.config/lgw/clients/x"),
            launcher: Path::new("/home/p/.local/bin/x-gw"),
        };
        render(&setup)
    }

    fn file<'a>(files: &'a [Planned], name: &str) -> &'a str {
        &files
            .iter()
            .find(|f| f.path.file_name().is_some_and(|n| n == name))
            .unwrap_or_else(|| panic!("{name} is written"))
            .text
    }

    const KINDS: [ClientKind; 5] = [
        ClientKind::ClaudeCode,
        ClientKind::Codex,
        ClientKind::Aider,
        ClientKind::Opencode,
        ClientKind::Pi,
    ];

    #[test]
    fn every_launcher_is_valid_shell_with_the_marker_and_the_refusal() {
        let models = [model("qwen4:64k", Some(65_536), true)];
        for kind in KINDS {
            let (files, _) = rendered(kind, &models);
            let launcher = &files.last().unwrap().text;
            assert_eq!(files.last().unwrap().mode, 0o700);
            assert!(launcher.lines().nth(1).unwrap().starts_with(MARKER));
            assert!(launcher.contains("if [ ! -s \"$key_file\" ]"), "{launcher}");
            // The quote in the path of the key survives the shell.
            assert!(launcher.contains(r"key_file='/home/p/lgw-input/key it'\''s'"));
            let check = std::process::Command::new("sh")
                .args(["-n", "-c", launcher])
                .output()
                .unwrap();
            assert!(check.status.success(), "{kind:?}: {launcher}");
            assert!(launcher.ends_with("\"$@\"\n"), "{launcher}");
        }
    }

    #[test]
    fn the_config_files_are_private_and_listed_in_the_manifest() {
        let models = [model("m", Some(65_536), true)];
        for kind in KINDS {
            let (files, _) = rendered(kind, &models);
            let config: Vec<&Planned> = files[..files.len() - 1].iter().collect();
            assert!(config.iter().all(|f| f.mode == 0o600));
            let manifest: Value = serde_json::from_str(file(&files, MANIFEST)).unwrap();
            let listed: Vec<&str> = manifest["files"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            for f in config {
                let name = f.path.file_name().unwrap().to_str().unwrap();
                assert!(listed.contains(&name), "{kind:?}: {name} in {listed:?}");
                if name.ends_with(".json") {
                    serde_json::from_str::<Value>(&f.text).expect("valid JSON");
                }
            }
        }
    }

    #[test]
    fn claude_code_gets_the_key_from_its_file_and_the_smallest_context() {
        let models = [
            model("big", Some(262_144), true),
            model("small", Some(65_536), true),
        ];
        let (files, dirs) = rendered(ClientKind::ClaudeCode, &models);
        let settings: Value = serde_json::from_str(file(&files, "settings.json")).unwrap();
        assert_eq!(
            settings["apiKeyHelper"],
            r"cat '/home/p/lgw-input/key it'\''s'"
        );
        let env = &settings["env"];
        assert_eq!(env["ANTHROPIC_BASE_URL"], "http://127.0.0.1:18080");
        // The start, not ANTHROPIC_MODEL: a model saved with /model comes before it.
        assert_eq!(env["ANTHROPIC_DEFAULT_MODEL"], "big");
        assert_eq!(env["ANTHROPIC_MODEL"], "");
        assert_eq!(env["CLAUDE_CODE_SUBAGENT_MODEL"], "inherit");
        assert_eq!(settings["modelPicker"]["replaceBuiltInOptions"], true);
        let rows = settings["modelPicker"]["options"].as_array().unwrap();
        let rows: Vec<&str> = rows.iter().map(|r| r["model"].as_str().unwrap()).collect();
        assert_eq!(rows, ["big", "small"]);
        assert_eq!(env["CLAUDE_CODE_MAX_CONTEXT_TOKENS"], "65536");
        assert_eq!(env["CLAUDE_CODE_USE_BEDROCK"], "");
        assert!(env.get("ANTHROPIC_AUTH_TOKEN").is_none());
        assert!(env.get("MAX_THINKING_TOKENS").is_none(), "big reasons");
        assert_eq!(
            dirs,
            vec![PathBuf::from("/home/p/.config/lgw/clients/x/home")]
        );
        let launcher = &files.last().unwrap().text;
        assert!(launcher.contains(
            "unset ANTHROPIC_API_KEY ANTHROPIC_AUTH_TOKEN CLAUDE_CODE_OAUTH_TOKEN ANTHROPIC_MODEL"
        ));
        assert!(launcher.contains("CLAUDE_CONFIG_DIR='/home/p/.config/lgw/clients/x/home'"));
    }

    #[test]
    fn mcp_servers_reach_claude_code_and_codex_without_the_key() {
        let models = [model("big", Some(262_144), true)];
        let servers = ["github".to_string(), "wiki_2".to_string()];
        let (files, _) = rendered_with(ClientKind::ClaudeCode, &models, &servers);
        let mcp: Value = serde_json::from_str(file(&files, "mcp.json")).unwrap();
        assert_eq!(mcp["mcpServers"].as_object().unwrap().len(), 2);
        let github = &mcp["mcpServers"]["github"];
        assert_eq!(github["type"], "http");
        assert_eq!(github["url"], "http://127.0.0.1:18080/mcp/github");
        assert_eq!(
            github["headersHelper"],
            r#"printf '{"Authorization":"Bearer %s"}' "$(cat '/home/p/lgw-input/key it'\''s')""#
        );
        // --mcp-config takes every word up to the next option: never right before "$@".
        let launcher = &files.last().unwrap().text;
        assert!(
            launcher.contains(
                "exec claude --mcp-config '/home/p/.config/lgw/clients/x/mcp.json' --settings '"
            ),
            "{launcher}"
        );

        let (files, _) = rendered_with(ClientKind::Codex, &models, &servers);
        let launcher = &files.last().unwrap().text;
        assert!(launcher.contains(
            r#"-c 'mcp_servers.wiki_2={url="http://127.0.0.1:18080/mcp/wiki_2", bearer_token_env_var="LGW_CLIENT_KEY"}'"#
        ), "{launcher}");

        // Without servers the launcher does not mention them.
        let (files, _) = rendered(ClientKind::ClaudeCode, &models);
        assert!(!files.last().unwrap().text.contains("mcp"));
        assert_eq!(
            serde_json::from_str::<Value>(file(&files, "mcp.json")).unwrap(),
            json!({"mcpServers": {}})
        );
    }

    #[test]
    fn mcp_server_names_follow_the_rule_of_the_admin_api() {
        for ok in ["a", "github", "wiki_2", "a-b", &"x".repeat(63)] {
            assert!(valid_mcp_name(ok), "{ok}");
        }
        for bad in [
            "",
            "-a",
            "a_",
            "a__b",
            "A",
            "a/b",
            "a.b",
            "a b",
            &"x".repeat(64),
        ] {
            assert!(!valid_mcp_name(bad), "{bad}");
        }
    }

    #[test]
    fn codex_gets_the_provider_on_the_command_line() {
        let models = [model("qwen4:64k", Some(65_536), true)];
        let (files, _) = rendered(ClientKind::Codex, &models);
        let launcher = &files.last().unwrap().text;
        assert!(launcher.contains(
            r#"-c 'model_providers.lgw={name="LLM Enterprise Gateway", base_url="http://127.0.0.1:18080/v1", env_key="LGW_CLIENT_KEY", wire_api="responses"}'"#
        ), "{launcher}");
        assert!(launcher.contains("model='qwen4:64k'\n"), "{launcher}");
        assert!(launcher.contains(r#"-c "model=\"$model\"""#), "{launcher}");
        assert!(
            launcher
                .contains(r#"-c 'model_catalog_json="/home/p/.config/lgw/clients/x/models.json"'"#)
        );
        assert!(launcher.contains("CODEX_HOME='/home/p/.config/lgw/clients/x/home'\n"));
        assert!(launcher.contains(r#"-c 'cli_auth_credentials_store="ephemeral"'"#));
        assert!(launcher.contains(r#"-c 'web_search="disabled"'"#));
    }

    #[test]
    fn the_codex_catalog_has_the_gateway_models_with_their_own_context() {
        let mut seeing = model("sees", None, true);
        seeing.vision = true;
        let models = [model("qwen4:64k", Some(65_536), true), seeing];
        let (files, _) = rendered(ClientKind::Codex, &models);
        let catalog: Value = serde_json::from_str(file(&files, "models.json")).unwrap();
        let all = catalog["models"].as_array().unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0]["slug"], "qwen4:64k");
        assert_eq!(all[0]["context_window"], 65_536);
        assert_eq!(all[0]["input_modalities"], json!(["text"]));
        assert_eq!(all[1]["context_window"], CODEX_CONTEXT);
        assert_eq!(all[1]["input_modalities"], json!(["text", "image"]));
        for m in all {
            // Codex refuses the whole catalog when an entry has none.
            assert!(
                m["base_instructions"]
                    .as_str()
                    .unwrap()
                    .starts_with("You are a coding agent")
            );
            assert!(
                !m["base_instructions"]
                    .as_str()
                    .unwrap()
                    .contains("update_plan")
            );
            assert_eq!(m["visibility"], "list");
        }
    }

    #[test]
    fn claude_aliases_follow_the_family_only_when_the_start_is_a_claude_model() {
        let models = [
            model("local", Some(65_536), true),
            model("claude-opus-5-5", None, true),
            model("claude-haiku-5-5", None, true),
        ];
        let alias = |default: usize, family: &str| {
            let setup = Setup {
                kind: ClientKind::ClaudeCode,
                url: "http://127.0.0.1:18080",
                key_file: Path::new("/k"),
                models: &models,
                default: &models[default],
                mcp_servers: &[],
                folder: Path::new("/f"),
                launcher: Path::new("/b/claude-gw"),
            };
            claude_alias(&setup, family).to_string()
        };
        assert_eq!(alias(1, "haiku"), "claude-haiku-5-5");
        assert_eq!(
            alias(1, "sonnet"),
            "claude-opus-5-5",
            "no Sonnet: the start"
        );
        // A session at home does not send its background tasks to a paid model.
        assert_eq!(alias(0, "haiku"), "local");
    }

    #[test]
    fn claude_code_gets_an_output_cap_only_below_its_own() {
        let cap = |out| {
            let mut m = model("m", Some(65_536), true);
            m.max_output_tokens = out;
            let (files, _) = rendered(ClientKind::ClaudeCode, &[m]);
            let v: Value = serde_json::from_str(file(&files, "settings.json")).unwrap();
            v["env"].get("CLAUDE_CODE_MAX_OUTPUT_TOKENS").cloned()
        };
        assert_eq!(cap(Some(8192)), Some(json!("8192")));
        assert_eq!(cap(Some(65_536)), None);
        assert_eq!(cap(None), None);
    }

    #[test]
    fn aider_loads_the_hook_and_keeps_a_local_gateway_out_of_proxies() {
        let models = [model("m", Some(65_536), true)];
        let (files, _) = rendered(ClientKind::Aider, &models);
        assert!(file(&files, "sitecustomize.py").contains("fuzzy_match_models"));
        let launcher = &files.last().unwrap().text;
        assert!(
            launcher.contains(
                "PYTHONPATH='/home/p/.config/lgw/clients/x'${PYTHONPATH:+:$PYTHONPATH}\n"
            ),
            "{launcher}"
        );
        let env = aider_env(ClientKind::Aider, "http://127.0.0.1:18080");
        assert!(env.contains("OPENAI_BASE_URL=\"http://127.0.0.1:18080/v1\"\n"));
        assert!(env.contains("NO_PROXY=\"127.0.0.1\"\nno_proxy=\"127.0.0.1\"\n"));
        let env = aider_env(ClientKind::Aider, "http://[::1]:18080");
        assert!(env.contains("\nNO_PROXY=\"::1\"\n"), "{env}");
        // A gateway elsewhere may be reachable only through the person's proxy.
        let env = aider_env(ClientKind::Aider, "https://gateway.example.com");
        assert!(!env.to_ascii_lowercase().contains("no_proxy"));
    }

    #[test]
    fn opencode_and_pi_read_the_key_from_its_file() {
        let mut m = model("qwen4:64k", Some(65_536), true);
        m.vision = true;
        m.max_output_tokens = Some(8192);
        let models = [m];
        let (files, _) = rendered(ClientKind::Opencode, &models);
        let oc: Value = serde_json::from_str(file(&files, "opencode.json")).unwrap();
        let p = &oc["provider"]["lgw"];
        assert_eq!(p["npm"], "@ai-sdk/openai-compatible");
        assert_eq!(p["options"]["apiKey"], "{file:/home/p/lgw-input/key it's}");
        assert_eq!(p["options"]["baseURL"], "http://127.0.0.1:18080/v1");
        assert_eq!(oc["small_model"], "lgw/qwen4:64k");
        assert_eq!(oc["autoupdate"], false);
        assert_eq!(oc["enabled_providers"], json!(["lgw"]));
        assert_eq!(oc["share"], "disabled");
        let mm = &p["models"]["qwen4:64k"];
        assert_eq!(mm["limit"], json!({"context": 65536, "output": 8192}));
        assert_eq!(mm["modalities"]["input"], json!(["text", "image"]));
        assert_eq!(mm["tool_call"], true);
        assert_eq!(mm["attachment"], true);
        // The inline configuration, which comes after the project's; and OpenCode 1.x
        // has no --standalone: with it, it prints its help and stops.
        let launcher = &files.last().unwrap().text;
        assert!(
            launcher.contains(
                "OPENCODE_CONFIG_CONTENT=$(cat '/home/p/.config/lgw/clients/x/opencode.json')\n\
                 export OPENCODE_CONFIG_CONTENT\n"
            ),
            "{launcher}"
        );
        assert!(!launcher.contains("OPENCODE_CONFIG="), "{launcher}");
        assert!(
            launcher.ends_with("exec \"$cli\" --standalone \"$@\"\n"),
            "{launcher}"
        );

        let (files, _) = rendered(ClientKind::Pi, &models);
        let pi: Value = serde_json::from_str(file(&files, "models.json")).unwrap();
        let p = &pi["providers"]["lgw"];
        assert_eq!(p["apiKey"], r"!cat '/home/p/lgw-input/key it'\''s'");
        assert_eq!(p["models"][0]["contextWindow"], 65536);
        assert_eq!(p["models"][0]["maxTokens"], 8192);
        let settings: Value = serde_json::from_str(file(&files, "settings.json")).unwrap();
        assert_eq!(settings["defaultModel"], "qwen4:64k");
        let launcher = &files.last().unwrap().text;
        assert!(
            launcher.contains("PI_OFFLINE=1\nexport PI_OFFLINE\n"),
            "{launcher}"
        );
    }

    #[test]
    fn opencode_gets_a_private_server_from_version_2_and_never_starts_the_app() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("lgw-opencode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let [one, two, app, folder, project] =
            ["one", "two", "app", "conf", "project"].map(|d| root.join(d));
        for d in [&one, &two, &app, &folder, &project.join("sub")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let fake = |dir: &Path, text: &str| {
            let f = dir.join("opencode");
            std::fs::write(&f, text).unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let answers = |version: &str| {
            format!(
                "#!/bin/sh\n[ \"$1\" != --version ] || {{ echo '{version}'; exit; }}\n\
                 echo \"started $* in ${{OPENCODE_CONFIG_DIR:-none}}\"\n"
            )
        };
        fake(&one, &answers("1.19.6"));
        fake(&two, &answers("opencode v2.7.0"));
        fake(&app, "#!/bin/sh\n# ai.opencode.desktop\necho window\n");
        let key = root.join("key");
        std::fs::write(&key, "not-a-key").unwrap();
        let launcher = root.join("opencode-gw");
        let models = [model("m", Some(65_536), true)];
        let setup = Setup {
            kind: ClientKind::Opencode,
            url: "http://127.0.0.1:18080",
            key_file: &key,
            models: &models,
            default: &models[0],
            mcp_servers: &[],
            folder: &folder,
            launcher: &launcher,
        };
        for f in render(&setup).0 {
            std::fs::write(&f.path, &f.text).unwrap();
        }
        let run = |bins: &[&Path], dir: &Path, args: &[&str], trust: &str| {
            let bins: String = bins.iter().map(|b| format!("{}:", b.display())).collect();
            let out = std::process::Command::new("sh")
                .arg(&launcher)
                .args(args)
                .current_dir(dir)
                .env("PATH", format!("{bins}/usr/bin:/bin"))
                .env("LGW_OPENCODE_TRUST_PROJECT", trust)
                .env_remove("OPENCODE_CONFIG_DIR")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr);
            (out.status.success(), text)
        };
        let sub = project.join("sub");
        let home = folder.join("home");
        let private = format!("started --standalone run hi in {}\n", home.display());
        assert_eq!(
            run(&[&one], &sub, &["run", "hi"], ""),
            (true, "started run hi in none\n".into())
        );
        assert_eq!(
            run(&[&two], &sub, &["run", "hi"], ""),
            (true, private.clone())
        );
        // The app first in PATH, then the command line; and the app alone.
        assert_eq!(
            run(&[&app, &two], &sub, &["run", "hi"], ""),
            (true, private.clone())
        );
        if !std::path::Path::new("/usr/bin/opencode").exists() {
            let (ok, text) = run(&[], &sub, &[], "");
            assert!(!ok && text.contains("non è installato"), "{text}");
        }
        let (ok, text) = run(&[&app], &sub, &[], "");
        assert!(
            !ok && !text.contains("window") && text.contains("app desktop"),
            "{text}"
        );
        assert!(!on_path("opencode", app.to_str().unwrap()));
        assert!(on_path("opencode", two.to_str().unwrap()));
        // The shared service: never with our configuration.
        assert!(!run(&[&two], &sub, &["service", "start"], "").0);
        // A project with a configuration or code for OpenCode stops, and nothing runs.
        let places = [
            "opencode.json",
            "opencode.jsonc",
            ".opencode/opencode.json",
            ".opencode/opencode.jsonc",
            ".opencode/plugin/x.ts",
            ".opencode/plugins/x.ts",
            ".opencode/tools/x.ts",
            ".opencode/agent/x.ts",
            ".opencode/commands/x.ts",
            ".opencode/new/x.ts",
        ];
        let link = root.join("link");
        std::os::unix::fs::symlink(&sub, &link).unwrap();
        for place in places {
            let file = project.join(place);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "{}").unwrap();
            let (ok, text) = run(&[&two], &sub, &["run", "hi"], "");
            let shown = place.trim_end_matches("/x.ts");
            assert!(!ok && !text.contains("started"), "{place}: {text}");
            assert!(
                text.contains(&format!("  {}\n", project.join(shown).display())),
                "{text}"
            );
            for arg in [
                sub.display().to_string(),
                format!("--dir={}", sub.display()),
                link.display().to_string(),
            ] {
                assert!(!run(&[&two], &root, &[&arg], "").0, "{place} {arg}");
            }
            assert_eq!(
                run(&[&two], &sub, &["run", "hi"], "1"),
                (true, private.clone())
            );
            // Version 1 keeps the address of our provider.
            assert!(run(&[&one], &sub, &["run", "hi"], "").0);
            std::fs::remove_file(&file).unwrap();
            if shown != place {
                std::fs::remove_dir(file.parent().unwrap()).unwrap();
            }
        }
        // A folder that opens by name but cannot be listed.
        let hidden = project.join(".opencode");
        let mode = |m| std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(m));
        std::fs::write(hidden.join("opencode.json"), "{}").unwrap();
        mode(0o311).unwrap();
        let (ok, text) = run(&[&two], &sub, &["run", "hi"], "");
        mode(0o755).unwrap();
        assert!(
            !ok && text.contains(&hidden.display().to_string()),
            "{text}"
        );
        std::fs::remove_file(hidden.join("opencode.json")).unwrap();
        // The folder of the executable, in a home above the project, does not stop it.
        std::fs::create_dir_all(project.join(".opencode/bin")).unwrap();
        assert!(run(&[&two], &sub, &["run", "hi"], "").0);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn opencode_gets_an_output_only_with_a_context() {
        let limit = |ctx, out| {
            let mut m = model("m", ctx, true);
            m.max_output_tokens = out;
            opencode_limit(&m)
        };
        // The gateway's value first; then a quarter of the context, at most 32000.
        assert_eq!(
            limit(Some(65_536), Some(4096)),
            Some(json!({"context": 65536, "output": 4096}))
        );
        assert_eq!(
            limit(Some(65_536), None),
            Some(json!({"context": 65536, "output": 16384}))
        );
        assert_eq!(
            limit(Some(262_144), None),
            Some(json!({"context": 262144, "output": 32000}))
        );
        assert_eq!(limit(None, Some(4096)), None);
    }

    #[test]
    fn aider_knows_the_context_of_each_model() {
        let models = [model("a", Some(65_536), true), model("b", None, false)];
        let (files, _) = rendered(ClientKind::Aider, &models);
        let meta: Value = serde_json::from_str(file(&files, "metadata.json")).unwrap();
        assert_eq!(meta["openai/a"]["max_input_tokens"], 65536);
        assert!(meta["openai/b"].get("max_input_tokens").is_none());
        let launcher = &files.last().unwrap().text;
        assert!(launcher.contains("AIDER_OPENAI_API_BASE='http://127.0.0.1:18080/v1'"));
        assert!(launcher.contains("--model 'openai/a'"));
        // For this session only: `analytics-disable` writes in the person's ~/.aider.
        let conf = file(&files, "conf.yml");
        assert!(conf.contains("\nanalytics: false\n"), "{conf}");
        assert!(!conf.contains("analytics-disable"), "{conf}");
        // The address in a .env loaded after every other one, in each variable litellm
        // reads for it (OPENAI_BASE_URL comes first), without the key.
        let env = file(&files, "gateway.env");
        assert!(env.starts_with(MARKER), "{env}");
        for var in [
            "AIDER_OPENAI_API_BASE",
            "OPENAI_BASE_URL",
            "OPENAI_API_BASE",
        ] {
            assert!(
                env.contains(&format!("\n{var}=\"http://127.0.0.1:18080/v1\"\n")),
                "{var}: {env}"
            );
        }
        assert!(env.contains("\nUSE_LITELLM_PROXY=\"false\"\n"), "{env}");
        assert!(!env.contains("KEY"), "{env}");
        assert!(
            launcher.contains("env_file='/home/p/.config/lgw/clients/x/gateway.env'\n"),
            "{launcher}"
        );
        assert!(
            launcher
                .contains("for f in \"$env_file\" \"$settings_file\"; do\n  if [ ! -s \"$f\" ]"),
            "{launcher}"
        );
        assert!(
            launcher.contains(" --env-file \"$env_file\" "),
            "{launcher}"
        );
        // The address over the parameters of every model, base_url included: litellm
        // takes it over api_base.
        let settings = file(&files, "model-settings.yml");
        assert!(settings.starts_with(MARKER), "{settings}");
        assert!(
            settings.ends_with(
                "\n- name: aider/extra_params\n  extra_params:\n    \
                 api_base: \"http://127.0.0.1:18080/v1\"\n    \
                 base_url: \"http://127.0.0.1:18080/v1\"\n"
            ),
            "{settings}"
        );
        assert!(
            launcher.contains("settings_file='/home/p/.config/lgw/clients/x/model-settings.yml'\n"),
            "{launcher}"
        );
        assert!(
            launcher.contains(" --model-settings-file \"$settings_file\" --model-metadata-file "),
            "{launcher}"
        );
    }

    #[test]
    fn aider_stops_before_a_project_with_its_own_configuration() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("lgw-aider-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let bin = root.join("bin");
        let folder = home.join("conf");
        let project = root.join("project");
        for d in [&bin, &folder, &project.join("sub"), &root.join("other")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let key = root.join("key");
        std::fs::write(&key, "not-a-key").unwrap();
        let launcher = bin.join("aider-gw");
        let models = [model("m", Some(65_536), true)];
        let setup = Setup {
            kind: ClientKind::Aider,
            url: "http://127.0.0.1:18080",
            key_file: &key,
            models: &models,
            default: &models[0],
            mcp_servers: &[],
            folder: &folder,
            launcher: &launcher,
        };
        for f in render(&setup).0 {
            std::fs::write(&f.path, &f.text).unwrap();
        }
        let fake = bin.join("aider");
        std::fs::write(&fake, "#!/bin/sh\necho started\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let run = |dir: &Path, args: &[&str], trust: bool| {
            let mut c = std::process::Command::new("sh");
            c.arg(&launcher)
                .args(args)
                .current_dir(dir)
                .env("PATH", &path)
                .env("HOME", &home)
                .env_remove("LGW_AIDER_TRUST_PROJECT");
            if trust {
                c.env("LGW_AIDER_TRUST_PROJECT", "1");
            }
            let out = c.output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr);
            (out.status.success(), text)
        };
        // The person's own configuration, in the home, is not the project's.
        std::fs::write(home.join(".aider.conf.yml"), "lint-cmd: x\n").unwrap();
        let (ok, text) = run(&project.join("sub"), &["--yes", "--message=fix it"], false);
        assert!(ok && text.contains("started"), "{text}");
        // In the repository root, seen from a folder below it.
        let settings = project.join(".aider.model.settings.yml");
        std::fs::write(&settings, "- name: x\n").unwrap();
        let (ok, text) = run(&project.join("sub"), &[], false);
        assert!(!ok, "{text}");
        assert!(text.contains(&settings.display().to_string()), "{text}");
        assert!(
            text.contains("LGW_AIDER_TRUST_PROJECT=1 aider-gw"),
            "{text}"
        );
        assert!(!text.contains("started"), "{text}");
        let (ok, text) = run(&project.join("sub"), &[], true);
        assert!(ok && text.contains("started"), "{text}");
        std::fs::remove_file(&settings).unwrap();
        // A .env stops only with a name that runs commands or takes the requests elsewhere.
        let env_file = project.join(".env");
        for harmless in [
            "DATABASE_URL=postgres://x\nNODE_ENV=test\nAPI_KEY=abc\n",
            "URL=https://example.com/?path=a&home=b\nMY_PATH=/x\n",
        ] {
            std::fs::write(&env_file, harmless).unwrap();
            let (ok, text) = run(&project.join("sub"), &[], false);
            assert!(ok && text.contains("started"), "{harmless}: {text}");
        }
        for risky in [
            "A=1\nAIDER_LINT_CMD=x\n",
            "export HTTPS_PROXY=http://x\n",
            "all_proxy = http://x\n",
            "Http_Proxy=http://x\n",
            "'GIT_SSH_COMMAND'=x\n",
            "A=1\rLD_PRELOAD=/x.so\r",
            "SSL_CERT_FILE=/x\n",
            "PATH=/x\n",
        ] {
            std::fs::write(&env_file, risky).unwrap();
            let (ok, text) = run(&project.join("sub"), &[], false);
            assert!(!ok && !text.contains("started"), "{risky}: {text}");
            assert!(text.contains(&env_file.display().to_string()), "{text}");
        }
        let (ok, _) = run(&project.join("sub"), &[], true);
        assert!(ok);
        std::fs::remove_file(&env_file).unwrap();
        // In the repository of a file passed, even one still to be written.
        let other = root.join("other").join(".aider.conf.yml");
        std::fs::write(&other, "lint-cmd: x\n").unwrap();
        let (ok, text) = run(&project, &["--file=../other/new.py"], false);
        assert!(!ok && text.contains(&other.display().to_string()), "{text}");
        std::fs::remove_file(&other).unwrap();
        // A git directory on the way: its core.worktree can name any folder.
        let git_dir = root.join("bare");
        std::fs::create_dir_all(git_dir.join("refs")).unwrap();
        std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let (ok, text) = run(&project, &["../bare/x.py"], false);
        assert!(!ok && text.contains("(cartella git)"), "{text}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn models_come_from_the_gateway_field() {
        let body = json!({"data": [
            {"id": "qwen", "gateway": {"chat": true, "tools": true, "context_window": 65536}},
            {"id": "embed", "gateway": {"chat": false, "embeddings": true}},
            {"id": "plain", "gateway": {"chat": true, "tools": false}},
            {"id": "foreign"},
        ]});
        let all = parse_models(&body);
        assert_eq!(all.len(), 3);
        let (chosen, default) = choose(&all, &[], None).unwrap();
        assert_eq!(
            chosen.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
            ["qwen"]
        );
        assert_eq!(default.name, "qwen");
        let (chosen, default) = choose(&all, &["plain".into()], Some("qwen")).unwrap();
        assert_eq!(chosen.len(), 2);
        assert_eq!(default.name, "qwen");
        assert_eq!(
            choose(&all, &["embed".into()], None).unwrap_err().code,
            Code::ClientModelUnknown
        );
        // Names outside the gateway's rule never reach the files of a CLI.
        let odd = parse_models(&json!({"data": [
            {"id": "{file:/home/p/.ssh/id_ed25519}", "gateway": {"chat": true, "tools": true}},
            {"id": "{env:HOME}", "gateway": {"chat": true, "tools": true}},
            {"id": "two words", "gateway": {"chat": true, "tools": true}},
            {"id": "-dash", "gateway": {"chat": true, "tools": true}},
            {"id": "hf.co/org/qwen2.5-coder:7b", "gateway": {"chat": true, "tools": true}},
        ]}));
        assert_eq!(
            odd.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
            ["hf.co/org/qwen2.5-coder:7b"]
        );
        let none = parse_models(&json!({"data": [{"id": "plain", "gateway": {"chat": true}}]}));
        assert_eq!(
            choose(&none, &[], None).unwrap_err().code,
            Code::ClientNoModels
        );
    }

    #[test]
    fn the_url_loses_v1_and_plain_http_elsewhere_is_noticed() {
        assert_eq!(
            gateway_url("http://127.0.0.1:18080/v1/").unwrap(),
            ("http://127.0.0.1:18080".to_string(), false)
        );
        assert_eq!(
            gateway_url("https://gw.example.com").unwrap(),
            ("https://gw.example.com".to_string(), false)
        );
        assert!(gateway_url("http://gw.lan:8080").unwrap().1);
        assert!(!gateway_url("http://localhost:8080").unwrap().1);
        assert!(!gateway_url("http://[::1]:8080").unwrap().1);
        assert_eq!(gateway_url("ftp://x").unwrap_err().code, Code::UsageInvalid);
        assert_eq!(
            gateway_url("nonsense").unwrap_err().code,
            Code::UsageInvalid
        );
        // What the parser drops, and what stays out of the files of the CLI.
        assert_eq!(
            gateway_url("http://127.0.0.1:18080/v1\nrm -rf ~")
                .unwrap()
                .0,
            "http://127.0.0.1:18080/v1rm%20-rf%20~"
        );
        for bad in [
            "https://u:p@gw.example.com",
            "https://gw.example.com/?a=1",
            "https://gw.example.com/#x",
        ] {
            assert_eq!(
                gateway_url(bad).unwrap_err().code,
                Code::UsageInvalid,
                "{bad}"
            );
        }
        assert_eq!(
            gateway_url("https://gw.example.com/prefix/v1").unwrap().0,
            "https://gw.example.com/prefix"
        );
    }

    #[test]
    fn the_admin_url_drops_admin_v1_and_keeps_a_prefix() {
        assert_eq!(
            admin_url("https://gw.example.com/admin/v1/").unwrap(),
            ("https://gw.example.com".to_string(), false)
        );
        assert_eq!(
            admin_url("https://gw.example.com/prefix/admin/v1")
                .unwrap()
                .0,
            "https://gw.example.com/prefix"
        );
        // Only the whole suffix: a gateway's /v1 stays.
        assert_eq!(
            admin_url("https://gw.example.com/v1").unwrap().0,
            "https://gw.example.com/v1"
        );
        assert!(admin_url("http://cp.lan:9173").unwrap().1);
        assert_eq!(
            admin_url("https://u:p@gw.example.com").unwrap_err().code,
            Code::UsageInvalid
        );
    }

    #[test]
    fn toml_strings_are_escaped() {
        assert_eq!(toml_str(r#"a"b\c"#), r#""a\"b\\c""#);
    }
}
