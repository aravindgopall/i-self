//! Telegram bot listener — `i-self message listen`.
//!
//! Long-polls Telegram for incoming messages, dispatches them to a small
//! command set, and replies in the same chat. Designed to be run in the
//! foreground (the CLI blocks while it's alive); users wanting a daemon
//! should put it under launchctl / systemd themselves.
//!
//! ## Design notes
//!
//! - **Allowlist is mandatory.** Without one, anyone who finds the bot's
//!   handle could run `/screenshot` against the running user's machine.
//!   We refuse to start without `TELEGRAM_ALLOWED_CHAT_IDS` set (or its
//!   `[messaging] allowed_chat_ids` config equivalent), and reject any
//!   message from a chat not on the list.
//! - **Offset persistence.** Telegram's `getUpdates` is at-least-once; if
//!   the listener restarts, we'd reprocess every old message unless we
//!   remember the last `update_id`. State lives at
//!   `~/.i-self/messaging_state.json`.
//! - **Command parsing is split from dispatch.** `parse_command` is a pure
//!   function unit-tested without any I/O; `dispatch` runs against a real
//!   `BotContext` that reads i-self state.
//! - **WhatsApp is not supported here.** WhatsApp Cloud receives via webhook,
//!   not polling — that needs a public HTTPS endpoint (use `i-self dashboard`
//!   on a real domain and add a webhook handler in a future change).

#![allow(dead_code)]

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tracing::{error, info, warn};

use super::telegram;

const POLL_TIMEOUT_SECS: u64 = 25;
const STATE_FILE: &str = "messaging_state.json";

/// Persistent listener state. Just the offset for now; expand if we ever
/// want per-chat metadata.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct ListenerState {
    pub last_offset: i64,
}

impl ListenerState {
    pub async fn load(dir: &Path) -> Self {
        let path = dir.join(STATE_FILE);
        if !path.exists() {
            return Self::default();
        }
        match tokio::fs::read_to_string(&path).await {
            Ok(s) => serde_json::from_str(&s).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub async fn save(&self, dir: &Path) -> Result<()> {
        if !dir.exists() {
            tokio::fs::create_dir_all(dir).await?;
        }
        tokio::fs::write(
            dir.join(STATE_FILE),
            serde_json::to_string_pretty(self).unwrap_or_default(),
        )
        .await?;
        Ok(())
    }
}

/// Small command surface; extending is a matter of adding a variant + a
/// branch in `dispatch`.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Status,
    Sessions { limit: usize },
    Share { id: String },
    Activity,
    Screenshot,
    /// Anything we don't recognize. We echo it back with a help hint rather
    /// than silently swallowing.
    Unknown(String),
}

/// Pure command parser. Accepts the raw message text as Telegram delivers
/// it ("/status", "/share abc-123", "/sessions 5", or plain prose). Returns
/// `None` for non-command messages so they can be ignored without churn.
pub fn parse_command(text: &str) -> Option<Command> {
    let trimmed = text.trim();
    if !trimmed.starts_with('/') {
        return None;
    }
    // Telegram supports group-bot mentions like `/status@my_bot` — strip the
    // @suffix on the verb so commands work in groups too.
    let rest = trimmed.strip_prefix('/')?;
    let mut parts = rest.split_whitespace();
    let verb_full = parts.next()?;
    let verb = verb_full.split('@').next().unwrap_or(verb_full);
    // Reject pseudo-commands like `//` or `/  hi` where the verb itself is
    // empty or starts with another slash — those are almost always user
    // typos or markdown comments, not commands aimed at the bot.
    if verb.is_empty() || verb.starts_with('/') {
        return None;
    }
    let args: Vec<&str> = parts.collect();
    Some(match verb {
        "help" | "start" => Command::Help,
        "status" => Command::Status,
        "sessions" => {
            let limit = args
                .first()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(10)
                .min(50);
            Command::Sessions { limit }
        }
        "share" => match args.first() {
            Some(id) if !id.is_empty() => Command::Share { id: (*id).to_string() },
            _ => Command::Unknown("usage: /share <session-id>".to_string()),
        },
        "activity" => Command::Activity,
        "screenshot" => Command::Screenshot,
        other => Command::Unknown(format!("/{}", other)),
    })
}

/// What a handler returns. Splitting Text vs Photo lets us pick the right
/// Telegram primitive (sendMessage vs sendPhoto) without each handler having
/// to know.
#[derive(Debug)]
pub enum Reply {
    Text(String),
    /// caption + path to a local image file
    Photo {
        caption: Option<String>,
        path: PathBuf,
    },
}

/// State the handlers read. Trait-shaped so tests can substitute a fake
/// without dragging the whole `~/.i-self/` directory into scope.
#[async_trait::async_trait]
pub trait BotContext: Send + Sync {
    async fn status(&self) -> String;
    async fn list_sessions(&self, limit: usize) -> String;
    async fn share_session(&self, id: &str) -> Result<String>;
    async fn current_activity(&self) -> String;
    async fn capture_screenshot(&self) -> Result<PathBuf>;
}

/// Dispatch a parsed command against a `BotContext`. Pure async function —
/// no Telegram client involved, so tests can drive this directly.
pub async fn dispatch<C: BotContext + ?Sized>(cmd: Command, ctx: &C) -> Reply {
    match cmd {
        Command::Help => Reply::Text(help_text().to_string()),
        Command::Status => Reply::Text(ctx.status().await),
        Command::Sessions { limit } => Reply::Text(ctx.list_sessions(limit).await),
        Command::Share { id } => match ctx.share_session(&id).await {
            Ok(s) => Reply::Text(s),
            Err(e) => Reply::Text(format!("❌ share failed: {}", e)),
        },
        Command::Activity => Reply::Text(ctx.current_activity().await),
        Command::Screenshot => match ctx.capture_screenshot().await {
            Ok(path) => Reply::Photo {
                caption: Some("📸 current screen".to_string()),
                path,
            },
            Err(e) => Reply::Text(format!("❌ screenshot failed: {}", e)),
        },
        Command::Unknown(msg) => Reply::Text(format!("❓ {}\n\n{}", msg, help_text())),
    }
}

fn help_text() -> &'static str {
    "i-self bot commands:\n\
     /status            — what i-self knows about\n\
     /sessions [N]      — list recent agent sessions (default 10)\n\
     /share <id>        — render a session as Markdown and reply with it\n\
     /activity          — current active window + idle state\n\
     /screenshot        — capture and send the screen\n\
     /help              — this message"
}

/// Runtime configuration for the listener. Built from env/config at CLI
/// dispatch time.
#[derive(Debug, Clone)]
pub struct ListenerConfig {
    pub bot_token: String,
    pub allowed_chat_ids: Vec<i64>,
    pub state_dir: PathBuf,
}

impl ListenerConfig {
    /// Build from env. Returns `Err` with a user-friendly message when
    /// required pieces are missing.
    pub fn from_env(state_dir: PathBuf) -> Result<Self> {
        let bot_token = std::env::var("TELEGRAM_BOT_TOKEN").map_err(|_| {
            anyhow!(
                "TELEGRAM_BOT_TOKEN is required. Get one from @BotFather on \
                 Telegram, then export it before running `i-self message listen`."
            )
        })?;
        let allowed_raw = std::env::var("TELEGRAM_ALLOWED_CHAT_IDS").map_err(|_| {
            anyhow!(
                "TELEGRAM_ALLOWED_CHAT_IDS is required for security: a comma-\
                 separated list of chat IDs allowed to issue commands. Send any \
                 message to your bot and run `i-self message listen` once with \
                 a wide-open list to see your chat id, then narrow it down."
            )
        })?;
        let allowed_chat_ids = parse_allowlist(&allowed_raw)?;
        if allowed_chat_ids.is_empty() {
            return Err(anyhow!(
                "TELEGRAM_ALLOWED_CHAT_IDS resolved to an empty list — refusing \
                 to expose `/screenshot` and friends to the world."
            ));
        }
        Ok(Self {
            bot_token,
            allowed_chat_ids,
            state_dir,
        })
    }
}

fn parse_allowlist(raw: &str) -> Result<Vec<i64>> {
    let mut out = Vec::new();
    for piece in raw.split(',') {
        let trimmed = piece.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed: i64 = trimmed
            .parse()
            .with_context(|| format!("`{}` is not a valid chat id", trimmed))?;
        out.push(parsed);
    }
    Ok(out)
}

/// Long-polling loop. Returns when the user hits Ctrl+C (or another shutdown
/// signal arrives). The state file is updated after every successful batch
/// so a crash can resume cleanly.
pub async fn run<C: BotContext + 'static>(
    cfg: ListenerConfig,
    ctx: Arc<C>,
) -> Result<()> {
    let state = ListenerState::load(&cfg.state_dir).await;
    let state = Arc::new(Mutex::new(state));

    info!(
        "i-self bot listening — {} chat(s) allowlisted, resuming from update_id {}",
        cfg.allowed_chat_ids.len(),
        state.lock().await.last_offset
    );

    let shutdown = tokio::signal::ctrl_c();
    tokio::pin!(shutdown);

    loop {
        let offset = state.lock().await.last_offset;
        let next_offset = offset + 1;

        let poll = telegram::get_updates(&cfg.bot_token, next_offset, POLL_TIMEOUT_SECS);
        tokio::pin!(poll);

        let updates = tokio::select! {
            _ = &mut shutdown => {
                info!("shutdown signal received");
                state.lock().await.save(&cfg.state_dir).await.ok();
                return Ok(());
            }
            r = &mut poll => match r {
                Ok(u) => u,
                Err(e) => {
                    warn!("getUpdates failed: {}; retrying in 5s", e);
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    continue;
                }
            }
        };

        for update in updates {
            // Allowlist enforcement first — log noisily on a refused chat so
            // the operator notices a misconfigured bot.
            if !cfg.allowed_chat_ids.contains(&update.chat_id) {
                warn!(
                    "ignoring message from non-allowlisted chat {} (from {:?}): {:?}",
                    update.chat_id, update.from_user, update.text
                );
                // Bump offset anyway so we don't keep polling the same message.
                state.lock().await.last_offset = update.update_id;
                continue;
            }

            // Parse + dispatch + reply.
            let reply = match parse_command(&update.text) {
                Some(cmd) => dispatch(cmd, ctx.as_ref()).await,
                // Non-command messages are ignored silently — replying to
                // every random "hi" creates noise.
                None => {
                    state.lock().await.last_offset = update.update_id;
                    continue;
                }
            };

            if let Err(e) = send_reply(&cfg.bot_token, update.chat_id, update.message_id, reply).await {
                error!("failed to reply to chat {}: {}", update.chat_id, e);
            }

            state.lock().await.last_offset = update.update_id;
        }

        // Persist after every batch so a crash doesn't lose more than one
        // long-poll-window of progress.
        state.lock().await.save(&cfg.state_dir).await.ok();
    }
}

// ---------------------------------------------------------------------------
// Real BotContext implementation against the live i-self runtime
// ---------------------------------------------------------------------------

/// Production `BotContext` — reads from the real `~/.i-self/` directory and
/// uses the existing share / monitor / semantic modules.
pub struct IselfBotContext {
    storage: crate::storage::Storage,
}

impl IselfBotContext {
    pub fn new(storage: crate::storage::Storage) -> Self {
        Self { storage }
    }
}

#[async_trait::async_trait]
impl BotContext for IselfBotContext {
    async fn status(&self) -> String {
        // Pull a few summary facts the user might want from their phone:
        // profile loaded?, embedder backend, share-able session count.
        let mut lines = Vec::new();
        let profile_present = self.storage.load_profile().await.is_ok();
        lines.push(format!(
            "profile: {}",
            if profile_present { "✅ loaded" } else { "❌ none" }
        ));

        let probe = crate::semantic::EmbeddingGenerator::new(
            crate::semantic::SemanticConfig::default(),
        );
        match probe {
            Ok(g) => {
                lines.push(format!(
                    "embedder: {} {}",
                    g.id(),
                    if g.is_semantic() { "(semantic)" } else { "⚠️ degraded" }
                ));
            }
            Err(e) => lines.push(format!("embedder: error ({})", e)),
        }

        let session_count = crate::share::list_all_sessions().len();
        lines.push(format!("agent sessions visible: {}", session_count));
        lines.join("\n")
    }

    async fn list_sessions(&self, limit: usize) -> String {
        let sessions = crate::share::list_all_sessions();
        if sessions.is_empty() {
            return "No sessions found across any provider.".to_string();
        }
        let mut out = String::new();
        for s in sessions.into_iter().take(limit) {
            let when = s
                .started_at
                .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_else(|| "?".to_string());
            let title = s.title_hint.as_deref().unwrap_or("(no title)");
            let imp = if s.imported { " ⤵" } else { "" };
            out.push_str(&format!(
                "[{}] {} ({})  {}{}\n  > {}\n",
                s.provider,
                &s.id.chars().take(20).collect::<String>(),
                when,
                s.message_count,
                imp,
                title.chars().take(60).collect::<String>()
            ));
        }
        out
    }

    async fn share_session(&self, id: &str) -> Result<String> {
        // Render the session as Markdown — Telegram messages are plain text,
        // so the user gets the readable form.
        let session = crate::share::find_session(id).map_err(|e| anyhow!(e))?;
        crate::share::render::render(&session, crate::share::render::RenderFormat::Markdown)
            .map_err(Into::into)
    }

    async fn current_activity(&self) -> String {
        // Lightweight: report the active window title (best-effort across
        // platforms) and a synthetic "now" timestamp. The activity counters
        // live inside a long-running `monitor` process and we shouldn't reach
        // across there from the listener — so we just probe the OS once.
        let active_window = crate::monitor::input::InputTracker::get_active_window()
            .unwrap_or_else(|| "(unknown)".to_string());
        format!(
            "active window: {}\nas of: {}",
            active_window,
            chrono::Utc::now().format("%Y-%m-%d %H:%M:%S UTC")
        )
    }

    async fn capture_screenshot(&self) -> Result<PathBuf> {
        // Use the same screenshot module that `i-self monitor` uses. The
        // capture writes a PNG to ~/.i-self/screenshots/. `capture()` returns
        // `Option<PathBuf>` — `None` happens on platforms where no capture
        // tool is available, so surface that as a real error rather than
        // silently sending nothing.
        use crate::monitor::ScreenshotCapture;
        let dir = self.storage.base_dir().join("screenshots");
        let mut cap = ScreenshotCapture::new(dir, 0)?;
        match cap.capture().await? {
            Some(p) => Ok(p),
            None => Err(anyhow!(
                "no screenshot tool available on this platform — needs \
                 `screencapture` (macOS), `gnome-screenshot` (Linux), or \
                 PowerShell (Windows)"
            )),
        }
    }
}

async fn send_reply(token: &str, chat_id: i64, reply_to: i64, reply: Reply) -> Result<()> {
    match reply {
        Reply::Text(t) => {
            telegram::send_message_typed(token, chat_id, &t, None, Some(reply_to)).await
        }
        Reply::Photo { caption, path } => {
            telegram::send_photo(token, chat_id, &path, caption.as_deref()).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn parse_command_recognizes_basic_verbs() {
        assert_eq!(parse_command("/help"), Some(Command::Help));
        assert_eq!(parse_command("/status"), Some(Command::Status));
        assert_eq!(parse_command("/start"), Some(Command::Help));
        assert_eq!(parse_command("/screenshot"), Some(Command::Screenshot));
        assert_eq!(parse_command("/activity"), Some(Command::Activity));
    }

    #[test]
    fn parse_command_strips_at_mention() {
        assert_eq!(parse_command("/status@my_iself_bot"), Some(Command::Status));
        assert_eq!(parse_command("  /help@whatever  "), Some(Command::Help));
    }

    #[test]
    fn parse_command_handles_arguments() {
        assert_eq!(
            parse_command("/sessions 25"),
            Some(Command::Sessions { limit: 25 })
        );
        assert_eq!(
            parse_command("/sessions"),
            Some(Command::Sessions { limit: 10 })
        );
        // Limit clamped to 50.
        assert_eq!(
            parse_command("/sessions 9999"),
            Some(Command::Sessions { limit: 50 })
        );
        assert_eq!(
            parse_command("/share abc-123"),
            Some(Command::Share { id: "abc-123".to_string() })
        );
    }

    #[test]
    fn parse_command_returns_none_for_non_commands() {
        assert_eq!(parse_command("hi there"), None);
        assert_eq!(parse_command(""), None);
        assert_eq!(parse_command("// not a command"), None);
    }

    #[test]
    fn parse_command_share_without_id_explains_usage() {
        match parse_command("/share").unwrap() {
            Command::Unknown(msg) => assert!(msg.contains("usage")),
            other => panic!("expected Unknown, got {:?}", other),
        }
    }

    #[test]
    fn parse_command_unknown_verb_echoes_back() {
        match parse_command("/foo bar baz").unwrap() {
            Command::Unknown(msg) => assert_eq!(msg, "/foo"),
            other => panic!("expected Unknown, got {:?}", other),
        }
    }

    #[test]
    fn parse_allowlist_handles_whitespace_and_negative_ids() {
        // Telegram group ids are negative. Our parser must accept them.
        let v = parse_allowlist(" -100123, 456 , 789").unwrap();
        assert_eq!(v, vec![-100123, 456, 789]);
    }

    #[test]
    fn parse_allowlist_rejects_garbage() {
        assert!(parse_allowlist("not-a-number").is_err());
        assert!(parse_allowlist("1, 2, banana").is_err());
    }

    #[tokio::test]
    async fn listener_state_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let state = ListenerState { last_offset: 12345 };
        state.save(dir.path()).await.unwrap();
        let loaded = ListenerState::load(dir.path()).await;
        assert_eq!(loaded.last_offset, 12345);
    }

    #[tokio::test]
    async fn listener_state_returns_default_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = ListenerState::load(dir.path()).await;
        assert_eq!(loaded.last_offset, 0);
    }

    /// Mock context that records which methods were called. Lets us verify
    /// dispatch routes commands to the right handler without touching disk
    /// or the real i-self state.
    struct FakeCtx {
        calls: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl BotContext for FakeCtx {
        async fn status(&self) -> String {
            self.calls.fetch_add(1, Ordering::SeqCst);
            "STATUS".to_string()
        }
        async fn list_sessions(&self, limit: usize) -> String {
            self.calls.fetch_add(1, Ordering::SeqCst);
            format!("SESSIONS limit={}", limit)
        }
        async fn share_session(&self, id: &str) -> Result<String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(format!("SHARE {}", id))
        }
        async fn current_activity(&self) -> String {
            self.calls.fetch_add(1, Ordering::SeqCst);
            "ACTIVITY".to_string()
        }
        async fn capture_screenshot(&self) -> Result<PathBuf> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            // Return a path that doesn't need to exist for dispatch tests —
            // `dispatch` doesn't read the file, only `send_reply` does.
            Ok(PathBuf::from("/tmp/iself-fake-screenshot.png"))
        }
    }

    fn fake() -> FakeCtx {
        FakeCtx {
            calls: AtomicUsize::new(0),
        }
    }

    #[tokio::test]
    async fn dispatch_status_returns_text() {
        let ctx = fake();
        let r = dispatch(Command::Status, &ctx).await;
        match r {
            Reply::Text(t) => assert_eq!(t, "STATUS"),
            _ => panic!("expected Text"),
        }
    }

    #[tokio::test]
    async fn dispatch_screenshot_returns_photo() {
        let ctx = fake();
        let r = dispatch(Command::Screenshot, &ctx).await;
        match r {
            Reply::Photo { path, .. } => assert_eq!(path, PathBuf::from("/tmp/iself-fake-screenshot.png")),
            _ => panic!("expected Photo"),
        }
    }

    #[tokio::test]
    async fn dispatch_share_passes_id_through() {
        let ctx = fake();
        let r = dispatch(Command::Share { id: "xyz".into() }, &ctx).await;
        match r {
            Reply::Text(t) => assert_eq!(t, "SHARE xyz"),
            _ => panic!("expected Text"),
        }
    }

    #[tokio::test]
    async fn dispatch_unknown_includes_help() {
        let ctx = fake();
        let r = dispatch(Command::Unknown("/nope".into()), &ctx).await;
        match r {
            Reply::Text(t) => {
                assert!(t.contains("/nope"));
                assert!(t.contains("/status"), "should include help text");
            }
            _ => panic!("expected Text"),
        }
    }

    #[tokio::test]
    async fn dispatch_help_doesnt_call_context() {
        let ctx = fake();
        let _ = dispatch(Command::Help, &ctx).await;
        assert_eq!(ctx.calls.load(Ordering::SeqCst), 0);
    }
}
