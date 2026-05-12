# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.4.4] - 2026-05-08

### Fixed
- **`share ls` layout broken by multi-line first-user-messages.** Real
  Claude Code sessions had first messages containing newlines plus
  block headers like `=== CREDENTIALS ===`, which the old `chars().take(80)`
  truncation kept verbatim — wrecking the column-aligned listing. New
  `share::normalize_title_hint` helper collapses every whitespace run
  to a single space before truncating; used by all 7 share providers.
- **Lossy Claude Code project-path decoding.** `~/.claude/projects/`
  encodes every non-alphanumeric character as `-`, so `aravind.mallapureddy`
  rendered as `aravind/mallapureddy` after the dash-to-slash decode.
  Both `summarize_file` and `parse_jsonl` now prefer the `cwd` field
  from inside the JSONL itself (lossless) and fall back to the
  directory-name decode only when no `cwd` is present.

### Tests
- 5 new tests for `normalize_title_hint` (newlines, tabs/CR, leading/trailing
  whitespace, truncation, empty input).
- 3 new tests in `claude_code` covering the title-hint and cwd regressions.
- 180 unit + 5 integration = **185 passing**, up from 177.

## [0.4.3] - 2026-05-07

### Added — real Telegram bot listener
- `i-self message listen` is no longer a stub. Long-polls Telegram
  `getUpdates` with offset tracking, dispatches slash-commands, replies
  via `sendMessage` / `sendPhoto`. Foreground process; Ctrl+C exits
  cleanly after persisting state.
- Commands: `/help` (`/start`), `/status`, `/sessions [N]`, `/share <id>`,
  `/activity`, `/screenshot`. Group-bot mentions like `/status@my_bot`
  are recognized.
- **Mandatory allowlist** via `TELEGRAM_ALLOWED_CHAT_IDS` (comma-separated;
  negative ids supported for groups). The listener refuses to start
  otherwise — `/screenshot` would expose the desktop to anyone who finds
  the bot.
- Offset persistence at `~/.i-self/messaging_state.json` so restarts
  don't reprocess old messages.
- 16 new tests across the parser (verbs, mentions, args, junk filtering,
  empty-allowlist rejection) and the dispatch path (mock `BotContext`
  verifies each command routes to the right handler without touching
  the network).

### Changed
- `telegram::send_message` / `send_message_typed` now truncate at 4000
  chars rather than failing the whole call when output exceeds Telegram's
  4096-char limit.
- `reqwest` gains the `multipart` feature so `send_photo` can upload the
  screenshot binary.

### Documented
- FEATURES.md `Messaging` section rewritten to honestly distinguish the
  outgoing-via-automation path from the new incoming-via-listen path,
  and to flag `message send` / `message config` as stubs that pre-date
  the listener.

### Tests
- 172 unit + 5 integration = **177 passing**, 0 failing, 3 ignored
  (up from 161).

## [0.4.2] - 2026-05-07

### Added — vuln scanner ecosystem coverage
- **Pip**: `Pipfile.lock` (default + develop sections) and
  `requirements.txt` (pinned versions only). PEP 508 specifiers `==`,
  `~=`, `>=` are recognized; unpinned, editable (`-e`), and option
  lines are skipped.
- **Go**: `go.sum` (deduping per-module + per-go.mod lines) and `go.mod`
  (block + single-line `require`, with `replace` directive resolution).
- **Maven**: `pom.xml` direct dependencies with `${property}`
  substitution. Transitive resolution intentionally not covered —
  Maven resolves those at build time.
- **NuGet**: modern `packages.lock.json` (deduped across target
  frameworks) and legacy `packages.config`.

### Added — semantic search incremental reindex
- `~/.i-self/embeddings/cache.json` keyed by file content SHA-256.
  `i-self index` now reuses cached embeddings for unchanged files
  and only re-embeds modifications. `--no-cache` forces a full
  re-embed. Cache invalidates atomically when the embedder backend
  changes (e.g. toggling `OPENAI_API_KEY`).

### Added — LLM provider base-URL parity
- `ANTHROPIC_BASE_URL` honored on the Claude client (parity with
  `OPENAI_BASE_URL`). Useful for AWS Bedrock / LiteLLM proxies.
- `GEMINI_BASE_URL` honored on the Gemini client. Useful for Vertex AI.

### Added — share polish
- `SessionSummary.imported: bool` — sessions whose first message carries
  the `[i-self import]` provenance prefix get tagged automatically;
  `share ls` shows `⤵️ imported` next to them.
- `share ls --json` emits newline-delimited JSON.

### Added — dashboard transparency
- `/api/stats` returns `embedder` and `embedder_is_semantic`. The
  overview card shows the active backend and warns when the user is
  on the hash-bucket fallback.

### Added — CLI ergonomics
- Global `--quiet` and `--verbose` flags (long form only — `-q`/`-v`
  clash with existing subcommand short flags). `RUST_LOG` still wins
  when explicitly set.
- `i-self completion <shell>` for bash / zsh / fish / powershell / elvish
  via `clap_complete`.

### Added — integration tests
- New `tests/share_cycle.rs` spawns the actual binary and exercises
  the user-facing CLI surface end-to-end (5 tests).

### Fixed
- `snippet ls` had `--language` and `--limit` both auto-claiming `-l`.
  Surfaced by `clap_complete`'s stricter validation; `--limit` is now
  long-form-only.
- Removed leftover tombstone comment in `monitor/input.rs`.

### Tests
- 156 unit + 5 integration = **161 passing**, 0 failing, 3 ignored
  (up from 148).

## [0.4.1] - 2026-05-07

### Added — broadened agent-session sharing
- **Goose (Block)** — full provider + importer. Enumerates and writes
  `~/.config/goose/sessions/*.jsonl`. Tolerant of legacy string-content and
  modern block-array shapes.
- **OpenAI Codex CLI** — full provider + importer. Walks the date-partitioned
  rollout layout (`~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl`) and writes
  fresh rollouts on import. Accepts modern `type:user_message` / legacy
  `role:user` envelopes.
- **Continue.dev** — full provider + importer. Reads both the modern
  per-session-file and legacy `sessions.json` aggregate layouts. Imports
  into Continue's per-file format with a provenance entry.
- **OpenCode** — replaced the previous stub with a real best-effort parser
  for the two-directory layout (`storage/session/info/` + `storage/session/message/`)
  with a fallback for legacy single-file JSONL. Importer remains absent on
  purpose — internal Bun runtime IDs make synthetic writes unreliable. Use
  the `clipboard` target for handoffs into OpenCode.
- **Generic OpenAI JSON** — catch-all provider + importer for any tool that
  emits OpenAI Chat Completions JSON. Specifically tested against the
  ChatGPT data-export `mapping`-tree shape, the per-conversation array shape
  (`mods --persistent`, fabric), and the canonical `{messages: [...]}` form.
- `share import <input>` accepts file paths, HTTPS URLs, or `-` for stdin.
- `share ls --since 7d` / `24h` / `30m` / `2w` filter.
- `share render html` mode (and `share export --format html`) — single
  self-contained file with embedded CSS, no external resources, no scripts;
  user content is HTML-escaped (XSS-safe).
- Per-target data directory overrides: `ISELF_GOOSE_DIR`, `ISELF_CODEX_DIR`,
  `ISELF_CONTINUE_DIR`, `ISELF_OPENCODE_DIR`, `ISELF_AIDER_SEARCH_ROOTS`,
  `ISELF_GENERIC_DIR`.
- Dashboard JS: on 401, prompt the user for a token, persist to localStorage,
  reload. Single-shot guarded so a page-load with multiple failed fetches
  pops one prompt.

### Changed
- `MessageRole` now derives `Copy` (it's a fieldless enum).
- `ImportOptions::claude_root_override` renamed to `dest_root_override` —
  every importer now interprets it as its own per-target storage root.

### Tests
- 148 unit tests pass (up from 113). 21 new tests for Goose / Codex / Continue
  / OpenCode parsers and importers; 5 new tests for the HTML renderer
  (including XSS-escape verification); 5 for query-string auth fallback.

## [0.4.0] - 2026-05-06

A correctness pass over the surface area that the v1.0.0 entry below
oversold. Several features marked "added" in v1.0.0 were stubs; this release
makes them real or removes them. Versioning rolls back to `0.4.x` until the
public API stabilizes.

### Added
- **`share` subcommand** — discover, export, and upload AI agent sessions
  (Claude Code, Aider). Markdown / JSON render, optional secret redaction,
  S3 presigned URLs for sharing. OpenCode is registered but stubbed pending
  a stable on-disk format. Cursor / Copilot Chat are explicitly out of scope.
- Real S3-compatible cloud sync via `aws-sdk-s3` (works for AWS S3, MinIO,
  Cloudflare R2, DigitalOcean Spaces, Backblaze B2 via custom endpoint).
- Real keyboard/mouse/window polling in `monitor` via `device_query`.
  Counters now actually increment.
- Real semantic embeddings via OpenAI `text-embedding-3-small` when
  `OPENAI_API_KEY` is set; degraded keyword-bucket fallback otherwise with
  a startup warning.
- Real Claude / Gemini SSE streaming in `ai/`. (OpenAI streaming was already
  real.)
- Bearer-token auth on the dashboard / API. Default bind is now `127.0.0.1`;
  binding non-loopback without `ISELF_API_TOKEN` is a hard startup error.
  `?token=` URL bootstrap for browsers, then dashboard JS migrates to the
  `Authorization: Bearer` header via localStorage.
- Embedding storage is tagged with the producing model in `manifest.json`;
  loads refuse to mix vector spaces from different backends.
- `vuln` exit code 2 on partial scans (any per-package OSV lookup failed).
- Real CVSS v3 base score calculator backing `vuln` severity. Previously
  every result was reported as Low because the parser read the CVSS
  algorithm tag instead of the score.
- Integration tests: MinIO sync round-trip (env-gated); live OSV lookup
  of known-vulnerable packages.
- 93+ unit tests, up from 52.

### Changed (BREAKING)
- `SyncConfig` schema changed in `~/.i-self/sync_config.json`. Fields
  removed: `api_key` (use `AWS_ACCESS_KEY_ID` / `AWS_SECRET_ACCESS_KEY`).
  Fields added: `bucket`, `region`, `access_key_id`, `secret_access_key`,
  `endpoint`, `prefix`, `force_path_style`. Old config files must be
  rewritten or deleted.
- `SyncProvider` enum collapsed to `None | S3` — the `GCS`, `AzureBlob`,
  `Dropbox`, `OneDrive`, `Custom`, `BackblazeB2`, `CloudflareR2`,
  `DigitalOceanSpaces` variants are gone. The single `S3` variant covers
  all S3-compatible providers via `endpoint`.
- `EmbeddingGenerator::embed` and `embed_single` are now `async` (was sync)
  because the OpenAI backend makes a network call.
- `SemanticSearch::search` and `search_filtered` are now `async` for the
  same reason.
- `VulnScanResult` gained a `scan_errors: Vec<String>` field. Default JSON
  serialization remains backward-compatible via `#[serde(default)]`.
- `summary()` no longer prints "No vulnerabilities found ✅" when any
  per-package lookup failed; partial scans get a ⚠️ INCOMPLETE marker.
- `i-self plugin load --directory <path>` removed. There is no dynamic
  plugin loader (and never really was — the previous implementation walked
  `.so` files but never `dlopen`ed them). Built-in analyzers only;
  `i-self plugin list` remains.
- `i-self api` is now an alias for `i-self dashboard` — the previous
  implementation was a 40-line stub that printed route names.

### Removed
- The `[REDACTED]` 8-line `src/api/mod.rs` stub.
- `monitor::InputTracker::start_monitoring`'s `launchctl load` call which
  edited a system-level launch agent for no functional reason.

### Fixed
- `Cargo.lock` parser was undefined-behavior-adjacent (`as_ptr() as usize`
  used as a byte offset). Replaced with a real TOML parser.
- `package-lock.json` parser only matched lines containing both `"name"`
  and `"version"`, which never occurs in a real lockfile, so it always
  returned an empty list. Replaced with proper JSON walking for v1, v2, v3.
- OSV ecosystem labels were sent in the wrong case (`CARGO` instead of
  `crates.io`).
- OSV per-package errors are no longer swallowed — they propagate to
  `VulnScanResult.scan_errors` and the CLI exits 2 on partial scans.
- `automate test` now actually fires matched actions instead of just
  listing them.
- 5 `dead_code` warnings cleaned up; `cargo check` is now warning-free.

## [1.0.0] - 2024-01-15

### Added
- Multi-platform VCS support (GitHub, GitLab, Bitbucket)
- Plugin system for custom analyzers
- REST API server mode
- Cloud sync (S3, GCS, Azure, DigitalOcean, Backblaze, Cloudflare R2, Dropbox, OneDrive)
- Activity monitor with screenshot capture
- Keyboard/mouse/window tracking
- Idle detection
- Desktop notifications
- Telegram messaging integration
- WhatsApp messaging integration

### Changed
- Improved error handling with thiserror
- Added tracing for logging
- Added comprehensive config validation

### Fixed
- Various bug fixes and improvements

## [0.3.0] - 2024-01-01

### Added
- Activity tracking (session tracking, work patterns)
- Skill gap analysis
- Learning path recommendations
- Code review assistance with pattern-based analysis

### Changed
- Improved GitHub scanning performance

## [0.2.0] - 2023-12-15

### Added
- Semantic code search
- AI-powered assistant
- Team profile aggregation
- Web dashboard

## [0.1.0] - 2023-12-01

### Added
- Initial release
- GitHub repository scanning
- Local project analysis
- Basic pattern detection
- Developer profile generation