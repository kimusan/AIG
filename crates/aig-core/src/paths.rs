//! Platform paths for claude-cli data.
//!
//! claude-cli stores everything under `~/.claude` (user scope) and
//! `<project>/.claude` (project scope), plus a global state file `~/.claude.json`.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct ClaudePaths {
    /// `~/.claude`
    pub user_dir: PathBuf,
    /// `~/.claude.json` (global state: projects, mcpServers, history)
    pub state_file: PathBuf,
    /// `~/.claude/projects` (session transcripts)
    pub projects_dir: PathBuf,
    /// `~/.claude/plugins`
    pub plugins_dir: PathBuf,
}

impl Default for ClaudePaths {
    fn default() -> Self {
        Self::detect()
    }
}

impl ClaudePaths {
    /// Locate claude-cli paths using the platform home directory.
    pub fn detect() -> Self {
        let home = directories::UserDirs::new()
            .map(|d| d.home_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        Self::with_home(home)
    }

    /// Build paths from an explicit home directory (testable).
    pub fn with_home(home: impl AsRef<Path>) -> Self {
        let home = home.as_ref();
        let user_dir = home.join(".claude");
        Self {
            state_file: home.join(".claude.json"),
            projects_dir: user_dir.join("projects"),
            plugins_dir: user_dir.join("plugins"),
            user_dir,
        }
    }

    pub fn user_settings(&self) -> PathBuf {
        self.user_dir.join("settings.json")
    }

    pub fn skills_dir(&self) -> PathBuf {
        self.user_dir.join("skills")
    }

    pub fn commands_dir(&self) -> PathBuf {
        self.user_dir.join("commands")
    }

    pub fn agents_dir(&self) -> PathBuf {
        self.user_dir.join("agents")
    }
}

/// Decode a `~/.claude/projects` directory name into a plausible project path.
///
/// claude-cli encodes the session's cwd by replacing path separators (and some
/// special characters) with `-`. On POSIX `/home/user/my-project` becomes
/// `-home-user-my-project`; on Windows `C:\Users\u\proj` becomes `C--Users-u-proj`.
///
/// Decoding is **ambiguous** (a literal `-` in a directory name is
/// indistinguishable from a separator), so treat the result as a display hint
/// only: the authoritative project path is the `cwd` field inside the session
/// JSONL itself (see [`crate::sessions`]).
pub fn decode_project_dir(dir_name: &str) -> Option<PathBuf> {
    let (prefix, rest) = if let Some(r) = dir_name.strip_prefix('-') {
        ("/", r)
    } else if dir_name.len() >= 4
        && dir_name.as_bytes()[1] == b'-'
        && dir_name.as_bytes()[2] == b'-'
    {
        // Windows drive form: "C--Users-..." decodes to "C:\Users\..."
        let drive = &dir_name[..1];
        let rest = &dir_name[3..];
        return Some(PathBuf::from(format!(
            "{drive}:\\{}",
            rest.replace('-', "\\")
        )));
    } else {
        return None;
    };
    if rest.is_empty() {
        return None;
    }
    let joined = rest.replace('-', "/");
    Some(PathBuf::from(format!("{prefix}{joined}")))
}

/// Encode a project path the way claude-cli does (used only for tests /
/// round-trip checks; the GUI never writes session directories).
pub fn encode_project_dir(path: &Path) -> String {
    path.to_string_lossy().replace(['/', '\\', ':'], "-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_roundtrip() {
        let p = Path::new("/home/kschulz/StudioProjects/AIG");
        let enc = encode_project_dir(p);
        assert_eq!(enc, "-home-kschulz-StudioProjects-AIG");
        assert_eq!(decode_project_dir(&enc).unwrap(), p);
    }

    #[test]
    fn windows_roundtrip() {
        let enc = encode_project_dir(Path::new("C:\\Users\\kschulz\\proj"));
        assert_eq!(enc, "C--Users-kschulz-proj");
        let dec = decode_project_dir(&enc).unwrap();
        assert!(dec.to_string_lossy().starts_with("C:"));
        assert!(dec.to_string_lossy().contains("kschulz"));
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode_project_dir("").is_none());
        assert!(decode_project_dir("x").is_none());
    }
}
