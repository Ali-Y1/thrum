//! The board's GitHub App: installation tokens minted with the app's JWT and kept,
//! the connect flow, each repository read with its own credential, the app's webhook, and the
//! review token a lease carries.

mod common;

use aws_lc_rs::encoding::AsDer;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::{Duration, Utc};
use common::{Org, TestApp, accepted, artifact, org, signed, submit};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{Link, LinkKind, StationKind, Verdict};
use thrum_server::integrations::github_app;
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

const PUBLIC: &str = "https://board.example";
const WEBHOOK: &str = "app-webhook-secret";
const INSTALLATION: i64 = 77;

/// A GitHub App with a fresh key, its public half, and a GitHub that answers for it.
struct GitHub {
    server: MockServer,
    public_key: Vec<u8>,
    pem: String,
}

impl GitHub {
    async fn start() -> GitHub {
        let key = KeyPair::generate(KeySize::Rsa2048).unwrap();
        let der = key.as_der().unwrap();
        let body = STANDARD.encode(der.as_ref());
        let lines: Vec<&str> = body
            .as_bytes()
            .chunks(64)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect();
        GitHub {
            server: MockServer::start().await,
            public_key: key.public_key().as_ref().to_vec(),
            pem: format!(
                "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
                lines.join("\n")
            ),
        }
    }

    /// Requests that carry a JWT this app signed, for this app.
    fn signed_by_app(&self) -> AppJwt {
        AppJwt(self.public_key.clone())
    }

    /// GitHub mints `token` for the installation, valid `minutes`.
    async fn mints(&self, token: &str, minutes: i64, times: u64) {
        Mock::given(method("POST"))
            .and(path(format!(
                "/app/installations/{INSTALLATION}/access_tokens"
            )))
            .and(self.signed_by_app())
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "token": token,
                "expires_at": (Utc::now() + Duration::minutes(minutes)).to_rfc3339(),
            })))
            .up_to_n_times(times)
            .expect(times)
            .mount(&self.server)
            .await;
    }
}

/// Matches a request whose bearer is an RS256 JWT, signed by the app's key, issued by app 42.
struct AppJwt(Vec<u8>);

impl Match for AppJwt {
    fn matches(&self, request: &Request) -> bool {
        let Some(jwt) = request
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
        else {
            return false;
        };
        let parts: Vec<&str> = jwt.split('.').collect();
        if parts.len() != 3 {
            return false;
        }
        let Ok(signature) = URL_SAFE_NO_PAD.decode(parts[2]) else {
            return false;
        };
        let signed = UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, &self.0)
            .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature)
            .is_ok();
        let claims: Value = URL_SAFE_NO_PAD
            .decode(parts[1])
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        signed && claims["iss"] == "42"
    }
}

/// A board with the app set on its host and GitHub's API and website at the mock.
async fn board(pool: PgPool, github: &GitHub, token: bool) -> TestApp {
    let uri = github.server.uri();
    let pem = github.pem.clone();
    common::spawn_with(pool, move |c| {
        c.github_api = uri.clone();
        c.github_web = uri;
        c.public_url = Some(PUBLIC.to_owned());
        for (name, value) in [
            (github_app::APP_ID_ENV, "42"),
            (github_app::PRIVATE_KEY_ENV, pem.as_str()),
            (github_app::WEBHOOK_SECRET_ENV, WEBHOOK),
            (github_app::SLUG_ENV, "thrum-test"),
            (github_app::CLIENT_ID_ENV, "Iv1.client"),
            (github_app::CLIENT_SECRET_ENV, "client-secret"),
        ] {
            c.vars.insert(name.to_owned(), value.to_owned());
        }
        if token {
            c.vars
                .insert("THRUM_GITHUB_TOKEN".to_owned(), "gh-token".to_owned());
        }
    })
    .await
}

/// The org's installation on GitHub account `example`, as the connect flow keeps it.
async fn installed(app: &TestApp) {
    app.sql(&format!(
        "INSERT INTO github_installations (installation_id, org_id, account_login, account_type, \
            repository_selection, repositories) \
         SELECT {INSTALLATION}, id, 'example', 'Organization', 'selected', \
                ARRAY['example/api', 'example/web'] FROM orgs WHERE key = 'AC'"
    ))
    .await;
}

async fn repositories(app: &TestApp, p: &Org, names: &[&str]) {
    for name in names {
        let (status, body) = app
            .post(
                &format!("/orgs/{}/projects/main/repositories", p.key),
                &p.staff,
                json!({ "name": name, "url": format!("https://github.com/example/{name}"),
                        "github_full_name": format!("example/{name}") }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
}

/// GitHub answers the history reads of `repository` with nothing new, for `bearer`.
async fn empty_history(github: &MockServer, repository: &str, bearer: &str) {
    for p in ["pulls", "commits", "releases"] {
        Mock::given(method("GET"))
            .and(path(format!("/repos/{repository}/{p}")))
            .and(header("authorization", format!("Bearer {bearer}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .expect(1)
            .mount(github)
            .await;
    }
}

/// A client that does not follow redirects, as a browser's next hop is checked by hand.
fn browser() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

fn query_of(location: &str, name: &str) -> Option<String> {
    url::Url::parse(location)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn installation_tokens_are_minted_with_the_app_jwt_and_kept_until_near_expiry(pool: PgPool) {
    let github = GitHub::start().await;
    let app = board(pool, &github, false).await;
    // The first token expires in four minutes: inside the five the board keeps in hand.
    github.mints("ghs_short", 4, 1).await;
    github.mints("ghs_long", 60, 1).await;
    let the_app = github_app::app(&app.state, None)
        .await
        .app()
        .expect("configured");
    assert_eq!(format!("{the_app:?}"), "App(42, thrum-test)");
    let token = |n| {
        let state = app.state.clone();
        let the_app = the_app.clone();
        async move {
            let t = github_app::installation_token(&state, &the_app, INSTALLATION)
                .await
                .unwrap();
            (n, t)
        }
    };
    assert_eq!(token(1).await.1, "ghs_short");
    assert_eq!(
        token(2).await.1,
        "ghs_long",
        "minted again: it expires too soon"
    );
    assert_eq!(token(3).await.1, "ghs_long", "kept: it holds for an hour");
    // A refused token is forgotten and minted again.
    app.state.github_tokens.forget(INSTALLATION);
    github.mints("ghs_again", 60, 1).await;
    assert_eq!(token(4).await.1, "ghs_again");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn missing_or_broken_app_settings_are_named(pool: PgPool) {
    let app = common::spawn_with(pool, |c| {
        c.vars
            .insert(github_app::APP_ID_ENV.to_owned(), "42".to_owned());
        c.vars.insert(
            github_app::PRIVATE_KEY_ENV.to_owned(),
            "not a key".to_owned(),
        );
    })
    .await;
    let p = org(&app).await;
    let (status, g) = app.get("/orgs/AC/github", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{g}");
    assert_eq!(g["app"]["configured"], false);
    assert_eq!(
        g["app"]["problems"],
        json!([
            "THRUM_GITHUB_APP_WEBHOOK_SECRET is not set",
            "THRUM_GITHUB_APP_SLUG is not set",
            "THRUM_GITHUB_APP_CLIENT_ID is not set",
            "THRUM_GITHUB_APP_CLIENT_SECRET is not set",
            "THRUM_GITHUB_APP_PRIVATE_KEY is not a PEM key",
        ])
    );
    assert!(
        !g.to_string().contains("not a key"),
        "a setting's value is never answered"
    );
    assert!(g["warning"].as_str().unwrap().contains("neither"));
    let (status, e) = app
        .post("/orgs/AC/github/connect", &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{e}");
    let (status, _) = app.get("/orgs/AC/github", &p.reporter).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

/// GitHub's side of a good connect: the person reaches the installation, which lists two
/// repositories.
async fn github_connects(github: &GitHub, person_reaches: bool) {
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .and(body_partial_json(json!({
            "client_id": "Iv1.client", "client_secret": "client-secret", "code": "the-code",
            "redirect_uri": format!("{PUBLIC}/api/v1/github/authorized"),
        })))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "access_token": "ghu_person" })),
        )
        .mount(&github.server)
        .await;
    let reached = if person_reaches { INSTALLATION } else { 5 };
    Mock::given(method("GET"))
        .and(path("/user/installations"))
        .and(header("authorization", "Bearer ghu_person"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "total_count": 1, "installations": [{ "id": reached }] })),
        )
        .mount(&github.server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/app/installations/{INSTALLATION}")))
        .and(github.signed_by_app())
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": INSTALLATION,
            "account": { "login": "example", "type": "Organization" },
            "repository_selection": "selected",
            "suspended_at": null,
        })))
        .mount(&github.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/installation/repositories"))
        .and(header("authorization", "Bearer ghs_install"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 2,
            "repositories": [{ "full_name": "example/web" }, { "full_name": "example/api" }],
        })))
        .mount(&github.server)
        .await;
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_connect_an_installation_their_github_login_reaches(pool: PgPool) {
    let github = GitHub::start().await;
    let app = board(pool, &github, false).await;
    let p = org(&app).await;
    github_connects(&github, true).await;
    github.mints("ghs_install", 60, 1).await;

    let (status, link) = app
        .post("/orgs/AC/github/connect", &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{link}");
    let url = link["url"].as_str().unwrap();
    assert!(
        url.starts_with(&format!(
            "{}/apps/thrum-test/installations/new?state=",
            github.server.uri()
        )),
        "{url}"
    );
    let state = query_of(url, "state").unwrap();
    let (status, _) = app
        .post("/orgs/AC/github/connect", &p.reporter, json!({}))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // GitHub sends the browser to the setup URL; the board sends it on to sign in.
    let setup = browser()
        .get(format!("{}/api/v1/github/setup", app.url))
        .query(&[
            ("installation_id", INSTALLATION.to_string()),
            ("setup_action", "install".to_owned()),
            ("state", state.clone()),
        ])
        .send()
        .await
        .unwrap();
    assert!(setup.status().is_redirection(), "{}", setup.status());
    let next = setup.headers()["location"].to_str().unwrap().to_owned();
    assert!(
        next.starts_with(&format!("{}/login/oauth/authorize?", github.server.uri())),
        "{next}"
    );
    assert_eq!(query_of(&next, "client_id").as_deref(), Some("Iv1.client"));
    assert_eq!(
        query_of(&next, "redirect_uri"),
        Some(format!("{PUBLIC}/api/v1/github/authorized"))
    );
    let signed_in = query_of(&next, "state").unwrap();
    assert_ne!(signed_in, state, "the second state names the installation");

    let back = browser()
        .get(format!("{}/api/v1/github/authorized", app.url))
        .query(&[("code", "the-code"), ("state", signed_in.as_str())])
        .send()
        .await
        .unwrap();
    assert!(back.status().is_redirection(), "{}", back.status());
    assert_eq!(
        back.headers()["location"].to_str().unwrap(),
        format!("{PUBLIC}/#/settings/github?org=AC&github=connected")
    );

    let (_, g) = app.get("/orgs/AC/github", &p.staff).await;
    let i = &g["installations"][0];
    assert_eq!(i["installation_id"], INSTALLATION);
    assert_eq!(i["account_login"], "example");
    assert_eq!(i["repository_selection"], "selected");
    assert_eq!(i["repositories"], json!(["example/api", "example/web"]));
    assert_eq!(i["connected_by"], "sam@board.example");
    assert_eq!(
        i["uninstall_url"],
        format!(
            "{}/organizations/example/settings/installations/{INSTALLATION}",
            github.server.uri()
        )
    );
    assert_eq!(g["warning"], Value::Null);
    let (_, events) = app
        .get("/orgs/AC/events?kind=github_connected", &p.staff)
        .await;
    assert_eq!(events.as_array().unwrap().len(), 1, "{events}");

    // Disconnect: the board forgets it and says where to uninstall it.
    let (status, gone) = app
        .call(
            reqwest::Method::DELETE,
            &format!("/orgs/AC/github/installations/{INSTALLATION}"),
            &p.staff,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{gone}");
    assert_eq!(gone["uninstall_url"], i["uninstall_url"]);
    assert!(
        gone["message"]
            .as_str()
            .unwrap()
            .contains("uninstall it on GitHub")
    );
    let (_, g) = app.get("/orgs/AC/github", &p.staff).await;
    assert_eq!(g["installations"], json!([]));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_forged_or_foreign_installation_is_not_connected(pool: PgPool) {
    let github = GitHub::start().await;
    let app = board(pool, &github, false).await;
    let p = org(&app).await;
    github_connects(&github, false).await;
    let (_, link) = app
        .post("/orgs/AC/github/connect", &p.staff, json!({}))
        .await;
    let state = query_of(link["url"].as_str().unwrap(), "state").unwrap();

    // A state the board did not sign, or signed for another org's secret.
    let (payload, _) = state.split_once('.').unwrap();
    for bad in [format!("{payload}.00"), "nonsense".to_owned()] {
        let res = browser()
            .get(format!("{}/api/v1/github/setup", app.url))
            .query(&[("installation_id", "77"), ("state", bad.as_str())])
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        assert!(res.text().await.unwrap().contains("not one the board made"));
    }

    // A good state, but the person who signed in cannot reach installation 77.
    let setup = browser()
        .get(format!("{}/api/v1/github/setup", app.url))
        .query(&[("installation_id", "77"), ("state", state.as_str())])
        .send()
        .await
        .unwrap();
    let next = setup.headers()["location"].to_str().unwrap().to_owned();
    let signed_in = query_of(&next, "state").unwrap();
    let back = browser()
        .get(format!("{}/api/v1/github/authorized", app.url))
        .query(&[("code", "the-code"), ("state", signed_in.as_str())])
        .send()
        .await
        .unwrap();
    assert_eq!(back.status(), StatusCode::BAD_REQUEST);
    assert!(
        back.text()
            .await
            .unwrap()
            .contains("cannot reach installation 77")
    );
    let (_, g) = app.get("/orgs/AC/github", &p.staff).await;
    assert_eq!(g["installations"], json!([]));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn each_repository_is_read_with_the_installation_and_one_github_refuses_stops_no_other(
    pool: PgPool,
) {
    let github = GitHub::start().await;
    let app = board(pool, &github, true).await;
    let p = org(&app).await;
    repositories(&app, &p, &["api", "web"]).await;
    installed(&app).await;
    github.mints("ghs_install", 60, 1).await;
    Mock::given(method("GET"))
        .and(path("/repos/example/api/pulls"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "message": "Not Found" })))
        .mount(&github.server)
        .await;
    empty_history(&github.server, "example/web", "ghs_install").await;

    let (status, synced) = app.post("/orgs/AC/history/sync", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{synced}");
    assert_eq!(synced["repositories"], 1);
    assert_eq!(synced["failed"][0]["repository"], "example/api");
    assert!(
        synced["failed"][0]["error"]
            .as_str()
            .unwrap()
            .contains("404"),
        "{synced}"
    );
    let (_, g) = app.get("/orgs/AC/github", &p.staff).await;
    let repos = g["repositories"].as_array().unwrap();
    let api = repos.iter().find(|r| r["name"] == "api").unwrap();
    let web = repos.iter().find(|r| r["name"] == "web").unwrap();
    assert_eq!(api["via"], "app");
    assert!(api["error"].as_str().unwrap().contains("404"));
    assert_eq!(api["synced_at"], Value::Null);
    assert_eq!(web["error"], Value::Null);
    assert!(web["synced_at"].is_string());
    assert!(
        !g.to_string().contains("ghs_install") && !g.to_string().contains("gh-token"),
        "a token is never answered"
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn without_an_installation_the_board_token_reads(pool: PgPool) {
    let github = GitHub::start().await;
    let app = board(pool, &github, true).await;
    let p = org(&app).await;
    repositories(&app, &p, &["api"]).await;
    empty_history(&github.server, "example/api", "gh-token").await;
    let (status, synced) = app.post("/orgs/AC/history/sync", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{synced}");
    assert_eq!(synced["repositories"], 1);
    let (_, g) = app.get("/orgs/AC/github", &p.staff).await;
    assert_eq!(g["token"], true);
    assert_eq!(g["repositories"][0]["via"], "token");
    assert_eq!(g["warning"], Value::Null);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_board_with_neither_the_app_installed_nor_a_token_says_so(pool: PgPool) {
    let github = GitHub::start().await;
    let bare = board(pool, &github, false).await;
    let p = org(&bare).await;
    repositories(&bare, &p, &["api"]).await;
    let (_, g) = bare.get("/orgs/AC/github", &p.staff).await;
    assert_eq!(g["app"]["configured"], true);
    assert_eq!(g["installations"], json!([]));
    assert_eq!(g["token"], false);
    assert_eq!(g["repositories"][0]["via"], Value::Null);
    assert!(g["warning"].as_str().unwrap().contains("neither"));
    let (status, e) = bare
        .post("/orgs/AC/history/sync", &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{e}");
    assert!(e["message"].as_str().unwrap().contains("connect GitHub"));
}

async fn app_webhook(app: &TestApp, secret: &str, event: &str, body: Value) -> (StatusCode, Value) {
    let (bytes, signature) = signed(secret, &body);
    app.post_raw(
        "/forge/github-app",
        &[
            ("x-github-event", event.to_owned()),
            ("x-hub-signature-256", signature),
        ],
        bytes,
    )
    .await
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_app_webhook_is_routed_to_the_org_by_its_installation(pool: PgPool) {
    let github = GitHub::start().await;
    let app = board(pool, &github, false).await;
    let p = org(&app).await;
    installed(&app).await;
    common::file(&app, &p, &p.reporter, "Totals outside the box").await;
    let opened = json!({
        "action": "opened",
        "installation": { "id": INSTALLATION },
        "pull_request": {
            "html_url": "https://github.com/example/api/pull/9", "title": "AC-1: totals",
            "draft": true, "merged": false, "head": { "ref": "thrum/ac-1" },
        },
    });

    let (status, _) = app_webhook(&app, "wrong", "pull_request", opened.clone()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // Signed with the org's own webhook secret is not the app's.
    let (status, _) = app_webhook(&app, &p.webhook_secret, "pull_request", opened.clone()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let ready = {
        let mut v = opened.clone();
        v["action"] = json!("ready_for_review");
        v["pull_request"]["draft"] = json!(false);
        v
    };
    let (status, body) = app_webhook(&app, WEBHOOK, "pull_request", ready).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["key"], "AC-1", "{body}");
    let item = app.item("AC-1", &p.staff).await;
    assert!(
        item["links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["url"] == "https://github.com/example/api/pull/9"),
        "{item}"
    );

    // An installation no org connected.
    let mut stranger = opened.clone();
    stranger["installation"]["id"] = json!(5);
    let (status, body) = app_webhook(&app, WEBHOOK, "pull_request", stranger).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["ignored"].as_str().unwrap().contains("no org"));

    // Installation events keep the record.
    let (status, body) = app_webhook(
        &app,
        WEBHOOK,
        "installation_repositories",
        json!({
            "action": "added", "installation": { "id": INSTALLATION },
            "repository_selection": "selected",
            "repositories_added": [{ "full_name": "example/docs" }],
            "repositories_removed": [{ "full_name": "example/web" }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, g) = app.get("/orgs/AC/github", &p.staff).await;
    assert_eq!(
        g["installations"][0]["repositories"],
        json!(["example/api", "example/docs"])
    );
    app_webhook(
        &app,
        WEBHOOK,
        "installation",
        json!({ "action": "suspend", "installation": { "id": INSTALLATION } }),
    )
    .await;
    let (_, g) = app.get("/orgs/AC/github", &p.staff).await;
    assert!(g["installations"][0]["suspended_at"].is_string());
    let (status, _) = app_webhook(
        &app,
        WEBHOOK,
        "installation",
        json!({ "action": "deleted", "installation": { "id": INSTALLATION } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, g) = app.get("/orgs/AC/github", &p.staff).await;
    assert_eq!(g["installations"], json!([]));
    // The org's own webhook still works.
    let (bytes, signature) = signed(&p.webhook_secret, &json!({ "zen": "hi" }));
    let (status, _) = app
        .post_raw(
            "/forge/github/AC",
            &[
                ("x-github-event", "ping".to_owned()),
                ("x-hub-signature-256", signature),
            ],
            bytes,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
}

const PR: &str = "https://github.com/example/api/pull/5";

fn pr() -> Link {
    Link {
        kind: LinkKind::PullRequest,
        url: PR.parse().unwrap(),
        title: None,
    }
}

/// A check's lease carries a token that reads GitHub Actions, a review's one that
/// writes pull requests: each for its job's repositories only, never stored.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_check_and_a_review_lease_carry_tokens_scoped_to_their_work(pool: PgPool) {
    let github = GitHub::start().await;
    let app = board(pool, &github, false).await;
    let p = org(&app).await;
    repositories(&app, &p, &["api"]).await;
    installed(&app).await;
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
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    // A build lease carries no token: builds keep the runner's own git credentials.
    let (status, build) = app.post("/runner/lease", &pusher, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{build}");
    assert_eq!(build["job"]["station"]["kind"], "build");
    assert!(build.get("github_tokens").is_none(), "{build}");
    let leased = common::Leased {
        job: serde_json::from_value(build["job"].clone()).unwrap(),
        token: build["job_token"].as_str().unwrap().to_owned(),
    };
    let mut built = artifact(
        &leased.job,
        Verdict::Pass,
        "## Changes\nDone.\n\n## Tests\n3 passed",
    );
    built.links.push(pr());
    let (status, body) = submit(&app, &leased, &built).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "review" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    Mock::given(method("POST"))
        .and(path(format!(
            "/app/installations/{INSTALLATION}/access_tokens"
        )))
        .and(github.signed_by_app())
        .and(body_partial_json(json!({
            "repositories": ["api"], "permissions": { "actions": "read" },
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "token": "ghs_check",
            "expires_at": (Utc::now() + Duration::hours(1)).to_rfc3339(),
        })))
        .expect(1)
        .mount(&github.server)
        .await;
    let (status, check) = app.post("/runner/lease", &pusher, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{check}");
    assert_eq!(check["job"]["station"]["kind"], "check");
    assert_eq!(
        check["github_tokens"],
        json!({ "example/api": "ghs_check" })
    );
    assert!(
        !check["job"].to_string().contains("ghs_check"),
        "the token is not part of the job document"
    );
    let check = common::Leased {
        job: serde_json::from_value(check["job"].clone()).unwrap(),
        token: check["job_token"].as_str().unwrap().to_owned(),
    };
    assert_eq!(check.job.station.kind, StationKind::Check);
    let mut checked = artifact(
        &check.job,
        Verdict::Pass,
        "## Gates\ncargo test: 3 passed\n\n## Diff summary\nOne file.",
    );
    checked.links.push(pr());
    let (status, body) = submit(&app, &check, &checked).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    Mock::given(method("POST"))
        .and(path(format!(
            "/app/installations/{INSTALLATION}/access_tokens"
        )))
        .and(github.signed_by_app())
        .and(body_partial_json(json!({
            "repositories": ["api"], "permissions": { "pull_requests": "write" },
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "token": "ghs_review",
            "expires_at": (Utc::now() + Duration::hours(1)).to_rfc3339(),
        })))
        .expect(1)
        .mount(&github.server)
        .await;
    let (status, review) = app.post("/runner/lease", &p.runner, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{review}");
    assert_eq!(review["job"]["station"]["kind"], "review");
    assert_eq!(
        review["github_tokens"],
        json!({ "example/api": "ghs_review" })
    );
    assert!(
        !review["job"].to_string().contains("ghs_review"),
        "the token is not part of the job document"
    );
    let stored: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM jobs WHERE payload::text LIKE '%ghs_review%' \
            OR payload::text LIKE '%ghs_check%'",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert_eq!(stored, 0, "never stored");
}
