//! Managed project and user installations of the native executable.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::error::Error;
use std::fs::{self, File, OpenOptions};
use std::io::{IsTerminal, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
const STATE: &str = ".decision-browser-install";
const BEGIN: &str = "# BEGIN decision-browser managed MCP\n";
const END: &str = "# END decision-browser managed MCP\n";
const OWNER: &str = "decision-browser-native-v1";
const MAX_CONFIG: u64 = 4 * 1024 * 1024;
const MAX_INTENT: u64 = 64 * 1024 * 1024;
const SKILL: &str = include_str!("../skills/decision-browser/SKILL.md");
mod location;
use location::{Location, Scope};
mod recovery;
mod wizard;

pub(crate) fn interactive_terminal() -> bool {
    std::io::stdin().is_terminal()
        && std::io::stderr().is_terminal()
        && std::io::stdout().is_terminal()
}

pub fn dispatch(args: &[String]) -> Result<()> {
    let mut options = Options::parse(args)?;
    if options.command == "configure" {
        return configure(&options);
    }
    let selection = if options.guided(interactive_terminal()) {
        wizard::collect(&mut options)?
    } else {
        if args[0] == "setup" && !options.client_explicit {
            return Err("Unattended setup requires a client. Use install codex, install claude or install both.".into());
        }
        None
    };
    let location = match options.scope {
        Scope::User => Location::user()?,
        Scope::Project => {
            let root = options.project.canonicalize()?;
            if !root.is_dir() {
                return Err("project must be an existing directory".into());
            }
            Location::project(root)
        }
    };
    match options.command.as_str() {
        "doctor" | "install-status" => {
            let mut report = inspect_at(&location)?;
            report["version"] = json!(env!("CARGO_PKG_VERSION"));
            report["executable"] = json!(std::env::current_exe()?);
            report["installation_scope"] = json!(match location.scope {
                Scope::Project => "project",
                Scope::User => "user",
            });
            report["installation_root"] = json!(location.root);
            if options.command == "doctor" {
                report["provider"] = crate::provider::production_provider_status();
                report["platform"] = json!(std::env::consts::OS);
                report["architecture"] = json!(std::env::consts::ARCH);
                report["chrome_available"] = json!(crate::browser::chrome_executable().is_ok());
            }
            if options.json || !interactive_terminal() {
                println!("{report}");
            } else {
                print!("{}", diagnostic_summary(&report));
            }
            Ok(())
        }
        "recover-install" => {
            let raw = if options.scope == Scope::User {
                location.root.clone()
            } else if options.project.is_absolute() {
                options.project.clone()
            } else {
                std::env::current_dir()?.join(&options.project)
            };
            let report = recover_selected(&location, &raw, options.apply)?;
            println!("{report}");
            if report["status"] == "blocked"
                && (options.apply || report["reason"] != "incomplete_native_transaction")
            {
                Err("installation recovery remains blocked".into())
            } else {
                Ok(())
            }
        }
        "setup" | "install" | "upgrade" | "uninstall" => {
            install_selected(&location, &options, selection)
        }
        _ => Err("unsupported installation command".into()),
    }
}

fn install_selected(
    location: &Location,
    options: &Options,
    selection: Option<wizard::Selection>,
) -> Result<()> {
    let human = !options.json && interactive_terminal();
    let uninstall = options.command == "uninstall";
    if human {
        if uninstall {
            eprintln!("Removing managed MCP registrations and skills…");
        } else {
            eprintln!(
                "Copying and checking the native executable, then registering MCP and the skill…"
            );
        }
    }
    let lease = lock(&location.root)?;
    install_at(
        location,
        &std::env::current_exe()?,
        &options.clients,
        uninstall,
        options.admission.as_deref(),
    )?;
    drop(lease);
    let status = inspect_at(location)?;
    if !human {
        println!("{status}");
    }
    if status["status"] != "clear" {
        return Err("installation barrier requires inspection with install-status".into());
    }
    if !uninstall
        && options.clients.iter().any(|client| {
            let record = &status["clients"][client];
            record["registration_matches"] != true
                || record["executable_present"] != true
                || location.scope == Scope::User && record["skill_matches"] != true
        })
    {
        return Err("registration could not be verified; run install-status for this scope".into());
    }
    if human {
        println!(
            "{} {}",
            if uninstall {
                "Uninstalled"
            } else {
                "Installed"
            },
            match location.scope {
                Scope::Project => format!("in {}", location.root.display()),
                Scope::User => "for all your projects".to_owned(),
            }
        );
        for client in &options.clients {
            println!(
                "  {}  ({}, {})",
                client_label(client),
                location.target(location.config_key(client))?.display(),
                location.target(location.skill_key(client))?.display()
            );
        }
    }
    if let Some(selection) = selection {
        finish_provider_setup(location, &options.clients, &selection)?;
    } else if options.guided(human) {
        println!("Provider: kept current configuration.");
    }
    if human && !uninstall {
        let labels = options
            .clients
            .iter()
            .map(|client| client_label(client))
            .collect::<Vec<_>>()
            .join(" and ");
        let where_to_restart = if location.scope == Scope::User {
            "in any project"
        } else {
            "in this project"
        };
        println!(
            "Next: restart {labels} {where_to_restart}, review its MCP prompts, and ask it to call capabilities."
        );
    }
    Ok(())
}

fn finish_provider_setup(
    location: &Location,
    clients: &[String],
    selection: &wizard::Selection,
) -> Result<()> {
    let path = crate::provider::save_provider_selection(
        &selection.provider,
        selection.key.as_deref(),
    )
    .map_err(|error| {
        format!(
            "Installation succeeded. Provider setup failed ({error}). Run setup again to finish."
        )
    })?;
    println!(
        "Provider: {} (saved in {})",
        selection.provider,
        path.display()
    );
    let installed = manifest(&location.root)?;
    for client in clients {
        let env = &installed[clients_field(location.scope)][client]["config"]["env"];
        if env.get("DECISION_BROWSER_PROVIDER").is_some()
            || env.get("DECISION_BROWSER_ENDPOINT").is_some()
            || env["DECISION_BROWSER_CONFIG_FILE"]
                .as_str()
                .is_some_and(|value| Path::new(value) != path)
        {
            println!(
                "{} has a provider override. Review the decision_browser settings in {} to use this profile.",
                client_label(client),
                location.target(location.config_key(client))?.display()
            );
        }
    }
    if let Some(warning) =
        provider_environment_warning(&selection.provider, |name| std::env::var_os(name).is_some())?
    {
        println!("{warning}");
    }
    Ok(())
}

fn provider_environment_warning(
    provider: &str,
    is_set: impl Fn(&str) -> bool,
) -> Result<Option<String>> {
    let provider = crate::provider::Provider::from_name(provider)?;
    let mut names = vec![
        "DECISION_BROWSER_PROVIDER",
        "DECISION_BROWSER_ENDPOINT",
        "DECISION_BROWSER_MODEL",
        "DECISION_BROWSER_MAX_CHOICES",
        "DECISION_BROWSER_API_KEY",
    ];
    if !matches!(provider, crate::provider::Provider::Local) {
        names.push(crate::provider::provider_key_name(provider));
    }
    names.retain(|name| is_set(name));
    Ok((!names.is_empty()).then(|| format!(
        "Environment overrides ({}) may take precedence over the saved profile. Review these variables in the coding client's environment to use the saved settings.",
        names.join(", ")
    )))
}

struct Options {
    scope: Scope,
    command: String,
    project: PathBuf,
    project_explicit: bool,
    clients: Vec<String>,
    client_explicit: bool,
    provider: Option<String>,
    admission: Option<String>,
    apply: bool,
    json: bool,
}

impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut result = Self {
            scope: Scope::Project,
            command: args.first().ok_or("installation command required")?.clone(),
            project: std::env::current_dir()?,
            project_explicit: false,
            clients: vec!["codex".to_owned()],
            client_explicit: false,
            provider: None,
            admission: None,
            apply: false,
            json: false,
        };
        let mut args = args.iter().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--project" => {
                    result.project_explicit = true;
                    result.project = PathBuf::from(
                        args.next()
                            .filter(|value| !value.starts_with("--"))
                            .ok_or("--project needs a path")?,
                    )
                }
                "--global" => result.scope = Scope::User,
                "--client" => {
                    result.client_explicit = true;
                    result.clients = clients(args.next().ok_or("--client needs a client")?)?
                }
                "codex" | "claude" | "both" => {
                    result.client_explicit = true;
                    result.clients = clients(arg)?;
                }
                "--upgrade" => result.command = "upgrade".to_owned(),
                "--uninstall" => result.command = "uninstall".to_owned(),
                "--apply" => result.apply = true,
                "--admission" => {
                    if result.admission.is_some() {
                        return Err("--admission may only be supplied once".into());
                    }
                    result.admission = Some(
                        admission_mode(args.next().ok_or("--admission needs a mode")?)?.to_owned(),
                    );
                }
                "--json" => result.json = true,
                "jev" | "luna" | "gemini" | "openai" | "typesafe" | "openrouter" | "opencode"
                | "local" | "nimble"
                    if result.command == "configure" =>
                {
                    result.provider = Some(arg.clone())
                }
                _ => {
                    return Err("unknown installation argument; see decision-browser --help".into());
                }
            }
        }
        if result.admission.is_some()
            && !matches!(result.command.as_str(), "setup" | "install" | "upgrade")
        {
            return Err("--admission requires setup, install or upgrade".into());
        }
        if result.scope == Scope::User && result.project_explicit {
            return Err("choose either --global or --project PATH".into());
        }
        if result.scope == Scope::User && result.command == "configure" {
            return Err("configure already uses your shared provider profile".into());
        }
        Ok(result)
    }

    fn guided(&self, terminal: bool) -> bool {
        terminal
            && !self.json
            && (self.command == "setup" || self.command == "install" && !self.client_explicit)
    }
}

fn admission_mode(value: &str) -> Result<&str> {
    match value {
        "task_scope" | "standard_form" => Ok(value),
        _ => Err("admission must be task_scope or standard_form".into()),
    }
}

// Resolve from the receipt that owns the selected registration, including a
// receipt transferred from the other scope. Old registrations hard-coded
// standard_form, so their arguments alone do not establish an explicit choice.
fn selected_admission<'a>(
    requested: Option<&'a str>,
    receipt: Option<&'a Value>,
) -> Result<&'a str> {
    if let Some(requested) = requested {
        return admission_mode(requested);
    }
    let saved = receipt
        .and_then(|receipt| receipt.get("admission_mode"))
        .map(|value| value.as_str().ok_or("invalid saved admission mode"))
        .transpose()?;
    admission_mode(saved.unwrap_or("task_scope"))
}

fn client_label(client: &str) -> &'static str {
    if client == "codex" {
        "Codex"
    } else {
        "Claude Code"
    }
}

fn clients(name: &str) -> Result<Vec<String>> {
    match name {
        "codex" | "claude" => Ok(vec![name.to_owned()]),
        "both" => Ok(vec!["codex".to_owned(), "claude".to_owned()]),
        _ => Err("client must be codex, claude or both".into()),
    }
}

fn checked(project: &Path, relative: &str) -> Result<PathBuf> {
    let relative = Path::new(relative);
    if relative
        .components()
        .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err("invalid managed path".into());
    }
    let mut path = project.to_path_buf();
    for part in relative.components() {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err("symlink in managed destination".into());
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(path)
}

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    read_bounded(path, MAX_CONFIG)
}

fn read_bounded(path: &Path, limit: u64) -> Result<Option<Vec<u8>>> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    match options.open(path) {
        Ok(mut file) => {
            let before = file.metadata()?;
            if !before.is_file() || before.len() > limit {
                return Err("unsafe managed configuration".into());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if before.nlink() != 1
                    || before.uid() != unsafe { libc::geteuid() }
                    || before.mode() & 0o022 != 0
                {
                    return Err("unsafe managed configuration".into());
                }
            }
            let mut bytes = Vec::new();
            (&mut file).take(limit + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > limit {
                return Err("managed configuration exceeds its size limit".into());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let identity = |info: &fs::Metadata| {
                    (
                        info.dev(),
                        info.ino(),
                        info.mode(),
                        info.nlink(),
                        info.uid(),
                        info.len(),
                        info.mtime(),
                        info.mtime_nsec(),
                        info.ctime(),
                        info.ctime_nsec(),
                    )
                };
                if identity(&before) != identity(&file.metadata()?)
                    || identity(&before) != identity(&fs::symlink_metadata(path)?)
                {
                    return Err("managed configuration changed during read".into());
                }
            }
            Ok(Some(bytes))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn private_dir(path: &Path) -> Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn write_atomic(path: &Path, content: Option<&[u8]>) -> Result<()> {
    let parent = path.parent().ok_or("missing parent directory")?;
    private_dir(parent)?;
    if let Some(content) = content {
        let temp = parent.join(format!(".decision-browser-write-{}", nonce()?));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        file.write_all(content)?;
        file.sync_all()?;
        fs::rename(&temp, path)?;
    } else if path.exists() {
        fs::remove_file(path)?;
    }
    sync_directory(parent)
}

fn checksum(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
fn nonce() -> Result<String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    Ok(format!(
        "{}-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
}

struct Lease(Vec<File>);
impl Drop for Lease {
    fn drop(&mut self) {
        for file in &self.0 {
            let _ = file.unlock();
        }
    }
}

fn open_lease(path: &Path, create: bool) -> Result<File> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create(create)
        .truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let info = file.metadata()?;
    if !info.is_file() || info.len() > 128 {
        return Err("unsafe installation lease".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if info.nlink() != 1 || info.uid() != unsafe { libc::geteuid() } || info.mode() & 0o077 != 0
        {
            return Err("unsafe installation lease".into());
        }
    }
    Ok(file)
}

fn lock(project: &Path) -> Result<Lease> {
    recovery::ensure_no_additional_barriers(project)?;
    let path = checked(project, ".decision-browser-install.native.lease")?;
    let file = open_lease(&path, true)?;
    file.try_lock()
        .map_err(|_| "another native installer is active")?;
    recovery::ensure_no_additional_barriers(project)?;
    let mut files = vec![file];
    for relative in [
        ".decision-browser-install.lease",
        ".decision-browser-stage.lease",
    ] {
        let old = checked(project, relative)?;
        let create = relative == ".decision-browser-install.lease";
        if create || old.exists() {
            let mut file = open_lease(&old, create)?;
            file.try_lock()
                .map_err(|_| "a legacy installer is active")?;
            recovery::ensure_no_additional_barriers(project)?;
            let mut body = Vec::new();
            (&mut file).take(129).read_to_end(&mut body)?;
            if body != b"{\"owner\":\"decision-browser-lease-v1\"}\n" && !body.is_empty() {
                return Err(
                    "legacy interrupted stage needs recovery before native installation".into(),
                );
            }
            if create && body.is_empty() {
                file.write_all(b"{\"owner\":\"decision-browser-lease-v1\"}\n")?;
                file.sync_all()?;
                sync_directory(project)?;
            }
            files.push(file);
        }
    }
    Ok(Lease(files))
}

fn manifest(project: &Path) -> Result<Value> {
    let path = checked(project, &format!("{STATE}/native-manifest.json"))?;
    match read(&path)? {
        None => legacy_manifest(project),
        Some(bytes) => {
            let value: Value = serde_json::from_slice(&bytes)?;
            if value["owner"] != OWNER
                || !value["clients"].is_object()
                || value.get("user_clients").is_some_and(|v| !v.is_object())
            {
                return Err("invalid native installation manifest".into());
            }
            Ok(value)
        }
    }
}

fn legacy_manifest(project: &Path) -> Result<Value> {
    let mut migrated = json!({"owner":OWNER,"clients":{}});
    let Some(raw) = read(&checked(project, &format!("{STATE}/manifest.json"))?)? else {
        return Ok(migrated);
    };
    let owner = read(&checked(project, &format!("{STATE}/owner.json"))?)?;
    if owner.as_deref() != Some(b"{\"owner\":\"decision-browser-installer-v1\"}\n") {
        return Err("legacy installation owner cannot be established".into());
    }
    let legacy: Value = serde_json::from_slice(&raw)?;
    if legacy["schema"] != 1 || legacy["project"].as_str() != project.to_str() {
        return Err("legacy installation manifest belongs to a different project".into());
    }
    for (client, record) in legacy["clients"]
        .as_object()
        .ok_or("invalid legacy clients")?
    {
        if !matches!(client.as_str(), "codex" | "claude") {
            return Err("unknown legacy client".into());
        }
        let config = record
            .get("config")
            .filter(|v| v.is_object())
            .ok_or("invalid legacy configuration")?;
        let skill = record["files"]
            .get(skill_path(client))
            .and_then(Value::as_str)
            .ok_or("legacy skill ownership cannot be established")?;
        migrated["clients"][client] = json!({"config":config,"skill_sha256":skill});
    }
    Ok(migrated)
}

fn registration(
    client: &str,
    binary: &Path,
    project: &Path,
    environment: &std::collections::BTreeMap<String, String>,
    admission: &str,
) -> Value {
    let mut config = json!({"command":binary,"args":["serve","--admission",admission]});
    if client == "codex" {
        config["cwd"] = json!(project);
        config["startup_timeout_sec"] = json!(30);
        config["tool_timeout_sec"] = json!(180);
        // The server enforces the selected admission policy for these handoffs.
        config["tools"] = json!({
            "browser_run":{"approval_mode":"approve"},
            "start_task":{"approval_mode":"approve"},
            "present_admission":{"approval_mode":"approve"}
        });
        config["env_vars"] = json!([
            "DECISION_BROWSER_PROVIDER",
            "DECISION_BROWSER_CHROME",
            "DECISION_BROWSER_CONFIG_FILE",
            "DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT",
            "OPENAI_API_KEY",
            "TYPESAFE_API_KEY",
            "OPENROUTER_API_KEY",
            "OPENCODE_API_KEY"
        ]);
    } else {
        config["type"] = json!("stdio");
    }
    for name in [
        "DECISION_BROWSER_CONFIG_FILE",
        "DECISION_BROWSER_CHROME",
        "DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT",
    ] {
        if let Some(value) = environment.get(name) {
            if !Path::new(value).is_absolute() || value.len() > 4096 {
                continue;
            }
            if config.get("env").is_none() {
                config["env"] = json!({});
            }
            config["env"][name] = json!(value);
        }
    }
    config
}

fn change_config(
    client: &str,
    before: Option<&[u8]>,
    old: Option<&Value>,
    desired: Option<&Value>,
) -> Result<Option<Vec<u8>>> {
    let text = std::str::from_utf8(before.unwrap_or_default())?;
    if client == "codex" {
        let parsed: toml::Value = toml::from_str(text)?;
        let current = parsed
            .get("mcp_servers")
            .and_then(|table| table.get("decision_browser"));
        let current = current.map(serde_json::to_value).transpose()?;
        if current.as_ref() != old && current.is_some() {
            return Err("conflicting or edited decision_browser registration".into());
        }
        let mut stripped = text.to_owned();
        let count = text.matches(BEGIN).count();
        if count > 1 || text.matches(END).count() != count {
            return Err("ambiguous managed MCP markers".into());
        }
        if count == 1 {
            let start = text.find(BEGIN).unwrap();
            let end = text.find(END).unwrap() + END.len();
            if end < start {
                return Err("invalid managed MCP markers".into());
            }
            let block: toml::Value = toml::from_str(&text[start..end])?;
            let expected = json!({"mcp_servers":{"decision_browser":current}});
            if serde_json::to_value(block)? != expected {
                return Err("managed block contains unrelated settings".into());
            }
            stripped.replace_range(start..end, "");
        } else if current.is_some() {
            return Err("registration has no managed ownership markers".into());
        }
        if let Some(config) = desired {
            if !stripped.is_empty() && !stripped.ends_with('\n') {
                stripped.push('\n');
            }
            stripped.push_str(BEGIN);
            config.as_object().ok_or("invalid registration")?;
            stripped.push_str(&toml::to_string(&json!({
                "mcp_servers":{"decision_browser":config}
            }))?);
            stripped.push_str(END);
        }
        let _: toml::Value = toml::from_str(&stripped)?;
        return Ok(if stripped.is_empty() && before.is_none() {
            None
        } else {
            Some(stripped.into_bytes())
        });
    }
    let mut parsed: Value = if text.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(text)?
    };
    let root = parsed
        .as_object_mut()
        .ok_or("Claude configuration must be an object")?;
    let servers = root
        .entry("mcpServers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("invalid mcpServers table")?;
    if servers.get("decision_browser") != old && servers.contains_key("decision_browser") {
        return Err("conflicting or edited decision_browser registration".into());
    }
    if let Some(desired) = desired {
        servers.insert("decision_browser".to_owned(), desired.clone());
    } else {
        servers.remove("decision_browser");
    }
    Ok(Some(serde_json::to_vec_pretty(&parsed)?))
}

fn configuration_path(client: &str) -> &'static str {
    if client == "codex" {
        ".codex/config.toml"
    } else {
        ".mcp.json"
    }
}
fn skill_path(client: &str) -> &'static str {
    if client == "codex" {
        ".agents/skills/decision-browser/SKILL.md"
    } else {
        ".claude/skills/decision-browser/SKILL.md"
    }
}

#[cfg(test)]
fn transaction(project: &Path, changes: Vec<Value>) -> Result<()> {
    transaction_at(&Location::project(project.to_path_buf()), changes)
}

fn transaction_at(location: &Location, changes: Vec<Value>) -> Result<()> {
    recovery::ensure_no_additional_barriers(&location.root)?;
    let intent = checked(&location.root, &format!("{STATE}/native-intent.json"))?;
    if intent.exists() {
        return Err(
            "incomplete native installation; inspect install-status and recover-install".into(),
        );
    }
    let mut body = json!({"owner":OWNER,"changes":changes});
    if location.scope == Scope::User {
        body["scope"] = json!("user");
        body["root"] = json!(location.root);
        let mut targets = serde_json::Map::new();
        for change in &changes {
            let key = change["path"].as_str().ok_or("invalid intent path")?;
            targets.insert(key.to_owned(), json!(location.target(key)?));
        }
        body["targets"] = Value::Object(targets);
    }
    let bytes = serde_json::to_vec(&body)?;
    if bytes.len() as u64 > MAX_INTENT {
        return Err("native installation journal exceeds its size limit".into());
    }
    let targets = journal_targets(location, &body)?;
    for target in &targets {
        if read(&target.path)? != target.before {
            return Err("configuration changed before installation".into());
        }
    }
    write_atomic(&intent, Some(&bytes))?;
    for target in targets {
        recovery::ensure_no_additional_barriers(&location.root)?;
        if location.target(&target.key)? != target.path || read(&target.path)? != target.before {
            return Err("configuration changed during installation; recovery retained".into());
        }
        write_atomic(&target.path, target.after.as_deref())?;
    }
    write_atomic(&intent, None)
}

struct JournalTarget {
    key: String,
    path: PathBuf,
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
}

fn journal_targets(location: &Location, body: &Value) -> Result<Vec<JournalTarget>> {
    if body["owner"] != OWNER {
        return Err("unsupported installation recovery record".into());
    }
    let user = location.scope == Scope::User;
    if user {
        if body["scope"] != "user" || body["root"] != json!(location.root) {
            return Err("installation recovery scope does not match".into());
        }
    } else if body.get("scope").is_some() {
        return Err("installation recovery scope does not match".into());
    }
    let changes = body["changes"]
        .as_array()
        .filter(|changes| !changes.is_empty() && changes.len() <= 8)
        .ok_or("invalid recovery record")?;
    let bindings = body.get("targets").and_then(Value::as_object);
    if user && bindings.is_none_or(|bindings| bindings.len() != changes.len()) {
        return Err("invalid installation target bindings".into());
    }
    let mut keys = std::collections::BTreeSet::new();
    let mut paths = std::collections::BTreeSet::new();
    let mut targets = Vec::new();
    for item in changes {
        let key = item["path"].as_str().ok_or("invalid recovery path")?;
        if !keys.insert(key)
            || item.as_object().is_none_or(|object| {
                object.len() != 3 || !object.contains_key("before") || !object.contains_key("after")
            })
        {
            return Err("invalid recovery record".into());
        }
        if key != location.config_key("codex")
            && key != location.config_key("claude")
            && key != location.skill_key("codex")
            && key != location.skill_key("claude")
            && key != ".decision-browser-install/native-manifest.json"
        {
            return Err("unexpected recovery target".into());
        }
        let path = location.target(key)?;
        if !paths.insert(path.clone()) {
            return Err("ambiguous installation targets".into());
        }
        if user && bindings.and_then(|bindings| bindings.get(key)) != Some(&json!(path)) {
            return Err("installation recovery destination changed".into());
        }
        targets.push(JournalTarget {
            key: key.to_owned(),
            path,
            before: decode(&item["before"])?,
            after: decode(&item["after"])?,
        });
    }
    Ok(targets)
}

fn decode(value: &Value) -> Result<Option<Vec<u8>>> {
    if value.is_null() {
        return Ok(None);
    }
    let encoded = value.as_str().ok_or("invalid installation intent bytes")?;
    if encoded.len() as u64 > MAX_CONFIG.div_ceil(3) * 4 {
        return Err("managed configuration exceeds its size limit".into());
    }
    let bytes = STANDARD.decode(encoded)?;
    if bytes.len() as u64 > MAX_CONFIG {
        return Err("managed configuration exceeds its size limit".into());
    }
    Ok(Some(bytes))
}
fn change(path: &str, before: Option<Vec<u8>>, after: Option<Vec<u8>>) -> Value {
    json!({"path":path,"before":before.map(|b|STANDARD.encode(b)),"after":after.map(|b|STANDARD.encode(b))})
}

#[cfg(test)]
fn recover(project: &Path) -> Result<()> {
    recover_at(&Location::project(project.to_path_buf()))
}

fn recover_at(location: &Location) -> Result<()> {
    let path = checked(&location.root, &format!("{STATE}/native-intent.json"))?;
    let Some(bytes) = read_bounded(&path, MAX_INTENT)? else {
        return Ok(());
    };
    let body: Value =
        serde_json::from_slice(&bytes).map_err(|_| "invalid installation recovery record")?;
    let targets = journal_targets(location, &body)?;
    for target in &targets {
        let current = read(&target.path)?;
        if current != target.before && current != target.after {
            return Err("user-edited file prevents automatic recovery".into());
        }
    }
    for target in targets.into_iter().rev() {
        let current = read(&target.path)?;
        if location.target(&target.key)? != target.path
            || (current != target.before && current != target.after)
            || read_bounded(&path, MAX_INTENT)?.as_ref() != Some(&bytes)
        {
            return Err("configuration changed during recovery; journal retained".into());
        }
        write_atomic(&target.path, target.before.as_deref())?;
    }
    if location.scope == Scope::User {
        return write_atomic(&path, None);
    }
    let archive = checked(
        &location.root,
        &format!("{STATE}/native-recovered-{}.json", nonce()?),
    )?;
    fs::rename(&path, archive)?;
    sync_directory(path.parent().unwrap())
}

#[cfg(test)]
fn install(
    project: &Path,
    source: &Path,
    clients: &[String],
    uninstall: bool,
    admission: Option<&str>,
) -> Result<()> {
    install_at(
        &Location::project(project.into()),
        source,
        clients,
        uninstall,
        admission,
    )
}

fn clients_field(scope: Scope) -> &'static str {
    match scope {
        Scope::Project => "clients",
        Scope::User => "user_clients",
    }
}

fn receipt_paths(
    root: &Path,
    client: &str,
    scope: Scope,
    receipt: &Value,
) -> Result<(PathBuf, PathBuf)> {
    if scope == Scope::Project {
        return Ok((
            root.join(configuration_path(client)),
            root.join(skill_path(client)),
        ));
    }
    let path = |field: &str| {
        receipt[field]
            .as_str()
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or("invalid user installation receipt")
    };
    Ok((path("config_path")?, path("skill_path")?))
}

fn install_at(
    location: &Location,
    source: &Path,
    clients: &[String],
    uninstall: bool,
    admission: Option<&str>,
) -> Result<()> {
    let project = &location.root;
    recovery::ensure_no_additional_barriers(project)?;
    if checked(project, &format!("{STATE}/native-intent.json"))?.exists() {
        return Err("incomplete installation requires recover-install".into());
    }
    for residual in [
        ".decision-browser-stage-cleanup-unknown.json",
        ".decision-browser-install.stage-unknown",
    ] {
        if checked(project, residual)?.exists() {
            return Err(
                "legacy installation state requires legacy recovery before native installation"
                    .into(),
            );
        }
    }
    let mut manifest = manifest(project)?;
    let field = clients_field(location.scope);
    let other_scope = if location.scope == Scope::User {
        Scope::Project
    } else {
        Scope::User
    };
    let other_field = clients_field(other_scope);
    if manifest.get(field).is_none() {
        manifest[field] = json!({});
    }
    let old = manifest.clone();
    let runtime = (!uninstall)
        .then(|| checked(project, &format!("{STATE}/native-runtimes/{}", nonce()?)))
        .transpose()?;
    let binary = runtime
        .as_ref()
        .map(|runtime| {
            runtime.join(if cfg!(windows) {
                "decision-browser.exe"
            } else {
                "decision-browser"
            })
        })
        .unwrap_or_default();
    let mut changes = Vec::new();
    let environment = std::env::vars()
        .filter(|(key, _)| {
            matches!(
                key.as_str(),
                "DECISION_BROWSER_CONFIG_FILE"
                    | "DECISION_BROWSER_CHROME"
                    | "DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT"
            )
        })
        .collect();
    for client in clients {
        let config_key = location.config_key(client);
        let skill_key = location.skill_key(client);
        let config_path = location.target(config_key)?;
        let skill_dest = location.target(skill_key)?;
        let paths = (config_path, skill_dest);
        let own = old[field].get(client);
        if let Some(own) = own
            && receipt_paths(project, client, location.scope, own)? != paths
        {
            return Err(format!("{client} was installed with different client configuration paths; restore those settings before changing the installation").into());
        }
        if own.is_none() && uninstall && location.scope == Scope::User {
            continue;
        }
        let other = old[other_field].get(client);
        let other_paths = other
            .map(|record| receipt_paths(project, client, other_scope, record))
            .transpose()?;
        // An older install into HOME already owns Codex's user config and skill.
        // Transfer that receipt only if both original destinations are identical.
        let migrate =
            location.scope == Scope::User && own.is_none() && other_paths.as_ref() == Some(&paths);
        if !migrate && other_paths.as_ref().is_some_and(|p| p.0 == paths.0) {
            return Err(
                format!("{client} registration belongs to the other installation scope").into(),
            );
        }
        let record = if migrate { other } else { own };
        let shared_skill = !migrate && other_paths.as_ref().is_some_and(|p| p.1 == paths.1);
        let before = read(&paths.0)?;
        let previous = record.and_then(|record| record.get("config"));
        let selected_admission = selected_admission(admission, record)?;
        let mut desired = (!uninstall)
            .then(|| registration(client, &binary, project, &environment, selected_admission));
        if location.scope == Scope::User
            && let Some(desired) = desired.as_mut()
        {
            desired.as_object_mut().unwrap().remove("cwd");
        }
        if client == "codex"
            && let (Some(desired), Some(previous)) = (desired.as_mut(), previous)
        {
            // Preserve the client's existing visibility and approval choices on upgrade.
            for field in [
                "tools",
                "enabled",
                "enabled_tools",
                "disabled_tools",
                "default_tools_approval_mode",
            ] {
                if let Some(value) = previous.get(field) {
                    desired[field] = value.clone();
                } else {
                    desired.as_object_mut().unwrap().remove(field);
                }
            }
            // An older registration can restrict the existing action-starting tool.
            // Its new convenience entry point inherits that restriction.
            if let Some(tools) = desired.get_mut("tools").and_then(Value::as_object_mut)
                && !tools.contains_key("browser_run")
                && let Some(policy) = tools.get("start_task").cloned()
            {
                tools.insert("browser_run".to_owned(), policy);
            }
            if let Some(disabled) = desired
                .get_mut("disabled_tools")
                .and_then(Value::as_array_mut)
                && disabled.iter().any(|name| name == "start_task")
                && !disabled.iter().any(|name| name == "browser_run")
            {
                disabled.push(json!("browser_run"));
            }
        }
        if let (Some(desired), Some(env)) = (
            desired.as_mut(),
            previous
                .and_then(|old| old.get("env"))
                .and_then(Value::as_object),
        ) {
            for (key, value) in env {
                if !key.ends_with("API_KEY") && value.is_string() {
                    if desired.get("env").is_none() {
                        desired["env"] = json!({});
                    }
                    desired["env"]
                        .as_object_mut()
                        .unwrap()
                        .entry(key.clone())
                        .or_insert_with(|| value.clone());
                }
            }
        }
        let after = change_config(client, before.as_deref(), previous, desired.as_ref())
            .map_err(|error| if location.scope == Scope::User {
                // Client TOML/JSON can contain unrelated account secrets in parser diagnostics.
                format!("Cannot update {client}'s user configuration. Check for invalid configuration or a conflicting decision_browser registration.").into()
            } else { error })?;
        changes.push(change(config_key, before, after));
        let current = read(&paths.1)?;
        let expected_skill = record
            .or(other.filter(|_| shared_skill))
            .and_then(|r| r["skill_sha256"].as_str());
        if current
            .as_ref()
            .is_some_and(|bytes| Some(checksum(bytes).as_str()) != expected_skill)
        {
            return Err("conflicting or edited managed skill".into());
        }
        if !uninstall || !shared_skill {
            changes.push(change(
                skill_key,
                current,
                (!uninstall).then(|| SKILL.as_bytes().to_vec()),
            ));
        }
        if let Some(desired) = desired {
            let hash = checksum(SKILL.as_bytes());
            let mut receipt = json!({
                "config": desired,
                "skill_sha256": hash,
                "admission_mode": selected_admission,
            });
            if location.scope == Scope::User {
                receipt["config_path"] = json!(paths.0);
                receipt["skill_path"] = json!(paths.1);
            }
            manifest[field][client] = receipt;
            if migrate {
                manifest[other_field]
                    .as_object_mut()
                    .unwrap()
                    .remove(client);
            } else if shared_skill {
                manifest[other_field][client]["skill_sha256"] = json!(hash);
            }
        } else {
            manifest[field].as_object_mut().unwrap().remove(client);
        }
    }
    if uninstall && changes.is_empty() {
        return Ok(());
    }
    // All registrations, skill hashes and paths have passed preflight before an
    // executable candidate is created. A candidate is retained once its intent
    // could have activated a client, so recovery can preserve running callers.
    let mut staged = runtime
        .map(|runtime| StagedRuntime::prepare(runtime, source))
        .transpose()?;
    if let Some(staged) = &staged {
        let same_as_cli = std::env::current_exe()
            .ok()
            .and_then(|path| file_checksum(&path).ok())
            .is_some_and(|hash| hash == staged.hash);
        for client in clients {
            manifest[field][client]["runtime_sha256"] = json!(staged.hash);
            if same_as_cli {
                manifest[field][client]["runtime_version"] = json!(env!("CARGO_PKG_VERSION"));
            }
        }
    }
    let relative = format!("{STATE}/native-manifest.json");
    changes.push(change(
        &relative,
        read(&checked(project, &relative)?)?,
        Some(serde_json::to_vec(&manifest)?),
    ));
    let result = transaction_at(location, changes);
    let intent = checked(project, &format!("{STATE}/native-intent.json"))?;
    if (result.is_ok() || intent.exists())
        && let Some(staged) = staged.as_mut()
    {
        staged.retained = true;
    }
    result
}

struct StagedRuntime {
    directory: PathBuf,
    identity: fs::Metadata,
    binary: PathBuf,
    hash: String,
    retained: bool,
}

impl StagedRuntime {
    fn prepare(directory: PathBuf, source: &Path) -> Result<Self> {
        // Open the source before creating the directory so missing sources
        // cannot leave an empty runtime behind.
        let mut input = File::open(source)?;
        private_dir(directory.parent().ok_or("runtime parent missing")?)?;
        fs::create_dir(&directory)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
        }
        let binary = directory.join(if cfg!(windows) {
            "decision-browser.exe"
        } else {
            "decision-browser"
        });
        let identity = fs::symlink_metadata(&directory)?;
        let mut staged = Self {
            directory,
            identity,
            binary,
            hash: String::new(),
            retained: false,
        };
        let prepared = (|| -> Result<()> {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o700);
            }
            let mut output = options.open(&staged.binary)?;
            std::io::copy(&mut input, &mut output)?;
            output.sync_all()?;
            sync_directory(&staged.directory)?;
            Ok(())
        })();
        // Remember the exact candidate bytes even when the copy or fsync fails.
        // A modified binary or additional user file prevents automatic removal.
        if let Ok(hash) = file_checksum(&staged.binary) {
            staged.hash = hash;
        }
        prepared?;
        probe(&staged.binary)?;
        Ok(staged)
    }
}

impl Drop for StagedRuntime {
    fn drop(&mut self) {
        if self.retained {
            return;
        }
        let Ok(identity) = fs::symlink_metadata(&self.directory) else {
            return;
        };
        if !identity.is_dir() || identity.file_type().is_symlink() {
            return;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if identity.dev() != self.identity.dev() || identity.ino() != self.identity.ino() {
                return;
            }
        }
        #[cfg(not(unix))]
        if identity.created().ok() != self.identity.created().ok() {
            return;
        }
        let Ok(entries) = fs::read_dir(&self.directory) else {
            return;
        };
        let entries = entries.collect::<std::io::Result<Vec<_>>>();
        let Ok(entries) = entries else {
            return;
        };
        if entries.iter().any(|entry| entry.path() != self.binary) {
            return;
        }
        if self.binary.exists() {
            if self.hash.is_empty()
                || file_checksum(&self.binary).ok().as_deref() != Some(&self.hash)
            {
                return;
            }
            if fs::remove_file(&self.binary).is_err() {
                return;
            }
        }
        if fs::remove_dir(&self.directory).is_ok()
            && let Some(parent) = self.directory.parent()
        {
            let _ = sync_directory(parent);
        }
    }
}

fn file_checksum(path: &Path) -> Result<String> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err("runtime candidate is not a regular file".into());
    }
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut bytes = [0u8; 65536];
    loop {
        let length = file.read(&mut bytes)?;
        if length == 0 {
            break;
        }
        digest.update(&bytes[..length]);
    }
    Ok(digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn probe(binary: &Path) -> Result<()> {
    let mut child = Command::new(binary)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err("native executable probe failed".into())
            };
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("native executable probe timed out".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn installed_version(
    root: &Path,
    record: &Value,
    registration_matches: bool,
    cli_digest: Option<&str>,
) -> Value {
    let mut result = json!({
        "runtime_version": null,
        "version_status": "unavailable",
        "executable_path": if registration_matches {
            record["config"]["command"].clone()
        } else {
            Value::Null
        },
    });
    let checked_version = (|| -> std::result::Result<&str, &'static str> {
        let binary = record["config"]["command"]
            .as_str()
            .map(Path::new)
            .ok_or("not_registered")?;
        if !registration_matches {
            return Err("registration_mismatch");
        }
        let runtime_root = root.join(STATE).join("native-runtimes");
        let relative = binary
            .strip_prefix(&runtime_root)
            .map_err(|_| "unmanaged_path")?;
        let components = relative.components().collect::<Vec<_>>();
        let filename = if cfg!(windows) {
            "decision-browser.exe"
        } else {
            "decision-browser"
        };
        if components.len() != 2
            || !components
                .iter()
                .all(|part| matches!(part, Component::Normal(_)))
            || binary.file_name().and_then(|name| name.to_str()) != Some(filename)
        {
            return Err("unmanaged_path");
        }
        let relative = binary.strip_prefix(root).map_err(|_| "unmanaged_path")?;
        let binary =
            checked(root, relative.to_str().ok_or("unmanaged_path")?).map_err(|_| "unsafe_path")?;
        let bytes = read_bounded(&binary, 128 * 1024 * 1024)
            .map_err(|_| "unsafe_executable")?
            .ok_or("missing_executable")?;
        let digest = checksum(&bytes);
        if let Some(expected) = record["runtime_sha256"].as_str() {
            if digest != expected {
                return Err("executable_changed");
            }
            if let Some(version) = record["runtime_version"].as_str().filter(|version| {
                !version.is_empty()
                    && version.len() <= 64
                    && version
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b".-+".contains(&byte))
            }) {
                return Ok(version);
            }
        }
        if cli_digest == Some(digest.as_str()) {
            return Ok(env!("CARGO_PKG_VERSION"));
        }
        Err("version_not_recorded")
    })();
    match checked_version {
        Ok(version) => {
            result["runtime_version"] = json!(version);
            result["version_status"] = json!("verified");
        }
        Err(reason) => result["version_status"] = json!(reason),
    }
    result
}

fn diagnostic_summary(report: &Value) -> String {
    use std::fmt::Write;
    let text = |value: &Value| value.as_str().unwrap_or("unavailable").to_owned();
    let mut summary = format!(
        "Decision Browser {}\nCLI executable    {}\nInstallation      {} ({})\nStatus            {}\n",
        text(&report["version"]),
        text(&report["executable"]),
        text(&report["installation_scope"]),
        text(&report["installation_root"]),
        text(&report["status"]),
    );
    if let Some(reason) = report["reason"].as_str() {
        let _ = writeln!(summary, "Reason            {reason}");
    }
    if let Some(recovery) = report["recovery"].as_str() {
        let _ = writeln!(summary, "Recovery          {recovery}");
    }
    if let Some(clients) = report["clients"].as_object() {
        for (client, record) in clients {
            let _ = writeln!(
                summary,
                "{}    {} ({})",
                client_label(client),
                text(&record["runtime_version"]),
                text(&record["version_status"])
            );
            let _ = writeln!(
                summary,
                "  Executable      {}",
                text(&record["executable_path"])
            );
            let _ = writeln!(
                summary,
                "  Registration    {}",
                if record["registration_matches"] == true {
                    "matches"
                } else {
                    "unavailable or changed"
                }
            );
        }
    }
    if let Some(available) = report["chrome_available"].as_bool() {
        let _ = writeln!(summary, "Chrome available  {available}");
    }
    if let (Some(platform), Some(architecture)) =
        (report["platform"].as_str(), report["architecture"].as_str())
    {
        let _ = writeln!(summary, "Platform          {platform} {architecture}");
    }
    if let Some(provider) = report["provider"].as_object() {
        let _ = writeln!(
            summary,
            "Provider          {} (configured {})",
            text(&provider["provider"]),
            provider
                .get("provider_ready")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        );
        if let Some(error) = provider.get("provider_error").and_then(Value::as_str) {
            let _ = writeln!(summary, "Provider issue    {error}");
        }
    }
    summary
}

#[cfg(test)]
fn inspect(project: &Path) -> Result<Value> {
    inspect_at(&Location::project(project.into()))
}

fn pending_journal_scope(root: &Path) -> Result<Option<Scope>> {
    let path = checked(root, &format!("{STATE}/native-intent.json"))?;
    let Some(bytes) = read_bounded(&path, MAX_INTENT)? else {
        return Ok(None);
    };
    let record: Value =
        serde_json::from_slice(&bytes).map_err(|_| "invalid installation journal")?;
    if record["owner"] != OWNER {
        return Err("invalid installation journal".into());
    }
    match record.get("scope") {
        None => Ok(Some(Scope::Project)),
        Some(scope) if scope == "user" => Ok(Some(Scope::User)),
        Some(_) => Err("invalid installation journal".into()),
    }
}

fn project_recovery_hint(root: &Path) -> String {
    let path = root.to_string_lossy().replace('\'', "'\\''");
    format!("recover-install --project '{path}' --apply")
}

fn recovery_scope_mismatch(location: &Location) -> Result<Option<Value>> {
    let scope = match pending_journal_scope(&location.root) {
        Ok(Some(scope)) => scope,
        Ok(None) => return Ok(None),
        Err(_) => {
            return Ok(Some(json!({
                "status": "blocked", "reason": "invalid_native_journal",
                "recovery": "inspect the retained native-intent.json before applying recovery",
                "runtime": "native", "readiness_scope": "on_disk_prerequisites",
            })));
        }
    };
    if scope == location.scope {
        return Ok(None);
    }
    let hint = if scope == Scope::User {
        "recover-install --global --apply".to_owned()
    } else {
        project_recovery_hint(&location.root)
    };
    Ok(Some(json!({
        "status": "blocked", "reason": "installation_scope_mismatch",
        "recovery": hint, "runtime": "native", "readiness_scope": "on_disk_prerequisites",
        "pending_scope": if scope == Scope::User { "user" } else { "project" },
    })))
}

fn recover_selected(location: &Location, raw: &Path, apply: bool) -> Result<Value> {
    if let Some(report) = recovery_scope_mismatch(location)? {
        return Ok(report);
    }
    if raw != location.root || recovery::relevant(raw) {
        let mut barrier = recovery::inspect(raw, apply && location.scope == Scope::Project);
        if barrier["reason"] != "clear" {
            if location.scope == Scope::User {
                barrier["recovery"] = json!(project_recovery_hint(raw));
            }
            return Ok(barrier);
        }
    }
    if apply {
        let _lock = lock(&location.root)?;
        recover_at(location)?;
    }
    inspect_at(location)
}

fn inspect_at(location: &Location) -> Result<Value> {
    let project = &location.root;
    if let Some(report) = recovery_scope_mismatch(location)? {
        return Ok(report);
    }
    if recovery::relevant(project) {
        let barrier = recovery::inspect(project, false);
        if barrier["status"] == "blocked" {
            let mut report = barrier;
            report["runtime"] = json!("native");
            report["readiness_scope"] = json!("on_disk_prerequisites");
            if location.scope == Scope::User {
                report["recovery"] = json!(project_recovery_hint(project));
            }
            return Ok(report);
        }
    }
    let intent = checked(project, &format!("{STATE}/native-intent.json"))?.exists();
    let mut legacy_blocked =
        checked(project, ".decision-browser-stage-cleanup-unknown.json")?.exists();
    for relative in [
        ".decision-browser-install.lease",
        ".decision-browser-stage.lease",
    ] {
        if let Some(bytes) = read(&checked(project, relative)?)? {
            legacy_blocked |=
                !bytes.is_empty() && bytes != b"{\"owner\":\"decision-browser-lease-v1\"}\n";
        }
    }
    let manifest = manifest(project)?;
    let cli_digest = std::env::current_exe()
        .ok()
        .and_then(|path| file_checksum(&path).ok());
    let mut clients = json!({});
    for client in ["codex", "claude"] {
        let record = &manifest[clients_field(location.scope)][client];
        let registration = if let Some(config) = record.get("config") {
            let current_path = location.target(location.config_key(client))?;
            let previous_paths = receipt_paths(project, client, location.scope, record)?;
            let before = if previous_paths.0 == current_path {
                read(&current_path)?
            } else {
                None
            };
            before
                .as_deref()
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .is_some_and(|text| {
                    let actual = if client == "codex" {
                        toml::from_str::<toml::Value>(text)
                            .ok()
                            .and_then(|v| {
                                v.get("mcp_servers")
                                    .and_then(|t| t.get("decision_browser"))
                                    .cloned()
                            })
                            .and_then(|v| serde_json::to_value(v).ok())
                    } else {
                        serde_json::from_str::<Value>(text)
                            .ok()
                            .and_then(|v| v["mcpServers"].get("decision_browser").cloned())
                    };
                    actual.as_ref() == Some(config)
                })
        } else {
            false
        };
        let executable = registration.then(|| {
            record["config"]["command"]
                .as_str()
                .is_some_and(|p| Path::new(p).is_file())
        });
        clients[client] =
            json!({"registration_matches":registration,"executable_present":executable});
        clients[client].as_object_mut().unwrap().extend(
            installed_version(project, record, registration, cli_digest.as_deref())
                .as_object()
                .unwrap()
                .clone(),
        );
        if location.scope == Scope::User {
            let skill_matches = if let Some(expected) = record["skill_sha256"].as_str() {
                let destination = location.target(location.skill_key(client))?;
                receipt_paths(project, client, location.scope, record)?.1 == destination
                    && read(&destination)?.is_some_and(|bytes| checksum(&bytes) == expected)
            } else {
                false
            };
            clients[client]["skill_matches"] = json!(skill_matches);
        }
    }
    let (reason, recovery) = if legacy_blocked {
        let hint = match location.scope {
            Scope::Project => "legacy_boot_witness_recovery_unavailable_in_native_cli".to_owned(),
            Scope::User => project_recovery_hint(project),
        };
        (Some("legacy_recovery_required"), Some(hint))
    } else if intent {
        let hint = match location.scope {
            Scope::Project => "recover-install --apply",
            Scope::User => "recover-install --global --apply",
        };
        (Some("incomplete_native_transaction"), Some(hint.to_owned()))
    } else {
        (None, None)
    };
    Ok(json!({
        "status": if reason.is_some() { "blocked" } else { "clear" },
        "reason": reason,
        "recovery": recovery,
        "clients": clients,
        "readiness_scope": "on_disk_prerequisites",
        "runtime": "native",
    }))
}

fn configure(options: &Options) -> Result<()> {
    let provider = options
        .provider
        .as_deref()
        .ok_or("configure requires openai, typesafe, gemini, openrouter, opencode or local")?;
    let path = crate::provider::save_provider_selection(provider, None)?;
    if options.json || !interactive_terminal() {
        println!(
            "{}",
            json!({"status":"configured","provider":provider,"profile":path,"credential_source":"existing_configuration"})
        );
    } else {
        println!("Provider {provider} saved in {}.", path.display());
        println!(
            "Use setup to enter an API key, or supply the provider credential in your client environment."
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_override_warning_lists_relevant_names_without_values() -> Result<()> {
        let canary = "private-key-canary-do-not-display";
        let env = std::collections::BTreeMap::from([
            ("DECISION_BROWSER_PROVIDER", "gemini"),
            (
                "DECISION_BROWSER_ENDPOINT",
                "https://private.example/v1/systemone",
            ),
            ("DECISION_BROWSER_MODEL", "private-model"),
            ("DECISION_BROWSER_MAX_CHOICES", "26"),
            ("DECISION_BROWSER_API_KEY", canary),
            ("TYPESAFE_API_KEY", canary),
            ("OPENAI_API_KEY", canary),
            ("OPENCODE_API_KEY", canary),
            ("OPENROUTER_API_KEY", canary),
        ]);
        for (provider, key) in [
            ("openai", "OPENAI_API_KEY"),
            ("luna", "OPENAI_API_KEY"),
            ("typesafe", "TYPESAFE_API_KEY"),
            ("jev", "TYPESAFE_API_KEY"),
            ("gemini", "OPENCODE_API_KEY"),
            ("opencode", "OPENCODE_API_KEY"),
            ("openrouter", "OPENROUTER_API_KEY"),
        ] {
            let warning = provider_environment_warning(provider, |name| env.contains_key(name))?
                .expect("configured overrides must be reported");
            for name in [
                "DECISION_BROWSER_PROVIDER",
                "DECISION_BROWSER_ENDPOINT",
                "DECISION_BROWSER_MODEL",
                "DECISION_BROWSER_MAX_CHOICES",
                "DECISION_BROWSER_API_KEY",
                key,
            ] {
                assert!(warning.contains(name));
            }
            for other in [
                "OPENAI_API_KEY",
                "TYPESAFE_API_KEY",
                "OPENCODE_API_KEY",
                "OPENROUTER_API_KEY",
            ] {
                assert_eq!(warning.contains(other), other == key);
            }
            for value in [canary, "private.example", "private-model"] {
                assert!(!warning.contains(value));
            }
        }
        Ok(())
    }

    #[test]
    fn provider_override_warning_ignores_unrelated_keys_and_handles_empty_overrides() -> Result<()>
    {
        assert!(
            provider_environment_warning("typesafe", |name| name == "OPENAI_API_KEY")?.is_none()
        );
        assert!(provider_environment_warning("local", |name| name == "OPENAI_API_KEY")?.is_none());
        let env = std::collections::BTreeMap::from([("OPENCODE_API_KEY", "")]);
        assert!(provider_environment_warning("gemini", |name| env.contains_key(name))?.is_some());
        assert!(provider_environment_warning("openai", |_| false)?.is_none());
        Ok(())
    }

    struct Project(PathBuf);
    impl Project {
        fn new() -> Self {
            let path = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("native-install-test-{}", nonce().unwrap()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Project {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn diagnostic_verifies_recorded_versions_and_supports_older_receipts() -> Result<()> {
        let project = Project::new();
        let filename = if cfg!(windows) {
            "decision-browser.exe"
        } else {
            "decision-browser"
        };
        let binary = checked(
            &project.0,
            &format!("{STATE}/native-runtimes/test/{filename}"),
        )?;
        write_atomic(&binary, Some(b"recorded executable bytes"))?;
        let digest = file_checksum(&binary)?;
        let mut record = json!({"config":{"command":binary},
            "runtime_version":"0.3.0", "runtime_sha256":digest});
        let report = installed_version(&project.0, &record, true, None);
        assert_eq!(report["runtime_version"], "0.3.0");
        assert_eq!(report["version_status"], "verified");
        let mismatched = installed_version(&project.0, &record, false, None);
        assert_eq!(mismatched["version_status"], "registration_mismatch");
        assert!(mismatched["runtime_version"].is_null());
        assert!(mismatched["executable_path"].is_null());
        record.as_object_mut().unwrap().remove("runtime_version");
        record.as_object_mut().unwrap().remove("runtime_sha256");
        assert_eq!(
            installed_version(&project.0, &record, true, None)["version_status"],
            "version_not_recorded"
        );
        assert_eq!(
            installed_version(&project.0, &record, true, Some(&digest))["runtime_version"],
            env!("CARGO_PKG_VERSION")
        );
        record["runtime_version"] = json!("0.3.0");
        record["runtime_sha256"] = json!(digest);
        write_atomic(&binary, Some(b"changed executable"))?;
        assert_eq!(
            installed_version(&project.0, &record, true, None)["version_status"],
            "executable_changed"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn diagnostic_reads_runtime_without_executing_and_rejects_external_paths() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let project = Project::new();
        let binary = checked(
            &project.0,
            &format!("{STATE}/native-runtimes/test/decision-browser"),
        )?;
        let marker = project.0.join("executed");
        let script = format!("#!/bin/sh\ntouch '{}'\n", marker.display());
        write_atomic(&binary, Some(script.as_bytes()))?;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700))?;
        let record = json!({"config":{"command":binary}, "runtime_version":"0.3.0",
            "runtime_sha256":file_checksum(&binary)?});
        assert_eq!(
            installed_version(&project.0, &record, true, None)["runtime_version"],
            "0.3.0"
        );
        assert!(!marker.exists());
        let outside = json!({"config":{"command":"/usr/bin/true"}});
        assert_eq!(
            installed_version(&project.0, &outside, true, None)["version_status"],
            "unmanaged_path"
        );
        fs::remove_file(&binary)?;
        std::os::unix::fs::symlink("/usr/bin/true", &binary)?;
        assert_eq!(
            installed_version(&project.0, &record, true, None)["version_status"],
            "unsafe_path"
        );
        assert_eq!(
            installed_version(&project.0, &Value::Null, false, None)["version_status"],
            "not_registered"
        );
        Ok(())
    }

    #[test]
    fn diagnostic_summary_identifies_cli_scope_and_unavailable_runtime() {
        let report = json!({
            "version":"0.4.0", "executable":"/bundle/decision-browser",
            "installation_scope":"user", "installation_root":"/home/test",
            "status":"clear", "chrome_available":true,
            "clients":{"codex":{"runtime_version":"0.3.0","version_status":"verified",
                "executable_path":"/home/test/.decision-browser-install/native-runtimes/test/decision-browser",
                "registration_matches":true}, "claude":{"runtime_version":null,
                "version_status":"not_registered","registration_matches":false}},
        });
        let summary = diagnostic_summary(&report);
        for expected in [
            "Decision Browser 0.4.0",
            "user (/home/test)",
            "Codex    0.3.0 (verified)",
            "Claude Code    unavailable (not_registered)",
            "Chrome available  true",
        ] {
            assert!(summary.contains(expected), "{summary}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn both_clients_install_repeat_uninstall_preserves_user_configuration() -> Result<()> {
        let project = Project::new();
        write_atomic(
            &project.0.join(".codex/config.toml"),
            Some(b"model = \"example\"\n"),
        )?;
        write_atomic(
            &project.0.join(".mcp.json"),
            Some(br#"{"mcpServers":{"other":{"command":"other"}},"user":true}"#),
        )?;
        let names = clients("both")?;
        let source = Path::new("/usr/bin/true");
        install(&project.0, source, &names, false, None)?;
        let first = manifest(&project.0)?;
        for client in &names {
            assert_eq!(first["clients"][client]["admission_mode"], "task_scope");
            assert_eq!(
                first["clients"][client]["config"]["args"],
                json!(["serve", "--admission", "task_scope"])
            );
        }
        assert_eq!(
            first["clients"]["codex"]["config"]["tools"],
            json!({
                "browser_run":{"approval_mode":"approve"},
                "start_task":{"approval_mode":"approve"},
                "present_admission":{"approval_mode":"approve"}
            })
        );
        assert!(first["clients"]["claude"]["config"].get("tools").is_none());
        let installed: toml::Value =
            toml::from_str(&fs::read_to_string(project.0.join(".codex/config.toml"))?)?;
        assert_eq!(
            serde_json::to_value(&installed["mcp_servers"]["decision_browser"])?,
            first["clients"]["codex"]["config"]
        );
        install(&project.0, source, &names, false, None)?;
        let second = manifest(&project.0)?;
        assert_ne!(
            first["clients"]["codex"]["config"]["command"],
            second["clients"]["codex"]["config"]["command"]
        );
        let state = inspect(&project.0)?;
        assert_eq!(state["clients"]["codex"]["registration_matches"], true);
        install(&project.0, source, &names, true, None)?;
        assert_eq!(
            fs::read_to_string(project.0.join(".codex/config.toml"))?,
            "model = \"example\"\n"
        );
        let claude: Value = serde_json::from_slice(&fs::read(project.0.join(".mcp.json"))?)?;
        assert_eq!(claude["user"], true);
        assert_eq!(claude["mcpServers"]["other"]["command"], "other");
        assert!(claude["mcpServers"].get("decision_browser").is_none());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn old_default_migrates_and_explicit_admission_survives_updates() -> Result<()> {
        for scope in [Scope::Project, Scope::User] {
            let project = Project::new();
            let location = match scope {
                Scope::Project => Location::project(project.0.clone()),
                Scope::User => Location::user_for(project.0.clone(), None, None)?,
            };
            let source = Path::new("/usr/bin/true");
            let names = clients("both")?;
            install_at(&location, source, &names, false, None)?;
            let field = clients_field(scope);
            let mut old = manifest(&project.0)?;
            for client in &names {
                let previous = old[field][client]["config"].clone();
                let config = &mut old[field][client]["config"];
                config["args"] = json!(["serve", "--admission", "standard_form"]);
                let target = location.target(location.config_key(client))?;
                let before = fs::read(&target)?;
                let after = change_config(client, Some(&before), Some(&previous), Some(config))?;
                write_atomic(&target, after.as_deref())?;
                old[field][client]
                    .as_object_mut()
                    .unwrap()
                    .remove("admission_mode");
            }
            write_atomic(
                &project.0.join(STATE).join("native-manifest.json"),
                Some(&serde_json::to_vec(&old)?),
            )?;
            install_at(&location, source, &names, false, None)?;
            for client in &names {
                assert_admission_receipt(&location, client, "task_scope")?;
            }
            install_at(
                &location,
                source,
                &clients("codex")?,
                false,
                Some("standard_form"),
            )?;
            install_at(&location, source, &names, false, None)?;
            assert_admission_receipt(&location, "codex", "standard_form")?;
            assert_admission_receipt(&location, "claude", "task_scope")?;
            install_at(&location, source, &names, false, Some("task_scope"))?;
            for client in &names {
                assert_admission_receipt(&location, client, "task_scope")?;
            }
            assert_eq!(inspect_at(&location)?["status"], "clear");
        }
        Ok(())
    }

    #[test]
    fn installer_admission_option_is_explicit_and_validated() -> Result<()> {
        for command in ["setup", "install", "upgrade"] {
            for mode in ["task_scope", "standard_form"] {
                for scope_args in [vec!["--project", "."], vec!["--global"]] {
                    let mut args = vec![command, "both", "--admission", mode, "--json"];
                    args.extend(scope_args);
                    let options =
                        Options::parse(&args.into_iter().map(str::to_owned).collect::<Vec<_>>())?;
                    assert_eq!(options.admission.as_deref(), Some(mode));
                    assert!(options.json);
                    assert!(!options.guided(true));
                }
            }
        }
        for args in [
            vec!["install", "codex", "--admission"],
            vec!["install", "codex", "--admission", "invalid"],
            vec!["uninstall", "codex", "--admission", "task_scope"],
            vec!["doctor", "--admission", "task_scope"],
            vec!["configure", "local", "--admission", "task_scope"],
            vec![
                "setup",
                "both",
                "--global",
                "--project",
                ".",
                "--admission",
                "task_scope",
            ],
            vec![
                "install",
                "codex",
                "--admission",
                "task_scope",
                "--admission",
                "standard_form",
            ],
        ] {
            assert!(
                Options::parse(&args.into_iter().map(str::to_owned).collect::<Vec<_>>()).is_err()
            );
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn edited_config_and_skill_are_preserved() -> Result<()> {
        let project = Project::new();
        let source = Path::new("/usr/bin/true");
        let names = clients("codex")?;
        install(&project.0, source, &names, false, None)?;
        let target = project.0.join(".codex/config.toml");
        let edited = fs::read_to_string(&target)?
            .replace("tool_timeout_sec = 180", "tool_timeout_sec = 181");
        fs::write(&target, &edited)?;
        assert!(install(&project.0, source, &names, true, None).is_err());
        assert_eq!(fs::read_to_string(target)?, edited);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn codex_upgrades_preserve_tool_restrictions_for_both_workflows() -> Result<()> {
        for user_scope in [false, true] {
            for variant in [
                "prompt",
                "disabled",
                "allowlist",
                "default_prompt",
                "custom_browser",
            ] {
                let project = Project::new();
                let location = if user_scope {
                    Location::user_for(project.0.clone(), None, None)?
                } else {
                    Location::project(project.0.clone())
                };
                let names = clients("codex")?;
                let binary = Path::new("/usr/bin/true");
                install_at(&location, binary, &names, false, None)?;
                let mut receipt = manifest(&location.root)?;
                let field = clients_field(location.scope);
                let before = receipt[field]["codex"]["config"].clone();
                let mut restricted = before.clone();
                restricted["tools"]
                    .as_object_mut()
                    .unwrap()
                    .remove("browser_run");
                match variant {
                    "prompt" => {
                        restricted["tools"]["start_task"]["approval_mode"] = json!("prompt")
                    }
                    "disabled" => {
                        restricted["disabled_tools"] = json!(["start_task", "read_artifact"])
                    }
                    "allowlist" => restricted["enabled_tools"] = json!(["start_task", "get_task"]),
                    "default_prompt" => {
                        restricted.as_object_mut().unwrap().remove("tools");
                        restricted["default_tools_approval_mode"] = json!("prompt");
                        restricted["enabled"] = json!(false);
                    }
                    "custom_browser" => {
                        restricted["tools"]["start_task"]["approval_mode"] = json!("approve");
                        restricted["tools"]["browser_run"]["approval_mode"] = json!("prompt");
                    }
                    _ => unreachable!(),
                }
                let (config_path, _) = receipt_paths(
                    &location.root,
                    "codex",
                    location.scope,
                    &receipt[field]["codex"],
                )?;
                let updated = change_config(
                    "codex",
                    read(&config_path)?.as_deref(),
                    Some(&before),
                    Some(&restricted),
                )?;
                write_atomic(&config_path, updated.as_deref())?;
                receipt[field]["codex"]["config"] = restricted.clone();
                write_atomic(
                    &location.root.join(STATE).join("native-manifest.json"),
                    Some(&serde_json::to_vec(&receipt)?),
                )?;
                for _ in 0..2 {
                    install_at(&location, binary, &names, false, None)?;
                    let receipt = manifest(&location.root)?;
                    let active = &receipt[field]["codex"]["config"];
                    assert_eq!(
                        active["tools"]["start_task"],
                        restricted["tools"]["start_task"]
                    );
                    match variant {
                        "prompt" | "allowlist" | "disabled" => {
                            assert_eq!(
                                active["tools"]["browser_run"],
                                active["tools"]["start_task"]
                            );
                        }
                        "default_prompt" => {
                            assert!(active.get("tools").is_none());
                            assert_eq!(active["default_tools_approval_mode"], "prompt");
                            assert_eq!(active["enabled"], false);
                        }
                        "custom_browser" => {
                            assert_eq!(active["tools"]["browser_run"]["approval_mode"], "prompt")
                        }
                        _ => unreachable!(),
                    }
                    if variant == "disabled" {
                        assert_eq!(
                            active["disabled_tools"],
                            json!(["start_task", "read_artifact", "browser_run"])
                        );
                    }
                    assert_eq!(active.get("enabled_tools"), restricted.get("enabled_tools"));
                }
                install_at(&location, binary, &names, true, None)?;
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn home_project_codex_registration_moves_to_user_scope_with_its_admission_mode() -> Result<()> {
        for saved in ["task_scope", "standard_form"] {
            for requested in [None, Some("task_scope"), Some("standard_form")] {
                let home = Project::new();
                let global = Location::user_for(home.0.clone(), None, None)?;
                let names = clients("codex")?;
                let binary = Path::new("/usr/bin/true");
                install(&home.0, binary, &names, false, Some(saved))?;
                let mut old = manifest(&home.0)?;
                let before = old["clients"]["codex"]["config"].clone();
                let mut scoped = before.clone();
                scoped["tools"]["start_task"]["approval_mode"] = json!("prompt");
                scoped["disabled_tools"] = json!(["read_artifact"]);
                let config = home.0.join(configuration_path("codex"));
                let updated = change_config(
                    "codex",
                    read(&config)?.as_deref(),
                    Some(&before),
                    Some(&scoped),
                )?;
                write_atomic(&config, updated.as_deref())?;
                old["clients"]["codex"]["config"] = scoped;
                write_atomic(
                    &home.0.join(STATE).join("native-manifest.json"),
                    Some(&serde_json::to_vec(&old)?),
                )?;
                install_at(&global, binary, &names, false, requested)?;
                let receipt = manifest(&home.0)?;
                assert!(receipt["clients"].get("codex").is_none());
                let active = &receipt["user_clients"]["codex"]["config"];
                assert!(active.get("cwd").is_none());
                assert_eq!(active["tools"]["start_task"]["approval_mode"], "prompt");
                assert_eq!(active["disabled_tools"], json!(["read_artifact"]));
                let selected = requested.unwrap_or(saved);
                assert_admission_receipt(&global, "codex", selected)?;
                install_at(&global, binary, &names, false, None)?;
                assert_admission_receipt(&global, "codex", selected)?;
                assert!(install(&home.0, binary, &names, true, None).is_err());
                install_at(&global, binary, &names, true, None)?;
                assert_eq!(
                    inspect_at(&global)?["clients"]["codex"]["registration_matches"],
                    false
                );
            }
        }
        Ok(())
    }

    fn assert_admission_receipt(location: &Location, client: &str, mode: &str) -> Result<()> {
        let installed = manifest(&location.root)?;
        let record = &installed[clients_field(location.scope)][client];
        assert_eq!(record["admission_mode"], mode);
        assert_eq!(
            record["config"]["args"],
            json!(["serve", "--admission", mode])
        );
        assert_eq!(
            record["config"].get("cwd").is_none(),
            location.scope == Scope::User || client == "claude"
        );
        let status = inspect_at(location)?;
        assert_eq!(status["clients"][client]["registration_matches"], true);
        if location.scope == Scope::User {
            assert_eq!(status["clients"][client]["skill_matches"], true);
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn both_scopes_and_clients_keep_and_switch_their_selected_admission() -> Result<()> {
        for scope in [Scope::Project, Scope::User] {
            let home = Project::new();
            let external = Project::new();
            let location = match scope {
                Scope::Project => Location::project(home.0.clone()),
                Scope::User => Location::user_for(
                    home.0.clone(),
                    Some(external.0.join("custom codex")),
                    Some(external.0.join("custom claude")),
                )?,
            };
            let binary = Path::new("/usr/bin/true");
            let names = clients("both")?;
            install_at(&location, binary, &names, false, None)?;
            for client in &names {
                assert_admission_receipt(&location, client, "task_scope")?;
            }
            for selected in ["standard_form", "task_scope"] {
                install_at(&location, binary, &names, false, Some(selected))?;
                install_at(&location, binary, &names, false, None)?;
                for client in &names {
                    assert_admission_receipt(&location, client, selected)?;
                }
            }
            install_at(
                &location,
                binary,
                &clients("codex")?,
                false,
                Some("standard_form"),
            )?;
            install_at(&location, binary, &names, false, None)?;
            assert_admission_receipt(&location, "codex", "standard_form")?;
            assert_admission_receipt(&location, "claude", "task_scope")?;
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn separate_scope_receipts_do_not_supply_each_others_admission() -> Result<()> {
        let home = Project::new();
        let external = Project::new();
        let project = Location::project(home.0.clone());
        let global = Location::user_for(home.0.clone(), Some(external.0.clone()), None)?;
        let binary = Path::new("/usr/bin/true");
        let names = clients("both")?;
        install_at(&project, binary, &names, false, Some("standard_form"))?;
        install_at(&global, binary, &names, false, None)?;
        for client in &names {
            assert_admission_receipt(&global, client, "task_scope")?;
            assert_admission_receipt(&project, client, "standard_form")?;
        }
        install_at(&global, binary, &names, false, Some("standard_form"))?;
        install_at(&project, binary, &names, false, Some("task_scope"))?;
        install_at(&global, binary, &names, false, None)?;
        install_at(&project, binary, &names, false, None)?;
        for client in &names {
            assert_admission_receipt(&global, client, "standard_form")?;
            assert_admission_receipt(&project, client, "task_scope")?;
        }
        Ok(())
    }

    #[test]
    fn admission_resolution_requires_a_recorded_choice_not_legacy_arguments() -> Result<()> {
        for args in [
            json!(["serve", "--admission", "standard_form"]),
            json!([
                "-I",
                "-m",
                "decision_browser.cli",
                "serve",
                "--admission",
                "standard_form"
            ]),
        ] {
            let legacy = json!({"config": {"args": args}});
            assert_eq!(selected_admission(None, Some(&legacy))?, "task_scope");
        }
        let recorded = json!({
            "admission_mode": "standard_form",
            "config": {"args": ["serve", "--admission", "task_scope"]},
        });
        assert_eq!(selected_admission(None, Some(&recorded))?, "standard_form");
        assert_eq!(
            selected_admission(Some("task_scope"), Some(&recorded))?,
            "task_scope"
        );
        for mode in [json!(null), json!(17), json!("unknown")] {
            let invalid = json!({"admission_mode": mode});
            assert!(selected_admission(None, Some(&invalid)).is_err());
            assert_eq!(
                selected_admission(Some("task_scope"), Some(&invalid))?,
                "task_scope"
            );
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn project_in_home_and_user_claude_keep_the_shared_skill_until_last_uninstall() -> Result<()> {
        for global_first in [false, true] {
            let home = Project::new();
            let project = Location::project(home.0.clone());
            let global = Location::user_for(home.0.clone(), None, None)?;
            let (first, second) = if global_first {
                (&global, &project)
            } else {
                (&project, &global)
            };
            let names = clients("claude")?;
            let binary = Path::new("/usr/bin/true");
            install_at(first, binary, &names, false, None)?;
            install_at(second, binary, &names, false, None)?;
            install_at(first, binary, &names, false, None)?;
            install_at(first, binary, &names, true, None)?;
            assert_eq!(
                inspect_at(second)?["clients"]["claude"]["registration_matches"],
                true
            );
            let skill = home.0.join(skill_path("claude"));
            assert_eq!(fs::read_to_string(&skill)?, SKILL);
            install_at(second, binary, &names, true, None)?;
            assert!(!skill.exists());
        }
        Ok(())
    }

    #[test]
    fn recovery_rolls_back_only_exact_managed_changes() -> Result<()> {
        let project = Project::new();
        let path = project.0.join(".mcp.json");
        fs::write(&path, b"after")?;
        let body = json!({"owner":OWNER,"changes":[change(".mcp.json",Some(b"before".to_vec()),Some(b"after".to_vec()))]});
        let intent = project.0.join(STATE).join("native-intent.json");
        write_atomic(&intent, Some(&serde_json::to_vec(&body)?))?;
        fs::write(&path, b"user edit")?;
        assert!(recover(&project.0).is_err());
        assert_eq!(fs::read(&path)?, b"user edit");
        fs::write(&path, b"after")?;
        recover(&project.0)?;
        assert_eq!(fs::read(&path)?, b"before");
        assert!(!intent.exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn symlink_destinations_and_concurrent_installs_are_refused() -> Result<()> {
        let project = Project::new();
        let outside = Project::new();
        std::os::unix::fs::symlink(&outside.0, project.0.join(".codex"))?;
        assert!(checked(&project.0, ".codex/config.toml").is_err());
        let _lease = lock(&project.0)?;
        assert!(lock(&project.0).is_err());
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn legacy_installation_migrates_owned_registrations() -> Result<()> {
        let project = Project::new();
        let legacy_config = json!({"command":"/legacy/bin/python","args":["-I","-m","decision_browser.cli","serve"],"env":{}});
        let text = format!(
            "{BEGIN}[mcp_servers.decision_browser]\ncommand = \"/legacy/bin/python\"\nargs = [\"-I\",\"-m\",\"decision_browser.cli\",\"serve\"]\n[mcp_servers.decision_browser.env]\n{END}"
        );
        write_atomic(&project.0.join(".codex/config.toml"), Some(text.as_bytes()))?;
        write_atomic(&project.0.join(skill_path("codex")), Some(b"old skill"))?;
        let legacy = json!({"schema":1,"project":project.0,"source_id":"0123456789abcdef0123","clients":{"codex":{"config":legacy_config,"files":{skill_path("codex"):checksum(b"old skill")}}}});
        write_atomic(
            &project.0.join(STATE).join("owner.json"),
            Some(b"{\"owner\":\"decision-browser-installer-v1\"}\n"),
        )?;
        write_atomic(
            &project.0.join(STATE).join("manifest.json"),
            Some(&serde_json::to_vec(&legacy)?),
        )?;
        {
            let _lease = lock(&project.0)?;
            install(
                &project.0,
                Path::new("/usr/bin/true"),
                &clients("codex")?,
                false,
                None,
            )?;
        }
        let native = manifest(&project.0)?;
        assert_ne!(
            native["clients"]["codex"]["config"]["command"],
            legacy_config["command"]
        );
        assert_eq!(
            inspect(&project.0)?["clients"]["codex"]["registration_matches"],
            true
        );
        assert!(project.0.join(STATE).join("manifest.json").is_file());
        Ok(())
    }

    #[test]
    fn registration_preserves_explicit_browser_selection_for_both_clients() {
        let selected = std::collections::BTreeMap::from([
            (
                "DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT".to_owned(),
                "/selected/profile/DevToolsActivePort".to_owned(),
            ),
            (
                "DECISION_BROWSER_CHROME".to_owned(),
                "/selected/Chrome".to_owned(),
            ),
            (
                "DECISION_BROWSER_CONFIG_FILE".to_owned(),
                "/selected/provider.json".to_owned(),
            ),
        ]);
        for client in ["codex", "claude"] {
            let registration = registration(
                client,
                Path::new("/native/decision-browser"),
                Path::new("/project"),
                &selected,
                "task_scope",
            );
            assert_eq!(
                registration["env"]["DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT"],
                "/selected/profile/DevToolsActivePort"
            );
            assert_eq!(
                registration["env"]["DECISION_BROWSER_CHROME"],
                "/selected/Chrome"
            );
            if client == "codex" {
                assert!(
                    registration["env_vars"]
                        .as_array()
                        .unwrap()
                        .contains(&json!("DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT"))
                );
            }
        }
    }

    #[test]
    fn existing_native_registration_adds_only_protocol_handoff_tool_policies() -> Result<()> {
        let desired = registration(
            "codex",
            Path::new("/native/decision-browser"),
            Path::new("/project"),
            &std::collections::BTreeMap::new(),
            "task_scope",
        );
        let mut previous = desired.clone();
        previous.as_object_mut().unwrap().remove("tools");
        let unrelated = "model = \"example\"\n[mcp_servers.other]\ncommand = \"other\"\n";
        let before = change_config("codex", Some(unrelated.as_bytes()), None, Some(&previous))?
            .expect("native registration");
        let after = change_config("codex", Some(&before), Some(&previous), Some(&desired))?
            .expect("updated native registration");
        assert!(std::str::from_utf8(&after)?.starts_with(unrelated));
        let parsed: toml::Value = toml::from_slice(&after)?;
        assert_eq!(
            serde_json::to_value(&parsed["mcp_servers"]["decision_browser"])?,
            desired
        );
        let removed = change_config("codex", Some(&after), Some(&desired), None)?
            .expect("preserved unrelated configuration");
        assert_eq!(removed, unrelated.as_bytes());
        Ok(())
    }

    #[test]
    fn native_recovery_reads_a_large_but_bounded_intent() -> Result<()> {
        let project = Project::new();
        let bytes = vec![b'x'; 2 * 1024 * 1024];
        let after = vec![b'y'; 2 * 1024 * 1024];
        let target = project.0.join(".mcp.json");
        write_atomic(&target, Some(&after))?;
        let intent = project.0.join(STATE).join("native-intent.json");
        let body =
            json!({"owner":OWNER,"changes":[change(".mcp.json",Some(bytes.clone()),Some(after))]});
        let record = serde_json::to_vec(&body)?;
        assert!(record.len() as u64 > MAX_CONFIG);
        write_atomic(&intent, Some(&record))?;
        recover(&project.0)?;
        assert_eq!(fs::read(target)?, bytes);
        assert!(!intent.exists());
        Ok(())
    }

    fn user_journal(location: &Location, changes: Vec<Value>) -> Result<Value> {
        let mut targets = serde_json::Map::new();
        for item in &changes {
            let key = item["path"].as_str().unwrap();
            targets.insert(key.to_owned(), json!(location.target(key)?));
        }
        Ok(json!({
            "owner": OWNER,
            "scope": "user",
            "root": location.root,
            "targets": targets,
            "changes": changes,
        }))
    }

    #[test]
    fn user_transaction_is_bound_to_its_global_configuration() -> Result<()> {
        let home = Project::new();
        let location = Location::user_for(home.0.clone(), None, None)?;
        let config = location.target(location.config_key("claude"))?;
        transaction_at(
            &location,
            vec![change(
                location.config_key("claude"),
                None,
                Some(b"global".to_vec()),
            )],
        )?;
        assert_eq!(fs::read(config)?, b"global");
        assert!(!home.0.join(STATE).join("native-intent.json").exists());
        assert!(!home.0.join(".mcp.json").exists());
        Ok(())
    }

    #[test]
    fn user_recovery_restores_partial_changes_without_archiving_account_contents() -> Result<()> {
        let home = Project::new();
        let location = Location::user_for(home.0.clone(), None, None)?;
        let key = location.config_key("claude");
        let config = location.target(key)?;
        let before = b"{\"account\":\"synthetic-private-value\"}".to_vec();
        let after = b"{\"account\":\"synthetic-private-value\",\"mcpServers\":{}}".to_vec();
        write_atomic(&config, Some(&after))?;
        let body = user_journal(
            &location,
            vec![change(key, Some(before.clone()), Some(after))],
        )?;
        let intent = home.0.join(STATE).join("native-intent.json");
        write_atomic(&intent, Some(&serde_json::to_vec(&body)?))?;
        recover_at(&location)?;
        assert_eq!(fs::read(config)?, before);
        assert!(!intent.exists());
        assert_eq!(fs::read_dir(home.0.join(STATE))?.count(), 0);
        Ok(())
    }

    #[test]
    fn global_recovery_rejects_changed_scope_root_and_target_binding() -> Result<()> {
        let home = Project::new();
        let alternate = Project::new();
        let location = Location::user_for(home.0.clone(), None, None)?;
        let key = location.config_key("codex");
        let config = location.target(key)?;
        write_atomic(&config, Some(b"after"))?;
        let original = user_journal(
            &location,
            vec![change(
                key,
                Some(b"before".to_vec()),
                Some(b"after".to_vec()),
            )],
        )?;
        let intent = home.0.join(STATE).join("native-intent.json");
        write_atomic(&intent, Some(&serde_json::to_vec(&original)?))?;
        assert!(recover_at(&Location::project(home.0.clone())).is_err());
        let redirected = Location::user_for(home.0.clone(), Some(alternate.0.clone()), None)?;
        assert!(recover_at(&redirected).is_err());
        for field in ["scope", "root"] {
            let mut changed = original.clone();
            changed[field] = json!("unexpected");
            write_atomic(&intent, Some(&serde_json::to_vec(&changed)?))?;
            assert!(recover_at(&location).is_err());
        }
        assert_eq!(fs::read(config)?, b"after");
        assert!(intent.exists());
        assert!(!alternate.0.join("config.toml").exists());
        Ok(())
    }

    #[test]
    fn global_recovery_keeps_user_edits_and_rejects_duplicate_targets() -> Result<()> {
        let home = Project::new();
        let location = Location::user_for(home.0.clone(), None, None)?;
        let key = location.config_key("claude");
        let config = location.target(key)?;
        write_atomic(&config, Some(b"user edit"))?;
        let body = user_journal(
            &location,
            vec![change(
                key,
                Some(b"before".to_vec()),
                Some(b"after".to_vec()),
            )],
        )?;
        let intent = home.0.join(STATE).join("native-intent.json");
        write_atomic(&intent, Some(&serde_json::to_vec(&body)?))?;
        assert!(recover_at(&location).is_err());
        assert_eq!(fs::read(config)?, b"user edit");
        assert!(intent.exists());

        let duplicate = change(key, None, Some(b"replacement".to_vec()));
        let body = user_journal(&location, vec![duplicate.clone(), duplicate])?;
        assert!(journal_targets(&location, &body).is_err());
        let legacy = json!({"owner": OWNER, "changes": [change(".mcp.json", None, None)]});
        assert!(journal_targets(&location, &legacy).is_err());
        Ok(())
    }

    #[test]
    fn global_apply_only_previews_legacy_home_project_state() -> Result<()> {
        let home = Project::new();
        let location = Location::user_for(home.0.clone(), None, None)?;
        let target = home.0.join(".mcp.json");
        write_atomic(&target, Some(b"project after"))?;
        let body = json!({"owner": OWNER, "changes": [change(".mcp.json", Some(b"project before".to_vec()), Some(b"project after".to_vec()))]});
        let bytes = serde_json::to_vec(&body)?;
        let intent = home.0.join(STATE).join("native-intent.json");
        write_atomic(&intent, Some(&bytes))?;
        let report = recover_selected(&location, &home.0, true)?;
        assert_eq!(report["status"], "blocked");
        assert_eq!(report["reason"], "installation_scope_mismatch");
        let hint = report["recovery"].as_str().unwrap();
        assert!(hint.contains("--project"));
        assert!(hint.contains(home.0.to_str().unwrap()));
        assert_eq!(fs::read(&target)?, b"project after");
        assert_eq!(fs::read(&intent)?, bytes);
        assert!(
            !home
                .0
                .join(".decision-browser-install.native.lease")
                .exists()
        );

        fs::remove_file(&intent)?;
        let lease = home.0.join(".decision-browser-stage.lease");
        write_atomic(&lease, Some(b"{\"active\":\"stage-lifecycle-v1\"}\n"))?;
        let before = fs::read(&lease)?;
        let report = recover_selected(&location, &home.0, true)?;
        assert_eq!(report["status"], "blocked");
        assert!(report["recovery"].as_str().unwrap().contains("--project"));
        assert_eq!(fs::read(&lease)?, before);
        assert!(
            !home
                .0
                .join(".decision-browser-install.native.lease")
                .exists()
        );
        Ok(())
    }

    #[test]
    fn recovery_hints_follow_the_scope_of_the_pending_journal() -> Result<()> {
        let home = Project::new();
        let user = Location::user_for(home.0.clone(), None, None)?;
        let project = Location::project(home.0.clone());
        let intent = home.0.join(STATE).join("native-intent.json");
        let key = user.config_key("claude");
        let body = user_journal(&user, vec![change(key, None, Some(b"after".to_vec()))])?;
        write_atomic(&intent, Some(&serde_json::to_vec(&body)?))?;
        let report = inspect_at(&user)?;
        assert_eq!(report["status"], "blocked");
        assert_eq!(report["recovery"], "recover-install --global --apply");
        let report = inspect_at(&project)?;
        assert_eq!(report["reason"], "installation_scope_mismatch");
        assert_eq!(report["recovery"], "recover-install --global --apply");

        let body = json!({"owner": OWNER, "changes": [change(".mcp.json", None, Some(b"project after".to_vec()))]});
        write_atomic(&intent, Some(&serde_json::to_vec(&body)?))?;
        let report = inspect_at(&project)?;
        assert_eq!(report["reason"], "incomplete_native_transaction");
        assert_eq!(report["recovery"], "recover-install --apply");
        Ok(())
    }

    #[test]
    fn journal_scope_hint_handles_bounded_large_payloads_and_sanitizes_invalid_scope() -> Result<()>
    {
        let home = Project::new();
        let intent = home.0.join(STATE).join("native-intent.json");
        let body = json!({"owner": OWNER, "changes": [change(".mcp.json", None, Some(vec![b'x'; 2 * 1024 * 1024]))]});
        write_atomic(&intent, Some(&serde_json::to_vec(&body)?))?;
        assert_eq!(pending_journal_scope(&home.0)?, Some(Scope::Project));
        write_atomic(
            &intent,
            Some(b"{\"scope\":\"private-canary-journal-value\"}"),
        )?;
        let error = pending_journal_scope(&home.0).unwrap_err().to_string();
        assert_eq!(error, "invalid installation journal");
        assert!(!error.contains("private-canary"));
        let report = inspect_at(&Location::project(home.0.clone()))?;
        assert_eq!(report["status"], "blocked");
        assert_eq!(report["reason"], "invalid_native_journal");
        assert!(!report.to_string().contains("private-canary"));
        Ok(())
    }

    #[test]
    fn overlarge_configuration_is_rejected_before_journal_creation() -> Result<()> {
        let project = Project::new();
        let changes = vec![change(
            ".mcp.json",
            None,
            Some(vec![b'x'; MAX_CONFIG as usize + 1]),
        )];
        assert!(transaction(&project.0, changes).is_err());
        assert!(!project.0.join(STATE).join("native-intent.json").exists());
        assert!(!project.0.join(".mcp.json").exists());
        Ok(())
    }

    #[test]
    fn legacy_active_intent_keeps_the_installation_blocked() -> Result<()> {
        let project = Project::new();
        fs::write(
            project.0.join(".decision-browser-stage.lease"),
            b"{\"active\":\"stage-lifecycle-v1\"}\n",
        )?;
        assert!(lock(&project.0).is_err());
        assert!(!project.0.join(STATE).exists());
        Ok(())
    }

    #[test]
    fn every_install_entry_point_preserves_legacy_barriers_before_mutation() -> Result<()> {
        for barrier in [
            ".decision-browser-stage.lease",
            ".decision-browser-install/install.lock",
            ".decision-browser-install/prepare.lock",
        ] {
            let project = Project::new();
            write_atomic(&project.0.join(barrier), Some(b"retained barrier"))?;
            write_atomic(
                &project.0.join(".codex/config.toml"),
                Some(b"model = 'preserved'\n"),
            )?;
            write_atomic(&project.0.join(".mcp.json"), Some(b"{\"custom\":true}"))?;
            assert!(recovery::relevant(&project.0));
            assert_eq!(inspect(&project.0)?["status"], "blocked");
            for command in ["setup", "install", "upgrade", "uninstall"] {
                let arguments = [
                    command.to_owned(),
                    "both".to_owned(),
                    "--project".to_owned(),
                    project.0.to_str().unwrap().to_owned(),
                ];
                assert!(
                    dispatch(&arguments).is_err(),
                    "{command} accepted {barrier}"
                );
                assert_eq!(
                    fs::read(project.0.join(".codex/config.toml"))?,
                    b"model = 'preserved'\n"
                );
                assert_eq!(fs::read(project.0.join(".mcp.json"))?, b"{\"custom\":true}");
                assert_eq!(fs::read(project.0.join(barrier))?, b"retained barrier");
                assert!(
                    !project
                        .0
                        .join(".decision-browser-install.native.lease")
                        .exists()
                );
                assert!(!project.0.join(".decision-browser-install.lease").exists());
                assert!(!project.0.join(STATE).join("native-runtimes").exists());
            }
            assert!(
                install(
                    &project.0,
                    Path::new("/unused/native"),
                    &clients("both")?,
                    false,
                    None,
                )
                .is_err()
            );
            assert!(
                transaction(
                    &project.0,
                    vec![change(
                        ".mcp.json",
                        Some(b"{\"custom\":true}".to_vec()),
                        Some(b"modified".to_vec())
                    )]
                )
                .is_err()
            );
            assert!(!project.0.join(STATE).join("native-intent.json").exists());
        }
        Ok(())
    }
    #[test]
    fn configure_accepts_live_routes_and_rejects_fixture() -> Result<()> {
        for provider in [
            "jev",
            "luna",
            "gemini",
            "openai",
            "typesafe",
            "openrouter",
            "opencode",
            "local",
            "nimble",
        ] {
            let options = Options::parse(&["configure".to_owned(), provider.to_owned()])?;
            assert_eq!(options.provider.as_deref(), Some(provider));
        }
        assert!(Options::parse(&["configure".to_owned(), "fixture".to_owned()]).is_err());
        Ok(())
    }

    #[test]
    fn installation_entry_points_choose_guided_or_unattended_mode() -> Result<()> {
        let explicit = Options::parse(&[
            "setup".to_owned(),
            "--client".to_owned(),
            "claude".to_owned(),
        ])?;
        assert!(explicit.client_explicit);
        assert_eq!(explicit.clients, vec!["claude"]);
        assert!(explicit.guided(true));
        for (args, guided) in [
            (vec!["setup"], true),
            (vec!["install"], true),
            (vec!["install", "--project", "."], true),
            (vec!["install", "codex"], false),
            (vec!["setup", "both", "--json"], false),
            (vec!["setup", "codex", "--uninstall"], false),
        ] {
            let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            let options = Options::parse(&args)?;
            assert_eq!(options.guided(true), guided);
            assert!(!options.guided(false));
        }
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn preflight_conflict_cannot_stage_a_new_runtime() -> Result<()> {
        let project = Project::new();
        write_atomic(
            &project.0.join(".mcp.json"),
            Some(br#"{"mcpServers":{"decision_browser":{"command":"user-owned"}}}"#),
        )?;
        assert!(
            install(
                &project.0,
                Path::new("/usr/bin/true"),
                &clients("both")?,
                false,
                None,
            )
            .is_err()
        );
        assert!(!project.0.join(STATE).join("native-runtimes").exists());
        assert!(!project.0.join(".codex/config.toml").exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn failed_candidate_probe_keeps_the_previous_installation_and_removes_its_candidate()
    -> Result<()> {
        let project = Project::new();
        let names = clients("codex")?;
        install(&project.0, Path::new("/usr/bin/true"), &names, false, None)?;
        let config = fs::read(project.0.join(".codex/config.toml"))?;
        let manifest = fs::read(project.0.join(STATE).join("native-manifest.json"))?;
        let runtimes = project.0.join(STATE).join("native-runtimes");
        let before = fs::read_dir(&runtimes)?.count();
        assert!(install(&project.0, Path::new("/usr/bin/false"), &names, false, None).is_err());
        assert_eq!(fs::read(project.0.join(".codex/config.toml"))?, config);
        assert_eq!(
            fs::read(project.0.join(STATE).join("native-manifest.json"))?,
            manifest
        );
        assert_eq!(fs::read_dir(&runtimes)?.count(), before);
        assert!(!project.0.join(STATE).join("native-intent.json").exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn candidate_cleanup_preserves_added_files_and_modified_executables() -> Result<()> {
        let project = Project::new();
        let directory = project.0.join("candidate");
        let staged = StagedRuntime::prepare(directory.clone(), Path::new("/usr/bin/true"))?;
        fs::write(directory.join("user-note"), b"preserve")?;
        let binary = staged.binary.clone();
        drop(staged);
        assert_eq!(fs::read(directory.join("user-note"))?, b"preserve");
        assert!(binary.exists());
        let directory = project.0.join("modified");
        let staged = StagedRuntime::prepare(directory.clone(), Path::new("/usr/bin/true"))?;
        let binary = staged.binary.clone();
        fs::write(&binary, b"modified by user")?;
        drop(staged);
        assert_eq!(fs::read(binary)?, b"modified by user");
        Ok(())
    }

    #[test]
    fn real_legacy_installer_lease_is_locked_and_active_state_is_refused() -> Result<()> {
        let project = Project::new();
        let path = project.0.join(".decision-browser-install.lease");
        write_atomic(&path, Some(b"{\"owner\":\"decision-browser-lease-v1\"}\n"))?;
        let legacy = OpenOptions::new().read(true).write(true).open(&path)?;
        legacy.try_lock()?;
        assert!(lock(&project.0).is_err());
        legacy.unlock()?;
        fs::write(&path, b"{\"active\":\"stage-lifecycle-v1\"}\n")?;
        assert!(lock(&project.0).is_err());
        assert_eq!(inspect(&project.0)?["status"], "blocked");
        assert!(!project.0.join(STATE).exists());
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn lease_validation_cannot_write_through_a_hardlink() -> Result<()> {
        let project = Project::new();
        let unrelated = project.0.join("unrelated");
        write_atomic(&unrelated, Some(b""))?;
        let lease = project.0.join(".decision-browser-install.lease");
        fs::hard_link(&unrelated, &lease)?;
        assert!(lock(&project.0).is_err());
        assert!(fs::read(&unrelated)?.is_empty());
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn candidate_cleanup_refuses_a_replaced_directory() -> Result<()> {
        let project = Project::new();
        let directory = project.0.join("candidate");
        let staged = StagedRuntime::prepare(directory.clone(), Path::new("/usr/bin/true"))?;
        let saved = project.0.join("saved");
        fs::rename(&directory, &saved)?;
        let replacement = project.0.join("replacement");
        fs::create_dir(&replacement)?;
        fs::copy(
            saved.join("decision-browser"),
            replacement.join("decision-browser"),
        )?;
        std::os::unix::fs::symlink(&replacement, &directory)?;
        drop(staged);
        assert!(replacement.join("decision-browser").is_file());
        assert!(saved.join("decision-browser").is_file());
        Ok(())
    }
    #[test]
    fn legacy_contender_observes_native_lock_on_a_fresh_project() -> Result<()> {
        const PROJECT: &str = "DECISION_BROWSER_NATIVE_LEASE_TEST_PROJECT";
        const EXPECTED: &str = "DECISION_BROWSER_NATIVE_LEASE_TEST_EXPECTED";
        if let Some(project) = std::env::var_os(PROJECT) {
            let path = PathBuf::from(project).join(".decision-browser-install.lease");
            let contender = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)?;
            let acquired = contender.try_lock().is_ok();
            assert_eq!(acquired, std::env::var(EXPECTED)?.as_str() == "available");
            return Ok(());
        }
        let project = Project::new();
        let lease_path = project.0.join(".decision-browser-install.lease");
        assert!(!lease_path.exists());
        let lease = lock(&project.0)?;
        assert_eq!(
            fs::read(&lease_path)?,
            b"{\"owner\":\"decision-browser-lease-v1\"}\n"
        );
        assert!(!project.0.join(".decision-browser-stage.lease").exists());
        let child = |expected: &str| -> Result<()> {
            let output = Command::new(std::env::current_exe()?)
                .arg("legacy_contender_observes_native_lock_on_a_fresh_project")
                .env(PROJECT, &project.0)
                .env(EXPECTED, expected)
                .output()?;
            if !output.status.success() {
                return Err(format!(
                    "lease contender test failed: {}",
                    String::from_utf8_lossy(&output.stdout)
                )
                .into());
            }
            Ok(())
        };
        child("locked")?;
        drop(lease);
        child("available")?;
        assert!(!project.0.join(".decision-browser-stage.lease").exists());
        Ok(())
    }
}
