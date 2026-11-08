//! Fixtures shared by the tests: one intake triage job and the artifact that answers it
//! (`v2`), and a split spec with an open decision and a stacked part's build that carries
//! the item's answered decisions and its item's epic (`v3`), and a review in a fix loop that
//! fails on a major finding (`v3`), and the triage of a follow-up of a released item
//! (`v3`), and a triage that rules its item a duplicate of a related one (`v3`). They are also written out as the examples under `schemas/examples/`.

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use thrum_protocol::{
    ActorKind, After, Artifact, ArtifactSchema, AutoFix, ChosenBy, Contract, Conversation, Cost,
    Decision, DecisionMade, DecisionOption, Effort, EpicContext, EpicMember, FileRef, Finding,
    FollowsUp, Inputs, ItemKey, ItemKind, ItemSnapshot, Job, JobSchema, Link, LinkKind, Message,
    ModelRef, PartOf, PartPlan, PartSummary, Repository, RunnerKind, RunnerRef, Scope, Severity,
    Sha256, StackPlace, State, StationKind, StationRef, StationSpec, Thinking, Verdict, Wait,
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
        decisions: Vec::new(),
        epic: None,
        follows_up: None,
        auto_fix: None,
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
        duplicate_of: None,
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
            problem: "A total of -1 200 is measured as 1 200 digits wide without its sign, so \
                      the minus sign overflows the box."
                .to_owned(),
            fix: "Measure the formatted string, sign included.".to_owned(),
        },
        Finding {
            severity: Severity::Nit,
            repository: None,
            file: "lib/statement/box.dart".to_owned(),
            line: Some(4),
            problem: "`boxHeight` holds a width.".to_owned(),
            fix: "Rename it `boxWidth`.".to_owned(),
        },
    ];
    a.inputs = Inputs {
        item_digest: job.item.digest(),
        artifacts: Vec::new(),
    };
    a
}
