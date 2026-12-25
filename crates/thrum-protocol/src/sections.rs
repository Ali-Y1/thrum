//! The fixed body of each station kind's artifact.
//!
//! A body is Markdown; its sections are its level-two headings (`## Directive`). Each kind
//! and verdict names the sections that must be there; extra sections are allowed.

use thrum_lifecycle::{StationKind, Verdict};

/// The sections an artifact of `kind` with `verdict` must carry. Each inner list is one
/// acceptable set; a body passes when it holds every section of at least one set.
pub fn required_sections(
    kind: StationKind,
    verdict: Verdict,
) -> &'static [&'static [&'static str]] {
    use StationKind::*;
    use Verdict::*;
    match (kind, verdict) {
        (_, Error) => &[&["Error"]],
        (Triage, NeedsHuman) => &[&["Questions"], &["Handover"]],
        (_, NeedsHuman) => &[&["Handover"]],
        (Triage, Pass) => &[&["Directive", "Context", "Verification", "Severity"]],
        (Plan, Pass) => &[&["Approach", "Files", "Risks", "Size"]],
        (Spec, Pass) => &[&["Why", "Requirements", "Design", "Tasks", "Verification"]],
        (Build, Pass) => &[&["Changes", "Tests"]],
        (Check, Pass | Fail) => &[&["Gates", "Diff summary"]],
        (Review, Pass | Fail) => &[&["Findings", "Contracts"]],
        (Verify, Pass | Fail) => &[&["Steps", "Evidence"]],
        (Release, Pass) => &[&["Changelog", "Client note"]],
        (Close, Pass) => &[&["Reason"]],
        (Sort, Pass) => &[&["Answers"]],
        (Triage | Plan | Spec | Build | Release | Close | Sort, Fail) => &[&["Reason"]],
    }
}

/// The level-two headings of a Markdown body, in order, outside fenced code blocks.
pub fn body_sections(body: &str) -> Vec<&str> {
    let mut sections = Vec::new();
    let mut fence: Option<&str> = None;
    for line in body.lines() {
        let trimmed = line.trim_start();
        if let Some(open) = fence {
            if trimmed.starts_with(open) {
                fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") {
            fence = Some("```");
        } else if trimmed.starts_with("~~~") {
            fence = Some("~~~");
        } else if let Some(title) = line.strip_prefix("## ") {
            sections.push(title.trim().trim_end_matches('#').trim_end());
        }
    }
    sections
}

/// The text under the level-two heading `title`, up to the next level-two heading, trimmed;
/// `None` when the body has no such section. Fenced code blocks are part of the text.
pub fn section_text(body: &str, title: &str) -> Option<String> {
    let mut fence: Option<&str> = None;
    let mut collected: Option<Vec<&str>> = None;
    for line in body.lines() {
        let trimmed = line.trim_start();
        let heading = match fence {
            Some(_) => None,
            None => line
                .strip_prefix("## ")
                .map(|t| t.trim().trim_end_matches('#').trim_end()),
        };
        if let Some(open) = fence {
            if trimmed.starts_with(open) {
                fence = None;
            }
        } else if trimmed.starts_with("```") {
            fence = Some("```");
        } else if trimmed.starts_with("~~~") {
            fence = Some("~~~");
        }
        match (heading, collected.as_mut()) {
            (Some(_), Some(_)) => break,
            (Some(h), None) if h == title => collected = Some(Vec::new()),
            (None, Some(lines)) => lines.push(line),
            _ => {}
        }
    }
    collected.map(|lines| lines.join("\n").trim().to_owned())
}

/// `body` without every level-two section titled `title`, read as [`section_text`] reads them:
/// a heading inside a fenced code block is text, and `##  Handover ##` is `Handover`.
pub fn without_section(body: &str, title: &str) -> String {
    let mut fence: Option<&str> = None;
    let mut skipping = false;
    let mut kept = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim_start();
        if fence.is_none() {
            if let Some(t) = line.strip_prefix("## ") {
                skipping = t.trim().trim_end_matches('#').trim_end() == title;
            }
        }
        if let Some(open) = fence {
            if trimmed.starts_with(open) {
                fence = None;
            }
        } else if trimmed.starts_with("```") {
            fence = Some("```");
        } else if trimmed.starts_with("~~~") {
            fence = Some("~~~");
        }
        if !skipping {
            kept.push(line);
        }
    }
    kept.join("\n")
}

/// The sections of the first acceptable set that `body` lacks, or none when one set is
/// complete.
pub(crate) fn missing_sections(
    kind: StationKind,
    verdict: Verdict,
    body: &str,
) -> Vec<&'static str> {
    let present = body_sections(body);
    let sets = required_sections(kind, verdict);
    if sets
        .iter()
        .any(|set| set.iter().all(|s| present.contains(s)))
    {
        return Vec::new();
    }
    sets[0]
        .iter()
        .copied()
        .filter(|s| !present.contains(s))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_is_removed_as_section_text_reads_it() {
        let body = "## Findings\nA quote:\n```\n## Handover\nnot a heading\n```\n\n\
                    ##  Handover ##\n- stale\n\n## Contracts\nNone.\n\n## Handover\n- also stale";
        let kept = without_section(body, "Handover");
        assert_eq!(
            kept,
            "## Findings\nA quote:\n```\n## Handover\nnot a heading\n```\n\n## Contracts\nNone.\n"
        );
        assert_eq!(body_sections(&kept), ["Findings", "Contracts"]);
        assert_eq!(without_section(body, "Verdict"), body);
    }

    #[test]
    fn every_kind_and_verdict_names_a_section() {
        for kind in StationKind::ALL {
            for verdict in [
                Verdict::Pass,
                Verdict::Fail,
                Verdict::NeedsHuman,
                Verdict::Error,
            ] {
                let sets = required_sections(kind, verdict);
                assert!(
                    !sets.is_empty() && sets.iter().all(|s| !s.is_empty()),
                    "{kind} {verdict}"
                );
            }
        }
    }

    #[test]
    fn headings_outside_fences_only() {
        let body = "intro\n## Directive\ntext\n```md\n## Not a section\n```\n## Context ##\n### Sub\n~~~\n## Also not\n~~~\n##NoSpace\n## Verification";
        assert_eq!(
            body_sections(body),
            ["Directive", "Context", "Verification"]
        );
    }

    #[test]
    fn triage_accepts_questions_or_handover() {
        let questions = "## Questions\n1. Which invoice?";
        let handover = "## Handover\nMoney is involved.";
        assert!(missing_sections(StationKind::Triage, Verdict::NeedsHuman, questions).is_empty());
        assert!(missing_sections(StationKind::Triage, Verdict::NeedsHuman, handover).is_empty());
        assert_eq!(
            missing_sections(StationKind::Triage, Verdict::NeedsHuman, "## Notes"),
            ["Questions"]
        );
    }

    #[test]
    fn section_text_stops_at_the_next_section() {
        let body =
            "## Directive\nTotals fit.\n\n```\n## not a heading\n```\n## Context\nThe header.\n";
        assert_eq!(
            section_text(body, "Directive").as_deref(),
            Some("Totals fit.\n\n```\n## not a heading\n```")
        );
        assert_eq!(
            section_text(body, "Context").as_deref(),
            Some("The header.")
        );
        assert_eq!(section_text(body, "Severity"), None);
    }

    #[test]
    fn missing_lists_what_the_first_set_lacks() {
        let body = "## Directive\n## Severity";
        assert_eq!(
            missing_sections(StationKind::Triage, Verdict::Pass, body),
            ["Context", "Verification"]
        );
    }
}
