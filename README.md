# AI Coding Workbench

A Windows desktop app (Tauri 2 + React + Rust) that drafts software projects through **OmniRoute** and, only after
your explicit approval, hands them to your installed **Claude Code** CLI for review, fixes and testing.

```
Describe → Generate Draft → Human Approval → Claude Code Review → Human Approval → Complete
```

Both gates are enforced in the Rust backend. An approval is tied to the exact version id and content hash you saw,
and it's revoked automatically if those files change.

## Prerequisites

| Requirement | Notes |
|---|---|
| Windows 10/11 x64 | WebView2 runtime (preinstalled on Windows 11) |
| Node.js 20+ and npm | Tested with Node 24.21, npm 11.19 |
| Rust (stable, MSVC) | `winget install Rustlang.Rustup` |
| Visual Studio 2022 Build Tools, C++ workload | `winget install Microsoft.VisualStudio.2022.BuildTools --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"` |
| Git (optional) | Enables git checkpoints; snapshots work without it |
| OmniRoute (optional at build time) | Must be running to generate drafts; default `http://localhost:20128` |
| Claude Code CLI (optional at build time) | Must be installed and signed in (`claude`) to run reviews |

> **Smart App Control:** with Windows Smart App Control on, Rust builds fail
> (`os error 4551` / `can't find crate for displaydoc`), and the unsigned app may be blocked too. See
> [docs/troubleshooting.md](docs/troubleshooting.md).

## Setup and development

```bash
npm install
```

```bash
npm run app:dev
```

`app:dev` starts Vite on port 1420 and opens the desktop window with hot reload.

Run all automated checks (typecheck, frontend tests, Rust unit and integration tests; mocks only, no API calls):

```bash
npm run verify
```

Build the release app and the NSIS installer:

```bash
npm run app:build
```

The output lands in `<CARGO_TARGET_DIR or src-tauri/target>/release/`:

- `ai-coding-workbench.exe`: the app itself
- `bundle/nsis/AI Coding Workbench_0.1.0_x64-setup.exe`: the installer (unsigned)

If the source folder is inside an app-virtualized path (`AppData\Local\Packages\…`), set `CARGO_TARGET_DIR` to an
ordinary folder first. See the troubleshooting doc.

## First run

1. **Settings → OmniRoute:**
   - Set the base URL and save your API key. The key is stored in Windows Credential Manager.
   - Click **Test Connection**.
   - Pick a default draft model from the discovered list, or type one in.
2. **Settings → Claude Code:**
   - Click **Run availability check**. It runs `claude --version` and `claude auth status`, with no model call.
   - Optionally choose a review model, which is separate from the draft model.
   - Optionally choose a permission mode (default `acceptEdits`) and allowed tools.
   - To let Claude Code run tests itself, add rules such as `Bash(npm test:*)`.
3. **Storage:** choose where generated projects go. The default is `%USERPROFILE%\AIWorkbenchProjects`.
4. **Save Settings.**

## Using it

1. **New Project:** describe the project. Every technical field is optional. Pick reference files explicitly; only
   those are shared. Click **Generate First Draft**.
2. **Draft gate:** inspect the summary, architecture, dependencies, setup and test instructions, assumptions,
   limitations, the file tree with previews and diffs, and the exact version and hash. Then choose one:
   - **Approve Draft & Send to Claude Code**: requires ticking a confirmation box.
   - **Request Draft Revision**: creates a new draft version and keeps the old one.
   - **Reject Draft**: stops the pipeline and keeps everything.
3. **Review:** Claude Code runs headless in the project workspace using your normal login and permissions. Cancel
   stops the whole process tree.
4. **Final gate:** the report separates:
   - files added, modified and removed, as measured by the app;
   - tests the workbench actually ran on this exact candidate, from the **Tests** tab, where every command is
     shown and confirmed first;
   - Claude Code's own claims about findings and tests, which are labelled unverified.

   Then choose **Approve Final Version**, **Request Further Improvements**, or
   **Reject Final Candidate & Restore Checkpoint**.
5. **Completed** means you approved that candidate. It doesn't mean the software is free of defects.

**Recovery:**
- Every draft and candidate is an immutable snapshot in **Versions**, which you can restore.
- Interrupted runs come back as `failed` after a restart and are never resumed automatically.
- Unsaved workspace changes are copied to a recovery folder before any restore.

## Configuration reference

| Setting | Default | Purpose |
|---|---|---|
| OmniRoute base URL | `http://localhost:20128` | `/v1` suffix optional. A non-loopback URL triggers a confirm-before-send prompt |
| Draft model | (none) | Never substituted. A server-reported model mismatch is logged as a warning |
| Connect / request timeout | 10 s / 600 s | |
| Max retries | 2 (cap 5) | Applies only to connectivity, timeout, 429 and 5xx errors |
| Temperature / max tokens | model default | Sent only when set |
| Claude Code path | auto-detect | Checks `where claude`, then `%USERPROFILE%\.local\bin\claude.exe` |
| Review model | Claude Code default | Passed as `--model` |
| Permission mode | `acceptEdits` | `default` and `plan` also allowed; bypass modes refused |
| Allowed tools | `Read,Edit,Write,Glob,Grep` | Comma-separated Claude Code rules |
| Review timeout | 1800 s | |
| Max budget USD | none | Passed as `--max-budget-usd` (applies to API-key billing) |
| Test timeout | 600 s | |

App data (database, snapshots, logs) lives in `%APPDATA%\com.aiworkbench.app\`.

## Project layout

```
src/                 React UI
  api.ts             typed backend calls
  components/        UI primitives, file browser with version diff
  features/          newproject, projects, workflow (gates/actions), review (report, tests), settings
src-tauri/src/       Rust backend: workflow, state, db, fsguard, manifest, omniroute, claude, process, checkpoint, redact
src-tauri/tests/     end-to-end workflow tests (mock OmniRoute + fake Claude Code)
tests/               frontend tests (vitest + Testing Library)
docs/                architecture, security, troubleshooting
scripts/verify.mjs   runs all checks
```

## Limitations

- **No streaming:** draft generation isn't streamed. You see a spinner until the response arrives, and you can
  cancel it.
- **Size caps:** drafts are capped at 400 files, 1 MiB per file and 16 MiB total. Large projects rely on the
  `file_plan` continuation strategy (up to 3 rounds).
- **No sandbox:** test commands and Claude Code are ordinary subprocesses with your user rights. See
  [docs/security.md](docs/security.md).
- **Hash exclusions:** changes Claude Code makes inside ignored directories (such as `node_modules`) aren't part
  of the content hash.
- **Unsigned installer:** SmartScreen will warn about it, and Smart App Control may block it.
- **Live integrations:** the automated tests use mocks, so they don't prove that the live integrations work. See
  the verification notes in [docs/verification.md](docs/verification.md).
