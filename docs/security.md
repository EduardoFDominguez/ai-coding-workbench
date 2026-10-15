# Security model

## What is enforced by the backend (not by prompts)

- **Approval gates:** the state machine, plus approval records tied to version ids and content hashes. No UI path
  and no model output can skip them.
- **Path safety:** these paths are rejected before anything is written:
  - absolute paths, drive letters, UNC paths, alternate data streams (`:`), and `..`;
  - Windows device names (`CON`, `NUL`, `COM1`, …);
  - trailing dots or spaces, and illegal characters;
  - `.git/` and dependency/cache directories.

  Every write re-resolves the parent directory (following junctions and symlinks) and must stay inside the target
  root. Writes are all-or-nothing.
- **Limits:** at most 400 files, 1 MiB per file and 16 MiB total per draft.
- **No execution of model output:** manifests are parsed as data only. Setup and test commands run only when you
  type or pick them, see the exact command, working directory and side effects, and tick a confirmation box.
- **Claude Code permissions:**
  - Bypass modes are refused in code.
  - Headless runs use `--permission-prompts none`, so anything that would need a prompt is denied.
  - The default allow-list is file tools only. Add Bash rules (for example `Bash(npm test:*)`) in Settings if you
    want Claude Code to run tests.
  - Reference files are copied into a dedicated folder, and only that folder is passed with `--add-dir`.
- **Credentials:**
  - The OmniRoute API key is stored in Windows Credential Manager (`ai-coding-workbench / omniroute-api-key`).
  - It is never returned to the UI, never written to the DB, project files or git, and is scrubbed from logs,
    errors and saved responses.
  - The app never asks for or stores your Claude account password. Claude Code uses its own login.
- **External endpoints:** if the OmniRoute base URL isn't loopback, every send needs an explicit acknowledgement.
- **Git:** hooks and fsmonitor are disabled for all workbench git calls, so a generated repo can't run code through
  git.

## What is NOT a sandbox

- **Subprocesses aren't sandboxed.** Test commands and Claude Code are ordinary Windows processes running with your
  user rights. Timeouts and process-tree kill are applied, but nothing stops a command you approve from doing
  anything you could do.
- **Claude Code's permission system is the boundary for the reviewer.** Setting the working directory is not a
  security boundary on its own. With `acceptEdits`, Claude Code may edit files in the workspace, and other actions
  need allow rules.
- **Generated code is untrusted.** Read it before you run it.
- **Prompt injection:** README files, comments and reference documents are treated as data in the prompts. Even so,
  a model may still follow injected text when it decides what to *write*. The backend makes sure such text can't
  approve anything, grant permissions, reveal secrets or run commands.
- **Smart App Control:** this app never disables Windows security features. See `troubleshooting.md` for how SAC
  affects building.
