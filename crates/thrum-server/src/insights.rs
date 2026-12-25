//! Insights: how an org's work is going. Features, bugs and tasks in and out, the pull
//! requests and commits of its repositories (read from GitHub by [`crate::integrations::history`]), what is
//! open and where it waits, how long items take, and how the stations do. Staff only; the items
//! optionally for one space, the repositories always whole.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use sqlx::PgConnection;
use thrum_lifecycle::{State, StationKind};
use uuid::Uuid;

use crate::board::views::{self, Waiting};
use crate::db::{self, Access, ItemRow, from_text};
use crate::error::AppResult;

#[derive(Debug, Serialize)]
pub struct Insights {
    pub days: i64,
    /// Open items per column, in board order.
    pub open: Vec<ColumnCount>,
    /// What the open items wait for, when nothing works on them.
    pub waiting: WaitingCounts,
    /// Items being worked on by a station now.
    pub working: i64,
    /// Filed and closed per week, oldest first, over the last eight weeks.
    pub weeks: Vec<Week>,
    /// Features, bugs and tasks: open now, filed and done within the window.
    pub kinds: Vec<KindCount>,
    /// Filing to done, for items done within the window: median and 90th percentile, hours.
    pub cycle_hours: Spread,
    /// Time items spent in each column, for stays that ended within the window, hours.
    pub column_hours: Vec<ColumnSpread>,
    pub stations: Vec<StationStats>,
    pub pull_requests: PullRequests,
    pub commits: Commits,
    pub reviews: Reviews,
}

/// How noisy the reviews are: findings of reviews in the window by effective
/// outcome. Open and unknown findings are counted but in no rate.
#[derive(Debug, Serialize)]
pub struct Reviews {
    /// Review runs, not `error`, in the window.
    pub runs: i64,
    pub first_round: FirstRound,
    pub by_severity: Vec<SeverityFindings>,
    pub outcomes: Outcomes,
    /// wrong ÷ (fixed + ignored + wrong + dropped).
    pub wrong_rate: Option<f64>,
    /// fixed ÷ (fixed + ignored): a dropped finding was never chosen to stay.
    pub fixed_share: Option<f64>,
}

/// Items and parts whose first non-error review ran in the window, and those it passed.
#[derive(Debug, Serialize)]
pub struct FirstRound {
    pub items: i64,
    pub passed: i64,
}

#[derive(Debug, Default, Serialize, sqlx::FromRow)]
pub struct Outcomes {
    pub fixed: i64,
    pub ignored: i64,
    pub wrong: i64,
    pub dropped: i64,
    pub open: i64,
    pub unknown: i64,
}

#[derive(sqlx::FromRow)]
struct SeverityRow {
    severity: String,
    findings: i64,
    #[sqlx(flatten)]
    outcomes: Outcomes,
}

#[derive(Debug, Serialize)]
pub struct SeverityFindings {
    pub severity: String,
    pub findings: i64,
    pub per_review: Option<f64>,
    #[serde(flatten)]
    pub outcomes: Outcomes,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct KindCount {
    pub kind: String,
    pub open: i64,
    pub filed: i64,
    pub done: i64,
}

/// The repositories' pull requests; repository-wide.
#[derive(Debug, Serialize)]
pub struct PullRequests {
    /// When the repositories were last read; `None` when never (no GitHub token).
    pub synced_at: Option<DateTime<Utc>>,
    pub open: i64,
    pub draft: i64,
    /// Opened and merged within the window.
    pub opened: i64,
    pub merged: i64,
    /// Opening to merge, hours, for pull requests merged within the window.
    pub merge_hours: Spread,
    /// Merged within the window and linked to an item of the board.
    pub from_board: i64,
    pub additions: i64,
    pub deletions: i64,
    pub weeks: Vec<PullWeek>,
    pub repositories: Vec<PullRepo>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct PullWeek {
    pub starts: DateTime<Utc>,
    pub opened: i64,
    pub merged: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct PullRepo {
    pub repository: String,
    pub open: i64,
    pub opened: i64,
    pub merged: i64,
}

/// The commits on the repositories' default branches; repository-wide.
#[derive(Debug, Serialize)]
pub struct Commits {
    pub synced_at: Option<DateTime<Utc>>,
    /// Within the window: every commit, the merges among them, and those co-written by Claude.
    pub total: i64,
    pub merges: i64,
    pub ai: i64,
    /// By Conventional Commit type, most first; `other` for the rest; merges left out.
    pub kinds: Vec<CommitKind>,
    pub weeks: Vec<CommitWeek>,
    pub repositories: Vec<CommitRepo>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct CommitKind {
    pub kind: String,
    pub count: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct CommitWeek {
    pub starts: DateTime<Utc>,
    pub count: i64,
    pub feat: i64,
    pub fix: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct CommitRepo {
    pub repository: String,
    pub count: i64,
}

#[derive(Debug, Serialize)]
pub struct ColumnCount {
    pub column: State,
    pub items: i64,
}

#[derive(Debug, Default, Serialize)]
pub struct WaitingCounts {
    pub reporter: i64,
    pub approval: i64,
    pub held: i64,
    pub blocked: i64,
    pub tester: i64,
    /// Items in Review whose check and review passed: staff merge them.
    pub merge: i64,
}

#[derive(Debug, Serialize)]
pub struct Week {
    pub starts: DateTime<Utc>,
    pub filed: i64,
    pub done: i64,
    pub wont_do: i64,
}

#[derive(Debug, Default, Serialize)]
pub struct Spread {
    pub count: usize,
    pub median: Option<f64>,
    pub p90: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct ColumnSpread {
    pub column: State,
    #[serde(flatten)]
    pub spread: Spread,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct StationStats {
    pub station: String,
    pub runs: i64,
    pub pass: i64,
    pub fail: i64,
    pub needs_human: i64,
    pub error: i64,
    /// Sent back by staff with feedback.
    pub sent_back: i64,
    /// Median length of a run, seconds.
    pub median_seconds: Option<f64>,
    pub active_lessons: i64,
}

/// The column a state named in the timeline stands for: the seven columns, and the names
/// written by an earlier version.
pub fn column_of(name: &str) -> Option<State> {
    if let Ok(state) = from_text::<State>(name) {
        return Some(state);
    }
    Some(match name {
        "submitted" | "needs_info" | "validated" => State::Plan,
        "accepted" => State::Spec,
        "specified" | "in_progress" | "failed" => State::Build,
        "in_review" => State::Review,
        "on_stage" => State::Test,
        "verified" => State::Ship,
        "released" | "closed" => State::Close,
        _ => return None,
    })
}

fn spread(mut values: Vec<f64>) -> Spread {
    if values.is_empty() {
        return Spread::default();
    }
    values.sort_by(f64::total_cmp);
    let at = |q: f64| {
        let i = ((values.len() - 1) as f64 * q).round() as usize;
        (values[i] * 10.0).round() / 10.0
    };
    Spread {
        count: values.len(),
        median: Some(at(0.5)),
        p90: Some(at(0.9)),
    }
}

/// Every stay of an item in a column: the column, when it began and when it ended (`None` while
/// it is still there), from its `filed` and `moved` events in order.
pub fn stays(
    entries: &[(DateTime<Utc>, State)],
) -> Vec<(State, DateTime<Utc>, Option<DateTime<Utc>>)> {
    entries
        .iter()
        .enumerate()
        .map(|(i, (at, column))| (*column, *at, entries.get(i + 1).map(|(next, _)| *next)))
        .collect()
}

#[derive(sqlx::FromRow)]
struct EntryRow {
    item_id: Uuid,
    created_at: DateTime<Utc>,
    kind: String,
    state: Option<String>,
}

pub async fn compute(
    conn: &mut PgConnection,
    access: &Access,
    days: i64,
    space: Option<Uuid>,
    project: Option<Uuid>,
) -> AppResult<Insights> {
    let org = &access.org;
    let since = Utc::now() - Duration::days(days);

    // Open items: by column, and what each waits for. Parts are rows of their item, not
    // cards: an item whose parts work is working.
    let sql = format!(
        "SELECT {} FROM items WHERE org_id = $1 AND state <> 'close' AND parent_id IS NULL \
         AND kind <> 'epic' \
         AND ($2::uuid IS NULL OR space_id = $2) AND ($3::uuid IS NULL OR project_id = $3)",
        db::ITEM_COLUMNS
    );
    let open_items: Vec<ItemRow> = sqlx::query_as(&sql)
        .bind(org.id)
        .bind(space)
        .bind(project)
        .fetch_all(&mut *conn)
        .await?;
    let mut by_column: BTreeMap<State, i64> = BTreeMap::new();
    let mut waiting = WaitingCounts::default();
    let mut working = 0;
    for item in &open_items {
        *by_column.entry(item.column()?).or_default() += 1;
        let summary = views::summary(conn, access, item).await?;
        if !summary.jobs.is_empty() || summary.parts.iter().any(|p| p.working) {
            working += 1;
        }
        match summary.waiting.map(|w| w.what) {
            Some(Waiting::Reporter) => waiting.reporter += 1,
            Some(Waiting::Approval { .. }) => waiting.approval += 1,
            Some(Waiting::Held { .. }) => waiting.held += 1,
            Some(Waiting::Blocked) => waiting.blocked += 1,
            Some(Waiting::Tester) => waiting.tester += 1,
            Some(Waiting::Merge { .. }) => waiting.merge += 1,
            None => {}
        }
    }
    let open = State::ALL
        .into_iter()
        .filter(|s| !s.is_terminal())
        .map(|column| ColumnCount {
            column,
            items: by_column.get(&column).copied().unwrap_or(0),
        })
        .collect();

    // Filed and closed per week, eight weeks.
    let weeks: Vec<(DateTime<Utc>, i64, i64, i64)> = sqlx::query_as(
        "WITH w AS (SELECT generate_series(date_trunc('week', now()) - interval '7 weeks', \
                                           date_trunc('week', now()), interval '1 week') AS starts) \
         SELECT w.starts, \
           (SELECT count(*) FROM events e JOIN items i ON i.id = e.item_id \
             WHERE i.org_id = $1 AND ($2::uuid IS NULL OR i.space_id = $2) AND ($3::uuid IS NULL OR i.project_id = $3) \
               AND e.kind = 'filed' AND e.data ->> 'part_of' IS NULL AND i.kind <> 'epic' \
               AND e.created_at >= w.starts AND e.created_at < w.starts + interval '1 week'), \
           (SELECT count(*) FROM events e JOIN items i ON i.id = e.item_id \
             WHERE i.org_id = $1 AND ($2::uuid IS NULL OR i.space_id = $2) AND ($3::uuid IS NULL OR i.project_id = $3) AND i.parent_id IS NULL \
               AND e.kind = 'moved' AND e.data ->> 'to' = 'close' AND e.data ->> 'outcome' = 'done' \
               AND e.created_at >= w.starts AND e.created_at < w.starts + interval '1 week'), \
           (SELECT count(*) FROM events e JOIN items i ON i.id = e.item_id \
             WHERE i.org_id = $1 AND ($2::uuid IS NULL OR i.space_id = $2) AND ($3::uuid IS NULL OR i.project_id = $3) AND i.parent_id IS NULL \
               AND e.kind = 'moved' AND e.data ->> 'to' = 'close' AND e.data ->> 'outcome' = 'wont_do' \
               AND e.created_at >= w.starts AND e.created_at < w.starts + interval '1 week') \
         FROM w ORDER BY w.starts",
    )
    .bind(org.id)
    .bind(space)
    .bind(project)
    .fetch_all(&mut *conn)
    .await?;
    let weeks = weeks
        .into_iter()
        .map(|(starts, filed, done, wont_do)| Week {
            starts,
            filed,
            done,
            wont_do,
        })
        .collect();

    // Cycle time and time per column, from each item's entries into columns.
    let rows: Vec<EntryRow> = sqlx::query_as(
        "SELECT e.item_id, e.created_at, e.kind, \
                CASE WHEN e.kind = 'filed' THEN e.data ->> 'state' ELSE e.data ->> 'to' END AS state \
         FROM events e JOIN items i ON i.id = e.item_id \
         WHERE i.org_id = $1 AND ($2::uuid IS NULL OR i.space_id = $2) AND ($3::uuid IS NULL OR i.project_id = $3) \
           AND e.kind IN ('filed', 'moved') AND i.kind <> 'epic' ORDER BY e.item_id, e.id",
    )
    .bind(org.id)
    .bind(space)
    .bind(project)
    .fetch_all(&mut *conn)
    .await?;
    let mut entries: BTreeMap<Uuid, Vec<(DateTime<Utc>, State)>> = BTreeMap::new();
    let mut filed: BTreeMap<Uuid, DateTime<Utc>> = BTreeMap::new();
    for r in rows {
        if r.kind == "filed" {
            filed.entry(r.item_id).or_insert(r.created_at);
        }
        if let Some(column) = r.state.as_deref().and_then(column_of) {
            entries
                .entry(r.item_id)
                .or_default()
                .push((r.created_at, column));
        }
    }
    let done: Vec<(Uuid, DateTime<Utc>)> = sqlx::query_as(
        "SELECT e.item_id, max(e.created_at) FROM events e JOIN items i ON i.id = e.item_id \
         WHERE i.org_id = $1 AND ($2::uuid IS NULL OR i.space_id = $2) AND ($4::uuid IS NULL OR i.project_id = $4) AND i.parent_id IS NULL \
           AND i.outcome = 'done' AND e.kind = 'moved' AND e.data ->> 'to' = 'close' AND e.created_at >= $3 \
         GROUP BY e.item_id",
    )
    .bind(org.id)
    .bind(space)
    .bind(since)
    .bind(project)
    .fetch_all(&mut *conn)
    .await?;
    let cycle_hours = spread(
        done.iter()
            .filter_map(|(id, at)| {
                filed
                    .get(id)
                    .map(|f| (*at - *f).num_minutes() as f64 / 60.0)
            })
            .collect(),
    );
    let mut per_column: BTreeMap<State, Vec<f64>> = BTreeMap::new();
    for list in entries.values() {
        for (column, began, ended) in stays(list) {
            if let Some(ended) = ended {
                if ended >= since && !column.is_terminal() {
                    per_column
                        .entry(column)
                        .or_default()
                        .push((ended - began).num_minutes() as f64 / 60.0);
                }
            }
        }
    }
    let column_hours = State::ALL
        .into_iter()
        .filter(|s| !s.is_terminal())
        .map(|column| ColumnSpread {
            column,
            spread: spread(per_column.remove(&column).unwrap_or_default()),
        })
        .collect();

    // Stations: what they produced, how often they were sent back, what they cost.
    let mut stations: Vec<StationStats> = sqlx::query_as(
        "WITH a AS ( \
            SELECT a.station, a.verdict, \
                   extract(epoch FROM (a.payload ->> 'finished_at')::timestamptz \
                                      - (a.payload ->> 'started_at')::timestamptz) AS seconds \
            FROM artifacts a JOIN items i ON i.id = a.item_id \
            WHERE a.org_id = $1 AND ($2::uuid IS NULL OR i.space_id = $2) AND ($5::uuid IS NULL OR i.project_id = $5) AND a.created_at >= $3) \
         SELECT k.station, \
           (SELECT count(*) FROM a WHERE a.station = k.station) AS runs, \
           (SELECT count(*) FROM a WHERE a.station = k.station AND a.verdict = 'pass') AS pass, \
           (SELECT count(*) FROM a WHERE a.station = k.station AND a.verdict = 'fail') AS fail, \
           (SELECT count(*) FROM a WHERE a.station = k.station AND a.verdict = 'needs_human') AS needs_human, \
           (SELECT count(*) FROM a WHERE a.station = k.station AND a.verdict = 'error') AS error, \
           (SELECT count(*) FROM events e JOIN items i ON i.id = e.item_id \
             WHERE i.org_id = $1 AND ($2::uuid IS NULL OR i.space_id = $2) AND ($5::uuid IS NULL OR i.project_id = $5) \
               AND e.kind = 'sent_back' AND e.data ->> 'station' = k.station \
               AND e.data ->> 'feedback' IS NOT NULL AND e.created_at >= $3) AS sent_back, \
           (SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY a.seconds) FROM a WHERE a.station = k.station) AS median_seconds, \
           (SELECT count(*) FROM station_lessons l WHERE l.org_id = $1 AND l.station = k.station \
               AND l.status = 'active') AS active_lessons \
         FROM unnest($4::text[]) WITH ORDINALITY AS k(station, n) ORDER BY k.n",
    )
    .bind(org.id)
    .bind(space)
    .bind(since)
    .bind(
        StationKind::ALL
            .iter()
            .map(|k| k.as_str().to_owned())
            .collect::<Vec<_>>(),
    )
    .bind(project)
    .fetch_all(&mut *conn)
    .await?;
    for s in &mut stations {
        s.median_seconds = s.median_seconds.map(f64::round);
    }

    let kinds: Vec<KindCount> = sqlx::query_as(
        "SELECT k.kind, \
           (SELECT count(*) FROM items i WHERE i.org_id = $1 AND ($2::uuid IS NULL OR i.space_id = $2) AND ($4::uuid IS NULL OR i.project_id = $4) \
               AND i.parent_id IS NULL AND i.kind = k.kind AND i.state <> 'close') AS open, \
           (SELECT count(*) FROM items i WHERE i.org_id = $1 AND ($2::uuid IS NULL OR i.space_id = $2) AND ($4::uuid IS NULL OR i.project_id = $4) \
               AND i.parent_id IS NULL AND i.kind = k.kind AND i.created_at >= $3) AS filed, \
           (SELECT count(DISTINCT i.id) FROM items i JOIN events e ON e.item_id = i.id \
             WHERE i.org_id = $1 AND ($2::uuid IS NULL OR i.space_id = $2) AND ($4::uuid IS NULL OR i.project_id = $4) AND i.parent_id IS NULL \
               AND i.kind = k.kind AND i.outcome = 'done' AND e.kind = 'moved' \
               AND e.data ->> 'to' = 'close' AND e.created_at >= $3) AS done \
         FROM unnest(ARRAY['feature', 'bug', 'task']) WITH ORDINALITY AS k(kind, n) ORDER BY k.n",
    )
    .bind(org.id)
    .bind(space)
    .bind(since)
    .bind(project)
    .fetch_all(&mut *conn)
    .await?;
    let pull_requests = pull_requests(conn, org.id, since, project).await?;
    let commits = commits(conn, org.id, since, project).await?;
    let reviews = reviews(conn, org.id, since, space, project).await?;

    Ok(Insights {
        days,
        open,
        waiting,
        working,
        weeks,
        kinds,
        cycle_hours,
        column_hours,
        stations,
        pull_requests,
        commits,
        reviews,
    })
}

fn ratio(part: i64, whole: i64, places: i32) -> Option<f64> {
    (whole > 0).then(|| {
        let scale = 10f64.powi(places);
        (part as f64 / whole as f64 * scale).round() / scale
    })
}

/// The reviews of the org's items (for `space` and `project` when given).
async fn reviews(
    conn: &mut PgConnection,
    org: Uuid,
    since: DateTime<Utc>,
    space: Option<Uuid>,
    project: Option<Uuid>,
) -> AppResult<Reviews> {
    let runs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM artifacts a JOIN items i ON i.id = a.item_id \
         WHERE a.org_id = $1 AND a.station = 'review' AND a.verdict <> 'error' \
           AND a.created_at >= $2 AND ($3::uuid IS NULL OR i.space_id = $3) \
           AND ($4::uuid IS NULL OR i.project_id = $4)",
    )
    .bind(org)
    .bind(since)
    .bind(space)
    .bind(project)
    .fetch_one(&mut *conn)
    .await?;
    let (items, passed): (i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE f.verdict = 'pass') FROM ( \
            SELECT DISTINCT ON (a.item_id) a.verdict, a.created_at \
            FROM artifacts a JOIN items i ON i.id = a.item_id \
            WHERE a.org_id = $1 AND a.station = 'review' AND a.verdict <> 'error' \
              AND ($3::uuid IS NULL OR i.space_id = $3) AND ($4::uuid IS NULL OR i.project_id = $4) \
            ORDER BY a.item_id, a.created_at, a.id) f \
         WHERE f.created_at >= $2",
    )
    .bind(org)
    .bind(since)
    .bind(space)
    .bind(project)
    .fetch_one(&mut *conn)
    .await?;
    let rows: Vec<SeverityRow> = sqlx::query_as(
        "SELECT k.severity, count(r.id) AS findings, \
            count(r.id) FILTER (WHERE r.wrong_at IS NULL AND r.outcome = 'fixed') AS fixed, \
            count(r.id) FILTER (WHERE r.wrong_at IS NULL AND r.outcome = 'ignored') AS ignored, \
            count(r.id) FILTER (WHERE r.wrong_at IS NOT NULL) AS wrong, \
            count(r.id) FILTER (WHERE r.wrong_at IS NULL AND r.outcome = 'dropped') AS dropped, \
            count(r.id) FILTER (WHERE r.wrong_at IS NULL AND r.outcome IS NULL) AS open, \
            count(r.id) FILTER (WHERE r.wrong_at IS NULL AND r.outcome = 'unknown') AS unknown \
         FROM unnest(ARRAY['blocking', 'major', 'minor', 'nit']) WITH ORDINALITY AS k(severity, n) \
         LEFT JOIN (review_findings r JOIN items i ON i.id = r.item_id) \
           ON r.severity = k.severity AND r.org_id = $1 AND r.reviewed_at >= $2 \
          AND ($3::uuid IS NULL OR i.space_id = $3) AND ($4::uuid IS NULL OR i.project_id = $4) \
         GROUP BY k.severity, k.n ORDER BY k.n",
    )
    .bind(org)
    .bind(since)
    .bind(space)
    .bind(project)
    .fetch_all(&mut *conn)
    .await?;
    let mut outcomes = Outcomes::default();
    let by_severity = rows
        .into_iter()
        .map(|row| {
            let o = &row.outcomes;
            outcomes.fixed += o.fixed;
            outcomes.ignored += o.ignored;
            outcomes.wrong += o.wrong;
            outcomes.dropped += o.dropped;
            outcomes.open += o.open;
            outcomes.unknown += o.unknown;
            SeverityFindings {
                severity: row.severity,
                findings: row.findings,
                per_review: ratio(row.findings, runs, 2),
                outcomes: row.outcomes,
            }
        })
        .collect();
    let decided = outcomes.fixed + outcomes.ignored + outcomes.wrong + outcomes.dropped;
    Ok(Reviews {
        runs,
        first_round: FirstRound { items, passed },
        by_severity,
        wrong_rate: ratio(outcomes.wrong, decided, 3),
        fixed_share: ratio(outcomes.fixed, outcomes.fixed + outcomes.ignored, 3),
        outcomes,
    })
}

async fn synced_at(conn: &mut PgConnection, org: Uuid) -> AppResult<Option<DateTime<Utc>>> {
    Ok(
        sqlx::query_scalar("SELECT min(synced_at) FROM forge_syncs WHERE org_id = $1")
            .bind(org)
            .fetch_one(conn)
            .await?,
    )
}

const WEEKS: &str = "SELECT generate_series(date_trunc('week', now()) - interval '7 weeks', \
     date_trunc('week', now()), interval '1 week') AS starts";

/// `project`: only its repositories.
async fn pull_requests(
    conn: &mut PgConnection,
    org: Uuid,
    since: DateTime<Utc>,
    project: Option<Uuid>,
) -> AppResult<PullRequests> {
    let synced_at = synced_at(conn, org).await?;
    let (open, draft, opened, merged, from_board, additions, deletions): (
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
    ) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE p.state = 'open'), \
                count(*) FILTER (WHERE p.state = 'open' AND p.draft), \
                count(*) FILTER (WHERE p.created_at >= $2), \
                count(*) FILTER (WHERE p.merged_at >= $2), \
                count(*) FILTER (WHERE p.merged_at >= $2 AND EXISTS ( \
                    SELECT 1 FROM item_links l JOIN items i ON i.id = l.item_id \
                    WHERE i.org_id = $1 AND l.kind = 'pull_request' AND l.url = p.url)), \
                coalesce(sum(p.additions) FILTER (WHERE p.merged_at >= $2), 0)::bigint, \
                coalesce(sum(p.deletions) FILTER (WHERE p.merged_at >= $2), 0)::bigint \
         FROM forge_pull_requests p WHERE p.org_id = $1 AND ($3::uuid IS NULL OR p.repository IN (SELECT github_full_name FROM repositories WHERE project_id = $3))",
    )
    .bind(org)
    .bind(since)
    .bind(project)
    .fetch_one(&mut *conn)
    .await?;
    let hours: Vec<f64> = sqlx::query_scalar(
        "SELECT (extract(epoch FROM merged_at - created_at) / 3600.0)::float8 FROM forge_pull_requests \
         WHERE org_id = $1 AND merged_at >= $2 AND ($3::uuid IS NULL OR repository IN (SELECT github_full_name FROM repositories WHERE project_id = $3))",
    )
    .bind(org)
    .bind(since)
    .bind(project)
    .fetch_all(&mut *conn)
    .await?;
    let weeks: Vec<PullWeek> = sqlx::query_as(&format!(
        "WITH w AS ({WEEKS}) SELECT w.starts, \
           (SELECT count(*) FROM forge_pull_requests p WHERE p.org_id = $1 AND ($2::uuid IS NULL OR p.repository IN (SELECT github_full_name FROM repositories WHERE project_id = $2)) \
               AND p.created_at >= w.starts AND p.created_at < w.starts + interval '1 week') AS opened, \
           (SELECT count(*) FROM forge_pull_requests p WHERE p.org_id = $1 AND ($2::uuid IS NULL OR p.repository IN (SELECT github_full_name FROM repositories WHERE project_id = $2)) \
               AND p.merged_at >= w.starts AND p.merged_at < w.starts + interval '1 week') AS merged \
         FROM w ORDER BY w.starts"
    ))
    .bind(org)
    .bind(project)
    .fetch_all(&mut *conn)
    .await?;
    let repositories: Vec<PullRepo> = sqlx::query_as(
        "SELECT repository, count(*) FILTER (WHERE state = 'open') AS open, \
                count(*) FILTER (WHERE created_at >= $2) AS opened, \
                count(*) FILTER (WHERE merged_at >= $2) AS merged \
         FROM forge_pull_requests WHERE org_id = $1 AND ($3::uuid IS NULL OR repository IN (SELECT github_full_name FROM repositories WHERE project_id = $3)) GROUP BY repository ORDER BY repository",
    )
    .bind(org)
    .bind(since)
    .bind(project)
    .fetch_all(&mut *conn)
    .await?;
    Ok(PullRequests {
        synced_at,
        open,
        draft,
        opened,
        merged,
        merge_hours: spread(hours),
        from_board,
        additions,
        deletions,
        weeks,
        repositories,
    })
}

/// `project`: only its repositories.
async fn commits(
    conn: &mut PgConnection,
    org: Uuid,
    since: DateTime<Utc>,
    project: Option<Uuid>,
) -> AppResult<Commits> {
    let synced_at = synced_at(conn, org).await?;
    let (total, merges, ai): (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE kind = 'merge'), count(*) FILTER (WHERE ai) \
         FROM forge_commits WHERE org_id = $1 AND committed_at >= $2 AND ($3::uuid IS NULL OR repository IN (SELECT github_full_name FROM repositories WHERE project_id = $3))",
    )
    .bind(org)
    .bind(since)
    .bind(project)
    .fetch_one(&mut *conn)
    .await?;
    let kinds: Vec<CommitKind> = sqlx::query_as(
        "SELECT coalesce(kind, 'other') AS kind, count(*) AS count FROM forge_commits \
         WHERE org_id = $1 AND committed_at >= $2 AND kind IS DISTINCT FROM 'merge' AND ($3::uuid IS NULL OR repository IN (SELECT github_full_name FROM repositories WHERE project_id = $3)) \
         GROUP BY 1 ORDER BY 2 DESC, 1",
    )
    .bind(org)
    .bind(since)
    .bind(project)
    .fetch_all(&mut *conn)
    .await?;
    let weeks: Vec<CommitWeek> = sqlx::query_as(&format!(
        "WITH w AS ({WEEKS}) SELECT w.starts, \
           count(c.sha) FILTER (WHERE c.kind IS DISTINCT FROM 'merge') AS count, \
           count(c.sha) FILTER (WHERE c.kind = 'feat') AS feat, \
           count(c.sha) FILTER (WHERE c.kind = 'fix') AS fix \
         FROM w LEFT JOIN forge_commits c ON c.org_id = $1 AND ($2::uuid IS NULL OR c.repository IN (SELECT github_full_name FROM repositories WHERE project_id = $2)) \
           AND c.committed_at >= w.starts AND c.committed_at < w.starts + interval '1 week' \
         GROUP BY w.starts ORDER BY w.starts"
    ))
    .bind(org)
    .bind(project)
    .fetch_all(&mut *conn)
    .await?;
    let repositories: Vec<CommitRepo> = sqlx::query_as(
        "SELECT repository, count(*) AS count FROM forge_commits \
         WHERE org_id = $1 AND committed_at >= $2 AND kind IS DISTINCT FROM 'merge' AND ($3::uuid IS NULL OR repository IN (SELECT github_full_name FROM repositories WHERE project_id = $3)) \
         GROUP BY repository ORDER BY repository",
    )
    .bind(org)
    .bind(since)
    .bind(project)
    .fetch_all(&mut *conn)
    .await?;
    Ok(Commits {
        synced_at,
        total,
        merges,
        ai,
        kinds,
        weeks,
        repositories,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_and_new_state_names_map_to_columns() {
        assert_eq!(column_of("build"), Some(State::Build));
        assert_eq!(column_of("needs_info"), Some(State::Plan));
        assert_eq!(column_of("on_stage"), Some(State::Test));
        assert_eq!(column_of("released"), Some(State::Close));
        assert_eq!(column_of("banana"), None);
    }

    #[test]
    fn spreads_and_stays() {
        let s = spread(vec![5.0, 1.0, 3.0, 2.0, 4.0]);
        assert_eq!((s.count, s.median, s.p90), (5, Some(3.0), Some(5.0)));
        assert_eq!(spread(Vec::new()).median, None);
        let t = |h: i64| DateTime::<Utc>::from_timestamp(h * 3600, 0).unwrap();
        let list = [
            (t(0), State::Plan),
            (t(2), State::Spec),
            (t(5), State::Build),
        ];
        assert_eq!(
            stays(&list),
            [
                (State::Plan, t(0), Some(t(2))),
                (State::Spec, t(2), Some(t(5))),
                (State::Build, t(5), None)
            ]
        );
    }
}
