//! one board per org; projects group repositories; spaces are optional.

mod common;

use common::{TestApp, accepted, lease, org, spawn};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;

async fn add_repository(app: &TestApp, staff: &str, project: &str, name: &str) -> Value {
    let (status, repo) = app
        .post(
            &format!("/orgs/AC/projects/{project}/repositories"),
            staff,
            json!({ "name": name, "url": format!("https://github.com/example/{name}") }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{repo}");
    repo
}

async fn new_project(app: &TestApp, staff: &str, slug: &str, name: &str) -> Value {
    let (status, project) = app
        .post(
            "/orgs/AC/projects",
            staff,
            json!({ "slug": slug, "name": name }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{project}");
    project
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_org_holds_projects_and_each_project_its_repositories(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;

    // A new org starts with one project, named after it.
    let (status, projects) = app.get("/orgs/AC/projects", &p.reporter).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        projects,
        json!([{ "slug": "main", "name": "Sample books", "ship_on_verify": false,
                 "auto_fix": false, "auto_fix_max_rounds": 3, "approve_plans": true,
                 "ready_after_build": false, "agent_resolves_conflicts": false,
                 "merge_after_review": false, "repositories": [] }])
    );

    let gym = new_project(&app, &p.staff, "gym", "Gym app").await;
    assert_eq!(
        gym,
        json!({ "slug": "gym", "name": "Gym app", "ship_on_verify": false,
                 "auto_fix": false, "auto_fix_max_rounds": 3, "approve_plans": true,
                 "ready_after_build": false, "agent_resolves_conflicts": false,
                 "merge_after_review": false, "doctor": {}, "repositories": [] })
    );
    let (status, refused) = app
        .post(
            "/orgs/AC/projects",
            &p.staff,
            json!({ "slug": "Gym App", "name": "" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused["details"].as_array().unwrap().len(), 2, "{refused}");
    let (status, _) = app
        .post(
            "/orgs/AC/projects",
            &p.staff,
            json!({ "slug": "gym", "name": "Again" }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = app
        .post(
            "/orgs/AC/projects",
            &p.reporter,
            json!({ "slug": "nope", "name": "Nope" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, renamed) = app
        .call(
            Method::PATCH,
            "/orgs/AC/projects/gym",
            &p.staff,
            Some(json!({ "name": "Gym" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    assert_eq!(renamed["name"], "Gym");
    // Staff approve specs only, and the board marks a build's pull requests ready;
    // what a PATCH does not name keeps its value.
    let (status, set) = app
        .call(
            Method::PATCH,
            "/orgs/AC/projects/gym",
            &p.staff,
            Some(json!({ "approve_plans": false, "ready_after_build": true })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(
        (
            &set["approve_plans"],
            &set["ready_after_build"],
            &set["name"]
        ),
        (&json!(false), &json!(true), &json!("Gym"))
    );
    // The build's agent resolves conflicts outside the contract files.
    let (status, set) = app
        .call(
            Method::PATCH,
            "/orgs/AC/projects/gym",
            &p.staff,
            Some(json!({ "agent_resolves_conflicts": true })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(
        (&set["agent_resolves_conflicts"], &set["approve_plans"]),
        (&json!(true), &json!(false))
    );
    // The board merges what needs no person.
    let (status, set) = app
        .call(
            Method::PATCH,
            "/orgs/AC/projects/gym",
            &p.staff,
            Some(json!({ "merge_after_review": true })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(
        (&set["merge_after_review"], &set["agent_resolves_conflicts"]),
        (&json!(true), &json!(true))
    );
    let (status, _) = app
        .call(
            Method::PATCH,
            "/orgs/AC/projects/gym",
            &p.reporter,
            Some(json!({ "approve_plans": true })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, refused) = app
        .call(
            Method::PATCH,
            "/orgs/AC/projects/gym",
            &p.staff,
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");

    let repo = add_repository(&app, &p.staff, "gym", "web-app").await;
    assert_eq!(repo["project"], "gym");
    assert_eq!(repo["github_full_name"], "example/web-app");
    // Repository names stay unique in the org, across projects.
    let (status, _) = app
        .post(
            "/orgs/AC/projects/main/repositories",
            &p.staff,
            json!({ "name": "web-app", "url": "https://github.com/example/other" }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = app
        .post(
            "/orgs/AC/projects/nope/repositories",
            &p.staff,
            json!({ "name": "x", "url": "https://github.com/example/x" }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (_, repos) = app
        .get("/orgs/AC/projects/gym/repositories", &p.staff)
        .await;
    assert_eq!(repos.as_array().unwrap().len(), 1);
    let (_, projects) = app.get("/orgs/AC/projects", &p.staff).await;
    let slugs: Vec<&str> = projects
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["slug"].as_str().unwrap())
        .collect();
    assert_eq!(slugs, ["gym", "main"]);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn items_belong_to_a_project_and_jobs_check_out_only_its_repositories(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    add_repository(&app, &p.staff, "main", "books-api").await;
    new_project(&app, &p.staff, "gym", "Gym").await;
    add_repository(&app, &p.staff, "gym", "web-app").await;
    add_repository(&app, &p.staff, "gym", "gym-watch").await;

    // With two projects, an item names its project.
    let (status, refused) = app
        .post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": "Where?", "kind": "task" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let (status, _) = app
        .post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": "Nowhere", "kind": "task", "project": "nope" }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, item) = app
        .post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": "Log a set offline", "kind": "feature", "project": "gym" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["key"], "AC-1");
    assert_eq!(item["project"], json!({ "slug": "gym", "name": "Gym" }));
    let (status, other) = app
        .post(
            "/orgs/AC/items",
            &p.reporter,
            json!({ "title": "Totals", "kind": "bug", "project": "main" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{other}");
    assert_eq!(other["key"], "AC-2", "one sequence for the org");

    // The board filters by project.
    let (_, gym) = app.get("/orgs/AC/items?project=gym", &p.staff).await;
    let keys: Vec<&str> = gym
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["AC-1"]);
    let (status, _) = app.get("/orgs/AC/items?project=nope", &p.staff).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A job carries its item's project's repositories, never the others.
    let mut seen = Vec::new();
    while let Some(job) = lease(&app, &p.runner).await {
        let names: Vec<String> = job
            .job
            .item
            .repositories
            .iter()
            .map(|r| r.name.clone())
            .collect();
        seen.push((job.job.item.key.to_string(), names));
    }
    seen.sort();
    assert_eq!(
        seen,
        [
            (
                "AC-1".to_owned(),
                vec!["gym-watch".to_owned(), "web-app".to_owned()]
            ),
            ("AC-2".to_owned(), vec!["books-api".to_owned()]),
        ]
    );

    // Insights narrow to one project.
    let (status, insights) = app.get("/orgs/AC/insights?project=gym", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{insights}");
    let open: i64 = insights["open"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["items"].as_i64().unwrap())
        .sum();
    assert_eq!(open, 1);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_space_without_members_is_removed_and_its_items_become_internal(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (status, _) = app
        .post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": "For Globex", "kind": "task", "space_id": p.globex }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // Globex still has a reporter: refused.
    let globex = format!("/orgs/AC/spaces/{}", p.globex);
    let (status, body) = app.call(Method::DELETE, &globex, &p.staff, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // A space nobody belongs to goes; its items stay, internal.
    let (_, initech) = app
        .post("/orgs/AC/spaces", &p.staff, json!({ "name": "Initech" }))
        .await;
    let initech_id = initech["id"].as_str().unwrap();
    let (status, item) = app
        .post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": "For Initech", "kind": "task", "space_id": initech_id }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let key = item["key"].as_str().unwrap().to_owned();
    let path = format!("/orgs/AC/spaces/{initech_id}");
    let (status, _) = app.call(Method::DELETE, &path, &p.reporter, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = app.call(Method::DELETE, &path, &p.staff, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let item = app.item(&key, &p.staff).await;
    assert_eq!(item["space"], Value::Null);
    let (_, spaces) = app.get("/orgs/AC/spaces", &p.staff).await;
    let names: Vec<&str> = spaces
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Acme", "Globex"]);
    let (status, _) = app.call(Method::DELETE, &path, &p.staff, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn repositories_and_items_move_between_projects_without_stranding_work(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    add_repository(&app, &p.staff, "main", "api").await;
    add_repository(&app, &p.staff, "main", "web").await;
    accepted(&app, &p).await;
    let (status, _) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK);
    new_project(&app, &p.staff, "other", "Other").await;

    // A queued build carries the old project's repositories: no move meanwhile.
    let (status, body) = app
        .call(
            Method::PATCH,
            "/items/AC-1",
            &p.staff,
            Some(json!({ "project": "other" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    let (status, body) = app
        .post(
            "/items/AC-1/parts",
            &p.staff,
            json!({ "parts": [
                { "title": "api half", "repository": "api", "tasks": "- [ ] a" },
                { "title": "web half", "repository": "web", "tasks": "- [ ] b", "after": [1] }
            ] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    app.sql("UPDATE jobs SET status = 'cancelled' WHERE status IN ('queued', 'leased')")
        .await;

    // An open part builds in web: web stays where it is.
    let (_, repos) = app
        .get("/orgs/AC/projects/main/repositories", &p.staff)
        .await;
    let web_id = repos
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "web")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, body) = app
        .call(
            Method::PATCH,
            &format!("/orgs/AC/repositories/{web_id}"),
            &p.staff,
            Some(json!({ "project": "other" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("AC-1.2"),
        "{body}"
    );

    // The parts' repositories are not in `other`; a part never moves alone.
    let (status, body) = app
        .call(
            Method::PATCH,
            "/items/AC-1",
            &p.staff,
            Some(json!({ "project": "other" })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"].as_array().unwrap().len(), 2, "{body}");
    let (status, _) = app
        .call(
            Method::PATCH,
            "/items/AC-1.1",
            &p.staff,
            Some(json!({ "project": "other" })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // An item with nothing running moves; the timeline says so.
    let (_, filed) = app
        .post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": "Elsewhere", "kind": "task", "project": "main" }),
        )
        .await;
    let key = filed["key"].as_str().unwrap().to_owned();
    app.sql("UPDATE jobs SET status = 'cancelled' WHERE status IN ('queued', 'leased')")
        .await;
    let (status, _) = app
        .call(
            Method::PATCH,
            &format!("/items/{key}"),
            &p.reporter,
            Some(json!({ "project": "other" })),
        )
        .await;
    assert_ne!(status, StatusCode::OK, "reporters never move items");
    let (status, moved) = app
        .call(
            Method::PATCH,
            &format!("/items/{key}"),
            &p.staff,
            Some(json!({ "project": "other" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(moved["project"]["slug"], "other");
    let last = moved["timeline"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(last["kind"], "project");
    assert_eq!(last["data"], json!({ "from": "main", "to": "other" }));

    // A repository nobody's open part uses moves freely.
    let (_, repo) = app
        .post(
            "/orgs/AC/projects/main/repositories",
            &p.staff,
            json!({ "name": "docs", "url": "https://github.com/example/docs" }),
        )
        .await;
    let (status, moved) = app
        .call(
            Method::PATCH,
            &format!("/orgs/AC/repositories/{}", repo["id"].as_str().unwrap()),
            &p.staff,
            Some(json!({ "project": "other" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(moved["project"], "other");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn empty_projects_go_the_last_one_stays_and_orgs_are_renamed(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    new_project(&app, &p.staff, "spare", "Spare").await;
    add_repository(&app, &p.staff, "main", "api").await;

    let (status, body) = app
        .call(Method::DELETE, "/orgs/AC/projects/main", &p.staff, None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, _) = app
        .call(Method::DELETE, "/orgs/AC/projects/spare", &p.reporter, None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = app
        .call(Method::DELETE, "/orgs/AC/projects/spare", &p.staff, None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = app
        .call(Method::DELETE, "/orgs/AC/projects/spare", &p.staff, None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The last project stays even when empty.
    let (status, _) = app
        .post("/orgs", &app.admin, json!({ "key": "OT", "name": "Other" }))
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = app
        .call(Method::DELETE, "/orgs/OT/projects/main", &app.admin, None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    let (status, renamed) = app
        .call(
            Method::PATCH,
            "/orgs/AC",
            &p.staff,
            Some(json!({ "name": "Globex" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    assert_eq!(
        (renamed["key"].as_str(), renamed["name"].as_str()),
        (Some("AC"), Some("Globex"))
    );
    let (status, _) = app
        .call(
            Method::PATCH,
            "/orgs/AC",
            &p.reporter,
            Some(json!({ "name": "X" })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // A removed route is a 404, not the app's page.
    let (status, body) = app.get("/projects/AC/runners", &p.staff).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], "not_found");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_project_takes_a_new_slug_and_keeps_what_it_holds(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    add_repository(&app, &p.staff, "main", "web-app").await;
    let (_, item) = app
        .post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": "Log a set", "kind": "feature" }),
        )
        .await;
    new_project(&app, &p.staff, "other", "Other").await;

    let patch = |slug: &'static str, body: Value| {
        let app = &app;
        let staff = p.staff.clone();
        async move {
            app.call(
                Method::PATCH,
                &format!("/orgs/AC/projects/{slug}"),
                &staff,
                Some(body),
            )
            .await
        }
    };
    let (status, _) = patch("main", json!({ "slug": "other" })).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, body) = patch("main", json!({ "slug": "Gym App" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = patch("main", json!({})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    let (status, gym) = patch("main", json!({ "slug": "gym", "name": "Gym app" })).await;
    assert_eq!(status, StatusCode::OK, "{gym}");
    assert_eq!(gym["slug"], "gym");
    assert_eq!(gym["repositories"][0]["name"], "web-app");
    assert_eq!(gym["repositories"][0]["project"], "gym");
    let key = item["key"].as_str().unwrap();
    assert_eq!(
        app.item(key, &p.staff).await["project"],
        json!({ "slug": "gym", "name": "Gym app" })
    );
    let (status, _) = app.get("/orgs/AC/items?project=main", &p.staff).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// A build job carries its project's `agent_resolves_conflicts`, off unless staff set
/// it.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_build_job_says_whether_its_agent_resolves_conflicts(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (status, pusher) = app
        .post(
            "/orgs/AC/runners",
            &p.staff,
            json!({ "name": "pusher", "kind": "device", "labels": ["build", "push"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{pusher}");
    let pusher = pusher["token"].as_str().unwrap().to_owned();
    accepted(&app, &p).await;
    let (status, set) = app
        .call(
            Method::PATCH,
            "/orgs/AC/projects/main",
            &p.staff,
            Some(json!({ "agent_resolves_conflicts": true })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{set}");
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    let build = lease(&app, &pusher).await.expect("the build");
    assert_eq!(build.job.station.kind, thrum_protocol::StationKind::Build);
    assert!(build.job.agent_resolves_conflicts);
    assert_eq!(build.job.validate(), Ok(()));
}
