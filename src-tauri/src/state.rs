//! Workflow state machine. Every state change in the app goes through `allowed`,
//! checked inside a DB transaction (see `Db::transition`).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Draft,
    Generating,
    DraftReady,
    DraftApproved,
    Reviewing,
    ReviewReady,
    FinalApproved,
    Completed,
    RevisionRequested,
    Rejected,
    Failed,
    Cancelled,
}

impl State {
    pub fn as_str(self) -> &'static str {
        use State::*;
        match self {
            Draft => "draft",
            Generating => "generating",
            DraftReady => "draft_ready",
            DraftApproved => "draft_approved",
            Reviewing => "reviewing",
            ReviewReady => "review_ready",
            FinalApproved => "final_approved",
            Completed => "completed",
            RevisionRequested => "revision_requested",
            Rejected => "rejected",
            Failed => "failed",
            Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<State> {
        serde_json::from_value(serde_json::Value::String(s.to_string())).ok()
    }

    pub fn is_running(self) -> bool {
        matches!(self, State::Generating | State::Reviewing)
    }
}

/// The complete transition table. Anything not listed is refused.
/// Note there is no edge into `Reviewing` except from `DraftApproved`,
/// `RevisionRequested` (further improvements) and retry after failure —
/// and `Workbench::start_review` additionally verifies a valid approval record.
pub fn allowed(from: State, to: State) -> bool {
    use State::*;
    matches!(
        (from, to),
        (Draft, Generating)
            | (Generating, DraftReady | Failed | Cancelled)
            | (DraftReady, DraftApproved | RevisionRequested | Rejected)
            | (RevisionRequested, Generating | Reviewing)
            // approval invalidated by a workspace change
            | (DraftApproved, Reviewing | DraftReady)
            | (Reviewing, ReviewReady | Failed | Cancelled)
            // DraftApproved: reject final candidate and restore approved draft
            | (ReviewReady, FinalApproved | RevisionRequested | DraftApproved | Rejected)
            | (FinalApproved, Completed | ReviewReady)
            | (Completed, ReviewReady)
            | (Failed | Cancelled, Generating | Reviewing | DraftReady | DraftApproved | ReviewReady)
            | (Rejected, Generating)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use State::*;

    const ALL: [State; 12] = [
        Draft, Generating, DraftReady, DraftApproved, Reviewing, ReviewReady, FinalApproved,
        Completed, RevisionRequested, Rejected, Failed, Cancelled,
    ];

    #[test]
    fn roundtrip_names() {
        for s in ALL {
            assert_eq!(State::parse(s.as_str()), Some(s));
        }
        assert_eq!(State::parse("bogus"), None);
    }

    #[test]
    fn happy_path_is_allowed() {
        let path = [Draft, Generating, DraftReady, DraftApproved, Reviewing, ReviewReady, FinalApproved, Completed];
        for w in path.windows(2) {
            assert!(allowed(w[0], w[1]), "{:?} -> {:?}", w[0], w[1]);
        }
    }

    #[test]
    fn gates_cannot_be_skipped() {
        // Nothing reaches Reviewing from a draft that has not been approved.
        for s in [Draft, Generating, DraftReady, Rejected, Completed, FinalApproved, ReviewReady] {
            assert!(!allowed(s, Reviewing), "{:?} -> Reviewing must be refused", s);
        }
        // Only FinalApproved reaches Completed.
        for s in ALL {
            assert_eq!(allowed(s, Completed), s == FinalApproved, "{:?} -> Completed", s);
        }
        // Only ReviewReady reaches FinalApproved.
        for s in ALL {
            assert_eq!(allowed(s, FinalApproved), s == ReviewReady, "{:?} -> FinalApproved", s);
        }
        // Only DraftReady (a real approval) or recovery states reach DraftApproved.
        for s in ALL {
            let ok = matches!(s, DraftReady | ReviewReady | Failed | Cancelled);
            assert_eq!(allowed(s, DraftApproved), ok, "{:?} -> DraftApproved", s);
        }
    }

    #[test]
    fn rejected_stops_pipeline() {
        for s in ALL {
            assert_eq!(allowed(Rejected, s), s == Generating, "Rejected -> {:?}", s);
        }
    }
}
