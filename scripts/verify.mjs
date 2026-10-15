// Runs every automated check: TypeScript typecheck, frontend tests, Rust tests.
// Uses only mocks; makes no network or paid API calls.
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { homedir } from "node:os";

const env = { ...process.env };
// Build output outside the source tree (see docs/troubleshooting.md, "LNK1104").
env.CARGO_TARGET_DIR ??= join(process.env.LOCALAPPDATA ?? homedir(), "ai-coding-workbench-build", "target");
env.PATH = `${join(homedir(), ".cargo", "bin")}${process.platform === "win32" ? ";" : ":"}${env.PATH}`;

const steps = [
  ["Typecheck", "npx", ["tsc", "--noEmit"], "."],
  ["Frontend tests", "npx", ["vitest", "run"], "."],
  ["Rust tests", "cargo", ["test"], "src-tauri"],
];

let failed = 0;
for (const [name, cmd, args, cwd] of steps) {
  console.log(`\n=== ${name}: ${cmd} ${args.join(" ")}`);
  const r = spawnSync(cmd, args, { cwd, env, stdio: "inherit", shell: process.platform === "win32" });
  if (r.status !== 0) { failed++; console.error(`--- ${name} FAILED (exit ${r.status})`); }
}
console.log(failed ? `\n${failed} step(s) failed` : "\nAll checks passed");
process.exit(failed ? 1 : 0);
