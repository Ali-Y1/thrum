//! The standard's rules: what makes a job or an artifact malformed, and when an artifact
//! answers its job.

mod common;

use common::{
    box_width_decision, duplicate_artifact, duplicate_job, follow_up_job, id, part_build_artifact,
    part_build_job, review_artifact, review_job, spec_artifact, spec_job, triage_artifact,
    triage_job, ts,
};
use serde_json::{Value, json};
use thrum_protocol::{
    After, AnswerError, Artifact, ArtifactError, ArtifactSchema, AutoFix, ChosenBy, Decision,
    DecisionError, DecisionMade, DecisionOption, Effort, EpicMember, FileRef, FindingError,
    ItemKey, Job, JobError, JobSchema, Link, LinkKind, PartError, PartPlan, PartWait, RunnerKind,
    RunnerRef, Scope, Severity, Sha256, StackPlace, State, StationKind, Thinking, Verdict,
    check_decisions, check_parts, v2,
};

fn artifact_errors(a: &Artifact) -> Vec<ArtifactError> {
    a.validate().err().unwrap_or_default()
}

fn job_errors(j: &Job) -> Vec<JobError> {
    j.validate().err().unwrap_or_default()
}

fn answer_errors(a: &Artifact, j: &Job) -> Vec<AnswerError> {
    a.answers(j).err().unwrap_or_default()
}

fn file(name: &str) -> FileRef {
    FileRef {
        name: name.to_owned(),
        media_type: "image/png".to_owned(),
        sha256: Sha256::of(name.as_bytes()),
        bytes: 1_024,
    }
}

#[test]
fn fixtures_hold() {
    let job = triage_job();
    let artifact = triage_artifact(&job);
    assert_eq!(job.validate(), Ok(()));
    assert_eq!(artifact.validate(), Ok(()));
    assert_eq!(artifact.answers(&job), Ok(()));
}

#[test]
fn artifact_text_rules() {
    let job = triage_job();

    let mut a = triage_artifact(&job);
    a.finished_at = ts("2026-10-17T09:00:00Z");
    assert_eq!(artifact_errors(&a), [ArtifactError::FinishedBeforeStart]);

    let mut a = triage_artifact(&job);
    a.summary = "  ".to_owned();
    assert_eq!(artifact_errors(&a), [ArtifactError::Empty("summary")]);

    let mut a = triage_artifact(&job);
    a.summary = "One.\n\nTwo.".to_owned();
    assert_eq!(artifact_errors(&a), [ArtifactError::SummaryNotOneParagraph]);

    let mut a = triage_artifact(&job);
    a.summary = "x".repeat(801);
    assert_eq!(artifact_errors(&a), [ArtifactError::SummaryTooLong(801)]);

    let mut a = triage_artifact(&job);
    a.station.version = String::new();
    a.runner.id = " ".to_owned();
    assert_eq!(
        artifact_errors(&a),
        [
            ArtifactError::Empty("station.version"),
            ArtifactError::Empty("runner.id")
        ]
    );
}

#[test]
fn body_must_carry_the_kind_sections() {
    let job = triage_job();

    let mut a = triage_artifact(&job);
    a.body = "## Directive\nx\n## Severity\nlow".to_owned();
    assert_eq!(
        artifact_errors(&a),
        [ArtifactError::MissingSections {
            station: StationKind::Triage,
            verdict: Verdict::Pass,
            missing: vec!["Context", "Verification"],
        }]
    );

    // A crashed run needs only its Error section.
    let mut a = triage_artifact(&job);
    a.verdict = Verdict::Error;
    a.model = None;
    a.body = "## Error\nThe runner lost its checkout.".to_owned();
    assert_eq!(a.validate(), Ok(()));

    // Triage asking the reporter.
    let mut a = triage_artifact(&job);
    a.verdict = Verdict::NeedsHuman;
    a.body = "## Questions\n1. Which statement?".to_owned();
    assert_eq!(a.validate(), Ok(()));
}

#[test]
fn attachments_rules() {
    let job = triage_job();
    let mut a = triage_artifact(&job);
    a.files = vec![
        file("shot.png"),
        file("shot.png"),
        file("../etc"),
        file(".."),
    ];
    a.files[0].media_type = String::new();
    a.inputs.artifacts = vec![id(7), id(7), a.id];
    assert_eq!(
        artifact_errors(&a),
        [
            ArtifactError::Empty("files[].media_type"),
            ArtifactError::DuplicateFile("shot.png".to_owned()),
            ArtifactError::BadFileName("../etc".to_owned()),
            ArtifactError::BadFileName("..".to_owned()),
            ArtifactError::DuplicateInput(id(7)),
            ArtifactError::InputIsSelf,
        ]
    );
}

#[test]
fn runner_and_check_rules() {
    let job = triage_job();
    let mut a = triage_artifact(&job);
    a.runner.kind = RunnerKind::Github;
    assert_eq!(artifact_errors(&a), [ArtifactError::GithubRunWithoutUrl]);
    a.runner.run_url = Some(
        "https://github.com/example/example-app/actions/runs/1"
            .parse()
            .unwrap(),
    );
    assert_eq!(a.validate(), Ok(()));

    let mut check = triage_artifact(&job);
    check.station.kind = StationKind::Check;
    check.verdict = Verdict::Fail;
    check.body = "## Gates\nclippy: 2 warnings\n## Diff summary\n3 files".to_owned();
    assert_eq!(
        artifact_errors(&check),
        [ArtifactError::CheckWithoutPullRequest]
    );
    check.links.push(Link {
        kind: LinkKind::PullRequest,
        url: "https://github.com/example/example-app/pull/4"
            .parse()
            .unwrap(),
        title: None,
    });
    assert_eq!(check.validate(), Ok(()));
}

#[test]
fn answers_refuses_another_jobs_artifact() {
    let job = triage_job();
    let mut a = triage_artifact(&job);
    a.job = id(9);
    a.item = "EX-13".parse().unwrap();
    a.step = 1;
    a.station.version = "2".to_owned();
    a.inputs.artifacts = vec![id(5)];
    let errors = answer_errors(&a, &job);
    assert_eq!(
        errors,
        [
            AnswerError::WrongJob {
                expected: job.id,
                got: id(9)
            },
            AnswerError::WrongItem {
                expected: job.item.key.clone(),
                got: "EX-13".parse().unwrap()
            },
            AnswerError::WrongPlace,
            AnswerError::WrongStation,
            AnswerError::UnreadableInput(id(5)),
        ]
    );
    assert!(errors.iter().all(AnswerError::is_mismatch));
}

#[test]
fn answers_spots_a_stale_item() {
    let mut job = triage_job();
    let a = triage_artifact(&job);
    job.item.title.push_str(" (edited)");
    assert_eq!(answer_errors(&a, &job), [AnswerError::StaleItem]);
}

#[test]
fn overruns_are_flagged_not_mismatches() {
    let job = triage_job();
    let mut a = triage_artifact(&job);
    a.started_at = ts("2026-10-17T08:59:00Z");
    let over = i64::try_from(job.budget.seconds).unwrap() + 60;
    a.finished_at = a.started_at + chrono::Duration::seconds(over);
    a.cost.tokens_in = job.budget.tokens;
    a.cost.usd_micros = job.budget.usd_micros + 1;
    let errors = answer_errors(&a, &job);
    assert_eq!(
        errors,
        [
            AnswerError::StartedBeforeIssue,
            AnswerError::AfterDeadline,
            AnswerError::OverTokens {
                used: job.budget.tokens + 1_200,
                budget: job.budget.tokens
            },
            AnswerError::OverCost {
                used: job.budget.usd_micros + 1,
                budget: job.budget.usd_micros
            },
            AnswerError::OverTime {
                used: job.budget.seconds + 60,
                budget: job.budget.seconds
            },
        ]
    );
    assert!(!errors.iter().any(AnswerError::is_mismatch));
}

#[test]
fn job_rules() {
    let mut j = triage_job();
    j.deadline = j.issued_at;
    j.station.instructions = " ".to_owned();
    j.scopes.remove(&Scope::WriteArtifact);
    j.readable_artifacts = vec![id(3), id(3)];
    j.budget.tokens = 0;
    assert_eq!(
        job_errors(&j),
        [
            JobError::DeadlineNotAfterIssue,
            JobError::Empty("station.instructions"),
            JobError::MissingScope(Scope::WriteArtifact),
            JobError::ReadableWithoutScope,
            JobError::DuplicateReadable(id(3)),
            JobError::EmptyBudget,
        ]
    );
}

#[test]
fn conversation_approval_and_repository_rules() {
    let mut j = triage_job();
    assert_eq!(j.validate(), Ok(()));
    j.station.kind = StationKind::Plan;
    j.scopes.remove(&Scope::ReadMessages);
    let conversation = j.conversation.as_mut().unwrap();
    conversation.idle_seconds = 0;
    conversation.messages[0].from = thrum_protocol::ActorKind::Forge;
    j.approved.insert(StationKind::Plan, id(7));
    j.feedback = Some("  ".to_owned());
    j.item.repositories[0].github = Some("example".to_owned());
    assert_eq!(
        job_errors(&j),
        [
            JobError::Empty("feedback"),
            JobError::ApprovedNotReadable(StationKind::Plan),
            JobError::ConversationWithoutScopes,
            JobError::NoIdleLimit,
            JobError::MessageFromForge(1),
            JobError::BadGithubRepository("example-app".to_owned()),
        ]
    );

    // A spec job reads the plan staff approved, and carries their comment.
    let mut spec = triage_job();
    spec.station.kind = StationKind::Spec;
    spec.conversation = None;
    spec.readable_artifacts = vec![id(7)];
    spec.scopes.insert(Scope::ReadArtifacts);
    spec.approved.insert(StationKind::Plan, id(7));
    spec.feedback = Some("Keep the export out of it.".to_owned());
    assert_eq!(spec.validate(), Ok(()));
    for ok in ["example/app", "a-b/c_d.e"] {
        spec.item.repositories[0].github = Some(ok.to_owned());
        assert_eq!(spec.validate(), Ok(()), "{ok}");
    }
    for bad in ["/app", "example/", "a/b/c", "../x", "a b/c"] {
        spec.item.repositories[0].github = Some(bad.to_owned());
        assert!(spec.validate().is_err(), "{bad}");
    }
}

#[test]
fn a_passing_build_links_its_pull_request() {
    let job = triage_job();
    let mut build = triage_artifact(&job);
    build.station.kind = StationKind::Build;
    build.body = "## Changes\nThe header box grows.\n## Tests\ncargo test: 12 passed".to_owned();
    assert_eq!(
        artifact_errors(&build),
        [ArtifactError::BuildWithoutPullRequest]
    );
    build.links.push(Link {
        kind: LinkKind::PullRequest,
        url: "https://github.com/example/example-app/pull/9"
            .parse()
            .unwrap(),
        title: None,
    });
    assert_eq!(build.validate(), Ok(()));
    build.verdict = Verdict::Fail;
    build.links.clear();
    build.body = "## Reason\nThe tests do not build.".to_owned();
    assert_eq!(build.validate(), Ok(()));

    let mut spec = triage_artifact(&job);
    spec.station.kind = StationKind::Spec;
    spec.body = "## Why\n## Requirements\n## Design\n## Tasks".to_owned();
    assert_eq!(
        artifact_errors(&spec),
        [ArtifactError::MissingSections {
            station: StationKind::Spec,
            verdict: Verdict::Pass,
            missing: vec!["Verification"],
        }]
    );
}

/// A part waiting for `after` to be merged, as every v2 part does.
fn part(title: &str, repository: &str, after: &[u32]) -> PartPlan {
    PartPlan {
        title: title.to_owned(),
        repository: repository.to_owned(),
        tasks: "- [ ] one commit".to_owned(),
        after: after.iter().copied().map(After::merged).collect(),
        thinking: None,
    }
}

#[test]
fn a_passing_spec_may_split_its_item_into_parts() {
    let job = triage_job();
    let mut spec = triage_artifact(&job);
    spec.station.kind = StationKind::Spec;
    spec.body = "## Why\n## Requirements\n## Design\n## Tasks\n## Verification".to_owned();
    spec.parts = vec![
        part("calc-core profit", "example-app", &[]),
        part("invoice table", "example-app", &[1]),
    ];
    assert_eq!(spec.validate(), Ok(()));

    let mut one = spec.clone();
    one.parts.truncate(1);
    assert_eq!(
        artifact_errors(&one),
        [ArtifactError::Part(PartError::OnlyOne)]
    );

    let mut build = triage_artifact(&job);
    build.station.kind = StationKind::Plan;
    build.body = "## Approach\n## Files\n## Risks\n## Size".to_owned();
    build.parts = spec.parts.clone();
    assert_eq!(artifact_errors(&build), [ArtifactError::PartsOutsideSpec]);

    // A part changes one of the item's repositories; another is refused, not flagged.
    let mut elsewhere = spec.clone();
    elsewhere.parts[1].repository = "other-app".to_owned();
    let unknown = AnswerError::UnknownRepository {
        part: 2,
        repository: "other-app".to_owned(),
    };
    assert!(answer_errors(&elsewhere, &job).contains(&unknown));
    assert!(unknown.is_mismatch());
}

#[test]
fn parts_wait_for_each_other_without_a_circle() {
    let ok = [
        part("a", "r", &[]),
        part("b", "r", &[1]),
        part("c", "r", &[1, 2]),
    ];
    assert_eq!(check_parts(&ok, 0), []);
    assert_eq!(
        check_parts(&[part("a", "r", &[2]), part("b", "r", &[1])], 0),
        [PartError::Cycle]
    );
    assert_eq!(
        check_parts(&[part("a", "r", &[1]), part("b", "r", &[3, 0])], 0),
        [
            PartError::WaitsForItself(1),
            PartError::NoSuchPart { part: 2, after: 3 },
            PartError::NoSuchPart { part: 2, after: 0 },
        ]
    );
    assert_eq!(
        check_parts(&[part("", " ", &[]), part("b", "r", &[1, 1])], 0),
        [
            PartError::Empty(1, "title"),
            PartError::Empty(1, "repository"),
            PartError::DuplicateWait { part: 2, after: 1 },
        ]
    );
    // Added to an item with two parts: numbered from 3, waiting for an existing one is fine,
    // and one new part is enough.
    assert_eq!(check_parts(&[part("c", "r", &[2])], 2), []);
    assert_eq!(
        check_parts(&[part("c", "r", &[4])], 2),
        [PartError::NoSuchPart { part: 3, after: 4 }]
    );
    let many: Vec<PartPlan> = (0..21).map(|i| part(&format!("p{i}"), "r", &[])).collect();
    assert_eq!(check_parts(&many, 0), [PartError::TooMany]);
}

#[test]
fn a_job_runs_in_the_column_its_item_stands_in() {
    let mut j = triage_job();
    j.station.kind = StationKind::Review;
    j.conversation = None;
    j.column = State::Review;
    j.step = 1;
    assert_eq!(
        job_errors(&j),
        [JobError::ItemNotInColumn {
            state: State::Plan,
            column: State::Review,
        }]
    );
    j.item.state = State::Review;
    assert_eq!(j.validate(), Ok(()));
}

#[test]
fn wire_format_is_strict() {
    let job = triage_job();
    let a = triage_artifact(&job);
    let mut value = serde_json::to_value(&a).unwrap();
    assert_eq!(value["schema"], "artifact/v2");
    assert_eq!(value["verdict"], "pass");
    assert_eq!(value["column"], "plan");
    assert_eq!(value["step"], 0);

    value["schema"] = "artifact/v1".into();
    assert!(serde_json::from_value::<Artifact>(value.clone()).is_err());
    value["schema"] = "artifact/v2".into();
    value["mood"] = "fine".into();
    assert!(serde_json::from_value::<Artifact>(value.clone()).is_err());
    value.as_object_mut().unwrap().remove("mood");
    let back: Artifact = serde_json::from_value(value).unwrap();
    assert_eq!(back, a);

    let mut job_value = serde_json::to_value(&job).unwrap();
    job_value["item"]["key"] = "ex-12".into();
    assert!(serde_json::from_value::<Job>(job_value).is_err());
}

// ---------------------------------------------------------------------------------------
// v3

fn key(s: &str) -> ItemKey {
    s.parse().unwrap()
}

fn think(model: Option<&str>, effort: Option<Effort>) -> Thinking {
    Thinking {
        model: model.map(str::to_owned),
        effort,
    }
}

#[test]
fn v3_fixtures_hold() {
    let spec_job = spec_job();
    let spec = spec_artifact(&spec_job);
    assert_eq!(spec_job.validate(), Ok(()));
    assert_eq!(spec.validate(), Ok(()));
    assert_eq!(spec.answers(&spec_job), Ok(()));

    let build_job = part_build_job();
    let build = part_build_artifact(&build_job);
    assert_eq!(build_job.validate(), Ok(()));
    assert_eq!(build.validate(), Ok(()));
    assert_eq!(build.answers(&build_job), Ok(()));
}

#[test]
fn v3_round_trips() {
    let job = part_build_job();
    let value = serde_json::to_value(&job).unwrap();
    assert_eq!(value["schema"], "job/v3");
    assert_eq!(value["item"]["key"], "EX-12.2");
    assert_eq!(value["item"]["part_of"]["siblings"][0]["key"], "EX-12.1");
    assert_eq!(value["item"]["repositories"][0]["base"], "thrum/ex-12.1");
    assert_eq!(value["station"]["chosen_by"], "artifact");
    assert_eq!(value["station"]["capped"], true);
    assert_eq!(serde_json::from_value::<Job>(value).unwrap(), job);

    let build = part_build_artifact(&job);
    let value = serde_json::to_value(&build).unwrap();
    assert_eq!(value["schema"], "artifact/v3");
    assert_eq!(value["next"], json!({ "model": "haiku", "effort": "low" }));
    assert_eq!(serde_json::from_value::<Artifact>(value).unwrap(), build);

    let spec = spec_artifact(&spec_job());
    let value = serde_json::to_value(&spec).unwrap();
    assert_eq!(
        value["parts"][1]["after"],
        json!([{ "part": 1, "wait": "stack" }])
    );
    assert_eq!(
        value["parts"][2]["after"],
        json!([{ "part": 1, "wait": "merged" }])
    );
    assert_eq!(
        serde_json::from_value::<Artifact>(value.clone()).unwrap(),
        spec
    );

    // A wait defaults to stack; capped defaults to false and is left out when false.
    let mut short = value;
    short["parts"][1]["after"] = json!([{ "part": 1 }]);
    let read: Artifact = serde_json::from_value(short).unwrap();
    assert_eq!(read.parts[1].after, [After::stack(1)]);
    let mut uncapped = part_build_job();
    uncapped.station.capped = false;
    let value = serde_json::to_value(&uncapped).unwrap();
    assert!(value["station"].get("capped").is_none());
}

#[test]
fn v2_documents_still_read_and_write_the_same() {
    // The v2 fixtures write exactly what they wrote before v3 (schemas/examples).
    let job = triage_job();
    let value = serde_json::to_value(&job).unwrap();
    assert_eq!(value["schema"], "job/v2");
    assert!(value["station"].get("chosen_by").is_none());
    assert_eq!(serde_json::from_value::<Job>(value.clone()).unwrap(), job);
    let wire: v2::Job = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(&wire).unwrap(), value);

    // A v2 spec's parts wait for merged parts, by number.
    let mut doc = serde_json::to_value(triage_artifact(&job)).unwrap();
    doc["station"]["kind"] = "spec".into();
    doc["body"] = "## Why\n## Requirements\n## Design\n## Tasks\n## Verification".into();
    doc["parts"] = json!([
        { "title": "a", "repository": "example-app", "tasks": "- [ ] a" },
        { "title": "b", "repository": "example-app", "tasks": "- [ ] b", "after": [1] },
    ]);
    let read: Artifact = serde_json::from_value(doc.clone()).unwrap();
    assert_eq!(read.schema, ArtifactSchema::V2);
    assert_eq!(read.parts[1].after, [After::merged(1)]);
    assert_eq!(read.parts[1].thinking, None);
    assert_eq!(read.next, None);
    assert_eq!(read.validate(), Ok(()));
    assert_eq!(serde_json::to_value(&read).unwrap(), doc);

    // What the runner's agent and `thrumctl submit --parts-file` write today.
    let part: v2::PartPlan = serde_json::from_value(doc["parts"][1].clone()).unwrap();
    assert_eq!(PartPlan::from(part), read.parts[1]);
}

#[test]
fn v2_parsing_stays_strict() {
    let job = triage_job();
    let artifact = serde_json::to_value(triage_artifact(&job)).unwrap();
    let refused = |doc: &Value| serde_json::from_value::<Artifact>(doc.clone()).is_err();

    let mut a = artifact.clone();
    a["next"] = json!({ "effort": "low" });
    assert!(refused(&a), "next on v2");
    let mut a = artifact.clone();
    a["item"] = "EX-12.1".into();
    assert!(refused(&a), "part key on v2");
    let mut a = artifact.clone();
    a["parts"] =
        json!([{ "title": "a", "repository": "r", "tasks": "t", "after": [{ "part": 1 }] }]);
    assert!(refused(&a), "v3 waits on v2");
    let mut a = artifact.clone();
    a["schema"] = "artifact/v3".into();
    a["parts"] = json!([{ "title": "a", "repository": "r", "tasks": "t", "after": [1] }]);
    assert!(refused(&a), "v2 waits on v3");
    let mut a = artifact.clone();
    a["schema"] = "artifact/v3".into();
    a["next"] = json!({ "effort": "low", "mood": "fine" });
    assert!(refused(&a), "unknown field in next");
    let mut a = artifact.clone();
    a["schema"] = "artifact/v4".into();
    assert!(refused(&a));
    a.as_object_mut().unwrap().remove("schema");
    assert!(refused(&a));

    let doc = serde_json::to_value(&job).unwrap();
    let refused = |doc: &Value| serde_json::from_value::<Job>(doc.clone()).is_err();
    let mut j = doc.clone();
    j["item"]["repositories"][0]["base"] = "thrum/ex-12.1".into();
    assert!(refused(&j), "base on v2");
    let mut j = doc.clone();
    j["station"]["chosen_by"] = "step".into();
    assert!(refused(&j), "chosen_by on v2");
    let mut j = doc.clone();
    j["station"]["capped"] = false.into();
    assert!(refused(&j), "capped on v2");
    let mut j = doc.clone();
    j["item"]["key"] = "EX-12.1".into();
    assert!(refused(&j), "part key on v2");
    // In v3 a part key parses; validation asks for its place (job_v3_rules).
    let mut j = doc.clone();
    j["schema"] = "job/v3".into();
    j["item"]["key"] = "EX-12.1".into();
    let read: Job = serde_json::from_value(j).unwrap();
    assert_eq!(job_errors(&read), [JobError::PartKey(key("EX-12.1"))]);
    let mut j = doc;
    j["schema"] = "job/v3".into();
    j["item"]["repositories"][0]["base"] = "main".into();
    j["station"]["chosen_by"] = "step".into();
    assert!(!refused(&j));
}

#[test]
fn v3_content_on_a_v2_value_is_an_error() {
    let mut a = spec_artifact(&spec_job());
    a.schema = ArtifactSchema::V2;
    a.item = key("EX-12.1");
    a.next = Some(think(None, Some(Effort::Low)));
    assert_eq!(
        artifact_errors(&a),
        [
            ArtifactError::NotInV2("item"),
            ArtifactError::NotInV2("next"),
            ArtifactError::NotInV2("parts[].after[].wait"),
            ArtifactError::NotInV2("parts[].thinking"),
            ArtifactError::NotInV2("decisions"),
        ]
    );
    let refused = serde_json::to_value(&a).unwrap_err().to_string();
    assert!(refused.contains("not part of artifact/v2"), "{refused}");

    let mut j = part_build_job();
    j.schema = JobSchema::V2;
    assert_eq!(
        job_errors(&j),
        [
            JobError::NotInV2("item.key"),
            JobError::NotInV2("item.part_of.siblings[].key"),
            JobError::NotInV2("item.part_of.siblings[].stack"),
            JobError::NotInV2("item.part_of.stack"),
            JobError::NotInV2("item.blocked_by[].key"),
            JobError::NotInV2("item.blocked_by[].until"),
            JobError::NotInV2("item.branch"),
            JobError::NotInV2("item.repositories[].base"),
            JobError::NotInV2("station.chosen_by"),
            JobError::NotInV2("station.capped"),
            JobError::NotInV2("decisions"),
            JobError::NotInV2("epic"),
        ]
    );
    assert!(serde_json::to_value(&j).is_err());

    // The same content tagged v3 is fine.
    j.schema = JobSchema::V3;
    assert_eq!(j.validate(), Ok(()));
}

#[test]
fn next_rules() {
    let job = part_build_job();
    let mut a = part_build_artifact(&job);
    a.verdict = Verdict::Fail;
    a.links.clear();
    a.body = "## Reason\nThe tests do not build.".to_owned();
    assert_eq!(artifact_errors(&a), [ArtifactError::NextWithoutPass]);

    let mut a = part_build_artifact(&job);
    a.next = Some(Thinking::default());
    assert_eq!(artifact_errors(&a), [ArtifactError::Empty("next")]);
    a.next = Some(think(Some(" "), None));
    assert_eq!(artifact_errors(&a), [ArtifactError::Empty("next.model")]);
    a.next = Some(think(Some("opus"), None));
    assert_eq!(a.validate(), Ok(()));
}

fn v3_part(repository: &str, after: &[After], thinking: Option<Thinking>) -> PartPlan {
    PartPlan {
        title: "p".to_owned(),
        repository: repository.to_owned(),
        tasks: "- [ ] t".to_owned(),
        after: after.to_vec(),
        thinking,
    }
}

#[test]
fn v3_parts_rules() {
    let ok = [
        v3_part("api", &[], Some(think(Some("sonnet"), None))),
        v3_part("api", &[After::stack(1)], None),
        v3_part("web", &[After::stack(1), After::merged(2)], None),
        v3_part("api", &[After::stack(2), After::merged(1)], None),
    ];
    assert_eq!(check_parts(&ok, 0), []);

    // One branch to build on: two stack waits in the part's own repository are refused, one
    // in another repository does not count.
    let two = [
        v3_part("api", &[], None),
        v3_part("api", &[], None),
        v3_part("api", &[After::stack(1), After::stack(2)], None),
        v3_part("web", &[After::stack(1), After::stack(2)], None),
    ];
    assert_eq!(
        check_parts(&two, 0),
        [PartError::StacksOnTwo {
            part: 3,
            repository: "api".to_owned()
        }]
    );

    let bad = [
        v3_part("api", &[After::stack(1)], Some(Thinking::default())),
        v3_part(
            "api",
            &[After::stack(1), After::merged(1), After::stack(4)],
            Some(think(Some(""), Some(Effort::Low))),
        ),
    ];
    assert_eq!(
        check_parts(&bad, 0),
        [
            PartError::Empty(1, "thinking"),
            PartError::WaitsForItself(1),
            PartError::Empty(2, "thinking.model"),
            PartError::DuplicateWait { part: 2, after: 1 },
            PartError::NoSuchPart { part: 2, after: 4 },
        ]
    );

    // Stack waits make circles too.
    assert_eq!(
        check_parts(
            &[
                v3_part("api", &[After::stack(2)], None),
                v3_part("web", &[After::merged(1)], None),
            ],
            0
        ),
        [PartError::Cycle]
    );

    // Thinking and waits ride on parts, so only a passing spec carries them.
    let job = spec_job();
    let mut plan = spec_artifact(&job);
    plan.station.kind = StationKind::Plan;
    plan.body = "## Approach\n## Files\n## Risks\n## Size".to_owned();
    assert_eq!(artifact_errors(&plan), [ArtifactError::PartsOutsideSpec]);
    assert_eq!(PartWait::default(), PartWait::Stack);
}

#[test]
fn job_v3_rules() {
    let mut j = part_build_job();
    j.station.chosen_by = Some(ChosenBy::Staff);
    j.item.repositories[0].base = Some(" ".to_owned());
    assert_eq!(
        job_errors(&j),
        [
            JobError::Empty("item.repositories[].base"),
            JobError::CappedNotByArtifactOrSort,
        ]
    );
    // The step caps the sort's choice as it caps an artifact's ask; the step's own
    // is never capped.
    let mut j = part_build_job();
    j.station.chosen_by = Some(ChosenBy::Sort);
    assert!(j.station.capped);
    assert_eq!(job_errors(&j), []);
    j.station.chosen_by = Some(ChosenBy::Step);
    assert_eq!(job_errors(&j), [JobError::CappedNotByArtifactOrSort]);

    // A part key names its place among its item's parts.
    let mut j = part_build_job();
    j.item.key = key("EX-12.3");
    j.item.part_of.as_mut().unwrap().siblings[0].key = key("EX-13.1");
    assert_eq!(
        job_errors(&j),
        [
            JobError::PartKey(key("EX-12.3")),
            JobError::PartKey(key("EX-13.1")),
        ]
    );
    let mut j = part_build_job();
    j.item.part_of = None;
    assert_eq!(job_errors(&j), [JobError::PartKey(key("EX-12.2"))]);

    // A stack place is an index from 1 to its size; a branch is never blank.
    let mut j = part_build_job();
    let share = j.item.part_of.as_mut().unwrap();
    share.stack = Some(StackPlace { index: 3, size: 2 });
    share.siblings[1].stack = Some(StackPlace { index: 0, size: 1 });
    j.item.branch = Some(" ".to_owned());
    assert_eq!(
        job_errors(&j),
        [
            JobError::Empty("item.branch"),
            JobError::StackPlace(key("EX-12.2")),
            JobError::StackPlace(key("EX-12.3")),
        ]
    );

    // A part filed by an earlier version keeps its plain key.
    let mut j = part_build_job();
    j.item.key = key("EX-14");
    assert_eq!(j.validate(), Ok(()));

    // A parent lists its parts by their keys.
    let mut parent = spec_job();
    let summary = part_build_job().item.part_of.unwrap().siblings;
    parent.item.parts = summary.clone();
    assert_eq!(parent.validate(), Ok(()));
    parent.item.parts[1].number = 2;
    assert_eq!(job_errors(&parent), [JobError::PartKey(key("EX-12.3"))]);
}

// ---------------------------------------------------------------------------------------
// Decisions

fn option(label: &str, recommended: bool) -> DecisionOption {
    DecisionOption {
        label: label.to_owned(),
        effect: None,
        recommended,
    }
}

fn decision(id: &str, options: Vec<DecisionOption>, other: bool) -> Decision {
    Decision {
        id: id.to_owned(),
        question: "Which ADR number?".to_owned(),
        why: None,
        options,
        other,
    }
}

/// A build that stops for staff with `decisions`.
fn held_build(decisions: Vec<Decision>) -> Artifact {
    let mut a = part_build_artifact(&part_build_job());
    a.verdict = Verdict::NeedsHuman;
    a.links.clear();
    a.next = None;
    a.body = "## Handover\nADR-0037 is taken.".to_owned();
    a.decisions = decisions;
    a
}

#[test]
fn decision_rules() {
    let ok = [
        decision(
            "adr-number",
            vec![option("ADR-0040", true), option("ADR-0037", false)],
            false,
        ),
        // One option is enough when a free-text answer is allowed.
        decision("one-way", vec![option("Yes", false)], true),
    ];
    assert_eq!(check_decisions(&ok), []);

    let mut blank = decision(" ", vec![option(" ", false)], true);
    blank.question = String::new();
    blank.why = Some("  ".to_owned());
    blank.options[0].effect = Some(String::new());
    let seven = (1..=7).map(|n| option(&format!("o{n}"), false)).collect();
    let bad = [
        blank,
        decision(
            "Adr_Number",
            vec![option("a", true), option("b", true)],
            true,
        ),
        decision("adr", Vec::new(), true),
        decision("adr", vec![option("a", false)], false),
        decision("many", seven, true),
    ];
    assert_eq!(
        check_decisions(&bad),
        [
            DecisionError::Empty(1, "id"),
            DecisionError::Empty(1, "question"),
            DecisionError::Empty(1, "why"),
            DecisionError::Empty(1, "options[].label"),
            DecisionError::Empty(1, "options[].effect"),
            DecisionError::BadId(2, "Adr_Number".to_owned()),
            DecisionError::TwoRecommended(2),
            DecisionError::Options(3, 0),
            DecisionError::DuplicateId(4, "adr".to_owned()),
            DecisionError::OneOptionWithoutOther(4),
            DecisionError::Options(5, 7),
        ]
    );

    let eleven: Vec<Decision> = (1..=11)
        .map(|n| decision(&format!("d{n}"), vec![option("a", false)], true))
        .collect();
    assert_eq!(check_decisions(&eleven), [DecisionError::TooMany]);
}

#[test]
fn decisions_block_on_needs_human_and_stay_open_on_a_passing_plan_or_spec() {
    // Blocking: any station that stops for a person.
    let held = held_build(vec![box_width_decision()]);
    assert_eq!(held.validate(), Ok(()));
    assert!(held.decisions_block());

    // Open: a passing spec (the fixture) or plan.
    let spec = spec_artifact(&spec_job());
    assert_eq!(spec.validate(), Ok(()));
    assert!(!spec.decisions_block());
    let mut plan = spec.clone();
    plan.station.kind = StationKind::Plan;
    plan.parts.clear();
    plan.body = "## Approach\n## Files\n## Risks\n## Size".to_owned();
    assert_eq!(plan.validate(), Ok(()));

    // Anything else is refused, and the decisions are still checked.
    let mut build = part_build_artifact(&part_build_job());
    build.decisions = vec![decision("adr", Vec::new(), true)];
    assert_eq!(
        artifact_errors(&build),
        [
            ArtifactError::DecisionsOutOfPlace {
                station: StationKind::Build,
                verdict: Verdict::Pass,
            },
            ArtifactError::Decision(DecisionError::Options(1, 0)),
        ]
    );
    let mut failed = spec;
    failed.verdict = Verdict::Fail;
    failed.parts.clear();
    failed.body = "## Reason\nNo.".to_owned();
    assert_eq!(
        artifact_errors(&failed),
        [ArtifactError::DecisionsOutOfPlace {
            station: StationKind::Spec,
            verdict: Verdict::Fail,
        }]
    );
    let mut errored = held_build(vec![box_width_decision()]);
    errored.verdict = Verdict::Error;
    errored.body = "## Error\nboom".to_owned();
    assert_eq!(
        artifact_errors(&errored),
        [ArtifactError::DecisionsOutOfPlace {
            station: StationKind::Build,
            verdict: Verdict::Error,
        }]
    );

    // v2 cannot carry them.
    let mut v2 = held_build(vec![box_width_decision()]);
    v2.schema = ArtifactSchema::V2;
    v2.item = "EX-14".parse().unwrap();
    assert_eq!(artifact_errors(&v2), [ArtifactError::NotInV2("decisions")]);
}

#[test]
fn decisions_round_trip() {
    let spec = spec_artifact(&spec_job());
    let value = serde_json::to_value(&spec).unwrap();
    assert_eq!(
        value["decisions"][0],
        json!({
            "id": "web-width-source",
            "question": "Where does the web header read the box width from?",
            "why": "Part 3 waits for part 1's merge only if it reads the published package.",
            "options": [
                { "label": "The published package",
                  "effect": "Part 3 waits for part 1 to be merged.", "recommended": true },
                { "label": "Its own copy of the rule",
                  "effect": "Part 3 starts at once; the rule lives in two places." },
            ],
            "other": true,
        })
    );
    assert_eq!(
        serde_json::from_value::<Artifact>(value.clone()).unwrap(),
        spec
    );

    // `other` defaults to true, `recommended` to false; unknown fields are refused.
    let mut short = value.clone();
    short["decisions"] =
        json!([{ "id": "a", "question": "Which ADR number?", "options": [{ "label": "x" }] }]);
    let read: Artifact = serde_json::from_value(short.clone()).unwrap();
    assert_eq!(
        read.decisions,
        [decision("a", vec![option("x", false)], true)]
    );
    let mut odd = short.clone();
    odd["decisions"][0]["blocking"] = json!(true);
    assert!(serde_json::from_value::<Artifact>(odd).is_err());
    let mut odd = short;
    odd["decisions"][0]["options"][0]["default"] = json!(true);
    assert!(serde_json::from_value::<Artifact>(odd).is_err());

    // A v2 document never carries them.
    let mut doc = serde_json::to_value(triage_artifact(&triage_job())).unwrap();
    doc["decisions"] = value["decisions"].clone();
    assert!(serde_json::from_value::<Artifact>(doc).is_err());

    // The job's answered decisions.
    let job = part_build_job();
    let value = serde_json::to_value(&job).unwrap();
    assert_eq!(
        value["decisions"],
        json!([{ "station": "spec",
                 "question": "Where does the web header read the box width from?",
                 "answer": "The published package", "note": "Keep one rule." }])
    );
    assert_eq!(serde_json::from_value::<Job>(value).unwrap(), job);
    let mut doc = serde_json::to_value(triage_job()).unwrap();
    doc["decisions"] = json!([{ "station": "spec", "question": "q", "answer": "a" }]);
    assert!(
        serde_json::from_value::<Job>(doc).is_err(),
        "decisions on job/v2"
    );
}

#[test]
fn a_job_carries_whole_answers() {
    let mut j = part_build_job();
    j.decisions.push(DecisionMade {
        station: StationKind::Build,
        question: " ".to_owned(),
        answer: String::new(),
        note: Some(" ".to_owned()),
    });
    assert_eq!(
        job_errors(&j),
        [
            JobError::Empty("decisions[].question"),
            JobError::Empty("decisions[].answer"),
            JobError::Empty("decisions[].note"),
        ]
    );
}

#[test]
fn a_job_carries_its_items_epic() {
    // A part's job carries its item's epic, with the epic's other members.
    let job = part_build_job();
    let value = serde_json::to_value(&job).unwrap();
    assert_eq!(
        value["epic"],
        json!({
            "key": "EX-30",
            "title": "Statements fit on a phone",
            "goal": "Every statement reads at 390 px without scrolling sideways. Done when the \
                     header, the lines and the totals fit.",
            "members": [
                { "key": "EX-14", "title": "Statement lines wrap their descriptions",
                  "state": "review" },
                { "key": "EX-17", "title": "Totals row stacks below 400 px", "state": "plan" },
            ],
        })
    );
    assert_eq!(serde_json::from_value::<Job>(value.clone()).unwrap(), job);

    // An epic alone in it: no members key; strict as every field.
    let mut alone = value.clone();
    alone["epic"] = json!({ "key": "EX-30", "title": "Phones", "goal": "" });
    let read: Job = serde_json::from_value(alone.clone()).unwrap();
    assert_eq!(read.epic.as_ref().map(|e| e.members.len()), Some(0));
    assert_eq!(read.validate(), Ok(()));
    let mut odd = alone.clone();
    odd["epic"]["state"] = json!("open");
    assert!(serde_json::from_value::<Job>(odd).is_err());
    let mut odd = value.clone();
    odd["epic"]["members"][0]["outcome"] = json!("done");
    assert!(serde_json::from_value::<Job>(odd).is_err());

    // job/v2 never carries it.
    let mut doc = serde_json::to_value(triage_job()).unwrap();
    doc["epic"] = alone["epic"].clone();
    assert!(
        serde_json::from_value::<Job>(doc).is_err(),
        "epic on job/v2"
    );
}

#[test]
fn an_epic_and_its_members_are_items_and_the_others() {
    let mut j = part_build_job();
    let epic = j.epic.as_mut().unwrap();
    epic.title = " ".to_owned();
    epic.key = key("EX-30.1");
    epic.members[0].key = key("EX-14.2");
    // The part's item is EX-12: it is not one of the "other" members.
    epic.members.push(EpicMember {
        key: key("EX-12"),
        title: "Totals sit outside the box on the statement".to_owned(),
        state: State::Build,
    });
    assert_eq!(
        job_errors(&j),
        [
            JobError::Empty("epic.title"),
            JobError::EpicPartKey(key("EX-30.1")),
            JobError::EpicPartKey(key("EX-14.2")),
            JobError::EpicListsItself(key("EX-12")),
        ]
    );
}

#[test]
fn a_follow_ups_job_carries_what_its_origin_shipped_as() {
    // the triage of a follow-up reads the released item it points at.
    let job = follow_up_job();
    assert_eq!(job.validate(), Ok(()));
    let value = serde_json::to_value(&job).unwrap();
    assert_eq!(
        value["follows_up"],
        json!({
            "key": "EX-12",
            "title": "Totals sit outside the box on the statement",
            "state": "close",
            "outcome": "done",
            "released_version": "v1.5.0",
            "links": [
                { "kind": "pull_request",
                  "url": "https://github.com/example/example-app/pull/41" },
                { "kind": "release",
                  "url": "https://github.com/example/example-app/releases/tag/v1.5.0",
                  "title": "v1.5.0" },
            ],
            "spec_summary": "Size the header box from its widest total.",
        })
    );
    assert_eq!(serde_json::from_value::<Job>(value.clone()).unwrap(), job);

    // Only the key, the title and the state are required; strict as every field.
    let mut bare = value.clone();
    bare["follows_up"] = json!({ "key": "EX-12", "title": "Totals", "state": "ship" });
    let read: Job = serde_json::from_value(bare.clone()).unwrap();
    assert_eq!(read.follows_up.as_ref().map(|f| f.links.len()), Some(0));
    assert_eq!(read.validate(), Ok(()));
    let mut odd = bare.clone();
    odd["follows_up"]["space"] = json!("acme");
    assert!(serde_json::from_value::<Job>(odd).is_err());

    // job/v2 never carries it.
    let mut doc = serde_json::to_value(triage_job()).unwrap();
    doc["follows_up"] = bare["follows_up"].clone();
    assert!(
        serde_json::from_value::<Job>(doc).is_err(),
        "follows_up on job/v2"
    );
    let mut j = job.clone();
    j.schema = JobSchema::V2;
    assert_eq!(job_errors(&j), [JobError::NotInV2("follows_up")]);
}

#[test]
fn a_follow_up_points_at_another_item() {
    let mut j = follow_up_job();
    let origin = j.follows_up.as_mut().unwrap();
    origin.title = " ".to_owned();
    origin.released_version = Some(String::new());
    origin.key = key("EX-40");
    assert_eq!(
        job_errors(&j),
        [
            JobError::Empty("follows_up.title"),
            JobError::Empty("follows_up.released_version"),
            JobError::FollowsUpItself(key("EX-40")),
        ]
    );
    j.follows_up.as_mut().unwrap().key = key("EX-12.1");
    assert_eq!(
        job_errors(&j)[2..],
        [JobError::FollowsUpPartKey(key("EX-12.1"))]
    );
}

#[test]
fn review_fixtures_hold() {
    let job = review_job();
    assert_eq!(job.validate(), Ok(()));
    let review = review_artifact(&job);
    assert_eq!(review.validate(), Ok(()));
    assert_eq!(review.answers(&job), Ok(()));
    let value = serde_json::to_value(&review).unwrap();
    assert_eq!(value["findings"][0]["severity"], "major");
    assert_eq!(serde_json::from_value::<Artifact>(value).unwrap(), review);
    let value = serde_json::to_value(&job).unwrap();
    assert_eq!(value["auto_fix"], json!({ "rounds": 1, "max_rounds": 3 }));
    assert_eq!(serde_json::from_value::<Job>(value).unwrap(), job);
}

#[test]
fn a_reviews_verdict_follows_its_findings() {
    let job = review_job();
    // Only minor and nit findings: it passes.
    let mut a = review_artifact(&job);
    a.findings[0].severity = Severity::Minor;
    assert_eq!(
        artifact_errors(&a),
        [ArtifactError::FailWithoutBlockingFinding]
    );
    a.verdict = Verdict::Pass;
    assert_eq!(a.validate(), Ok(()));
    // A blocking one never passes.
    a.findings[1].severity = Severity::Blocking;
    assert_eq!(artifact_errors(&a), [ArtifactError::BlockingFindingOnPass]);
    assert_eq!(a.blocking_findings().count(), 1);
    // needs_human holds what is still open, whatever it is.
    a.verdict = Verdict::NeedsHuman;
    a.body = "## Handover\nThree rounds did not fix it.\n".to_owned();
    assert_eq!(a.validate(), Ok(()));
    // A failing review without structured findings stays as it was in earlier versions.
    let mut prose = review_artifact(&job);
    prose.findings.clear();
    assert_eq!(prose.validate(), Ok(()));
}

#[test]
fn findings_belong_to_a_review_and_are_whole() {
    let build_job = part_build_job();
    let mut build = part_build_artifact(&build_job);
    build.findings = review_artifact(&review_job()).findings;
    assert_eq!(
        artifact_errors(&build),
        [
            ArtifactError::FindingsOutsideReview,
            ArtifactError::BlockingFindingOnPass,
        ]
    );
    let mut a = review_artifact(&review_job());
    a.findings[0].problem = " ".to_owned();
    a.findings[1].line = Some(0);
    assert_eq!(
        artifact_errors(&a),
        [
            ArtifactError::Finding(FindingError::Empty(1, "problem")),
            ArtifactError::Finding(FindingError::LineZero(2)),
        ]
    );
    // artifact/v2 cannot carry them.
    let mut v2 = review_artifact(&review_job());
    v2.schema = ArtifactSchema::V2;
    v2.item = key("EX-12");
    assert_eq!(artifact_errors(&v2), [ArtifactError::NotInV2("findings")]);
    // Strict: an unknown field of a finding is refused.
    let mut doc = serde_json::to_value(review_artifact(&review_job())).unwrap();
    doc["findings"][0]["blocking"] = json!(true);
    assert!(serde_json::from_value::<Artifact>(doc).is_err());
    let mut doc = serde_json::to_value(review_artifact(&review_job())).unwrap();
    doc["findings"][0]["severity"] = json!("critical");
    assert!(serde_json::from_value::<Artifact>(doc).is_err());
}

#[test]
fn auto_fix_rides_on_a_review_job_only() {
    let mut j = review_job();
    j.auto_fix = Some(AutoFix {
        rounds: 4,
        max_rounds: 3,
    });
    assert_eq!(
        job_errors(&j),
        [JobError::AutoFixRounds(AutoFix {
            rounds: 4,
            max_rounds: 3
        })]
    );
    let mut j = part_build_job();
    j.auto_fix = Some(AutoFix {
        rounds: 0,
        max_rounds: 0,
    });
    assert_eq!(
        job_errors(&j),
        [
            JobError::AutoFixOutsideReview,
            JobError::AutoFixRounds(AutoFix {
                rounds: 0,
                max_rounds: 0
            }),
        ]
    );
    // job/v2 never carries it.
    let mut doc = serde_json::to_value(triage_job()).unwrap();
    doc["auto_fix"] = json!({ "rounds": 0, "max_rounds": 3 });
    assert!(serde_json::from_value::<Job>(doc).is_err());
}

#[test]
fn only_the_board_writes_a_sort_and_v2_names_neither() {
    // A sort the board ran: open decisions on a pass, never v2.
    let mut sort = spec_artifact(&spec_job());
    sort.station.kind = StationKind::Sort;
    sort.station.name = "sort".to_owned();
    sort.runner = RunnerRef {
        kind: RunnerKind::Board,
        id: "board".to_owned(),
        run_url: None,
    };
    sort.parts.clear();
    sort.next = None;
    sort.body = "## Answers\n| question | answer |".to_owned();
    assert_eq!(sort.validate(), Ok(()));
    assert!(!sort.decisions_block());
    let text = serde_json::to_string(&sort).unwrap();
    assert_eq!(serde_json::from_str::<Artifact>(&text).unwrap(), sort);
    let mut as_v2 = sort.clone();
    as_v2.schema = ArtifactSchema::V2;
    as_v2.decisions.clear();
    assert_eq!(
        artifact_errors(&as_v2),
        [
            ArtifactError::NotInV2("station.kind"),
            ArtifactError::NotInV2("runner.kind"),
        ]
    );
    assert!(serde_json::to_string(&as_v2).is_err());
    // A v2 document never names a sort.
    let mut v2_doc = serde_json::to_value(spec_artifact(&spec_job())).unwrap();
    v2_doc["schema"] = "artifact/v2".into();
    v2_doc["station"]["kind"] = "sort".into();
    assert!(serde_json::from_value::<Artifact>(v2_doc).is_err());

    // The board's runner writes nothing else, and nobody else writes a sort.
    let mut by_device = sort.clone();
    by_device.runner.kind = RunnerKind::Device;
    assert_eq!(
        artifact_errors(&by_device),
        [ArtifactError::BoardRunnerOutOfPlace]
    );
    let mut board_spec = spec_artifact(&spec_job());
    board_spec.runner.kind = RunnerKind::Board;
    assert_eq!(
        artifact_errors(&board_spec),
        [ArtifactError::BoardRunnerOutOfPlace]
    );
}

#[test]
fn a_triage_names_the_related_item_its_item_duplicates() {
    let job = duplicate_job();
    let a = duplicate_artifact(&job);
    assert_eq!(artifact_errors(&a), []);
    assert_eq!(answer_errors(&a, &job), []);
    let value = serde_json::to_value(&a).unwrap();
    assert_eq!(value["duplicate_of"], "EX-12");
    assert_eq!(serde_json::from_value::<Artifact>(value).unwrap(), a);

    // Suspected: staff decide.
    let mut held = a.clone();
    held.verdict = Verdict::NeedsHuman;
    held.body = "## Handover\nIt was closed as won't do; the reporter disagrees.\n".to_owned();
    assert_eq!(artifact_errors(&held), []);

    // Only an item the job listed: never another space's, never the item itself.
    let mut other = a.clone();
    other.duplicate_of = Some(key("EX-7"));
    assert_eq!(
        answer_errors(&other, &job),
        [AnswerError::DuplicateNotRelated(key("EX-7"))]
    );
    assert!(AnswerError::DuplicateNotRelated(key("EX-7")).is_mismatch());
    other.duplicate_of = Some(key("EX-41"));
    assert_eq!(
        answer_errors(&other, &job),
        [AnswerError::DuplicateNotRelated(key("EX-41"))]
    );
}

#[test]
fn only_a_triage_that_fails_or_holds_names_a_duplicate() {
    let job = duplicate_job();
    let mut a = duplicate_artifact(&job);
    a.verdict = Verdict::Pass;
    a.body = common::TRIAGE_BODY.to_owned();
    a.duplicate_of = Some(key("EX-12.1"));
    assert_eq!(
        artifact_errors(&a),
        [
            ArtifactError::DuplicateOutOfPlace(Verdict::Pass),
            ArtifactError::DuplicateOfPart(key("EX-12.1")),
        ]
    );
    let mut review = review_artifact(&review_job());
    review.duplicate_of = Some(key("EX-12"));
    assert_eq!(
        artifact_errors(&review),
        [ArtifactError::DuplicateOutsideTriage]
    );
    let mut v2 = duplicate_artifact(&job);
    v2.schema = ArtifactSchema::V2;
    assert_eq!(
        artifact_errors(&v2),
        [ArtifactError::NotInV2("duplicate_of")]
    );
    // Strict: a v2 document never carries it.
    let mut doc = serde_json::to_value(triage_artifact(&triage_job())).unwrap();
    doc["duplicate_of"] = json!("EX-12");
    assert!(serde_json::from_value::<Artifact>(doc).is_err());
}

#[test]
fn a_related_items_excerpt_is_v3_and_bounded() {
    let job = spec_job();
    assert!(job.related[0].excerpt.is_some());
    assert_eq!(job_errors(&job), []);
    let back: Job = serde_json::from_value(serde_json::to_value(&job).unwrap()).unwrap();
    assert_eq!(back, job);
    // job/v2 never carries it.
    let mut j = job.clone();
    j.schema = JobSchema::V2;
    assert!(job_errors(&j).contains(&JobError::NotInV2("related[].excerpt")));
    // An empty or long excerpt is refused.
    let mut j = job.clone();
    let e = j.related[0].excerpt.as_mut().unwrap();
    e.section = " ".to_owned();
    e.text = "x".repeat(thrum_protocol::EXCERPT_MAX_CHARS + 1);
    assert_eq!(
        job_errors(&j),
        [
            JobError::Empty("related[].excerpt"),
            JobError::ExcerptTooLong
        ]
    );
}

#[test]
fn a_root_context_is_v3_bounded_and_never_empty() {
    let mut job = spec_job();
    job.context = Some(thrum_protocol::RootContext {
        org: Some("Accounting for small shops.".to_owned()),
        project: None,
    });
    assert_eq!(job_errors(&job), []);
    let back: Job = serde_json::from_value(serde_json::to_value(&job).unwrap()).unwrap();
    assert_eq!(back, job);
    let mut j = job.clone();
    j.schema = JobSchema::V2;
    assert!(job_errors(&j).contains(&JobError::NotInV2("context")));
    let mut j = job.clone();
    j.context = Some(thrum_protocol::RootContext {
        org: Some(" ".to_owned()),
        project: Some("x".repeat(thrum_protocol::CONTEXT_MAX_CHARS + 1)),
    });
    assert_eq!(
        job_errors(&j),
        [
            JobError::Empty("context.org"),
            JobError::ContextTooLong("context.project")
        ]
    );
    j.context = Some(thrum_protocol::RootContext {
        org: None,
        project: None,
    });
    assert_eq!(job_errors(&j), [JobError::Empty("context")]);
}
