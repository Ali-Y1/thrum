//! What the board tells an agent each station is for. Every kind has a built-in
//! definition, a file under `stations/`; an org may replace it with its own versions. The
//! board adds the artifact sections the kind must write, the org's accepted lessons, and,
//! when the run carries feedback, the ask for a lesson.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgConnection;
use thrum_lifecycle::StationKind;
use thrum_lifecycle::Verdict;
use thrum_protocol::required_sections;
use uuid::Uuid;

use crate::error::AppResult;

/// Version of the built-in definitions; an artifact records it.
pub const VERSION: &str = "1";

/// The built-in definition of `kind`.
pub fn builtin(kind: StationKind) -> &'static str {
    match kind {
        StationKind::Triage => include_str!("../../stations/triage/SKILL.md"),
        StationKind::Plan => include_str!("../../stations/plan/SKILL.md"),
        StationKind::Spec => include_str!("../../stations/spec/SKILL.md"),
        StationKind::Build => include_str!("../../stations/build/SKILL.md"),
        StationKind::Check => include_str!("../../stations/check/SKILL.md"),
        StationKind::Review => include_str!("../../stations/review/SKILL.md"),
        StationKind::Verify => include_str!("../../stations/verify/SKILL.md"),
        StationKind::Release => include_str!("../../stations/release/SKILL.md"),
        StationKind::Close => include_str!("../../stations/close/SKILL.md"),
        StationKind::Sort => include_str!("../../stations/sort/SKILL.md"),
    }
}

/// The longest a definition may be.
pub const MAX_DEFINITION_CHARS: usize = 20_000;

/// A station's definition in an org: the built-in one, or the org's latest version.
#[derive(Debug, Clone, Serialize)]
pub struct Definition {
    /// `1` for the built-in definition, `custom-<n>` for the org's version `n`.
    pub version: String,
    pub body: String,
    pub custom: bool,
}

/// The definition `kind` runs with in `org_id`.
pub async fn definition(
    conn: &mut PgConnection,
    org_id: Uuid,
    kind: StationKind,
) -> AppResult<Definition> {
    let latest: Option<(i32, Option<String>)> = sqlx::query_as(
        "SELECT version, body FROM station_definitions WHERE org_id = $1 AND station = $2 \
         ORDER BY version DESC LIMIT 1",
    )
    .bind(org_id)
    .bind(kind.as_str())
    .fetch_optional(conn)
    .await?;
    Ok(match latest {
        Some((version, Some(body))) => Definition {
            version: format!("custom-{version}"),
            body,
            custom: true,
        },
        _ => Definition {
            version: VERSION.to_owned(),
            body: builtin(kind).to_owned(),
            custom: false,
        },
    })
}

/// One saved version of an org's definition; `body` is `None` where it returned to the
/// built-in one.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Version {
    pub version: i32,
    pub body: Option<String>,
    pub created_at: DateTime<Utc>,
    pub created_by: Option<String>,
}

pub async fn versions(
    conn: &mut PgConnection,
    org_id: Uuid,
    kind: StationKind,
) -> AppResult<Vec<Version>> {
    Ok(sqlx::query_as(
        "SELECT d.version, d.body, d.created_at, u.name AS created_by FROM station_definitions d \
         LEFT JOIN users u ON u.id = d.created_by WHERE d.org_id = $1 AND d.station = $2 \
         ORDER BY d.version DESC",
    )
    .bind(org_id)
    .bind(kind.as_str())
    .fetch_all(conn)
    .await?)
}

/// Save a new version of `kind`'s definition in the org; `None` returns to the built-in
/// one.
pub async fn save(
    conn: &mut PgConnection,
    org_id: Uuid,
    kind: StationKind,
    body: Option<&str>,
    by: Uuid,
) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO station_definitions (org_id, station, version, body, created_by) \
         SELECT $1, $2, coalesce(max(version), 0) + 1, $3, $4 FROM station_definitions \
         WHERE org_id = $1 AND station = $2",
    )
    .bind(org_id)
    .bind(kind.as_str())
    .bind(body)
    .bind(by)
    .execute(conn)
    .await?;
    Ok(())
}

/// A station's definition as an Agent Skills file: YAML-like frontmatter between
/// `---` lines, then the Markdown the agent reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub version: String,
    /// The tools it declares; never more than the station is granted.
    pub allowed_tools: Vec<String>,
    /// What of the job it reads.
    pub inputs: Vec<String>,
    /// The sections of a passing artifact.
    pub output: Vec<String>,
    /// Whether a passing run may leave open decisions for staff.
    pub decisions: bool,
}

/// The parts of a job a station may declare it reads.
pub const INPUTS: [&str; 11] = [
    "item",
    "conversation",
    "context",
    "related",
    "lessons",
    "decisions",
    "epic",
    "follows_up",
    "artifacts",
    "repositories",
    "feedback",
];

/// The frontmatter of `text` and the body after it; `None` and the whole text when it has none.
pub fn split_frontmatter(text: &str) -> (Option<&str>, &str) {
    let Some(rest) = text.strip_prefix("---\n") else {
        return (None, text);
    };
    match rest.find("\n---\n") {
        Some(end) => (Some(&rest[..end]), &rest[end + 5..]),
        None => match rest.strip_suffix("\n---") {
            Some(front) => (Some(front), ""),
            None => (None, text),
        },
    }
}

/// The skill `frontmatter` declares, or every problem with it at once.
pub fn parse_skill(frontmatter: &str) -> Result<Skill, Vec<String>> {
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut problems = Vec::new();
    for line in frontmatter.lines().filter(|l| !l.trim().is_empty()) {
        match line.split_once(':') {
            Some((k, v)) => fields.push((k.trim().to_owned(), v.trim().to_owned())),
            None => problems.push(format!("frontmatter line {line:?} is not `key: value`")),
        }
    }
    let get = |key: &str| {
        fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    };
    let list = |key: &str, problems: &mut Vec<String>| -> Vec<String> {
        match get(key) {
            Some(v) if v.starts_with('[') && v.ends_with(']') => v[1..v.len() - 1]
                .split(',')
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(str::to_owned)
                .collect(),
            Some(_) => {
                problems.push(format!("{key} is not a list `[a, b]`"));
                Vec::new()
            }
            None => {
                problems.push(format!("{key} is missing"));
                Vec::new()
            }
        }
    };
    let text = |key: &str, problems: &mut Vec<String>| match get(key) {
        Some(v) if !v.is_empty() => v,
        _ => {
            problems.push(format!("{key} is missing"));
            String::new()
        }
    };
    let skill = Skill {
        name: text("name", &mut problems),
        description: text("description", &mut problems),
        version: text("version", &mut problems),
        allowed_tools: list("allowed-tools", &mut problems),
        inputs: list("inputs", &mut problems),
        output: list("output", &mut problems),
        decisions: match get("decisions").as_deref() {
            Some("true") => true,
            Some("false") => false,
            _ => {
                problems.push("decisions is neither true nor false".to_owned());
                false
            }
        },
    };
    let known = [
        "name",
        "description",
        "version",
        "allowed-tools",
        "inputs",
        "output",
        "decisions",
    ];
    for (k, _) in &fields {
        if !known.contains(&k.as_str()) {
            problems.push(format!("unknown field {k}"));
        }
    }
    if problems.is_empty() {
        Ok(skill)
    } else {
        Err(problems)
    }
}

/// Every way `skill` does not fit station `kind`: its name, tools beyond what the
/// station is granted (its life cycle's tools and, where it has them, the board's), unknown
/// inputs, a passing artifact's sections other than the board's, a decisions claim the board
/// does not honour.
pub fn check_skill(kind: StationKind, skill: &Skill) -> Vec<String> {
    let mut problems = Vec::new();
    if skill.name != kind.as_str() {
        problems.push(format!("name is {:?}, not {:?}", skill.name, kind.as_str()));
    }
    let granted: Vec<&str> = kind
        .tools()
        .tools
        .iter()
        .copied()
        .chain(
            kind.uses_board_tools()
                .then_some(thrum_lifecycle::BOARD_TOOLS)
                .into_iter()
                .flatten(),
        )
        .collect();
    if kind.is_board_run() && !skill.allowed_tools.is_empty() {
        problems.push("a board-run station has no tools".to_owned());
    }
    for t in &skill.allowed_tools {
        if !granted.contains(&t.as_str()) {
            problems.push(format!(
                "allowed-tools names {t}, which the {kind} station is not granted"
            ));
        }
    }
    for i in &skill.inputs {
        if !INPUTS.contains(&i.as_str()) {
            problems.push(format!("inputs names {i}, not a part of a job"));
        }
    }
    let wanted: Vec<&str> = required_sections(kind, Verdict::Pass)
        .first()
        .map(|set| set.to_vec())
        .unwrap_or_default();
    let declared: Vec<&str> = skill.output.iter().map(String::as_str).collect();
    if declared != wanted {
        problems.push(format!(
            "output is [{}]; a passing {kind} writes [{}]",
            declared.join(", "),
            wanted.join(", ")
        ));
    }
    if skill.decisions != kind.decides_on_pass() {
        problems.push(format!(
            "decisions is {}; a passing {kind} {} leave open decisions",
            skill.decisions,
            if kind.decides_on_pass() {
                "may"
            } else {
                "may not"
            }
        ));
    }
    problems
}

/// The problems with an org's definition `text` of `kind`: none without frontmatter (a version
/// saved before definitions had one), else its frontmatter's, all at once.
pub fn definition_problems(kind: StationKind, text: &str) -> Vec<String> {
    match split_frontmatter(text) {
        (None, _) => Vec::new(),
        (Some(front), body) => {
            let mut problems = match parse_skill(front) {
                Ok(skill) => check_skill(kind, &skill),
                Err(p) => p,
            };
            if body.trim().is_empty() {
                problems.push("the definition has no text after its frontmatter".to_owned());
            }
            problems
        }
    }
}

/// What a run of `kind` is told: its definition, the artifact sections it writes, the lessons
/// staff accepted in this org, and the ask for a lesson when the run carries feedback.
pub fn instructions(kind: StationKind, body: &str, lessons: &[String], feedback: bool) -> String {
    let sections = |verdict| {
        required_sections(kind, verdict)
            .iter()
            .map(|set| {
                set.iter()
                    .map(|s| format!("## {s}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .collect::<Vec<_>>()
            .join(" or ")
    };
    // The frontmatter is the board's; the agent reads the text after it.
    let body = split_frontmatter(body).1;
    let mut text = format!(
        "{}\n\nYour artifact's body is Markdown with these level-two sections:\n\
         - verdict pass: {}\n- verdict fail: {}\n- verdict needs_human: {}\n- verdict error: {}\n",
        body.trim(),
        sections(Verdict::Pass),
        sections(Verdict::Fail),
        sections(Verdict::NeedsHuman),
        sections(Verdict::Error),
    );
    if !lessons.is_empty() {
        text.push_str(
            "\n## Lessons from this org\n\nRules staff approved from feedback on earlier \
             runs of this station. Follow them:\n\n",
        );
        for l in lessons {
            text.push_str(&format!("- {}\n", l.trim()));
        }
    }
    if feedback && asks_for_lessons(kind) {
        text.push_str(
            "\n## A lesson from this feedback\n\nThis run carries feedback from a person. If it \
             teaches a rule for future items of this org, not only this one, add a section \
             `## Lesson` to your body with that rule, in one or two sentences, written as an \
             instruction to this station. Leave the section out when the feedback concerns \
             this item only.\n",
        );
    }
    text
}

/// The close station writes a person's reason down; there is nothing for it to learn.
pub fn asks_for_lessons(kind: StationKind) -> bool {
    kind != StationKind::Close
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_a_definition_and_its_sections() {
        for kind in StationKind::ALL {
            let text = instructions(kind, builtin(kind), &[], false);
            assert!(text.contains("station"), "{kind}");
            assert!(text.contains("- verdict pass: ##"), "{kind}");
            assert!(!text.contains("## Lessons from this org"));
        }
        assert!(builtin(StationKind::Triage).contains("## Your voice"));
    }

    #[test]
    fn lessons_and_the_ask_for_one() {
        let lessons = vec!["Check ADR numbers on open pull requests.".to_owned()];
        let text = instructions(StationKind::Spec, "You write specs.", &lessons, true);
        assert!(text.starts_with("You write specs."));
        assert!(text.contains("- Check ADR numbers on open pull requests.\n"));
        assert!(text.contains("`## Lesson`"));
        let close = instructions(StationKind::Close, "x", &[], true);
        assert!(!close.contains("`## Lesson`"), "close learns nothing");
    }

    #[test]
    fn every_built_in_station_is_a_skill_that_fits_it() {
        for kind in StationKind::ALL
            .into_iter()
            .chain(std::iter::once(StationKind::Sort))
        {
            let (front, body) = split_frontmatter(builtin(kind));
            let skill = parse_skill(front.expect("frontmatter")).unwrap();
            assert_eq!(check_skill(kind, &skill), Vec::<String>::new(), "{kind}");
            assert_eq!(skill.version, VERSION);
            assert!(
                body.starts_with("You are the") || kind == StationKind::Sort,
                "{kind}"
            );
            // The agent never reads the frontmatter.
            let told = instructions(kind, builtin(kind), &[], false);
            assert!(!told.contains("allowed-tools:"), "{kind}");
        }
    }

    #[test]
    fn a_skill_that_claims_more_than_its_station_is_refused() {
        let front = "name: plan\ndescription: Plans.\nversion: 2\n\
                     allowed-tools: [Read, Bash, mcp__thrum__search_items]\n\
                     inputs: [item, gossip]\noutput: [Approach, Files]\ndecisions: false";
        let skill = parse_skill(front).unwrap();
        assert_eq!(
            check_skill(StationKind::Plan, &skill),
            [
                "allowed-tools names Bash, which the plan station is not granted",
                "inputs names gossip, not a part of a job",
                "output is [Approach, Files]; a passing plan writes [Approach, Files, Risks, Size]",
                "decisions is false; a passing plan may leave open decisions",
            ]
        );
        assert_eq!(
            check_skill(
                StationKind::Build,
                &Skill {
                    name: "plan".to_owned(),
                    ..skill
                }
            )[0],
            "name is \"plan\", not \"build\""
        );
        // A build has no board tools.
        let build = parse_skill(
            &builtin(StationKind::Build)[4..]
                .split("\n---\n")
                .next()
                .unwrap()
                .replace(
                    "allowed-tools: [Read",
                    "allowed-tools: [mcp__thrum__read_item, Read",
                ),
        )
        .unwrap();
        assert_eq!(
            check_skill(StationKind::Build, &build),
            ["allowed-tools names mcp__thrum__read_item, which the build station is not granted"]
        );
    }

    #[test]
    fn frontmatter_problems_come_all_at_once() {
        assert_eq!(
            parse_skill("name: x\nwhat\nallowed-tools: Read\ncolour: blue").unwrap_err(),
            [
                "frontmatter line \"what\" is not `key: value`",
                "description is missing",
                "version is missing",
                "allowed-tools is not a list `[a, b]`",
                "inputs is missing",
                "output is missing",
                "decisions is neither true nor false",
                "unknown field colour",
            ]
        );
        // A version saved before definitions had frontmatter has none, and stands.
        assert!(definition_problems(StationKind::Plan, "You plan.").is_empty());
        let front = split_frontmatter(builtin(StationKind::Plan)).0.unwrap();
        assert_eq!(
            definition_problems(StationKind::Plan, &format!("---\n{front}\n---\n  \n")),
            ["the definition has no text after its frontmatter"]
        );
        assert_eq!(split_frontmatter("--- not one"), (None, "--- not one"));
    }
}
