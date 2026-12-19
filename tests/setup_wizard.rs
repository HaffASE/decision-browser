#[cfg(unix)]
mod unix {
    use serde_json::Value;
    use std::fs;
    use std::io::{self, Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, ExitStatus, Output, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    static NEXT: AtomicU64 = AtomicU64::new(0);
    const KEY: &str = "setup-wizard-canary-key-7f42";

    struct TempDirectory(PathBuf);

    impl TempDirectory {
        fn new(label: &str) -> Self {
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "decision browser {label} {} {timestamp} {}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct PtyProcess {
        master: fs::File,
        slave: fs::File,
        child: Child,
        output: String,
    }

    impl PtyProcess {
        fn start(args: &[&str], working_directory: &Path, home: &Path) -> Self {
            let mut master_fd = -1;
            let mut slave_fd = -1;
            // SAFETY: openpty initializes both descriptors on success.
            let result = unsafe {
                libc::openpty(
                    &mut master_fd,
                    &mut slave_fd,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            assert_eq!(result, 0, "openpty failed");

            // SAFETY: openpty returned these two owned descriptors.
            let master = unsafe { fs::File::from_raw_fd(master_fd) };
            // SAFETY: openpty returned this owned descriptor.
            let slave = unsafe { fs::File::from_raw_fd(slave_fd) };
            set_close_on_exec(&master);
            set_close_on_exec(&slave);
            let stdin = slave.try_clone().unwrap();
            let stdout = slave.try_clone().unwrap();
            let stderr = slave.try_clone().unwrap();

            let mut command = Command::new(env!("CARGO_BIN_EXE_decision-browser"));
            command
                .args(args)
                .current_dir(working_directory)
                .env_clear()
                .env("HOME", home)
                .env("PATH", "/usr/bin:/bin")
                .env("TERM", "xterm-256color")
                .stdin(Stdio::from(stdin))
                .stdout(Stdio::from(stdout))
                .stderr(Stdio::from(stderr));
            let child = command.spawn().unwrap();

            // SAFETY: the descriptor remains owned by `master`.
            let flags = unsafe { libc::fcntl(master.as_raw_fd(), libc::F_GETFL) };
            assert!(flags >= 0, "could not read PTY flags");
            // SAFETY: only the master descriptor's nonblocking flag is changed.
            assert_eq!(
                unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) },
                0,
                "could not make the PTY nonblocking"
            );

            Self {
                master,
                slave,
                child,
                output: String::new(),
            }
        }

        fn wait_for(&mut self, marker: &str) {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !self.output.contains(marker) {
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {marker:?}; output was:\n{}",
                    self.output
                );
                self.read_ready(Duration::from_millis(50));
                if let Some(status) = self.child.try_wait().unwrap() {
                    panic!(
                        "CLI exited with {status} before {marker:?}; output was:\n{}",
                        self.output
                    );
                }
            }
        }

        fn send_line(&mut self, value: &str) {
            self.master
                .write_all(format!("{value}\n").as_bytes())
                .unwrap();
            self.master.flush().unwrap();
        }

        fn echo_is_enabled(&self) -> bool {
            // SAFETY: tcgetattr fills the provided structure for this open PTY.
            let mut attributes = unsafe { std::mem::zeroed::<libc::termios>() };
            // SAFETY: `slave` is an open terminal descriptor and attributes is writable.
            assert_eq!(
                unsafe { libc::tcgetattr(self.slave.as_raw_fd(), &mut attributes) },
                0,
                "could not read PTY echo state"
            );
            attributes.c_lflag & libc::ECHO != 0
        }

        fn finish(&mut self) -> ExitStatus {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                self.read_ready(Duration::from_millis(50));
                if let Some(status) = self.child.try_wait().unwrap() {
                    // The child can write and exit after the preceding read timed out.
                    self.read_ready(Duration::ZERO);
                    return status;
                }
                assert!(
                    Instant::now() < deadline,
                    "CLI did not exit; output was:\n{}",
                    self.output
                );
            }
        }

        fn read_ready(&mut self, wait: Duration) {
            let timeout = wait.as_millis().min(i32::MAX as u128) as i32;
            let mut descriptor = libc::pollfd {
                fd: self.master.as_raw_fd(),
                events: libc::POLLIN | libc::POLLHUP,
                revents: 0,
            };
            // SAFETY: poll receives one initialized descriptor and a bounded timeout.
            let ready = unsafe { libc::poll(&mut descriptor, 1, timeout) };
            assert!(ready >= 0, "poll failed");
            if ready == 0 {
                return;
            }
            let mut bytes = [0u8; 4096];
            loop {
                match self.master.read(&mut bytes) {
                    Ok(0) => break,
                    Ok(count) => {
                        self.output
                            .push_str(&String::from_utf8_lossy(&bytes[..count]));
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) if error.raw_os_error() == Some(libc::EIO) => break,
                    Err(error) => panic!("PTY read failed: {error}"),
                }
            }
        }
    }

    impl Drop for PtyProcess {
        fn drop(&mut self) {
            if self.child.try_wait().ok().flatten().is_none() {
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }
    }

    fn set_close_on_exec(file: &fs::File) {
        // SAFETY: fcntl reads and updates descriptor flags on this open file.
        let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFD) };
        assert!(flags >= 0, "could not read PTY descriptor flags");
        // SAFETY: fcntl updates only this file descriptor's close-on-exec flag.
        assert_eq!(
            unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFD, flags | libc::FD_CLOEXEC) },
            0,
            "could not set close-on-exec on PTY descriptor"
        );
    }

    fn run_redirected(args: &[&str], cwd: &Path, home: &Path) -> Output {
        Command::new(env!("CARGO_BIN_EXE_decision-browser"))
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap()
    }

    fn parse_report(output: Output) -> Value {
        assert!(
            output.status.success(),
            "CLI failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "invalid JSON output ({error}):\n{}",
                String::from_utf8_lossy(&output.stdout)
            )
        })
    }

    #[test]
    fn diagnostics_hide_stale_paths_after_registration_deletion_or_replacement() {
        for global in [false, true] {
            let root = TempDirectory::new("diagnostic registration changes");
            let home = root.path().join("temporary home");
            let project = root.path().join("selected project");
            fs::create_dir(&home).unwrap();
            fs::create_dir(&project).unwrap();
            let scope = if global {
                vec!["--global"]
            } else {
                vec!["--project", project.to_str().unwrap()]
            };
            let mut install_args = vec!["install", "both", "--json"];
            install_args.extend_from_slice(&scope);
            let installed = parse_report(run_redirected(&install_args, &project, &home));
            let (codex_path, claude_path, skill_root) = if global {
                (
                    home.join(".codex/config.toml"),
                    home.join(".claude.json"),
                    &home,
                )
            } else {
                (
                    project.join(".codex/config.toml"),
                    project.join(".mcp.json"),
                    &project,
                )
            };
            let codex_bytes = fs::read(&codex_path).unwrap();
            let claude_bytes = fs::read(&claude_path).unwrap();
            let managed_binary = installed["clients"]["codex"]["executable_path"]
                .as_str()
                .unwrap();
            for client in ["codex", "claude"] {
                assert_eq!(installed["clients"][client]["registration_matches"], true);
                assert_eq!(installed["clients"][client]["executable_present"], true);
                assert_eq!(
                    installed["clients"][client]["executable_path"],
                    managed_binary
                );
            }
            for relative in [
                ".agents/skills/decision-browser/SKILL.md",
                ".claude/skills/decision-browser/SKILL.md",
            ] {
                let skill = fs::read_to_string(skill_root.join(relative)).unwrap();
                assert_eq!(skill, include_str!("../skills/decision-browser/SKILL.md"));
                assert_pending_proposal_instructions(&skill);
            }

            for change in ["entry_deleted", "replaced", "file_deleted"] {
                if change == "file_deleted" {
                    fs::remove_file(&codex_path).unwrap();
                    fs::remove_file(&claude_path).unwrap();
                } else {
                    let mut codex: toml::Value =
                        toml::from_str(std::str::from_utf8(&codex_bytes).unwrap()).unwrap();
                    let mut claude: Value = serde_json::from_slice(&claude_bytes).unwrap();
                    if change == "entry_deleted" {
                        codex["mcp_servers"]
                            .as_table_mut()
                            .unwrap()
                            .remove("decision_browser");
                        claude["mcpServers"]
                            .as_object_mut()
                            .unwrap()
                            .remove("decision_browser");
                    } else {
                        codex["mcp_servers"]["decision_browser"]["command"] =
                            toml::Value::String("/private-replacement-command-canary".into());
                        codex["mcp_servers"]["decision_browser"]["args"] =
                            toml::Value::Array(vec![toml::Value::String(KEY.into())]);
                        claude["mcpServers"]["decision_browser"]["command"] =
                            Value::String("/private-replacement-command-canary".into());
                        claude["mcpServers"]["decision_browser"]["args"] = serde_json::json!([KEY]);
                    }
                    fs::write(&codex_path, toml::to_string(&codex).unwrap()).unwrap();
                    fs::write(&claude_path, serde_json::to_vec(&claude).unwrap()).unwrap();
                }
                assert!(Path::new(managed_binary).is_file());
                for command in ["doctor", "install-status"] {
                    let mut args = vec![command, "--json"];
                    args.extend_from_slice(&scope);
                    let report = parse_report(run_redirected(&args, &project, &home));
                    for client in ["codex", "claude"] {
                        let record = &report["clients"][client];
                        assert_eq!(record["registration_matches"], false, "{change}: {report}");
                        assert_eq!(record["version_status"], "registration_mismatch");
                        for field in ["executable_path", "executable_present", "runtime_version"] {
                            assert!(record[field].is_null(), "{change}: {report}");
                        }
                    }
                    let json = report.to_string();
                    let mut args = vec![command];
                    args.extend_from_slice(&scope);
                    let mut process = PtyProcess::start(&args, &project, &home);
                    assert!(process.finish().success(), "{}", process.output);
                    assert_eq!(
                        process
                            .output
                            .matches("  Executable      unavailable")
                            .count(),
                        2,
                        "{change}: {}",
                        process.output
                    );
                    assert_eq!(process.output.matches("(registration_mismatch)").count(), 2);
                    assert!(!process.output.trim_start().starts_with('{'));
                    for output in [&json, &process.output] {
                        for hidden in [managed_binary, "/private-replacement-command-canary", KEY] {
                            assert!(!output.contains(hidden), "{change}: {output}");
                        }
                    }
                }
                fs::write(&codex_path, &codex_bytes).unwrap();
                fs::write(&claude_path, &claude_bytes).unwrap();
            }
        }
    }

    fn assert_pending_proposal_instructions(skill: &str) {
        let instructions = skill.split_whitespace().collect::<Vec<_>>().join(" ");
        for required in [
            "`browser_run`",
            "`request.require_confirmation: true`",
            "Both entry points follow the operator's admission policy.",
            "When an actual `pending_proposal` is present, call `present_admission`",
            "its exact run ID, proposal ID and digest",
            "Only the human may answer.",
            "Never submit the host's answer or synthesize its `reviewed` value.",
            "Continue polling the same run after the form resolves.",
            "Use only the tools available in the current client's discovery.",
            "Never automatically retry a start after a lost response.",
        ] {
            assert!(
                instructions.contains(required),
                "missing instruction: {required}"
            );
        }
    }

    #[test]
    fn setup_saves_hidden_key_and_installs_in_the_selected_spaced_project() {
        let root = TempDirectory::new("wizard happy");
        let home = root.path().join("temporary home");
        let project = root.path().join("selected project with spaces");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&project).unwrap();

        let mut process = PtyProcess::start(&["setup"], root.path(), &home);
        process.wait_for("Installation scope [1] > ");
        process.send_line("1");
        process.wait_for("Project directory [");
        process.send_line(project.to_str().unwrap());
        process.wait_for("Client [1] > ");
        process.send_line("1");
        process.wait_for("Provider [openai] > ");
        process.send_line("1");
        process.wait_for("Credentials [2] > ");
        process.send_line("1");
        process.wait_for("API key (hidden; empty to keep existing credentials) > ");
        assert!(
            !process.echo_is_enabled(),
            "terminal echo was enabled at the hidden key prompt; output was:\n{}",
            process.output
        );
        process.send_line(KEY);
        process.wait_for("Review installation");
        assert!(
            process.echo_is_enabled(),
            "terminal echo was not restored after key input"
        );
        process.send_line("yes");

        let status = process.finish();
        assert!(status.success(), "CLI failed: {}", process.output);
        assert!(process.output.contains("Installed in "));
        assert!(process.output.contains(project.to_str().unwrap()));
        assert!(process.output.contains("Provider: openai"));
        assert!(!process.output.contains(KEY), "the hidden key was echoed");
        assert!(!process.output.trim_start().starts_with('{'));

        let profile = home.join(".config/decision-browser/provider.json");
        let saved: Value = serde_json::from_slice(&fs::read(&profile).unwrap()).unwrap();
        assert_eq!(saved["provider"], "openai");
        assert_eq!(saved["api_key"], KEY);
        assert_eq!(
            fs::metadata(&profile).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(profile.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );

        for relative in [
            ".codex/config.toml",
            ".decision-browser-install/native-manifest.json",
        ] {
            let bytes = fs::read(project.join(relative)).unwrap();
            assert!(
                !bytes
                    .windows(KEY.len())
                    .any(|window| window == KEY.as_bytes())
            );
        }
    }

    #[test]
    fn declining_the_review_leaves_the_project_and_profile_untouched() {
        let root = TempDirectory::new("wizard cancel");
        let home = root.path().join("temporary home");
        let project = root.path().join("selected project with spaces");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&project).unwrap();

        let mut process = PtyProcess::start(&["setup"], root.path(), &home);
        process.wait_for("Installation scope [1] > ");
        process.send_line("1");
        process.wait_for("Project directory [");
        process.send_line(project.to_str().unwrap());
        process.wait_for("Client [1] > ");
        process.send_line("1");
        process.wait_for("Provider [openai] > ");
        process.send_line("keep");
        process.wait_for("Apply these settings? [y/N] > ");
        process.send_line("no");

        let status = process.finish();
        assert!(!status.success());
        assert!(
            process
                .output
                .contains("setup cancelled before installation")
        );
        assert_eq!(fs::read_dir(&project).unwrap().count(), 0);
        assert!(!home.join(".config/decision-browser/provider.json").exists());
    }

    #[test]
    fn declining_global_setup_at_review_leaves_home_and_launch_directory_untouched() {
        let root = TempDirectory::new("global cancel");
        let home = root.path().join("temporary home");
        let launch = root.path().join("launch directory");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&launch).unwrap();

        let mut process = PtyProcess::start(&["setup", "--global"], &launch, &home);
        process.wait_for("Client [1] > ");
        process.send_line("1");
        process.wait_for("Provider [openai] > ");
        process.send_line("keep");
        process.wait_for("Apply these settings? [y/N] > ");
        process.send_line("no");

        let status = process.finish();
        assert!(!status.success());
        assert!(
            process
                .output
                .contains("setup cancelled before installation")
        );
        assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&launch).unwrap().count(), 0);
    }

    #[test]
    fn global_and_project_scope_conflict_stops_before_file_changes() {
        let root = TempDirectory::new("global project conflict");
        let home = root.path().join("temporary home");
        let launch = root.path().join("launch directory");
        let project = root.path().join("project with spaces");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&launch).unwrap();
        fs::create_dir(&project).unwrap();

        let output = run_redirected(
            &[
                "install",
                "codex",
                "--global",
                "--project",
                project.to_str().unwrap(),
            ],
            &launch,
            &home,
        );
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("choose either --global or --project PATH")
        );
        assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&launch).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&project).unwrap().count(), 0);
    }

    #[test]
    fn global_setup_installs_both_clients_under_home_and_survives_other_project_lifecycle() {
        let root = TempDirectory::new("global setup");
        let home = root.path().join("temporary home");
        let launch = root.path().join("launch directory");
        let other_project = root.path().join("another project");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&launch).unwrap();
        fs::create_dir(&other_project).unwrap();

        let codex_config = home.join(".codex/config.toml");
        fs::create_dir_all(codex_config.parent().unwrap()).unwrap();
        fs::write(&codex_config, "model = \"preserved-model\"\n").unwrap();
        let claude_config = home.join(".claude.json");
        fs::write(
            &claude_config,
            r#"{"mcpServers":{"other":{"command":"preserved-server"}},"user":true}"#,
        )
        .unwrap();
        let codex_sibling_skill = home.join(".agents/skills/other/SKILL.md");
        fs::create_dir_all(codex_sibling_skill.parent().unwrap()).unwrap();
        fs::write(&codex_sibling_skill, "preserved codex skill").unwrap();
        let claude_sibling_skill = home.join(".claude/skills/other/SKILL.md");
        fs::create_dir_all(claude_sibling_skill.parent().unwrap()).unwrap();
        fs::write(&claude_sibling_skill, "preserved claude skill").unwrap();

        let mut setup = PtyProcess::start(&["setup"], &launch, &home);
        setup.wait_for("Installation scope [1] > ");
        setup.send_line("2");
        setup.wait_for("Client [1] > ");
        assert!(!setup.output.contains("Project directory ["));
        setup.send_line("3");
        setup.wait_for("Provider [openai] > ");
        setup.send_line("keep");
        setup.wait_for("Apply these settings? [y/N] > ");
        assert!(
            setup
                .output
                .contains("Scope    global (all projects for this user)")
        );
        setup.send_line("yes");
        let status = setup.finish();
        assert!(status.success(), "global setup failed: {}", setup.output);
        assert!(setup.output.contains("Installed for all your projects"));
        assert!(!setup.output.trim_start().starts_with('{'));
        assert_eq!(fs::read_dir(&launch).unwrap().count(), 0);

        let installed_codex =
            toml::from_str::<toml::Value>(&fs::read_to_string(&codex_config).unwrap()).unwrap();
        assert_eq!(installed_codex["model"].as_str(), Some("preserved-model"));
        let codex = &installed_codex["mcp_servers"]["decision_browser"];
        assert!(codex.get("cwd").is_none());
        let original_binary = PathBuf::from(codex["command"].as_str().unwrap());
        assert!(original_binary.is_file());
        assert!(original_binary.starts_with(&home));
        assert!(!original_binary.starts_with(&launch));
        assert_eq!(
            fs::read_to_string(home.join(".agents/skills/decision-browser/SKILL.md")).unwrap(),
            include_str!("../skills/decision-browser/SKILL.md")
        );

        let installed_claude: Value =
            serde_json::from_slice(&fs::read(&claude_config).unwrap()).unwrap();
        assert_eq!(installed_claude["user"], true);
        assert_eq!(
            installed_claude["mcpServers"]["other"]["command"],
            "preserved-server"
        );
        assert_eq!(
            installed_claude["mcpServers"]["decision_browser"]["command"],
            original_binary.to_str().unwrap()
        );
        assert!(
            home.join(".claude/skills/decision-browser/SKILL.md")
                .is_file()
        );
        assert_eq!(
            fs::read_to_string(&codex_sibling_skill).unwrap(),
            "preserved codex skill"
        );
        assert_eq!(
            fs::read_to_string(&claude_sibling_skill).unwrap(),
            "preserved claude skill"
        );

        let initial_status = parse_report(run_redirected(
            &["install-status", "--global", "--json"],
            &other_project,
            &home,
        ));
        assert_eq!(initial_status["status"], "clear");
        assert_eq!(initial_status["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(initial_status["installation_scope"], "user");
        assert_eq!(initial_status["installation_root"], home.to_str().unwrap());
        let receipt: Value = serde_json::from_slice(
            &fs::read(home.join(".decision-browser-install/native-manifest.json")).unwrap(),
        )
        .unwrap();
        use sha2::Digest;
        let runtime_digest = sha2::Sha256::digest(fs::read(&original_binary).unwrap())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        for client in ["codex", "claude"] {
            assert_eq!(
                receipt["user_clients"][client]["runtime_version"],
                env!("CARGO_PKG_VERSION")
            );
            assert_eq!(
                receipt["user_clients"][client]["runtime_sha256"],
                runtime_digest
            );
            assert_eq!(
                initial_status["clients"][client]["runtime_version"],
                env!("CARGO_PKG_VERSION")
            );
            assert_eq!(
                initial_status["clients"][client]["version_status"],
                "verified"
            );
            assert_eq!(
                initial_status["clients"][client]["executable_path"],
                original_binary.to_str().unwrap()
            );
        }
        let mut doctor = PtyProcess::start(&["doctor", "--global"], &other_project, &home);
        assert!(doctor.finish().success(), "{}", doctor.output);
        assert!(
            doctor
                .output
                .contains(&format!("Decision Browser {}", env!("CARGO_PKG_VERSION")))
        );
        assert!(doctor.output.contains("Installation      user"));
        assert!(doctor.output.contains("(verified)"));
        assert!(!doctor.output.trim_start().starts_with('{'));
        assert_eq!(
            initial_status["clients"]["codex"]["registration_matches"],
            true
        );
        assert_eq!(
            initial_status["clients"]["claude"]["registration_matches"],
            true
        );

        let upgraded = parse_report(run_redirected(
            &["upgrade", "both", "--global"],
            &other_project,
            &home,
        ));
        assert_eq!(upgraded["status"], "clear");
        let upgraded_codex =
            toml::from_str::<toml::Value>(&fs::read_to_string(&codex_config).unwrap()).unwrap();
        let upgraded_binary = PathBuf::from(
            upgraded_codex["mcp_servers"]["decision_browser"]["command"]
                .as_str()
                .unwrap(),
        );
        assert_ne!(upgraded_binary, original_binary);
        assert!(upgraded_binary.is_file());
        assert!(original_binary.is_file());

        let upgraded_status = parse_report(run_redirected(
            &["install-status", "--global", "--json"],
            &other_project,
            &home,
        ));
        assert_eq!(upgraded_status["status"], "clear");
        assert_eq!(
            upgraded_status["clients"]["codex"]["registration_matches"],
            true
        );
        assert_eq!(
            upgraded_status["clients"]["claude"]["registration_matches"],
            true
        );

        let uninstalled = parse_report(run_redirected(
            &["uninstall", "both", "--global"],
            &other_project,
            &home,
        ));
        assert_eq!(uninstalled["status"], "clear");
        let final_codex =
            toml::from_str::<toml::Value>(&fs::read_to_string(&codex_config).unwrap()).unwrap();
        assert_eq!(final_codex["model"].as_str(), Some("preserved-model"));
        assert!(
            final_codex
                .get("mcp_servers")
                .and_then(|servers| servers.get("decision_browser"))
                .is_none()
        );
        let final_claude: Value =
            serde_json::from_slice(&fs::read(&claude_config).unwrap()).unwrap();
        assert_eq!(final_claude["user"], true);
        assert_eq!(
            final_claude["mcpServers"]["other"]["command"],
            "preserved-server"
        );
        assert!(final_claude["mcpServers"].get("decision_browser").is_none());
        assert!(
            !home
                .join(".agents/skills/decision-browser/SKILL.md")
                .exists()
        );
        assert!(
            !home
                .join(".claude/skills/decision-browser/SKILL.md")
                .exists()
        );
        assert_eq!(
            fs::read_to_string(&codex_sibling_skill).unwrap(),
            "preserved codex skill"
        );
        assert_eq!(
            fs::read_to_string(&claude_sibling_skill).unwrap(),
            "preserved claude skill"
        );
        assert_eq!(fs::read_dir(&launch).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&other_project).unwrap().count(), 0);
    }

    #[test]
    fn json_flag_and_redirected_output_remain_machine_readable() {
        let root = TempDirectory::new("wizard output");
        let home = root.path().join("temporary home");
        fs::create_dir(&home).unwrap();

        let explicit_json_project = root.path().join("json project with spaces");
        fs::create_dir(&explicit_json_project).unwrap();
        let mut explicit_json = PtyProcess::start(
            &[
                "install",
                "codex",
                "--json",
                "--project",
                explicit_json_project.to_str().unwrap(),
            ],
            root.path(),
            &home,
        );
        let status = explicit_json.finish();
        assert!(status.success(), "CLI failed: {}", explicit_json.output);
        let report: Value =
            serde_json::from_str(explicit_json.output.trim()).unwrap_or_else(|error| {
                panic!("invalid JSON output ({error}):\n{}", explicit_json.output)
            });
        assert_eq!(report["status"], "clear");
        assert_eq!(report["clients"]["codex"]["registration_matches"], true);

        let redirected_project = root.path().join("redirected project with spaces");
        fs::create_dir(&redirected_project).unwrap();
        let output = run_redirected(
            &[
                "install",
                "codex",
                "--project",
                redirected_project.to_str().unwrap(),
            ],
            root.path(),
            &home,
        );
        let report = parse_report(output);
        assert_eq!(report["status"], "clear");
        assert_eq!(report["clients"]["codex"]["registration_matches"], true);
    }
}
