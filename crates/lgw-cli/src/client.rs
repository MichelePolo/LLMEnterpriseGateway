//! `lgw client`: configures a coding CLI to use the gateway, with a launcher and files of
//! its own, never opening the person's configuration (docs/spec/lgw.md, ADR-0052).
//!
//! The models come from `/v1/models` with the gateway key alone, so the command needs no
//! installation and no administration token. The key is never copied: the launcher
//! reads its file at every start, and where the CLI can read a file or run a command for
//! it, the key does not even enter the process environment, which the commands the CLI
//! runs for the model inherit.

use std::collections::BTreeSet;
use std::fs;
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
                "unset ANTHROPIC_API_KEY ANTHROPIC_AUTH_TOKEN CLAUDE_CODE_OAUTH_TOKEN\n\
                 CLAUDE_CONFIG_DIR={}\n\
                 export CLAUDE_CONFIG_DIR\n\
                 exec claude {mcp}--settings {} \"$@\"\n",
                sh(&home.display().to_string()),
                sh(&settings.display().to_string()),
            )
        }
        ClientKind::Codex => codex_body(s),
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
            config("gateway.env", aider_env(s.kind, &base));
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
                 exec aider --config {} --env-file \"$env_file\" --model-settings-file \"$settings_file\" \
                 --model-metadata-file {} --model {} \"$@\"\n",
                sh(&env_file.display().to_string()),
                sh(&settings.display().to_string()),
                s.kind.launcher(),
                AIDER_PROJECT_CHECK.replace("{launcher}", &s.kind.launcher()),
                sh(&base),
                sh(&conf.display().to_string()),
                sh(&metadata.display().to_string()),
                sh(&format!("openai/{}", s.default.name)),
            )
        }
        ClientKind::Opencode => {
            // OPENCODE_CONFIG would come before the configuration of the project, which
            // could pick another provider: the inline one comes after it.
            let file = s.folder.join("opencode.json");
            config("opencode.json", pretty(&opencode_config(s)));
            format!(
                "OPENCODE_CONFIG_CONTENT=$(cat {})\n\
                 export OPENCODE_CONFIG_CONTENT\n\
                 exec opencode \"$@\"\n",
                sh(&file.display().to_string()),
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
    // Every slot of the model: the main one, the aliases, background tasks, subagents.
    for slot in [
        "ANTHROPIC_MODEL",
        "ANTHROPIC_DEFAULT_OPUS_MODEL",
        "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "ANTHROPIC_DEFAULT_HAIKU_MODEL",
        "ANTHROPIC_DEFAULT_FABLE_MODEL",
        "CLAUDE_CODE_SUBAGENT_MODEL",
    ] {
        set(slot, s.default.name.clone());
    }
    // An unknown model is taken for one with a million tokens of context.
    if let Some(n) = smallest(s.models, |m| m.context_window) {
        set("CLAUDE_CODE_MAX_CONTEXT_TOKENS", n.to_string());
    }
    if let Some(n) = smallest(s.models, |m| m.max_output_tokens) {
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
        "skipWebFetchPreflight": true,
    })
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

fn codex_body(s: &Setup) -> String {
    let provider = format!(
        "model_providers.lgw={{name={}, base_url={}, env_key=\"LGW_CLIENT_KEY\", wire_api=\"responses\"}}",
        toml_str(PROVIDER_NAME),
        toml_str(&format!("{}/v1", s.url)),
    );
    let mut overrides = vec![
        "model_provider=\"lgw\"".to_string(),
        provider,
        format!("model={}", toml_str(&s.default.name)),
    ];
    if let Some(n) = smallest(s.models, |m| m.context_window) {
        overrides.push(format!("model_context_window={n}"));
        overrides.push(format!(
            "model_auto_compact_token_limit={}",
            u64::from(n) * 9 / 10
        ));
    }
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
    let mut body =
        String::from("LGW_CLIENT_KEY=$(cat \"$key_file\")\nexport LGW_CLIENT_KEY\nexec codex \\\n");
    for o in overrides {
        body.push_str(&format!("  -c {} \\\n", sh(&o)));
    }
    body.push_str("  \"$@\"\n");
    body
}

/// The .env Aider loads last: the address of the gateway in every variable litellm reads
/// for it (OPENAI_BASE_URL before OPENAI_API_BASE), and its proxy switch off. No key.
/// The URL is a parsed one: it has no `"`, `\` or `{`, so the quotes are enough.
fn aider_env(kind: ClientKind, base: &str) -> String {
    let mut text = header(kind);
    text.push('\n');
    for var in [
        "AIDER_OPENAI_API_BASE",
        "OPENAI_BASE_URL",
        "OPENAI_API_BASE",
    ] {
        text.push_str(&format!("{var}=\"{base}\"\n"));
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
# LGW_AIDER_TRUST_PROJECT=1 says that the person trusts the project (docs/spec/lgw.md).
if [ "${LGW_AIDER_TRUST_PROJECT:-}" != 1 ]; then
  if ! realpath -m / >/dev/null 2>&1; then
    echo "{launcher}: per controllare il progetto serve realpath con -m (coreutils)" >&2
    exit 1
  fi
  home=$(cd "${HOME:-/nonexistent}" 2>/dev/null && pwd -P) || home=
  found=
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
    let local = match url.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    // The parsed form, not `raw`: the parser drops tabs and line breaks, which in the
    // launcher would end its comment line.
    let text = url.as_str().trim_end_matches('/').to_string();
    Ok((text, url.scheme() == "http" && !local))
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
            // The launcher: a regular file of ours, with the marker on the second line.
            !f.path.is_symlink()
                && fs::read_to_string(&f.path)
                    .is_ok_and(|t| t.lines().nth(1).is_some_and(|l| l.starts_with(MARKER)))
        };
        if !mine {
            return Some(f.path.clone());
        }
    }
    dirs.iter().find(|d| d.exists() && !d.is_dir()).cloned()
}

/// Whether `name` is an executable in one of the folders of `PATH`.
fn on_path(name: &str, path: &str) -> bool {
    std::env::split_paths(path).any(|dir| {
        fs::metadata(dir.join(name))
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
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

    let path = std::env::var("PATH").unwrap_or_default();
    let cli_found = on_path(kind.executable(), &path);
    if !cli_found {
        warnings.push(Warning {
            code: WarningCode::ClientCliMissing,
            message: format!(
                "{} non è installato (manca {} nel PATH): il lanciatore è pronto, la CLI va installata.",
                kind.title(),
                kind.executable()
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
            launcher: Path::new("/home/p/.local/bin/x-lgw"),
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
            if kind == ClientKind::Codex {
                assert!(config.is_empty());
                continue;
            }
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
        assert_eq!(env["ANTHROPIC_MODEL"], "big");
        assert_eq!(env["CLAUDE_CODE_SUBAGENT_MODEL"], "big");
        assert_eq!(env["CLAUDE_CODE_MAX_CONTEXT_TOKENS"], "65536");
        assert_eq!(env["CLAUDE_CODE_USE_BEDROCK"], "");
        assert!(env.get("ANTHROPIC_AUTH_TOKEN").is_none());
        assert!(env.get("MAX_THINKING_TOKENS").is_none(), "big reasons");
        assert_eq!(
            dirs,
            vec![PathBuf::from("/home/p/.config/lgw/clients/x/home")]
        );
        let launcher = &files.last().unwrap().text;
        assert!(
            launcher
                .contains("unset ANTHROPIC_API_KEY ANTHROPIC_AUTH_TOKEN CLAUDE_CODE_OAUTH_TOKEN")
        );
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
        assert!(launcher.contains(r#"-c 'model="qwen4:64k"'"#));
        assert!(launcher.contains("-c 'model_context_window=65536'"));
        assert!(launcher.contains("-c 'model_auto_compact_token_limit=58982'"));
        assert!(launcher.contains(r#"-c 'cli_auth_credentials_store="ephemeral"'"#));
        assert!(launcher.contains(r#"-c 'web_search="disabled"'"#));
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
        assert!(launcher.ends_with("exec opencode \"$@\"\n"), "{launcher}");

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
        let launcher = bin.join("aider-lgw");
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
            text.contains("LGW_AIDER_TRUST_PROJECT=1 aider-lgw"),
            "{text}"
        );
        assert!(!text.contains("started"), "{text}");
        let (ok, text) = run(&project.join("sub"), &[], true);
        assert!(ok && text.contains("started"), "{text}");
        std::fs::remove_file(&settings).unwrap();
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
