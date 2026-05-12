//! Claude Code session provider.
//!
//! Claude Code persists transcripts at `~/.claude/projects/<encoded-cwd>/<session-uuid>.jsonl`.
//! Each line is one message envelope. Common envelope shapes:
//!
//! ```text
//! {"type":"user","message":{"role":"user","content":"..."},"uuid":"...",
//!  "timestamp":"ISO-8601","cwd":"/path","sessionId":"..."}
//!
//! {"type":"assistant","message":{"role":"assistant","model":"claude-...",
//!   "content":[{"type":"text","text":"..."},
//!              {"type":"thinking","thinking":"..."},
//!              {"type":"tool_use","name":"...","input":{...}}]},
//!  "uuid":"...","timestamp":"..."}
//!
//! {"type":"user","message":{"role":"user","content":[{"type":"tool_result",
//!   "tool_use_id":"...","content":"..."}]}, ...}
//!
//! {"type":"queue-operation",...}      // ignored: input-queue housekeeping
//! {"type":"system",...}               // ignored: editor sync events
//! ```
//!
//! The format isn't formally versioned and has drifted across releases, so
//! the parser is permissive: skip lines we don't understand; flatten
//! structured content blocks into readable text.

use super::{SessionMessage, SessionProvider, SessionSummary, ShareError, SharedSession, MessageRole};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct ClaudeCodeProvider {
    /// Override for `~/.claude/projects/`. Set in tests; production should pass `None`.
    root_override: Option<PathBuf>,
}

impl ClaudeCodeProvider {
    pub fn with_root(root: PathBuf) -> Self {
        Self { root_override: Some(root) }
    }

    fn root(&self) -> Option<PathBuf> {
        self.root_override
            .clone()
            .or_else(|| dirs::home_dir().map(|h| h.join(".claude").join("projects")))
    }
}

impl SessionProvider for ClaudeCodeProvider {
    fn name(&self) -> &str {
        "claude-code"
    }

    fn list_sessions(&self) -> Result<Vec<SessionSummary>, ShareError> {
        let root = match self.root() {
            Some(r) if r.is_dir() => r,
            _ => return Ok(Vec::new()), // no installation = no sessions, not an error
        };

        let mut out = Vec::new();
        for project_dir in std::fs::read_dir(&root)?.filter_map(|e| e.ok()) {
            let project_path = project_dir.path();
            if !project_path.is_dir() {
                continue;
            }
            let decoded_cwd = decode_project_dir(&project_path);

            for entry in std::fs::read_dir(&project_path)?.filter_map(|e| e.ok()) {
                let p = entry.path();
                if p.extension().and_then(|s| s.to_str()) != Some("jsonl") {
                    continue;
                }
                let id = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                if id.is_empty() {
                    continue;
                }
                if let Some(summary) = summarize_file(&p, &id, decoded_cwd.as_deref()) {
                    out.push(summary);
                }
            }
        }
        Ok(out)
    }

    fn load_session(&self, id: &str) -> Result<SharedSession, ShareError> {
        let root = self
            .root()
            .ok_or_else(|| ShareError::NotFound(id.to_string()))?;
        if !root.is_dir() {
            return Err(ShareError::NotFound(id.to_string()));
        }

        for project_dir in std::fs::read_dir(&root)?.filter_map(|e| e.ok()) {
            let project_path = project_dir.path();
            if !project_path.is_dir() {
                continue;
            }
            let candidate = project_path.join(format!("{}.jsonl", id));
            if candidate.exists() {
                return parse_jsonl(&candidate, id, decode_project_dir(&project_path));
            }
        }
        Err(ShareError::NotFound(id.to_string()))
    }
}

/// Claude Code encodes the project cwd as the directory name with `/` → `-`.
/// Decoding is best-effort: a trailing or leading `-` could be a real `/`,
/// and there's no escape for hyphens in the original path. We get it close
/// enough for display.
fn decode_project_dir(p: &Path) -> Option<PathBuf> {
    let name = p.file_name()?.to_str()?;
    if name.is_empty() {
        return None;
    }
    let decoded = name.replace('-', "/");
    Some(PathBuf::from(decoded))
}

fn summarize_file(path: &Path, id: &str, fallback_cwd: Option<&Path>) -> Option<SessionSummary> {
    let content = std::fs::read_to_string(path).ok()?;
    let mut started_at: Option<chrono::DateTime<chrono::Utc>> = None;
    let mut message_count = 0usize;
    let mut title_hint: Option<String> = None;
    // Prefer the cwd from the JSONL itself — Claude Code stores it verbatim
    // on user-message envelopes (e.g. "/Users/aravind.mallapureddy/acreed/...").
    // The directory-name decode in `decode_project_dir` is lossy because
    // Claude Code replaces every non-alphanumeric character with `-`, so a
    // path like `aravind.mallapureddy` and `aravind-mallapureddy` and
    // `aravind/mallapureddy` all encode the same way. Reading `cwd` from
    // inside the file is lossless.
    let mut cwd_from_jsonl: Option<PathBuf> = None;

    for line in content.lines() {
        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if cwd_from_jsonl.is_none() {
            if let Some(c) = v.get("cwd").and_then(|c| c.as_str()) {
                if !c.is_empty() {
                    cwd_from_jsonl = Some(PathBuf::from(c));
                }
            }
        }
        let ty = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
        if !is_message_type(ty) {
            continue;
        }
        message_count += 1;
        if started_at.is_none() {
            started_at = v
                .get("timestamp")
                .and_then(|t| t.as_str())
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.with_timezone(&chrono::Utc));
        }
        if title_hint.is_none() && ty == "user" {
            if let Some(text) = first_user_text(&v) {
                title_hint = Some(super::normalize_title_hint(&text));
            }
        }
    }

    let project_path = cwd_from_jsonl.or_else(|| fallback_cwd.map(|p| p.to_path_buf()));

    Some(SessionSummary {
        provider: "claude-code".to_string(),
        id: id.to_string(),
        project_path,
        started_at,
        message_count,
        title_hint,
        imported: false,
    })
}

fn parse_jsonl(path: &Path, id: &str, fallback_cwd: Option<PathBuf>) -> Result<SharedSession, ShareError> {
    let content = std::fs::read_to_string(path)?;
    let mut messages: Vec<SessionMessage> = Vec::new();
    let mut started_at: Option<chrono::DateTime<chrono::Utc>> = None;
    // Same lossless-cwd story as `summarize_file`: take whatever the JSONL
    // says verbatim, fall back to the (lossy) directory-name decode.
    let mut cwd_from_jsonl: Option<PathBuf> = None;

    for line in content.lines() {
        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue, // skip lines we can't even parse as JSON
        };
        if cwd_from_jsonl.is_none() {
            if let Some(c) = v.get("cwd").and_then(|c| c.as_str()) {
                if !c.is_empty() {
                    cwd_from_jsonl = Some(PathBuf::from(c));
                }
            }
        }
        let ty = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
        if !is_message_type(ty) {
            continue;
        }

        let timestamp = v
            .get("timestamp")
            .and_then(|t| t.as_str())
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&chrono::Utc));
        if started_at.is_none() {
            started_at = timestamp;
        }

        if let Some(msg) = decode_envelope(&v) {
            messages.push(SessionMessage {
                role: msg.role,
                content: msg.content,
                timestamp,
                metadata: msg.metadata,
            });
            // A single envelope may carry both an assistant text turn and a
            // tool_use block — emit them as separate messages for clarity.
            for extra in msg.extras {
                messages.push(SessionMessage {
                    role: extra.role,
                    content: extra.content,
                    timestamp,
                    metadata: extra.metadata,
                });
            }
        }
    }

    Ok(SharedSession {
        provider: "claude-code".to_string(),
        id: id.to_string(),
        project_path: cwd_from_jsonl.or(fallback_cwd),
        started_at,
        messages,
    })
}

fn is_message_type(ty: &str) -> bool {
    matches!(ty, "user" | "assistant")
}

struct Decoded {
    role: MessageRole,
    content: String,
    metadata: std::collections::HashMap<String, String>,
    extras: Vec<DecodedExtra>,
}

struct DecodedExtra {
    role: MessageRole,
    content: String,
    metadata: std::collections::HashMap<String, String>,
}

/// Extract a single envelope into one primary message + optional extras
/// (tool_use blocks become their own ToolUse messages so the rendered
/// transcript reads naturally).
fn decode_envelope(v: &Value) -> Option<Decoded> {
    let ty = v.get("type").and_then(|t| t.as_str())?;
    let message = v.get("message")?;
    let mut metadata = std::collections::HashMap::new();
    if let Some(model) = message.get("model").and_then(|m| m.as_str()) {
        metadata.insert("model".to_string(), model.to_string());
    }

    match ty {
        "user" => {
            // Content can be a plain string OR an array (tool_result blocks).
            let content_val = message.get("content")?;
            if let Some(s) = content_val.as_str() {
                return Some(Decoded {
                    role: MessageRole::User,
                    content: s.to_string(),
                    metadata,
                    extras: Vec::new(),
                });
            }
            if let Some(arr) = content_val.as_array() {
                // Most user-side arrays carry tool_result blocks. Use the
                // first text/result we can find as primary content.
                let mut texts: Vec<String> = Vec::new();
                let mut role = MessageRole::User;
                for block in arr {
                    let bt = block.get("type").and_then(|t| t.as_str()).unwrap_or("");
                    match bt {
                        "tool_result" => {
                            role = MessageRole::ToolResult;
                            if let Some(tu_id) = block.get("tool_use_id").and_then(|t| t.as_str())
                            {
                                metadata.insert("tool_use_id".to_string(), tu_id.to_string());
                            }
                            if let Some(c) = block.get("content") {
                                texts.push(stringify_content(c));
                            }
                        }
                        "text" => {
                            if let Some(t) = block.get("text").and_then(|t| t.as_str()) {
                                texts.push(t.to_string());
                            }
                        }
                        _ => {}
                    }
                }
                if !texts.is_empty() {
                    return Some(Decoded {
                        role,
                        content: texts.join("\n"),
                        metadata,
                        extras: Vec::new(),
                    });
                }
            }
            None
        }
        "assistant" => {
            let content_val = message.get("content")?;
            let arr = content_val.as_array()?;
            let mut primary_text: Vec<String> = Vec::new();
            let mut extras: Vec<DecodedExtra> = Vec::new();

            for block in arr {
                let bt = block.get("type").and_then(|t| t.as_str()).unwrap_or("");
                match bt {
                    "text" => {
                        if let Some(t) = block.get("text").and_then(|t| t.as_str()) {
                            primary_text.push(t.to_string());
                        }
                    }
                    "thinking" => {
                        // Render extended-thinking blocks as italicized prose so
                        // the share consumer can see the reasoning trace, but
                        // keep them visually distinct from "real" assistant text.
                        if let Some(t) = block.get("thinking").and_then(|t| t.as_str()) {
                            primary_text.push(format!("_(thinking)_ {}", t));
                        }
                    }
                    "tool_use" => {
                        let name = block
                            .get("name")
                            .and_then(|n| n.as_str())
                            .unwrap_or("?");
                        let input = block
                            .get("input")
                            .map(|i| serde_json::to_string(i).unwrap_or_default())
                            .unwrap_or_default();
                        let mut tu_meta = std::collections::HashMap::new();
                        tu_meta.insert("tool_name".to_string(), name.to_string());
                        if let Some(id) = block.get("id").and_then(|i| i.as_str()) {
                            tu_meta.insert("tool_use_id".to_string(), id.to_string());
                        }
                        extras.push(DecodedExtra {
                            role: MessageRole::ToolUse,
                            content: format!("{}({})", name, input),
                            metadata: tu_meta,
                        });
                    }
                    _ => {} // unknown block type — drop silently to stay forward-compatible
                }
            }

            Some(Decoded {
                role: MessageRole::Assistant,
                content: primary_text.join("\n\n"),
                metadata,
                extras,
            })
        }
        _ => None,
    }
}

fn first_user_text(v: &Value) -> Option<String> {
    let m = v.get("message")?;
    if let Some(s) = m.get("content").and_then(|c| c.as_str()) {
        return Some(s.to_string());
    }
    // Array form — find first text block.
    for block in m.get("content").and_then(|c| c.as_array())? {
        if block.get("type").and_then(|t| t.as_str()) == Some("text") {
            if let Some(t) = block.get("text").and_then(|t| t.as_str()) {
                return Some(t.to_string());
            }
        }
    }
    None
}

fn stringify_content(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.to_string();
    }
    if let Some(arr) = v.as_array() {
        let mut parts = Vec::new();
        for block in arr {
            if let Some(t) = block.get("text").and_then(|t| t.as_str()) {
                parts.push(t.to_string());
            } else if let Some(t) = block.get("content").and_then(|c| c.as_str()) {
                parts.push(t.to_string());
            }
        }
        return parts.join("\n");
    }
    serde_json::to_string(v).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_session(dir: &Path, id: &str, content: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(format!("{}.jsonl", id)), content).unwrap();
    }

    #[test]
    fn lists_sessions_under_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let project_dir = root.join("-Users-foo-myproject");
        write_session(
            &project_dir,
            "abc-123",
            r#"{"type":"user","message":{"role":"user","content":"hi"},"timestamp":"2026-05-06T10:00:00Z"}
{"type":"assistant","message":{"role":"assistant","model":"claude","content":[{"type":"text","text":"hello"}]},"timestamp":"2026-05-06T10:00:01Z"}
"#,
        );

        let p = ClaudeCodeProvider::with_root(root);
        let sessions = p.list_sessions().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "abc-123");
        assert_eq!(sessions[0].provider, "claude-code");
        assert_eq!(sessions[0].message_count, 2);
        assert_eq!(sessions[0].title_hint.as_deref(), Some("hi"));
    }

    #[test]
    fn loads_user_and_assistant_messages() {
        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("-Users-foo-myproject");
        write_session(
            &project_dir,
            "s1",
            r#"{"type":"user","message":{"role":"user","content":"compute pi"},"timestamp":"2026-05-06T10:00:00Z"}
{"type":"assistant","message":{"role":"assistant","model":"claude-opus-4-7","content":[{"type":"thinking","thinking":"approach: leibniz"},{"type":"text","text":"Sure, here goes"},{"type":"tool_use","id":"tool_1","name":"Bash","input":{"command":"echo hi"}}]},"timestamp":"2026-05-06T10:00:01Z"}
"#,
        );

        let p = ClaudeCodeProvider::with_root(tmp.path().to_path_buf());
        let s = p.load_session("s1").unwrap();
        // user + assistant primary + tool_use extra = 3 messages
        assert_eq!(s.messages.len(), 3);
        assert!(matches!(s.messages[0].role, MessageRole::User));
        assert!(matches!(s.messages[1].role, MessageRole::Assistant));
        assert!(matches!(s.messages[2].role, MessageRole::ToolUse));
        assert!(s.messages[1].content.contains("Sure, here goes"));
        assert!(s.messages[1].content.contains("(thinking)"));
        assert_eq!(
            s.messages[1].metadata.get("model").map(|s| s.as_str()),
            Some("claude-opus-4-7")
        );
        assert!(s.messages[2].content.contains("Bash"));
        assert_eq!(
            s.messages[2].metadata.get("tool_use_id").map(|s| s.as_str()),
            Some("tool_1")
        );
    }

    #[test]
    fn skips_non_message_types() {
        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("-x");
        write_session(
            &project_dir,
            "s2",
            r#"{"type":"queue-operation","operation":"enqueue"}
{"type":"system","whatever":true}
{"type":"user","message":{"role":"user","content":"only one"},"timestamp":"2026-05-06T10:00:00Z"}
"#,
        );
        let p = ClaudeCodeProvider::with_root(tmp.path().to_path_buf());
        let s = p.load_session("s2").unwrap();
        assert_eq!(s.messages.len(), 1);
    }

    #[test]
    fn unknown_session_returns_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let p = ClaudeCodeProvider::with_root(tmp.path().to_path_buf());
        let err = p.load_session("nope").unwrap_err();
        assert!(matches!(err, ShareError::NotFound(_)));
    }

    #[test]
    fn list_on_missing_root_is_empty_not_error() {
        let p = ClaudeCodeProvider::with_root(PathBuf::from("/tmp/definitely-does-not-exist-iself"));
        assert!(p.list_sessions().unwrap().is_empty());
    }

    #[test]
    fn title_hint_collapses_multi_line_user_message() {
        // Regression for the `=== CREDENTIALS ==` line breaking `share ls`
        // layout: a real first user message in the wild contained a newline
        // followed by a header block. The naive `take(80)` kept the newline
        // and ruined the column-aligned listing.
        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("-x");
        write_session(
            &project_dir,
            "s1",
            r#"{"type":"user","message":{"role":"user","content":"Integrate Razorpay Standard Web Checkout into this codebase.\n\n=== CREDENTIALS ===\nfoo"},"timestamp":"2026-05-06T10:00:00Z"}
"#,
        );
        let p = ClaudeCodeProvider::with_root(tmp.path().to_path_buf());
        let sessions = p.list_sessions().unwrap();
        let title = sessions[0].title_hint.as_ref().unwrap();
        assert!(!title.contains('\n'), "title hint must not contain newlines: {:?}", title);
        assert!(title.starts_with("Integrate Razorpay"));
        assert!(title.contains("CREDENTIALS"));
    }

    #[test]
    fn project_path_prefers_jsonl_cwd_over_lossy_dir_decode() {
        // Regression for the `aravind/mallapureddy` mis-decode: Claude Code
        // encodes both `.` and `/` as `-` in the project dir name, so a
        // user with `aravind.mallapureddy` in their home path can't be
        // recovered losslessly from the directory name alone. Reading `cwd`
        // from the JSONL itself is the lossless path.
        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("-Users-aravind-mallapureddy-acreed-i-self");
        write_session(
            &project_dir,
            "s2",
            r#"{"type":"user","message":{"role":"user","content":"hi"},"timestamp":"2026-05-06T10:00:00Z","cwd":"/Users/aravind.mallapureddy/acreed/i-self"}
"#,
        );
        let p = ClaudeCodeProvider::with_root(tmp.path().to_path_buf());

        // Verify via both list_sessions (uses summarize_file) and load_session
        // (uses parse_jsonl) since the fix lives in both paths.
        let sessions = p.list_sessions().unwrap();
        assert_eq!(
            sessions[0].project_path.as_ref().unwrap().to_string_lossy(),
            "/Users/aravind.mallapureddy/acreed/i-self"
        );

        let session = p.load_session("s2").unwrap();
        assert_eq!(
            session.project_path.as_ref().unwrap().to_string_lossy(),
            "/Users/aravind.mallapureddy/acreed/i-self"
        );
    }

    #[test]
    fn project_path_falls_back_to_dir_decode_when_jsonl_has_no_cwd() {
        // For older sessions that pre-date the `cwd` field being on every
        // envelope, we still fall back to the lossy dir-name decode. It's
        // imperfect but better than nothing.
        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("-Users-foo-myproject");
        write_session(
            &project_dir,
            "old",
            r#"{"type":"user","message":{"role":"user","content":"legacy"},"timestamp":"2026-05-06T10:00:00Z"}
"#,
        );
        let p = ClaudeCodeProvider::with_root(tmp.path().to_path_buf());
        let s = p.load_session("old").unwrap();
        // Lossy decode: dashes become slashes
        assert!(s.project_path.is_some());
        let pp = s.project_path.unwrap().to_string_lossy().into_owned();
        assert!(pp.contains("Users"));
        assert!(pp.contains("foo"));
    }
}
