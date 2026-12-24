//! What a station's agent is told of its station: the definition's text
//! after its frontmatter, and the artifact sections its kind writes. The board builds a job's
//! instructions with it, and the runner's review eval builds the same.

use thrum_lifecycle::{StationKind, Verdict};

use crate::required_sections;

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
