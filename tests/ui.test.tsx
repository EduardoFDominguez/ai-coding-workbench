import { describe, expect, it, afterEach } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { actionsFor } from "../src/features/workflow/actions";
import { StateBadge } from "../src/components/ui";
import { ReviewReport } from "../src/features/review/ReviewReport";
import { lineDiff } from "../src/lib/diff";
import { isLocalUrl } from "../src/lib/url";
import type { Approval, ProjectView, Run, Version, WorkflowState } from "../src/api";

afterEach(cleanup);

const version = (over: Partial<Version> = {}): Version => ({
  id: "v1", seq: 1, kind: "draft", hash: "abc123def4567890", snapshot_path: "", report: {}, git_commit: null, created_at: "2026-01-01T00:00:00Z", ...over,
});
const approval = (over: Partial<Approval> = {}): Approval => ({
  id: "a", version_id: "v1", gate: "draft", decision: "approved", hash: "abc", note: null, valid: true, created_at: "", ...over,
});
const view = (state: WorkflowState, extra: Partial<ProjectView> = {}) => ({
  project: { state, current_version_id: "v1" } as ProjectView["project"],
  versions: [version()],
  approvals: [] as Approval[],
  integrity: null,
  ...extra,
});
const keys = (state: WorkflowState, extra?: Partial<ProjectView>) => actionsFor(view(state, extra)).map((a) => a.key);

describe("workflow actions reflect backend state", () => {
  it("draft_ready offers exactly the three gate actions", () => {
    expect(keys("draft_ready")).toEqual(["approve_draft", "revise_draft", "reject_draft"]);
  });
  it("running states only allow cancel", () => {
    expect(keys("generating")).toEqual(["cancel"]);
    expect(keys("reviewing")).toEqual(["cancel"]);
  });
  it("no state other than draft_approved/failed offers review start", () => {
    const all: WorkflowState[] = ["draft", "generating", "draft_ready", "draft_approved", "reviewing", "review_ready", "final_approved", "completed", "revision_requested", "rejected", "failed", "cancelled"];
    for (const s of all) {
      const k = keys(s, { approvals: [approval()] });
      const offers = k.includes("start_review") || k.includes("retry_review");
      expect(offers, s).toBe(["draft_approved", "failed", "cancelled"].includes(s));
    }
  });
  it("retry review requires a valid draft approval", () => {
    expect(keys("failed")).not.toContain("retry_review");
    expect(keys("failed", { approvals: [approval({ valid: false })] })).not.toContain("retry_review");
    expect(keys("failed", { approvals: [approval()] })).toContain("retry_review");
  });
  it("final approval only offered in review_ready; completed offers nothing", () => {
    expect(keys("review_ready")).toContain("approve_final");
    expect(keys("draft_ready")).not.toContain("approve_final");
    expect(keys("completed")).toEqual([]);
  });
  it("recapture appears only when the workspace drifted", () => {
    expect(keys("review_ready")).not.toContain("recapture");
    expect(keys("review_ready", { integrity: "changed" })).toContain("recapture");
  });
});

describe("state badge", () => {
  it("shows a human label for the real state", () => {
    render(<StateBadge state="review_ready" />);
    expect(screen.getByTestId("state-badge").textContent).toBe("Candidate awaiting approval");
  });
});

describe("review report", () => {
  const cand = version({
    id: "v2", seq: 2, kind: "candidate", hash: "feedface00112233",
    report: {
      base_seq: 1, diff: { added: ["new.py"], modified: ["app.py"], removed: [] },
      claude: { exit_code: 0, report: { summary: "Fixed bug", tests_attempted: [{ command: "pytest", ran: true, passed: true }] } },
    },
  });
  const run = (status: string, hash: string): Run => ({
    id: status + hash, kind: "test", status, started_at: "2026-01-01T00:00:00Z", finished_at: null,
    detail: { command: "pytest", exit_code: status === "passed" ? 0 : 1, version_hash: hash },
  });

  it("shows the exact hash being approved and separates claims from verified runs", () => {
    render(<ReviewReport version={cand} runs={[]} />);
    expect(screen.getByTestId("approve-hash").textContent).toContain("feedface00112233");
    expect(screen.getByText(/No tests have been run by the workbench/)).toBeTruthy();
    expect(screen.getByText(/reported passing/)).toBeTruthy(); // labelled as a claim
  });

  it("reports a failed verified run as failed and ignores runs for other versions", () => {
    render(<ReviewReport version={cand} runs={[run("failed", "feedface00112233"), run("passed", "otherhash")]} />);
    const pills = Array.from(document.querySelectorAll(".pill.failed, .pill.passed")).map((e) => e.textContent);
    expect(pills).toEqual(["failed"]);
  });
});

describe("helpers", () => {
  it("line diff marks additions and deletions", () => {
    expect(lineDiff("a\nb\nc", "a\nx\nc")).toEqual([
      { t: " ", s: "a" }, { t: "-", s: "b" }, { t: "+", s: "x" }, { t: " ", s: "c" },
    ]);
    expect(lineDiff("a", "b", 0)).toBeNull();
  });
  it("classifies local vs external endpoints like the backend", () => {
    expect(isLocalUrl("http://localhost:20128")).toBe(true);
    expect(isLocalUrl("http://[::1]:20128")).toBe(true);
    expect(isLocalUrl("https://api.example.com")).toBe(false);
    expect(isLocalUrl("garbage")).toBe(false);
  });
});
