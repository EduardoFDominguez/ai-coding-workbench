# Architecture

```
React UI (src/)  ──invoke──▶  Tauri commands (lib.rs)  ──▶  Workbench (workflow.rs)
                 ◀─event────  "project-updated"               │
                                                              ├─ db.rs          SQLite: projects, versions, approvals, runs, events, settings
                                                              ├─ state.rs       transition table (the only legal state changes)
                                                              ├─ fsguard.rs     path validation, confined writes, hashing, snapshots, diffs
                                                              ├─ manifest.rs    draft output protocol: parse, repair, validate
                                                              ├─ omniroute.rs   /v1/models, /v1/chat/completions, error classes, retries
                                                              ├─ claude.rs      CLI discovery, diagnostics, headless review args/parsing
                                                              ├─ process.rs     subprocess runner: timeout, cancel, tree-kill, capped output
                                                              ├─ checkpoint.rs  git commits (hooks disabled)
                                                              ├─ prompts.rs     draft + reviewer prompts
                                                              └─ redact.rs      secret scrubbing for logs/files
```

## Workflow states

| From | Allowed to |
|---|---|
| draft | generating |
| generating | draft_ready, failed, cancelled |
| draft_ready | draft_approved, revision_requested, rejected |
| revision_requested | generating (draft revision), reviewing (further improvements) |
| draft_approved | reviewing, draft_ready (approval invalidated) |
| reviewing | review_ready, failed, cancelled |
| review_ready | final_approved, revision_requested, draft_approved (reject + restore), rejected |
| final_approved | completed, review_ready (invalidated) |
| completed | review_ready (invalidated by file change) |
| failed / cancelled | generating, reviewing, draft_ready, draft_approved, review_ready (recovery) |
| rejected | generating (start over) |

`Db::transition` checks the current state and the edge inside one SQLite transaction. On top of the table, the
workflow functions check the approval records:

- **`start_review`** needs a still-valid `draft` approval whose hash matches the approved snapshot, and the live
  workspace must hash to the base version. If the workspace changed after approval, the approval is invalidated and
  the state drops back to `draft_ready`.
- **`approve_draft` / `approve_final`** need the exact version id and content hash that the UI displayed, and the
  workspace must still match.
- **`complete`** re-verifies the final approval against the workspace hash.
- **`view`** (each time a project is opened) re-hashes approved workspaces and revokes approvals whose files changed.

## Versions and storage

- **Workspace:** `<projects root>/<slug>-<id8>/`. This is a new, unique folder per project, created with
  `create_dir` so an existing folder is never reused. Claude Code runs here.
- **Snapshots:** `%APPDATA%\com.aiworkbench.app\projects\<id>\versions\v<N>-<draft|candidate>\`. These are
  immutable copies, and every restore uses them.
- **Recovery copies:** `…\recovery\<timestamp>\`. The workspace is copied here automatically before any restore if
  it matches no known version.
- **Staging:** `…\staging\<run>\`. Drafts are written here first, and only after validation are they copied into a
  snapshot and then the workspace.
- **Run artifacts:** `…\runs\`. Raw model responses and Claude Code stdout/stderr, all redacted.
- **Content hash:** SHA-256 over sorted `path\0sha256(file)` lines. Dependency and cache directories are excluded
  (`node_modules`, `target`, `.git`, `.venv`, `__pycache__`, …), and manifests may not write into them.
- **Git:** a commit per draft, candidate and restore, with hooks and fsmonitor disabled. It's a convenience; the
  snapshots are authoritative.
- **SQLite:** holds metadata, hashes and reports, but not full source code.

## Draft generation strategy

1. Send one chat completion asking for a JSON manifest that includes `file_plan` (every path) and `files` (full
   contents).
2. If the reply can't be parsed, send **one** repair request. If it was cut off (`finish_reason=length`), fail
   clearly instead.
3. If files listed in `file_plan` are missing, send **up to 3** continuation requests asking only for those files,
   then merge the results.
4. Validate paths, duplicates, counts, sizes and completeness. If anything fails, nothing is written.
5. Write to staging, then snapshot, then workspace, verifying the hash at each step.

The model's response is never executed. `test_commands` from the manifest are only shown as suggestions in the
test runner, and each one needs explicit confirmation.

## Review stage

The reviewer is invoked as:
`claude -p --output-format json --permission-mode <acceptEdits|default|plan> --permission-prompts none --no-session-persistence --append-system-prompt-file <reviewer rules> [--model] [--max-budget-usd] [--allowed-tools …] [--add-dir <copied reference files>]`

- The brief goes over stdin.
- `bypassPermissions`, `auto` and `--dangerously-skip-permissions` are refused in code.
- The app measures changed files itself by diffing hashes before and after the run.
- Claude's own report is displayed and labelled as **claims**. Tests count as verified only when the workbench runs
  them itself, through the confirmed test runner, against the exact candidate hash.
