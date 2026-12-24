//! Fixtures shared by the tests: one intake triage job and the artifact that answers it
//! (`v2`), and a split spec with an open decision and a stacked part's build that carries
//! the item's answered decisions and its item's epic (`v3`), and a review in a fix loop that
//! fails on a major finding (`v3`), and the triage of a follow-up of a released item
//! (`v3`), and a triage that rules its item a duplicate of a related one (`v3`), and the review of the next fix round with its statuses (`v3`). They are
//! also written out as the examples under `schemas/examples/`.

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use thrum_protocol::{
    ActorKind, After, Artifact, ArtifactSchema, AutoFix, ChosenBy, Contract, Conversation, Cost,
    Decision, DecisionMade, DecisionOption, Effort, EpicContext, EpicMember, FileRef, Finding,
    FollowsUp, Inputs, ItemKey, ItemKind, ItemSnapshot, Job, JobSchema, LastReview, Link, LinkKind,
    Location, Message, ModelRef, PartOf, PartPlan, PartSummary, PreviousFinding, PreviousStatus,
    Repository, ReviewedHead, RunnerKind, RunnerRef, Scope, Severity, Sha256, StackPlace, State,
    StationKind, StationRef, StationSpec, Thinking, Verdict, Verification, VerifyResult, Wait,
    WaitFor, Workflow,
};
use uuid::Uuid;

pub fn ts(s: &str) -> DateTime<Utc> {
    s.parse().unwrap()
}

pub fn id(n: u128) -> Uuid {
    Uuid::from_u128(0x0192_f0a0_0000_7000_8000_0000_0000_0000 + n)
}

pub fn triage_job() -> Job {
    Job {
        schema: JobSchema::V2,
        id: id(1),
        item: ItemSnapshot {
            key: "EX-12".parse().unwrap(),
            kind: ItemKind::Bug,
            title: "Totals sit outside the box on the statement".to_owned(),
            state: State::Plan,
            body: "The amounts at the top of the statement are outside the box.".to_owned(),
            contract: None,
            labels: BTreeSet::new(),
            context: BTreeMap::from([
                ("app_version".to_owned(), "1.4.0".to_owned()),
                ("page".to_owned(), "/reports/statement".to_owned()),
                ("role".to_owned(), "accountant".to_owned()),
            ]),
            repositories: vec![Repository {
                name: "example-app".to_owned(),
                url: "https://github.com/example/example-app".parse().unwrap(),
                git_ref: None,
                github: Some("example/example-app".to_owned()),
                base: None,
            }],
            branch: None,
            links: Vec::new(),
            part_of: None,
            parts: Vec::new(),
            blocked_by: Vec::new(),
        },
        column: State::Plan,
        step: 0,
        station: StationSpec {
            kind: StationKind::Triage,
            name: "triage".to_owned(),
            version: "1".to_owned(),
            instructions: "Talk with the reporter until the report is confirmed, then write \
                           the item contract."
                .to_owned(),
            model: Some("opus".to_owned()),
            effort: Some(Effort::High),
            chosen_by: None,
            capped: false,
        },
        readable_artifacts: Vec::new(),
        approved: BTreeMap::new(),
        feedback: None,
        related: Vec::new(),
        context: None,
        feature_map: None,
        features: None,
        doctor: None,
        decisions: Vec::new(),
        epic: None,
        follows_up: None,
        auto_fix: None,
        last_review: None,
        agent_resolves_conflicts: false,
        fix_without_spec: false,
        continues: None,
        conversation: Some(Conversation {
            idle_seconds: 600,
            messages: vec![
                Message {
                    id: 1,
                    at: ts("2026-10-17T08:59:30Z"),
                    from: ActorKind::Reporter,
                    name: Some("Rana".to_owned()),
                    body: "It is the March statement; on my phone it is worse.".to_owned(),
                    files: vec![FileRef {
                        name: "statement.png".to_owned(),
                        media_type: "image/png".to_owned(),
                        sha256: Sha256::of(b"a screenshot"),
                        bytes: 48_213,
                    }],
                },
                Message {
                    id: 2,
                    at: ts("2026-10-17T08:59:50Z"),
                    from: ActorKind::Agent,
                    name: None,
                    body: "Thank you. Do the amounts themselves look right, or only their place?"
                        .to_owned(),
                    files: Vec::new(),
                },
            ],
        }),
        scopes: BTreeSet::from([
            Scope::ReadItem,
            Scope::WriteArtifact,
            Scope::ReadMessages,
            Scope::WriteMessage,
        ]),
        budget: Workflow::standard().stations_in(State::Plan)[0].budget,
        runner_labels: BTreeSet::new(),
        issued_at: ts("2026-10-17T09:00:00Z"),
        deadline: ts("2026-10-17T09:15:00Z"),
    }
}

pub const TRIAGE_BODY: &str = "\
## Directive
The three totals at the top of the statement sit inside their box at every page width the
app supports. Out of scope: the statement's colours.

## Context
The statement report page; the header block that prints the opening, movement and closing
totals.

## Verification
Open a statement with six-figure totals at 1280 px and at 390 px wide: each total stays
inside its box.

## Severity
Low: layout only, the amounts are right.
";

pub fn triage_artifact(job: &Job) -> Artifact {
    Artifact {
        schema: ArtifactSchema::V2,
        id: id(2),
        job: job.id,
        item: job.item.key.clone(),
        column: job.column,
        step: job.step,
        station: StationRef {
            kind: job.station.kind,
            name: job.station.name.clone(),
            version: job.station.version.clone(),
        },
        runner: RunnerRef {
            kind: RunnerKind::Device,
            id: "device-1".to_owned(),
            run_url: None,
            fresh: false,
        },
        model: Some(ModelRef {
            name: "claude-opus-5-5".to_owned(),
            settings: BTreeMap::from([("effort".to_owned(), serde_json::json!("high"))]),
        }),
        started_at: ts("2026-10-17T09:00:05Z"),
        finished_at: ts("2026-10-17T09:02:41Z"),
        verdict: Verdict::Pass,
        summary: "Defined: the statement's header totals overflow their box at narrow \
                  widths. Layout only, low severity."
            .to_owned(),
        body: TRIAGE_BODY.to_owned(),
        files: Vec::new(),
        links: Vec::new(),
        parts: Vec::new(),
        next: None,
        decisions: Vec::new(),
        findings: Vec::new(),
        previous_findings: Vec::new(),
        duplicate_of: None,
        waits_for: Vec::new(),
        features: Vec::new(),
        cause: None,
        pull_requests: Vec::new(),
        inputs: Inputs {
            item_digest: job.item.digest(),
            artifacts: Vec::new(),
        },
        cost: Cost {
            tokens_in: 18_400,
            tokens_out: 1_200,
            usd_micros: 310_000,
        },
    }
}

fn thinking(model: Option<&str>, effort: Option<Effort>) -> Thinking {
    Thinking {
        model: model.map(str::to_owned),
        effort,
    }
}

fn contract() -> Contract {
    Contract {
        directive: "The three totals at the top of the statement sit inside their box at every \
                    page width the app supports."
            .to_owned(),
        context: "The statement report page; its header block.".to_owned(),
        verification: "Open a statement with six-figure totals at 1280 px and at 390 px wide."
            .to_owned(),
    }
}

/// A spec job (`job/v3`) on EX-12, in two repositories. The plan's artifact asked for its
/// model and effort (`chosen_by: artifact`), within the spec step's ceiling.
pub fn spec_job() -> Job {
    let mut job = triage_job();
    job.schema = JobSchema::V3;
    job.id = id(10);
    job.item.state = State::Spec;
    job.item.contract = Some(contract());
    job.item.repositories.push(Repository {
        name: "example-web".to_owned(),
        url: "https://github.com/example/example-web".parse().unwrap(),
        git_ref: None,
        github: Some("example/example-web".to_owned()),
        base: None,
    });
    job.column = State::Spec;
    job.station = StationSpec {
        kind: StationKind::Spec,
        name: "spec".to_owned(),
        version: "1".to_owned(),
        instructions: "Write the specification of the approved plan.".to_owned(),
        model: Some("opus".to_owned()),
        effort: Some(Effort::High),
        chosen_by: Some(ChosenBy::Artifact),
        capped: false,
    };
    job.readable_artifacts = vec![id(11)];
    job.approved = BTreeMap::from([(StationKind::Plan, id(11))]);
    job.scopes.insert(Scope::ReadArtifacts);
    // A spec planned like an earlier one: its design is the precedent.
    job.related = vec![thrum_protocol::RelatedItem {
        key: "EX-7".parse().unwrap(),
        title: "Account statement totals wrap".to_owned(),
        state: State::Close,
        outcome: Some(thrum_lifecycle::Outcome::Done),
        summary: Some("Size the statement columns from their widest value.".to_owned()),
        excerpt: Some(thrum_protocol::Excerpt {
            section: "spec · Design".to_owned(),
            text: "Each column takes its width from its widest value.".to_owned(),
        }),
    }];
    job.budget = Workflow::standard().stations_in(State::Spec)[0].budget;
    job.issued_at = ts("2026-10-20T09:00:00Z");
    job.deadline = ts("2026-10-20T10:00:00Z");
    job
}

pub const SPEC_BODY: &str = "\
## Why
The header totals overflow their box at narrow widths.

## Requirements
- Given six-figure totals, when the page is 390 px wide, then each total stays in its box.

## Design
The box takes its width from the widest total; the web header uses that width.

## Tasks
- [ ] app: compute the box width from the totals
- [ ] app: lay the header out with it
- [ ] web: use the published width in the statement header

## Verification
Open a statement with six-figure totals at 1280 px and at 390 px wide.
";

/// The spec (`artifact/v3`) answering [`spec_job`]: three parts. Part 2 stacks on part 1 in
/// the same repository; part 3, in the web repository, waits for part 1 to be merged (it
/// needs what part 1 publishes on merge). Each part names its build's model and effort. It
/// asks staff one open decision, to answer before they approve it.
pub fn spec_artifact(job: &Job) -> Artifact {
    let mut a = triage_artifact(job);
    a.schema = ArtifactSchema::V3;
    a.id = id(12);
    a.model = Some(ModelRef {
        name: "claude-opus-5-5".to_owned(),
        settings: BTreeMap::from([("effort".to_owned(), serde_json::json!("high"))]),
    });
    a.started_at = ts("2026-10-20T09:00:05Z");
    a.finished_at = ts("2026-10-20T09:12:40Z");
    a.summary = "Three parts: the box width and the header layout stack in the app; the web \
                 header waits for the width to be published."
        .to_owned();
    a.body = SPEC_BODY.to_owned();
    a.parts = vec![
        PartPlan {
            title: "Box width from the totals".to_owned(),
            repository: "example-app".to_owned(),
            tasks: "- [ ] app: compute the box width from the totals".to_owned(),
            after: Vec::new(),
            thinking: Some(thinking(Some("sonnet"), Some(Effort::Medium))),
        },
        PartPlan {
            title: "Header layout uses the width".to_owned(),
            repository: "example-app".to_owned(),
            tasks: "- [ ] app: lay the header out with it".to_owned(),
            after: vec![After::stack(1)],
            thinking: Some(thinking(Some("opus"), Some(Effort::Low))),
        },
        PartPlan {
            title: "Web statement header".to_owned(),
            repository: "example-web".to_owned(),
            tasks: "- [ ] web: use the published width in the statement header".to_owned(),
            after: vec![After::merged(1)],
            thinking: None,
        },
    ];
    a.decisions = vec![box_width_decision()];
    a.inputs = Inputs {
        item_digest: job.item.digest(),
        artifacts: vec![id(11)],
    };
    a.cost = Cost {
        tokens_in: 410_000,
        tokens_out: 9_800,
        usd_micros: 1_240_000,
    };
    a
}

/// A passing plan (`artifact/v3`) of EX-12 that says what the item's build waits for: EX-9 adds the
/// statement endpoint it changes and is not merged yet. It answers a
/// plan job shaped as [`spec_job`], in Plan.
pub fn waiting_plan_artifact() -> Artifact {
    let mut job = spec_job();
    job.item.state = State::Plan;
    job.column = State::Plan;
    job.station.kind = StationKind::Plan;
    job.station.name = "plan".to_owned();
    let mut a = spec_artifact(&job);
    a.id = id(13);
    a.station = StationRef {
        kind: StationKind::Plan,
        name: "plan".to_owned(),
        version: "3".to_owned(),
    };
    a.summary = "Size the box from the widest total, on top of the statement endpoint EX-9 adds."
        .to_owned();
    a.body = "## Approach\nSize the box from the widest total the statement endpoint returns.\n\n\
              ## Files\napp/lib/statement.dart\n\n## Risks\nNone beyond EX-9's endpoint.\n\n\
              ## Size\nS\n"
        .to_owned();
    a.parts = Vec::new();
    a.decisions = Vec::new();
    a.waits_for = vec![thrum_protocol::WaitAsk {
        key: "EX-9".parse().unwrap(),
        until: thrum_protocol::Until::Merged,
        reason: "It reads the totals from the statement endpoint EX-9 adds.".to_owned(),
    }];
    a.inputs = Inputs {
        item_digest: job.item.digest(),
        artifacts: Vec::new(),
    };
    a
}

/// A decision a spec asks: how the web header gets the box width.
pub fn box_width_decision() -> Decision {
    Decision {
        id: "web-width-source".to_owned(),
        question: "Where does the web header read the box width from?".to_owned(),
        why: Some(
            "Part 3 waits for part 1's merge only if it reads the published package.".to_owned(),
        ),
        options: vec![
            DecisionOption {
                label: "The published package".to_owned(),
                effect: Some("Part 3 waits for part 1 to be merged.".to_owned()),
                recommended: true,
            },
            DecisionOption {
                label: "Its own copy of the rule".to_owned(),
                effect: Some("Part 3 starts at once; the rule lives in two places.".to_owned()),
                recommended: false,
            },
        ],
        other: true,
        answered: None,
    }
}

fn pull_request(n: u32) -> Link {
    Link {
        kind: LinkKind::PullRequest,
        url: format!("https://github.com/example/example-app/pull/{n}")
            .parse()
            .unwrap(),
        title: None,
    }
}

/// The build job (`job/v3`) of EX-12.2, which stacks on EX-12.1: it branches from part 1's
/// branch and its pull request targets it (`base`); it commits to its own `branch`, and is
/// the second of two parts in `example-app` (`stack`). The spec asked opus for it; the build
/// step's ceiling is sonnet, so it runs capped. EX-12 belongs to the epic EX-30, so the job
/// carries it with EX-12's two siblings there.
pub fn part_build_job() -> Job {
    let parent: ItemKey = "EX-12".parse().unwrap();
    let mut job = triage_job();
    job.schema = JobSchema::V3;
    job.id = id(20);
    job.item = ItemSnapshot {
        key: parent.part_key(2).unwrap(),
        kind: ItemKind::Task,
        title: "Header layout uses the width".to_owned(),
        state: State::Build,
        body: "Part 2 of EX-12: Totals sit outside the box on the statement".to_owned(),
        contract: Some(contract()),
        labels: BTreeSet::new(),
        context: BTreeMap::new(),
        repositories: vec![Repository {
            name: "example-app".to_owned(),
            url: "https://github.com/example/example-app".parse().unwrap(),
            git_ref: None,
            github: Some("example/example-app".to_owned()),
            base: Some("thrum/ex-12.1".to_owned()),
        }],
        branch: Some("thrum/ex-12.2".to_owned()),
        links: Vec::new(),
        part_of: Some(PartOf {
            parent: parent.clone(),
            parent_title: "Totals sit outside the box on the statement".to_owned(),
            number: 2,
            repository: "example-app".to_owned(),
            tasks: "- [ ] app: lay the header out with it".to_owned(),
            stack: Some(StackPlace { index: 2, size: 2 }),
            behind: false,
            siblings: vec![
                PartSummary {
                    key: parent.part_key(1).unwrap(),
                    number: 1,
                    title: "Box width from the totals".to_owned(),
                    repository: "example-app".to_owned(),
                    stack: Some(StackPlace { index: 1, size: 2 }),
                    state: State::Review,
                    links: vec![pull_request(41)],
                },
                PartSummary {
                    key: parent.part_key(3).unwrap(),
                    number: 3,
                    title: "Web statement header".to_owned(),
                    repository: "example-web".to_owned(),
                    stack: Some(StackPlace { index: 1, size: 1 }),
                    state: State::Build,
                    links: Vec::new(),
                },
            ],
        }),
        parts: Vec::new(),
        blocked_by: vec![Wait {
            key: parent.part_key(1).unwrap(),
            until: WaitFor::Stack,
            state: State::Review,
            reached: true,
        }],
    };
    job.column = State::Build;
    job.station = StationSpec {
        kind: StationKind::Build,
        name: "build".to_owned(),
        version: "1".to_owned(),
        instructions: "Implement this part's tasks on its branch and open a draft pull request."
            .to_owned(),
        model: Some("sonnet".to_owned()),
        effort: Some(Effort::Low),
        chosen_by: Some(ChosenBy::Artifact),
        capped: true,
    };
    job.readable_artifacts = vec![id(11), id(12)];
    job.approved = BTreeMap::from([(StationKind::Plan, id(11)), (StationKind::Spec, id(12))]);
    job.decisions = vec![DecisionMade {
        station: StationKind::Spec,
        question: "Where does the web header read the box width from?".to_owned(),
        answer: "The published package".to_owned(),
        note: Some("Keep one rule.".to_owned()),
    }];
    job.epic = Some(EpicContext {
        key: "EX-30".parse().unwrap(),
        title: "Statements fit on a phone".to_owned(),
        goal: "Every statement reads at 390 px without scrolling sideways. Done when the \
               header, the lines and the totals fit."
            .to_owned(),
        members: vec![
            EpicMember {
                key: "EX-14".parse().unwrap(),
                title: "Statement lines wrap their descriptions".to_owned(),
                state: State::Review,
            },
            EpicMember {
                key: "EX-17".parse().unwrap(),
                title: "Totals row stacks below 400 px".to_owned(),
                state: State::Plan,
            },
        ],
    });
    // Its project lets the build's agent resolve a conflict outside the contract files.
    job.agent_resolves_conflicts = true;
    job.scopes.insert(Scope::ReadArtifacts);
    job.budget = Workflow::standard().stations_in(State::Build)[0].budget;
    job.issued_at = ts("2026-10-20T10:00:00Z");
    job.deadline = ts("2026-10-20T12:00:00Z");
    job
}

/// The build (`artifact/v3`) answering [`part_build_job`]: its pull request targets part 1's
/// branch, and it asks a light check of the next station.
pub fn part_build_artifact(job: &Job) -> Artifact {
    let mut a = triage_artifact(job);
    a.schema = ArtifactSchema::V3;
    a.id = id(21);
    a.model = Some(ModelRef {
        name: "claude-sonnet-5-5".to_owned(),
        settings: BTreeMap::from([("effort".to_owned(), serde_json::json!("low"))]),
    });
    a.started_at = ts("2026-10-20T10:00:05Z");
    a.finished_at = ts("2026-10-20T10:31:10Z");
    a.summary = "The header lays its totals out in the computed box; draft pull request 42 \
                 targets part 1's branch."
        .to_owned();
    a.body = "## Changes\nThe header reads the box width.\n\n## Tests\ncargo test: 48 passed\n"
        .to_owned();
    a.links = vec![pull_request(42)];
    a.next = Some(thinking(Some("haiku"), Some(Effort::Low)));
    a.inputs = Inputs {
        item_digest: job.item.digest(),
        artifacts: vec![id(12)],
    };
    a.cost = Cost {
        tokens_in: 2_100_000,
        tokens_out: 31_000,
        usd_micros: 2_950_000,
    };
    a
}

/// The build of [`part_build_job`] that ran past its time budget (`artifact/v3`):
/// an error naming its cause, with what it had done under `## Progress`.
pub fn stopped_build_artifact(job: &Job) -> Artifact {
    let mut a = part_build_artifact(job);
    a.id = id(22);
    a.finished_at = ts("2026-10-20T11:00:05Z");
    a.verdict = Verdict::Error;
    a.summary = "The station could not finish; see the error.".to_owned();
    a.body = "## Error\n\nthe agent ran past its budget of 3600 s and was stopped\n\n\
              ## Progress\n\n- api: 1 commit on the branch (`4f2a9c1 fix(statement): read \
              the box width`), 2 files changed and not committed; kept for the next run at \
              `refs/thrum/unfinished/thrum/ex-12.1`.\n"
        .to_owned();
    a.links = Vec::new();
    a.next = None;
    a.cause = Some(thrum_protocol::Cause::TimeBudget);
    a
}

/// The build that carries on from [`stopped_build_artifact`] (`job/v3`): the
/// stopped run's artifact is readable, and its budget is half as large again.
pub fn continuing_build_job() -> Job {
    let mut job = part_build_job();
    job.id = id(23);
    job.readable_artifacts.push(id(22));
    job.continues = Some(id(22));
    job.budget.seconds = job.budget.seconds * 3 / 2;
    job
}

/// The build job (`job/v3`) of EX-50, built in a person's session and sent to Review with its
/// pull request, then sent back by a failing review: it has no approved spec, so the
/// board marks the build `fix_without_spec`; the feedback is what to fix, on the
/// pull request's own branch.
pub fn fix_build_job() -> Job {
    let mut job = part_build_job();
    job.id = id(50);
    job.item.key = "EX-50".parse().unwrap();
    job.item.title = "Statement header reads the box width".to_owned();
    job.item.body = "Built in a session; the pull request is example-app#48.".to_owned();
    job.item.kind = ItemKind::Feature;
    job.item.part_of = None;
    job.item.blocked_by = Vec::new();
    job.item.repositories[0].base = None;
    job.item.branch = Some("feat/statement-box-width".to_owned());
    job.item.links = vec![pull_request(48)];
    job.approved = BTreeMap::new();
    job.readable_artifacts = vec![id(51)];
    job.decisions = Vec::new();
    job.epic = None;
    job.station.model = None;
    job.station.effort = None;
    job.station.chosen_by = Some(ChosenBy::Step);
    job.station.capped = false;
    job.agent_resolves_conflicts = false;
    job.fix_without_spec = true;
    job.feedback = Some(
        "The review found blocking or major problems on the pull request (fix round 1 of 3). \
         Fix each one on the same branch, with new commits on top: never rebase, amend or \
         force-push.\n\n- [major] src/statement/header.rs:41: the width is read before the \
         totals are laid out, so a long total still overflows. Fix: read it after layout.\n"
            .to_owned(),
    );
    job
}

/// The review job (`job/v3`) of EX-12.1 in Review, in a project with `auto_fix`: one failing
/// review already sent it back to Build, of the three the project allows.
pub fn review_job() -> Job {
    let mut job = part_build_job();
    job.id = id(30);
    job.item.key = "EX-12".parse::<ItemKey>().unwrap().part_key(1).unwrap();
    job.item.title = "Box width from the totals".to_owned();
    job.item.state = State::Review;
    job.item.branch = Some("thrum/ex-12.1".to_owned());
    job.item.repositories[0].base = None;
    job.item.links = vec![pull_request(41)];
    if let Some(part) = job.item.part_of.as_mut() {
        part.number = 1;
        part.tasks = "- [ ] app: compute the box width from the totals".to_owned();
        part.stack = Some(StackPlace { index: 1, size: 2 });
        part.siblings.remove(0);
    }
    job.item.blocked_by = Vec::new();
    job.column = State::Review;
    job.step = 1;
    job.station = StationSpec {
        kind: StationKind::Review,
        name: "review".to_owned(),
        version: "1".to_owned(),
        instructions: "Review the pull request against the contract and the repository's rules."
            .to_owned(),
        model: None,
        effort: None,
        chosen_by: None,
        capped: false,
    };
    job.auto_fix = Some(AutoFix {
        rounds: 1,
        max_rounds: 3,
    });
    job.agent_resolves_conflicts = false;
    job.budget = Workflow::standard().stations_in(State::Review)[1].budget;
    job
}

/// The triage job (`job/v3`) of EX-40, a problem a reporter found with EX-12 once release
/// 1.5.0 closed it: the job carries what EX-12 shipped as.
pub fn follow_up_job() -> Job {
    let mut job = triage_job();
    job.schema = JobSchema::V3;
    job.id = id(40);
    job.item.key = "EX-40".parse().unwrap();
    job.item.title =
        "Problem after release: Totals sit outside the box on the statement".to_owned();
    job.item.body = "Since the update the closing total is cut off on my phone.".to_owned();
    job.item.context = BTreeMap::new();
    job.follows_up = Some(FollowsUp {
        key: "EX-12".parse().unwrap(),
        title: "Totals sit outside the box on the statement".to_owned(),
        state: State::Close,
        outcome: Some(thrum_protocol::Outcome::Done),
        released_version: Some("v1.5.0".to_owned()),
        links: vec![
            pull_request(41),
            Link {
                kind: LinkKind::Release,
                url: "https://github.com/example/example-app/releases/tag/v1.5.0"
                    .parse()
                    .unwrap(),
                title: Some("v1.5.0".to_owned()),
            },
        ],
        spec_summary: Some("Size the header box from its widest total.".to_owned()),
    });
    job
}

/// The triage job (`job/v3`) of EX-41, a second report of what EX-12 tracks while it is in
/// Build: the board listed EX-12 among the related items.
pub fn duplicate_job() -> Job {
    let mut job = triage_job();
    job.schema = JobSchema::V3;
    job.id = id(41);
    job.item.key = "EX-41".parse().unwrap();
    job.item.title = "Statement totals cut off".to_owned();
    job.item.body = "On my phone the closing total of the statement is cut off.".to_owned();
    job.related = vec![thrum_protocol::RelatedItem {
        key: "EX-12".parse().unwrap(),
        title: "Totals sit outside the box on the statement".to_owned(),
        state: State::Build,
        outcome: None,
        summary: Some("Size the header box from its widest total.".to_owned()),
        excerpt: None,
    }];
    job
}

/// The triage (`artifact/v3`) answering [`duplicate_job`]: the reporter confirmed it is the
/// same problem as EX-12, so it fails as its duplicate.
pub fn duplicate_artifact(job: &Job) -> Artifact {
    let mut a = triage_artifact(job);
    a.schema = ArtifactSchema::V3;
    a.id = id(42);
    a.verdict = Verdict::Fail;
    a.summary = "A duplicate of EX-12: the statement's header totals overflow their box on a \
                 phone. The reporter confirmed it is the same problem."
        .to_owned();
    a.body = "## Reason
The same problem as EX-12, which is being built: the header box is \
              sized for five-figure totals. The reporter confirmed it in the chat.\n"
        .to_owned();
    a.duplicate_of = Some("EX-12".parse().unwrap());
    a
}

/// The review (`artifact/v3`) answering [`review_job`]: a major finding fails it, a nit rides
/// along; the runner linked the review it posted on GitHub.
pub fn review_artifact(job: &Job) -> Artifact {
    let mut a = part_build_artifact(job);
    a.id = id(31);
    a.verdict = Verdict::Fail;
    a.summary = "One major finding: the width ignores negative totals.".to_owned();
    a.body = "## Findings\n\n- [major] lib/statement/box.dart:18: a negative total is \
              measured without its sign.\n- [nit] lib/statement/box.dart:4: the name says \
              height.\n\n## Contracts\nThe header's public API is unchanged.\n"
        .to_owned();
    a.links = vec![Link {
        kind: LinkKind::Other,
        url: "https://github.com/example/example-app/pull/41#pullrequestreview-7001"
            .parse()
            .unwrap(),
        title: Some("GitHub review of example-app#41".to_owned()),
    }];
    a.next = None;
    a.finished_at = ts("2026-10-20T10:12:40Z");
    a.cost = Cost {
        tokens_in: 1_400_000,
        tokens_out: 12_000,
        usd_micros: 1_820_000,
    };
    a.findings = vec![
        Finding {
            severity: Severity::Major,
            repository: None,
            file: "lib/statement/box.dart".to_owned(),
            line: Some(18),
            locations: Vec::new(),
            problem: "A total of -1 200 is measured as 1 200 digits wide without its sign, so \
                      the minus sign overflows the box."
                .to_owned(),
            fix: "Measure the formatted string, sign included.".to_owned(),
            verification: None,
        },
        Finding {
            severity: Severity::Nit,
            repository: None,
            file: "lib/statement/box.dart".to_owned(),
            line: Some(4),
            locations: Vec::new(),
            problem: "`boxHeight` holds a width.".to_owned(),
            fix: "Rename it `boxWidth`.".to_owned(),
            verification: None,
        },
    ];
    // What the runner checked out, for the board's merge.
    a.pull_requests = vec![thrum_protocol::PullRead {
        url: "https://github.com/example/example-app/pull/41"
            .parse()
            .unwrap(),
        repository: "example-app".to_owned(),
        head_sha: "4f1c2a9e0b7d3c5a8e6f1b2d4c7a9e0f3b5d8c1a".to_owned(),
        base: "thrum/ex-12.1".to_owned(),
        contract_files: Some(thrum_protocol::ContractRead::Touched { files: Vec::new() }),
    }];
    a.inputs = Inputs {
        item_digest: job.item.digest(),
        artifacts: Vec::new(),
    };
    a
}

/// [`review_artifact`] once the runner's verifier checked its blocking and major findings: one
/// confirmed fails it; a plausible and a rejected one ride along, and the body
/// says what each verifier found.
pub fn review_verified_artifact(job: &Job) -> Artifact {
    let mut a = review_artifact(job);
    a.id = id(32);
    a.summary = "One confirmed major finding: the width ignores negative totals.".to_owned();
    a.body = "## Findings\n\n- [major] lib/statement/box.dart:18: a negative total is \
              measured without its sign.\n- [major] lib/statement/box.dart:30: the cache may \
              outlive a locale change.\n- [blocking] lib/statement/box.dart:41: the total may \
              be null.\n\n## Verification\n\n- [major] lib/statement/box.dart:18: confirmed: \
              line 18 measures `total.abs()`.\n- [major] lib/statement/box.dart:30: plausible: \
              the cache is keyed by width only.\n- [blocking] lib/statement/box.dart:41: \
              rejected: `total` is non-nullable since line 12.\n\n## Contracts\nThe header's \
              public API is unchanged.\n"
        .to_owned();
    a.findings[0].verification = Some(Verification {
        result: VerifyResult::Confirmed,
        reason: "lib/statement/box.dart:18 measures `total.abs()`, dropping the sign.".to_owned(),
    });
    a.findings.truncate(1);
    a.findings.push(Finding {
        severity: Severity::Major,
        repository: None,
        file: "lib/statement/box.dart".to_owned(),
        line: Some(30),
        locations: Vec::new(),
        problem: "The cached width outlives a change of locale, so a French total is measured \
                  with English separators."
            .to_owned(),
        fix: "Key the cache by locale as well.".to_owned(),
        verification: Some(Verification {
            result: VerifyResult::Plausible,
            reason: "lib/statement/box.dart:30 keys the cache by width only; whether the locale \
                     changes while the box lives is not in the code."
                .to_owned(),
        }),
    });
    a.findings.push(Finding {
        severity: Severity::Blocking,
        repository: None,
        file: "lib/statement/box.dart".to_owned(),
        line: Some(41),
        locations: Vec::new(),
        problem: "A null total throws.".to_owned(),
        fix: "Default it to zero.".to_owned(),
        verification: Some(Verification {
            result: VerifyResult::Rejected,
            reason: "`total` is a non-nullable `Decimal` since lib/statement/box.dart:12."
                .to_owned(),
        }),
    });
    a
}

/// The review job (`job/v3`) of the next fix round, after [`review_verified_artifact`] sent the
/// item back to Build: it carries that review's findings without the rejected one,
/// and the head it read.
pub fn review_round_job() -> Job {
    let mut job = review_job();
    job.id = id(33);
    job.auto_fix = Some(AutoFix {
        rounds: 2,
        max_rounds: 3,
    });
    let last = review_verified_artifact(&review_job());
    job.last_review = Some(LastReview {
        artifact_id: last.id,
        findings: last
            .findings
            .into_iter()
            .filter(|f| {
                f.verification
                    .as_ref()
                    .is_none_or(|v| v.result != VerifyResult::Rejected)
            })
            .collect(),
        heads: last
            .pull_requests
            .into_iter()
            .map(|r| ReviewedHead {
                url: r.url,
                repository: r.repository,
                head_sha: r.head_sha,
            })
            .collect(),
    });
    job
}

/// The review (`artifact/v3`) answering [`review_round_job`]: the confirmed finding is fixed,
/// the plausible one no longer applies, and a new major finding names every place of its
/// pattern.
pub fn review_round_artifact(job: &Job) -> Artifact {
    let mut a = review_artifact(job);
    a.id = id(34);
    a.summary = "One new major finding in three places: totals are formatted without the \
                 locale. Both earlier findings are settled."
        .to_owned();
    a.body = "## Previous findings\n\n1. fixed: the width is measured on the formatted \
              string.\n2. not_applicable: the width cache was removed.\n\n## Findings\n\n- \
              [major] lib/statement/box.dart:52: a total is formatted without the locale; also \
              at lib/statement/footer.dart:20 and lib/statement/summary.dart.\n\n## \
              Contracts\nThe header's public API is unchanged.\n"
        .to_owned();
    a.finished_at = ts("2026-10-20T10:17:30Z");
    a.findings = vec![Finding {
        severity: Severity::Major,
        repository: None,
        file: "lib/statement/box.dart".to_owned(),
        line: Some(52),
        locations: vec![
            Location {
                file: "lib/statement/footer.dart".to_owned(),
                line: Some(20),
            },
            Location {
                file: "lib/statement/summary.dart".to_owned(),
                line: None,
            },
        ],
        problem: "A total of 1 200,50 in French is formatted as `1200.5`, so the box is sized \
                  for the wrong string."
            .to_owned(),
        fix: "Format with `NumberFormat.decimalPattern(locale)`.".to_owned(),
        verification: Some(Verification {
            result: VerifyResult::Confirmed,
            reason: "lib/statement/box.dart:52 calls `total.toString()`.".to_owned(),
        }),
    }];
    a.previous_findings = vec![
        PreviousFinding {
            finding: 1,
            status: PreviousStatus::Fixed,
            reason: None,
        },
        PreviousFinding {
            finding: 2,
            status: PreviousStatus::NotApplicable,
            reason: Some(
                "The width cache was removed; widths are measured on each build.".to_owned(),
            ),
        },
    ];
    a.pull_requests[0].head_sha = "9c0d7e1f2a3b4c5d6e7f8091a2b3c4d5e6f70812".to_owned();
    a
}

/// The verify job (`job/v3`) of EX-12 once it is merged and in Test: it carries the project's
/// feature map, the statement screen in full and the others as index lines.
pub fn verify_job() -> Job {
    let mut job = triage_job();
    job.schema = JobSchema::V3;
    job.id = id(50);
    job.item.state = State::Test;
    job.item.contract = Some(Contract {
        directive: "The three totals of the statement sit inside their box.".to_owned(),
        context: "The statement report's header block.".to_owned(),
        verification: "1. Open the March statement at 1280 px: each total is inside its box."
            .to_owned(),
    });
    job.item.labels = BTreeSet::from(["reports".to_owned()]);
    job.item.context = BTreeMap::new();
    job.column = State::Test;
    job.step = 0;
    job.station = StationSpec {
        kind: StationKind::Verify,
        name: "verify".to_owned(),
        version: "4".to_owned(),
        instructions: "Prove on stage that the merged change does what the item asked.".to_owned(),
        model: None,
        effort: None,
        chosen_by: None,
        capped: false,
    };
    job.conversation = None;
    job.scopes = BTreeSet::from([Scope::ReadItem, Scope::WriteArtifact]);
    job.budget = Workflow::standard().stations_in(State::Test)[0].budget;
    job.feature_map = Some(thrum_protocol::JobFeatureMap {
        version: 7,
        entries: vec![thrum_protocol::MapEntry {
            slug: "reports-statement".to_owned(),
            title: "Statement".to_owned(),
            kind: thrum_protocol::ScreenKind::Page,
            area: Some("reports".to_owned()),
            parent: None,
            step: None,
            url: Some("/reports/statement".to_owned()),
            menu: vec!["Reports".to_owned(), "Statement".to_owned()],
            summary: Some(
                "A party's statement for a period: the opening, movement and closing totals, \
                 then each entry."
                    .to_owned(),
            ),
            notes: Some("Pick the company first; the report opens on this month.".to_owned()),
            fields: vec!["Party".to_owned(), "From".to_owned(), "To".to_owned()],
            actions: vec![
                thrum_protocol::MapAction::label("Show"),
                thrum_protocol::MapAction::label("Export to PDF"),
            ],
            shortcuts: Vec::new(),
            api: vec![thrum_protocol::ApiCall {
                method: thrum_protocol::HttpMethod::Get,
                path: "/api/v1/reports/statement".to_owned(),
            }],
            status: thrum_protocol::MapStatus::Seen,
            stale_reason: None,
            seen_at: Some(ts("2026-10-15T10:20:00Z")),
            seen_by: Some("EX-9".to_owned()),
        }],
        index: vec![
            thrum_protocol::MapIndexEntry {
                slug: "invoices".to_owned(),
                title: "Invoices".to_owned(),
                parent: None,
                url: Some("/invoices".to_owned()),
                status: thrum_protocol::MapStatus::Seen,
            },
            thrum_protocol::MapIndexEntry {
                slug: "reports-aging".to_owned(),
                title: "Aging".to_owned(),
                parent: None,
                url: None,
                status: thrum_protocol::MapStatus::Stale,
            },
        ],
        flows: Vec::new(),
        flow_index: Vec::new(),
        omitted: 0,
    });
    job
}

/// [`verify_job`] for a project whose map holds screens inside screens, actions and a flow: the new
/// invoice, its Ticket form, the saved invoice, and "Issue a ticket
/// invoice" through them.
pub fn flow_verify_job() -> Job {
    use thrum_protocol::{
        ActionKind, MapAction, MapEntry, MapFlow, MapFlowLine, MapFlowStep, MapIndexEntry,
        MapStatus, ScreenKind,
    };
    let entry = |slug: &str, title: &str| MapEntry {
        slug: slug.to_owned(),
        title: title.to_owned(),
        kind: ScreenKind::Page,
        area: Some("invoices".to_owned()),
        parent: None,
        step: None,
        url: None,
        menu: Vec::new(),
        summary: None,
        notes: None,
        fields: Vec::new(),
        actions: Vec::new(),
        shortcuts: Vec::new(),
        api: Vec::new(),
        status: MapStatus::Seen,
        stale_reason: None,
        seen_at: Some(ts("2026-11-18T09:00:00Z")),
        seen_by: Some("survey".to_owned()),
    };
    let step = |entry: &str, action: Option<&str>, note: Option<&str>| MapFlowStep {
        entry: entry.to_owned(),
        action: action.map(str::to_owned),
        note: note.map(str::to_owned),
        stale: None,
    };
    let mut job = verify_job();
    job.id = id(0x6c);
    job.feature_map = Some(thrum_protocol::JobFeatureMap {
        version: 12,
        entries: vec![
            MapEntry {
                url: Some("/accounting/invoices".to_owned()),
                menu: vec!["Accounting".to_owned(), "Invoices".to_owned()],
                summary: Some("The list of invoices.".to_owned()),
                actions: vec![
                    MapAction {
                        to: Some("invoices-new".to_owned()),
                        ..MapAction::label("+ Travel Invoice")
                    },
                    MapAction {
                        kind: ActionKind::Row,
                        to: Some("invoice".to_owned()),
                        ..MapAction::label("Open an invoice")
                    },
                    MapAction::label("Export"),
                ],
                ..entry("invoices", "Invoices")
            },
            MapEntry {
                url: Some("/accounting/invoices/new".to_owned()),
                summary: Some(
                    "A new invoice: its header, then one tile per kind of item.".to_owned(),
                ),
                fields: vec!["Branch".to_owned(), "Customer".to_owned()],
                actions: vec![
                    MapAction {
                        kind: ActionKind::Tile,
                        to: Some("invoices-new-ticket".to_owned()),
                        condition: Some("Customer is disabled until a Branch is chosen".to_owned()),
                        ..MapAction::label("Ticket")
                    },
                    MapAction {
                        to: Some("invoice".to_owned()),
                        state: Some("saved as a draft".to_owned()),
                        changes_data: true,
                        ..MapAction::label("Save as Draft")
                    },
                ],
                ..entry("invoices-new", "New Invoice")
            },
            MapEntry {
                kind: ScreenKind::Form,
                parent: Some("invoices-new".to_owned()),
                step: Some("click the \"Ticket\" tile".to_owned()),
                fields: vec!["Ticket number".to_owned(), "Passenger".to_owned()],
                actions: vec![MapAction {
                    to: Some("invoices-new".to_owned()),
                    state: Some("an item line is added".to_owned()),
                    ..MapAction::label("Add")
                }],
                ..entry("invoices-new-ticket", "Ticket")
            },
            MapEntry {
                kind: ScreenKind::Record,
                parent: Some("invoices".to_owned()),
                step: Some("open a row".to_owned()),
                url: Some("/accounting/invoices/{id}".to_owned()),
                actions: vec![
                    MapAction {
                        state: Some("submitted".to_owned()),
                        changes_data: true,
                        ..MapAction::label("Submit")
                    },
                    MapAction {
                        kind: ActionKind::Tab,
                        status: MapStatus::Stale,
                        stale_reason: Some("the invoice has no Allocations tab".to_owned()),
                        ..MapAction::label("Allocations")
                    },
                ],
                seen_by: Some("EX-9".to_owned()),
                ..entry("invoice", "Invoice")
            },
        ],
        index: vec![MapIndexEntry {
            slug: "invoice-refund".to_owned(),
            title: "Refund".to_owned(),
            parent: Some("invoice".to_owned()),
            url: None,
            status: MapStatus::Seen,
        }],
        flows: vec![MapFlow {
            slug: "issue-a-ticket-invoice".to_owned(),
            title: "Issue a ticket invoice".to_owned(),
            summary: Some("A draft invoice with one ticket, then submitted.".to_owned()),
            steps: vec![
                step("invoices", Some("+ Travel Invoice"), None),
                step("invoices-new", None, Some("Choose a Branch")),
                step("invoices-new", Some("Ticket"), None),
                step("invoices-new-ticket", Some("Add"), None),
                step("invoices-new", Some("Save as Draft"), None),
                step("invoice", Some("Submit"), None),
            ],
            status: MapStatus::Seen,
            walked_at: Some(ts("2026-11-18T10:20:00Z")),
            walked_by: Some("EX-9".to_owned()),
        }],
        flow_index: vec![MapFlowLine {
            slug: "refund-a-ticket".to_owned(),
            title: "Refund a ticket".to_owned(),
            status: MapStatus::Stale,
        }],
        omitted: 0,
    });
    job
}

/// What [`verify_job`]'s run would have written as `feature-map/v1`, the format an
/// older runner still sends: the statement as the map says, with its screenshot, and the aging
/// report it could not reach by its menu.
pub fn feature_map_report_v1() -> thrum_protocol::feature_map::v1::FeatureMapReport {
    use thrum_protocol::feature_map::v1;
    v1::FeatureMapReport {
        schema: v1::FeatureMapSchema::V1,
        screens: vec![
            v1::ScreenObservation {
                slug: "reports-statement".to_owned(),
                reached: true,
                reason: None,
                title: Some("Statement".to_owned()),
                area: Some("reports".to_owned()),
                url: Some("/reports/statement".to_owned()),
                menu: vec!["Reports".to_owned(), "Statement".to_owned()],
                summary: None,
                notes: None,
                fields: Vec::new(),
                actions: vec!["Show".to_owned(), "Export to PDF".to_owned()],
                shortcuts: Vec::new(),
                api: vec![thrum_protocol::ApiCall {
                    method: thrum_protocol::HttpMethod::Get,
                    path: "/api/v1/reports/statement".to_owned(),
                }],
                screenshot: Some("01-statement-totals.png".to_owned()),
            },
            v1::ScreenObservation {
                slug: "reports-aging".to_owned(),
                reached: false,
                reason: Some(
                    "the Reports menu has no Aging entry; the page answers 404".to_owned(),
                ),
                title: None,
                area: None,
                url: None,
                menu: Vec::new(),
                summary: None,
                notes: None,
                fields: Vec::new(),
                actions: Vec::new(),
                shortcuts: Vec::new(),
                api: Vec::new(),
                screenshot: None,
            },
        ],
    }
}

/// What [`flow_verify_job`]'s run saw (`feature-map/v2`): the screens it used with
/// the actions it took, the data-changing ones included, an action that no longer works, a
/// screen it could not reach, and the flow it walked.
pub fn feature_map_report() -> thrum_protocol::FeatureMapReport {
    use thrum_protocol::{
        ActionKind, ActionObservation, FlowObservation, FlowStep, ScreenKind, ScreenObservation,
    };
    let step = |entry: &str, action: Option<&str>, note: Option<&str>| FlowStep {
        entry: entry.to_owned(),
        action: action.map(str::to_owned),
        note: note.map(str::to_owned),
    };
    thrum_protocol::FeatureMapReport::new(vec![
        ScreenObservation {
            title: Some("Invoices".to_owned()),
            area: Some("invoices".to_owned()),
            url: Some("/accounting/invoices".to_owned()),
            menu: vec!["Accounting".to_owned(), "Invoices".to_owned()],
            actions: vec![ActionObservation {
                kind: Some(ActionKind::Button),
                to: Some("invoices-new".to_owned()),
                changes_data: Some(false),
                ..ActionObservation::label("+ Travel Invoice")
            }],
            api: vec![thrum_protocol::ApiCall {
                method: thrum_protocol::HttpMethod::Get,
                path: "/api/v1/accounting/invoices".to_owned(),
            }],
            screenshot: Some("01-invoices.png".to_owned()),
            ..ScreenObservation::reached("invoices")
        },
        ScreenObservation {
            title: Some("New Invoice".to_owned()),
            area: Some("invoices".to_owned()),
            url: Some("/accounting/invoices/new".to_owned()),
            fields: vec!["Branch".to_owned(), "Customer".to_owned()],
            actions: vec![
                ActionObservation {
                    kind: Some(ActionKind::Tile),
                    to: Some("invoices-new-ticket".to_owned()),
                    condition: Some("Customer is disabled until a Branch is chosen".to_owned()),
                    ..ActionObservation::label("Ticket")
                },
                ActionObservation {
                    kind: Some(ActionKind::Button),
                    to: Some("invoice".to_owned()),
                    state: Some("saved as a draft".to_owned()),
                    changes_data: Some(true),
                    ..ActionObservation::label("Save as Draft")
                },
            ],
            ..ScreenObservation::reached("invoices-new")
        },
        ScreenObservation {
            title: Some("Ticket".to_owned()),
            kind: Some(ScreenKind::Form),
            parent: Some("invoices-new".to_owned()),
            step: Some("click the \"Ticket\" tile".to_owned()),
            fields: vec!["Ticket number".to_owned(), "Passenger".to_owned()],
            actions: vec![ActionObservation {
                to: Some("invoices-new".to_owned()),
                state: Some("an item line is added".to_owned()),
                ..ActionObservation::label("Add")
            }],
            screenshot: Some("02-ticket-form.png".to_owned()),
            ..ScreenObservation::reached("invoices-new-ticket")
        },
        ScreenObservation {
            title: Some("Invoice".to_owned()),
            kind: Some(ScreenKind::Record),
            parent: Some("invoices".to_owned()),
            step: Some("open a row".to_owned()),
            url: Some("/accounting/invoices/{id}".to_owned()),
            actions: vec![
                ActionObservation {
                    state: Some("submitted".to_owned()),
                    changes_data: Some(true),
                    ..ActionObservation::label("Submit")
                },
                ActionObservation {
                    stale: Some("the invoice has no Allocations tab".to_owned()),
                    ..ActionObservation::label("Allocations")
                },
            ],
            screenshot: Some("03-invoice-submitted.png".to_owned()),
            ..ScreenObservation::reached("invoice")
        },
        ScreenObservation {
            reached: false,
            reason: Some("the Reports menu has no Aging entry; the page answers 404".to_owned()),
            ..ScreenObservation::reached("reports-aging")
        },
    ])
    .with_flows(vec![FlowObservation {
        slug: "issue-a-ticket-invoice".to_owned(),
        title: Some("Issue a ticket invoice".to_owned()),
        summary: Some("A draft invoice with one ticket, then submitted.".to_owned()),
        steps: vec![
            step("invoices", Some("+ Travel Invoice"), None),
            step("invoices-new", None, Some("Choose a Branch")),
            step("invoices-new", Some("Ticket"), None),
            step("invoices-new-ticket", Some("Add"), None),
            step("invoices-new", Some("Save as Draft"), None),
            step("invoice", Some("Submit"), None),
        ],
    }])
}

/// A feature file of the example app, `feature/v1`.
pub const STATEMENT_FEATURE: &str = "---
id: statement-totals
title: Read a party's statement
area: Reports
screens: [reports-statement]
---

# Read a party's statement

A user opens a party's statement for a period and reads its opening, movement and closing totals.

## Sub-features

- `totals-in-box` shows each total inside its box at any width.
- `export-pdf` exports the statement as a PDF with the same totals.

## How to get to it (user POV)

- Reports › Statement.
- A party's page › `Statement` button.

## Driving it

Preconditions:

- Signed in to the test company with a party that has entries this month.

- **Open the statement.** Choose Reports › Statement. Handle: route `/reports/statement`. Expect: a heading `Statement`.
- **Show a party.** Pick the party and choose `Show`. Handle: button `Show`. Expect: three totals, each inside its box.

## Proof

- End state: the three totals sit inside their boxes at 1280 and 375 px.
- Side effects: None.

## Gotchas

- The report opens on this month; pick the period first.
";

/// [`verify_job`] for a project whose repository defines features and names a
/// doctor: the spec named `statement-totals`, and EX-12's pull request merged.
pub fn feature_verify_job() -> Job {
    use thrum_protocol::{
        DoctorCheck, DoctorMerge, FeatureChangeKind, FeatureIndexText, FeatureLine, JobDoctor,
        JobFeature, JobFeatures, SubFeatureLast, SubFeatureStatus,
    };
    let mut job = verify_job();
    job.id = id(55);
    job.station.version = "7".to_owned();
    job.features = Some(JobFeatures {
        named: vec![JobFeature {
            repository: "example-app".to_owned(),
            id: "statement-totals".to_owned(),
            title: "Read a party's statement".to_owned(),
            area: "Reports".to_owned(),
            path: ".thrum/features/statement-totals.md".to_owned(),
            sha: "4f1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a8b9c".to_owned(),
            text: STATEMENT_FEATURE.to_owned(),
            change: Some(FeatureChangeKind::Change),
            prove: vec!["totals-in-box".to_owned()],
            last: vec![SubFeatureLast {
                id: "totals-in-box".to_owned(),
                status: SubFeatureStatus::Failed,
                at: ts("2026-10-15T10:20:00Z"),
                item: Some("EX-9".to_owned()),
            }],
        }],
        index: vec![FeatureLine {
            repository: "example-app".to_owned(),
            id: "issue-invoice".to_owned(),
            title: "Issue an invoice".to_owned(),
            area: "Sales".to_owned(),
        }],
        readme: vec![FeatureIndexText {
            repository: "example-app".to_owned(),
            text: "# Features\n\n## Baseline preconditions\n\n- The test company exists.\n\n\
                   ## Features\n\n- [Read a party's statement](./statement-totals.md) totals.\n"
                .to_owned(),
        }],
        omitted: 0,
    });
    job.doctor = Some(JobDoctor {
        checks: vec![DoctorCheck {
            repository: "example-app".to_owned(),
            url: "https://stage.example.com/api/version".to_owned(),
            pointer: "/git_sha".to_owned(),
            label: "stage".to_owned(),
            merges: vec![DoctorMerge {
                pull: "https://github.com/example/example-app/pull/42".to_owned(),
                name: "example-app#42".to_owned(),
                sha: "9b8a7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b".to_owned(),
            }],
        }],
    });
    job
}

/// What [`feature_verify_job`]'s run proved (`feature-results/v1`).
pub fn feature_results() -> thrum_protocol::FeatureResults {
    use thrum_protocol::{
        FeatureNote, FeatureResult, FeatureResults, NoteKind, SubFeatureResult, SubFeatureStatus,
    };
    let mut r = FeatureResults::new(vec![FeatureResult {
        id: "statement-totals".to_owned(),
        repository: Some("example-app".to_owned()),
        sub_features: vec![SubFeatureResult {
            id: "totals-in-box".to_owned(),
            status: SubFeatureStatus::Proved,
            entry_points: vec![
                "Reports › Statement.".to_owned(),
                "A party's page › `Statement` button.".to_owned(),
            ],
            evidence: vec![
                "01-statement-1280.png".to_owned(),
                "02-statement-375.png".to_owned(),
            ],
            requests: vec!["req-7f3a".to_owned()],
            second_view: None,
            reason: None,
        }],
    }]);
    r.notes = vec![FeatureNote {
        feature: "statement-totals".to_owned(),
        repository: Some("example-app".to_owned()),
        kind: NoteKind::Drift,
        text: "The party's page names its button `Open statement`, not `Statement`.".to_owned(),
    }];
    r
}

/// What [`feature_verify_job`]'s doctor read when stage did not run the merge yet (`doctor/v1`).
pub fn doctor_report() -> thrum_protocol::DoctorReport {
    use thrum_protocol::{DoctorReading, DoctorReport, MergeReading};
    DoctorReport::new(vec![DoctorReading {
        repository: "example-app".to_owned(),
        url: "https://stage.example.com/api/version".to_owned(),
        label: "stage".to_owned(),
        deployed: Some("372c9eb0aa1b2c3d4e5f60718293a4b5c6d7e8f9".to_owned()),
        problem: None,
        merges: vec![MergeReading {
            pull: "https://github.com/example/example-app/pull/42".to_owned(),
            name: "example-app#42".to_owned(),
            sha: "9b8a7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b".to_owned(),
            deployed: Some(false),
        }],
    }])
}

/// [`spec_artifact`] that names the features its change touches.
pub fn feature_spec_artifact(job: &Job) -> Artifact {
    use thrum_protocol::{FeatureChange, FeatureChangeKind};
    let mut a = spec_artifact(job);
    a.decisions.clear();
    a.parts.clear();
    a.features = vec![
        FeatureChange {
            id: "statement-totals".to_owned(),
            repository: None,
            change: FeatureChangeKind::Change,
            sub_features: vec!["totals-in-box".to_owned()],
        },
        FeatureChange {
            id: "issue-invoice".to_owned(),
            repository: Some("example-app".to_owned()),
            change: FeatureChangeKind::Uses,
            sub_features: Vec::new(),
        },
    ];
    a
}
