//! Terminal-only setup questions. File changes start after the final review.
use super::{Options, Result, Scope, clients};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub(super) struct Selection {
    pub(super) provider: String,
    pub(super) key: Option<String>,
}

const PROVIDERS: [(&str, &str); 6] = [
    ("openai", "OpenAI — Luna"),
    ("typesafe", "TypeSafe — Jev"),
    ("gemini", "OpenCode Console — Gemini Decision"),
    ("openrouter", "OpenRouter — Jev"),
    ("opencode", "OpenCode Console — Jev"),
    ("local", "Local System One service"),
];

pub(super) fn collect(options: &mut Options) -> Result<Option<Selection>> {
    let input = io::stdin();
    let mut input = input.lock();
    let mut output = io::stderr();
    collect_with(
        options,
        &mut input,
        &mut output,
        &mut hidden_key,
        &mut |provider| Ok(crate::provider::provider_selection(provider)?),
    )
}

fn line(input: &mut impl BufRead, output: &mut impl Write, prompt: &str) -> Result<String> {
    write!(output, "{prompt}")?;
    output.flush()?;
    let mut answer = String::new();
    if input.take(8194).read_line(&mut answer)? == 0 {
        return Err("setup cancelled before installation".into());
    }
    if answer.len() > 8192 || !answer.ends_with('\n') {
        return Err("setup input is too long or incomplete".into());
    }
    let answer = answer.trim().to_owned();
    if answer.eq_ignore_ascii_case("cancel") || answer.eq_ignore_ascii_case("q") {
        return Err("setup cancelled before installation".into());
    }
    if answer.chars().any(char::is_control) {
        return Err("setup input contains control characters".into());
    }
    Ok(answer)
}

fn project_path(value: &str, default: &Path) -> Result<PathBuf> {
    let path = if value.is_empty() {
        default.to_path_buf()
    } else if value == "~" || value.starts_with("~/") {
        let home = std::env::var_os("HOME").ok_or("HOME is unavailable")?;
        PathBuf::from(home).join(value.strip_prefix("~/").unwrap_or(""))
    } else {
        PathBuf::from(value)
    };
    let path = path
        .canonicalize()
        .map_err(|_| "choose an existing project directory")?;
    if !path.is_dir() {
        return Err("choose an existing project directory".into());
    }
    Ok(path)
}

fn collect_with(
    options: &mut Options,
    input: &mut impl BufRead,
    output: &mut impl Write,
    secret: &mut impl FnMut() -> Result<String>,
    metadata: &mut impl FnMut(Option<&str>) -> Result<crate::provider::ProviderSelection>,
) -> Result<Option<Selection>> {
    writeln!(output, "\nDecision Browser setup\n")?;
    if options.scope == Scope::User {
        writeln!(output, "Installing for all your projects.")?;
    }
    writeln!(output, "Type cancel to exit.\n")?;
    if options.scope == Scope::Project && !options.project_explicit {
        writeln!(
            output,
            "Where to install\n  1. This project only (current directory by default)\n  2. Global — use in all my projects"
        )?;
        loop {
            match line(input, output, "Installation scope [1] > ")?
                .to_lowercase()
                .as_str()
            {
                "" | "1" | "project" => {
                    options.scope = Scope::Project;
                    break;
                }
                "2" | "global" | "user" => {
                    options.scope = Scope::User;
                    break;
                }
                _ => writeln!(
                    output,
                    "Choose 1 for a project or 2 for global installation."
                )?,
            }
        }
    }
    if matches!(options.scope, Scope::Project) {
        if options.project_explicit {
            options.project = project_path("", &options.project)?;
        } else {
            loop {
                let answer = line(
                    input,
                    output,
                    &format!("Project directory [{}] > ", options.project.display()),
                )?;
                match project_path(&answer, &options.project) {
                    Ok(path) => {
                        options.project = path;
                        break;
                    }
                    Err(_) => writeln!(
                        output,
                        "Choose an existing project directory. Relative paths and ~/ are accepted."
                    )?,
                }
            }
        }
    }
    if !options.client_explicit {
        writeln!(
            output,
            "\nCoding client\n  1. Codex\n  2. Claude Code\n  3. Both"
        )?;
        loop {
            let answer = line(input, output, "Client [1] > ")?;
            let name = match answer.to_lowercase().as_str() {
                "" | "1" | "codex" => "codex",
                "2" | "claude" => "claude",
                "3" | "both" => "both",
                _ => {
                    writeln!(output, "Choose 1, 2 or 3.")?;
                    continue;
                }
            };
            options.clients = clients(name)?;
            break;
        }
    }
    let selected = choose_provider(input, output, secret, metadata)?;
    writeln!(output, "\nReview installation")?;
    match options.scope {
        Scope::Project => {
            writeln!(output, "  Scope    project")?;
            writeln!(output, "  Project  {:?}", options.project)?;
        }
        Scope::User => writeln!(output, "  Scope    global (all projects for this user)")?,
    }
    writeln!(output, "  Clients  {}", options.clients.join(", "))?;
    match &selected {
        Some(selection) => {
            writeln!(output, "  Provider {}", selection.provider)?;
            writeln!(
                output,
                "  API key  {}",
                if selection.provider == "local" {
                    "not required for the local service"
                } else if selection.key.is_some() {
                    "save the entered key"
                } else {
                    "use existing credentials when available"
                }
            )?;
            writeln!(
                output,
                "Provider settings are shared by all projects using the saved profile."
            )?;
        }
        None => writeln!(output, "  Provider keep current configuration")?,
    }
    writeln!(
        output,
        "{}",
        match options.scope {
            Scope::Project =>
                "The executable, MCP registration and skill will be installed in this project.",
            Scope::User =>
                "The executable, user-level MCP registration and skill will be installed for this user.",
        }
    )?;
    loop {
        match line(input, output, "Apply these settings? [y/N] > ")?
            .to_lowercase()
            .as_str()
        {
            "y" | "yes" => return Ok(selected),
            "" | "n" | "no" => return Err("setup cancelled before installation".into()),
            _ => writeln!(output, "Enter yes to apply or no to cancel.")?,
        }
    }
}

fn choose_provider(
    input: &mut impl BufRead,
    output: &mut impl Write,
    secret: &mut impl FnMut() -> Result<String>,
    metadata: &mut impl FnMut(Option<&str>) -> Result<crate::provider::ProviderSelection>,
) -> Result<Option<Selection>> {
    let current = metadata(None).ok();
    if current.is_none() {
        writeln!(
            output,
            "\nThe saved provider could not be read. Keep its configuration or repair the profile before changing it."
        )?;
    }
    loop {
        writeln!(
            output,
            "\nProvider\n  0. Keep current configuration / configure later"
        )?;
        for (index, (name, label)) in PROVIDERS.iter().enumerate() {
            writeln!(output, "  {}. {label} ({name})", index + 1)?;
        }
        let default = current
            .as_ref()
            .map_or("keep", |settings| settings.provider.as_str());
        let answer = line(input, output, &format!("Provider [{default}] > "))?;
        let answer = if answer.is_empty() {
            default
        } else {
            answer.as_str()
        };
        let provider = match answer.to_lowercase().as_str() {
            "0" | "keep" | "skip" | "later" => return Ok(None),
            "1" | "openai" | "luna" => "openai",
            "2" | "typesafe" | "jev" => "typesafe",
            "3" | "gemini" => "gemini",
            "4" | "openrouter" => "openrouter",
            "5" | "opencode" => "opencode",
            "6" | "local" | "nimble" => "local",
            _ => {
                writeln!(output, "Choose a listed provider or keep.")?;
                continue;
            }
        };
        let settings = match metadata(Some(provider)) {
            Ok(settings) => settings,
            Err(_) => {
                writeln!(
                    output,
                    "The provider profile could not be validated. Choose keep to finish registration, or cancel and repair the profile."
                )?;
                continue;
            }
        };
        if provider == "local" {
            writeln!(
                output,
                "The local preset uses an existing System One service. The service must be started separately."
            )?;
            return Ok(Some(Selection {
                provider: provider.to_owned(),
                key: None,
            }));
        }
        if settings.custom_endpoint {
            writeln!(
                output,
                "This provider uses a saved custom endpoint. Existing route settings and credentials will be retained."
            )?;
            let answer = line(
                input,
                output,
                "Press Enter to keep this route, or enter back to choose another provider > ",
            )?;
            if answer.eq_ignore_ascii_case("back") {
                continue;
            }
            if !answer.is_empty() {
                writeln!(output, "Choose a listed provider or keep.")?;
                continue;
            }
            return Ok(Some(Selection {
                provider: provider.to_owned(),
                key: None,
            }));
        }
        writeln!(output, "\nCredentials for {provider}")?;
        writeln!(
            output,
            "  1. Enter an API key with hidden input\n  2. Use existing credentials / configure later"
        )?;
        if settings.saved_key {
            writeln!(
                output,
                "An existing key is saved for this route. Choose 2 to keep it."
            )?;
        }
        writeln!(
            output,
            "Credentials can also come from {} or macOS Keychain.",
            settings.key_name
        )?;
        loop {
            let answer = line(input, output, "Credentials [2] > ")?;
            match answer.as_str() {
                "" | "2" => {
                    return Ok(Some(Selection {
                        provider: provider.to_owned(),
                        key: None,
                    }));
                }
                "1" => {
                    writeln!(
                        output,
                        "The key will be stored in a private local profile at {:?}.",
                        settings.profile
                    )?;
                    writeln!(
                        output,
                        "This file is not encrypted. Setup makes no API call."
                    )?;
                    output.flush()?;
                    let key = secret()?;
                    writeln!(output)?;
                    if !key.is_empty()
                        && (key.len() > 8192 || !key.bytes().all(|byte| byte.is_ascii_graphic()))
                    {
                        writeln!(
                            output,
                            "Enter a valid API key without whitespace or control characters."
                        )?;
                        continue;
                    }
                    return Ok(Some(Selection {
                        provider: provider.to_owned(),
                        key: (!key.is_empty()).then_some(key),
                    }));
                }
                _ => writeln!(output, "Choose 1 or 2.")?,
            }
        }
    }
}

#[cfg(unix)]
fn hidden_key() -> Result<String> {
    // Disable echo before displaying the prompt. Restore the original mode
    // on cancellation and before writing the response to the parent's pipe.
    const READ_KEY: &str = r#"
        mode=$(command -p stty -g) || exit 1
        trap 'command -p stty "$mode"' EXIT
        trap 'exit 130' INT TERM HUP QUIT TSTP
        command -p stty -echo || exit 1
        printf '%s' 'API key (hidden; empty to keep existing credentials) > ' >&2
        IFS= read -r key || exit 130
        command -p stty "$mode" || exit 1
        trap - EXIT
        printf '%s' "$key"
    "#;
    let mut child = Command::new("/bin/bash")
        .args(["--noprofile", "--norc", "-c", READ_KEY])
        .env_clear()
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(
            |_| "hidden key input is unavailable; use existing credentials or configure later",
        )?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .ok_or("hidden key input is unavailable")?
        .take(8193)
        .read_to_end(&mut bytes);
    if read.is_err() || bytes.len() > 8192 {
        let _ = child.kill();
        let _ = child.wait();
        return Err("API key input failed or exceeded the size limit".into());
    }
    let status = child.wait().map_err(|_| "hidden key input failed")?;
    if !status.success() {
        return Err("setup cancelled during API key input".into());
    }
    String::from_utf8(bytes).map_err(|_| "API key contains invalid text".into())
}

#[cfg(not(unix))]
fn hidden_key() -> Result<String> {
    Err("hidden API key input is unavailable on this platform; use existing credentials or configure later".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn missing_profile(_: Option<&str>) -> Result<crate::provider::ProviderSelection> {
        Err("profile unavailable".into())
    }

    fn options(path: &Path, explicit: bool) -> Options {
        let mut options = Options::parse(&[
            "setup".to_owned(),
            "--project".to_owned(),
            path.display().to_string(),
        ])
        .unwrap();
        options.project_explicit = explicit;
        options
    }

    fn preset(provider: Option<&str>) -> Result<crate::provider::ProviderSelection> {
        Ok(crate::provider::ProviderSelection {
            provider: provider.unwrap_or("openai").to_owned(),
            key_name: "OPENAI_API_KEY",
            custom_endpoint: false,
            saved_key: true,
            profile: PathBuf::from("/private/test-profile/provider.json"),
        })
    }

    #[test]
    fn hosted_key_is_collected_once_and_never_rendered() -> Result<()> {
        let mut options = options(&std::env::temp_dir(), true);
        options.client_explicit = true;
        let mut output = Vec::new();
        let mut reads = 0;
        let selected = collect_with(
            &mut options,
            &mut io::Cursor::new(b"1\n1\nyes\n"),
            &mut output,
            &mut || {
                reads += 1;
                Ok("wizard-private-key".to_owned())
            },
            &mut preset,
        )?
        .unwrap();
        assert_eq!(selected.provider, "openai");
        assert_eq!(selected.key.as_deref(), Some("wizard-private-key"));
        assert_eq!(reads, 1);
        let output = String::from_utf8(output)?;
        assert!(!output.contains("wizard-private-key"));
        assert!(output.contains("An existing key is saved"));
        assert!(output.contains("not encrypted"));
        Ok(())
    }

    #[test]
    fn custom_route_and_local_provider_never_request_a_pasted_key() -> Result<()> {
        for (answer, custom) in [
            (b"2\n\nyes\n".as_slice(), true),
            (b"6\nyes\n".as_slice(), false),
        ] {
            let mut options = options(&std::env::temp_dir(), true);
            options.client_explicit = true;
            let mut output = Vec::new();
            let selected = collect_with(
                &mut options,
                &mut io::Cursor::new(answer),
                &mut output,
                &mut || panic!("unexpected secret input"),
                &mut |name| {
                    let mut value = preset(name)?;
                    value.custom_endpoint = custom;
                    Ok(value)
                },
            )?
            .unwrap();
            assert!(selected.key.is_none());
            let output = String::from_utf8(output)?;
            assert!(output.contains(if custom {
                "saved custom endpoint"
            } else {
                "not required for the local service"
            }));
        }
        Ok(())
    }

    #[test]
    fn skip_never_reads_a_secret_and_reviews_the_selected_project() -> Result<()> {
        let directory = std::env::temp_dir().canonicalize()?;
        let mut options = options(&directory, false);
        let mut input = io::Cursor::new(b"\n\ninvalid\n3\n0\nyes\n");
        let mut output = Vec::new();
        assert!(
            collect_with(
                &mut options,
                &mut input,
                &mut output,
                &mut || panic!("unexpected secret input"),
                &mut missing_profile
            )?
            .is_none()
        );
        assert_eq!(options.project, directory);
        assert_eq!(options.clients, ["codex", "claude"]);
        let output = String::from_utf8(output)?;
        assert!(output.contains("Review installation"));
        assert!(output.contains("Choose 1, 2 or 3."));
        assert!(output.contains("keep current configuration"));
        Ok(())
    }

    #[test]
    fn decline_and_eof_cancel_before_any_mutation() -> Result<()> {
        for answers in [
            b"1\n0\nno\n".as_slice(),
            b"1\n0\n".as_slice(),
            b"cancel\n".as_slice(),
        ] {
            let mut options = options(&std::env::temp_dir(), true);
            assert!(
                collect_with(
                    &mut options,
                    &mut io::Cursor::new(answers),
                    &mut Vec::new(),
                    &mut || panic!("unexpected secret input"),
                    &mut missing_profile,
                )
                .is_err()
            );
        }
        Ok(())
    }

    #[test]
    fn invalid_explicit_project_stops_before_credentials() {
        let mut options = options(Path::new("/this-project-directory-does-not-exist"), true);
        assert!(
            collect_with(
                &mut options,
                &mut io::Cursor::new(b""),
                &mut Vec::new(),
                &mut || panic!("unexpected secret input"),
                &mut missing_profile,
            )
            .is_err()
        );
    }

    #[test]
    fn global_scope_skips_project_path_and_reviews_user_installation() -> Result<()> {
        for selection in ["2", "global", "user"] {
            let mut options = options(Path::new("/missing-project-directory"), false);
            let mut output = Vec::new();
            let answers = format!("invalid\n{selection}\n2\n0\nyes\n");
            assert!(
                collect_with(
                    &mut options,
                    &mut io::Cursor::new(answers),
                    &mut output,
                    &mut || panic!("unexpected secret input"),
                    &mut missing_profile,
                )?
                .is_none()
            );
            assert!(matches!(options.scope, Scope::User));
            assert_eq!(options.clients, ["claude"]);
            let output = String::from_utf8(output)?;
            assert!(output.contains("Choose 1 for a project or 2 for global installation."));
            assert!(output.contains("global (all projects for this user)"));
            assert!(output.contains("user-level MCP registration"));
            assert!(!output.contains("Project directory ["));
            assert!(!output.contains("missing-project-directory"));
        }
        Ok(())
    }

    #[test]
    fn explicit_user_scope_skips_scope_and_project_questions() -> Result<()> {
        let mut options = options(Path::new("/missing-project-directory"), false);
        options.scope = Scope::User;
        options.client_explicit = true;
        let mut output = Vec::new();
        assert!(
            collect_with(
                &mut options,
                &mut io::Cursor::new(b"0\nyes\n"),
                &mut output,
                &mut || panic!("unexpected secret input"),
                &mut missing_profile,
            )?
            .is_none()
        );
        let output = String::from_utf8(output)?;
        assert!(!output.contains("Installation scope ["));
        assert!(!output.contains("Project directory ["));
        assert!(output.contains("global (all projects for this user)"));
        Ok(())
    }

    #[test]
    fn scope_question_supports_cancellation_before_other_input() {
        let mut options = options(Path::new("/missing-project-directory"), false);
        let mut output = Vec::new();
        assert!(
            collect_with(
                &mut options,
                &mut io::Cursor::new(b"cancel\n"),
                &mut output,
                &mut || panic!("unexpected secret input"),
                &mut missing_profile,
            )
            .is_err()
        );
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("Installation scope [1] > "));
        assert!(!output.contains("Project directory ["));
    }

    #[test]
    fn oversized_or_control_input_is_rejected_without_echoing_it() {
        for answer in [
            format!("{}\n", "x".repeat(8193)),
            "private\u{1b}[31m\n".to_owned(),
        ] {
            let mut output = Vec::new();
            assert!(line(&mut io::Cursor::new(answer), &mut output, "Value > ").is_err());
            assert_eq!(output, b"Value > ");
        }
    }
}
