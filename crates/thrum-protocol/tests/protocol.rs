//! The standard's rules: what makes a job or an artifact malformed, and when an artifact
//! answers its job.

mod common;

use common::{
    box_width_decision, continuing_build_job, duplicate_artifact, duplicate_job,
    feature_map_report, feature_map_report_v1, feature_results, feature_spec_artifact,
    feature_verify_job, fix_build_job, flow_verify_job, follow_up_job, id, part_build_artifact,
    part_build_job, review_artifact, review_job, review_round_artifact, review_round_job,
    review_verified_artifact, spec_artifact, spec_job, stopped_build_artifact, triage_artifact,
    triage_job, ts, verify_job, waiting_plan_artifact,
};
use serde_json::{Value, json};
use thrum_protocol::{
    After, AnswerError, Answered, Artifact, ArtifactError, ArtifactSchema, AutoFix, Cause,
    ChosenBy, Decision, DecisionError, DecisionMade, DecisionOption, Effort, EpicMember, FileRef,
    FindingError, ItemKey, Job, JobError, JobSchema, Link, LinkKind, MAX_FINDINGS, MAX_PULL_READS,
    PREVIOUS_REASON_MAX_CHARS, PartError, PartPlan, PartWait, PreviousFinding, PreviousStatus,
    RunnerKind, RunnerRef, Scope, Severity, Sha256, StackPlace, State, StationKind, Thinking,
    Until, Verdict, VerifyResult, WaitAsk, WaitError, check_decisions, check_parts, v2,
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
            JobError::NotInV2("agent_resolves_conflicts"),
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
        answered: None,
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

/// `d` answered in the session that asked it.
fn answered(mut d: Decision, answer: &str) -> Decision {
    d.answered = Some(Answered {
        answer: answer.to_owned(),
        note: None,
    });
    d
}

#[test]
fn a_session_answers_its_own_decisions_and_no_agent_does() {
    let two = || vec![option("ADR-0040", true), option("ADR-0037", false)];
    // An option's label (spaces aside), or the person's own text when that is allowed.
    let ok = [
        answered(decision("by-label", two(), false), " ADR-0040 "),
        answered(decision("own-text", two(), true), "ADR-0099, a new one"),
    ];
    assert_eq!(check_decisions(&ok), []);
    assert_eq!(ok[0].chosen(), Some(0));
    assert_eq!(ok[1].chosen(), None);
    assert!(!ok[0].is_open());

    let mut noted = answered(decision("noted", two(), true), "ADR-0040");
    noted.answered.as_mut().unwrap().note = Some(" ".to_owned());
    let bad = [
        answered(decision("blank", two(), true), "  "),
        answered(decision("not-offered", two(), false), "ADR-0099"),
        noted,
    ];
    assert_eq!(
        check_decisions(&bad),
        [
            DecisionError::Empty(1, "answered.answer"),
            DecisionError::AnswerNotAnOption(2),
            DecisionError::Empty(3, "answered.note"),
        ]
    );

    // A session's build may carry what the person answered: the place rules hold for the
    // decisions it asks, and an answered one asks nothing.
    let mut build = part_build_artifact(&part_build_job());
    build.runner.kind = RunnerKind::Session;
    build.runner.run_url = None;
    build.decisions = vec![answered(decision("adr", two(), false), "ADR-0040")];
    assert_eq!(build.validate(), Ok(()));
    build.decisions.push(decision("still-open", two(), false));
    assert_eq!(
        artifact_errors(&build),
        [ArtifactError::DecisionsOutOfPlace {
            station: StationKind::Build,
            verdict: Verdict::Pass,
        }]
    );

    // An agent asks; it never answers.
    let mut spec = spec_artifact(&spec_job());
    spec.decisions = vec![answered(decision("adr", two(), false), "ADR-0040")];
    assert_eq!(
        artifact_errors(&spec),
        [ArtifactError::AnsweredOutsideSession]
    );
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
    v2.pull_requests.clear();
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
fn only_confirmed_or_unverified_findings_decide_a_review() {
    let job = review_job();
    let verified = review_verified_artifact(&job);
    assert_eq!(verified.validate(), Ok(()));
    assert_eq!(verified.answers(&job), Ok(()));
    let value = serde_json::to_value(&verified).unwrap();
    assert_eq!(value["findings"][2]["verification"]["result"], "rejected");
    assert_eq!(serde_json::from_value::<Artifact>(value).unwrap(), verified);
    let counted: Vec<u32> = verified
        .blocking_findings()
        .filter_map(|f| f.line)
        .collect();
    assert_eq!(counted, [18]);
    // Plausible and rejected ones do not count: without the confirmed one it passes.
    let mut a = verified.clone();
    a.findings.remove(0);
    assert_eq!(
        artifact_errors(&a),
        [ArtifactError::FailWithoutBlockingFinding]
    );
    a.verdict = Verdict::Pass;
    assert_eq!(a.validate(), Ok(()));
    // A confirmed one never passes.
    a.findings[0].verification.as_mut().unwrap().result = VerifyResult::Confirmed;
    assert_eq!(artifact_errors(&a), [ArtifactError::BlockingFindingOnPass]);
    // A stored review without the field reads as it did: its major finding counts.
    let stored = review_artifact(&job);
    assert!(stored.findings.iter().all(|f| f.verification.is_none()));
    assert_eq!(stored.blocking_findings().count(), 1);
    // Strict: an unknown field of a verification, or an unknown result, is refused.
    let mut doc = serde_json::to_value(&verified).unwrap();
    doc["findings"][0]["verification"]["by"] = json!("agent");
    assert!(serde_json::from_value::<Artifact>(doc).is_err());
    let mut doc = serde_json::to_value(&verified).unwrap();
    doc["findings"][0]["verification"]["result"] = json!("likely");
    assert!(serde_json::from_value::<Artifact>(doc).is_err());
}

#[test]
fn a_malformed_or_session_verification_is_refused_whole() {
    let job = review_job();
    let mut a = review_verified_artifact(&job);
    a.runner = RunnerRef {
        kind: RunnerKind::Session,
        ..a.runner.clone()
    };
    a.findings[1].severity = Severity::Minor;
    a.findings[2].verification.as_mut().unwrap().reason = String::new();
    assert_eq!(
        artifact_errors(&a),
        [
            ArtifactError::VerificationFromSession,
            ArtifactError::Finding(FindingError::VerificationOnAdvice(2)),
            ArtifactError::Finding(FindingError::Empty(3, "verification reason")),
        ]
    );
}

#[test]
fn a_fresh_session_verifies_but_answers_no_decision() {
    let mut a = review_verified_artifact(&review_job());
    a.runner = RunnerRef {
        kind: RunnerKind::Session,
        fresh: true,
        ..a.runner.clone()
    };
    assert_eq!(a.validate(), Ok(()));
    let back: Artifact = serde_json::from_value(serde_json::to_value(&a).unwrap()).unwrap();
    assert!(back.runner.fresh);

    a.verdict = Verdict::NeedsHuman;
    a.decisions = vec![Decision {
        id: "gates".to_owned(),
        question: "Which gate?".to_owned(),
        why: None,
        options: Vec::new(),
        other: true,
        answered: Some(thrum_protocol::Answered {
            answer: "All".to_owned(),
            note: None,
        }),
    }];
    assert!(artifact_errors(&a).contains(&ArtifactError::AnsweredOutsideSession));

    a.runner.kind = RunnerKind::Device;
    assert!(artifact_errors(&a).contains(&ArtifactError::FreshOutsideSession));
}

#[test]
fn review_round_fixtures_hold() {
    let job = review_round_job();
    assert_eq!(job.validate(), Ok(()));
    let review = review_round_artifact(&job);
    assert_eq!(review.validate(), Ok(()));
    assert_eq!(review.answers(&job), Ok(()));
    let value = serde_json::to_value(&job).unwrap();
    let last = &value["last_review"];
    assert_eq!(last["artifact_id"], json!(id(32)));
    let lines: Vec<&Value> = last["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| &f["line"])
        .collect();
    assert_eq!(lines, [&json!(18), &json!(30)]);
    assert_eq!(
        last["heads"][0]["head_sha"],
        "4f1c2a9e0b7d3c5a8e6f1b2d4c7a9e0f3b5d8c1a"
    );
    assert_eq!(serde_json::from_value::<Job>(value).unwrap(), job);
    let value = serde_json::to_value(&review).unwrap();
    assert_eq!(
        value["findings"][0]["locations"],
        json!([
            { "file": "lib/statement/footer.dart", "line": 20 },
            { "file": "lib/statement/summary.dart" },
        ])
    );
    assert_eq!(value["previous_findings"][1]["status"], "not_applicable");
    assert_eq!(serde_json::from_value::<Artifact>(value).unwrap(), review);
    // A single-place finding is written as an older runner wrote it.
    let value = serde_json::to_value(review_artifact(&review_job())).unwrap();
    assert_eq!(value["findings"][0].get("locations"), None);
    assert_eq!(value.get("previous_findings"), None);
    // Strict: an unknown field of a location, or an unknown status, is refused.
    let mut doc = serde_json::to_value(&review).unwrap();
    doc["findings"][0]["locations"][0]["column"] = json!(4);
    assert!(serde_json::from_value::<Artifact>(doc).is_err());
    let mut doc = serde_json::to_value(&review).unwrap();
    doc["previous_findings"][0]["status"] = json!("partly_fixed");
    assert!(serde_json::from_value::<Artifact>(doc).is_err());
}

#[test]
fn last_review_rides_on_a_fix_round_only() {
    let mut j = review_round_job();
    j.auto_fix = Some(AutoFix {
        rounds: 0,
        max_rounds: 3,
    });
    let last = j.last_review.as_mut().unwrap();
    last.heads[0].head_sha = "4F1C".to_owned();
    last.findings[1].fix = " ".to_owned();
    assert_eq!(
        job_errors(&j),
        [
            JobError::LastReviewOutOfPlace,
            JobError::LastReviewFinding(FindingError::Empty(2, "fix")),
            JobError::LastReviewBadSha(1, "4F1C".to_owned()),
        ]
    );
    let mut j = review_round_job();
    j.auto_fix = None;
    let last = j.last_review.as_mut().unwrap();
    last.findings.clear();
    last.heads.clear();
    assert_eq!(
        job_errors(&j),
        [
            JobError::LastReviewOutOfPlace,
            JobError::Empty("last_review")
        ]
    );
    // At most as many heads as a review reads pull requests, each with its repository, and
    // one per pull request.
    let mut j = review_round_job();
    let last = j.last_review.as_mut().unwrap();
    let head = last.heads[0].clone();
    last.heads[0].repository = " ".to_owned();
    last.heads.push(head.clone());
    let mut other = head;
    other.url = "https://github.com/example/example-app/pull/42"
        .parse()
        .unwrap();
    last.heads
        .extend(std::iter::repeat_n(other, MAX_PULL_READS - 1));
    assert_eq!(
        job_errors(&j),
        [
            JobError::LastReviewTooManyHeads,
            JobError::LastReviewHeadNoRepository(1),
            JobError::LastReviewHeadTwice(2),
        ]
        .into_iter()
        .chain((4..=MAX_PULL_READS as u32 + 1).map(JobError::LastReviewHeadTwice))
        .collect::<Vec<_>>()
    );
    // A session-answered round has findings and no heads; a build never carries it.
    let mut j = review_round_job();
    j.last_review.as_mut().unwrap().heads.clear();
    assert_eq!(job_errors(&j), []);
    let mut build = part_build_job();
    build.last_review = review_round_job().last_review;
    assert_eq!(job_errors(&build), [JobError::LastReviewOutOfPlace]);
    // job/v2 never carries it.
    let mut v2 = triage_job();
    v2.last_review = review_round_job().last_review;
    assert_eq!(
        job_errors(&v2),
        [
            JobError::LastReviewOutOfPlace,
            JobError::NotInV2("last_review"),
        ]
    );
    let mut doc = serde_json::to_value(triage_job()).unwrap();
    doc["last_review"] = serde_json::to_value(review_round_job().last_review).unwrap();
    assert!(serde_json::from_value::<Job>(doc).is_err());
}

#[test]
fn a_status_is_numbered_and_says_why_unless_fixed() {
    let job = review_round_job();
    let status = |finding, status, reason: Option<String>| PreviousFinding {
        finding,
        status,
        reason,
    };
    let mut a = review_round_artifact(&job);
    a.previous_findings = vec![
        status(0, PreviousStatus::Fixed, None),
        status(1, PreviousStatus::NotFixed, None),
        status(2, PreviousStatus::NotFixed, Some(" ".to_owned())),
        status(
            2,
            PreviousStatus::NotApplicable,
            Some("x".repeat(PREVIOUS_REASON_MAX_CHARS + 1)),
        ),
        // A fixed one needs no reason, so a blank one is no fault.
        status(1, PreviousStatus::Fixed, Some(" ".to_owned())),
    ];
    assert_eq!(
        artifact_errors(&a),
        [
            ArtifactError::PreviousFindingZero(1),
            ArtifactError::PreviousFindingNoReason(2),
            ArtifactError::PreviousFindingEmptyReason(3),
            ArtifactError::PreviousFindingReasonTooLong(4),
        ]
    );
    let mut many = review_round_artifact(&job);
    many.previous_findings = (1..=MAX_FINDINGS as u32 + 1)
        .map(|n| status(n, PreviousStatus::Fixed, None))
        .collect();
    assert_eq!(
        artifact_errors(&many),
        [ArtifactError::TooManyPreviousFindings]
    );
    let mut build = part_build_artifact(&part_build_job());
    build.previous_findings = review_round_artifact(&job).previous_findings;
    assert_eq!(
        artifact_errors(&build),
        [ArtifactError::PreviousFindingsOutsideReview]
    );
    let mut v2 = triage_artifact(&triage_job());
    v2.station.kind = StationKind::Review;
    v2.verdict = Verdict::Error;
    v2.body = "## Error\nThe agent crashed.\n".to_owned();
    v2.previous_findings = review_round_artifact(&job).previous_findings;
    assert_eq!(
        artifact_errors(&v2),
        [ArtifactError::NotInV2("previous_findings")]
    );
}

#[test]
fn a_fix_rounds_review_gives_each_previous_finding_one_status() {
    let job = review_round_job();
    let status = |finding| PreviousFinding {
        finding,
        status: PreviousStatus::Fixed,
        reason: None,
    };
    let mut a = review_round_artifact(&job);
    a.body = a
        .body
        .replace("## Previous findings", "## Earlier findings");
    a.previous_findings = vec![status(3), status(1), status(1), status(0)];
    let errors = answer_errors(&a, &job);
    assert_eq!(
        errors,
        [
            AnswerError::PreviousFindingsSectionMissing,
            AnswerError::PreviousFindingUnknown(3),
            AnswerError::PreviousFindingTwice(1),
            AnswerError::PreviousFindingUnknown(0),
            AnswerError::PreviousFindingMissing(2),
        ]
    );
    assert!(errors.iter().all(AnswerError::is_mismatch));
    assert_eq!(a.previous_findings_problems(&job), errors);
    // needs_human gives them too; an error does not have to.
    let mut held = review_round_artifact(&job);
    held.verdict = Verdict::NeedsHuman;
    held.body = "## Handover\nThe loop is spent.\n".to_owned();
    held.previous_findings.clear();
    assert_eq!(
        answer_errors(&held, &job),
        [
            AnswerError::PreviousFindingsSectionMissing,
            AnswerError::PreviousFindingMissing(1),
            AnswerError::PreviousFindingMissing(2),
        ]
    );
    held.verdict = Verdict::Error;
    held.body = "## Error\nThe agent crashed.\n".to_owned();
    held.findings.clear();
    assert_eq!(held.answers(&job), Ok(()));
    // Without a last review there is nothing to give a status, and none is asked.
    let round_one = review_job();
    let mut early = review_artifact(&round_one);
    assert_eq!(early.answers(&round_one), Ok(()));
    early.previous_findings = vec![status(1)];
    assert_eq!(
        answer_errors(&early, &round_one),
        [AnswerError::PreviousFindingsWithoutLastReview]
    );
    // A last review with heads only asks for no status.
    let mut heads_only = review_round_job();
    heads_only.last_review.as_mut().unwrap().findings.clear();
    let mut a = review_round_artifact(&heads_only);
    a.previous_findings.clear();
    a.body = a
        .body
        .replace("## Previous findings", "## Earlier findings");
    assert_eq!(a.answers(&heads_only), Ok(()));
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
fn agent_resolves_conflicts_rides_on_a_build_job_only() {
    let build = part_build_job();
    assert!(build.agent_resolves_conflicts);
    assert_eq!(job_errors(&build), []);
    let value = serde_json::to_value(&build).unwrap();
    assert_eq!(value["agent_resolves_conflicts"], true);
    // Off, it is left out of the document, and reads back off.
    let mut off = build.clone();
    off.agent_resolves_conflicts = false;
    let value = serde_json::to_value(&off).unwrap();
    assert_eq!(value.get("agent_resolves_conflicts"), None);
    assert!(
        !serde_json::from_value::<Job>(value)
            .unwrap()
            .agent_resolves_conflicts
    );
    let mut review = review_job();
    review.agent_resolves_conflicts = true;
    assert_eq!(
        job_errors(&review),
        [JobError::ResolvesConflictsOutsideBuild]
    );
    // job/v2 never carries it.
    let mut doc = serde_json::to_value(triage_job()).unwrap();
    doc["agent_resolves_conflicts"] = json!(true);
    assert!(serde_json::from_value::<Job>(doc).is_err());
    let mut v2 = triage_job();
    v2.station.kind = StationKind::Build;
    v2.agent_resolves_conflicts = true;
    assert!(job_errors(&v2).contains(&JobError::NotInV2("agent_resolves_conflicts")));
}

/// A passing plan or spec says what its item's build waits for: theirs only, on a
/// pass only, each wait checked, in v3 only.
#[test]
fn only_a_passing_plan_or_spec_says_what_the_build_waits_for() {
    let plan = waiting_plan_artifact();
    assert_eq!(artifact_errors(&plan), []);
    let value = serde_json::to_value(&plan).unwrap();
    assert_eq!(
        value["waits_for"],
        json!([{ "key": "EX-9", "until": "merged",
                 "reason": "It reads the totals from the statement endpoint EX-9 adds." }])
    );
    assert_eq!(serde_json::from_value::<Artifact>(value).unwrap(), plan);
    // A spec may too, beside its parts.
    let mut spec = spec_artifact(&spec_job());
    spec.waits_for = plan.waits_for.clone();
    assert_eq!(artifact_errors(&spec), []);
    // None, it is left out of the document.
    let value = serde_json::to_value(spec_artifact(&spec_job())).unwrap();
    assert_eq!(value.get("waits_for"), None);

    // Not with another verdict, and not from another station.
    let mut asking = plan.clone();
    asking.verdict = Verdict::NeedsHuman;
    asking.body = "## Handover\nStaff decide.\n".to_owned();
    assert_eq!(
        artifact_errors(&asking),
        [ArtifactError::WaitsOutOfPlace {
            station: StationKind::Plan,
            verdict: Verdict::NeedsHuman,
        }]
    );
    let mut build = part_build_artifact(&part_build_job());
    build.waits_for = plan.waits_for.clone();
    assert_eq!(
        artifact_errors(&build),
        [ArtifactError::WaitsOutOfPlace {
            station: StationKind::Build,
            verdict: Verdict::Pass,
        }]
    );
    // Each wait is checked, every problem at once: the item itself, a reason left out.
    let mut wrong = plan.clone();
    wrong.waits_for.push(WaitAsk {
        key: "EX-12".parse().unwrap(),
        until: Until::Released,
        reason: " ".to_owned(),
    });
    assert_eq!(
        artifact_errors(&wrong),
        [
            ArtifactError::Wait(WaitError::NoReason(2)),
            ArtifactError::Wait(WaitError::Itself(2, "EX-12".parse().unwrap())),
        ]
    );
    assert_eq!(
        wrong.validate().unwrap_err()[1].to_string(),
        "wait 2: EX-12 is the item itself"
    );
    // Read strictly: no `stack`, no unknown field.
    let mut doc = serde_json::to_value(&plan).unwrap();
    doc["waits_for"][0]["until"] = json!("stack");
    assert!(serde_json::from_value::<Artifact>(doc).is_err());
    // artifact/v2 never carries it.
    let mut doc = serde_json::to_value(triage_artifact(&triage_job())).unwrap();
    doc["waits_for"] = json!([]);
    assert!(serde_json::from_value::<Artifact>(doc).is_err());
    let mut v2 = plan.clone();
    v2.schema = ArtifactSchema::V2;
    assert_eq!(artifact_errors(&v2), [ArtifactError::NotInV2("waits_for")]);
    assert!(serde_json::to_value(&v2).is_err());
}

/// A build sent back to fix work built elsewhere says so: a build's only, with no
/// approved spec, with feedback and a linked pull request, in v3 only.
#[test]
fn fix_without_spec_rides_on_a_spec_less_build_that_has_feedback_and_a_pull_request() {
    let fix = fix_build_job();
    assert!(fix.fix_without_spec);
    assert_eq!(job_errors(&fix), []);
    let value = serde_json::to_value(&fix).unwrap();
    assert_eq!(value["fix_without_spec"], true);
    assert_eq!(value.get("approved"), None);
    assert_eq!(serde_json::from_value::<Job>(value).unwrap(), fix);
    // Off, it is left out of the document, and reads back off.
    let value = serde_json::to_value(part_build_job()).unwrap();
    assert_eq!(value.get("fix_without_spec"), None);
    assert!(
        !serde_json::from_value::<Job>(value)
            .unwrap()
            .fix_without_spec
    );
    // Every way it does not hold, at once.
    let mut wrong = review_job();
    wrong.fix_without_spec = true;
    wrong.item.links.clear();
    assert_eq!(
        job_errors(&wrong),
        [
            JobError::FixWithoutSpecOutsideBuild,
            JobError::FixWithoutSpecHasSpec,
            JobError::FixWithoutSpecNoFeedback,
            JobError::FixWithoutSpecNoPullRequest,
        ]
    );
    let mut silent = fix.clone();
    silent.feedback = None;
    assert_eq!(job_errors(&silent), [JobError::FixWithoutSpecNoFeedback]);
    let mut first = fix.clone();
    first.item.links.clear();
    assert_eq!(job_errors(&first), [JobError::FixWithoutSpecNoPullRequest]);
    // job/v2 never carries it.
    let mut doc = serde_json::to_value(triage_job()).unwrap();
    doc["fix_without_spec"] = json!(true);
    assert!(serde_json::from_value::<Job>(doc).is_err());
    let mut v2 = fix.clone();
    v2.schema = JobSchema::V2;
    assert!(job_errors(&v2).contains(&JobError::NotInV2("fix_without_spec")));
}

/// An error names why it ended when the runner can tell: only an error, only in v3,
/// and read strictly.
#[test]
fn only_an_error_names_its_cause_and_only_in_v3() {
    let stopped = stopped_build_artifact(&part_build_job());
    assert_eq!(artifact_errors(&stopped), []);
    let value = serde_json::to_value(&stopped).unwrap();
    assert_eq!(value["cause"], "time_budget");
    assert_eq!(serde_json::from_value::<Artifact>(value).unwrap(), stopped);
    for cause in Cause::ALL {
        let mut a = stopped.clone();
        a.cause = Some(cause);
        assert_eq!(artifact_errors(&a), [], "{cause}");
    }
    // Every other verdict names none.
    let mut passed = part_build_artifact(&part_build_job());
    passed.cause = Some(Cause::DiskFull);
    assert_eq!(
        artifact_errors(&passed),
        [ArtifactError::CauseWithoutError(Verdict::Pass)]
    );
    // An unknown cause is refused, as any unknown value.
    let mut doc = serde_json::to_value(&stopped).unwrap();
    doc["cause"] = json!("tired");
    assert!(serde_json::from_value::<Artifact>(doc).is_err());
    // artifact/v2 never carries it.
    let mut doc = serde_json::to_value(triage_artifact(&triage_job())).unwrap();
    doc["cause"] = json!("disk_full");
    assert!(serde_json::from_value::<Artifact>(doc).is_err());
    let mut v2 = triage_artifact(&triage_job());
    v2.verdict = Verdict::Error;
    v2.body = "## Error\nThe disk is full.\n".to_owned();
    v2.cause = Some(Cause::DiskFull);
    assert_eq!(artifact_errors(&v2), [ArtifactError::NotInV2("cause")]);
    assert!(serde_json::to_value(&v2).is_err());
}

/// A run that carries on from one stopped at its budget names it: a readable
/// artifact, in v3 only.
#[test]
fn a_continuation_names_a_readable_artifact_and_only_in_v3() {
    let job = continuing_build_job();
    assert_eq!(job_errors(&job), []);
    let value = serde_json::to_value(&job).unwrap();
    assert_eq!(value["continues"], json!(id(22)));
    assert_eq!(serde_json::from_value::<Job>(value).unwrap(), job);
    let mut unreadable = job.clone();
    unreadable.readable_artifacts.retain(|a| *a != id(22));
    assert_eq!(
        job_errors(&unreadable),
        [JobError::ContinuesNotReadable(id(22))]
    );
    let mut v2 = triage_job();
    v2.readable_artifacts = vec![id(2)];
    v2.scopes.insert(Scope::ReadArtifacts);
    v2.continues = Some(id(2));
    assert_eq!(job_errors(&v2), [JobError::NotInV2("continues")]);
    let mut doc = serde_json::to_value(triage_job()).unwrap();
    doc["continues"] = json!(id(2));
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
        fresh: false,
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

#[test]
fn a_verify_job_carries_the_feature_map_within_its_limit() {
    let job = verify_job();
    assert_eq!(job.validate(), Ok(()));
    let value = serde_json::to_value(&job).unwrap();
    assert_eq!(value["feature_map"]["version"], 7);
    assert_eq!(value["feature_map"]["index"][1]["status"], "stale");
    assert!(value["feature_map"].get("omitted").is_none());
    assert_eq!(serde_json::from_value::<Job>(value).unwrap(), job);
    assert_eq!(feature_map_report().validate(), Ok(()));

    // Too long, a slug twice, and nothing in it: every problem at once.
    let mut long = verify_job();
    let map = long.feature_map.as_mut().unwrap();
    map.entries[0].summary = Some("x".repeat(thrum_protocol::FEATURE_MAP_MAX_CHARS));
    map.index[0].slug = "reports-statement".to_owned();
    let chars = map.chars();
    assert_eq!(
        job_errors(&long),
        [
            JobError::FeatureMapTooLong(chars),
            JobError::FeatureMapRepeats("reports-statement".to_owned()),
        ]
    );
    let mut empty = verify_job();
    let map = empty.feature_map.as_mut().unwrap();
    map.entries.clear();
    map.index.clear();
    assert_eq!(job_errors(&empty), [JobError::Empty("feature_map")]);

    // job/v2 cannot carry it.
    let mut v2 = verify_job();
    v2.schema = JobSchema::V2;
    assert_eq!(job_errors(&v2), [JobError::NotInV2("feature_map")]);
    assert!(serde_json::to_value(&v2).is_err());
}

#[test]
fn a_job_carries_screens_inside_screens_their_actions_and_the_flows() {
    let job = flow_verify_job();
    assert_eq!(job.validate(), Ok(()));
    let value = serde_json::to_value(&job).unwrap();
    let map = &value["feature_map"];
    // An action nothing more is known of is its label; the others say where they lead.
    assert_eq!(map["entries"][0]["actions"][2], "Export");
    assert_eq!(
        map["entries"][0]["actions"][0],
        json!({ "label": "+ Travel Invoice", "to": "invoices-new" })
    );
    assert_eq!(
        map["entries"][1]["actions"][1],
        json!({ "label": "Save as Draft", "to": "invoice", "state": "saved as a draft",
                "changes_data": true })
    );
    assert_eq!(map["entries"][2]["kind"], "form");
    assert_eq!(map["entries"][2]["parent"], "invoices-new");
    assert!(
        map["entries"][0].get("kind").is_none(),
        "a page is the default"
    );
    assert_eq!(map["index"][0]["parent"], "invoice");
    assert_eq!(map["flows"][0]["steps"][1]["note"], "Choose a Branch");
    assert_eq!(map["flow_index"][0]["status"], "stale");
    assert_eq!(serde_json::from_value::<Job>(value).unwrap(), job);

    // The flows weigh too, and a flow named twice is said like an entry.
    let mut long = flow_verify_job();
    let map = long.feature_map.as_mut().unwrap();
    map.flows[0].summary = Some("x".repeat(thrum_protocol::FEATURE_MAP_MAX_CHARS));
    map.flow_index[0].slug = "issue-a-ticket-invoice".to_owned();
    let chars = map.chars();
    assert_eq!(
        job_errors(&long),
        [
            JobError::FeatureMapTooLong(chars),
            JobError::FeatureMapRepeats("issue-a-ticket-invoice".to_owned()),
        ]
    );
    // A map of flows alone is a map; flattened, a runner that reads no more gets what
    // the first version carried, and the verify job's own map is unchanged by it.
    let mut flows = flow_verify_job();
    let map = flows.feature_map.as_mut().unwrap();
    map.entries.clear();
    map.index.clear();
    assert_eq!(flows.validate(), Ok(()));
    let flat = flow_verify_job().feature_map.unwrap().flattened();
    assert!(flat.flows.is_empty() && flat.flow_index.is_empty());
    assert!(flat.entries.iter().all(|e| e.parent.is_none()
        && e.step.is_none()
        && e.kind == thrum_protocol::ScreenKind::Page
        && e.actions.iter().all(thrum_protocol::MapAction::is_plain)));
    assert_eq!(flat.index[0].parent, None);
    let plain = verify_job().feature_map.unwrap();
    assert_eq!(plain.clone().flattened(), plain);
}

#[test]
fn a_report_is_written_as_v2_and_read_from_either_version() {
    let report = feature_map_report();
    assert_eq!(report.validate(), Ok(()));
    let value = serde_json::to_value(&report).unwrap();
    assert_eq!(value["schema"], "feature-map/v2");
    assert_eq!(value["screens"][2]["parent"], "invoices-new");
    assert_eq!(
        value["screens"][3]["actions"][1],
        json!({ "label": "Allocations", "stale": "the invoice has no Allocations tab" })
    );
    assert_eq!(value["flows"][0]["steps"].as_array().unwrap().len(), 6);
    assert_eq!(
        serde_json::from_value::<thrum_protocol::FeatureMapReport>(value).unwrap(),
        report
    );
    // The frozen v1 file an older runner sends reads as the same screens, actions by label.
    let v1 = serde_json::to_vec(&feature_map_report_v1()).unwrap();
    let read = thrum_protocol::FeatureMapReport::parse(&v1).unwrap();
    assert_eq!(read.screens.len(), 2);
    assert_eq!(
        read.screens[0].actions,
        [
            thrum_protocol::ActionObservation::label("Show"),
            thrum_protocol::ActionObservation::label("Export to PDF")
        ]
    );
    assert!(!read.screens[1].reached);
    assert!(read.flows.is_empty());
}

#[test]
fn a_verify_job_carries_the_named_features_and_the_doctor_only_in_v3() {
    let job = feature_verify_job();
    assert_eq!(job.validate(), Ok(()));
    let value = serde_json::to_value(&job).unwrap();
    assert_eq!(
        value["features"]["named"][0]["prove"],
        json!(["totals-in-box"])
    );
    assert_eq!(value["doctor"]["checks"][0]["pointer"], "/git_sha");
    assert_eq!(serde_json::from_value::<Job>(value).unwrap(), job);
    let named = job.features.as_ref().unwrap();
    assert_eq!(
        named.to_prove(),
        [(
            "example-app",
            "statement-totals",
            &["totals-in-box".to_owned()][..]
        )]
    );
    // The file it carries is a feature/v1 file that holds.
    let f = thrum_protocol::parse_feature("statement-totals.md", &named.named[0].text).unwrap();
    assert_eq!(f.sub_feature_ids(), ["totals-in-box", "export-pdf"]);
    assert!(!f.changes_data);

    // Too long, named twice, a doctor of another station: every problem at once.
    let mut bad = feature_job_with(|f| {
        f.named[0].text = "x".repeat(thrum_protocol::FEATURES_MAX_CHARS);
        f.index[0].id = "statement-totals".to_owned();
    });
    bad.station.kind = StationKind::Spec;
    bad.doctor.as_mut().unwrap().checks[0].pointer = "git_sha".to_owned();
    let chars = bad.features.as_ref().unwrap().chars();
    assert_eq!(
        job_errors(&bad),
        [
            JobError::Features(format!("features is {chars} characters; at most 12000")),
            JobError::Features("features names example-app/statement-totals more than once".into()),
            JobError::Doctor("only a verify job carries a doctor".into()),
            JobError::Doctor("doctor: \"git_sha\" is not a JSON pointer".into()),
        ]
    );

    let mut v2 = feature_verify_job();
    v2.schema = JobSchema::V2;
    v2.feature_map = None;
    assert_eq!(
        job_errors(&v2),
        [JobError::NotInV2("features"), JobError::NotInV2("doctor")]
    );
}

fn feature_job_with(f: impl FnOnce(&mut thrum_protocol::JobFeatures)) -> Job {
    let mut job = feature_verify_job();
    f(job.features.as_mut().unwrap());
    job
}

#[test]
fn only_a_passing_spec_names_the_features_it_touches_and_only_in_v3() {
    let a = feature_spec_artifact(&spec_job());
    assert_eq!(a.validate(), Ok(()));
    let mut review = feature_spec_artifact(&spec_job());
    review.verdict = Verdict::Fail;
    review.body = SPEC_FAIL_BODY.to_owned();
    review.features[1].id = "Issue".to_owned();
    let errors = artifact_errors(&review);
    assert!(errors.contains(&ArtifactError::FeaturesOutOfPlace {
        station: StationKind::Spec,
        verdict: Verdict::Fail,
    }));
    assert!(errors.contains(&ArtifactError::Feature(
        "feature 2: \"Issue\" is not a slug".into()
    )));
    let mut v2 = feature_spec_artifact(&spec_job());
    v2.schema = ArtifactSchema::V2;
    assert!(artifact_errors(&v2).contains(&ArtifactError::NotInV2("features")));
    // The results a verify attaches hold, and a cause says it waits for a deploy.
    assert_eq!(feature_results().validate(), Ok(()));
    assert!(Cause::NotDeployed.is_waiting() && !Cause::NotDeployed.is_infrastructure());
}

const SPEC_FAIL_BODY: &str = "## Why it cannot be specified\n\nThe report is gone.\n";

#[test]
fn only_a_check_or_a_review_lists_the_pull_requests_it_read_and_only_in_v3() {
    let review = review_artifact(&review_job());
    assert_eq!(review.validate(), Ok(()));
    // A check reads heads too, but no contract files.
    let mut check = review.clone();
    check.station.kind = StationKind::Check;
    check.findings.clear();
    check.verdict = Verdict::Pass;
    check.body = "## Gates\nok\n\n## Diff summary\nOne file.\n".to_owned();
    check.links.push(Link {
        kind: LinkKind::PullRequest,
        url: "https://github.com/example/example-app/pull/41"
            .parse()
            .unwrap(),
        title: None,
    });
    assert_eq!(
        artifact_errors(&check),
        [ArtifactError::ContractFilesOutsideReview]
    );
    check.pull_requests[0].contract_files = None;
    assert_eq!(check.validate(), Ok(()));
    // A build does not, and a bad sha is named.
    let mut build = part_build_artifact(&part_build_job());
    build.pull_requests = review.pull_requests.clone();
    build.pull_requests[0].head_sha = "HEAD".to_owned();
    assert_eq!(
        artifact_errors(&build),
        [
            ArtifactError::PullReadsOutOfPlace(StationKind::Build),
            ArtifactError::ContractFilesOutsideReview,
            ArtifactError::PullRead(thrum_protocol::PullReadError::BadSha(1, "HEAD".to_owned())),
        ]
    );
    let mut v2 = review.clone();
    v2.schema = ArtifactSchema::V2;
    assert!(artifact_errors(&v2).contains(&ArtifactError::NotInV2("pull_requests")));
}
