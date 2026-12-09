//! aig-ipc: the claude process driver.
//!
//! Spawns `claude` in stream-json mode, feeds it user turns over stdin, and
//! normalizes everything it emits into [`AppEvent`]s. The same event model is
//! produced by the JSONL replay path in aig-core, so live sessions and
//! historical sessions render through identical code.

pub mod driver;
pub mod events;

pub use driver::{Driver, DriverHandle, DriverOptions, DriverState};
pub use events::{AppEvent, ImageAttachment, LiveMcpServer, PermissionDecision};
