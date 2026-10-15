import type { ProjectView, WorkflowState } from "../../api";

export type ActionKey =
  | "generate" | "cancel" | "approve_draft" | "revise_draft" | "reject_draft" | "resume_revision"
  | "start_review" | "approve_final" | "request_improvements" | "reject_final" | "recapture"
  | "complete" | "retry_generation" | "retry_review";

export interface Action {
  key: ActionKey;
  label: string;
  tone: "primary" | "danger" | "default";
}

export const STATE_LABEL: Record<WorkflowState, string> = {
  draft: "Not generated",
  generating: "Generating draft",
  draft_ready: "Draft awaiting approval",
  draft_approved: "Draft approved",
  reviewing: "Claude Code reviewing",
  review_ready: "Candidate awaiting approval",
  final_approved: "Final approved",
  completed: "Completed",
  revision_requested: "Revision requested",
  rejected: "Rejected",
  failed: "Failed",
  cancelled: "Cancelled",
};

/** Which actions the UI offers for a project. The backend re-validates every one. */
export function actionsFor(v: Pick<ProjectView, "project" | "versions" | "approvals" | "integrity">): Action[] {
  const s = v.project.state;
  const hasValidDraftApproval = v.approvals.some((a) => a.gate === "draft" && a.decision === "approved" && a.valid);
  const current = v.versions.find((x) => x.id === v.project.current_version_id);
  switch (s) {
    case "draft":
      return [{ key: "generate", label: "Generate First Draft", tone: "primary" }];
    case "generating":
    case "reviewing":
      return [{ key: "cancel", label: "Cancel", tone: "danger" }];
    case "draft_ready":
      return [
        { key: "approve_draft", label: "Approve Draft & Send to Claude Code", tone: "primary" },
        { key: "revise_draft", label: "Request Draft Revision", tone: "default" },
        { key: "reject_draft", label: "Reject Draft", tone: "danger" },
      ];
    case "revision_requested":
      return [{ key: "resume_revision", label: "Run Requested Revision", tone: "primary" }];
    case "draft_approved":
      return [{ key: "start_review", label: "Start Claude Code Review", tone: "primary" }];
    case "review_ready": {
      const a: Action[] = [
        { key: "approve_final", label: "Approve Final Version", tone: "primary" },
        { key: "request_improvements", label: "Request Further Improvements", tone: "default" },
        { key: "reject_final", label: "Reject Final Candidate & Restore Checkpoint", tone: "danger" },
      ];
      if (v.integrity) a.push({ key: "recapture", label: "Capture Workspace as New Candidate", tone: "default" });
      return a;
    }
    case "final_approved":
      return [{ key: "complete", label: "Verify & Complete", tone: "primary" }];
    case "completed":
      return [];
    case "rejected":
      return [{ key: "retry_generation", label: "Start Over: Generate New Draft", tone: "default" }];
    case "failed":
    case "cancelled": {
      const a: Action[] = [{ key: "retry_generation", label: "Retry Draft Generation", tone: "default" }];
      if (hasValidDraftApproval && current) a.unshift({ key: "retry_review", label: "Retry Claude Code Review", tone: "primary" });
      return a;
    }
  }
}
