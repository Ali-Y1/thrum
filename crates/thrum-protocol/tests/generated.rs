//! The files under `schemas/` are generated from the Rust types and the fixtures. This
//! test fails when one is stale; `THRUM_BLESS=1 cargo test -p thrum-protocol` rewrites them.

mod common;

use std::fs;
use std::path::PathBuf;

use common::{
    continuing_build_job, doctor_report, duplicate_artifact, duplicate_job, feature_map_report,
    feature_map_report_v1, feature_results, feature_spec_artifact, feature_verify_job,
    fix_build_job, flow_verify_job, follow_up_job, part_build_artifact, part_build_job,
    review_artifact, review_job, review_round_artifact, review_round_job, review_verified_artifact,
    spec_artifact, spec_job, stopped_build_artifact, triage_artifact, triage_job, verify_job,
    waiting_plan_artifact,
};
use serde::Serialize;
use thrum_protocol::{Workflow, schema_files};

fn schemas_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas")
}

fn check(relative: &str, contents: &str) {
    let path = schemas_dir().join(relative);
    if std::env::var_os("THRUM_BLESS").is_some() {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        return;
    }
    let on_disk = fs::read_to_string(&path).unwrap_or_default();
    assert!(
        on_disk == contents,
        "schemas/{relative} is stale; run THRUM_BLESS=1 cargo test -p thrum-protocol"
    );
}

fn pretty(value: &impl Serialize) -> String {
    let mut json = serde_json::to_string_pretty(value).unwrap();
    json.push('\n');
    json
}

#[test]
fn schemas_are_current() {
    for file in schema_files() {
        check(file.name, &file.json);
    }
}

#[test]
fn examples_are_current() {
    let job = triage_job();
    check("examples/job.triage.json", &pretty(&job));
    check(
        "examples/artifact.triage.json",
        &pretty(&triage_artifact(&job)),
    );
    check(
        "examples/workflow.standard.json",
        &pretty(&Workflow::standard()),
    );
    check(
        "examples/artifact.v3.spec.json",
        &pretty(&spec_artifact(&spec_job())),
    );
    check(
        "examples/artifact.v3.plan.json",
        &pretty(&waiting_plan_artifact()),
    );
    let build = part_build_job();
    check("examples/job.v3.build.json", &pretty(&build));
    check(
        "examples/artifact.v3.build.json",
        &pretty(&part_build_artifact(&build)),
    );
    check(
        "examples/artifact.v3.stopped.json",
        &pretty(&stopped_build_artifact(&build)),
    );
    check(
        "examples/job.v3.continues.json",
        &pretty(&continuing_build_job()),
    );
    check("examples/job.v3.fix.json", &pretty(&fix_build_job()));
    let review = review_job();
    check("examples/job.v3.review.json", &pretty(&review));
    check(
        "examples/artifact.v3.review.json",
        &pretty(&review_artifact(&review)),
    );
    check(
        "examples/artifact.v3.review-verified.json",
        &pretty(&review_verified_artifact(&review)),
    );
    let round = review_round_job();
    check("examples/job.v3.review-round.json", &pretty(&round));
    check(
        "examples/artifact.v3.review-round.json",
        &pretty(&review_round_artifact(&round)),
    );
    check("examples/job.v3.follow-up.json", &pretty(&follow_up_job()));
    check("examples/job.v3.verify.json", &pretty(&verify_job()));
    check(
        "examples/feature-map.v1.json",
        &pretty(&feature_map_report_v1()),
    );
    check(
        "examples/job.v3.verify-flows.json",
        &pretty(&flow_verify_job()),
    );
    check(
        "examples/feature-map.v2.json",
        &pretty(&feature_map_report()),
    );
    let features = feature_verify_job();
    check("examples/job.v3.verify-features.json", &pretty(&features));
    check(
        "examples/artifact.v3.spec-features.json",
        &pretty(&feature_spec_artifact(&spec_job())),
    );
    check(
        "examples/feature-results.v1.json",
        &pretty(&feature_results()),
    );
    check("examples/doctor.v1.json", &pretty(&doctor_report()));
    check(
        "examples/feature.statement-totals.md",
        common::STATEMENT_FEATURE,
    );
    let duplicate = duplicate_job();
    check("examples/job.v3.duplicate.json", &pretty(&duplicate));
    check(
        "examples/artifact.v3.duplicate.json",
        &pretty(&duplicate_artifact(&duplicate)),
    );
}
