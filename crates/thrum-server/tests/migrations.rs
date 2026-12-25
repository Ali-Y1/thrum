//! Migrations on data written before them: 0007 on items in the old states, a v1
//! workflow, v1 artifacts and open v1 jobs; 0010; 0011 on parts;
//! 0012 on clients, members and items; 0013 beside an item's artifacts;
//! 0014 on items that keep their column; 0015 on epics filed before it;
//! 0016 on the projects that ship on verify; 0018 on the branches of
//! items filed before it; 0027 on the items filed before it; 0045 on the
//! projects made before it; 0049 on a feature map kept before it; 0050
//! on the links made before it; 0052 (step 7) on a dispatch filed before the rename.

use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_lifecycle::Workflow;

const BEFORE: &str = r#"
INSERT INTO projects (id, key, name, workflow, webhook_secret, handoff_secret) VALUES
  ('00000000-0000-0000-0000-000000000002', 'AC', 'S', '{
     "schema": "workflow/v1",
     "intake": {"filed_by": ["reporter", "staff"], "stations": [
       {"station": "triage", "mode": "advisory", "budget": {"tokens": 1, "seconds": 1, "usd_micros": 1},
        "model": "opus", "effort": "high"}]},
     "transitions": [
       {"from": "accepted", "to": "specified", "moved_by": ["staff"], "requires": ["spec"], "stations": [
         {"station": "build", "mode": "advisory", "budget": {"tokens": 1, "seconds": 1, "usd_micros": 1},
          "model": "sonnet"}]},
       {"from": "in_progress", "to": "in_review", "moved_by": ["forge"], "stations": [
         {"station": "check", "mode": "gate", "budget": {"tokens": 1, "seconds": 1, "usd_micros": 1}}]}]
   }', 'w', 'h');
INSERT INTO organizations (id, project_id, name) VALUES
  ('00000000-0000-0000-0000-000000000003', '00000000-0000-0000-0000-000000000002', 'Acme');
INSERT INTO items (id, project_id, number, key, organization_id, kind, title, body, state) VALUES
  ('00000000-0000-0000-0000-000000000011', '00000000-0000-0000-0000-000000000002', 1, 'AC-1', '00000000-0000-0000-0000-000000000003', 'bug', 't', 'b', 'needs_info'),
  ('00000000-0000-0000-0000-000000000012', '00000000-0000-0000-0000-000000000002', 2, 'AC-2', '00000000-0000-0000-0000-000000000003', 'bug', 't', 'b', 'accepted'),
  ('00000000-0000-0000-0000-000000000013', '00000000-0000-0000-0000-000000000002', 3, 'AC-3', '00000000-0000-0000-0000-000000000003', 'bug', 't', 'b', 'in_progress'),
  ('00000000-0000-0000-0000-000000000014', '00000000-0000-0000-0000-000000000002', 4, 'AC-4', '00000000-0000-0000-0000-000000000003', 'bug', 't', 'b', 'failed'),
  ('00000000-0000-0000-0000-000000000015', '00000000-0000-0000-0000-000000000002', 5, 'AC-5', '00000000-0000-0000-0000-000000000003', 'bug', 't', 'b', 'verified'),
  ('00000000-0000-0000-0000-000000000016', '00000000-0000-0000-0000-000000000002', 6, 'AC-6', '00000000-0000-0000-0000-000000000003', 'bug', 't', 'b', 'released'),
  ('00000000-0000-0000-0000-000000000017', '00000000-0000-0000-0000-000000000002', 7, 'AC-7', '00000000-0000-0000-0000-000000000003', 'bug', 't', 'b', 'closed');
INSERT INTO jobs (id, project_id, item_id, station, mode, step_index, from_state, to_state, payload, status) VALUES
  ('00000000-0000-0000-0000-000000000021', '00000000-0000-0000-0000-000000000002', '00000000-0000-0000-0000-000000000011',
   'triage', 'advisory', 0, NULL, 'submitted', '{"schema": "job/v1"}', 'done'),
  ('00000000-0000-0000-0000-000000000022', '00000000-0000-0000-0000-000000000002', '00000000-0000-0000-0000-000000000013',
   'check', 'gate', 0, 'in_progress', 'in_review', '{"schema": "job/v1"}', 'queued');
INSERT INTO artifacts (id, job_id, item_id, project_id, station, verdict, payload, cost_usd_micros, tokens) VALUES
  ('00000000-0000-0000-0000-000000000031', '00000000-0000-0000-0000-000000000021', '00000000-0000-0000-0000-000000000011',
   '00000000-0000-0000-0000-000000000002', 'triage', 'needs_human',
   '{"schema": "artifact/v1", "transition": {"to": "submitted"}, "summary": "Asked.", "verdict": "needs_human"}', 0, 0);
"#;

#[sqlx::test(migrations = false)]
async fn migration_0007_moves_the_board_to_seven_columns(pool: PgPool) {
    for m in thrum_server::MIGRATOR.iter() {
        if m.version == 7 {
            sqlx::raw_sql(BEFORE).execute(&pool).await.unwrap();
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }

    let items: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT key, state, outcome FROM items ORDER BY number")
            .fetch_all(&pool)
            .await
            .unwrap();
    let items: Vec<(&str, &str, Option<&str>)> = items
        .iter()
        .map(|(k, s, o)| (k.as_str(), s.as_str(), o.as_deref()))
        .collect();
    assert_eq!(
        items,
        [
            ("AC-1", "plan", None),
            ("AC-2", "spec", None),
            ("AC-3", "build", None),
            ("AC-4", "build", None),
            ("AC-5", "ship", None),
            ("AC-6", "close", Some("done")),
            ("AC-7", "close", Some("wont_do")),
        ]
    );

    // The standard workflow/v2, with the model and effort staff chose per station.
    let workflow: Value = sqlx::query_scalar("SELECT workflow FROM orgs")
        .fetch_one(&pool)
        .await
        .unwrap();
    let parsed: Workflow = serde_json::from_value(workflow.clone()).expect("a workflow/v2");
    assert_eq!(parsed.validate(), Ok(()));
    assert_eq!(workflow["stations"]["plan"][0]["model"], "opus");
    assert_eq!(workflow["stations"]["plan"][0]["effort"], "high");
    assert_eq!(workflow["stations"]["build"][0]["model"], "sonnet");
    assert_eq!(workflow["stations"]["review"][0].get("model"), None);

    // Artifacts are v2, at the column and step their station runs at.
    let payload: Value = sqlx::query_scalar("SELECT payload FROM artifacts")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(payload["schema"], "artifact/v2");
    assert_eq!(
        (payload["column"].clone(), payload["step"].clone()),
        (json!("plan"), json!(0))
    );
    assert!(payload.get("transition").is_none());
    assert_eq!(payload["summary"], "Asked.");

    // Open v1 jobs are cancelled; every job names its column and step.
    let jobs: Vec<(String, String, String, i32)> = sqlx::query_as(
        "SELECT station, status, column_state, step_index FROM jobs ORDER BY station",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        jobs,
        [
            ("check".into(), "cancelled".into(), "review".into(), 0),
            ("triage".into(), "done".into(), "plan".into(), 0),
        ]
    );
    let pending: Option<String> = sqlx::query_scalar("SELECT to_regclass('pending_moves')::text")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(pending, None, "gates are gone");
}

/// Data as it stood before migration 0010: a board called a project, with an
/// organization, a repository, an item and a job.
const BEFORE_ORGS: &str = r#"
INSERT INTO projects (id, key, name, workflow, webhook_secret, handoff_secret) VALUES
  ('00000000-0000-0000-0000-000000000102', 'TT', 'Globex', '{}', 'w', 'h');
INSERT INTO organizations (id, project_id, name) VALUES
  ('00000000-0000-0000-0000-000000000103', '00000000-0000-0000-0000-000000000102', 'Acme');
INSERT INTO repositories (id, project_id, name, url) VALUES
  ('00000000-0000-0000-0000-000000000104', '00000000-0000-0000-0000-000000000102', 'web-app', 'https://github.com/o/web-app');
INSERT INTO items (id, project_id, number, key, organization_id, kind, title, body, state) VALUES
  ('00000000-0000-0000-0000-000000000105', '00000000-0000-0000-0000-000000000102', 1, 'TT-1',
   '00000000-0000-0000-0000-000000000103', 'feature', 't', 'b', 'build');
"#;

#[sqlx::test(migrations = false)]
async fn migration_0010_makes_boards_orgs_with_a_main_project(pool: PgPool) {
    // Up to 0010 only: 0012 renames what this test reads.
    for m in thrum_server::MIGRATOR
        .iter()
        .take_while(|m| m.version <= 10)
    {
        if m.version == 10 {
            sqlx::raw_sql(BEFORE_ORGS).execute(&pool).await.unwrap();
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }

    let org: (String, String) = sqlx::query_as("SELECT key, name FROM orgs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(org, ("TT".to_owned(), "Globex".to_owned()));
    let client: (String, uuid::Uuid) = sqlx::query_as("SELECT name, org_id FROM clients")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(client, ("Acme".to_owned(), uuid::Uuid::from_u128(0x102)));

    // One project, `main`, named after the board, holds the repository and the item.
    let project: (uuid::Uuid, String, String) =
        sqlx::query_as("SELECT id, slug, name FROM projects")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((project.1.as_str(), project.2.as_str()), ("main", "Globex"));
    let repo: uuid::Uuid = sqlx::query_scalar("SELECT project_id FROM repositories")
        .fetch_one(&pool)
        .await
        .unwrap();
    let item: (uuid::Uuid, Option<uuid::Uuid>) =
        sqlx::query_as("SELECT project_id, client_id FROM items")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(repo, project.0);
    assert_eq!(item, (project.0, Some(uuid::Uuid::from_u128(0x103))));

    // An item may now be internal, and the notice triggers speak org_id.
    sqlx::raw_sql(
        "INSERT INTO items (id, org_id, project_id, number, key, client_id, kind, title, body, state)
           SELECT '00000000-0000-0000-0000-000000000106', org_id, id, 2, 'TT-2', NULL, 'task', 't', 'b', 'plan'
           FROM projects;
         INSERT INTO jobs (id, org_id, item_id, station, step_index, column_state, payload)
           VALUES ('00000000-0000-0000-0000-000000000107', '00000000-0000-0000-0000-000000000102',
                   '00000000-0000-0000-0000-000000000106', 'triage', 0, 'plan', '{}');",
    )
    .execute(&pool)
    .await
    .unwrap();
    // A project belongs to the item's org: another org's project is refused.
    let refused = sqlx::raw_sql(
        "INSERT INTO orgs (id, key, name, workflow, webhook_secret, handoff_secret)
           VALUES ('00000000-0000-0000-0000-000000000108', 'OT', 'Other', '{}', 'w', 'h');
         INSERT INTO items (id, org_id, project_id, number, key, kind, title, body, state)
           SELECT '00000000-0000-0000-0000-000000000109', '00000000-0000-0000-0000-000000000108', id,
                  1, 'OT-1', 'task', 't', 'b', 'plan' FROM projects;",
    )
    .execute(&pool)
    .await;
    assert!(refused.is_err(), "an item in another org's project");
}

/// Data as it stood before migration 0011: TT-1 split into two parts numbered
/// from the org's counter, TT-2 and TT-3, the second waiting for the first to be merged, and
/// a plain item TT-4.
const BEFORE_PART_KEYS: &str = r#"
INSERT INTO orgs (id, key, name, workflow, webhook_secret, handoff_secret, next_number) VALUES
  ('00000000-0000-0000-0000-000000000202', 'TT', 'Globex', '{}', 'w', 'h', 5);
INSERT INTO projects (id, org_id, slug, name) VALUES
  ('00000000-0000-0000-0000-000000000203', '00000000-0000-0000-0000-000000000202', 'main', 'Main');
INSERT INTO items (id, org_id, project_id, number, key, kind, title, body, state, parent_id, part) VALUES
  ('00000000-0000-0000-0000-000000000211', '00000000-0000-0000-0000-000000000202',
   '00000000-0000-0000-0000-000000000203', 1, 'TT-1', 'feature', 't', 'b', 'build', NULL, NULL),
  ('00000000-0000-0000-0000-000000000212', '00000000-0000-0000-0000-000000000202',
   '00000000-0000-0000-0000-000000000203', 2, 'TT-2', 'task', 'a', 'b', 'review',
   '00000000-0000-0000-0000-000000000211', '{"number": 1, "repository": "web-app", "tasks": "x"}'),
  ('00000000-0000-0000-0000-000000000213', '00000000-0000-0000-0000-000000000202',
   '00000000-0000-0000-0000-000000000203', 3, 'TT-3', 'task', 'c', 'b', 'build',
   '00000000-0000-0000-0000-000000000211', '{"number": 2, "repository": "web-app", "tasks": "y"}'),
  ('00000000-0000-0000-0000-000000000214', '00000000-0000-0000-0000-000000000202',
   '00000000-0000-0000-0000-000000000203', 4, 'TT-4', 'bug', 't', 'b', 'plan', NULL, NULL);
INSERT INTO item_blockers (item_id, blocker_id, until) VALUES
  ('00000000-0000-0000-0000-000000000213', '00000000-0000-0000-0000-000000000212', 'merged');
INSERT INTO forge_pull_requests (org_id, repository, number, url, title, state, draft, created_at, updated_at) VALUES
  ('00000000-0000-0000-0000-000000000202', 'o/web-app', 9, 'https://github.com/o/web-app/pull/9', 't',
   'open', false, now(), now());
"#;

#[sqlx::test(migrations = false)]
async fn migration_0011_keys_parts_by_their_item_and_keeps_their_branches(pool: PgPool) {
    // Up to 0015 only: 0018 lets every item store its branch.
    for m in thrum_server::MIGRATOR
        .iter()
        .take_while(|m| m.version <= 15)
    {
        if m.version == 11 {
            sqlx::raw_sql(BEFORE_PART_KEYS)
                .execute(&pool)
                .await
                .unwrap();
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }

    let items: Vec<(String, i64, Option<String>, bool, Value)> = sqlx::query_as(
        "SELECT key, number, branch, behind, thinking FROM items ORDER BY number, key",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let items: Vec<(&str, i64, Option<&str>, bool, Value)> = items
        .iter()
        .map(|(k, n, b, behind, t)| (k.as_str(), *n, b.as_deref(), *behind, t.clone()))
        .collect();
    assert_eq!(
        items,
        [
            ("TT-1", 1, None, false, json!({})),
            ("TT-1.1", 1, Some("cairn/tt-2"), false, json!({})),
            ("TT-1.2", 1, Some("cairn/tt-3"), false, json!({})),
            ("TT-4", 4, None, false, json!({})),
        ]
    );
    // The counter is untouched, the wait is what it was, and the sync starts without heads.
    let next: i64 = sqlx::query_scalar("SELECT next_number FROM orgs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(next, 5);
    let until: String = sqlx::query_scalar("SELECT until FROM item_blockers")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(until, "merged");
    let head: Option<String> = sqlx::query_scalar("SELECT head_sha FROM forge_pull_requests")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(head, None);

    // A wait may now be a stack; an item's number stays its own, a part's number its place.
    sqlx::raw_sql("UPDATE item_blockers SET until = 'stack'")
        .execute(&pool)
        .await
        .unwrap();
    for (refused, why) in [
        (
            "INSERT INTO items (id, org_id, project_id, number, key, kind, title, body, state)
               VALUES ('00000000-0000-0000-0000-000000000215', '00000000-0000-0000-0000-000000000202',
                       '00000000-0000-0000-0000-000000000203', 4, 'TT-9', 'bug', 't', 'b', 'plan')",
            "a second item numbered 4",
        ),
        (
            "INSERT INTO items (id, org_id, project_id, number, key, kind, title, body, state, parent_id, part)
               VALUES ('00000000-0000-0000-0000-000000000216', '00000000-0000-0000-0000-000000000202',
                       '00000000-0000-0000-0000-000000000203', 1, 'TT-1.9', 'task', 't', 'b', 'build',
                       '00000000-0000-0000-0000-000000000211', '{\"number\": 2, \"repository\": \"web-app\", \"tasks\": \"z\"}')",
            "a second part 2 of TT-1",
        ),
        (
            "UPDATE items SET branch = 'cairn/tt-4' WHERE key = 'TT-4'",
            "a stored branch on an item",
        ),
    ] {
        assert!(sqlx::raw_sql(refused).execute(&pool).await.is_err(), "{why}");
    }
}

/// Data as it stood before migration 0012: a client Acme with a reporter, an item
/// filed for it and an internal one.
const BEFORE_SPACES: &str = r#"
INSERT INTO orgs (id, key, name, workflow, webhook_secret, handoff_secret, next_number) VALUES
  ('00000000-0000-0000-0000-000000000302', 'TT', 'Globex', '{}', 'w', 'h', 3);
INSERT INTO projects (id, org_id, slug, name) VALUES
  ('00000000-0000-0000-0000-000000000303', '00000000-0000-0000-0000-000000000302', 'main', 'Main');
INSERT INTO clients (id, org_id, name, external_id) VALUES
  ('00000000-0000-0000-0000-000000000304', '00000000-0000-0000-0000-000000000302', 'Acme', 'company-4');
INSERT INTO users (id, email, name) VALUES
  ('00000000-0000-0000-0000-000000000305', 'ana@acme.example', 'Ana');
INSERT INTO memberships (org_id, user_id, role, client_id) VALUES
  ('00000000-0000-0000-0000-000000000302', '00000000-0000-0000-0000-000000000305', 'reporter',
   '00000000-0000-0000-0000-000000000304');
INSERT INTO items (id, org_id, project_id, number, key, client_id, kind, title, body, state) VALUES
  ('00000000-0000-0000-0000-000000000311', '00000000-0000-0000-0000-000000000302',
   '00000000-0000-0000-0000-000000000303', 1, 'TT-1', '00000000-0000-0000-0000-000000000304',
   'bug', 't', 'b', 'plan'),
  ('00000000-0000-0000-0000-000000000312', '00000000-0000-0000-0000-000000000302',
   '00000000-0000-0000-0000-000000000303', 2, 'TT-2', NULL, 'task', 't', 'b', 'plan');
"#;

#[sqlx::test(migrations = false)]
async fn migration_0012_renames_clients_to_spaces_and_keeps_the_rows(pool: PgPool) {
    for m in thrum_server::MIGRATOR.iter() {
        if m.version == 12 {
            sqlx::raw_sql(BEFORE_SPACES).execute(&pool).await.unwrap();
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }

    let acme = uuid::Uuid::from_u128(0x304);
    let space: (uuid::Uuid, String, Option<String>) =
        sqlx::query_as("SELECT id, name, external_id FROM spaces")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        space,
        (acme, "Acme".to_owned(), Some("company-4".to_owned()))
    );
    let member: (String, Option<uuid::Uuid>) =
        sqlx::query_as("SELECT role, space_id FROM memberships")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(member, ("reporter".to_owned(), Some(acme)));
    let items: Vec<(String, Option<uuid::Uuid>)> =
        sqlx::query_as("SELECT key, space_id FROM items ORDER BY number")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        items,
        [("TT-1".to_owned(), Some(acme)), ("TT-2".to_owned(), None)]
    );

    // No table, column, constraint or index still says client or organization.
    let left: Vec<String> = sqlx::query_scalar(
        "SELECT table_name || '.' || column_name FROM information_schema.columns
           WHERE table_schema = current_schema() AND column_name ~ 'client|organization'
         UNION ALL
         SELECT table_name FROM information_schema.tables
           WHERE table_schema = current_schema() AND table_name ~ 'client|organization'
         UNION ALL
         SELECT conname::text FROM pg_constraint c JOIN pg_namespace n ON n.oid = c.connamespace
           WHERE n.nspname = current_schema() AND conname ~ 'client|organization'
         UNION ALL
         SELECT indexname::text FROM pg_indexes
           WHERE schemaname = current_schema() AND indexname ~ 'client|organization'
         ORDER BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(left, Vec::<String>::new());

    // The rules still hold under the new names: a member's space must exist, and staff
    // belong to none.
    for (refused, why) in [
        (
            "UPDATE items SET space_id = '00000000-0000-0000-0000-000000000399' WHERE key = 'TT-2'",
            "an item in a space that does not exist",
        ),
        ("UPDATE memberships SET role = 'staff'", "staff in a space"),
        (
            "DELETE FROM spaces",
            "a space that still has members and items",
        ),
    ] {
        assert!(
            sqlx::raw_sql(refused).execute(&pool).await.is_err(),
            "{why}"
        );
    }
}

/// Data as it stood before migration 0013: an item with a job and the artifact
/// that answered it, and a staff member.
const BEFORE_DECISIONS: &str = r#"
INSERT INTO orgs (id, key, name, workflow, webhook_secret, handoff_secret, next_number) VALUES
  ('00000000-0000-0000-0000-000000000402', 'TT', 'Globex', '{}', 'w', 'h', 2);
INSERT INTO projects (id, org_id, slug, name) VALUES
  ('00000000-0000-0000-0000-000000000403', '00000000-0000-0000-0000-000000000402', 'main', 'Main');
INSERT INTO users (id, email, name) VALUES
  ('00000000-0000-0000-0000-000000000405', 'sam@board.example', 'Sam');
INSERT INTO items (id, org_id, project_id, number, key, kind, title, body, state) VALUES
  ('00000000-0000-0000-0000-000000000411', '00000000-0000-0000-0000-000000000402',
   '00000000-0000-0000-0000-000000000403', 1, 'TT-1', 'bug', 't', 'b', 'build');
INSERT INTO jobs (id, org_id, item_id, station, step_index, column_state, payload, status) VALUES
  ('00000000-0000-0000-0000-000000000421', '00000000-0000-0000-0000-000000000402',
   '00000000-0000-0000-0000-000000000411', 'build', 0, 'build', '{"schema": "job/v3"}', 'done');
INSERT INTO artifacts (id, job_id, item_id, org_id, station, verdict, payload, cost_usd_micros, tokens) VALUES
  ('00000000-0000-0000-0000-000000000431', '00000000-0000-0000-0000-000000000421',
   '00000000-0000-0000-0000-000000000411', '00000000-0000-0000-0000-000000000402', 'build',
   'needs_human', '{"schema": "artifact/v3"}', 0, 0);
"#;

#[sqlx::test(migrations = false)]
async fn migration_0013_keeps_decisions_beside_their_artifacts(pool: PgPool) {
    for m in thrum_server::MIGRATOR.iter() {
        if m.version == 13 {
            sqlx::raw_sql(BEFORE_DECISIONS)
                .execute(&pool)
                .await
                .unwrap();
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }
    let asked = |id: u128, key: &str| {
        format!(
            "INSERT INTO decisions (id, item_id, artifact_id, station, key, question, options, other, blocking) \
             VALUES ('{}', '00000000-0000-0000-0000-000000000411', \
                     '00000000-0000-0000-0000-000000000431', 'build', '{key}', 'Which?', \
                     '[{{\"label\": \"a\"}}, {{\"label\": \"b\"}}]', true, true)",
            uuid::Uuid::from_u128(id)
        )
    };
    sqlx::raw_sql(&asked(0x441, "adr-number"))
        .execute(&pool)
        .await
        .unwrap();
    let (status, answered_at): (String, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as("SELECT status, answered_at FROM decisions")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((status.as_str(), answered_at), ("open", None));

    // An answer is a choice or a text, never both, and only on an answered decision.
    let answered = "UPDATE decisions SET status = 'answered', answered_at = now(), \
                    answered_by = '00000000-0000-0000-0000-000000000405'";
    for (refused, why) in [
        (asked(0x442, "adr-number"), "a key twice in one artifact"),
        (asked(0x443, "Not Kebab"), "a key that is not kebab-case"),
        (
            "UPDATE decisions SET choice = 0".to_owned(),
            "a choice on an open decision",
        ),
        (answered.to_owned(), "answered without an answer"),
        (
            format!("{answered}, choice = 0, other_text = 'mine'"),
            "a choice and a text",
        ),
        (format!("{answered}, choice = -1"), "a negative choice"),
        (
            "UPDATE decisions SET status = 'answered', choice = 1".to_owned(),
            "answered with no time",
        ),
        (
            "UPDATE decisions SET status = 'pending'".to_owned(),
            "an unknown status",
        ),
    ] {
        assert!(
            sqlx::raw_sql(&refused).execute(&pool).await.is_err(),
            "{why}"
        );
    }
    sqlx::raw_sql(&format!("{answered}, choice = 1, note = 'b it is'"))
        .execute(&pool)
        .await
        .unwrap();

    // The decision goes with its item; its answerer may leave.
    sqlx::raw_sql("DELETE FROM users WHERE email = 'sam@board.example'")
        .execute(&pool)
        .await
        .unwrap();
    let by: Option<uuid::Uuid> = sqlx::query_scalar("SELECT answered_by FROM decisions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(by, None);
    sqlx::raw_sql("DELETE FROM items")
        .execute(&pool)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM decisions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[sqlx::test(migrations = false)]
async fn migration_0014_lets_epics_stand_in_no_column_and_keeps_the_others_in_theirs(pool: PgPool) {
    for m in thrum_server::MIGRATOR.iter() {
        if m.version == 13 {
            sqlx::raw_sql(BEFORE_DECISIONS)
                .execute(&pool)
                .await
                .unwrap();
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }
    // The item filed before keeps its kind and column, in no epic.
    let (kind, state, epic): (String, Option<String>, Option<uuid::Uuid>) =
        sqlx::query_as("SELECT kind, state, epic_id FROM items WHERE key = 'TT-1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        (kind.as_str(), state.as_deref(), epic),
        ("bug", Some("build"), None)
    );

    let item = |n: u32, kind: &str, state: &str, extra: &str| {
        format!(
            "INSERT INTO items (id, org_id, project_id, number, key, kind, title, body, state{}) \
             VALUES ('00000000-0000-0000-0000-0000000005{n:02}', '00000000-0000-0000-0000-000000000402', \
                     '00000000-0000-0000-0000-000000000403', {n}, 'TT-{n}', '{kind}', 't', 'b', {state}{})",
            extra
                .split_once('=')
                .map(|(c, _)| format!(", {c}"))
                .unwrap_or_default(),
            extra
                .split_once('=')
                .map(|(_, v)| format!(", {v}"))
                .unwrap_or_default(),
        )
    };
    sqlx::raw_sql(&item(10, "epic", "NULL", ""))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(&item(11, "epic", "NULL", "outcome='wont_do'"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(&item(
        12,
        "task",
        "'plan'",
        "epic_id='00000000-0000-0000-0000-000000000510'",
    ))
    .execute(&pool)
    .await
    .unwrap();
    for (refused, why) in [
        (item(20, "epic", "'plan'", ""), "an epic in a column"),
        (item(21, "bug", "NULL", ""), "an item in no column"),
        (item(22, "bug", "'nowhere'", ""), "an unknown column"),
        (
            item(23, "bug", "'close'", ""),
            "closed without how it ended",
        ),
        (item(24, "story", "'plan'", ""), "an unknown kind"),
        (
            item(25, "epic", "NULL", "outcome='done'"),
            "an epic stored as done",
        ),
        (
            item(
                26,
                "epic",
                "NULL",
                "parent_id='00000000-0000-0000-0000-000000000411'",
            ),
            "an epic as a part",
        ),
        (
            item(
                27,
                "epic",
                "NULL",
                "epic_id='00000000-0000-0000-0000-000000000510'",
            ),
            "an epic in an epic",
        ),
        (
            "UPDATE items SET epic_id = id WHERE key = 'TT-1'".to_owned(),
            "an item in itself",
        ),
        (
            format!(
                "{}; UPDATE items SET epic_id = '00000000-0000-0000-0000-000000000510' WHERE key = 'TT-1.1'",
                item(
                    28,
                    "task",
                    "'build'",
                    "parent_id='00000000-0000-0000-0000-000000000411'"
                )
                .replace("'TT-28'", "'TT-1.1'")
            ),
            "a part in an epic",
        ),
    ] {
        assert!(
            sqlx::raw_sql(&refused).execute(&pool).await.is_err(),
            "{why}"
        );
    }
    // A member outlives its epic.
    sqlx::raw_sql("DELETE FROM items WHERE key = 'TT-10'")
        .execute(&pool)
        .await
        .unwrap();
    let epic: Option<uuid::Uuid> =
        sqlx::query_scalar("SELECT epic_id FROM items WHERE key = 'TT-12'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(epic, None);
}

#[sqlx::test(migrations = false)]
async fn migration_0015_lets_an_epic_have_a_space_and_never_be_a_part(pool: PgPool) {
    let epic = |n: u32, extra: &str| {
        format!(
            "INSERT INTO items (id, org_id, project_id, number, key, kind, title, body, state{}) \
             VALUES ('00000000-0000-0000-0000-0000000006{n:02}', '00000000-0000-0000-0000-000000000402', \
                     '00000000-0000-0000-0000-000000000403', {n}, 'TT-{n}', 'epic', 't', 'b', NULL{})",
            extra
                .split_once('=')
                .map(|(c, _)| format!(", {c}"))
                .unwrap_or_default(),
            extra
                .split_once('=')
                .map(|(_, v)| format!(", {v}"))
                .unwrap_or_default(),
        )
    };
    let space = "INSERT INTO spaces (id, org_id, name) VALUES \
        ('00000000-0000-0000-0000-000000000407', '00000000-0000-0000-0000-000000000402', 'Acme')";
    for m in thrum_server::MIGRATOR.iter() {
        if m.version == 13 {
            sqlx::raw_sql(BEFORE_DECISIONS)
                .execute(&pool)
                .await
                .unwrap();
        }
        if m.version == 15 {
            // Before it: an internal epic, and no epic with a space.
            sqlx::raw_sql(space).execute(&pool).await.unwrap();
            sqlx::raw_sql(&epic(2, "")).execute(&pool).await.unwrap();
            assert!(
                sqlx::raw_sql(&epic(3, "space_id='00000000-0000-0000-0000-000000000407'"))
                    .execute(&pool)
                    .await
                    .is_err(),
                "an epic with a space before 0015"
            );
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }
    // The epic filed before stays internal; a new one may have a space.
    let space_of: Option<uuid::Uuid> =
        sqlx::query_scalar("SELECT space_id FROM items WHERE key = 'TT-2'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(space_of, None);
    sqlx::raw_sql(&epic(3, "space_id='00000000-0000-0000-0000-000000000407'"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(
        "UPDATE items SET space_id = '00000000-0000-0000-0000-000000000407' WHERE key = 'TT-2'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(
        sqlx::raw_sql(&epic(4, "parent_id='00000000-0000-0000-0000-000000000411'"))
            .execute(&pool)
            .await
            .is_err(),
        "an epic as a part"
    );
}

#[sqlx::test(migrations = false)]
async fn migration_0018_keeps_the_cairn_branch_of_every_item_filed_before_it(pool: PgPool) {
    let row = |id: u32, number: u32, key: &str, kind: &str, state: &str, rest: &str| {
        format!(
            "INSERT INTO items (id, org_id, project_id, number, key, kind, title, body, state{}) \
             VALUES ('00000000-0000-0000-0000-000000000{id}', '00000000-0000-0000-0000-000000000402', \
                     '00000000-0000-0000-0000-000000000403', {number}, '{key}', '{kind}', 't', 'b', {state}{})",
            rest.split_once('|')
                .map(|(c, _)| format!(", {c}"))
                .unwrap_or_default(),
            rest.split_once('|')
                .map(|(_, v)| format!(", {v}"))
                .unwrap_or_default(),
        )
    };
    for m in thrum_server::MIGRATOR.iter() {
        if m.version == 13 {
            // TT-1, a bug in build.
            sqlx::raw_sql(BEFORE_DECISIONS)
                .execute(&pool)
                .await
                .unwrap();
        }
        if m.version == 18 {
            // An epic, and a part built on a branch stored by an earlier version.
            sqlx::raw_sql(&row(702, 2, "TT-2", "epic", "NULL", ""))
                .execute(&pool)
                .await
                .unwrap();
            sqlx::raw_sql(&row(
                711,
                1,
                "TT-1.1",
                "task",
                "'build'",
                "parent_id, part, branch|'00000000-0000-0000-0000-000000000411', \
                 '{\"number\": 1, \"repository\": \"api\", \"tasks\": \"t\"}', 'cairn/tt-9'",
            ))
            .execute(&pool)
            .await
            .unwrap();
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }

    // What was filed before keeps the branch its builds use; a part keeps its stored one.
    sqlx::raw_sql(&row(703, 3, "TT-3", "task", "'plan'", ""))
        .execute(&pool)
        .await
        .unwrap();
    let branches: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT key, branch FROM items ORDER BY key")
            .fetch_all(&pool)
            .await
            .unwrap();
    let branches: Vec<(&str, Option<&str>)> = branches
        .iter()
        .map(|(k, b)| (k.as_str(), b.as_deref()))
        .collect();
    assert_eq!(
        branches,
        [
            ("TT-1", Some("cairn/tt-1")),
            ("TT-1.1", Some("cairn/tt-9")),
            ("TT-2", Some("cairn/tt-2")),
            // Filed after it: no stored branch, so the board derives thrum/tt-3.
            ("TT-3", None),
        ]
    );
    assert!(
        sqlx::raw_sql("UPDATE items SET branch = ' ' WHERE key = 'TT-3'")
            .execute(&pool)
            .await
            .is_err(),
        "a blank branch"
    );
}

#[sqlx::test(migrations = false)]
async fn migration_0027_lets_an_item_filed_before_it_duplicate_another(pool: PgPool) {
    let before = r#"
INSERT INTO orgs (id, key, name, workflow, webhook_secret, handoff_secret) VALUES
  ('00000000-0000-0000-0000-000000002401', 'DD', 'D', '{}', 'w', 'h');
INSERT INTO projects (id, org_id, slug, name) VALUES
  ('00000000-0000-0000-0000-000000002402', '00000000-0000-0000-0000-000000002401', 'main', 'm');
INSERT INTO items (id, org_id, project_id, number, key, kind, title, body, state) VALUES
  ('00000000-0000-0000-0000-000000002411', '00000000-0000-0000-0000-000000002401',
   '00000000-0000-0000-0000-000000002402', 1, 'DD-1', 'bug', 'Totals outside the box', 'On a phone.', 'plan'),
  ('00000000-0000-0000-0000-000000002412', '00000000-0000-0000-0000-000000002401',
   '00000000-0000-0000-0000-000000002402', 2, 'DD-2', 'bug', 'Login fails', 'The totals page logs me out.', 'plan');
"#;
    for m in thrum_server::MIGRATOR.iter() {
        if m.version == 27 {
            sqlx::raw_sql(before).execute(&pool).await.unwrap();
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }
    // A duplicate is another item: never itself, never an epic or a part.
    sqlx::raw_sql(
        "UPDATE items SET duplicate_of_id = '00000000-0000-0000-0000-000000002411' WHERE key = 'DD-2'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(
        sqlx::raw_sql("UPDATE items SET duplicate_of_id = id WHERE key = 'DD-1'")
            .execute(&pool)
            .await
            .is_err(),
        "an item duplicating itself"
    );
}

#[sqlx::test(migrations = false)]
async fn migration_0043_dates_the_closed_items_from_their_last_move_into_close(pool: PgPool) {
    let before = r#"
INSERT INTO orgs (id, key, name, workflow, webhook_secret, handoff_secret) VALUES
  ('00000000-0000-0000-0000-000000004301', 'CW', 'C', '{}', 'w', 'h');
INSERT INTO projects (id, org_id, slug, name) VALUES
  ('00000000-0000-0000-0000-000000004302', '00000000-0000-0000-0000-000000004301', 'main', 'm');
INSERT INTO items (id, org_id, project_id, number, key, kind, title, body, state, outcome, updated_at) VALUES
  ('00000000-0000-0000-0000-000000004311', '00000000-0000-0000-0000-000000004301',
   '00000000-0000-0000-0000-000000004302', 1, 'CW-1', 'bug', 'Moved in', 'b', 'close', 'done', '2026-11-01T00:00:00Z'),
  ('00000000-0000-0000-0000-000000004312', '00000000-0000-0000-0000-000000004301',
   '00000000-0000-0000-0000-000000004302', 2, 'CW-2', 'bug', 'No move', 'b', 'close', 'wont_do', '2026-10-01T00:00:00Z'),
  ('00000000-0000-0000-0000-000000004313', '00000000-0000-0000-0000-000000004301',
   '00000000-0000-0000-0000-000000004302', 3, 'CW-3', 'bug', 'Open', 'b', 'build', NULL, '2026-10-01T00:00:00Z');
INSERT INTO events (item_id, kind, actor_kind, data, created_at) VALUES
  ('00000000-0000-0000-0000-000000004311', 'moved', 'staff', '{"from": "plan", "to": "close"}', '2026-10-20T00:00:00Z'),
  ('00000000-0000-0000-0000-000000004311', 'moved', 'staff', '{"from": "plan", "to": "build"}', '2026-10-25T00:00:00Z'),
  ('00000000-0000-0000-0000-000000004313', 'moved', 'staff', '{"from": "plan", "to": "close"}', '2026-10-21T00:00:00Z');
"#;
    for m in thrum_server::MIGRATOR.iter() {
        if m.version == 43 {
            sqlx::raw_sql(before).execute(&pool).await.unwrap();
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }
    let closed: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT key, to_char(closed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD') FROM items ORDER BY number",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        closed,
        [
            ("CW-1".to_owned(), Some("2026-10-20".to_owned())),
            ("CW-2".to_owned(), Some("2026-10-01".to_owned())),
            ("CW-3".to_owned(), None),
        ]
    );
    // An org's window is 1 to 365 days, or none of its own.
    for (days, ok) in [
        ("0", false),
        ("1", true),
        ("365", true),
        ("366", false),
        ("NULL", true),
    ] {
        let set = sqlx::raw_sql(&format!("UPDATE orgs SET closed_days = {days}"))
            .execute(&pool)
            .await;
        assert_eq!(set.is_ok(), ok, "{days}");
    }
}

#[sqlx::test(migrations = false)]
async fn migration_0045_keeps_every_project_as_it_worked(pool: PgPool) {
    let before = r#"
INSERT INTO orgs (id, key, name, workflow, webhook_secret, handoff_secret) VALUES
  ('00000000-0000-0000-0000-000000004501', 'AP', 'A', '{}', 'w', 'h');
INSERT INTO projects (id, org_id, slug, name, auto_fix) VALUES
  ('00000000-0000-0000-0000-000000004502', '00000000-0000-0000-0000-000000004501', 'main', 'm', false),
  ('00000000-0000-0000-0000-000000004503', '00000000-0000-0000-0000-000000004501', 'api', 'a', true);
"#;
    for m in thrum_server::MIGRATOR.iter() {
        if m.version == 45 {
            sqlx::raw_sql(before).execute(&pool).await.unwrap();
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }
    // Staff still approve plans, and nobody's pull requests are marked ready.
    let settings: Vec<(String, bool, bool)> =
        sqlx::query_as("SELECT slug, approve_plans, ready_after_build FROM projects ORDER BY slug")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        settings,
        [
            ("api".to_owned(), true, false),
            ("main".to_owned(), true, false)
        ]
    );
}

#[sqlx::test(migrations = false)]
async fn migration_0046_leaves_every_conflict_to_a_person(pool: PgPool) {
    let before = r#"
INSERT INTO orgs (id, key, name, workflow, webhook_secret, handoff_secret) VALUES
  ('00000000-0000-0000-0000-000000004601', 'AR', 'A', '{}', 'w', 'h');
INSERT INTO projects (id, org_id, slug, name, ready_after_build) VALUES
  ('00000000-0000-0000-0000-000000004602', '00000000-0000-0000-0000-000000004601', 'main', 'm', true);
"#;
    for m in thrum_server::MIGRATOR.iter() {
        if m.version == 46 {
            sqlx::raw_sql(before).execute(&pool).await.unwrap();
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }
    // A conflict still ends the build for a person until staff say otherwise.
    let settings: Vec<(String, bool, bool)> = sqlx::query_as(
        "SELECT slug, ready_after_build, agent_resolves_conflicts FROM projects ORDER BY slug",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(settings, [("main".to_owned(), true, false)]);
}

#[sqlx::test(migrations = false)]
async fn migration_0049_makes_the_action_labels_actions_and_keeps_every_entry(pool: PgPool) {
    let before = r#"
INSERT INTO orgs (id, key, name, workflow, webhook_secret, handoff_secret) VALUES
  ('00000000-0000-0000-0000-000000004901', 'FM', 'F', '{}', 'w', 'h');
INSERT INTO projects (id, org_id, slug, name) VALUES
  ('00000000-0000-0000-0000-000000004902', '00000000-0000-0000-0000-000000004901', 'main', 'm');
INSERT INTO feature_maps (project_id, org_id, version) VALUES
  ('00000000-0000-0000-0000-000000004902', '00000000-0000-0000-0000-000000004901', 3);
INSERT INTO feature_map_entries (id, org_id, project_id, slug, title, actions, staff_fields,
                                 proposals, seen_at, version) VALUES
  ('00000000-0000-0000-0000-000000004911', '00000000-0000-0000-0000-000000004901',
   '00000000-0000-0000-0000-000000004902', 'invoices', 'Invoices',
   '{"New invoice"," Export ","export",""}', '{actions}',
   '{"actions": {"value": ["New invoice", "Print"], "at": "2026-11-19T08:00:00Z"},
     "url": {"value": "/invoices", "at": "2026-11-19T08:00:00Z"}}',
   '2026-11-19T08:00:00Z', 2),
  ('00000000-0000-0000-0000-000000004912', '00000000-0000-0000-0000-000000004901',
   '00000000-0000-0000-0000-000000004902', 'help', 'Help', '{}', '{}', '{}', NULL, 3);
"#;
    for m in thrum_server::MIGRATOR.iter() {
        if m.version == 49 {
            sqlx::raw_sql(before).execute(&pool).await.unwrap();
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }
    // Each label is an action: a button that leads nowhere known, seen when its entry was; a
    // label written twice keeps its first place, an empty one is none.
    type Action = (String, i32, String, String, bool, bool, bool);
    let actions: Vec<Action> = sqlx::query_as(
        "SELECT a.label, a.position, a.kind, a.status, a.changes_data, a.to_entry_id IS NULL, \
           a.seen_at IS NOT NULL \
         FROM feature_map_actions a JOIN feature_map_entries e ON e.id = a.entry_id \
         WHERE e.slug = 'invoices' ORDER BY a.position",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let action = |label: &str, at: i32| {
        (
            label.to_owned(),
            at,
            "button".to_owned(),
            "seen".to_owned(),
            false,
            true,
            true,
        )
    };
    assert_eq!(actions, [action("New invoice", 0), action("Export", 1)]);
    // Every entry is a page of its own, and what staff own of it stands.
    let entries: Vec<(String, String, Option<String>, Vec<String>)> = sqlx::query_as(
        "SELECT slug, kind, parent, staff_fields FROM feature_map_entries ORDER BY slug",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        entries,
        [
            ("help".to_owned(), "page".to_owned(), None, Vec::new()),
            (
                "invoices".to_owned(),
                "page".to_owned(),
                None,
                vec!["actions".to_owned()]
            ),
        ]
    );
    // A run's proposal of the labels is a proposal of the actions; the others are untouched.
    let proposals: Value =
        sqlx::query_scalar("SELECT proposals FROM feature_map_entries WHERE slug = 'invoices'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        proposals["actions"]["value"],
        json!([
            { "label": "New invoice", "kind": "button", "to": null, "state": null,
              "changes_data": false, "condition": null },
            { "label": "Print", "kind": "button", "to": null, "state": null,
              "changes_data": false, "condition": null },
        ])
    );
    assert_eq!(proposals["actions"]["at"], "2026-11-19T08:00:00Z");
    assert_eq!(proposals["url"]["value"], "/invoices");
    // The map keeps its version and starts with no flow and no backlog.
    let map: (i32, Value, i64) = sqlx::query_as(
        "SELECT version, backlog, (SELECT count(*) FROM feature_map_flows) FROM feature_maps",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(map, (3, json!([]), 0));
    // A project goes with its map, whatever its screens lead to.
    sqlx::raw_sql(
        "UPDATE feature_map_entries SET parent = 'invoices', step = 'press ?' WHERE slug = 'help';
         UPDATE feature_map_actions SET to_entry_id = '00000000-0000-0000-0000-000000004912';
         DELETE FROM projects;",
    )
    .execute(&pool)
    .await
    .unwrap();
    let left: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM feature_map_entries) + (SELECT count(*) FROM feature_map_actions)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
}

#[sqlx::test(migrations = false)]
async fn migration_0050_says_who_made_the_links_that_stand(pool: PgPool) {
    let before = r#"
INSERT INTO orgs (id, key, name, workflow, webhook_secret, handoff_secret) VALUES
  ('00000000-0000-0000-0000-000000005001', 'WB', 'W', '{}', 'w', 'h');
INSERT INTO projects (id, org_id, slug, name) VALUES
  ('00000000-0000-0000-0000-000000005002', '00000000-0000-0000-0000-000000005001', 'main', 'm');
INSERT INTO users (id, email, name) VALUES
  ('00000000-0000-0000-0000-000000005003', 'sam@board.example', 'Sam');
INSERT INTO items (id, org_id, project_id, number, key, kind, title, body, state, parent_id, part) VALUES
  ('00000000-0000-0000-0000-000000005011', '00000000-0000-0000-0000-000000005001',
   '00000000-0000-0000-0000-000000005002', 1, 'WB-1', 'feature', 't', 'b', 'build', NULL, NULL),
  ('00000000-0000-0000-0000-000000005012', '00000000-0000-0000-0000-000000005001',
   '00000000-0000-0000-0000-000000005002', 2, 'WB-2', 'feature', 't', 'b', 'build', NULL, NULL),
  ('00000000-0000-0000-0000-000000005013', '00000000-0000-0000-0000-000000005001',
   '00000000-0000-0000-0000-000000005002', 2, 'WB-2.1', 'task', 't', 'b', 'build',
   '00000000-0000-0000-0000-000000005012', '{"number": 1, "repository": "api", "tasks": "x"}'),
  ('00000000-0000-0000-0000-000000005014', '00000000-0000-0000-0000-000000005001',
   '00000000-0000-0000-0000-000000005002', 2, 'WB-2.2', 'task', 't', 'b', 'build',
   '00000000-0000-0000-0000-000000005012', '{"number": 2, "repository": "api", "tasks": "y"}');
-- Staff made WB-2 wait for WB-1, first until merged, then until verified; the board made
-- WB-2.2 stack on WB-2.1 when the spec's parts were filed, which no `blocked` entry tells of.
INSERT INTO item_blockers (item_id, blocker_id, until) VALUES
  ('00000000-0000-0000-0000-000000005012', '00000000-0000-0000-0000-000000005011', 'verified'),
  ('00000000-0000-0000-0000-000000005014', '00000000-0000-0000-0000-000000005013', 'stack');
INSERT INTO events (item_id, kind, actor_kind, actor_user_id, data) VALUES
  ('00000000-0000-0000-0000-000000005012', 'blocked', 'staff', NULL,
   '{"by": "WB-1", "until": "merged"}'),
  ('00000000-0000-0000-0000-000000005012', 'blocked', 'staff',
   '00000000-0000-0000-0000-000000005003', '{"by": "WB-1", "until": "verified"}');
"#;
    for m in thrum_server::MIGRATOR.iter() {
        if m.version == 50 {
            sqlx::raw_sql(before).execute(&pool).await.unwrap();
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }
    // Who set each, and the person's name; nothing has a reason yet.
    let links: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT i.key, b.set_by, u.name FROM item_blockers b \
         JOIN items i ON i.id = b.item_id LEFT JOIN users u ON u.id = b.set_by_user \
         WHERE b.reason IS NULL AND b.station IS NULL AND b.artifact_id IS NULL \
         ORDER BY i.key",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        links,
        [
            (
                "WB-2".to_owned(),
                Some("staff".to_owned()),
                Some("Sam".to_owned())
            ),
            ("WB-2.2".to_owned(), None, None),
        ]
    );
    // Only staff and an agent set one from here on.
    let refused = sqlx::query(
        "UPDATE item_blockers SET set_by = 'forge' \
         WHERE item_id = '00000000-0000-0000-0000-000000005014'",
    )
    .execute(&pool)
    .await;
    assert!(refused.is_err(), "the check on set_by");
}

#[sqlx::test(migrations = false)]
async fn migration_0052_names_the_wakeups_and_a_dispatch_s_token_thrum(pool: PgPool) {
    let before = r#"
INSERT INTO orgs (id, key, name, workflow, webhook_secret, handoff_secret, dispatch) VALUES
  ('00000000-0000-0000-0000-000000005101', 'OA', 'O', '{}', 'w', 'h',
   '{"repo": "o/a", "workflow": "thrum-station.yml", "ref": "main", "token_env": "CAIRN_GITHUB_TOKEN"}'),
  ('00000000-0000-0000-0000-000000005102', 'OB', 'O', '{}', 'w', 'h',
   '{"repo": "o/b", "workflow": "thrum-station.yml", "ref": "main", "token_env": "THRUM_GITHUB_TOKEN"}'),
  ('00000000-0000-0000-0000-000000005103', 'OC', 'O', '{}', 'w', 'h',
   '{"repo": "o/c", "workflow": "thrum-station.yml", "ref": "main", "token_env": "CAIRNX_TOKEN"}'),
  ('00000000-0000-0000-0000-000000005104', 'OD', 'O', '{}', 'w', 'h', NULL);
INSERT INTO projects (id, org_id, slug, name) VALUES
  ('00000000-0000-0000-0000-000000005105', '00000000-0000-0000-0000-000000005101', 'main', 'm');
INSERT INTO items (id, org_id, project_id, number, key, kind, title, body, state) VALUES
  ('00000000-0000-0000-0000-000000005111', '00000000-0000-0000-0000-000000005101',
   '00000000-0000-0000-0000-000000005105', 1, 'OA-1', 'feature', 't', 'b', 'build');
"#;
    for m in thrum_server::MIGRATOR.iter() {
        if m.version == 52 {
            sqlx::raw_sql(before).execute(&pool).await.unwrap();
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }

    let tokens: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT key, dispatch ->> 'token_env' FROM orgs ORDER BY key")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        tokens,
        [
            ("OA".to_owned(), Some("THRUM_GITHUB_TOKEN".to_owned())),
            ("OB".to_owned(), Some("THRUM_GITHUB_TOKEN".to_owned())),
            ("OC".to_owned(), Some("CAIRNX_TOKEN".to_owned())),
            ("OD".to_owned(), None),
        ]
    );
    let functions: Vec<(String,)> = sqlx::query_as(
        "SELECT proname::text FROM pg_proc WHERE proname ~ '^(cairn|thrum)_notify' ORDER BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        functions.into_iter().map(|(f,)| f).collect::<Vec<_>>(),
        [
            "thrum_notify_board_task",
            "thrum_notify_chat",
            "thrum_notify_chat_turn",
            "thrum_notify_item",
            "thrum_notify_job",
        ]
    );

    // An entry on an item wakes its item's and its org's boards under the new names.
    let mut listener = sqlx::postgres::PgListener::connect_with(&pool)
        .await
        .unwrap();
    listener
        .listen_all(["thrum_item", "thrum_org", "cairn_item", "cairn_org"])
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO events (item_id, kind, actor_kind, data) \
         VALUES ('00000000-0000-0000-0000-000000005111', 'note', 'staff', '{}')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let mut heard = Vec::new();
    for _ in 0..2 {
        let n = tokio::time::timeout(std::time::Duration::from_secs(5), listener.recv())
            .await
            .expect("a wake-up")
            .unwrap();
        heard.push((n.channel().to_owned(), n.payload().to_owned()));
    }
    assert_eq!(
        heard,
        [
            (
                "thrum_item".to_owned(),
                "00000000-0000-0000-0000-000000005111".to_owned()
            ),
            (
                "thrum_org".to_owned(),
                "00000000-0000-0000-0000-000000005101".to_owned()
            ),
        ]
    );
}

#[sqlx::test(migrations = false)]
async fn migration_0054_leaves_every_merge_to_a_person(pool: PgPool) {
    let before = r#"
INSERT INTO orgs (id, key, name, workflow, webhook_secret, handoff_secret) VALUES
  ('00000000-0000-0000-0000-000000005401', 'MR', 'M', '{}', 'w', 'h');
INSERT INTO projects (id, org_id, slug, name, ready_after_build, agent_resolves_conflicts) VALUES
  ('00000000-0000-0000-0000-000000005402', '00000000-0000-0000-0000-000000005401', 'main', 'm',
   true, true);
"#;
    for m in thrum_server::MIGRATOR.iter() {
        if m.version == 54 {
            sqlx::raw_sql(before).execute(&pool).await.unwrap();
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }
    // Every pull request still waits for a person's merge until staff say otherwise.
    let settings: Vec<(String, bool, bool)> = sqlx::query_as(
        "SELECT slug, agent_resolves_conflicts, merge_after_review FROM projects ORDER BY slug",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(settings, [("main".to_owned(), true, false)]);
    let attempts: i64 = sqlx::query_scalar("SELECT count(*) FROM board_merges")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(attempts, 0);
}

#[sqlx::test(migrations = false)]
async fn migration_0056_gives_the_stacked_refusals_another_chance(pool: PgPool) {
    let before = r#"
INSERT INTO orgs (id, key, name, workflow, webhook_secret, handoff_secret) VALUES
  ('00000000-0000-0000-0000-000000005601', 'AC', 'S', '{}', 'w', 'h');
INSERT INTO projects (id, org_id, slug, name) VALUES
  ('00000000-0000-0000-0000-000000005602', '00000000-0000-0000-0000-000000005601', 'main', 'm');
INSERT INTO items (id, org_id, project_id, number, key, kind, title, body, state, outcome) VALUES
  ('00000000-0000-0000-0000-000000005603', '00000000-0000-0000-0000-000000005601',
   '00000000-0000-0000-0000-000000005602', 104, 'AC-104', 'task', 't', 'b', 'review', NULL);
INSERT INTO board_merges (item_id, url, head_sha, state, reason) VALUES
  ('00000000-0000-0000-0000-000000005603', 'https://github.com/o/api/pull/455', 'a', 'refused',
   'GitHub answered 403 Forbidden: Merging stacked PRs via this endpoint is not supported. Use the asynchronous merge endpoint instead.'),
  ('00000000-0000-0000-0000-000000005603', 'https://github.com/o/api/pull/456', 'b', 'refused',
   'it conflicts with main'),
  ('00000000-0000-0000-0000-000000005603', 'https://github.com/o/api/pull/457', 'c', 'merged', '');
"#;
    for m in thrum_server::MIGRATOR.iter() {
        if m.version == 56 {
            sqlx::raw_sql(before).execute(&pool).await.unwrap();
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }
    // The plain merge's refusal of a stacked pull request is gone; every other row stays, with
    // no stack merge under way.
    let rows: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT url, state, github_request FROM board_merges ORDER BY url")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        rows,
        [
            (
                "https://github.com/o/api/pull/456".to_owned(),
                "refused".to_owned(),
                None
            ),
            (
                "https://github.com/o/api/pull/457".to_owned(),
                "merged".to_owned(),
                None
            ),
        ]
    );
}

#[sqlx::test(migrations = false)]
async fn migration_0055_drops_the_decisions_that_outlived_their_column(pool: PgPool) {
    let before = r#"
INSERT INTO orgs (id, key, name, workflow, webhook_secret, handoff_secret) VALUES
  ('00000000-0000-0000-0000-000000005501', 'AC', 'S',
   '{"schema": "workflow/v2", "stations": {"plan": [{"station": "triage"}, {"station": "plan"}],
     "build": [{"station": "build"}], "test": [{"station": "verify"}],
     "ship": [{"station": "release"}], "close": [{"station": "close"}]}}', 'w', 'h'),
  ('00000000-0000-0000-0000-000000005502', 'XO', 'X', '{}', 'w', 'h');
INSERT INTO projects (id, org_id, slug, name) VALUES
  ('00000000-0000-0000-0000-000000005511', '00000000-0000-0000-0000-000000005501', 'main', 'm'),
  ('00000000-0000-0000-0000-000000005512', '00000000-0000-0000-0000-000000005502', 'main', 'm');
INSERT INTO items (id, org_id, project_id, number, key, kind, title, body, state, outcome) VALUES
  ('00000000-0000-0000-0000-000000005521', '00000000-0000-0000-0000-000000005501',
   '00000000-0000-0000-0000-000000005511', 1, 'AC-1', 'bug', 'closed', 'b', 'close', 'done'),
  ('00000000-0000-0000-0000-000000005522', '00000000-0000-0000-0000-000000005501',
   '00000000-0000-0000-0000-000000005511', 2, 'AC-2', 'bug', 'in ship', 'b', 'ship', NULL),
  ('00000000-0000-0000-0000-000000005523', '00000000-0000-0000-0000-000000005501',
   '00000000-0000-0000-0000-000000005511', 3, 'AC-3', 'bug', 'in plan', 'b', 'plan', NULL),
  ('00000000-0000-0000-0000-000000005524', '00000000-0000-0000-0000-000000005502',
   '00000000-0000-0000-0000-000000005512', 1, 'XO-1', 'bug', 'unknown workflow', 'b', 'plan', NULL),
  ('00000000-0000-0000-0000-000000005525', '00000000-0000-0000-0000-000000005502',
   '00000000-0000-0000-0000-000000005512', 2, 'XO-2', 'bug', 'closed elsewhere', 'b', 'close',
   'wont_do');
INSERT INTO jobs (id, org_id, item_id, station, step_index, column_state, payload, status)
SELECT ('00000000-0000-0000-0000-0000000055' || (30 + n))::uuid, i.org_id, i.id, 'triage', 0,
       'plan', '{"schema": "job/v3"}', 'done'
FROM (SELECT id, org_id, row_number() OVER (ORDER BY key) AS n FROM items) i;
INSERT INTO artifacts (id, job_id, item_id, org_id, station, verdict, payload, cost_usd_micros, tokens)
SELECT ('00000000-0000-0000-0000-0000000055' || (40 + n))::uuid, j.id, j.item_id, j.org_id,
       'triage', 'pass', '{"schema": "artifact/v3"}', 0, 0
FROM (SELECT id, item_id, org_id, row_number() OVER (ORDER BY id) AS n FROM jobs) j;
INSERT INTO decisions (id, item_id, artifact_id, station, key, question, options, other, blocking,
                       status, choice, answered_at)
SELECT gen_random_uuid(), a.item_id, a.id, d.station, d.station || '-q', 'Which?', '[{"label": "a"}]',
       true, true, d.status, CASE WHEN d.status = 'answered' THEN 0 END,
       CASE WHEN d.status = 'answered' THEN now() END
FROM artifacts a JOIN items i ON i.id = a.item_id
JOIN (VALUES ('AC-1', 'triage', 'open'), ('AC-1', 'close', 'open'), ('AC-1', 'plan', 'answered'),
             ('AC-2', 'verify', 'open'), ('AC-2', 'release', 'open'),
             ('AC-3', 'plan', 'open'), ('AC-3', 'build', 'open'), ('AC-3', 'sort', 'open'),
             ('AC-3', 'spec', 'dropped'),
             ('XO-1', 'build', 'open'), ('XO-2', 'triage', 'open'))
  AS d (key, station, status) ON d.key = i.key;
"#;
    for m in thrum_server::MIGRATOR.iter() {
        if m.version == 55 {
            sqlx::raw_sql(before).execute(&pool).await.unwrap();
        }
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
    }
    let standing = || async {
        sqlx::query_as::<_, (String, String, String)>(
            "SELECT i.key, d.station, d.status FROM decisions d JOIN items i ON i.id = d.item_id \
             ORDER BY i.key, d.station",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let expected: Vec<(String, String, String)> = [
        ("AC-1", "close", "dropped"),
        ("AC-1", "plan", "answered"),
        ("AC-1", "triage", "dropped"),
        ("AC-2", "release", "open"),
        ("AC-2", "verify", "dropped"),
        ("AC-3", "build", "dropped"),
        ("AC-3", "plan", "open"),
        ("AC-3", "sort", "open"),
        ("AC-3", "spec", "dropped"),
        ("XO-1", "build", "open"),
        ("XO-2", "triage", "dropped"),
    ]
    .iter()
    .map(|(a, b, c)| ((*a).to_owned(), (*b).to_owned(), (*c).to_owned()))
    .collect();
    assert_eq!(standing().await, expected);
    // One entry per item and reason, as the board writes it.
    let said: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT i.key, e.data ->> 'reason', jsonb_array_length(e.data -> 'decisions')::bigint \
         FROM events e JOIN items i ON i.id = e.item_id \
         WHERE e.kind = 'decisions_dropped' AND e.actor_kind = 'system' ORDER BY i.key",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        said,
        [
            ("AC-1".to_owned(), "the item closed".to_owned(), 2),
            (
                "AC-2".to_owned(),
                "the item is in ship, where the verify does not run".to_owned(),
                1
            ),
            (
                "AC-3".to_owned(),
                "the item is in plan, where the build does not run".to_owned(),
                1
            ),
            ("XO-2".to_owned(), "the item closed".to_owned(), 1),
        ]
    );
    // Idempotent: run again, nothing changes.
    let last = thrum_server::MIGRATOR
        .iter()
        .find(|m| m.version == 55)
        .unwrap();
    sqlx::raw_sql(last.sql.as_ref())
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(standing().await, expected);
    let entries: i64 =
        sqlx::query_scalar("SELECT count(*) FROM events WHERE kind = 'decisions_dropped'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(entries, 4);
}
