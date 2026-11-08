//! The files under `schemas/` are generated from the Rust types and the fixtures. This
//! test fails when one is stale; `THRUM_BLESS=1 cargo test -p thrum-protocol` rewrites them.

mod common;

use std::fs;
use std::path::PathBuf;

use common::{
    duplicate_artifact, duplicate_job, follow_up_job, part_build_artifact, part_build_job,
    review_artifact, review_job, spec_artifact, spec_job, triage_artifact, triage_job,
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
    let build = part_build_job();
    check("examples/job.v3.build.json", &pretty(&build));
    check(
        "examples/artifact.v3.build.json",
        &pretty(&part_build_artifact(&build)),
    );
    let review = review_job();
    check("examples/job.v3.review.json", &pretty(&review));
    check(
        "examples/artifact.v3.review.json",
        &pretty(&review_artifact(&review)),
    );
    check("examples/job.v3.follow-up.json", &pretty(&follow_up_job()));
    let duplicate = duplicate_job();
    check("examples/job.v3.duplicate.json", &pretty(&duplicate));
    check(
        "examples/artifact.v3.duplicate.json",
        &pretty(&duplicate_artifact(&duplicate)),
    );
}
