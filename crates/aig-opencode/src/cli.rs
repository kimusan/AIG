//! Which `opencode` binary to shell out to.
//!
//! Two candidate sources, in priority order:
//!
//! - the CLI bundled with the opencode Desktop app (`%LOCALAPPDATA%\
//!   Programs\ai.opencode.desktop\resources\opencode-cli.exe` — a
//!   common install shape on Windows, where the desktop ships a current
//!   CLI while the one on PATH is stale),
//! - the `opencode` on PATH.
//!
//! opencode V2 rewrote the service API AIG speaks (paged messages,
//! forms, `service` subcommands); 1.x CLIs cannot serve any of it, so
//! every candidate is version-probed and only a 2.x-or-newer binary is
//! used. Among usable candidates the newest version wins — ties keep
//! the earlier entry, so the desktop bundle outranks an equally new
//! PATH install. A found-but-too-old CLI is reported as [`CliResolution
//! ::TooOld`] (a distinct, actionable error) rather than silently
//! ignored.
//!
//! Everything here is lenient by design: a candidate whose version
//! can't be read is assumed current (a format change must not lock
//! users out), and a candidate that won't run at all is skipped.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Minimum CLI major version: the V2 service API (sessions, paged
/// messages, forms, `service` subcommands).
const MIN_MAJOR: u64 = 2;

/// Ceiling for one `--version` probe (normally instant; a wedged CLI
/// must not stall the first API call that triggers resolution).
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// The outcome of CLI discovery. Resolved once per process (the
/// probes shell out twice at most) and cached by [`crate::client`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliResolution {
    /// A usable binary (2.x+), and the path to run it.
    Usable(PathBuf),
    /// A binary was found but every one is older than the V2 API; the
    /// newest version string found, for the error message.
    TooOld { version: String },
    /// Nothing runnable at all (no PATH CLI, no desktop bundle).
    Missing,
}

/// The desktop-app bundle path, if that file exists. `LOCALAPPDATA` is
/// only set on Windows, so this is naturally `None` elsewhere — no
/// platform-specific code needed.
pub fn desktop_bundle() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let path = PathBuf::from(local)
        .join("Programs")
        .join("ai.opencode.desktop")
        .join("resources")
        .join("opencode-cli.exe");
    path.is_file().then_some(path)
}

/// Discovery candidates in priority order (desktop bundle first).
pub fn candidates() -> Vec<PathBuf> {
    let mut found = Vec::new();
    if let Some(bundle) = desktop_bundle() {
        found.push(bundle);
    }
    found.push(PathBuf::from("opencode"));
    found
}

/// Run `--version` on a candidate and classify it:
///
/// - `Some(version)` — a dotted version was printed (any exit code:
///   some CLIs are sloppy about `--version`'s exit status);
/// - `Some("")` — the binary *ran* (or the probe timed out — a cold
///   start can be slow, e.g. Windows scanning the exe) but printed
///   nothing parseable: an unknown version is assumed current, so a
///   probe glitch can never demote a working CLI (the empty string
///   ranks as 0.0.0 in [`pick`], which treats it as usable);
/// - `None` — the candidate is not runnable at all (spawn error, or a
///   failing `--version` with no version anywhere in the output).
fn probe_version(program: &Path, timeout: Duration) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        // Same reason as every other spawn: no console-window flash.
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().ok()?;
    // Drain both pipes on their own threads before waiting, like
    // client::run — a chatty CLI must not block on a full pipe.
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(p) = stdout.as_mut() {
            let _ = p.read_to_string(&mut s);
        }
        s
    });
    let err_handle = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(p) = stderr.as_mut() {
            let _ = p.read_to_string(&mut s);
        }
        s
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => return None,
        }
    };
    let out = out_handle.join().unwrap_or_default();
    let err = err_handle.join().unwrap_or_default();
    match status {
        // Timed out: slow, not broken — a cold start must not
        // disqualify a current CLI (that would let a stale PATH
        // install win).
        None => Some(String::new()),
        Some(status) => match parse_version(&format!("{out} {err}")) {
            Some(v) => Some(v.to_string()),
            // Ran cleanly but said something unparseable — assumed
            // current. A FAILING --version with no version anywhere
            // in the output means the binary is broken: skip it.
            None if status.success() => Some(String::new()),
            None => None,
        },
    }
}

/// The first dotted version number in a `--version` output
/// (`opencode v2.3.0` → `2.3.0`, `opencode 1.9.15 …` → `1.9.15`).
pub fn parse_version(output: &str) -> Option<&str> {
    let b = output.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit()
            && b.get(i + 1) == Some(&b'.')
            && b.get(i + 2).is_some_and(u8::is_ascii_digit)
        {
            let start = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if b.get(i) == Some(&b'.') {
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            // Optional patch segment (`1.9` alone is still a version).
            if b.get(i) == Some(&b'.') && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            return Some(&output[start..i]);
        }
        i += 1;
    }
    None
}

/// Version as comparable parts (`1.9.15` → `(1, 9, 15)`); missing
/// parts count as 0.
fn version_rank(version: &str) -> (u64, u64, u64) {
    let mut parts = version.split('.');
    let major = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    (major, minor, patch)
}

/// Can this version serve the V2 API? An unknown version (the empty
/// string — the binary ran or the probe timed out but printed nothing
/// parseable) is assumed current: a probe glitch must not lock users
/// out or demote a working CLI.
fn is_usable(version: &str) -> bool {
    let major = version_rank(version).0;
    major >= MIN_MAJOR || major == 0
}

/// Decide from probed candidates (path → reported version, `None` for
/// a candidate that didn't run). Pure, so the decision is testable
/// without spawning anything.
pub fn pick(candidates: &[(PathBuf, Option<String>)]) -> CliResolution {
    let mut best: Option<(usize, (u64, u64, u64))> = None;
    let mut newest_found: Option<(u64, u64, u64)> = None;
    let mut newest_str = "";
    for (i, (_path, version)) in candidates.iter().enumerate() {
        let Some(v) = version else {
            continue; // didn't run — not a real candidate
        };
        let rank = version_rank(v);
        if newest_found.is_none_or(|n| rank > n) {
            newest_found = Some(rank);
            newest_str = v;
        }
        if is_usable(v) && best.is_none_or(|(_, b)| rank > b) {
            best = Some((i, rank));
        }
    }
    match best {
        Some((i, _)) => CliResolution::Usable(candidates[i].0.clone()),
        None if newest_found.is_some() => CliResolution::TooOld {
            version: newest_str.to_string(),
        },
        None => CliResolution::Missing,
    }
}

/// Probe the candidates and decide. Runs at most two subprocesses,
/// once per process (the caller caches the result).
pub fn resolve() -> CliResolution {
    let probed: Vec<(PathBuf, Option<String>)> = candidates()
        .into_iter()
        .map(|p| {
            let v = probe_version(&p, PROBE_TIMEOUT);
            (p, v)
        })
        .collect();
    let resolution = pick(&probed);
    let picked_version = match &resolution {
        CliResolution::Usable(path) => probed
            .iter()
            .find(|(p, _)| p == path)
            .and_then(|(_, v)| v.clone())
            // Unknown-version picks ("") have nothing to display.
            .filter(|v| !v.is_empty()),
        _ => None,
    };
    let _ = RESOLVED.set((resolution.clone(), picked_version));
    resolution
}

/// What [`resolve`] decided, with the picked candidate's version —
/// set by the first `resolve()` call in the process.
static RESOLVED: OnceLock<(CliResolution, Option<String>)> = OnceLock::new();

/// The version string of the candidate [`resolve`] picked (`None` for
/// an unknown-version pick, or before resolution ran). Display-only.
pub fn resolved_version() -> Option<String> {
    RESOLVED.get().and_then(|(_, v)| v.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probed(v: &[Option<&str>]) -> Vec<(PathBuf, Option<String>)> {
        v.iter()
            .map(|v| (PathBuf::from("opencode"), v.map(str::to_string)))
            .collect()
    }

    #[test]
    fn version_parsing_reads_real_cli_outputs() {
        assert_eq!(parse_version("opencode v2.3.0"), Some("2.3.0"));
        assert_eq!(
            parse_version("opencode 1.9.15 https://opencode.ai"),
            Some("1.9.15")
        );
        assert_eq!(parse_version("2.0.0-beta.1 (abcdef)"), Some("2.0.0"));
        assert_eq!(parse_version("no digits at all"), None);
        assert_eq!(parse_version("digits 42 but no dot"), None);
    }

    #[test]
    fn usability_requires_v2() {
        assert!(is_usable("2.0.0"));
        assert!(is_usable("2.3.0"));
        assert!(is_usable("10.1.2"));
        assert!(!is_usable("1.9.15"));
        assert!(!is_usable("1.0.0"));
    }

    #[test]
    fn a_stale_path_cli_yields_the_desktop_bundle() {
        // The user's exact shape: desktop 2.x + ancient 1.9.x on PATH.
        let cands = vec![
            (
                PathBuf::from("resources/opencode-cli.exe"),
                Some("2.3.0".into()),
            ),
            (PathBuf::from("opencode"), Some("1.9.15".into())),
        ];
        assert_eq!(
            pick(&cands),
            CliResolution::Usable("resources/opencode-cli.exe".into())
        );
    }

    #[test]
    fn the_newest_usable_candidate_wins_ties_keeping_priority() {
        // PATH newer than the bundle → the newer one is used.
        let cands = vec![
            (PathBuf::from("bundle"), Some("2.3.0".into())),
            (PathBuf::from("opencode"), Some("2.5.1".into())),
        ];
        assert_eq!(pick(&cands), CliResolution::Usable("opencode".into()));
        // Equal versions → earlier candidate (the bundle) wins.
        let cands = vec![
            (PathBuf::from("bundle"), Some("2.3.0".into())),
            (PathBuf::from("opencode"), Some("2.3.0".into())),
        ];
        assert_eq!(pick(&cands), CliResolution::Usable("bundle".into()));
    }

    #[test]
    fn only_old_clis_is_too_old() {
        let cands = probed(&[Some("1.9.15"), Some("1.2.0")]);
        assert_eq!(
            pick(&cands),
            CliResolution::TooOld {
                version: "1.9.15".into()
            }
        );
    }

    #[test]
    fn nothing_runnable_is_missing() {
        assert_eq!(pick(&probed(&[None, None])), CliResolution::Missing);
        assert_eq!(pick(&[]), CliResolution::Missing);
    }

    #[test]
    fn unparseable_versions_stay_usable() {
        // A `--version` format change (or a probe that timed out on a
        // cold start) must not lock users out: a probe that yields a
        // version our gate can't read counts as current.
        let cands = vec![(PathBuf::from("bundle"), Some("x.y.z".into()))];
        assert!(matches!(pick(&cands), CliResolution::Usable(_)));
        // The realistic marker is the empty string (probe_version's
        // "ran but nothing parseable").
        let cands = vec![(PathBuf::from("bundle"), Some(String::new()))];
        assert_eq!(pick(&cands), CliResolution::Usable("bundle".into()));
    }

    #[test]
    fn an_unknown_bundle_beats_a_stale_path_cli() {
        // The Windows cold-start case: the desktop bundle's probe
        // timed out (unknown), PATH reports 1.9.15. The bundle must
        // still win — treating the timeout as "not a candidate" is
        // what let the stale PATH install take over.
        let cands = vec![
            (PathBuf::from("bundle"), Some(String::new())),
            (PathBuf::from("opencode"), Some("1.9.15".into())),
        ];
        assert_eq!(pick(&cands), CliResolution::Usable("bundle".into()));
    }

    #[test]
    fn an_unknown_candidate_loses_to_a_real_v2() {
        let cands = vec![
            (PathBuf::from("bundle"), Some(String::new())),
            (PathBuf::from("opencode"), Some("2.3.0".into())),
        ];
        assert_eq!(pick(&cands), CliResolution::Usable("opencode".into()));
        // Two unknowns keep priority order (the bundle first).
        let cands = vec![
            (PathBuf::from("bundle"), Some(String::new())),
            (PathBuf::from("opencode"), Some(String::new())),
        ];
        assert_eq!(pick(&cands), CliResolution::Usable("bundle".into()));
    }

    #[test]
    fn desktop_bundle_follows_localappdata() {
        // Cross-platform by construction: LOCALAPPDATA is a Windows
        // variable, unset here. A temp dir proves the path is honored
        // when it *is* set (the file must exist to count).
        let tmp = std::env::temp_dir().join(format!("aig-cli-test-{}", std::process::id()));
        let resources = tmp.join("Programs/ai.opencode.desktop/resources");
        std::fs::create_dir_all(&resources).unwrap();
        std::fs::write(resources.join("opencode-cli.exe"), b"stub").unwrap();
        // SAFETY: single-threaded test; restored below.
        unsafe { std::env::set_var("LOCALAPPDATA", &tmp) };
        let found = desktop_bundle();
        unsafe { std::env::remove_var("LOCALAPPDATA") };
        std::fs::remove_dir_all(&tmp).unwrap();
        assert_eq!(
            found,
            Some(resources.join("opencode-cli.exe")),
            "the desktop bundle is found via LOCALAPPDATA"
        );
    }
}
