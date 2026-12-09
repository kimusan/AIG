//! aig-core: pure logic for discovering and parsing claude-cli data.
//!
//! No UI dependencies. Everything the GUI knows about claude-cli's on-disk
//! state (settings, sessions, skills, MCP servers, plugins, models) comes
//! from here. Parsers are intentionally lenient: unknown fields are ignored
//! and unknown shapes degrade to raw-JSON values instead of errors.

pub mod config;
pub mod ecosystem;
pub mod export;
pub mod paths;
pub mod sessions;

pub use config::{
    prompt_history, valid_permission_rule, write_project_local_settings, ConfigSnapshot, ModelInfo,
    ModelSource, PermissionRules, PromptHistoryEntry, SettingsScope,
};
pub use ecosystem::{CommandInfo, Ecosystem, HookInfo, McpServer, SkillInfo, SubagentInfo};
pub use export::export_markdown;
pub use paths::ClaudePaths;
pub use sessions::{
    Backend, ContentBlock, MessageEntry, MessageKind, MetaLine, ProjectInfo, SessionIndex,
    SessionStats, SessionSummary, TranscriptContent, TranscriptEntry, UserContent,
};
