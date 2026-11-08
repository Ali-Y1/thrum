use schemars::JsonSchema;
use thrum_lifecycle::Workflow;

use crate::{Artifact, Job, v2};

/// One generated JSON Schema and the file name it is checked in under, in `schemas/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaFile {
    pub name: &'static str,
    pub json: String,
}

/// The schemas of the standard, generated from the Rust types (JSON Schema 2020-12). The
/// `v2` files come from the frozen [`v2`] types, the `v3` ones from [`Artifact`] and [`Job`].
pub fn schema_files() -> Vec<SchemaFile> {
    vec![
        file::<v2::Artifact>("artifact.v2.json"),
        file::<Artifact>("artifact.v3.json"),
        file::<v2::Job>("job.v2.json"),
        file::<Job>("job.v3.json"),
        file::<Workflow>("workflow.v2.json"),
    ]
}

fn file<T: JsonSchema>(name: &'static str) -> SchemaFile {
    let schema = schemars::schema_for!(T);
    let mut json = serde_json::to_string_pretty(&schema).expect("a schema always serialises");
    json.push('\n');
    SchemaFile { name, json }
}
