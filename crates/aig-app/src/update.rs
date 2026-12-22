//! Opt-in update checker (roadmap 31): compares the installed claude CLI
//! against the latest npm release, the installed opencode CLI against the
//! upstream GitHub releases, and AIG itself against its own GitHub
//! releases. Privacy-respecting by construction: off by default, and a
//! check is one plain HTTPS GET per source — no version or usage data is
//! sent anywhere, no telemetry of any kind.
//!
//! Fetching goes through the system's own tools (curl on Unix,
//! PowerShell's Invoke-WebRequest on Windows) on a helper thread with a
//! hard deadline, so a hung network can never hang the UI and the binary
//! carries no HTTP/TLS stack.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// One checked source.
#[derive(Debug, Clone, PartialEq)]
pub enum SourceStatus {
    /// Latest ≤ installed.
    UpToDate,
    /// A newer version exists.
    Available { latest: String },
    /// The check itself failed (offline, bad URL, unparseable body).
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourceReport {
    pub current: String,
    pub status: SourceStatus,
}

/// The result of one update check run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UpdateReport {
    /// None = claude was not found (or the check was disabled).
    pub claude: Option<SourceReport>,
    /// None = opencode was not found (or the check was disabled).
    pub oc: Option<SourceReport>,
    /// None = no AIG release URL (tests pass "" to stay offline).
    pub aig: Option<SourceReport>,
}

impl UpdateReport {
    /// True when any checked source has a newer version.
    pub fn any_available(&self) -> bool {
        [self.claude.as_ref(), self.oc.as_ref(), self.aig.as_ref()]
            .into_iter()
            .flatten()
            .any(|r| matches!(r.status, SourceStatus::Available { .. }))
    }
}

/// npm registry endpoint for the claude CLI's latest release.
const CLAUDE_LATEST_URL: &str = "https://registry.npmjs.org/@anthropic-ai/claude-code/latest";

/// GitHub releases for the opencode CLI. The `tag_name` field is the
/// latest version (v-prefixed).
const OC_LATEST_URL: &str = "https://api.github.com/repos/anomalyco/opencode/releases/latest";

/// GitHub releases for AIG itself — the releases this repository
/// publishes, checked instead of a manually configured URL (field
/// report: "AIG is on github so it should be possible to use the
/// github release system"). `pub` for the app layer to hand to
/// [`check`]; tests pass "" to stay offline.
pub const AIG_LATEST_URL: &str = "https://api.github.com/repos/kimusan/AIG/releases/latest";

/// Run a full check on the calling (background) thread. Blocking and
/// bounded — every fetch has a hard timeout. `aig_url` is a parameter
/// only so tests can disable that source; the app always passes
/// [`AIG_LATEST_URL`].
pub fn check(
    claude_current: Option<&str>,
    oc_current: Option<&str>,
    aig_url: &str,
) -> UpdateReport {
    let claude = claude_current.map(|current| {
        let current = version_token(current);
        let status = match fetch_latest(CLAUDE_LATEST_URL) {
            Ok(latest) => {
                let latest = version_token(&latest);
                if is_newer(&latest, &current) {
                    SourceStatus::Available { latest }
                } else {
                    SourceStatus::UpToDate
                }
            }
            Err(e) => SourceStatus::Failed(e),
        };
        SourceReport { current, status }
    });
    let oc = oc_current.map(|current| {
        let current = version_token(current);
        let status = match fetch_latest(OC_LATEST_URL) {
            Ok(latest) => {
                let latest = latest.trim_start_matches(['v', 'V']).to_string();
                if is_newer(&latest, &current) {
                    SourceStatus::Available { latest }
                } else {
                    SourceStatus::UpToDate
                }
            }
            Err(e) => SourceStatus::Failed(e),
        };
        SourceReport { current, status }
    });
    let aig = if aig_url.trim().is_empty() {
        None
    } else {
        let current = env!("CARGO_PKG_VERSION").to_string();
        let status = match fetch_latest(aig_url.trim()) {
            Ok(latest) => {
                let latest = latest.trim_start_matches(['v', 'V']).to_string();
                if is_newer(&latest, &current) {
                    SourceStatus::Available { latest }
                } else {
                    SourceStatus::UpToDate
                }
            }
            Err(e) => SourceStatus::Failed(e),
        };
        Some(SourceReport { current, status })
    };
    UpdateReport { claude, oc, aig }
}

/// GET `url` and return the latest-version string it advertises. Accepts
/// either a JSON body with a `version` field (npm registry) or a
/// `tag_name` field (GitHub's releases/latest API).
fn fetch_latest(url: &str) -> Result<String, String> {
    let body = http_get(url)?;
    let v =
        serde_json::from_str::<serde_json::Value>(&body).map_err(|e| format!("not JSON: {e}"))?;
    for key in ["version", "tag_name"] {
        if let Some(s) = v.get(key).and_then(|k| k.as_str()) {
            return Ok(s.to_string());
        }
    }
    Err("no version or tag_name field".into())
}

/// One bounded HTTPS GET via the system's own tooling. The process is
/// reaped on a helper thread and the caller side enforces the deadline,
/// so even a wedged network call returns within `timeout`.
fn http_get(url: &str) -> Result<String, String> {
    let timeout = std::time::Duration::from_secs(8);
    let mut cmd = if cfg!(windows) {
        // PowerShell: single quotes are escaped by doubling.
        let ps_url = url.replace('\'', "''");
        let mut c = std::process::Command::new("powershell");
        c.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!("(Invoke-WebRequest -UseBasicParsing -TimeoutSec 8 -Uri '{ps_url}').Content"),
        ]);
        c
    } else {
        let mut c = std::process::Command::new("curl");
        c.args(["-fsSL", "--max-time", "8", url]);
        c
    };
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    // Windows: no console flash for the update probe.
    crate::app::no_window(&mut cmd);
    let spawned = cmd
        .spawn()
        .map_err(|e| format!("cannot spawn {} builder: {e}", fetcher_name()));
    let child = spawned?;
    // Reap on a helper thread; enforce the deadline on this side.
    let done = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.0.send(child.wait_with_output());
    });
    match done.1.recv_timeout(timeout) {
        Ok(Ok(out)) if out.status.success() => {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        }
        Ok(Ok(out)) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            Err(format!(
                "HTTP error; stderr: {}",
                stderr.trim().chars().take(200).collect::<String>()
            ))
        }
        Ok(Err(e)) => Err(format!("wait: {e}")),
        Err(_) => Err("timed out".into()),
    }
}

fn fetcher_name() -> &'static str {
    if cfg!(windows) {
        "powershell"
    } else {
        "curl"
    }
}

/// First whitespace-separated token of a version string — `claude
/// --version` prints "2.1.332 (Claude Code)" and only the first token is
/// the number.
fn version_token(v: &str) -> String {
    v.split_whitespace().next().unwrap_or("").to_string()
}

/// True when `latest` is strictly newer than `current`. Dot-separated
/// numeric segments compared numerically (so 2.10 > 2.9); non-numeric
/// segments fall back to lexicographic; a longer tail wins on ties
/// (2.1.1 > 2.1).
pub fn is_newer(latest: &str, current: &str) -> bool {
    let split = |s: &str| {
        s.trim_start_matches(['v', 'V'])
            .split('.')
            .map(|seg| match seg.parse::<u64>() {
                Ok(n) => (n, String::new()),
                Err(_) => (0, seg.to_string()),
            })
            .collect::<Vec<_>>()
    };
    let (l, c) = (split(latest), split(current));
    for i in 0..l.len().max(c.len()) {
        let empty = (0, String::new());
        let a = l.get(i).unwrap_or(&empty);
        let b = c.get(i).unwrap_or(&empty);
        match a.0.cmp(&b.0) {
            std::cmp::Ordering::Less => return false,
            std::cmp::Ordering::Greater => return true,
            std::cmp::Ordering::Equal => {}
        }
        match a.1.cmp(&b.1) {
            std::cmp::Ordering::Less => return false,
            std::cmp::Ordering::Greater => return true,
            std::cmp::Ordering::Equal => {}
        }
    }
    // Every comparable segment equal: a longer version is newer
    // (2.1.1 vs 2.1), but identical strings are not.
    l.len() > c.len()
}

// ---------------------------------------------------------------------------
// Result handoff to the UI thread
// ---------------------------------------------------------------------------

static REPORT: Mutex<Option<UpdateReport>> = Mutex::new(None);
static SET: AtomicBool = AtomicBool::new(false);

/// Publish a finished report (background thread).
pub fn set_report(r: UpdateReport) {
    if let Ok(mut g) = REPORT.lock() {
        *g = Some(r);
        SET.store(true, Ordering::Release);
    }
}

/// Take the finished report, if one is waiting (UI thread, once).
pub fn take_report() -> Option<UpdateReport> {
    if !SET.load(Ordering::Acquire) {
        return None;
    }
    if let Ok(mut g) = REPORT.lock() {
        SET.store(false, Ordering::Release);
        return g.take();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare_numbers_and_lex() {
        assert!(is_newer("2.2.0", "2.1.332"));
        assert!(is_newer("2.10.0", "2.9.9"), "numeric, not lexicographic");
        assert!(is_newer("v1.3", "1.2.9"), "v-prefix and shorter current");
        assert!(is_newer("2.1.1", "2.1"), "extra segment is newer");
        assert!(!is_newer("2.1.0", "2.1.0"), "identical is not newer");
        assert!(!is_newer("2.1", "2.1.1"), "downgrade is not newer");
        assert!(!is_newer("", ""), "empty is not newer than empty");
        // Non-numeric suffixes fall back to lexicographic comparison.
        assert!(is_newer("1.2.0-beta.2", "1.2.0-beta.1"));
        assert!(!is_newer("1.2.0-alpha", "1.2.0-beta"));
    }

    #[test]
    fn version_token_strips_suffix() {
        assert_eq!(version_token("2.1.332 (Claude Code)"), "2.1.332");
        assert_eq!(version_token("  9.9  "), "9.9");
        assert_eq!(version_token(""), "");
    }

    /// The two accepted response shapes parse: npm's `version` field and
    /// GitHub's `tag_name` (v-prefix stripped by the caller).
    #[test]
    fn parse_latest_from_json_shapes() {
        let npm = r#"{"name":"@anthropic-ai/claude-code","version":"2.2.0"}"#;
        assert_eq!(fetch_latest_from(npm).unwrap(), "2.2.0");
        let gh = r#"{"tag_name":"v0.3.1","assets":[]}"#;
        assert_eq!(fetch_latest_from(gh).unwrap(), "v0.3.1");
        assert!(fetch_latest_from("{}").is_err());
        assert!(fetch_latest_from("not json").is_err());
        assert!(fetch_latest_from(r#"{"name":"x"}"#).is_err());
    }

    /// Pure core of [`fetch_latest`] for tests (no network).
    fn fetch_latest_from(body: &str) -> Result<String, String> {
        let v = serde_json::from_str::<serde_json::Value>(body)
            .map_err(|e| format!("not JSON: {e}"))?;
        for key in ["version", "tag_name"] {
            if let Some(s) = v.get(key).and_then(|k| k.as_str()) {
                return Ok(s.to_string());
            }
        }
        Err("no version or tag_name field".into())
    }

    /// The check() plumbing against a live-looking report — no network:
    /// with no claude, no opencode and no AIG URL the report is empty,
    /// and the AIG URL is only consulted when non-empty.
    #[test]
    fn check_skips_disabled_sources() {
        let r = check(None, None, "");
        assert_eq!(r, UpdateReport::default());
        assert!(!r.any_available());

        let r = check(None, None, "   ");
        assert_eq!(r, UpdateReport::default(), "blank URL = skipped");
    }

    /// every source counts: an update available from opencode alone
    /// (or AIG alone) raises the headline, same as claude alone — the
    /// backends are equals in the checker too.
    #[test]
    fn any_available_counts_every_source() {
        let mk = |status| SourceReport {
            current: "1.0.0".into(),
            status,
        };
        let r = UpdateReport {
            oc: Some(mk(SourceStatus::Available {
                latest: "2.6.6".into(),
            })),
            ..Default::default()
        };
        assert!(r.any_available(), "opencode alone raises the headline");
        let r = UpdateReport {
            aig: Some(mk(SourceStatus::Available {
                latest: "9.9.9".into(),
            })),
            ..Default::default()
        };
        assert!(r.any_available(), "AIG alone raises the headline");
        let r = UpdateReport {
            claude: Some(mk(SourceStatus::UpToDate)),
            oc: Some(mk(SourceStatus::Failed("offline".into()))),
            ..Default::default()
        };
        assert!(
            !r.any_available(),
            "up-to-date and failed are not available"
        );
    }

    #[test]
    fn report_handoff_take_once() {
        set_report(UpdateReport::default());
        assert!(take_report().is_some());
        assert!(take_report().is_none(), "second take is empty");
    }

    /// Manual smoke test against the real endpoints
    /// (`cargo test -p aig-app -- --ignored`): the AIG half of the
    /// check must fetch and parse this repository's own GitHub
    /// release feed. The claude/opencode halves are structurally
    /// identical (same fetch, same compare); they stay off here so
    /// the test doesn't depend on which CLIs the box has installed.
    #[test]
    #[ignore = "requires network egress to api.github.com"]
    fn live_update_check_parses_the_release_feed() {
        let r = check(None, None, AIG_LATEST_URL);
        let aig = r.aig.as_ref().expect("the AIG source must be checked");
        assert_eq!(aig.current, env!("CARGO_PKG_VERSION"));
        assert!(
            matches!(
                &aig.status,
                SourceStatus::UpToDate | SourceStatus::Available { .. }
            ),
            "a reachable, parseable feed is UpToDate or Available, got {:?}",
            aig.status
        );
        assert!(
            !r.any_available() || matches!(&aig.status, SourceStatus::Available { .. }),
            "with only the AIG source checked, the headline can only come from it"
        );
    }
}
