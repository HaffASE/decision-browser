use super::{Result, checked, configuration_path, skill_path};
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    Project,
    User,
}

const USER_KEYS: [&str; 4] = [
    "user/codex-config",
    "user/claude-config",
    "user/codex-skill",
    "user/claude-skill",
];

pub(super) struct Location {
    pub(super) root: PathBuf,
    pub(super) scope: Scope,
    user_targets: Option<[PathBuf; 4]>,
}

impl Location {
    pub(super) fn project(root: PathBuf) -> Self {
        Self {
            root,
            scope: Scope::Project,
            user_targets: None,
        }
    }

    pub(super) fn user() -> Result<Self> {
        let home = std::env::var_os("HOME").ok_or("HOME is unavailable")?;
        Self::user_at(
            Path::new(&home),
            std::env::var_os("CODEX_HOME").as_deref().map(Path::new),
            std::env::var_os("CLAUDE_CONFIG_DIR")
                .as_deref()
                .map(Path::new),
        )
    }

    #[cfg(test)]
    pub(super) fn user_for(
        home: PathBuf,
        codex_home: Option<PathBuf>,
        claude_home: Option<PathBuf>,
    ) -> Result<Self> {
        Self::user_at(&home, codex_home.as_deref(), claude_home.as_deref())
    }

    fn user_at(home: &Path, codex_home: Option<&Path>, claude_home: Option<&Path>) -> Result<Self> {
        check_absolute(home, true)?;
        let root = home.canonicalize()?;
        let codex_home = codex_home
            .map(Path::to_path_buf)
            .unwrap_or_else(|| root.join(".codex"));
        let claude_config = claude_home
            .map(|directory| directory.join(".claude.json"))
            .unwrap_or_else(|| root.join(".claude.json"));
        let claude_home = claude_home
            .map(Path::to_path_buf)
            .unwrap_or_else(|| root.join(".claude"));
        let user_targets = [
            codex_home.join("config.toml"),
            claude_config,
            root.join(".agents/skills/decision-browser/SKILL.md"),
            claude_home.join("skills/decision-browser/SKILL.md"),
        ];
        Ok(Self {
            root,
            scope: Scope::User,
            user_targets: Some(user_targets),
        })
    }

    pub(super) fn config_key(&self, client: &str) -> &'static str {
        match (self.scope, client) {
            (Scope::User, "codex") => USER_KEYS[0],
            (Scope::User, _) => USER_KEYS[1],
            (Scope::Project, _) => configuration_path(client),
        }
    }

    pub(super) fn skill_key(&self, client: &str) -> &'static str {
        match (self.scope, client) {
            (Scope::User, "codex") => USER_KEYS[2],
            (Scope::User, _) => USER_KEYS[3],
            (Scope::Project, _) => skill_path(client),
        }
    }

    pub(super) fn target(&self, key: &str) -> Result<PathBuf> {
        if key.starts_with("user/") {
            let index = USER_KEYS
                .iter()
                .position(|candidate| *candidate == key)
                .ok_or("unknown user installation target")?;
            let targets = self
                .user_targets
                .as_ref()
                .ok_or("user target in a project installation")?;
            let path = &targets[index];
            check_absolute(path, false)?;
            return Ok(path.clone());
        }
        checked(&self.root, key)
    }
}

fn check_absolute(path: &Path, directory: bool) -> Result<()> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return Err("user installation paths must be absolute without parent traversal".into());
    }
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    // macOS exposes these system directories through fixed aliases.
                    #[cfg(target_os = "macos")]
                    if matches!(ancestor.to_str(), Some("/tmp" | "/var"))
                        && ancestor.canonicalize().is_ok_and(|target| {
                            target
                                == Path::new("/private").join(ancestor.strip_prefix("/").unwrap())
                        })
                    {
                        continue;
                    }
                    return Err("symlink in user installation destination".into());
                }
                if ancestor != path || directory {
                    if !metadata.is_dir() {
                        return Err("user configuration directory is not a directory".into());
                    }
                } else if !metadata.is_file() {
                    return Err("user installation target is not a regular file".into());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("user-location-{}", super::super::nonce().unwrap()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn user_paths_are_distinct_and_resolution_is_read_only() -> Result<()> {
        let home = Fixture::new();
        let location = Location::user_for(home.0.clone(), None, None)?;
        assert_eq!(location.scope, Scope::User);
        for (client, config, skill) in [
            (
                "codex",
                ".codex/config.toml",
                ".agents/skills/decision-browser/SKILL.md",
            ),
            (
                "claude",
                ".claude.json",
                ".claude/skills/decision-browser/SKILL.md",
            ),
        ] {
            assert_eq!(
                location.target(location.config_key(client))?,
                home.0.join(config)
            );
            assert_eq!(
                location.target(location.skill_key(client))?,
                home.0.join(skill)
            );
        }
        assert_eq!(fs::read_dir(&home.0)?.count(), 0);
        assert!(location.target("user/unexpected").is_err());
        assert!(location.target("../outside").is_err());
        Ok(())
    }

    #[test]
    fn project_paths_keep_existing_behavior_and_reject_user_keys() -> Result<()> {
        let project = Fixture::new();
        let location = Location::project(project.0.clone());
        assert_eq!(location.scope, Scope::Project);
        assert_eq!(
            location.target(location.config_key("claude"))?,
            project.0.join(".mcp.json")
        );
        assert_eq!(
            location.target(location.skill_key("codex"))?,
            project.0.join(".agents/skills/decision-browser/SKILL.md")
        );
        assert!(location.target(USER_KEYS[0]).is_err());
        Ok(())
    }

    #[test]
    fn custom_client_directories_are_pinned_without_creating_them() -> Result<()> {
        let home = Fixture::new();
        let external = Fixture::new();
        let codex = external.0.join("custom codex");
        let claude = external.0.join("custom claude");
        let location = Location::user_at(&home.0, Some(&codex), Some(&claude))?;
        assert_eq!(location.target(USER_KEYS[0])?, codex.join("config.toml"));
        assert_eq!(location.target(USER_KEYS[1])?, claude.join(".claude.json"));
        assert_eq!(
            location.target(USER_KEYS[2])?,
            home.0.join(".agents/skills/decision-browser/SKILL.md")
        );
        assert_eq!(
            location.target(USER_KEYS[3])?,
            claude.join("skills/decision-browser/SKILL.md")
        );
        assert_eq!(fs::read_dir(&external.0)?.count(), 0);
        let relative = Location::user_at(&home.0, Some(Path::new("relative")), None)?;
        assert!(relative.target(USER_KEYS[0]).is_err());
        assert!(relative.target(USER_KEYS[1]).is_ok());
        let traversal = Location::user_at(&home.0, Some(&external.0.join("child/../other")), None)?;
        assert!(traversal.target(USER_KEYS[0]).is_err());
        Ok(())
    }

    #[test]
    fn explicit_default_claude_directory_keeps_the_cli_override_semantics() -> Result<()> {
        let home = Fixture::new();
        let directory = home.0.join(".claude");
        let location = Location::user_at(&home.0, None, Some(&directory))?;
        assert_eq!(
            location.target(USER_KEYS[1])?,
            directory.join(".claude.json")
        );
        assert_eq!(fs::read_dir(&home.0)?.count(), 0);
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_system_tmp_alias_is_canonicalized_for_the_home_root() -> Result<()> {
        let home = Fixture(
            Path::new("/private/tmp").join(format!("user-location-{}", super::super::nonce()?)),
        );
        fs::create_dir(&home.0)?;
        let alias = Path::new("/tmp").join(home.0.file_name().unwrap());
        let location = Location::user_at(&alias, None, None)?;
        assert_eq!(location.root, home.0);
        assert_eq!(
            location.target(USER_KEYS[0])?,
            home.0.join(".codex/config.toml")
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn linked_paths_and_changed_destinations_are_rejected() -> Result<()> {
        let home = Fixture::new();
        let external = Fixture::new();
        let location = Location::user_at(&home.0, None, None)?;
        std::os::unix::fs::symlink(&external.0, home.0.join(".codex"))?;
        assert!(location.target(USER_KEYS[0]).is_err());
        assert!(
            Location::user_at(&home.0, None, None)?
                .target(USER_KEYS[0])
                .is_err()
        );
        assert!(location.target(USER_KEYS[1]).is_ok());
        let linked_home = external.0.join("linked home");
        std::os::unix::fs::symlink(&home.0, &linked_home)?;
        assert!(Location::user_at(&linked_home, None, None).is_err());
        Ok(())
    }
}
