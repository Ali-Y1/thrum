//! Connections: staff save an org's MCP servers once, the board checks them for
//! their tools, and the leases of the station kinds granted one carry it with its secrets.

mod common;

use common::*;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use wiremock::matchers::{body_partial_json, header, method};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

async fn board(pool: PgPool) -> (TestApp, Org) {
    let app = spawn_with(pool, |config| {
        config.secrets_key = Some(thrum_server::vault::SecretsKey::parse(KEY).unwrap());
    })
    .await;
    let p = org(&app).await;
    (app, p)
}

async fn secret(app: &TestApp, p: &Org, name: &str, value: &str) {
    let (status, s) = app
        .put(
            &format!("/orgs/{}/secrets/{name}", p.key),
            &p.staff,
            json!({ "value": value, "connections": true }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{s}");
}

async fn put(app: &TestApp, p: &Org, name: &str, body: Value) -> (StatusCode, Value) {
    app.put(
        &format!("/orgs/{}/connections/{name}", p.key),
        &p.staff,
        body,
    )
    .await
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_connection_names_every_problem_and_keeps_tokens_out_of_its_body(pool: PgPool) {
    let (app, p) = board(pool).await;
    let (status, refused) = put(
        &app,
        &p,
        "thrum",
        json!({ "title": "", "server": { "type": "http", "url": "grafana.example",
                "headers": { "Authorization": "Bearer glsa_in_clear", "X-Org": "${ORG_ID}" } } }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(
        refused["details"],
        json!([
            "\"thrum\": a connection's name is lower-case letters, digits and -, at most 32, not thrum",
            "title is empty",
            "url \"grafana.example\" is not http or https",
            "header Authorization holds a credential: set it as an org secret marked for \
             connections and write ${NAME}",
            "secret ORG_ID is not set for connections (Secrets: mark it \"Connections may name \
             it\", or thrumctl secret set AC ORG_ID --connections)",
        ])
    );
    secret(&app, &p, "GRAFANA_TOKEN", "glsa_secret_value").await;
    let (status, saved) = put(
        &app,
        &p,
        "grafana",
        json!({ "title": "Grafana", "template": "grafana",
                "server": { "type": "http", "url": "https://grafana.example/mcp",
                            "headers": { "Authorization": "Bearer ${GRAFANA_TOKEN}" } },
                "grants": { "stations": [{ "station": "triage", "tools": ["query_loki_logs"] }] } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["kind"], "http");
    assert_eq!(saved["health"], "unknown");
    assert_eq!(saved["secrets"], json!(["GRAFANA_TOKEN"]));
    assert!(!saved.to_string().contains("glsa_secret_value"));
    for who in [&p.reporter, &p.tester] {
        let (status, _) = app.get(&format!("/orgs/{}/connections", p.key), who).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    // A routine that names it keeps it.
    app.put(
        &format!("/orgs/{}/routines/prod-errors", p.key),
        &p.staff,
        json!({ "title": "Errors", "project": "main", "instructions": "Look.",
                "schedule": "0 7 * * *", "max_usd_micros": 1, "connections": [{ "connection": "grafana" }] }),
    )
    .await;
    let (_, view) = app
        .get(&format!("/orgs/{}/connections/grafana", p.key), &p.staff)
        .await;
    assert_eq!(view["routines"], json!(["prod-errors"]));
    let (status, refused) = app
        .call(
            Method::DELETE,
            &format!("/orgs/{}/connections/grafana", p.key),
            &p.staff,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_granted_station_gets_the_connection_in_its_lease_and_others_do_not(pool: PgPool) {
    let (app, p) = board(pool).await;
    secret(&app, &p, "GRAFANA_TOKEN", "glsa_secret_value").await;
    put(
        &app,
        &p,
        "grafana",
        json!({ "title": "Grafana", "description": "Production logs and traces.",
                "server": { "type": "http", "url": "https://grafana.example/mcp",
                            "headers": { "Authorization": "Bearer ${GRAFANA_TOKEN}" } },
                "grants": { "stations": [{ "station": "triage", "tools": ["query_loki_logs"] }] } }),
    )
    .await;
    put(
        &app,
        &p,
        "local-db",
        json!({ "title": "Local DB", "server": { "type": "stdio", "command": "db-mcp" },
                "grants": { "stations": [{ "station": "triage" }] } }),
    )
    .await;
    file(&app, &p, &p.reporter, "Invoices fail").await;
    // The triage job: Grafana with its tools and secret; the command only where it may start.
    let (status, leased) = app.post("/runner/lease", &p.runner, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{leased}");
    assert_eq!(leased["job"]["station"]["kind"], "triage");
    let c = &leased["connections"];
    assert_eq!(
        c["servers"].as_object().unwrap().keys().collect::<Vec<_>>(),
        ["grafana"]
    );
    assert_eq!(c["tools"], json!(["mcp__grafana__query_loki_logs"]));
    assert_eq!(c["env"], json!({ "GRAFANA_TOKEN": "glsa_secret_value" }));
    assert_eq!(c["notes"][0]["description"], "Production logs and traces.");
    assert!(
        leased["env"].get("GRAFANA_TOKEN").is_none(),
        "a connection's secret is not the agent's"
    );
    assert!(!leased["job"].to_string().contains("glsa_secret_value"));
    let lease_id = leased["job"]["id"].as_str().unwrap().to_owned();
    app.sql(&format!(
        "UPDATE jobs SET status = 'queued', lease_expires_at = NULL WHERE id = '{lease_id}'"
    ))
    .await;
    let (_, again) = app
        .post("/runner/lease", &p.runner, json!({ "mcp_commands": true }))
        .await;
    let servers: Vec<&String> = again["connections"]["servers"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(servers, ["grafana", "local-db"]);
    assert_eq!(
        again["connections"]["tools"],
        json!(["mcp__grafana__query_loki_logs", "mcp__local-db"])
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_board_asks_an_http_server_for_its_tools(pool: PgPool) {
    let (app, p) = board(pool).await;
    secret(&app, &p, "GRAFANA_TOKEN", "glsa_secret_value").await;
    let mcp = MockServer::start().await;
    Mock::given(method("POST"))
        .and(header("Authorization", "Bearer glsa_secret_value"))
        .and(body_partial_json(json!({ "method": "initialize" })))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Mcp-Session-Id", "s-1")
                .set_body_json(json!({ "jsonrpc": "2.0", "id": 1, "result": {
                    "protocolVersion": "2025-06-18", "capabilities": { "tools": {} },
                    "serverInfo": { "name": "grafana" } } })),
        )
        .mount(&mcp)
        .await;
    Mock::given(method("POST"))
        .and(body_partial_json(
            json!({ "method": "notifications/initialized" }),
        ))
        .respond_with(ResponseTemplate::new(202))
        .mount(&mcp)
        .await;
    Mock::given(method("POST"))
        .and(header("Mcp-Session-Id", "s-1"))
        .and(body_partial_json(json!({ "method": "tools/list" })))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            format!(
                "event: message\ndata: {}\n\n",
                json!({ "jsonrpc": "2.0", "id": 2, "result": { "tools": [
                            { "name": "query_loki_logs", "description": "Query logs." },
                            { "name": "search_dashboards", "description": "Find dashboards." }
                        ] } })
            ),
            "text/event-stream",
        ))
        .mount(&mcp)
        .await;
    put(
        &app,
        &p,
        "grafana",
        json!({ "title": "Grafana", "server": { "type": "http", "url": format!("{}/mcp", mcp.uri()),
                "headers": { "Authorization": "Bearer ${GRAFANA_TOKEN}" } } }),
    )
    .await;
    let (status, checked) = app
        .post(
            &format!("/orgs/{}/connections/grafana/check", p.key),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{checked}");
    assert_eq!(checked["health"], "ok", "{checked}");
    assert_eq!(checked["health_message"], "2 tools");
    assert_eq!(checked["tools"][0]["name"], "query_loki_logs");
    // Its tools are granted by the server's names, and only those its check found.
    let server = json!({ "type": "http", "url": format!("{}/mcp", mcp.uri()),
                         "headers": { "Authorization": "Bearer ${GRAFANA_TOKEN}" } });
    let (status, refused) = put(
        &app,
        &p,
        "grafana",
        json!({ "title": "Grafana", "server": server,
                "grants": { "stations": [{ "station": "triage",
                    "tools": ["mcp__grafana__query_loki_logs", "query_loki_log"] }] } }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(
        refused["details"],
        json!([
            "grants.triage: \"mcp__grafana__query_loki_logs\" is Claude Code's name of the tool: \
             write the server's, \"query_loki_logs\"",
            "grants.triage: query_loki_log is none of the 2 tools grafana's last check found",
        ])
    );
    let routine = |tools: Value| {
        json!({ "title": "Errors", "project": "main", "instructions": "Look.",
                "schedule": "0 7 * * *", "max_usd_micros": 1,
                "connections": [{ "connection": "grafana", "tools": tools }] })
    };
    let (status, refused) = app
        .put(
            &format!("/orgs/{}/routines/prod-errors", p.key),
            &p.staff,
            routine(json!(["mcp__grafana__query_loki_logs", "query_loki_log"])),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(
        refused["details"],
        json!([
            "connection grafana: \"mcp__grafana__query_loki_logs\" is Claude Code's name of the \
             tool: write the server's, \"query_loki_logs\"",
            "connection grafana: query_loki_log is none of the 2 tools grafana's last check found",
        ])
    );
    let (status, saved) = app
        .put(
            &format!("/orgs/{}/routines/prod-errors", p.key),
            &p.staff,
            routine(json!(["query_loki_logs"])),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    // A server that refuses says so, without the token.
    secret(&app, &p, "GRAFANA_TOKEN", "glsa_wrong_value").await;
    let (_, failed) = app
        .post(
            &format!("/orgs/{}/connections/grafana/check", p.key),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(failed["health"], "failed", "{failed}");
    assert!(!failed.to_string().contains("glsa_wrong_value"));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_commands_check_runs_on_a_runner_that_may_start_commands(pool: PgPool) {
    let (app, p) = board(pool).await;
    secret(&app, &p, "DB_PASSWORD", "pw-1234").await;
    put(
        &app,
        &p,
        "local-db",
        json!({ "title": "Local DB", "server": { "type": "stdio", "command": "db-mcp",
                "env": { "DB_PASSWORD": "${DB_PASSWORD}" } } }),
    )
    .await;
    let (_, checking) = app
        .post(
            &format!("/orgs/{}/connections/local-db/check", p.key),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(checking["health"], "checking");
    let (status, _) = app
        .post("/runner/lease", &p.runner, json!({ "tasks": true }))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "it may not start commands");
    let (status, leased) = app
        .post(
            "/runner/lease",
            &p.runner,
            json!({ "tasks": true, "mcp_commands": true }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{leased}");
    assert_eq!(leased["task"]["kind"], "connection_check");
    assert_eq!(
        leased["connections"]["servers"]["local-db"]["command"],
        "db-mcp"
    );
    assert_eq!(
        leased["connections"]["env"],
        json!({ "DB_PASSWORD": "pw-1234" })
    );
    let id = leased["task"]["id"].as_str().unwrap();
    let token = leased["task_token"].as_str().unwrap();
    let (status, _) = app
        .post(
            &format!("/runner/tasks/{id}/catalog"),
            token,
            json!({ "tools": [{ "name": "query", "description": "Run SQL." }] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    app.post(
        &format!("/runner/tasks/{id}/finish"),
        token,
        json!({ "cost_usd_micros": 0 }),
    )
    .await;
    let (_, view) = app
        .get(&format!("/orgs/{}/connections/local-db", p.key), &p.staff)
        .await;
    assert_eq!(view["health"], "ok");
    assert_eq!(
        view["tools"],
        json!([{ "name": "query", "description": "Run SQL." }])
    );
}

/// A person's session that runs a station here gets the station's connections, a
/// command's included, but none that needs a secret staff kept from sessions.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_claim_that_asks_gets_the_connections_a_session_may_have(pool: PgPool) {
    let (app, p) = board(pool).await;
    secret(&app, &p, "GRAFANA_TOKEN", "glsa_secret_value").await;
    for (name, server) in [
        (
            "grafana",
            json!({ "type": "http", "url": "https://grafana.example/mcp",
                    "headers": { "Authorization": "Bearer ${GRAFANA_TOKEN}" } }),
        ),
        (
            "browser",
            json!({ "type": "stdio", "command": "browser-mcp" }),
        ),
    ] {
        let (status, body) = put(
            &app,
            &p,
            name,
            json!({ "title": name, "server": server,
                    "grants": { "stations": [{ "station": "triage" }] } }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    file(&app, &p, &p.reporter, "Invoices fail").await;
    let claim = async |body: Value| {
        let (status, claimed) = app.post("/items/AC-1/claim", &p.staff, body).await;
        assert_eq!(status, StatusCode::OK, "{claimed}");
        app.sql("UPDATE jobs SET status = 'queued', claimed_by = NULL, lease_expires_at = NULL")
            .await;
        claimed
    };
    let plain = claim(json!({ "station": "triage" })).await;
    assert_eq!(plain["connections"]["servers"], json!({}));

    let asked = json!({ "station": "triage", "connections": true });
    let held_back = claim(asked.clone()).await;
    let servers = held_back["connections"]["servers"].as_object().unwrap();
    assert_eq!(servers.keys().collect::<Vec<_>>(), ["browser"]);
    assert!(!held_back.to_string().contains("glsa_secret_value"));
    let why = held_back["connections_withheld"][0].as_str().unwrap();
    assert!(
        why.starts_with("grafana needs the secrets GRAFANA_TOKEN (missing, not marked for connections and sessions"),
        "{why}"
    );

    app.sql("UPDATE secrets SET sessions = true").await;
    let given = claim(asked).await;
    assert_eq!(
        given["connections"]["env"],
        json!({ "GRAFANA_TOKEN": "glsa_secret_value" })
    );
}
