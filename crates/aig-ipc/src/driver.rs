//! The live `claude` process driver.
//!
//! Runs `claude --output-format stream-json --input-format stream-json
//! --verbose` (optionally `--resume <id>`, `--model <id>`, …) on a background
//! tokio runtime, pumps stdin/stdout/stderr, and forwards normalized
//! [`AppEvent`]s over a channel. The UI side never touches the child process
//! directly; it talks to a [`DriverHandle`].

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc;
use std::sync::Arc;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use crate::events::{line_to_events, user_turn_line, AppEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverState {
    /// Not spawned yet.
    Idle,
    /// Process running, waiting for or processing a turn.
    Running,
    /// Process exited.
    Exited,
}

/// Options for spawning a claude session.
#[derive(Debug, Clone, Default)]
pub struct DriverOptions {
    /// Working directory = project directory for the session.
    pub cwd: Option<PathBuf>,
    /// Resume an existing session by id.
    pub resume_session: Option<String>,
    /// Force a specific model (leave to CLI config when None).
    pub model: Option<String>,
    /// Permission mode (`default`, `acceptEdits`, `plan`, `bypassPermissions`).
    pub permission_mode: Option<String>,
    /// Route permission prompts to the host over the stream-json control
    /// protocol (`--permission-prompt-tool stdio`): tool calls matching no
    /// allow/deny rule arrive as `can_use_tool` control requests, answered
    /// by the app's permission card. Without it the CLI auto-blocks
    /// prompted calls in `--print` mode.
    pub permission_prompt_tool: Option<String>,
    /// Token-level streaming deltas.
    pub include_partial: bool,
    /// Extra CLI args appended verbatim.
    pub extra_args: Vec<String>,
    /// Override the claude executable path (autodetected when None).
    pub claude_path: Option<PathBuf>,
}

impl DriverOptions {
    pub fn to_args(&self) -> Vec<String> {
        let mut args = vec![
            "--output-format".into(),
            "stream-json".into(),
            "--input-format".into(),
            "stream-json".into(),
            "--verbose".into(),
        ];
        if let Some(id) = &self.resume_session {
            args.push("--resume".into());
            args.push(id.clone());
        }
        if let Some(m) = &self.model {
            args.push("--model".into());
            args.push(m.clone());
        }
        if let Some(p) = &self.permission_mode {
            args.push("--permission-mode".into());
            args.push(p.clone());
        }
        if let Some(t) = &self.permission_prompt_tool {
            args.push("--permission-prompt-tool".into());
            args.push(t.clone());
        }
        if self.include_partial {
            args.push("--include-partial-messages".into());
        }
        args.extend(self.extra_args.iter().cloned());
        args
    }
}

/// Handle held by the UI thread. Clone-free; the child lives on the runtime
/// owned by this handle. All operations are non-blocking: they hand work to
/// the internal tokio runtime and return immediately.
pub struct DriverHandle {
    tx: Arc<Mutex<tokio::sync::mpsc::Sender<String>>>,
    /// The child process. A std Mutex: the only two operations are the
    /// spawn-time setup and `stop`'s synchronous kill — nothing awaits
    /// while holding it.
    child: Arc<std::sync::Mutex<Option<Child>>>,
    state: Arc<AtomicU8>,
    events: Arc<Mutex<mpsc::Receiver<AppEvent>>>,
    runtime: Arc<RuntimeGuard>,
}

const STATE_RUNNING: u8 = 1;
const STATE_EXITED: u8 = 2;

impl DriverHandle {
    pub fn state(&self) -> DriverState {
        match self.state.load(Ordering::Relaxed) {
            STATE_RUNNING => DriverState::Running,
            STATE_EXITED => DriverState::Exited,
            _ => DriverState::Idle,
        }
    }

    /// Drain pending events (non-blocking). Call every frame from the UI.
    pub fn poll_events(&mut self) -> Vec<AppEvent> {
        let mut out = Vec::new();
        let rx = self.events.blocking_lock();
        while let Ok(ev) = rx.try_recv() {
            out.push(ev);
        }
        out
    }

    /// Send a user turn to the CLI's stdin (fire-and-forget on the runtime).
    pub fn send_user_turn(&self, text: &str) {
        let tx = self.tx.clone();
        let line = user_turn_line(text);
        self.runtime.runtime.spawn(async move {
            let guard = tx.lock().await;
            let _ = guard.send(line).await;
        });
    }

    /// A user turn with attached images (roadmap 10): content goes out
    /// as a block array instead of a plain string.
    pub fn send_user_turn_with_images(
        &self,
        text: &str,
        images: &[crate::events::ImageAttachment],
    ) {
        let line = crate::events::user_turn_line_with_images(text, images);
        self.send_line(line);
    }

    /// Answer a permission request on the CLI's stdin (fire-and-forget on
    /// the runtime, like user turns).
    pub fn send_permission_response(
        &self,
        request_id: &str,
        decision: &crate::events::PermissionDecision,
    ) {
        self.send_line(crate::events::permission_response_line(
            request_id, decision,
        ));
    }

    /// Reject a control request the app doesn't handle, so the CLI
    /// unblocks instead of waiting forever.
    pub fn send_control_error(&self, request_id: &str, error: &str) {
        self.send_line(crate::events::control_error_line(request_id, error));
    }

    /// Write one raw JSON line to the CLI's stdin.
    fn send_line(&self, line: String) {
        let tx = self.tx.clone();
        self.runtime.runtime.spawn(async move {
            let guard = tx.lock().await;
            let _ = guard.send(line).await;
        });
    }

    /// Terminate the CLI process (kill signal), leaving the session file on
    /// disk in a resumable state. Synchronous on purpose: the kill is a
    /// non-blocking OS call, and a runtime task would race the runtime's
    /// own shutdown at app exit (the task can be cancelled before it
    /// ever runs).
    pub fn stop(&self) {
        if let Some(mut c) = self.child.lock().expect("child lock").take() {
            let _ = c.start_kill();
        }
        self.state.store(STATE_EXITED, Ordering::Relaxed);
    }
}

/// Owns the driver's tokio runtime. Dropping a tokio runtime BLOCKS the
/// dropping thread until every worker has shut down — at app exit that
/// thread is the UI thread, and on Windows worker shutdown can take
/// seconds (the window freezes, "not responding", then closes).
/// [`tokio::runtime::Runtime::shutdown_background`] moves the teardown
/// to a background thread instead; the ManuallyDrop dance is the
/// standard way to call a by-value method from Drop.
struct RuntimeGuard {
    runtime: std::mem::ManuallyDrop<tokio::runtime::Runtime>,
}

impl Drop for RuntimeGuard {
    fn drop(&mut self) {
        let runtime = unsafe { std::mem::ManuallyDrop::take(&mut self.runtime) };
        runtime.shutdown_background();
    }
}

/// Spawn a driver. `on_event` is unused for now (events go to the handle's
/// channel); kept for the future attach-mode watchers.
pub struct Driver;

impl Driver {
    /// Start a claude process and return a handle plus an event channel.
    pub fn spawn(opts: DriverOptions) -> anyhow::Result<DriverHandle> {
        let claude_path = opts
            .claude_path
            .clone()
            .or_else(aig_core::config::find_claude_cli)
            .ok_or_else(|| anyhow::anyhow!("claude CLI not found on PATH"))?;

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let (ev_tx_std, ev_rx_std) = mpsc::sync_channel::<AppEvent>(1024);

        let (stdin_tx, mut stdin_rx) = tokio::sync::mpsc::channel::<String>(64);

        let mut cmd = Command::new(&claude_path);
        cmd.args(opts.to_args())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(cwd) = &opts.cwd {
            cmd.current_dir(cwd);
        }
        #[cfg(windows)]
        {
            // tokio::process::Command has an inherent creation_flags on
            // Windows — no std CommandExt trait import needed (the trait
            // import would be flagged unused there).
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = runtime.block_on(async { cmd.spawn() })?;

        let mut stdout = BufReader::new(child.stdout.take().expect("stdout piped"));
        let mut stderr = BufReader::new(child.stderr.take().expect("stderr piped"));
        let child_stdin = child.stdin.take().expect("stdin piped");

        let state = Arc::new(AtomicU8::new(STATE_RUNNING));
        let state_out = state.clone();

        // stdout pump
        let ev_tx_stdout = ev_tx_std.clone();
        runtime.spawn(async move {
            let mut line = String::new();
            loop {
                line.clear();
                match stdout.read_line(&mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let trimmed = line.trim_end();
                        if trimmed.is_empty() {
                            continue;
                        }
                        for ev in line_to_events(trimmed) {
                            if ev_tx_stdout.send(ev).is_err() {
                                return;
                            }
                        }
                    }
                }
            }
            state_out.store(STATE_EXITED, Ordering::Relaxed);
            let _ = ev_tx_stdout.send(AppEvent::Exited {
                success: true,
                stderr_tail: String::new(),
            });
        });

        // stderr pump (kept as a small tail for error display)
        let ev_tx_err = ev_tx_std.clone();
        runtime.spawn(async move {
            let mut buf = String::new();
            let mut tail = String::new();
            loop {
                buf.clear();
                match stderr.read_line(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        tail.push_str(&buf);
                        let overflow = tail.len().saturating_sub(4096);
                        if overflow > 0 {
                            tail.drain(..overflow);
                        }
                    }
                }
            }
            let _ = ev_tx_err.send(AppEvent::Exited {
                success: false,
                stderr_tail: tail,
            });
        });

        // stdin pump
        runtime.spawn(async move {
            let mut stdin = child_stdin;
            while let Some(line) = stdin_rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if stdin.write_all(b"\n").await.is_err() {
                    break;
                }
                let _ = stdin.flush().await;
            }
            // dropping stdin signals EOF; CLI exits after finishing.
            let _ = stdin.shutdown().await;
        });

        Ok(DriverHandle {
            tx: Arc::new(Mutex::new(stdin_tx)),
            child: Arc::new(std::sync::Mutex::new(Some(child))),
            state,
            events: Arc::new(Mutex::new(ev_rx_std)),
            runtime: Arc::new(RuntimeGuard {
                runtime: std::mem::ManuallyDrop::new(runtime),
            }),
        })
    }
}

/// Detect the claude CLI version string (for the About tab). Blocking;
/// call from a background thread.
pub fn claude_version(claude_path: Option<PathBuf>) -> Option<String> {
    let path = claude_path.or_else(aig_core::config::find_claude_cli)?;
    let mut cmd = std::process::Command::new(path);
    cmd.arg("--version");
    #[cfg(windows)]
    {
        // This probe runs at startup; without the flag the
        // console-subsystem CLI (a node app behind a .cmd wrapper)
        // flashes an empty cmd window for every check.
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_shape() {
        let opts = DriverOptions {
            resume_session: Some("abc".into()),
            model: Some("claude-sonnet-4-5".into()),
            include_partial: true,
            ..Default::default()
        };
        let args = opts.to_args();
        assert!(args.contains(&"--resume".to_string()));
        assert!(args.contains(&"abc".to_string()));
        assert!(args.contains(&"--include-partial-messages".to_string()));
        assert!(args
            .windows(2)
            .any(|w| w == ["--output-format", "stream-json"]));
        assert!(
            !args.iter().any(|a| a.starts_with("--permission")),
            "permission flags are opt-in"
        );
    }

    /// Permission prompts route to the host when requested: the app sets
    /// `--permission-prompt-tool stdio` on every chat it spawns.
    #[test]
    fn permission_prompt_tool_arg() {
        let opts = DriverOptions {
            permission_prompt_tool: Some("stdio".into()),
            ..Default::default()
        };
        let args = opts.to_args();
        assert!(
            args.windows(2)
                .any(|w| w == ["--permission-prompt-tool", "stdio"]),
            "got {args:?}"
        );
    }
}

#[cfg(test)]
mod quit_timing {
    use super::*;

    /// Mimics app quit: a driver with a turn running, stop() called,
    /// then the handle dropped (the last Arc<RuntimeGuard> reference) —
    /// the runtime drops on the caller's thread, exactly like the
    /// eframe main thread at exit. Times the drop.
    #[test]
    fn driver_drop_is_fast_with_a_running_turn() {
        let opts = DriverOptions {
            cwd: Some(std::env::temp_dir()),
            include_partial: true,
            ..Default::default()
        };
        let handle = match Driver::spawn(opts) {
            Ok(h) => h,
            Err(_) => return, // no claude CLI in this environment
        };
        // Start a turn so the child is mid-work like a real chat.
        handle.send_user_turn("count slowly to 100, one number per line");
        std::thread::sleep(std::time::Duration::from_millis(1500));
        handle.stop();
        let t0 = std::time::Instant::now();
        drop(handle);
        let elapsed = t0.elapsed();
        assert!(
            elapsed < std::time::Duration::from_millis(1500),
            "dropping the driver handle (runtime drop) took {elapsed:?}; app quit would block the UI thread that long"
        );
    }
}
