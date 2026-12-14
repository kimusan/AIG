//! Lenient data model for the opencode API responses.
//!
//! Structs mirror only the fields AIG uses; everything else is ignored
//! (serde `default` + `Option`), so CLI/service version drift degrades
//! gracefully. Shapes verified against a live opencode 2.3.0 service.

use serde::Deserialize;
use serde_json::Value;

/// Epoch milliseconds → "YYYY-MM-DDTHH:MM:SS" (UTC), the timestamp shape
/// the rest of AIG uses (claude transcript timestamps). Empty when the
/// value is missing — callers treat timestamps as optional everywhere.
pub fn ms_to_iso(ms: i64) -> String {
    if ms < 0 {
        return String::new();
    }
    let secs = ms / 1000;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Days since 1970-01-01 → (year, month, day). Howard Hinnant's
/// `civil_from_days` algorithm — exact for the whole epoch range, no
/// calendar crate needed.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097); // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcTime {
    /// Epoch ms.
    pub created: Option<i64>,
    /// Epoch ms of the last update.
    pub updated: Option<i64>,
    /// Epoch ms of the last "turn started" transition.
    pub busy: Option<i64>,
    /// Epoch ms of the last "turn finished" transition.
    pub idle: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcModel {
    pub id: Option<String>,
    #[serde(rename = "providerID")]
    pub provider_id: Option<String>,
}

/// A model catalogue entry (`GET /api/model`): one model offered by
/// one provider, with its capabilities, context limits, variants and
/// pricing.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcModelInfo {
    pub id: String,
    #[serde(rename = "modelID")]
    pub model_id: String,
    #[serde(rename = "providerID")]
    pub provider_id: String,
    /// "chat" | "decision" | "image" (or an unknown string).
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub name: Option<String>,
    /// Where the provider adapter came from (npm package path).
    pub package: Option<String>,
    /// "active" | "beta" | "deprecated" (or unknown).
    pub status: Option<String>,
    pub enabled: bool,
    pub limit: Option<OcModelLimit>,
    pub capabilities: Option<OcModelCapabilities>,
    pub variants: Vec<OcModelVariant>,
    /// Raw pricing tiers: [{input, output, cache:{read,write}}, …].
    pub cost: Vec<Value>,
}

impl OcModelInfo {
    /// "provider/model" — the canonical opencode model reference.
    pub fn reference(&self) -> String {
        format!("{}/{}", self.provider_id, self.id)
    }

    /// The cheapest quoted input/output price per million tokens,
    /// as (input, output); None when the model is priced at zero
    /// (or unpriced — indistinguishable in the payload).
    pub fn price(&self) -> Option<(f64, f64)> {
        self.cost
            .iter()
            .filter_map(|c| {
                let input = c.get("input")?.as_f64()?;
                let output = c.get("output")?.as_f64()?;
                (input > 0.0 || output > 0.0).then_some((input, output))
            })
            .next()
    }
}

/// Context/output limits of a model (`Model.Info.limit`).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcModelLimit {
    pub context: Option<u64>,
    pub input: Option<u64>,
    pub output: Option<u64>,
}

/// What a model can do (`Model.Info.capabilities`).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcModelCapabilities {
    pub tools: bool,
    /// Input media kinds: ["text"], ["text","image"], ….
    pub input: Vec<String>,
    pub output: Vec<String>,
}

/// A named variant of a model (reasoning-effort presets, …).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcModelVariant {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcTokens {
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub reasoning: Option<u64>,
    pub cache: Option<OcCache>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcCache {
    pub read: Option<u64>,
    pub write: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcSession {
    pub id: String,
    /// The API spells this `projectID` (capital ID), not camelCase.
    #[serde(rename = "projectID")]
    pub project_id: String,
    pub title: Option<String>,
    /// Set for subagent sessions; AIG skips those in the sidebar (the
    /// parent conversation already inlines them).
    #[serde(rename = "parentID")]
    pub parent_id: Option<String>,
    pub model: Option<OcModel>,
    pub cost: Option<f64>,
    pub tokens: Option<OcTokens>,
    /// Turn outcome while/after running ("succeeded", "error", …).
    pub outcome: Option<String>,
    pub time: OcTime,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcProject {
    pub id: String,
    /// Absolute filesystem path of the working directory.
    pub canonical: String,
}

/// A pending permission request the service is blocking on
/// (`GET /api/permission/request`).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcPermissionRequest {
    pub id: String,
    #[serde(rename = "sessionID")]
    pub session_id: String,
    /// What it wants to do ("run tool X", …).
    pub action: Option<String>,
    /// The resources involved (file paths, commands, …).
    pub resources: Vec<String>,
    /// Permission rules the service suggests saving when the answer is
    /// "always".
    pub save: Vec<String>,
    pub message: Option<String>,
}

/// One selectable choice on a form field (its `value` is what a reply
/// must carry; the question tool sets both to the option's label).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcFormOption {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
}

/// One field of a pending form. The question tool maps each question
/// to a `q0..qN` key: `string` with options (single choice, plus free
/// text through `custom`) or `multiselect` (many choices, plus free
/// text). Number/integer/boolean fields exist in the form schema for
/// other askers (MCP elicitation); AIG answers them through the free
/// text channel.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcFormField {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub required: Option<bool>,
    /// The field accepts a value outside `options` (free text).
    pub custom: Option<bool>,
    pub options: Vec<OcFormOption>,
}

/// A pending form (`GET /api/session/{id}/form`) — the shape the
/// question tool blocks on: title "Questions", one field per question
/// (`title` = the question's header, `description` = its text).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcForm {
    pub id: String,
    #[serde(rename = "sessionID")]
    pub session_id: String,
    pub title: String,
    pub metadata: Option<serde_json::Value>,
    pub fields: Vec<OcFormField>,
}

/// An agent definition (`GET /api/agent`): the named personas with
/// their models, system prompts and permission rules.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcAgent {
    pub id: String,
    pub name: Option<String>,
    pub description: Option<String>,
    /// "primary" | "subagent" | "all".
    pub mode: Option<String>,
    pub model: Option<OcModel>,
    /// Raw permission rules: [{action, resource, effect}, …].
    pub permissions: Vec<Value>,
    pub hidden: bool,
}

/// A user-defined command (`GET /api/command`).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcCommand {
    pub name: String,
    pub description: Option<String>,
}

/// One MCP server as the service sees it (`GET /api/mcp`): name and
/// connection status (the status is a tagged object; kept raw).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcMcpServer {
    pub name: String,
    pub title: Option<String>,
    pub status: Option<Value>,
}

/// One loaded plugin (`GET /api/plugin`).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcPlugin {
    pub id: Option<String>,
    /// Raw source descriptor: {type: "builtin"} | {type: "package", …}.
    pub source: Option<Value>,
    /// Raw state: {status: "active"} | {status: "failed", error}, ….
    pub state: Option<Value>,
}

impl OcPlugin {
    /// "builtin", "package", … from the source descriptor.
    pub fn source_kind(&self) -> &str {
        self.source
            .as_ref()
            .and_then(|s| s.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("?")
    }

    /// "active", "failed", … from the state object.
    pub fn status(&self) -> &str {
        self.state
            .as_ref()
            .and_then(|s| s.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("?")
    }
}

impl OcMcpServer {
    /// "connected", "pending", "disabled", "failed", "needs_auth" —
    /// the status objects are tagged; this digs the tag out, falling
    /// back to the raw JSON for unknown shapes.
    pub fn status_str(&self) -> String {
        match &self.status {
            Some(Value::String(s)) => s.clone(),
            Some(v) => v
                .get("type")
                .or_else(|| v.get("_tag"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| v.to_string()),
            None => "?".into(),
        }
    }
}

/// One layer of the config provenance chain (`GET /api/config`): a
/// parsed document (with its contents) or a bare directory.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcConfigLayer {
    #[serde(rename = "type")]
    pub kind: String,
    /// Absolute path of the file/directory.
    pub path: Option<String>,
    /// The parsed document contents ("document" layers only).
    pub info: Option<Value>,
}

/// Parse one page of the wrapped ecosystem list bodies
/// (`{location, data: [...]}`) used by /api/agent, /api/command,
/// /api/mcp and /api/plugin. Tolerant of a bare array too.
pub fn parse_wrapped_list<T: for<'de> Deserialize<'de>>(body: Value) -> Vec<T> {
    let items = body
        .get("data")
        .and_then(Value::as_array)
        .cloned()
        .or_else(|| body.as_array().cloned())
        .unwrap_or_default();
    items
        .iter()
        .filter_map(|v| serde_json::from_value(v.clone()).ok())
        .collect()
}

/// Parse the single-object wrapped bodies (`{location, data: {...}}`)
/// used by e.g. `GET /api/model/default` and `GET /api/session/{id}`.
/// Returns None when the payload is missing or malformed.
pub fn parse_wrapped<T: for<'de> Deserialize<'de>>(body: Value) -> Option<T> {
    let inner = body.get("data").cloned().unwrap_or(body);
    serde_json::from_value(inner).ok()
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OcMessage {
    pub id: String,
    /// "user" | "assistant" | "synthetic" | "idle"
    #[serde(rename = "type")]
    pub kind: String,
    pub time: OcTime,
    /// user/synthetic messages carry plain text.
    pub text: Option<String>,
    /// assistant messages carry content parts.
    pub content: Option<Vec<Value>>,
    pub model: Option<OcModel>,
    pub tokens: Option<OcTokens>,
    pub cost: Option<f64>,
    pub outcome: Option<String>,
    /// assistant messages: `"error"` when the turn failed at the model
    /// provider (the failure detail is in [`Self::error`]).
    pub finish: Option<String>,
    /// The failure detail of a failed turn: `{type, message, status}`
    /// (e.g. `provider.invalid-request`, "Provider request failed with
    /// HTTP 413", 413). Present on `finish: "error"` assistant messages
    /// and on `outcome: "failed"` idle messages.
    pub error: Option<OcErrorDetail>,
    /// The original JSON, kept for the viewer's raw view (serde skips
    /// it when deserializing; the page parser fills it in).
    #[serde(skip)]
    pub raw: Value,
}

/// A provider/turn failure as the service reports it.
#[derive(Debug, Clone, Deserialize)]
pub struct OcErrorDetail {
    /// e.g. `provider.invalid-request`, `provider.rate-limit`.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    /// Human-readable cause, e.g. "Provider request failed with HTTP 413".
    pub message: Option<String>,
    /// HTTP status when the failure is an HTTP error (413, 429, …).
    pub status: Option<u16>,
}

/// Parse one page of a paged list body (`{data: [...], cursor: {next}}`)
/// into sessions. Tolerant of a missing cursor (last page, small
/// installs, older versions): yields (items, next-cursor).
pub fn parse_page(body: Value) -> (Vec<OcSession>, Option<String>) {
    let next = body
        .get("cursor")
        .and_then(|c| c.get("next"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let items = body
        .get("data")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| serde_json::from_value::<OcSession>(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default();
    (items, next)
}

/// Parse one page of messages (`{data: [...], cursor: {next}}`), keeping
/// each message's original JSON for the raw view.
pub fn parse_message_page(body: Value) -> (Vec<OcMessage>, Option<String>) {
    let next = body
        .get("cursor")
        .and_then(|c| c.get("next"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let items = body
        .get("data")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| {
                    let mut msg: OcMessage = serde_json::from_value(v.clone()).ok()?;
                    msg.raw = v.clone();
                    Some(msg)
                })
                .collect()
        })
        .unwrap_or_default();
    (items, next)
}
