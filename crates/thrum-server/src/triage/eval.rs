//! The related-items search scored on the org's own marks: the golden set staff
//! and the board keep in `related_marks`. A change of model, floor or search may not score
//! worse; this is how anyone checks.
//!
//! - **A pair's verdict** is staff's mark when there is one, else `related` when any source
//!   says so, else `not_related`.
//! - **Judged items** are the items with at least one marked pair.
//! - For each search, over the judged items: how many of the items it gives were judged at all,
//!   how many of those are related ("right among those given"), how many of the related pairs it
//!   finds ("found"), and of the judged items with no related pair, how many it leaves empty.
//!   A pair nobody judged never counts against a search.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::db;
use crate::error::{AppError, AppResult};
use crate::triage::related::{self, MarkSource, MarkVerdict};

/// The most marks one import takes.
pub const MAX_IMPORT: usize = 5_000;

/// One mark to import: `item` and `related` are keys of the org.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportMark {
    pub item: String,
    pub related: String,
    pub verdict: MarkVerdict,
}

/// What an import did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Imported {
    pub imported: usize,
    /// Keys that name no item of the org, each once.
    pub unknown: Vec<String>,
}

/// Keep `marks` as `import` marks of `org_id`, by `by_user`; an earlier import of a pair is
/// replaced. A key of no item of the org is skipped and named.
pub async fn import(
    conn: &mut PgConnection,
    org_id: Uuid,
    marks: &[ImportMark],
    by_user: Uuid,
) -> AppResult<Imported> {
    if marks.len() > MAX_IMPORT {
        return Err(AppError::invalid(
            format!("at most {MAX_IMPORT} marks at once"),
            Vec::new(),
        ));
    }
    let keys: Vec<String> = marks
        .iter()
        .flat_map(|m| [m.item.to_uppercase(), m.related.to_uppercase()])
        .collect();
    let ids: HashMap<String, Uuid> = sqlx::query_as::<_, (String, Uuid)>(
        "SELECT key, id FROM items WHERE org_id = $1 AND key = ANY($2)",
    )
    .bind(org_id)
    .bind(&keys)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .collect();
    let mut unknown = Vec::new();
    let mut imported = 0;
    for m in marks {
        let (item, rel) = (m.item.to_uppercase(), m.related.to_uppercase());
        match (ids.get(&item), ids.get(&rel)) {
            (Some(&a), Some(&b)) if a != b => {
                related::mark(
                    conn,
                    org_id,
                    a,
                    b,
                    Some(m.verdict),
                    MarkSource::Import,
                    Some(by_user),
                )
                .await?;
                imported += 1;
            }
            (a, b) => {
                for (key, found) in [(item, a), (rel, b)] {
                    if found.is_none() && !unknown.contains(&key) {
                        unknown.push(key);
                    }
                }
            }
        }
    }
    Ok(Imported { imported, unknown })
}

/// One search's score on the org's marks.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Score {
    /// `words` (full-text only) or `meaning` (as built: by meaning above `floor` once an item has
    /// a vector, by words before).
    pub search: &'static str,
    pub floor: Option<f64>,
    /// Whether items sharing an identifier ranked first.
    pub identifiers_first: bool,
    /// Items given, over every judged item.
    pub given: u32,
    /// Of those, the ones whose pair was judged, and the related ones among them.
    pub judged_given: u32,
    pub right: u32,
    /// `right / judged_given`; `None` when nothing judged was given.
    pub right_among_given: Option<f64>,
    /// All related pairs; `right` of them were found.
    pub related_pairs: u32,
    pub found_share: Option<f64>,
    /// Judged items with no related pair, and how many of them it left empty.
    pub none_related: u32,
    pub left_empty: u32,
}

impl Score {
    /// The balance of right among those given and found (their harmonic mean), what a tuning
    /// ranks settings by; `None` when either is unknown or both are 0.
    pub fn f1(&self) -> Option<f64> {
        let (p, r) = (self.right_among_given?, self.found_share?);
        (p + r > 0.0).then_some(2.0 * p * r / (p + r))
    }
}

/// The scores of every search on the org's marks.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Eval {
    pub judged_items: u32,
    pub related_pairs: u32,
    pub not_related_pairs: u32,
    pub scores: Vec<Score>,
}

/// The words search and the search as built at each of `floors`, identifiers first: what
/// `GET /orgs/{key}/related/eval` scores.
pub fn searches(floors: &[f64]) -> Vec<(Option<f64>, bool)> {
    std::iter::once((None, true))
        .chain(floors.iter().map(|f| (Some(*f), true)))
        .collect()
}

/// Score each of `searches` on `org_id`'s marks: a floor (`None` = words only) and whether
/// items sharing an identifier rank first.
pub async fn run(
    conn: &mut PgConnection,
    org_id: Uuid,
    searches: &[(Option<f64>, bool)],
) -> AppResult<Eval> {
    let rows: Vec<(Uuid, Uuid, String, String)> = sqlx::query_as(
        "SELECT item_id, related_id, verdict, source FROM related_marks WHERE org_id = $1",
    )
    .bind(org_id)
    .fetch_all(&mut *conn)
    .await?;
    let truth = verdicts(&rows);
    let mut items: BTreeMap<Uuid, (HashSet<Uuid>, HashSet<Uuid>)> = BTreeMap::new();
    for ((item, rel), verdict) in &truth {
        let (yes, no) = items.entry(*item).or_default();
        match verdict {
            MarkVerdict::Related => yes.insert(*rel),
            MarkVerdict::NotRelated => no.insert(*rel),
        };
    }
    let mut scores: Vec<Score> = searches
        .iter()
        .map(|(floor, identifiers_first)| Score {
            search: if floor.is_some() { "meaning" } else { "words" },
            floor: *floor,
            identifiers_first: *identifiers_first,
            given: 0,
            judged_given: 0,
            right: 0,
            right_among_given: None,
            related_pairs: 0,
            found_share: None,
            none_related: 0,
            left_empty: 0,
        })
        .collect();
    for (item_id, (yes, no)) in &items {
        let item = db::item_by_id(conn, *item_id, false).await?;
        for ((floor, identifiers), score) in searches.iter().zip(scores.iter_mut()) {
            let given: Vec<Uuid> = related::best(conn, &item, *floor, false, *identifiers)
                .await?
                .into_iter()
                .map(|f| f.id)
                .collect();
            tally(score, &given, yes, no);
        }
    }
    for s in &mut scores {
        s.right_among_given = ratio(s.right, s.judged_given);
        s.found_share = ratio(s.right, s.related_pairs);
    }
    let related_pairs = truth
        .values()
        .filter(|v| **v == MarkVerdict::Related)
        .count();
    Ok(Eval {
        judged_items: u32::try_from(items.len()).unwrap_or(u32::MAX),
        related_pairs: u32::try_from(related_pairs).unwrap_or(u32::MAX),
        not_related_pairs: u32::try_from(truth.len() - related_pairs).unwrap_or(u32::MAX),
        scores,
    })
}

/// Each pair's verdict: staff's mark when there is one, else related when any source says so.
fn verdicts(rows: &[(Uuid, Uuid, String, String)]) -> HashMap<(Uuid, Uuid), MarkVerdict> {
    let mut by_pair: HashMap<(Uuid, Uuid), (Option<MarkVerdict>, bool)> = HashMap::new();
    for (item, rel, verdict, source) in rows {
        let related = verdict == MarkVerdict::Related.as_str();
        let entry = by_pair.entry((*item, *rel)).or_default();
        if source == MarkSource::Staff.as_str() {
            entry.0 = Some(if related {
                MarkVerdict::Related
            } else {
                MarkVerdict::NotRelated
            });
        }
        entry.1 |= related;
    }
    by_pair
        .into_iter()
        .map(|(pair, (staff, any))| {
            let v = staff.unwrap_or(if any {
                MarkVerdict::Related
            } else {
                MarkVerdict::NotRelated
            });
            (pair, v)
        })
        .collect()
}

fn tally(score: &mut Score, given: &[Uuid], yes: &HashSet<Uuid>, no: &HashSet<Uuid>) {
    let count = |f: &dyn Fn(&Uuid) -> bool| {
        u32::try_from(given.iter().filter(|id| f(id)).count()).unwrap_or(0)
    };
    score.given += u32::try_from(given.len()).unwrap_or(0);
    score.judged_given += count(&|id| yes.contains(id) || no.contains(id));
    let right = count(&|id| yes.contains(id));
    score.right += right;
    score.related_pairs += u32::try_from(yes.len()).unwrap_or(0);
    if yes.is_empty() {
        score.none_related += 1;
        if given.is_empty() {
            score.left_empty += 1;
        }
    }
}

fn ratio(a: u32, b: u32) -> Option<f64> {
    (b > 0).then(|| f64::from(a) / f64::from(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    #[test]
    fn staff_mark_wins_then_any_related() {
        let rows = vec![
            (id(1), id(2), "related".to_owned(), "import".to_owned()),
            (id(1), id(2), "not_related".to_owned(), "staff".to_owned()),
            (id(1), id(3), "not_related".to_owned(), "import".to_owned()),
            (id(1), id(3), "related".to_owned(), "cited".to_owned()),
            (id(1), id(4), "not_related".to_owned(), "import".to_owned()),
        ];
        let v = verdicts(&rows);
        assert_eq!(v[&(id(1), id(2))], MarkVerdict::NotRelated);
        assert_eq!(v[&(id(1), id(3))], MarkVerdict::Related);
        assert_eq!(v[&(id(1), id(4))], MarkVerdict::NotRelated);
    }

    #[test]
    fn unjudged_items_given_never_count_against_a_search() {
        let mut s = Score {
            search: "meaning",
            floor: Some(0.7),
            identifiers_first: true,
            given: 0,
            judged_given: 0,
            right: 0,
            right_among_given: None,
            related_pairs: 0,
            found_share: None,
            none_related: 0,
            left_empty: 0,
        };
        let yes = HashSet::from([id(2), id(3)]);
        let no = HashSet::from([id(4)]);
        // 2 right, 4 wrong, 9 never judged; 3 missed.
        tally(&mut s, &[id(2), id(4), id(9)], &yes, &no);
        // An item with nothing related, left empty.
        tally(&mut s, &[], &HashSet::new(), &HashSet::from([id(5)]));
        assert_eq!((s.given, s.judged_given, s.right), (3, 2, 1));
        assert_eq!((s.right, s.related_pairs), (1, 2));
        assert_eq!((s.none_related, s.left_empty), (1, 1));
        assert_eq!(ratio(s.right, s.judged_given), Some(0.5));
        s.right_among_given = ratio(s.right, s.judged_given);
        s.found_share = ratio(s.right, s.related_pairs);
        assert_eq!(s.f1(), Some(0.5));
        s.found_share = Some(0.0);
        s.right_among_given = Some(0.0);
        assert_eq!(s.f1(), None);
    }
}
