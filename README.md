# Token Sidebar

A Windows sidebar that shows how much of your 5-hour and weekly Claude, Gemini and GPT Astra limits you have used, and the projects you are working on in Claude Code.

## Use
- Hover over the black tab on the right edge of the main screen. Its dot turns amber when a limit reaches 80% and red at 95%.
- The top three rings are Claude, Gemini and GPT Astra. Each shows its 5-hour limit; hover for the weekly one. The rings below are the projects you used in the last 7 days. A green dot means Claude is working there now.
- Hover over a ring for details. Click it to pin the card.
- The gear opens the full window: all projects, active time per day, and preferences.
- The **Agent Monitor** is a small pill that counts your running agents. Click it for who is working, waiting or needs input, and what finished recently. Drag it anywhere. It stays on top by default. In Preferences, turn on **Keep Agent Monitor in the background** to let other windows cover it. Drag an edge or corner of the open card to resize it, and double-click its bottom-right grip to go back to the automatic size. Turn it off with its ✕, the tray menu or Preferences.
- The tray icon has Show, Agent Monitor, Settings and Quit.

## Where the numbers come from
- **Limits** are the percentages T3 Code caches in `~/.t3/caches` for each provider. For Claude, Claude Code's status line is a second source, and the newer reading wins. Connecting adds a `statusLine` entry to `~/.claude/settings.json` and makes a backup beside it first. They update when Claude Code replies, so use on claude.ai or another PC shows after your next reply here.
- **Active time and share** are estimates from the logs in `~/.claude/projects`. Pauses over 10 minutes are not counted. Share compares your projects and is not part of the official limit.
- **The Agent Monitor** reads T3 Code's database, `~/.t3/userdata/statev2.sqlite`, read-only, plus `~/.claude/sessions` and the process list for Claude Code and Codex CLIs run outside T3 Code. A Codex CLI is only listed as open, because nothing says whether it is busy.
- **Working now** comes from `~/.claude/sessions`, which Anthropic does not document, so a Claude Code update could break it.

Nothing is sent anywhere, and the logs are never changed. Settings and the latest percentages are in `%APPDATA%\dev.tokensidebar.app`.

Before you uninstall, choose Disconnect in the full window. Otherwise the Claude Code status line stays blank.

## Build
Needs Node, Rust (MSVC) and the Microsoft C++ Build Tools. Build outside OneDrive, so it does not sync the build output:

1. Copy this folder, without `node_modules`, `dist` and `src-tauri/target`, to a local folder and open a terminal there.
2. Run `npm ci`.
3. Run `npm test`, then `npm run build`, then `cargo test --manifest-path src-tauri/Cargo.toml`.
4. Run `npm run tauri build`. The installer is written to `src-tauri/target/release/bundle/nsis`.
