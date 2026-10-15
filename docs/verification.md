# Verification record (2026-10-14)

**Environment:**
- Windows 11 Pro 26200, x64
- Node 24.21, npm 11.19
- Rust stable (MSVC), VS 2022 Build Tools 14.44
- WebView2 155
- Git 2.55
- Claude Code 2.1.299, signed in with a claude.ai account
- OmniRoute **not running** on this machine

## Automated (`npm run verify`): all passing

| Suite | Count | Result |
|---|---|---|
| TypeScript typecheck | n/a | pass |
| Frontend (vitest) | 11 | pass |
| Rust unit tests | 27 | pass |
| Rust workflow integration (mock OmniRoute + fake Claude Code) | 12 | pass (stable across 3 consecutive runs) |

### Required scenarios and where they're covered

| # | Scenario | Test |
|---|---|---|
| 1 | Valid request generates a draft through mocked OmniRoute | `draft_generates_stops_at_gate_and_keeps_secrets_out` |
| 2 | Draft reaches `draft_ready` and stops | same |
| 3 | Claude Code isn't invoked before approval | same (no review run; fake Claude's marker edit is absent) + `rejected_draft_cannot_be_reviewed_or_finalised` |
| 4 | Rejecting a draft prevents review | `rejected_draft_cannot_be_reviewed_or_finalised` |
| 5 | Approval enables review of that exact version | `full_pipeline_with_exact_hash_approvals_and_invalidation` (wrong hash refused) |
| 6 | Malformed manifest rejected safely | `malformed_manifest_fails_safely`, `manifest::tests::*` |
| 7 | Path traversal can't escape staging | `path_traversal_is_blocked`, `fsguard::tests::*` |
| 8 | Connection failures reported accurately | `connection_failure_is_reported_accurately`, `omniroute::tests::*` |
| 9 | Missing Claude Code gives an actionable diagnostic | `missing_claude_is_actionable_and_keeps_approval`, `claude::tests::missing_install_is_actionable` |
| 10 | Claude Code failure preserves the approved draft | `claude_failure_preserves_approved_draft` |
| 11 | Failed tests are reported as failures | `full_pipeline…` (`exit /b 3` → `failed`), frontend `review report` tests |
| 12 | No final approval before a candidate exists | `rejected_draft…`, `full_pipeline…`, `state::tests::gates_cannot_be_skipped` |
| 13 | Candidate changes invalidate approval | `full_pipeline…` (pre-approval tamper refused; post-completion change revokes approval) |
| 14 | A revision creates a new version and keeps old checkpoints | `revision_and_final_rejection_preserve_history` |
| 15 | Restart recovers without bypassing approvals | `restart_recovers_without_resuming` |
| 16 | Cancellation stops operations and keeps state | `cancellation_stops_generation_and_review` (HTTP and process tree) |
| 17 | Credentials stay out of logs and files | `draft_generates…` scans every file in app data and the projects root; `redact::tests` |
| 18 | UI shows real state and test outcomes | frontend `workflow actions`, `state badge`, `review report` tests |

Extra checks: an external endpoint needs an explicit ack (`external_endpoint_needs_ack`); bypass permission modes
are refused (`claude::tests::args_never_bypass_permissions`).

## Live checks performed

- **Claude Code review, live:** passed.
  - Command: `cargo test --test workflow -- --ignored live_claude_review --nocapture`
  - Ran the real CLI with `--model haiku` on a draft served by the mock OmniRoute, with a planted bug
    (`add` returned `a - b`).
  - Claude Code fixed the bug and added `test_calc.py`. It reported honestly that it could not run tests (Bash was
    denied by `--permission-prompts none`).
  - The app measured the change itself (`calc.py` modified, `test_calc.py` added).
  - Exit 0, about 41 s, 9 turns.
  - This also confirms the installed CLI accepts `--append-system-prompt-file`, `--permission-prompts none` and
    `--output-format json`.
- **Release app smoke test (GUI):** passed.
  - The window renders and the projects list loads through IPC.
  - Settings → **Run availability check** found `%USERPROFILE%\.local\bin\claude.exe`, version 2.1.299, signed in
    (claude.ai, firstParty).
  - Settings → **Test Connection** with OmniRoute down showed `[connectivity] Cannot reach OmniRoute`.
- **Build:** `npm run app:build` produced `ai-coding-workbench.exe` and `AI Coding Workbench_0.1.0_x64-setup.exe`
  (4.1 MiB, unsigned NSIS installer). I did **not** run the installer.

## Not verified

- **Live OmniRoute generation.** No OmniRoute server was reachable, so draft generation was tested only against
  wiremock. Start OmniRoute, then use Settings → Test Connection and generate a small project to confirm.
- **The full GUI walkthrough** (create project, approve, review, test runner, final approval, all clicked through
  the window). That path is covered by backend integration tests and frontend unit tests, not by GUI automation.
- **Installing with the NSIS installer.**
