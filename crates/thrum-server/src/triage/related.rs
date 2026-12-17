//! Related items: the items of an org most like this one, for precedent
//! and duplicates. By meaning once the item has a vector ([`crate::triage::embeddings`]): the nearest
//! vectors of the same model at or above a similarity floor; otherwise by full-text search over
//! title and body. Both are limited by one predicate, [`SCOPE`]. Outside the item's space
//! ([`across`]) only by meaning, and only for staff.
//!
//! Items that name the same identifier as the item (another item's key, a ticket or invoice
//! number, a pull request: [`identifiers`]) come first, by words or meaning alike: where words
//! still beat meaning.
//!
//! [`similar`] answers the item page's "Similar items" with the similarity of each; [`mark`]
//! keeps what staff and the board say about a pair (`related_marks`): the golden
//! set the search is scored on.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use thrum_lifecycle::{Outcome, State, StationKind, Verdict as StationVerdict};
use thrum_protocol::{Artifact, Excerpt, Job, RelatedItem};
use uuid::Uuid;

use crate::db::{ItemRow, from_text};
use crate::error::{AppError, AppResult};

/// The most related items a job carries.
pub const LIMIT: i64 = 5;

/// The most identifiers of one item searched for.
pub const MAX_IDENTIFIERS: usize = 10;

/// The least similarity of an item outside the item's space that the board asks staff about
/// ([`across`]): near-identical reports only. Rare and right.
pub const ACROSS_MIN_SIMILARITY: f64 = 0.85;

/// The most items outside its space the board asks staff about for one item.
pub const ACROSS_LIMIT: i64 = 2;

/// What an org's related items are found with: the similarity floor and whether
/// items sharing an identifier rank first. The board's own until staff accept a tuning.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Tuned {
    pub min_similarity: f64,
    pub identifiers_first: bool,
    /// Whether staff accepted it from a tuning; false for the board's defaults.
    pub tuned: bool,
}

/// `org_id`'s setting, or the board's (`default_floor`, identifiers first).
pub async fn tuned(conn: &mut PgConnection, org_id: Uuid, default_floor: f64) -> AppResult<Tuned> {
    let row: Option<(f64, bool)> = sqlx::query_as(
        "SELECT min_similarity, identifiers_first FROM related_settings WHERE org_id = $1",
    )
    .bind(org_id)
    .fetch_optional(conn)
    .await?;
    Ok(match row {
        Some((min_similarity, identifiers_first)) => Tuned {
            min_similarity,
            identifiers_first,
            tuned: true,
        },
        None => Tuned {
            min_similarity: default_floor,
            identifiers_first: true,
            tuned: false,
        },
    })
}

/// Words too common to tell items apart.
const COMMON: [&str; 48] = [
    "the", "and", "for", "are", "but", "not", "you", "all", "any", "can", "her", "was", "one",
    "our", "out", "has", "had", "his", "how", "its", "may", "new", "now", "see", "who", "did",
    "get", "this", "that", "with", "from", "have", "they", "will", "your", "when", "what", "there",
    "their", "which", "would", "should", "could", "into", "than", "then", "them", "also",
];

/// The words of `text` worth searching for: letters and digits, three or more, not common,
/// at most 40.
pub fn words(text: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    text.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.chars().count() >= 3 && !COMMON.contains(&w.as_str()))
        .filter(|w| seen.insert(w.clone()))
        .take(40)
        .collect()
}

/// Who a job may learn about, for either search, `$space` being the space rule:
/// `$1` the org, `$2` the item's space (none: internal items only), never the item itself (`$3`),
/// its parent (`$4`) or its own original (`$5`, known already), no part (a part is a
/// row of its item), no epic, and no item closed as a duplicate (its original stands
/// for it). A station talking to a reporter never learns another space's items.
macro_rules! scope {
    ($space:literal) => {
        concat!(
            "i.org_id = $1 AND ",
            $space,
            " AND i.id <> $3 AND i.id IS DISTINCT FROM $4 AND i.id IS DISTINCT FROM $5 \
             AND i.parent_id IS NULL AND i.kind <> 'epic' AND i.duplicate_of_id IS NULL"
        )
    };
}

/// The item's own space.
const SCOPE: &str = scope!("i.space_id IS NOT DISTINCT FROM $2");
/// Every other space, for staff only ([`across`]).
const OTHER_SPACES: &str = scope!("i.space_id IS DISTINCT FROM $2");

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    key: String,
    title: String,
    state: String,
    outcome: Option<String>,
    summary: Option<String>,
}

/// The items of `item`'s space most like it, best first, at most [`LIMIT`].
///
/// With `meaning` (the similarity floor) and a vector for the item, only the nearest vectors
/// of its own model and size at or above the floor: none above it means nothing like it.
/// Otherwise (embeddings off, or the item not embedded yet) by words. The words are not mixed
/// in beside a vector: on AC's items they found the same module for 24 % of the related items
/// against 45 to 51 % by meaning, and fusing them pulled meaning down to 40 %.
pub async fn find(
    conn: &mut PgConnection,
    item: &ItemRow,
    meaning: Option<f64>,
    sections: bool,
) -> AppResult<Vec<RelatedItem>> {
    // The org's own floor and identifier rule; `meaning` is the board's default.
    let t = tuned(
        conn,
        item.org_id,
        meaning.unwrap_or(crate::triage::embeddings::DEFAULT_MIN_SIMILARITY),
    )
    .await?;
    let floor = meaning.map(|_| t.min_similarity);
    let found = best(conn, item, floor, sections, t.identifiers_first).await?;
    Ok(details(conn, &found)
        .await?
        .into_iter()
        .map(|(related, _)| related)
        .collect())
}

/// An item like another, as a station of the item gets it (`GET /items/{key}/related`, staff).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Similar {
    pub key: String,
    pub title: String,
    pub state: State,
    pub outcome: Option<Outcome>,
    /// Cosine similarity of the two vectors; `None` when found by words.
    pub similarity: Option<f64>,
}

/// The items [`find`] gives a job, with their similarity.
pub async fn similar(
    conn: &mut PgConnection,
    item: &ItemRow,
    meaning: f64,
) -> AppResult<Vec<Similar>> {
    let t = tuned(conn, item.org_id, meaning).await?;
    let found = best(
        conn,
        item,
        Some(t.min_similarity),
        false,
        t.identifiers_first,
    )
    .await?;
    Ok(details(conn, &found)
        .await?
        .into_iter()
        .map(|(r, similarity)| Similar {
            key: r.key.to_string(),
            title: r.title,
            state: r.state,
            outcome: r.outcome,
            similarity,
        })
        .collect())
}

/// An item found like another: how alike (`None` by words or an identifier only), and the
/// section of its plan or spec that matched, when one did.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Found {
    pub id: Uuid,
    pub similarity: Option<f64>,
    pub excerpt: Option<Excerpt>,
}

/// The best related items: those naming a shared identifier first, then by meaning above
/// `meaning` when the item has a vector (through its plan and spec sections too when
/// `sections`), else by words.
pub(crate) async fn best(
    conn: &mut PgConnection,
    item: &ItemRow,
    meaning: Option<f64>,
    sections: bool,
    identifiers_first: bool,
) -> AppResult<Vec<Found>> {
    let named = if identifiers_first {
        naming(conn, item).await?
    } else {
        Vec::new()
    };
    let rest = by_words_or_meaning(conn, item, meaning, sections).await?;
    // The same identifier first, with what meaning found of it too.
    let mut best: Vec<Found> = named
        .iter()
        .map(|id| {
            rest.iter().find(|f| f.id == *id).cloned().unwrap_or(Found {
                id: *id,
                similarity: None,
                excerpt: None,
            })
        })
        .collect();
    best.extend(rest.into_iter().filter(|f| !named.contains(&f.id)));
    best.truncate(usize::try_from(LIMIT).unwrap_or(5));
    Ok(best)
}

/// The items of the item's scope that name one of its [`identifiers`] or its own key, or whose
/// key is one of them: most shared identifiers first, then the newest.
async fn naming(conn: &mut PgConnection, item: &ItemRow) -> AppResult<Vec<Uuid>> {
    // And the items that name this one's key: the item itself is outside the scope.
    let mut found = identifiers(&format!("{}\n{}", item.title, item.body), &item.key);
    found.push(item.key.to_uppercase());
    let mut counts: HashMap<Uuid, (usize, i64)> = HashMap::new();
    for id in &found {
        let rows: Vec<(Uuid, i64, String, String)> = sqlx::query_as(&format!(
            "SELECT i.id, i.number, i.key, upper(i.title || E'\\n' || i.body) FROM items i \
             WHERE {SCOPE} AND (i.key = $6 OR strpos(upper(i.title || E'\\n' || i.body), $6) > 0) \
             LIMIT 50"
        ))
        .bind(item.org_id)
        .bind(item.space_id)
        .bind(item.id)
        .bind(item.parent_id)
        .bind(item.duplicate_of_id)
        .bind(id)
        .fetch_all(&mut *conn)
        .await?;
        for (found_id, number, key, text) in rows {
            if key == *id || names_key(&text, id) {
                counts.entry(found_id).or_insert((0, number)).0 += 1;
            }
        }
    }
    let mut ranked: Vec<(Uuid, (usize, i64))> = counts.into_iter().collect();
    ranked.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(b.1.1.cmp(&a.1.1)));
    Ok(ranked.into_iter().map(|(id, _)| id).collect())
}

/// The identifiers `text` names, upper-cased, at most [`MAX_IDENTIFIERS`], never `own` (the
/// item's own key): another item's key (`OPS-645`, `FIN-12`), a code of six characters or
/// more with a digit in it (a ticket `TI123456`, a document `JV2026000001`), or a repository's
/// pull request (`api#351`).
pub fn identifiers(text: &str, own: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for raw in text.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '#')) {
        let token = raw.trim_matches(|c| c == '-' || c == '#');
        let upper = token.to_uppercase();
        let is = is_key(token) || is_code(token) || is_pull_request(token);
        if is && !upper.eq_ignore_ascii_case(own) && !found.contains(&upper) {
            found.push(upper);
            if found.len() == MAX_IDENTIFIERS {
                break;
            }
        }
    }
    found
}

/// `AC-12`: a capital, one to nine capitals or digits, a dash, a number from 1.
fn is_key(token: &str) -> bool {
    let Some((prefix, number)) = token.split_once('-') else {
        return false;
    };
    let mut p = prefix.chars();
    p.next().is_some_and(|c| c.is_ascii_uppercase())
        && (1..=9).contains(&p.clone().count())
        && p.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && !number.starts_with('0')
        && !number.is_empty()
        && number.chars().all(|c| c.is_ascii_digit())
}

/// Six or more letters and digits, with a digit and no dash: `TI123456`, `20261028`.
fn is_code(token: &str) -> bool {
    token.chars().count() >= 6
        && token.chars().all(|c| c.is_ascii_alphanumeric())
        && token.chars().any(|c| c.is_ascii_digit())
}

/// `api#351`: a repository's name, `#`, a number.
fn is_pull_request(token: &str) -> bool {
    token.split_once('#').is_some_and(|(repo, n)| {
        !repo.is_empty()
            && repo.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && !n.is_empty()
            && n.chars().all(|c| c.is_ascii_digit())
    })
}

/// By meaning above `meaning` when the item has a vector, else by words (similarity `None`).
/// With `sections`, an item also matches through the sections of its latest passing plan and
/// spec, by the best of its own vector and theirs, and carries the section that matched.
async fn by_words_or_meaning(
    conn: &mut PgConnection,
    item: &ItemRow,
    meaning: Option<f64>,
    sections: bool,
) -> AppResult<Vec<Found>> {
    let floor = match meaning {
        Some(floor) => embedded(conn, item.id).await?.then_some(floor),
        None => None,
    };
    if let Some(floor) = floor {
        let mut found: Vec<Found> = nearest(conn, item, SCOPE, floor, LIMIT)
            .await?
            .into_iter()
            .map(|(id, s)| Found {
                id,
                similarity: Some(s),
                excerpt: None,
            })
            .collect();
        if sections {
            for (id, s, excerpt) in nearest_sections(conn, item, floor).await? {
                match found.iter_mut().find(|f| f.id == id) {
                    Some(f) => {
                        f.similarity = f.similarity.map(|x| x.max(s));
                        f.excerpt = Some(excerpt);
                    }
                    None => found.push(Found {
                        id,
                        similarity: Some(s),
                        excerpt: Some(excerpt),
                    }),
                }
            }
            found.sort_by(|a, b| {
                b.similarity
                    .unwrap_or(0.0)
                    .total_cmp(&a.similarity.unwrap_or(0.0))
            });
            found.truncate(usize::try_from(LIMIT).unwrap_or(5));
        }
        return Ok(found);
    }
    let terms = words(&format!("{} {}", item.title, item.body));
    if terms.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = sqlx::query_scalar(&format!(
        "SELECT i.id FROM items i, to_tsquery('simple', $6) q \
         WHERE {SCOPE} AND i.search @@ q \
         ORDER BY ts_rank_cd(i.search, q) DESC, i.number DESC LIMIT $7"
    ))
    .bind(item.org_id)
    .bind(item.space_id)
    .bind(item.id)
    .bind(item.parent_id)
    .bind(item.duplicate_of_id)
    .bind(terms.join(" | "))
    .bind(LIMIT)
    .fetch_all(&mut *conn)
    .await?;
    Ok(ids
        .into_iter()
        .map(|id| Found {
            id,
            similarity: None,
            excerpt: None,
        })
        .collect())
}

/// The items of the scope whose plan or spec sections are nearest `item`'s vector, at or
/// above `floor`: each item once, by its best section, best first, at most [`LIMIT`].
async fn nearest_sections(
    conn: &mut PgConnection,
    item: &ItemRow,
    floor: f64,
) -> AppResult<Vec<(Uuid, f64, Excerpt)>> {
    let mut rows: Vec<(Uuid, String, String, f64)> = sqlx::query_as(&format!(
        "SELECT DISTINCT ON (i.id) i.id, c.section, c.excerpt, \
                1 - (c.embedding <=> me.embedding) AS similarity \
         FROM artifact_chunks c JOIN items i ON i.id = c.item_id \
         JOIN item_embeddings me ON me.item_id = $3 AND me.model = c.model \
              AND vector_dims(me.embedding) = vector_dims(c.embedding) \
         WHERE {SCOPE} AND 1 - (c.embedding <=> me.embedding) >= $6 \
         ORDER BY i.id, c.embedding <=> me.embedding"
    ))
    .bind(item.org_id)
    .bind(item.space_id)
    .bind(item.id)
    .bind(item.parent_id)
    .bind(item.duplicate_of_id)
    .bind(floor)
    .fetch_all(&mut *conn)
    .await?;
    rows.sort_by(|a, b| b.3.total_cmp(&a.3));
    rows.truncate(usize::try_from(LIMIT).unwrap_or(5));
    Ok(rows
        .into_iter()
        .map(|(id, section, text, s)| (id, s, Excerpt { section, text }))
        .collect())
}

/// The related items of `found`, in its order, each with its similarity.
async fn details(
    conn: &mut PgConnection,
    found: &[Found],
) -> AppResult<Vec<(RelatedItem, Option<f64>)>> {
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = found.iter().map(|f| f.id).collect();
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT i.id, i.key, i.title, i.state, i.outcome, \
                (SELECT a.payload ->> 'summary' FROM artifacts a WHERE a.item_id = i.id \
                   AND a.station IN ('spec', 'plan', 'close', 'triage') \
                 ORDER BY CASE a.station WHEN 'spec' THEN 0 WHEN 'plan' THEN 1 WHEN 'close' THEN 2 ELSE 3 END, \
                          a.created_at DESC LIMIT 1) AS summary \
         FROM items i WHERE i.id = ANY($1)",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?;
    let mut rows: HashMap<Uuid, Row> = rows.into_iter().map(|r| (r.id, r)).collect();
    found
        .iter()
        .filter_map(|f| rows.remove(&f.id).map(|r| (r, f)))
        .map(|(r, f)| {
            Ok((
                RelatedItem {
                    key: r
                        .key
                        .parse()
                        .map_err(|e| AppError::internal(format!("stored key: {e}")))?,
                    title: r.title,
                    state: from_text::<State>(&r.state)?,
                    outcome: r.outcome.as_deref().map(from_text::<Outcome>).transpose()?,
                    summary: r.summary,
                    excerpt: f.excerpt.clone(),
                },
                f.similarity,
            ))
        })
        .collect()
}

/// Who a search answers for: a scope predicate over `items i` and its five binds (`$1` the
/// org, `$2` the space, `$3` an item, `$4` its parent, `$5` its original), as [`SCOPE`] takes
/// them.
struct Within<'a> {
    sql: &'a str,
    org_id: Uuid,
    space_id: Option<Uuid>,
    item_id: Option<Uuid>,
    parent_id: Option<Uuid>,
    duplicate_of_id: Option<Uuid>,
}

impl Within<'_> {
    /// A station's: `item`'s scope ([`SCOPE`]).
    fn job(item: &ItemRow) -> Within<'static> {
        Within {
            sql: SCOPE,
            org_id: item.org_id,
            space_id: item.space_id,
            item_id: Some(item.id),
            parent_id: item.parent_id,
            duplicate_of_id: item.duplicate_of_id,
        }
    }
}

/// What a person may find: staff (`$2` none) every item of the org, a reporter or
/// tester their space's only, so never an internal one. Parts are rows of their item, as in
/// the item list; epics are not embedded and items closed as a duplicate are stood
/// for by their original, as in a station's scope. `$3` to `$5` are none.
const VISIBLE: &str = "i.org_id = $1 AND ($2::uuid IS NULL OR i.space_id = $2) \
     AND i.id IS DISTINCT FROM $3 AND i.id IS DISTINCT FROM $4 AND i.id IS DISTINCT FROM $5 \
     AND i.parent_id IS NULL AND i.kind <> 'epic' AND i.duplicate_of_id IS NULL";

/// Bind a [`Within`]'s five values, in order.
macro_rules! within {
    ($query:expr, $w:expr) => {
        $query
            .bind($w.org_id)
            .bind($w.space_id)
            .bind($w.item_id)
            .bind($w.parent_id)
            .bind($w.duplicate_of_id)
    };
}

/// What a station searches for itself: the items of `item`'s scope like `text`,
/// best first, at most [`LIMIT`]. Items naming one of the text's identifiers first; then, with
/// `vector` (the text embedded by `model`), the nearest item vectors of that model at or above
/// `floor`; else by the text's words.
pub async fn search(
    conn: &mut PgConnection,
    item: &ItemRow,
    text: &str,
    vector: Option<(&str, &[f32])>,
    floor: f64,
) -> AppResult<Vec<(RelatedItem, Option<f64>)>> {
    let found = search_within(conn, &Within::job(item), text, vector, floor, LIMIT).await?;
    details(conn, &found).await
}

/// What a person searches for, or their chat: the items `access` may see like
/// `text`, ranked as a station's search ([`search`]) with the question's own `floor`, then,
/// with `every_word`, the items holding every word of it, at most `limit`. The ids, each with
/// its similarity (`None` when found by an identifier or by words).
pub async fn search_visible(
    conn: &mut PgConnection,
    access: &crate::db::Access,
    text: &str,
    vector: Option<(&str, &[f32])>,
    floor: f64,
    every_word: bool,
    limit: i64,
) -> AppResult<Vec<(Uuid, Option<f64>)>> {
    let space_id = if access.is_staff() {
        None
    } else {
        // A reporter or tester without a space sees no item (`Access::can_see`).
        let Some(space) = access.space_id else {
            return Ok(Vec::new());
        };
        Some(space)
    };
    search_org(
        conn,
        access.org.id,
        space_id,
        text,
        vector,
        floor,
        every_word,
        limit,
    )
    .await
}

/// [`search_visible`] within org `org_id`: every item but the parts when `space_id` is none
/// (as staff see it; a routine's finding), else that space's.
#[allow(clippy::too_many_arguments)]
pub async fn search_org(
    conn: &mut PgConnection,
    org_id: Uuid,
    space_id: Option<Uuid>,
    text: &str,
    vector: Option<(&str, &[f32])>,
    floor: f64,
    every_word: bool,
    limit: i64,
) -> AppResult<Vec<(Uuid, Option<f64>)>> {
    let within = Within {
        sql: VISIBLE,
        org_id,
        space_id,
        item_id: None,
        parent_id: None,
        duplicate_of_id: None,
    };
    let mut found: Vec<(Uuid, Option<f64>)> =
        search_within(conn, &within, text, vector, floor, limit)
            .await?
            .into_iter()
            .map(|f| (f.id, f.similarity))
            .collect();
    let room = limit - i64::try_from(found.len()).unwrap_or(limit);
    let terms = words(text);
    // By meaning, a one-word question ("hotel") or a name scores below any useful floor; the
    // items holding every word still answer it. Every word, not any: one shared word is noise.
    if every_word && vector.is_some() && room > 0 && !terms.is_empty() {
        let scope = within.sql;
        let more: Vec<Uuid> = within!(
            sqlx::query_scalar::<_, Uuid>(&format!(
                "SELECT i.id FROM items i, to_tsquery('simple', $6) q \
                 WHERE {scope} AND i.search @@ q AND NOT i.id = ANY($7) \
                 ORDER BY ts_rank_cd(i.search, q) DESC, i.number DESC LIMIT $8"
            )),
            within
        )
        .bind(terms.join(" & "))
        .bind(found.iter().map(|(id, _)| *id).collect::<Vec<Uuid>>())
        .bind(room)
        .fetch_all(&mut *conn)
        .await?;
        found.extend(more.into_iter().map(|id| (id, None)));
    }
    Ok(found)
}

/// The items of `within` like `text`, best first, at most `limit`: those naming one of its
/// identifiers first; then by meaning with `vector`, at or above `floor`; else by its words.
async fn search_within(
    conn: &mut PgConnection,
    within: &Within<'_>,
    text: &str,
    vector: Option<(&str, &[f32])>,
    floor: f64,
    limit: i64,
) -> AppResult<Vec<Found>> {
    let scope = within.sql;
    let named = naming_text(conn, within, text).await?;
    let rest: Vec<Found> = match vector {
        Some((model, v)) => within!(
            sqlx::query_as::<_, (Uuid, f64)>(&format!(
                "SELECT i.id, 1 - (e.embedding <=> $6::vector) AS similarity FROM items i \
                 JOIN item_embeddings e ON e.item_id = i.id \
                 WHERE {scope} AND e.model = $7 AND vector_dims(e.embedding) = $8 \
                   AND 1 - (e.embedding <=> $6::vector) >= $9 \
                 ORDER BY e.embedding <=> $6::vector, i.number DESC LIMIT $10"
            )),
            within
        )
        .bind(crate::triage::embeddings::literal(v))
        .bind(model)
        .bind(i32::try_from(v.len()).unwrap_or(i32::MAX))
        .bind(floor)
        .bind(limit)
        .fetch_all(&mut *conn)
        .await?
        .into_iter()
        .map(|(id, s)| Found {
            id,
            similarity: Some(s),
            excerpt: None,
        })
        .collect(),
        None => {
            let terms = words(text);
            if terms.is_empty() {
                Vec::new()
            } else {
                within!(
                    sqlx::query_scalar::<_, Uuid>(&format!(
                        "SELECT i.id FROM items i, to_tsquery('simple', $6) q \
                         WHERE {scope} AND i.search @@ q \
                         ORDER BY ts_rank_cd(i.search, q) DESC, i.number DESC LIMIT $7"
                    )),
                    within
                )
                .bind(terms.join(" | "))
                .bind(limit)
                .fetch_all(&mut *conn)
                .await?
                .into_iter()
                .map(|id| Found {
                    id,
                    similarity: None,
                    excerpt: None,
                })
                .collect()
            }
        }
    };
    let mut found: Vec<Found> = named
        .iter()
        .map(|id| {
            rest.iter().find(|f| f.id == *id).cloned().unwrap_or(Found {
                id: *id,
                similarity: None,
                excerpt: None,
            })
        })
        .collect();
    found.extend(rest.into_iter().filter(|f| !named.contains(&f.id)));
    found.truncate(usize::try_from(limit).unwrap_or(5));
    Ok(found)
}

/// The items of `within` that name one of `text`'s identifiers, or whose key is one.
async fn naming_text(
    conn: &mut PgConnection,
    within: &Within<'_>,
    text: &str,
) -> AppResult<Vec<Uuid>> {
    let scope = within.sql;
    let found = identifiers(text, "");
    let mut ids: Vec<(Uuid, usize, i64)> = Vec::new();
    for id in &found {
        let rows: Vec<(Uuid, i64, String, String)> = within!(
            sqlx::query_as(&format!(
                "SELECT i.id, i.number, i.key, upper(i.title || E'\\n' || i.body) FROM items i \
                 WHERE {scope} AND (i.key = $6 OR strpos(upper(i.title || E'\\n' || i.body), $6) > 0) \
                 LIMIT 50"
            )),
            within
        )
        .bind(id)
        .fetch_all(&mut *conn)
        .await?;
        for (found_id, number, key, body) in rows {
            if key == *id || names_key(&body, id) {
                match ids.iter_mut().find(|(i, _, _)| *i == found_id) {
                    Some(entry) => entry.1 += 1,
                    None => ids.push((found_id, 1, number)),
                }
            }
        }
    }
    ids.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)));
    Ok(ids.into_iter().map(|(id, _, _)| id).collect())
}

/// The item `key` when a station of `item` may read it: the item itself, its
/// parent, or an item of its scope ([`SCOPE`]). `None` otherwise, as if there were none.
pub async fn readable(
    conn: &mut PgConnection,
    item: &ItemRow,
    key: &str,
) -> AppResult<Option<Uuid>> {
    if key.eq_ignore_ascii_case(&item.key) {
        return Ok(Some(item.id));
    }
    Ok(sqlx::query_scalar(&format!(
        "SELECT i.id FROM items i WHERE (({SCOPE}) OR i.id = $4) AND i.key = $6"
    ))
    .bind(item.org_id)
    .bind(item.space_id)
    .bind(item.id)
    .bind(item.parent_id)
    .bind(item.duplicate_of_id)
    .bind(key.to_uppercase())
    .fetch_optional(conn)
    .await?)
}

/// The items most like `item` outside its space, best first, at or above
/// [`ACROSS_MIN_SIMILARITY`]: the internal ones for a space's item, the spaces' ones for an
/// internal item. By meaning only: without a vector, nothing (words were measured too weak to
/// ask staff on). Never for a station: the board asks staff about them.
pub async fn across(conn: &mut PgConnection, item: &ItemRow) -> AppResult<Vec<Across>> {
    if !embedded(conn, item.id).await? {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = nearest(
        conn,
        item,
        OTHER_SPACES,
        ACROSS_MIN_SIMILARITY,
        ACROSS_LIMIT,
    )
    .await?
    .into_iter()
    .map(|(id, _)| id)
    .collect();
    let found: Vec<(Uuid, String, String, Option<String>)> = sqlx::query_as(
        "SELECT i.id, i.key, i.title, s.name FROM items i \
         LEFT JOIN spaces s ON s.id = i.space_id WHERE i.id = ANY($1)",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?;
    let mut found: HashMap<Uuid, Across> = found
        .into_iter()
        .map(|(id, key, title, space)| (id, Across { key, title, space }))
        .collect();
    Ok(ids.iter().filter_map(|id| found.remove(id)).collect())
}

/// An item outside the item's space like it, and its space's name (`None`: internal).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Across {
    pub key: String,
    pub title: String,
    pub space: Option<String>,
}

/// The items a tuning's judge looks at for `item`: the nearest by meaning with no
/// floor, the best by words and those sharing an identifier, each once, in that order. Every
/// setting a tuning scores picks among these.
pub(crate) async fn candidates(
    conn: &mut PgConnection,
    item: &ItemRow,
    nearest_limit: i64,
) -> AppResult<Vec<Uuid>> {
    let mut found: Vec<Uuid> = nearest(conn, item, SCOPE, -1.0, nearest_limit)
        .await?
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let words = by_words_or_meaning(conn, item, None, false).await?;
    let named = naming(conn, item).await?;
    for id in words.into_iter().map(|f| f.id).chain(named) {
        if !found.contains(&id) {
            found.push(id);
        }
    }
    Ok(found)
}

/// Whether `item_id` holds a vector.
async fn embedded(conn: &mut PgConnection, item_id: Uuid) -> AppResult<bool> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM item_embeddings WHERE item_id = $1)")
            .bind(item_id)
            .fetch_one(conn)
            .await?,
    )
}

/// The ids and similarity of the items within `scope` whose vectors (of the item's own model
/// and size) are nearest `item`'s, at or above `floor`, at most `limit`.
async fn nearest(
    conn: &mut PgConnection,
    item: &ItemRow,
    scope: &str,
    floor: f64,
    limit: i64,
) -> AppResult<Vec<(Uuid, f64)>> {
    Ok(sqlx::query_as(&format!(
        "SELECT i.id, 1 - (e.embedding <=> me.embedding) AS similarity FROM items i \
         JOIN item_embeddings e ON e.item_id = i.id \
         JOIN item_embeddings me ON me.item_id = $3 AND me.model = e.model \
              AND vector_dims(me.embedding) = vector_dims(e.embedding) \
         WHERE {scope} AND 1 - (e.embedding <=> me.embedding) >= $6 \
         ORDER BY e.embedding <=> me.embedding, i.number DESC LIMIT $7"
    ))
    .bind(item.org_id)
    .bind(item.space_id)
    .bind(item.id)
    .bind(item.parent_id)
    .bind(item.duplicate_of_id)
    .bind(floor)
    .bind(limit)
    .fetch_all(conn)
    .await?)
}

/// Whether a pair is related, as someone marked it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkVerdict {
    Related,
    NotRelated,
}

impl MarkVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            MarkVerdict::Related => "related",
            MarkVerdict::NotRelated => "not_related",
        }
    }
}

/// Who said so: staff (on the item page in earlier versions), the board from a duplicate or a
/// citation, marks loaded from elsewhere, or the judge of a tuning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkSource {
    Staff,
    Duplicate,
    Cited,
    Import,
    /// A text model, during a tuning.
    Judge,
}

impl MarkSource {
    pub fn as_str(self) -> &'static str {
        match self {
            MarkSource::Staff => "staff",
            MarkSource::Duplicate => "duplicate",
            MarkSource::Cited => "cited",
            MarkSource::Import => "import",
            MarkSource::Judge => "judge",
        }
    }
}

/// Keep `verdict` for the pair (`item_id`, `related_id`) from `source`, replacing that source's
/// earlier mark; `None` removes it.
pub async fn mark(
    conn: &mut PgConnection,
    org_id: Uuid,
    item_id: Uuid,
    related_id: Uuid,
    verdict: Option<MarkVerdict>,
    source: MarkSource,
    by_user: Option<Uuid>,
) -> AppResult<()> {
    match verdict {
        None => {
            sqlx::query(
                "DELETE FROM related_marks WHERE item_id = $1 AND related_id = $2 AND source = $3",
            )
            .bind(item_id)
            .bind(related_id)
            .bind(source.as_str())
            .execute(conn)
            .await?;
        }
        Some(verdict) => {
            sqlx::query(
                "INSERT INTO related_marks (org_id, item_id, related_id, verdict, source, by_user) \
                 VALUES ($1, $2, $3, $4, $5, $6) \
                 ON CONFLICT (item_id, related_id, source) DO UPDATE SET \
                     verdict = EXCLUDED.verdict, by_user = EXCLUDED.by_user, created_at = now()",
            )
            .bind(org_id)
            .bind(item_id)
            .bind(related_id)
            .bind(verdict.as_str())
            .bind(source.as_str())
            .bind(by_user)
            .execute(conn)
            .await?;
        }
    }
    Ok(())
}

/// The related items of `job` that a passing plan or spec names in its body: each a `cited`
/// mark. A station that used a precedent says so.
pub async fn cited(
    conn: &mut PgConnection,
    item: &ItemRow,
    job: &Job,
    artifact: &Artifact,
) -> AppResult<()> {
    if artifact.verdict != StationVerdict::Pass
        || !matches!(artifact.station.kind, StationKind::Plan | StationKind::Spec)
    {
        return Ok(());
    }
    for related in &job.related {
        let key = related.key.to_string();
        if !names_key(&artifact.body, &key) {
            continue;
        }
        let id: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM items WHERE key = $1 AND org_id = $2")
                .bind(&key)
                .bind(item.org_id)
                .fetch_optional(&mut *conn)
                .await?;
        if let Some(id) = id.filter(|id| *id != item.id) {
            mark(
                conn,
                item.org_id,
                item.id,
                id,
                Some(MarkVerdict::Related),
                MarkSource::Cited,
                None,
            )
            .await?;
        }
    }
    Ok(())
}

/// Whether `text` names `key` as a word: `AC-1` in "see AC-1." but not in "AC-12".
fn names_key(text: &str, key: &str) -> bool {
    text.match_indices(key).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let mut after = text[at + key.len()..].chars();
        let next = after.next();
        // `AC-1.2` is a part, another item.
        let part = next == Some('.') && after.next().is_some_and(|c| c.is_ascii_digit());
        !before.is_some_and(|c| c.is_alphanumeric() || c == '-')
            && !next.is_some_and(char::is_alphanumeric)
            && !part
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_worth_searching() {
        assert_eq!(
            words("The profit in XOF: the client's currency, profit again!"),
            ["profit", "xof", "client", "currency", "again"]
        );
        assert!(words("a to of").is_empty());
        assert!(words(&"word ".repeat(100)).len() == 1);
        // tsquery syntax never comes through.
        assert_eq!(words("a|b & !c (d) 'e' xof:*"), ["xof"]);
    }

    #[test]
    fn identifiers_are_keys_codes_and_pull_requests() {
        assert_eq!(
            identifiers(
                "AC-7: like OPS-645 (see FIN-12, api#351). Ticket TI123456, \
                 invoice JV2026000001, 2026, B2B, ops-645 and OPS-645 again; ac-7 is me.",
                "AC-7"
            ),
            ["OPS-645", "FIN-12", "API#351", "TI123456", "JV2026000001"]
        );
        // Not keys: a lone capital, a number from 0, words with dashes, short codes.
        assert!(identifiers("A-1 AC-0 re-use e-mail X1 v1.2.3", "AC-1").is_empty());
        let many: String = (1..=20).map(|n| format!("OPS-{n} ")).collect();
        assert_eq!(identifiers(&many, "AC-1").len(), MAX_IDENTIFIERS);
    }

    #[test]
    fn a_key_is_named_as_a_word() {
        assert!(names_key("Plan on top of AC-1, as before.", "AC-1"));
        assert!(names_key("(AC-1)", "AC-1"));
        assert!(!names_key("See AC-12.", "AC-1"));
        assert!(!names_key("XAC-1", "AC-1"));
        // A part's key is another item.
        assert!(!names_key("AC-1.2 stacks on it", "AC-1"));
        assert!(names_key("Ends with AC-1.", "AC-1"));
    }

    #[test]
    fn the_two_scopes_differ_only_in_the_space() {
        assert_eq!(
            SCOPE.replace("IS NOT DISTINCT FROM $2", "IS DISTINCT FROM $2"),
            OTHER_SPACES
        );
    }
}
