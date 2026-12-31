<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/readme-banner-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/brand/readme-banner-light.svg">
    <img alt="Xenon — Full-Place Roblox Git, Studio Sync, Open Cloud, AI MCP" src="assets/brand/readme-banner-light.svg" width="680">
  </picture>
</p>

<p align="center">
  <a href="https://github.com/mohammadaboalnadar/xenon/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/mohammadaboalnadar/xenon/ci.yml?branch=main&style=flat-square&label=CI"></a>
  <a href="https://github.com/mohammadaboalnadar/xenon/releases"><img alt="Release" src="https://img.shields.io/github/v/release/mohammadaboalnadar/xenon?style=flat-square&color=586EF8"></a>
  <a href="LICENSE.md"><img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-555555?style=flat-square"></a>
  <img alt="Native MCP Server" src="https://img.shields.io/badge/MCP-22%20tools-00B8D9?style=flat-square">
</p>

Full-place Git source control, live Roblox Studio sync, headless Open Cloud CD, and a native MCP server for Roblox projects.

Xenon lets teams and AI agents source-control an **entire** Roblox place — scripts, UI, models, parts, cross-file `Ref`s, `MeshPart`s, CSG unions, and `Terrain` — on standard Git branches without fighting over Team Create, while automatically building and saving updates to Roblox Cloud on merge to `main`.

---

## Key Features

- **Full-Place Smart Hybrid Syncback**: Automatically discovers every Roblox service containing children or non-default properties and writes clean `.luau` scripts, directories + `init.meta.json`, deterministic `.rbxmx` XML models, and compact `.rbxm` files for `Terrain` and standalone CSGs.
- **Lossless Fidelity**: 2-pass intra-file and cross-file `Ref` resolution (`PrimaryPart`, `WeldConstraint`, `Motor6D`, `ObjectValue`, `Adornee`), lossless `BinaryString`/`SharedString`, `MeshPart`, CSG unions, `Terrain`, attributes, and tags.
- **Zero-Manual-Steps Local Dev Loop (`xenon dev`)**: Builds a local `.xenon/<project>.rbxl`, launches Roblox Studio with silent background auto-connect, live-patches IDE and Git edits into Studio (notifying for reload only when non-live-patchable assets like `Terrain.rbxm` change), and automatically syncs Studio changes back to Git on save (`Ctrl+S` or Roblox Studio MCP `save_place`).
- **Headless Open Cloud CD (`xenon publish`)**: Audits and compiles `.rbxl` in memory and uploads directly via Roblox's Open Cloud Place Publishing API in GitHub Actions (`versionType=Saved` by default on merge to `main`, plus manual `workflow_dispatch` for live `Published` releases).
- **Native Stdio MCP Server & Headless `--json` CLI (`xenon mcp`)**: Exposes 22 granular tools with standard MCP annotations (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`) and 4 resources (`xenon://status`, `xenon://project`, `xenon://audit`, `xenon://sourcemap`) plus bidirectional Roblox Studio plugin control (quiet background auto-connect, `DisplayPrompts = "Never"`, remote prompt approval, live plugin settings, synchronous Luau execution with captured logs/returns, and on-demand Studio UI toggling via `xenon_studio_ui`).
- **Toolchain Integrations**: Auto-detected hooks for Wally, Asphalt (`asphalt.toml`), and roblox-ts.

---

## Quick Start

```bash
# 1. Bootstrap a full-place Git repo from an existing .rbxl file
xenon import MyGame.rbxl ./my-game --universe-id 123456 --place-id 789012

# 2. Install the Roblox Studio companion plugin
xenon plugin

# 3. Start the all-in-one local dev loop (build + launch Studio + live sync + save syncback)
cd my-game
xenon dev

# 4. Manually preview or run syncback, audit, or upload via Open Cloud
xenon syncback --dry-run
xenon audit
ROBLOX_API_KEY=... xenon publish
```

## Native MCP Server Registration

Register `xenon mcp` in any MCP client (Antigravity, Claude Code, Cursor, etc.):

```json
{
  "mcpServers": {
    "xenon": {
      "command": "xenon",
      "args": ["mcp"]
    }
  }
}
```

All 22 tools are enabled by default and annotated so your MCP harness can allow, prompt, or disable tools individually. Optional server-side policy flags are also supported:

- `xenon mcp --read-only` (expose only the 6 read-only inspection tools)
- `xenon mcp --disable-tools xenon_publish,xenon_studio_exec`
- `xenon mcp --allow-tools xenon_status,xenon_audit,xenon_build`

---

## For AI Agents: End-to-End Autonomous Setup & Onboarding

If you are an AI agent asked to set up Xenon for a user (including users who have **never used Git, GitHub, or command-line tools before**), follow this runbook end-to-end. Prefer Xenon's native MCP tools when registered, or pass `--json` (which implies non-interactive mode) when invoking the CLI directly.

### 1. Probe the Environment First (Single Call)

Start every onboarding session by calling `xenon_status` (or `xenon status --json`). It returns everything needed to plan the next step without guessing:

- `studioInstalled`, `studioRunning` — Roblox Studio availability
- `pluginInstalled`, `pluginPath` — whether `Xenon.rbxm` is installed in Studio's `Plugins` folder
- `git.gitInstalled`, `git.gitUserConfigured`, `git.isGitRepo`, `git.hasRemote`, `git.ghInstalled`, `git.ghAuthenticated` — complete Git & GitHub readiness
- `openCloudKeyPresent` — whether `ROBLOX_API_KEY` / `XENON_API_KEY` is set
- `project` — detected `default.project.json`, `managedLocalPlace`, `universeId`, `placeId`
- `activeSessions` & `liveServer.status.connectedClients` — live servers, connected Studio clients, pending prompts, `reloadRequired`, and `uiOpen`

### 2. Ensure Xenon CLI & Studio Plugin Are Installed

1. **CLI**: If `xenon` is not yet installed on `PATH`, download the latest release binary from `https://github.com/mohammadaboalnadar/xenon/releases` or build from source (`cargo build --release`). Register `xenon mcp` in the user's MCP config if not already connected.
2. **Studio Plugin**: If `pluginInstalled` is `false`, call `xenon_plugin_install()` (downloads/installs `Xenon.rbxm`), or `xenon_plugin_install(sourceProject="<path-to-xenon-roblox>")` if working from a local checkout of [xenon-roblox](https://github.com/mohammadaboalnadar/xenon-roblox).
3. **Unobtrusive Defaults**: The Xenon Studio plugin runs silently in the background (`DisplayPrompts = "Never"`, `ShowUiOnConnect = false`) and auto-connects every 2 seconds. Leave the Studio GUI closed unless the user asks to view it or you intentionally want to surface it via `xenon_studio_ui(open=true)`.

### 3. Onboard an Existing Roblox Game OR Start a New Project

Ask the user which starting point applies (or inspect the current directory first):

#### Path A — Existing Local `.rbxl` or `.rbxlx` File

1. Run `xenon_import(place="<abs-path-to.rbxl>", output="<target-dir>", universeId=<optional>, placeId=<optional>)`.
   - This extracts the full DataModel into Smart Hybrid `src/`, generates `default.project.json`, `.gitignore`, and `.github/workflows/deploy.yml`, and initializes a Git repo on `main`.
2. Proceed to **Step 4 (Launch Studio & Start Live Session)** and **Step 5 (Git & GitHub Setup)**.

#### Path B — Existing Roblox Cloud Game (No Local `.rbxl` Yet)

When the user's game currently lives in Roblox Cloud / Team Create and they do not have a local `.rbxl` copy yet:

1. **Launch Roblox Studio automatically**: Call `xenon_studio_launch(startPage=true, onlyIfNotRunning=true)` (or `xenon studio --check --json`).
   - Do **not** disrupt an unrelated project if the user already has another Roblox Studio window open — check with the user before closing or switching an already open place.
2. **Navigate to the cloud place via Roblox Studio MCP** (if the official Roblox Studio MCP server is connected alongside Xenon MCP):
   - Call `list_roblox_studios` to obtain `studio_id`.
   - Call `list_place(studio_id=..., source="mine")` (or `source="group"`, `source="shared"`, `source="recent"`) to find the user's game and automatically capture its exact `universe_id` and `place_id` — no manual URL copying required.
   - Call `open_place(studio_id=..., place_id=<place_id>, universe_id=<universe_id>)` so the game opens directly in Studio.
   - *(If Roblox Studio MCP is not installed, ask the user to open the game in Roblox Studio and share its Universe ID and Place ID from Creator Hub.)*
3. **Create the one-time local `.rbxl` export**:
   - Note: Roblox Studio MCP's `save_place` saves cloud places back to Roblox Cloud rather than exporting a local file, and you must **never** ask the user for a `.ROBLOSECURITY` cookie.
   - Ask the user for one single action in Studio: **File -> Download a Copy...** (or `Save to File As...`) and save it to a clear path such as `<workspace>/<GameName>.rbxl`.
4. **Import into a Xenon Git project**:
   - Call `xenon_import(place="<downloaded.rbxl>", output="<repo-dir>", universeId=<universe_id>, placeId=<place_id>)`.
5. **Switch Studio cleanly to the managed local copy**:
   - Start the managed dev server: `xenon_session_start(project="<repo-dir>", mode="dev", launchStudio=false, waitForClientMs=0)` (when switching an already open Studio via Roblox Studio MCP) **or** `xenon_session_start(project="<repo-dir>", mode="dev", launchStudio=true, waitForClientMs=15000)` to launch directly into `.xenon/<GameName>.rbxl`.
   - With Roblox Studio MCP: call `close_place(studio_id=...)` followed by `open_place(studio_id=..., file_path="<abs-path>/.xenon/<GameName>.rbxl")`.
   - Poll `xenon_status` until `liveServer.status.connectedClients` has an entry, then run `xenon_audit` to report any dangling `Ref`s or local `rbxasset://` URIs.

#### Path C — Brand-New Roblox Project

1. Run `xenon init <dir>` (or create `default.project.json` + `src/`).
2. If the user already created an empty Experience on Creator Hub, persist its IDs with `xenon_project_config_set(universeId=..., placeId=...)`.
3. Call `xenon_session_start(project="<dir>", mode="dev", launchStudio=true, waitForClientMs=15000)`.

### 4. Zero-Experience Git, GitHub & Automatic Cloud CD Playbook

Use the `git` object from `xenon_status` to walk a complete beginner through version control and cloud deployment with minimal friction. Explain concepts in plain terms ("a commit is a named checkpoint; a branch is a private sandbox copy of the game so teammates never overwrite each other; merging to `main` saves the game to Roblox Cloud").

1. **Install Git** (if `git.gitInstalled == false`):
   - Windows: `winget install --id Git.Git -e --source winget` (or guide user to `https://git-scm.com/downloads`)
   - macOS: `xcode-select --install` or `brew install git`
   - Linux: `sudo apt install git` / distro package manager
   - Re-check `git --version`.
2. **Create a GitHub Account** (if the user does not have one yet):
   - Direct them to `https://github.com/signup` and guide them step-by-step: enter email, pick a password and username, verify email code, and choose the **Free** plan (includes unlimited private repositories for Roblox teams).
3. **Configure Git Identity** (if `git.gitUserConfigured == false`):
   - Ask for their display name and GitHub email (or GitHub's `<id>+<username>@users.noreply.github.com` address).
   - Run:
     ```bash
     git config --global user.name "<Name>"
     git config --global user.email "<Email>"
     git config --global init.defaultBranch main
     ```
4. **Install & Sign In with GitHub CLI (`gh`)** (if `git.ghInstalled == false` or `git.ghAuthenticated == false`):
   - Install `gh` (`winget install --id GitHub.cli -e` on Windows, `brew install gh` on macOS, or `https://cli.github.com`).
   - Run `gh auth login` (choose **GitHub.com -> HTTPS -> Login with a web browser**). The browser one-time code flow requires zero SSH keys or manual tokens.
5. **Create the GitHub Repository & Initial Commit** (if `git.isGitRepo == false` or `git.hasRemote == false`):
   - Verify `.gitignore` ignores `.xenon/` (so `.rbxl` build artifacts are never committed).
   - Run `git init -b main` (if needed), `git add .`, and `git commit -m "Initial Xenon import"`.
   - Ask the user whether the repository should be **private** (recommended for games) or **public**, then create and push in one step:
     ```bash
     gh repo create <repo-name> --private --source=. --remote=origin --push
     ```
   - Explain how teammates join: invite them under **GitHub Repo -> Settings -> Collaborators**, then each teammate runs `git clone <url>`, `cd <repo>`, and `xenon dev` on their own feature branch (`git checkout -b feature/my-change`).
6. **Enable Automatic Open Cloud Saving on Merge to `main`**:
   - Ensure `publish.universeId` and `publish.placeId` are set in `default.project.json` (via `xenon_project_config_set`).
   - Guide the user to `https://create.roblox.com/dashboard/credentials` -> **Create API Key** -> add **Place Publishing (`universe-places:write`)** for their Experience -> copy the key.
   - Store the key securely in GitHub Actions without ever committing it to Git:
     ```bash
     gh secret set ROBLOX_API_KEY
     ```
     (or GitHub Repo -> **Settings -> Secrets and variables -> Actions -> New repository secret** named `ROBLOX_API_KEY`).
   - Confirm `.github/workflows/deploy.yml` exists (generated automatically by `xenon import`). Every merge to `main` now compiles `.rbxl` from source and saves a new version to Roblox Cloud (`versionType=Saved`). To push live to players, trigger the workflow manually with `version_type=published` (or run `xenon_publish(versionType="published")`).

### 5. Day-to-Day Autonomous Sync Loop (Xenon MCP + Roblox Studio MCP)

| Goal | Autonomous Action |
| --- | --- |
| Edit scripts, UI, or models from IDE/agent | Edit files in `src/` -> `xenon dev` live-patches Studio immediately with no blocking prompts |
| Sync Studio edits back to Git without clicking | Call Roblox Studio MCP `save_place(studio_id=...)` on `.xenon/<place>.rbxl` -> `xenon dev` auto-runs lossless Smart Hybrid syncback and sends `Rehydrate` to Studio (or call `xenon_syncback` directly) |
| Run Luau diagnostics/tests inside Studio | Call `xenon_studio_exec(code="...")` -> synchronously returns `print`/`warn` logs, return values, and tracebacks |
| Recover from `ReloadRequired` (`Terrain.rbxm` changed via `git pull`) | Call `xenon_build(managedLocal=true)` -> Roblox Studio MCP `close_place` + `open_place(file_path="<abs>/.xenon/<place>.rbxl")` (or `xenon_studio_launch(rebuild=true)`) |
| Handle a Studio prompt if user enabled prompts | Inspect `pendingPrompt` in `xenon_status` -> resolve via `xenon_studio_approve_prompt(accept=true)` or bypass via `xenon_studio_force_sync()` |
| Show or hide the Studio plugin GUI | Call `xenon_studio_ui(open=true|false, widget="main"|"settings"|"help")` |
| Validate before opening a PR or publishing | Call `xenon_audit()` and `xenon_syncback_preview()` |

---

## Smart Hybrid On-Disk Layout

| Roblox Instance Type | On-Disk Representation |
| --- | --- |
| Services, Folders, script-bearing containers | Directories + `init.meta.json` |
| `Script`, `LocalScript`, `ModuleScript` | `.server.luau`, `.client.luau`, `.luau` (or directory + `init.*.luau` with children) |
| Pure non-script subtrees (Models, ScreenGuis, Parts, Tools) | Deterministic `.rbxmx` XML by default (`.model.json` or `.rbxm` configurable via `syncback.modelFormat`) |
| `Terrain` and standalone CSGs | Compact binary `.rbxm` (compared semantically to prevent binary churn) |
| Cross-file `Ref` properties | Sidecar `<Name>.meta.json` `"refs"` maps (`./`, `../`, `$/` DataModel paths) |

---

## Related Repository

- Companion Roblox Studio plugin: [xenon-roblox](https://github.com/mohammadaboalnadar/xenon-roblox)
