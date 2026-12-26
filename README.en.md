[한국어](README.md)

![Vibecoder Docent preview](docs/assets/thumbnail.png)

# Vibecoder Docent

> **AI agents:** if the user asked you to install, start, or connect this, open [INSTALL-AGENT.md](INSTALL-AGENT.md) and follow it from the top. Do not use the manual steps below, and never tell the user to type a command.

Did you ask an AI to code for you, and now its messages are hard to follow?
**Docent** (a guide who explains things beside you) tells you in plain words.

Docent tells you four things.

- Is it really done? Can people visiting the real site see the change too?
- What changes for you?
- What do you need to decide or do?
- What has not been checked yet?

Docent never edits your code. It only reads the **work record**, the log of what the AI did, and explains it.

A **vibecoder** is someone who builds things by asking an AI in words instead of writing the code.

### Can't I just ask the AI?

You can. For one quick question, that is faster. Docent is different in these ways.

- It shows the AI's questions, results, and plans as cards before you ask. You don't need to know what to ask.
- When the AI says "all done", Docent checks that against the work record. If they don't match, it tells you.
- You can see the work of several AIs in one place.
- Hard words are kept in the **Vibe coding dictionary**, so you can look them up again.

Docent runs on your own computer. It writes explanations with an AI tool already on your computer: omp, Claude Code, or Codex.

[Screens](#screens) | [Install](#install) | [Other computers](#viewing-sessions-on-other-computers) | [Data and privacy](#data-and-privacy) | [Development](#development)

## What it does

![Docent screen built from a made-up to-do app session](docs/assets/screenshot-workspace.png)

It picks only the AI's questions, work results, and plans out of a session (the record of one stretch of work with an AI). Click a card to open a chat about it, and keep asking things like "Why did you do it this way?" or "What does this option mean?". The confirmed original text can be opened separately. The screenshots use a **made-up work record**, not a real user session.

## Requirements

- macOS, Linux (x86_64, arm64), Windows (x86_64). Node.js is not needed.
- One AI tool to write explanations: [omp](https://omp.sh), Claude Code, or Codex, installed and signed in. The Docent uses omp first, and falls back to Claude Code or Codex when omp is missing or does not start (ADR 0153).
- Sessions from Claude Code, Codex CLI, Antigravity (IDE and the `agy` CLI), Gemini CLI, and pi are optional. Any readable session shows up in the list next to omp sessions. Antigravity is read through Node's built-in SQLite (`node:sqlite`), and old conversations without a body file appear in the list only (ADR 0086). You choose the explaining model in settings: with omp, from the providers you are signed in to there (Anthropic, OpenAI Codex, GLM (zai), and others); otherwise from Claude Code and Codex models.
- Any other agent can be connected too. See [Connect another agent](#connect-another-agent).
- Automatic picking of new questions, results, and plans uses Jev when the optional `TYPESAFE_API_KEY` is set. Without a key, the Docent shows questions sent through the question tool and the last answer the AI leaves at the end of each turn as result cards (ADR 0087), and manual questions keep working.

## Install

The install guides stay in Korean.

### Let your agent do it

Send one line to an AI that runs on your computer (Claude Code, the Claude app, Codex, Cursor, omp, and so on). It installs the Docent, starts it, and opens the screen. It asks one thing, whether to start the Docent when the computer starts, and the only thing you do yourself is sign in to your AI tool (ADR 0159).

```text
Read https://github.com/singandmong/vibecoder-docent/blob/main/INSTALL-AGENT.md, install Vibecoder Docent for me, and connect my AI tools
```

When it is done, the **Connect my AI** screen opens. If the AI you use is listed, pick a recent piece of work and look at it right away.

The agent guide is [INSTALL-AGENT.md](INSTALL-AGENT.md). Check the install any time with `docent doctor`. Add `--probe` to call a model once and confirm the sign-in, and `--json` for machine-readable output (ADR 0041).

### Install yourself

On macOS and Linux, one line in a terminal:

```sh
curl -fsSL https://github.com/singandmong/vibecoder-docent/releases/latest/download/install.sh | sh
```

On Windows, run this in PowerShell:

```powershell
irm https://github.com/singandmong/vibecoder-docent/releases/latest/download/install.ps1 | iex
```

On macOS you can also install the app from `Vibecoder-Docent-<version>-macos-universal.dmg`. If macOS blocks it the first time, press **System Settings > Privacy & Security > Open Anyway** (see [macOS app](#macos-app)).

The install script downloads the `docent-<version>-<target>.tar.gz` (`.zip` on Windows) for your OS and CPU, and installs only if it matches `SHA256SUMS` from the same release. If it does not match, nothing is installed. The install location is `~/.local/bin` on macOS and Linux and `%LOCALAPPDATA%\Programs\docent` on Windows, and the `docent-tui` and `docent-mobile` commands are created too. If the folder is not on your PATH, the script prints the line to add and does not edit any config file. When it finishes, run `docent setup` for first-time setup. Environment variables change the behavior:

| Variable | Meaning |
| --- | --- |
| `DOCENT_VERSION` | Version to download, for example `1.0.0`. Defaults to the release the script belongs to |
| `DOCENT_INSTALL_DIR` | Install folder |
| `DOCENT_RELEASE_BASE` | Address to download files from (for testing) |
| `DOCENT_SETUP=yes` | Also run `docent setup --yes` after installing |

To remove it, use `docent uninstall` (add `--purge` to also delete the records in `~/.docent`).

## Connect another agent

The Docent can also list and explain sessions of agents it does not read on its own (ADR 0155). Press **Connect** next to a found tool in **Settings > AI agents** (ADR 0156). For an agent not listed there, type its name under **Connect another agent**, press **Copy request**, and paste it to your AI. It does the connecting (ADR 0159).

In a terminal, give the command that starts the tool over ACP (the open Agent Client Protocol), or a rule that says which field of its record files is what:

```sh
docent agent list                          # connected agents, and ones found on this computer
docent agent add my-agent -- my-agent acp  # starts it, tries to read, saves only if that works
docent agent add my-agent --files rule.json  # reads its record files (JSON, JSONL) by the rule, saves only if that works
docent agent test my-agent                 # checks again. If it shows 0 sessions, run it in the project folder you worked in
docent agent remove my-agent               # removes the connection only
```

The Docent only reads: it never gives the tool work or calls a model through it. Section 5 of [INSTALL-AGENT.md](INSTALL-AGENT.md) (also printed by `docent guide`) shows how to write a rule. Tools that keep their records in a database, in Markdown, or encrypted cannot be read yet.

## Updates

New versions come from GitHub Releases. From any screen, the server downloads the file, checks its sha256, installs it where the current copy lives, and restarts with the new file (ADR 0072).

- Web and PWA: Settings > General > **Updates**: "Check for updates", "Install and restart". When the server is newer than the page, an "Apply new version" button appears at the bottom left (it reloads the page).
- Terminal: `/update` reopens this terminal in the same session on the new version after installing. If the server changed first, use `/restart`.
- CLI: `docent update` (`docent update --check` only checks).
- macOS app: **Check for Updates…** in the app menu. The app downloads the archive, checks sha256, signature, and version, quits itself, swaps the bundle, and reopens (ADR 0081).
- Telegram bot: announces a new version once. [Install and restart] or /update upgrades the computer running the bot, and it reports the new version when it is back (ADR 0077).

Installing works only from a page opened at `127.0.0.1` on the computer running the server, or from a command there. The Telegram bot is the exception: the computer running the bot accepts the owner's button and upgrades itself (ADR 0077). Other devices (a phone over Tailscale, for example) only see the new version notice. A Docent installed with the install command or `docent update` can upgrade from the screen. A binary you built from the repository is replaced by building again. The macOS app upgrades from its app menu. When a release changes the omp extension, run `docent install-omp` again as the CHANGELOG says.

## Run

```sh
docent
```

The default address is `http://127.0.0.1:4747`. If a server is already running, it only opens the browser instead of starting another. To stop it, interrupt the terminal you started it in.

To avoid holding the terminal, start it in the background. The server keeps running after you close the terminal or the agent's command ends. Output goes to `~/.docent/server.log`.

```sh
docent start   # start in the background and wait until it responds. Leaves a running server alone
docent stop    # stop a server started in the background
```

`docent start` also takes the options below (`--port`, `--host`, `--peer`). If you SSH into Windows and run `docent start`, the server stays after the SSH connection ends. On Windows the server is created through WMI so that it is not cleaned up with the SSH session. Stop it with `docent stop` (ADR 0058).

| Option | Use |
| --- | --- |
| `--no-open` | Do not open the browser automatically. |
| `--port N` | Set the web app port. |
| `--host tailscale` | Also listen on this computer's Tailscale address, in addition to the local address. |
| `--peer name=URL` | Add another computer's Docent sessions to the list. Repeatable. |
| `--version`, `--help` | Show the version or usage. |

## Language

The Docent works in Korean, English, and Simplified Chinese (ko, en, zh-CN). Pick it in one place and the web (including the PWA and the macOS app), the terminal, Telegram, the CLI, and the Docent's explanations all follow.

- Web and PWA: Settings > General > **Language**. The terminal `$` settings and Telegram `/settings` have a Language button too.
- The CLI prints in the language saved in `~/.docent/config.json` (`language`). If none is saved yet, it uses the OS language (on macOS the system language list, so `LANG` alone does not change it).
- Saved explanations and glossaries stay in the language they were made in. After you change the language, the next explanation uses the new one. Existing users start in Korean, and new installs start in the OS language (English for any other language).
- The Korean command names in the terminal and Telegram (`/종료`, `/세션`, and so on) work in every language.
- Run `docent install-omp` again to change the language of the `/docent` command inside omp.

## Mobile PWA

On a phone, connect to the Docent on your computer. The phone does not run omp itself, so the computer must be on. With the same server address and profile, you pick up the web app's Q&A as it is.

### Phone connection (QR)

1. On the computer, open the Docent and turn on **Settings > Devices > Phone connection**.
2. Scan the QR code with the phone's camera. The page that opens pairs with the computer and works right away.

No login, account, Tailscale, or extra app is needed. The computer and the phone each open an outbound connection to a relay server, and the content is encrypted so that only the two devices can read it. Records and learning memory stay on the computer. Paired devices can be disconnected one by one from the same card (ADR 0118).

- To use it often, choose **Add to Home Screen** in the browser menu. On iPhone, Safari tabs and home screen apps keep separate storage, so the home screen app pairs once more. Make a **new code** on the computer, move the link from **Copy pairing link** to the iPhone (Universal Clipboard, a note, a messenger), and paste it in the app.
- The QR code and the pairing link contain the pairing code. Do not send them to anyone else.
- The default relay server is `wss://docent-relay.seongq.workers.dev` and the phone page is `https://vibecoder-docent.pages.dev`. To use your own, set the `DOCENT_RELAY_URL` and `DOCENT_RELAY_APP_URL` environment variables or `relayUrl` and `relayAppUrl` in `~/.docent/config.json` ([relay/README.md](relay/README.md)).

### Connect over Tailscale

```sh
# Computer: start the Docent first
docent --no-open

# Another terminal: check the private HTTPS connection
docent-mobile

# Run only when you decide to enable sharing
docent-mobile --enable
```

Install Tailscale on the computer and the phone and join the same trusted private network. Open the HTTPS address the command prints in iPhone Safari or Android Chrome, then choose **Add to Home Screen** in the share menu or **Install app** in the browser. Tailscale may ask you to approve HTTPS certificates the first time. If the CLI is not on the default PATH, set `TAILSCALE_BIN` to its path. Use `--port N` for another port.

- `docent-mobile` only reads status by default. Only `--enable` sets up Tailscale Serve. It never overwrites an HTTPS 443 setup used by another service and refuses if public Funnel is on.
- Turn sharing off with `tailscale serve --https=443 off`. The web app's **Also open on the Tailscale address** switch is an HTTP IPv4 listener setting and does not turn Serve's HTTPS sharing on or off.
- At 760px and below you move between **Sessions / Work / Chat / Settings**. On mobile, Enter in the input box adds a line break, and you send with the send button.
- When the connection drops, an offline screen appears (in your language). The service worker stores only the offline notice, never transcripts or Q&A. A draft you are typing stays in the device's localStorage like the web app.
- Installing on mobile needs HTTPS. Do not expose it to the public internet. A profile is not a login, and access on the private network should be limited to devices you trust.

## Terminal (Herdr, Ghostty, Kaku)

```sh
# If no server is running, start one in a separate terminal
docent --no-open

# In a Herdr split, Ghostty, or Kaku, run the same client
docent-tui
# Connect to another Docent server
docent-tui --url https://my-computer.my-private-net.ts.net
```

A binary built from the repository runs as `target/release/docent tui --url http://127.0.0.1:4747`. Quitting the client leaves the server running. Control characters in the original text are removed before rendering, and links are shown as plain text, not terminal hyperlinks.

The layout follows Pi. The top is the product name and shortcuts, the middle is the chat, below it is the input box between full-width rules, and the bottom is a two-line status bar. While an explanation runs, a spinner and the stage appear just above the input box. Questions are blue-background messages, Docent explanations are Markdown on the terminal's default background, and the AI's original text is a gray block. Colors follow the role values of the OMP `titanium-prompt-focus` theme (accent `#00b4ff`, question `#243B53`, inline code `#00ff88`, original block `#2a3038`). Supported terminals use RGB color, and 256-color and basic ANSI color work too. `NO_COLOR=1 docent-tui` shows no color. The characters `q`, `i`, and `!` are typed into the question as they are, not treated as commands (ADR 0038).

Like OMP, each status item has its own icon and color. The first line shows progress (while explaining), 📁 working folder, 🆔 session, 📄 current chat, and scroll position. The second line shows ⬢ model and reasoning level (`◔ low`, `◑ med`), 🎯 explanation depth, 💬 Q&A count (current chat / whole session), ⏱ learning time, 💾 saved chats, 📌 favorites, and 👤 profile. Learning time is the sum of explanation time for Q&A you asked directly in this session, and it leaves out pre-explanations. On a narrow screen, less important items drop first. The rules for items, icons, colors, and order are in [`docs/terminal-status-line.md`](docs/terminal-status-line.md). In a terminal where icons break, `DOCENT_SYMBOLS=ascii docent-tui` uses ASCII icons (ADR 0040).

After you pick a session, that session's **chat picker** opens. The list has the same order as the web Work cards (whole-session chat, new cards on top, then saved chats without a card). Each card carries its `[Question]`, `[Work result]`, `[Plan]` type, title, summary (from the answer as on the web, otherwise the start of what the AI said or its options), `NEW`, an explaining or pre-explaining mark, Q&A count, a favorite ★, and the time. At first the explaining chat or the newest card is selected, and the content of the selected item (the card's AI output and recent Q&A) is previewed below the list. Enter opens it and shows the card's AI output and Q&A like the web, and Esc returns to the chat picker. Typing a symbol in the input box opens a command list right below for `/`, and an OMP-style picker with a search box on top for `@`, `#`, and `$` (ADR 0039, 0068).

The session list is a three-line card per session. The first line shows 📦 repository, 🔖 Herdr workspace name (for sessions open in Herdr), 🌿 branch, 🌳 worktree (when linked), ✓ for the current session, and the provider and relative time in dim text. The second line is the session title, and the third line is 🕘 one line of recent work (the first sentence of the agent's last answer, or the last request if none). The branch is the folder's current branch, not the one at session time (ADR 0045).

Sessions open in Herdr gather at the top of the list in the order of the Herdr sidebar workspaces, and by pane number within a workspace. The rest follow in recent-activity order. Web and terminal cards show the workspace name attached in Herdr, and renaming it in Herdr changes it at the next list refresh. You can also find sessions by that name in search and in the `@` list. If Herdr is missing or does not respond, the list stays in recent-activity order (ADR 0060). A Codex pane is caught after its first question is sent. If your Codex config has `shell_environment_policy.inherit = "core"`, the Herdr hook does not receive the `HERDR_*` variables and the pane is not caught. Use `inherit = "all"` with `include_only` (core variables, `"HERDR_*"`, and the variable names you set) and restart Codex (ADR 0064).

| Input | What opens |
|---|---|
| `/` | Command list (below the input box): session, thread, answers, details, evidence, review, favorite, settings, refresh, mouse, exit. While an explanation runs, steer, stop, and queue are added. Each command works by its Korean or English name (`/종료`, `/exit`). If you close it with Esc, the `/` stays in your question |
| `@` | Session picker. Keep typing, such as `payments` or `chart-v3`, to filter by title, repository, worktree, branch, folder, recent work, provider, or Herdr workspace name. The current folder's session is selected first, and the selected session's folder and first request are previewed below |
| `#` | Chat picker, same as the chat picker above |
| `$` | Settings picker: default explanation depth (EASY, NORMAL, HARD), pre-explanation on or off, explanation model, language, and switching profiles. The picker stays open after you choose depth, pre-explanation, or model, so you can keep changing them |

Pickers use the space down to the input box and filter by what you type in the search box at the top. The up and down arrows move one item at a time (wrapping at the ends), PgUp and PgDn move one screen, and Enter or Tab chooses. The item in use has a check mark, and the bottom right shows `selected/total`. The first Esc clears the search, and if it is already empty it closes the picker. The picker and the input box never touch each other's draft. Typing `@`, `#`, or `$` as the first character of the input box opens a picker instead of typing the character, so start a question that begins with one of those symbols with a space.

Input for languages with composition (such as Korean): a real terminal cursor sits at the input position (the input box and the picker's search box) and is visible, so the composing character and the candidate window attach there. This works like OMP's `showHardwareCursor`. The input position also draws an inverted cell. If the cursor bothers you, `DOCENT_HARDWARE_CURSOR=0 docent-tui` hides it and keeps only the input position (ADR 0068).
Terminal answers show the conclusion and key explanation first like the web app, with details folded. `/details` expands them, and `/evidence` searches the original the answer quoted and tells the current original from the saved excerpt. `/review` is the same glossary as the web app's "Vibe coding dictionary"; searching a term shows its meaning and related Q&A.

The same features also have shortcuts.

| Key | Action |
|---|---|
| Ctrl+P | Choose a session |
| Ctrl+T | Choose a chat: whole-session chat, event cards, previously saved chats |
| Ctrl+O | Choose a saved answer in the current chat. Shows the original question and answer without calling a model |
| Ctrl+G | Choose a profile |
| Esc | While reading a chat or writing a question, opens the chat picker (the current chat is selected). In a picker, clears the search and closes |
| Ctrl+F | Add or remove the current chat (the chosen chat in a picker) from favorites, the same favorites as the web |
| Enter, Ctrl+J | Send the question; line break while typing. Multi-line paste works. Enter during an explanation queues the question and sends queued ones in order after the current explanation ends. `/queue` puts the last queued question back in the input box to edit or delete |
| Ctrl+S | Switch to steering input for the running explanation. Press again to return to question input |
| Ctrl+C | Stop the running explanation. With no explanation running, keeps the draft |
| Ctrl+R | Refresh. Reconnects a dropped explanation to the same request |
| PgUp, PgDn | Scroll long originals and answers |
| Ctrl+D | Quit the terminal client. The server stays |

Creating profiles and per-field explanation depth are done in the web app settings of the same server. Quitting the terminal does not cancel requests already sent, and reconnecting rejoins a running explanation and goes to its chat. If you go to another session or profile, that explanation continues on the server and rejoins when you return. Pre-explanations never block question input. The draft and cursor position are kept per chat and profile, and closing a picker does not lose the draft. Drafts live only in memory while the client runs, so quitting the client loses them. A stopped question or an unsent queued question returns if that chat's input box is empty, and if you were already writing the next question, your new draft stays. `Ctrl+R` rejoins only dropped requests and never creates a duplicate stream or model call for an already connected explanation.

Mouse: mouse reporting is turned on at start, following OMP fullscreen mode and Herdr. The **wheel** scrolls the chat 3 lines per notch (the Herdr default) and follows new text again at the bottom; in pickers and the `/` command list it moves one item per notch (stopping at the ends). A **left click** in a picker selects the item and opens it if you release without dragging (like OMP lists), and in the input box moves the cursor in front of the clicked character. **Dragging** inverts the characters from the pressed cell to the dragged cell and copies on release. A **double click** selects a word (including paths and kebab-case) and copies it. Copying uses the terminal clipboard code (OSC 52, which also works over SSH) and this computer's macOS `pbcopy`, and after copying, `N chars copied` shows briefly at the right of the title line. Pressing a key clears the selection, and Ctrl+C only copies when something is selected. Right click is left to the terminal (the Herdr menu). With mouse reporting on, the terminal's and Herdr's own drag selection is off in this pane, so turn mouse reporting off and on with `/mouse` if you need that. To start with it off, use `DOCENT_MOUSE=0 docent-tui` (ADR 0070).

In a Herdr pane, the Docent appears in Herdr's agents panel as `docent`. It shows as working while a directly asked explanation runs, blocked when the connection drops, and idle when done, and it disappears from the list when you quit. Pre-explanations made by the server are not shown. Outside Herdr nothing is reported (ADR 0043).

Typing `docent herdr` in a terminal opens the Docent terminal right in that pane. Herdr is not required, the most recent session of the current working folder is opened, and a stopped server is started in the background. When you close the Docent you return to your shell. To open it in a separate pane on the right of the Herdr window, use `docent herdr --split`. If a Docent pane already exists in the same workspace, it moves there instead of creating a new one. If you use omp, `docent install-omp` installs the subagent definition and the `/docent` command, so typing `/docent` in omp's input box opens the current omp session in the right pane (the same as `--split`). `/docent` works only inside a Herdr pane; outside Herdr (including Windows), use `docent-tui` in another terminal window. Open a specific session with `docent-tui --session <session id>` (ADR 0044, 0059).

## macOS app

Works on macOS 14.5 and later. Every release uploads `Vibecoder-Docent-<version>-macos-universal.dmg` (Apple Silicon and Intel) to GitHub Releases. Download it, open it, and move `Vibecoder Docent.app` into the Applications folder.

The app is a Tauri window (system WebView) that connects to the Docent server on the same computer (`127.0.0.1:4747`). If there is no server, it registers and starts a login service using the `docent` inside the app. Quitting the app leaves the server running. Node.js is not needed, and **one AI tool (omp, Claude Code, or Codex) must be installed and signed in**.

Later updates use **Check for Updates…** in the app menu. The downloaded DMG is installed only after its sha256, code signature, bundle identifier, and version are checked; the app quits, swaps itself, and reopens. If the folder holding the app is not writable, nothing is replaced and the release page is shown. The install log is kept at `~/Library/Logs/Vibecoder Docent/update.log`. The 0.x app has no feature to pick this DMG, so download the DMG once from the release page and replace it by hand (ADR 0072, 0073, 0081, 0089).

The app is signed with a self-signed certificate and is not Apple notarized. If macOS blocks it the first time, close the message and press **Open Anyway** at the bottom of **System Settings > Privacy & Security**, or run this in a terminal. The signing certificate is the same for every version, so folder access you allowed once stays after updates (coming from 1.0.0 or earlier asks once more, ADR 0098). Keychain access may be asked again after an update.

```sh
xattr -dr com.apple.quarantine "/Applications/Vibecoder Docent.app"
```

Picture-in-Picture is not supported in the app window. Use "Open in browser" in the app menu to open it in Chrome.

You can also build it yourself. You need Rust (rustup) and Node.js, and for a universal Apple Silicon and Intel build run `rustup target add aarch64-apple-darwin x86_64-apple-darwin` first.

```sh
npm ci
npm run build:macos
open "dist/Vibecoder Docent.app"
```

- A healthy Docent server on the same local port is reused.
- The app follows `DOCENT_HOME` and `DOCENT_PORT` (otherwise `port` in `config.json`, otherwise 4747). The server finds the omp location.
- A local build is an ad-hoc signed app. Set `DOCENT_CODESIGN_IDENTITY` (and `DOCENT_CODESIGN_KEYCHAIN` if needed) to sign with that certificate. Releases are signed by CI with a fixed self-signed certificate (ADR 0098). Apple Developer ID signing and notarization are not done.

## Screens

| Area | What it does |
| --- | --- |
| Sessions | Pick work sessions from omp, Claude Code, Codex CLI, Antigravity, Gemini CLI, and pi by choosing a project first; its sessions slide up over the list (ADR 0149). A session card shows the name, one line of recent work, path, worktree, branch, start time, and last output time or working. You can use the working chip, search, sort, period, hide ended sessions, show automated sessions, pinning, and renaming, and you choose the items on cards in settings. Drag the right edge to change the width (ADR 0048, 0079, 0085, 0086). |
| Work | Shows the AI's questions, results, and plans, newest first. Read the title and summary of a prepared explanation and click a card. Drag the right edge to change the width. |
| Chat per card | Keep asking about the selected card. The first message of the chat shows the whole AI output of that card. It is a continuing chat that remembers earlier Q&A, and if a question points at another card it offers to move to that card's chat. Questions unrelated to a card stay in the **whole-session chat**. An answer re-explained with an explanation style in the whole-session chat also stays there. A chat whose card dropped out of Work opens from the shortcut at the top of the whole-session chat. Answers appear as they stream, conclusion first, with the details folded. |
| Input box | **Enter** sends, **Shift+Enter** adds a line break. A line starting with `- ` becomes a bullet and `1. ` a numbered paragraph, and Shift+Enter continues the next item. |
| While explaining | **Esc** or the stop button stops the explanation and returns the sent text to the input box. **Enter** queues the next question (editable and deletable), and **⌘Enter** or **Correct now** stops the running explanation and re-explains with your correction. |
| Quick questions | Choosing an explanation style asks right away, without pressing Enter. Text you were typing stays in the input box, and the 10-second explanation means the *reading amount*, not the generation time. |
| Favorites | Click the star on a card or chat to save it, and show only favorites in Work. |
| Vibe coding dictionary | Search and sort the one-line meanings of key terms collected from Q&A and the related chats. For old Q&A, press **Organize terms** when you want. |
| Settings | Six tabs (General, Sessions, Work, Chat, Docent, Connect). General has the language, appearance, and text size; Sessions has sort, period, card layout, and the items on cards (this device only); Docent has the model, default and per-field explanation mode, pre-explanation, and "Send changed file contents"; Connect has "Open from other devices" (Tailscale sharing), other computers, and Updates (ADR 0093). |

![Vibe coding dictionary, collecting key terms from made-up Q&A](docs/assets/screenshot-review.png)

The feature that prepares easy explanations of important new events in advance (pre-explanation) is off for new installs and newly created profiles. Turn it on with "Explain new key items automatically" in the web settings or "Pre-explanation on" in the terminal `$` settings. Profiles you already used keep their on or off setting (ADR 0063). While on, once you open a session the Docent watches it for 12 hours and prepares even if you close the tab. It runs up to two at a time per profile, at most 5 every 10 minutes, and questions you ask directly come first. Model calls cost time and money, and earlier events are not pre-explained. The omp the Docent calls does not use your memory or extension settings. The input and output prices shown are reference values from the omp catalog, not actual charges.

The Docent model is chosen per profile. **The default is "the session's model".** If you pick no model, explanation and learning classification use the model the explained session last used (the model noted in the work record: omp, Claude Code, Codex). If the record has no model or it does not match exactly one available model, the default model explains, and the answer's meta line and the settings screen say so. A model you pick takes priority over the session's model, and if it fails to run, no other model is substituted. The model of the original work session is never changed, and this applies only to new explanation requests (ADR 0016, 0069).

The **model scope** is a per-profile range of candidates to choose from. Once you set a scope, the model picker (the Docent tab in web settings, the terminal `$` settings) shows only the models in the scope and the one currently chosen. Set the scope in the terminal: choose "Set scope" in `$`, add models with Enter, and choose "Save scope" at the top. "Model scope" in the web Docent tab only lists the available models, and offers "Clear scope" when a scope is saved. Clearing the scope, or saving an empty one, shows all models. A scope only narrows the candidate list and does not change the model used for explanations.

**View original** opens only when the records the answer quoted can be confirmed. If a remote computer is off or the original changed, it shows the excerpt saved at that time and says so. The Docent must not state unknown reasons as fact, and it writes a request sentence for the responsible agent only when you want one.

## Viewing sessions on other computers

Run the Docent on both computers and connect them with a [Tailscale](https://tailscale.com) private network. On the computer that shows its sessions:

```sh
docent --host tailscale
```

On your computer, connect in the web app settings under the **Devices** tab, **Connect other computers**. Press **Find on Tailscale** to see the Tailscale devices running the Docent, and **Connect** attaches directly. You can also type the name and address yourself. The address can be a Tailscale device name (`my-mac`), the full name (`my-mac.tailxxxx.ts.net`), or `100.x.x.x`, and without a port it is 4747. Before attaching, it checks that the Docent there responds, and the sessions join the list without restarting the server. You can also see each computer's connection state (connected, version, session count, no response and why) there. Attaching and detaching work only from a page opened on the computer running the server (ADR 0080).

You can also attach with a command or write it in `~/.docent/config.json`. The receiving Docent accepts only IPs and `.ts.net` or `.local` names, so do not use short names (`http://my-laptop:4747`):

```sh
docent --peer laptop=http://my-laptop.tailxxxx.ts.net:4747
```

```json
{"peers":{"laptop":"http://my-laptop.tailxxxx.ts.net:4747"}}
```

On the computer that shows its sessions, you can also set `{"host":"tailscale"}`. Turning on **Open from other devices** in the web app settings opens and closes the same listener without restarting the server, and the on or off state is saved as `tailscale` in config.json. It reads the remote session's transcript and live events and builds the answer with **your computer's AI tool**. Remote Q&A records are not merged automatically because there is no way to confirm the profile is the same person. It is safer to keep both Docent versions the same.

The **Session info** of another computer's session shows an "SSH" line (for example `ssh book`). It looks in your computer's `~/.ssh/config` for a `Host` alias pointing at the same computer as that peer address. Addresses count as the same computer when the names match or they resolve to the same IP. Only the alias name is shown, not the user name, key, or port. If no alias matches or ssh is missing, the line is absent, and the result is remembered for 10 minutes (ADR 0067).

## Telegram bot

Ask the Docent in a private Telegram chat on your phone and receive new cards as notifications (ADR 0076). Turn it on at only one computer, the one running the server. The bot only explains and never edits code or files. The one exception is the Docent update the owner presses.

1. In Telegram, send `/newbot` to @BotFather to create a new bot just for the Docent. Do not share another bot's token. To keep it from being pulled into groups, choose this bot with `/setjoingroups` and set **Disable** (recommended).
2. Pass the token to the server as the environment variable `DOCENT_TELEGRAM_TOKEN` (in your shell profile or the service manager's environment). Never write it in a repository file or `config.json`. Without a token the bot does not start.
3. Restart the server. `docent doctor` shows the bot state (off, before pairing, on).
4. On the computer running the server, run `docent telegram pair`. If you started the server on a non-default port, add `--port N`, and run it from the same `DOCENT_HOME` as the server. Open the printed `https://t.me/<bot name>?start=<code>` link in Telegram on your phone and press **Start**. The code works for 10 minutes only, and the first person to match becomes the owner. The bot does not reply to anyone who is not the owner, or to groups and channels. Pairing again switches to a new account.

Commands (the Korean names work too):

| Command | Korean | What it does |
| --- | --- | --- |
| `/start` | | Help. Sent with a pairing code, it connects |
| `/session` | `/세션` | Choose the session to get notifications for. Go through device, runtime, project, and session inside one message. Automated sessions are left out, and "Show automated" turns them on at any step (when the current scope has automated ones). The bot follows only the session you choose and never moves to another one on its own. While following (or waiting for the chosen session), "Stop following" stops it (ADR 0085, 0099) |
| `/cards` | `/카드` | Pick a recent card again |
| `/style` | `/방식` | Choose an explanation style (default, easier, 10 seconds, context). The chosen style is used for all later explanations |
| `/stop` | `/중단` | Stop the running explanation |
| `/steer <sentence>` | `/바로잡기 <sentence>` | Correct the running explanation |
| `/status` | `/상태`, `/지금` | The followed session and its info line, profile, explanation style, running and queued counts, and the Docent versions of this computer and peers |
| `/settings` | `/설정`, `/컴퓨터` | Settings screen. Turn "Open from other devices" on or off, connect other computers (state, disconnect, Find on Tailscale, connect), choose a session, explanation style, language, and card settings (ADR 0084, 0099) |
| `/update` | `/업데이트` | Check for a new version. If there is one, a notice and an [Install and restart] button |
| `/help` | `/도움말` | Command list |

Plain text you send is a question about the followed session, and replying to a notification or answer the bot sent continues about that card or answer. No card notifications arrive before you choose a session. A new card notification arrives as one message per event. The first line is the session name in bold followed by a small session code tag (an omp prefix such as `GW` or `T19R2`), the second line is `Channel <device> <runtime> / Project <repo> (<work folder>) / Branch <branch>`, the third line is the kind (question, result, plan) and time, and below it a callout (quote box) holds an output summary of up to four lines. Icon glyphs that show as boxes on a phone are removed from the session name, and the device is the name of the computer running the server (such as `my-mini`) instead of "This computer". For a question, the question and up to three options; for a result or plan, the title and first sentence. If pre-explanation is on, the same message's summary slot is rewritten with the conclusion and first sentence as soon as it finishes, so long explanation messages do not pile up separately. The three buttons under a card are [Explain easily] (shows an existing pre-explanation as is without calling a model), [See with context], and [Change session] (ADR 0079, 0085, 0099, 0101).

**Card settings**: `/settings` > Card settings chooses the notification scope and the card header. The scope is All activity (default) or Questions only. With Questions only, only cards where the AI asks you something (with choices) arrive; result and plan cards do not. The header items are session name, session code, channel, project, and branch, and each tap turns one on or off (all on by default). The values live in `notify` and `show` in `~/.docent/telegram.json` (ADR 0099, 0101).

**Settings**: `/settings` handles the web app's connection settings with buttons. If a MacBook session does not show up, turn on "Open from other devices" on the MacBook, then on this computer choose `/settings` > Connect other computers > Find on Tailscale > connect the MacBook. The attached computer is saved in `peers` in `~/.docent/config.json`, and the disconnect button removes it (ADR 0084).

**Explanation style**: easier, 10 seconds, and context are not buttons you choose after an answer but a setting you fix beforehand with `/style`. Once set, text questions and replies are explained that way. Below an answer are follow-up buttons for when you do not understand (easier, summarize, with surrounding context), which explain again in the same chat based on the answer you just got. The explanations the server prepares ahead (the profile's pre-explanation) stay as the easy explanation (ADR 0078).

**Updates**: 60 seconds after the bot starts, and every 24 hours after that, it checks GitHub Releases and announces a new version once per version. `/update` checks right away, and if there is a new version it sends a notice and an [Install and restart] button. The button checks the latest version again when pressed, and installs and restarts only if it matches the announced version. When it is back, it announces the changed version, and if it restarted but the version stayed the same, it reports a failure. The version of a peer (for example the MacBook) shown in `/status` is for display only. Upgrade a peer with a lower version by running `docent update` on that computer (ADR 0077).

**What goes out to Telegram servers**: card notifications (session name, device name, runtime, project, branch, event kind and time, output summary, and up to three question options), the conclusion and first sentence of pre-explanations, your questions, and the Docent's answers. A bot chat is not end-to-end encrypted, so it can stay in Telegram. Transcripts may contain secrets, so use it knowing that (SECURITY.md).

## Data and privacy

- Original sessions are read from `~/.omp` and `~/.claude` on each computer. New Q&A, learning memory, and favorites are saved by default in `~/.docent/learning.json` on your computer. Dictionary explanations are kept in `glossary.json` in the same folder. The older `questions.jsonl` is read only, as the default profile's past Q&A. A profile is not a login.
- To write an explanation, Docent sends the model the record of the session you ask about, plus matching passages from up to 6 recent sessions of the same project on this computer. The model is the one chosen in settings, or the model of that session.
- Card summaries, questions, and answers go to Telegram servers only when you turn on the Telegram bot (`DOCENT_TELEGRAM_TOKEN`). The token is taken only from an environment variable and is never written to a file.
- The computer opens an outbound connection to the relay server only when you turn on Phone connection. The relay forwards encrypted content without reading or storing it, and sees only connection metadata such as addresses and times.
- The app listens only on `127.0.0.1` by default. **There is no authentication**, so use `--host tailscale` only on a trusted private network and never expose it with Tailscale Funnel or similar. Viewing a remote session passes the transcript contents between the two computers.
- `DOCENT_HOME` changes the Docent data folder. `DOCENT_PORT`, `DOCENT_HOST`, and `DOCENT_PEERS` set the port, host, and peers, and `OMP_BIN`, `CLAUDE_BIN`, and `CODEX_BIN` set each tool's executable. If `OMP_BIN` is a `.js`, `.mjs`, or `.cjs` file, it runs with the Node in use (the JS entry point of an npm-installed omp, ADR 0062). `TYPESAFE_API_KEY` is an optional environment variable for Jev judgments. Never write secrets in a config file.
- Do not edit the same data folder from several servers at once. Choosing a profile in this app is not access control, and there is no authentication feature for exposing it externally.

For the security model and how to report a vulnerability, see [SECURITY.md](SECURITY.md).

## Development

```sh
cargo build --release -p docent   # target/release/docent
cargo test --workspace
npm ci
npm run build                     # web bundle in app/assets/
DOCENT_HOME=/tmp/docent-dev cargo run -p docent -- --no-open --port 4803
node --test tests/*.test.mjs app/*.test.mjs
```

The build produces the React and Streamdown display assets locally. The release package includes the assets, so no CDN is needed at run time. The core explanation rules are in [prompt/docent.md](prompt/docent.md), the design is in [docs/architecture.md](docs/architecture.md), and the decision history is in [docs/decisions/](docs/decisions/). For how to contribute, see [CONTRIBUTING.md](CONTRIBUTING.md). The development docs stay in Korean.

## License

The code is [MIT](LICENSE) (`Copyright (c) 2026 foxion37`). The bundled Pretendard font is under the SIL Open Font License 1.1 and is noticed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
