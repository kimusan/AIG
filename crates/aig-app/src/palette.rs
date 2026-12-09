//! Command palette (Ctrl+K): fuzzy-searchable actions, sessions, and
//! projects.

use aig_core::SessionSummary;

use crate::state::AigState;

#[derive(Debug, Clone)]
pub enum PaletteAction {
    NewChat,
    NewChatIn(std::path::PathBuf),
    Preferences,
    ToggleTheme,
    Refresh,
    Dashboard,
    OpenSession(String),
}

#[derive(Debug, Clone)]
pub struct PaletteItem {
    pub label: String,
    pub hint: String,
    pub action: PaletteAction,
}

/// Build every palette entry for the current state.
pub fn build_items(state: &AigState) -> Vec<PaletteItem> {
    let t = state.t();
    let mut items = vec![
        PaletteItem {
            label: t.pal_new_chat.into(),
            hint: t.pal_new_chat_hint.into(),
            action: PaletteAction::NewChat,
        },
        PaletteItem {
            label: t.pal_preferences.into(),
            hint: t.pal_preferences_hint.into(),
            action: PaletteAction::Preferences,
        },
        PaletteItem {
            label: t.pal_toggle_theme.into(),
            hint: "".into(),
            action: PaletteAction::ToggleTheme,
        },
        PaletteItem {
            label: t.pal_refresh.into(),
            hint: t.pal_refresh_hint.into(),
            action: PaletteAction::Refresh,
        },
        PaletteItem {
            label: t.pal_dashboard.into(),
            hint: t.pal_dashboard_hint.into(),
            action: PaletteAction::Dashboard,
        },
    ];

    // Projects: new chat in a known project.
    let mut seen = std::collections::HashSet::new();
    for p in &state.index.projects {
        if seen.insert(p.dir_name.clone()) {
            items.push(PaletteItem {
                label: t.new_chat_in(&p.path.display().to_string()),
                hint: t.pal_new_chat_in_hint.into(),
                action: PaletteAction::NewChatIn(p.path.clone()),
            });
        }
    }

    // Sessions.
    for p in &state.index.projects {
        for s in &p.sessions {
            items.push(session_item(s, &p.path));
        }
    }
    items
}

fn session_item(s: &SessionSummary, project: &std::path::Path) -> PaletteItem {
    let when = s
        .last_timestamp
        .as_deref()
        .and_then(|t| t.get(..10))
        .unwrap_or("?");
    PaletteItem {
        label: s.title.clone(),
        hint: format!("{} · {}", project.display(), when),
        action: PaletteAction::OpenSession(s.session_id.clone()),
    }
}

/// A filtered, scored item.
pub struct PaletteMatch {
    pub score: i64,
    pub item: PaletteItem,
}

/// Case-insensitive subsequence match with bonuses for word starts and
/// consecutive runs. Returns None when `query` is not a subsequence.
pub fn fuzzy_score(query: &str, target: &str) -> Option<i64> {
    let q: Vec<char> = query.to_lowercase().chars().collect();
    let t: Vec<char> = target.to_lowercase().chars().collect();
    if q.is_empty() {
        return Some(0);
    }
    let mut score = 0i64;
    let mut qi = 0usize;
    let mut last_hit: Option<usize> = None;
    for (ti, &tc) in t.iter().enumerate() {
        if qi < q.len() && tc == q[qi] {
            score += 10;
            // Consecutive-run bonus.
            if last_hit == Some(ti.saturating_sub(1)) {
                score += 15;
            }
            // Word-start bonus (after space, /, -, _, or at index 0).
            let boundary = ti == 0 || matches!(t[ti - 1], ' ' | '/' | '-' | '_' | '.');
            if boundary {
                score += 20;
            }
            last_hit = Some(ti);
            qi += 1;
        }
    }
    if qi == q.len() {
        // Prefer shorter targets when everything matched.
        Some(score - t.len() as i64 / 4)
    } else {
        None
    }
}

/// Filter and rank items for a query (best first, capped).
pub fn filter_items(items: Vec<PaletteItem>, query: &str, cap: usize) -> Vec<PaletteMatch> {
    let mut matches: Vec<PaletteMatch> = items
        .into_iter()
        .filter_map(|item| {
            let score = fuzzy_score(query, &item.label)?;
            Some(PaletteMatch { score, item })
        })
        .collect();
    matches.sort_by_key(|m| -m.score);
    matches.truncate(cap);
    matches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_subsequence() {
        assert!(fuzzy_score("nch", "New chat…").is_some());
        assert!(fuzzy_score("NC", "New chat…").is_some()); // case-insensitive
        assert!(fuzzy_score("xyz", "New chat…").is_none());
        assert!(fuzzy_score("fix log", "Fix the login flake").is_some());
    }

    #[test]
    fn word_start_beats_scattered() {
        let word_start = fuzzy_score("nc", "New chat…").unwrap();
        let scattered = fuzzy_score("nc", "no chance of xnc here?").unwrap();
        assert!(word_start > scattered);
    }

    #[test]
    fn empty_query_matches_everything_at_zero() {
        assert_eq!(fuzzy_score("", "anything"), Some(0));
    }

    #[test]
    fn filter_orders_by_score_and_caps() {
        let items = vec![
            PaletteItem {
                label: "Refresh sessions".into(),
                hint: String::new(),
                action: PaletteAction::Refresh,
            },
            PaletteItem {
                label: "Preferences".into(),
                hint: String::new(),
                action: PaletteAction::Preferences,
            },
        ];
        let out = filter_items(items, "pref", 10);
        assert_eq!(out.len(), 1);
        assert!(matches!(out[0].item.action, PaletteAction::Preferences));

        let many: Vec<PaletteItem> = (0..50)
            .map(|i| PaletteItem {
                label: format!("session {i} about logins"),
                hint: String::new(),
                action: PaletteAction::Refresh,
            })
            .collect();
        assert_eq!(filter_items(many, "login", 20).len(), 20);
    }
}
