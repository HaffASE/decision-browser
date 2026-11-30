#[cfg(unix)]
mod unix {
    use serde_json::Value;
    use std::fs;
    use std::io::{self, Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, ExitStatus, Stdio};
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

        fn echo_is_disabled(&self) -> bool {
            // SAFETY: tcgetattr fills the provided structure for this open PTY.
            let mut attributes = unsafe { std::mem::zeroed::<libc::termios>() };
            // SAFETY: `slave` is an open terminal descriptor and attributes is writable.
            if unsafe { libc::tcgetattr(self.slave.as_raw_fd(), &mut attributes) } != 0 {
                return false;
            }
            attributes.c_lflag & libc::ECHO == 0
        }

        fn assert_echo_disabled(&self) {
            assert!(
                self.echo_is_disabled(),
                "terminal echo was enabled at the hidden key prompt; output was:\n{}",
                self.output
            );
        }

        fn finish(&mut self) -> ExitStatus {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                self.read_ready(Duration::from_millis(50));
                if let Some(status) = self.child.try_wait().unwrap() {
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

    #[test]
    fn setup_saves_hidden_key_and_installs_in_the_selected_spaced_project() {
        let root = TempDirectory::new("wizard happy");
        let home = root.path().join("temporary home");
        let project = root.path().join("selected project with spaces");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&project).unwrap();

        let mut process = PtyProcess::start(&["setup"], root.path(), &home);
        process.wait_for("Project directory [");
        process.send_line(project.to_str().unwrap());
        process.wait_for("Client [1] > ");
        process.send_line("1");
        process.wait_for("Provider [openai] > ");
        process.send_line("1");
        process.wait_for("Credentials [2] > ");
        process.send_line("1");
        process.wait_for("API key (hidden; empty to keep existing credentials) > ");
        process.assert_echo_disabled();
        process.send_line(KEY);
        process.wait_for("Review installation");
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
        let output = Command::new(env!("CARGO_BIN_EXE_decision-browser"))
            .args([
                "install",
                "codex",
                "--project",
                redirected_project.to_str().unwrap(),
            ])
            .current_dir(root.path())
            .env_clear()
            .env("HOME", &home)
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["status"], "clear");
        assert_eq!(report["clients"]["codex"]["registration_matches"], true);
    }
}
