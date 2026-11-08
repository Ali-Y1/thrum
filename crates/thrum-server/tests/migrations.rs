//! Migrations on data written before them: 0007 on items in the old states, a v1
//! workflow, v1 artifacts and open v1 jobs; 0010; 0011 on parts;
//! 0012 on clients, members and items; 0013 beside an item's artifacts;
//! 0014 on items that keep their column; 0015 on epics filed before it;
//! 0016 on the projects that ship on verify; 0018 on the branches of
//! items filed before it; 0027 on the items filed before it.

use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_lifecycle::Workflow;

const BEFORE: &str = r#"
INSERT INTO projects (id, key, name, workflow, webhook_secret, handoff_secret) VALUES
  ('00000000-0000-0000-0000-000000000002', 'SB', 'S', '{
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
  ('00000000-0000-0000-0000-000000000011', '00000000-0000-0000-0000-000000000002', 1, 'SB-1', '00000000-0000-0000-0000-000000000003', 'bug', 't', 'b', 'needs_info'),
  ('00000000-0000-0000-0000-000000000012', '00000000-0000-0000-0000-000000000002', 2, 'SB-2', '00000000-0000-0000-0000-000000000003', 'bug', 't', 'b', 'accepted'),
  ('00000000-0000-0000-0000-000000000013', '00000000-0000-0000-0000-000000000002', 3, 'SB-3', '00000000-0000-0000-0000-000000000003', 'bug', 't', 'b', 'in_progress'),
  ('00000000-0000-0000-0000-000000000014', '00000000-0000-0000-0000-000000000002', 4, 'SB-4', '00000000-0000-0000-0000-000000000003', 'bug', 't', 'b', 'failed'),
  ('00000000-0000-0000-0000-000000000015', '00000000-0000-0000-0000-000000000002', 5, 'SB-5', '00000000-0000-0000-0000-000000000003', 'bug', 't', 'b', 'verified'),
  ('00000000-0000-0000-0000-000000000016', '00000000-0000-0000-0000-000000000002', 6, 'SB-6', '00000000-0000-0000-0000-000000000003', 'bug', 't', 'b', 'released'),
  ('00000000-0000-0000-0000-000000000017', '00000000-0000-0000-0000-000000000002', 7, 'SB-7', '00000000-0000-0000-0000-000000000003', 'bug', 't', 'b', 'closed');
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
            ("SB-1", "plan", None),
            ("SB-2", "spec", None),
            ("SB-3", "build", None),
            ("SB-4", "build", None),
            ("SB-5", "ship", None),
            ("SB-6", "close", Some("done")),
            ("SB-7", "close", Some("wont_do")),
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
  ('00000000-0000-0000-0000-000000000104', '00000000-0000-0000-0000-000000000102', 'gym-app', 'https://github.com/o/gym-app');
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
   '00000000-0000-0000-0000-000000000211', '{"number": 1, "repository": "gym-app", "tasks": "x"}'),
  ('00000000-0000-0000-0000-000000000213', '00000000-0000-0000-0000-000000000202',
   '00000000-0000-0000-0000-000000000203', 3, 'TT-3', 'task', 'c', 'b', 'build',
   '00000000-0000-0000-0000-000000000211', '{"number": 2, "repository": "gym-app", "tasks": "y"}'),
  ('00000000-0000-0000-0000-000000000214', '00000000-0000-0000-0000-000000000202',
   '00000000-0000-0000-0000-000000000203', 4, 'TT-4', 'bug', 't', 'b', 'plan', NULL, NULL);
INSERT INTO item_blockers (item_id, blocker_id, until) VALUES
  ('00000000-0000-0000-0000-000000000213', '00000000-0000-0000-0000-000000000212', 'merged');
INSERT INTO forge_pull_requests (org_id, repository, number, url, title, state, draft, created_at, updated_at) VALUES
  ('00000000-0000-0000-0000-000000000202', 'o/gym-app', 9, 'https://github.com/o/gym-app/pull/9', 't',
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
                       '00000000-0000-0000-0000-000000000211', '{\"number\": 2, \"repository\": \"gym-app\", \"tasks\": \"z\"}')",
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
