//! A person's search: `GET /orgs/{key}/search` ranks as a station's own search
//! (identifiers, then meaning, else words) over the items the caller may see, so a chat token,
//! which reads as its owner, finds exactly its owner's view and still writes nothing.

mod common;

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode as AxumStatus;
use axum::routing::post;
use common::{TestApp, org, spawn, spawn_with};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_server::triage::embeddings;

/// The stand-in embedding service: printing or a PDF points one way, logging in another, an
/// invoice a third, so meaning is known without a model. It counts its calls and can fail.
#[derive(Clone, Default)]
struct Model {
    calls: Arc<Mutex<usize>>,
    failing: Arc<Mutex<bool>>,
}

fn vector_of(text: &str) -> Vec<f32> {
    let t = text.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    let on = |words: &[&str]| if has(words) { 1.0 } else { 0.0 };
    vec![
        on(&["print", "pdf", "download"]),
        on(&["login", "slow"]),
        0.05,
        on(&["invoice"]),
    ]
}

async fn answer(State(model): State<Model>, Json(body): Json<Value>) -> (AxumStatus, Json<Value>) {
    *model.calls.lock().unwrap() += 1;
    if *model.failing.lock().unwrap() {
        return (AxumStatus::INTERNAL_SERVER_ERROR, Json(json!({})));
    }
    let data: Vec<Value> = body["input"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, t)| json!({ "index": i, "embedding": vector_of(t.as_str().unwrap()) }))
        .collect();
    (AxumStatus::OK, Json(json!({ "data": data })))
}

async fn spawn_embedded(pool: PgPool) -> (TestApp, Model) {
    let model = Model::default();
    let service = axum::Router::new()
        .route("/v1/embeddings", post(answer))
        .with_state(model.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1/embeddings", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    let app = spawn_with(pool, |c| {
        c.vars.insert(embeddings::URL_NAME.to_owned(), url);
        c.vars
            .insert(embeddings::MODEL_NAME.to_owned(), "stand-in-en".to_owned());
    })
    .await;
    (app, model)
}

async fn file_as(app: &TestApp, token: &str, title: &str, body: &str) -> String {
    let (status, item) = app
        .post(
            "/orgs/SB/items",
            token,
            json!({ "title": title, "body": body, "kind": "bug" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    item["key"].as_str().unwrap().to_owned()
}

/// Embed until nothing is left (the filing spawns may still be running).
async fn embed_all(app: &TestApp) {
    for _ in 0..10 {
        if embeddings::refresh(&app.state).await.unwrap() == 0 {
            return;
        }
    }
    panic!("items kept going stale");
}

async fn search(app: &TestApp, token: &str, query: &str) -> Value {
    let (status, found) = app.get(&format!("/orgs/SB/search?{query}"), token).await;
    assert_eq!(status, StatusCode::OK, "{query}: {found}");
    found
}

fn keys(found: &Value) -> Vec<String> {
    found
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["item"]["key"].as_str().unwrap().to_owned())
        .collect()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_reporter_never_finds_what_they_may_not_see_even_by_its_meaning(pool: PgPool) {
    let (app, model) = spawn_embedded(pool).await;
    let p = org(&app).await;
    let internal = file_as(&app, &p.staff, "Print does nothing", "No window opens.").await;
    let globex = file_as(&app, &p.other_reporter, "Download fails", "Nothing saved.").await;
    let own = file_as(&app, &p.reporter, "Invoice PDF is blank", "An empty page.").await;
    file_as(&app, &p.reporter, "Login is slow", "Ten seconds.").await;
    embed_all(&app).await;

    // Staff: the two exact matches by meaning first, then Acme's, never the login.
    let calls = *model.calls.lock().unwrap();
    let found = search(&app, &p.staff, "q=cannot%20print%20the%20PDF").await;
    assert_eq!(
        *model.calls.lock().unwrap(),
        calls + 1,
        "the query was embedded"
    );
    let mut best = keys(&found)[..2].to_vec();
    best.sort();
    let mut hidden = vec![internal.clone(), globex.clone()];
    hidden.sort();
    assert_eq!(best, hidden);
    assert_eq!(keys(&found)[2], own);
    assert_eq!(found.as_array().unwrap().len(), 3);
    assert!(found[0]["similarity"].as_f64().unwrap() > 0.99);
    let third = found[2]["similarity"].as_f64().unwrap();
    assert!((0.70..0.75).contains(&third), "{third}");
    assert_eq!(found[2]["item"]["priority"], "normal", "staff's field");

    // The reporter and the tester: only Acme's, though the others are nearer.
    for token in [&p.reporter, &p.tester] {
        let found = search(&app, token, "q=cannot%20print%20the%20PDF").await;
        assert_eq!(keys(&found), [own.as_str()]);
        assert!(found[0]["similarity"].as_f64().unwrap() >= 0.70);
        assert!(found[0]["item"]["priority"].is_null(), "staff's only");
        assert_eq!(found[0]["item"]["labels"], json!([]));
        // The scope is in the query, not a filter after it: the hidden nearer items take no
        // place of a reporter's `limit`.
        let found = search(&app, token, "q=cannot%20print%20the%20PDF&limit=1").await;
        assert_eq!(keys(&found), [own.as_str()]);
    }
    // Globex's reporter: their own only.
    let found = search(&app, &p.other_reporter, "q=cannot%20print%20the%20PDF").await;
    assert_eq!(keys(&found), [globex.as_str()]);
    // By its key, still not: an identifier is searched within the same scope.
    let found = search(&app, &p.reporter, &format!("q={internal}")).await;
    assert_eq!(found, json!([]));
    let found = search(&app, &p.staff, &format!("q={internal}")).await;
    assert_eq!(keys(&found)[0], internal);
    assert!(found[0]["similarity"].is_null(), "found by its key");

    // `limit`.
    let found = search(&app, &p.staff, "q=cannot%20print%20the%20PDF&limit=1").await;
    assert_eq!(found.as_array().unwrap().len(), 1);

    // The embedding call fails: by words, still within the scope.
    *model.failing.lock().unwrap() = true;
    let found = search(&app, &p.reporter, "q=blank%20page").await;
    assert_eq!(keys(&found), [own.as_str()]);
    assert!(found[0]["similarity"].is_null());
    let found = search(&app, &p.reporter, "q=window%20opens").await;
    assert_eq!(found, json!([]), "the internal item's words");
    let found = search(&app, &p.staff, "q=window%20opens").await;
    assert_eq!(keys(&found), [internal.as_str()]);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn without_embeddings_a_search_goes_by_words_and_identifiers(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let own = file_as(
        &app,
        &p.reporter,
        "Invoice totals overflow",
        "Since OPS-645.",
    )
    .await;
    let globex = file_as(
        &app,
        &p.other_reporter,
        "Invoice totals overflow too",
        "OPS-645 here.",
    )
    .await;
    let internal = file_as(&app, &p.staff, "Invoice totals in exports", "").await;
    let found = search(&app, &p.reporter, "q=invoice%20totals").await;
    assert_eq!(keys(&found), [own.as_str()]);
    assert!(found[0]["similarity"].is_null());
    assert_eq!(found[0]["item"]["kind"], "bug");
    let found = search(&app, &p.reporter, "q=OPS-645").await;
    assert_eq!(keys(&found), [own.as_str()]);
    let mut all = keys(&search(&app, &p.staff, "q=invoice%20totals").await);
    all.sort();
    let mut expected = vec![own.clone(), globex.clone(), internal];
    expected.sort();
    assert_eq!(all, expected);
    // OPS-645 names two items: both, for staff.
    let mut named = keys(&search(&app, &p.staff, "q=OPS-645").await);
    named.sort();
    let mut both = vec![own, globex];
    both.sort();
    assert_eq!(named, both);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_search_refuses_every_bad_value_at_once(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    for query in ["", "q=", "q=%20%20"] {
        let (status, body) = app
            .get(&format!("/orgs/SB/search?{query}"), &p.reporter)
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{query}: {body}");
        assert_eq!(body["details"], json!(["q is empty"]));
    }
    let long = "a".repeat(2_001);
    let (status, body) = app
        .get(&format!("/orgs/SB/search?q={long}&limit=21"), &p.reporter)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body["details"],
        json!([
            "q has 2001 characters, more than 2000",
            "limit 21 is not between 1 and 20",
        ])
    );
    let (status, body) = app.get("/orgs/SB/search?q=x&limit=0", &p.staff).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["details"], json!(["limit 0 is not between 1 and 20"]));
    // 2,000 characters are fine.
    let (status, _) = app
        .get(
            &format!("/orgs/SB/search?q={}", "a".repeat(2_000)),
            &p.staff,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    // Not a member: the org is not there.
    let (status, _) = app.get("/orgs/XY/search?q=x", &p.staff).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = app.get("/orgs/SB/search?q=x", "").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_chat_token_searches_as_its_owner_and_still_writes_nothing(pool: PgPool) {
    let (app, _model) = spawn_embedded(pool).await;
    let p = org(&app).await;
    let file: Value =
        serde_json::from_str(include_str!("../../../docs/examples/chat-example.json")).unwrap();
    let (status, body) = app.put("/orgs/SB/chat", &p.staff, file).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let internal = file_as(&app, &p.staff, "Print does nothing", "No window opens.").await;
    let own = file_as(&app, &p.reporter, "Invoice PDF is blank", "An empty page.").await;
    embed_all(&app).await;

    let (status, chat) = app.post("/orgs/SB/chats", &p.reporter, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{chat}");
    let chat = chat["id"].as_str().unwrap().to_owned();
    let (status, body) = app
        .post(
            &format!("/chats/{chat}/messages"),
            &p.reporter,
            json!({ "body": "Is anything filed about printing?" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, leased) = app
        .post("/runner/lease", &p.runner, json!({ "chat": true }))
        .await;
    assert_eq!(status, StatusCode::OK, "{leased}");
    let token = leased["chat_token"]
        .as_str()
        .expect("the chat turn goes before the triages")
        .to_owned();

    // The reporter's view: their own item, never the internal one that matches best.
    let found = search(&app, &token, "q=cannot%20print%20the%20PDF").await;
    assert_eq!(keys(&found), [own.as_str()]);
    assert!(found[0]["item"]["priority"].is_null());
    let found = search(&app, &token, &format!("q={internal}")).await;
    assert_eq!(found, json!([]));
    // Staff's search answers more, so the narrowing is the token's owner, not the route.
    let found = search(&app, &p.staff, "q=cannot%20print%20the%20PDF").await;
    assert_eq!(keys(&found).len(), 2);

    // Read only still: a write is refused before any handler.
    let (status, body) = app
        .call(
            Method::POST,
            "/orgs/SB/items",
            &token,
            Some(json!({ "title": "t", "kind": "bug" })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["message"], "the chat may only propose");
    // Another org: not there.
    let (status, _) = app.get("/orgs/XY/search?q=print", &token).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// The org's chat file sets the question's floor and whether every-word matches follow the
/// ones by meaning ("Search by meaning").
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_chat_file_sets_the_floor_and_the_every_word_matches(pool: PgPool) {
    let (app, _model) = spawn_embedded(pool).await;
    let p = org(&app).await;
    let pdf = file_as(&app, &p.reporter, "Invoice PDF is blank", "An empty page.").await;
    let note = file_as(
        &app,
        &p.reporter,
        "Invoice refund note",
        "Its total is off.",
    )
    .await;
    embed_all(&app).await;
    let set = |floor: f64, every_word: bool| {
        let mut file: Value =
            serde_json::from_str(include_str!("../../../docs/examples/chat-example.json")).unwrap();
        file["search"] = json!({ "min_similarity": floor, "every_word": every_word });
        file
    };

    // Without a chat file the question's floor is 0.40: the PDF item (0.70–0.75) is found.
    let found = search(&app, &p.reporter, "q=cannot%20print%20the%20PDF").await;
    assert_eq!(keys(&found), vec![pdf.clone()]);

    // A floor above it finds nothing by meaning, and no item holds every word.
    let (status, body) = app.put("/orgs/SB/chat", &p.staff, set(0.9, true)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let found = search(&app, &p.reporter, "q=cannot%20print%20the%20PDF").await;
    assert!(keys(&found).is_empty(), "{found}");

    // "refund note" is far from both by meaning; its words find the note, and only it.
    let found = search(&app, &p.reporter, "q=refund%20note").await;
    assert_eq!(keys(&found), vec![note.clone()]);
    assert!(found[0]["similarity"].is_null(), "found by its words");
    // Every word, not any: "refund page" shares one word with each item and finds neither.
    let found = search(&app, &p.reporter, "q=refund%20page").await;
    assert!(keys(&found).is_empty(), "{found}");

    // Off, the words find nothing.
    let (status, _) = app.put("/orgs/SB/chat", &p.staff, set(0.9, false)).await;
    assert_eq!(status, StatusCode::OK);
    let found = search(&app, &p.reporter, "q=refund%20note").await;
    assert!(keys(&found).is_empty(), "{found}");

    // A floor out of range is refused with the file's other problems.
    let (status, refused) = app.put("/orgs/SB/chat", &p.staff, set(0.0, true)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused["details"].as_array().unwrap().contains(&json!(
            "search.min_similarity 0 is not above 0 and at most 1"
        )),
        "{refused}"
    );
}
