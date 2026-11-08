//! The life cycle every thrum item follows, and the rules for moving it.
//!
//! Pure: no I/O and no clock. The board service decides moves with it, the runner reads the
//! station steps it is handed, and the apps get the same rules through the generated
//! `workflow.v2` schema.
//!
//! The pieces:
//! - [`State`]: the seven columns, the same for every org; [`Outcome`] says how a closed
//!   item ended.
//! - [`Workflow`]: one org's configuration — who may file an item, the stations each
//!   column runs in order, and every move between columns with who may make it.
//! - [`Workflow::plan_move`]: what a move requires.
//! - [`Until`], [`WaitFor`] and [`parent_follows`]: how an item split into parts moves, and how a part stacks on another.
//! - [`Thinking`] and [`Thinking::capped_by`]: the model and effort a station runs with, an
//!   artifact's ask capped by the step's ceiling; [`ModelFamily`] orders models.
//! - [`check_membership`], [`EpicState`], [`plan_epic_move`] and [`Progress`]: epics, which
//!   group a project's items under one goal and run no stations; [`check_space`],
//!   whether an item may move to another space.
//! - [`WaitsOn`]: who an item waits for, and whether that is the person looking.
//! - [`check_follow_up`] and [`may_follow_up`]: which items a follow-up, the bug filed for a
//!   problem found once an item shipped, may point at.
//! - [`check_duplicate`] and [`ruling`]: which item may be ruled a duplicate of which, and
//!   what that leads to by where the original stands.

mod actor;
mod duplicate;
mod epic;
mod follow_up;
mod moves;
mod needs;
mod parts;
mod standard;
mod state;
mod station;
mod thinking;
mod workflow;

pub use actor::ActorKind;
pub use duplicate::{DuplicateEnd, DuplicateError, Ruling, check_duplicate, ruling};
pub use epic::{
    EpicMove, EpicMoveError, EpicState, Linked, MemberFacts, MembershipError, OpenByState,
    Progress, SpaceError, Spaced, check_membership, check_space, plan_epic_move,
};
pub use follow_up::{FollowUpError, FollowUpOrigin, check_follow_up, may_follow_up};
pub use moves::{MoveError, MovePlan};
pub use needs::WaitsOn;
pub use parts::{Standing, Until, WaitFor, parent_follows, part_follows, person_may_move_parent};
pub use state::{Outcome, State};
pub use station::{
    BOARD_TOOLS, Budget, Effort, PlacedStation, StationKind, StationStep, Tools, Verdict,
};
pub use thinking::{Applied, ModelFamily, Thinking};
pub use workflow::{Intake, Move, Workflow, WorkflowError, WorkflowSchema};
