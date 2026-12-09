//! aig-render: egui widgets for chat rendering — themes, markdown, code
//! blocks with syntax highlighting.

pub mod code;
pub mod diff;
pub mod markdown;
pub mod theme;

pub use theme::{parse_color, Theme, ThemePreference, BUILTIN_THEMES};
