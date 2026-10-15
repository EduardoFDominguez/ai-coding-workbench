# Troubleshooting

## Build

**`An Application Control policy has blocked this file (os error 4551)` or `can't find crate for displaydoc`**
Windows Smart App Control is blocking freshly compiled build scripts and proc-macro DLLs. Check its state:
`(Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy').VerifiedAndReputablePolicyState`
(0 = off, 1 = on, 2 = evaluation). Native builds need it off. The app never changes this setting itself.

**`LNK1104: cannot open file …\target\debug\build\…`**
This happens when the source folder sits inside an app-virtualized location (for example a path containing
`AppData\Local\Packages\…\LocalCache`). Point the build output somewhere else:
`set CARGO_TARGET_DIR=%LOCALAPPDATA%\ai-coding-workbench-build\target`. `npm run verify` does this automatically.
The simpler fix is to keep the project in an ordinary folder such as `C:\dev\ai-coding-workbench`.

**`cargo` not found** after installing rustup
Open a new terminal, or add `%USERPROFILE%\.cargo\bin` to PATH.

## OmniRoute

The error classes are shown exactly as they occur:

| Message | Meaning | What to do |
|---|---|---|
| Cannot reach OmniRoute | Connection refused or DNS failure | Start OmniRoute and check the base URL (default `http://localhost:20128`) |
| timed out | Connect or request timeout | Raise the timeouts in Settings; large drafts can take minutes |
| rejected the credentials | HTTP 401/403 | Save the correct API key in Settings |
| Rate limited | HTTP 429 (retried within your retry limit) | Wait, or pick a different model or combo |
| Provider/model error | Other HTTP errors, or an error object in the response | Check the model name; it's never substituted silently |
| Malformed response | Not JSON, no choices, or empty content | Check that the endpoint is OpenAI-compatible |
| truncated (finish_reason=length) | The model hit its output limit | Raise max tokens or narrow the scope |
| invalid manifest twice | The model didn't follow the JSON protocol | Try a stronger model, or simplify the request |

If `/v1/models` isn't supported, type the model name in by hand.

## Claude Code

- **Not found:** install Claude Code, or set the executable path in Settings → Claude Code.
- **Authenticated: no:** run `claude` once in a terminal and sign in. The app only reads
  `claude auth status`, and only the logged-in, method and provider fields.
- **Review "exited with code 1":** the run's stderr tail is shown in the error and in Activity → Runs. Full output
  is in `%APPDATA%\com.aiworkbench.app\projects\<id>\runs\`.
- **Claude Code says it couldn't run tests:** in headless mode anything that would need a prompt is denied. Add
  rules such as `Bash(npm test:*)` to Allowed tools, or run the tests yourself from the Tests tab.

## Workflow

- **"approval invalidated":** files changed after you approved them. Restore the approved version from the
  Versions tab, or (for candidates) use **Capture Workspace as New Candidate** and approve again.
- **"Interrupted: the app closed while … was running":** the app was closed mid-operation. Nothing resumes
  automatically. Restore a version, or use Retry.
- **Approvals stopped working after tests ran:** the tests modified files, for example by writing build output
  outside the ignored directories. Capture the result as a new candidate, then approve it.
