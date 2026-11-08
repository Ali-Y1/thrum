//! Which model and effort a station runs with.
//!
//! Each station may ask the next one on the item for a model and an effort; the workflow
//! step of that next station is both its default and its ceiling. [`Thinking::capped_by`]
//! is the rule: what an ask runs at once its step's ceiling is applied.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Effort;

/// A model's family. Families are ordered `Haiku < Sonnet < Opus`, and a full name counts as
/// its family (`claude-opus-5-5` is `Opus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ModelFamily {
    Haiku,
    Sonnet,
    Opus,
}

impl ModelFamily {
    pub const ALL: [ModelFamily; 3] = [ModelFamily::Haiku, ModelFamily::Sonnet, ModelFamily::Opus];

    pub fn as_str(self) -> &'static str {
        match self {
            ModelFamily::Haiku => "haiku",
            ModelFamily::Sonnet => "sonnet",
            ModelFamily::Opus => "opus",
        }
    }

    /// The family `name` belongs to: `opus`, `Sonnet`, `claude-opus-5-5`,
    /// `claude-3-5-haiku-20241022`. Case does not matter; the family must be a word of the
    /// name (split at anything but letters and digits). A name with no family word, or with
    /// two different ones, has no known family.
    pub fn of(name: &str) -> Option<ModelFamily> {
        let mut found = None;
        for word in name.split(|c: char| !c.is_ascii_alphanumeric()) {
            let family = ModelFamily::ALL
                .into_iter()
                .find(|f| word.eq_ignore_ascii_case(f.as_str()));
            match (found, family) {
                (_, None) => {}
                (None, Some(f)) => found = Some(f),
                (Some(seen), Some(f)) if seen == f => {}
                (Some(_), Some(_)) => return None,
            }
        }
        found
    }
}

impl fmt::Display for ModelFamily {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A model and an effort for a station run, either one optional. An artifact asks it of the
/// next station on its item; a spec asks it of each part's build.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Thinking {
    /// `haiku`, `sonnet`, `opus`, or a full name such as `claude-sonnet-5-5`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
}

/// What a station runs with once an ask met its step's ceiling.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    pub thinking: Thinking,
    /// The ask was above the ceiling, in its model or its effort, and runs at the ceiling.
    pub capped: bool,
}

impl Thinking {
    /// Neither a model nor an effort.
    pub fn is_empty(&self) -> bool {
        self.model.is_none() && self.effort.is_none()
    }

    /// What applies when `self` is asked of a station whose step's own model and effort are
    /// `ceiling` ([`StationStep::thinking`](crate::StationStep::thinking)). Each half on its
    /// own:
    ///
    /// - Nothing asked: the step's own applies.
    /// - The step has none: no ceiling, the ask applies.
    /// - An effort above the step's runs at the step's; one at or below it applies.
    /// - A model of a higher family than the step's runs at the step's model; one of the same
    ///   or a lower family applies as asked (its full name kept).
    /// - A model of no known family, asked or as the ceiling, is neither chosen nor capped:
    ///   the step's own applies.
    ///
    /// `capped` says whether either half was lowered to the ceiling. Staff overrides are
    /// never capped, so they do not go through here.
    pub fn capped_by(&self, ceiling: &Thinking) -> Applied {
        let (model, model_capped) = cap_model(self.model.as_deref(), ceiling.model.as_deref());
        let (effort, effort_capped) = match (self.effort, ceiling.effort) {
            (Some(asked), Some(top)) if asked > top => (Some(top), true),
            (Some(asked), _) => (Some(asked), false),
            (None, top) => (top, false),
        };
        Applied {
            thinking: Thinking { model, effort },
            capped: model_capped || effort_capped,
        }
    }
}

fn cap_model(asked: Option<&str>, ceiling: Option<&str>) -> (Option<String>, bool) {
    let own = || ceiling.map(str::to_owned);
    let Some(asked) = asked else {
        return (own(), false);
    };
    let Some(family) = ModelFamily::of(asked) else {
        return (own(), false);
    };
    let Some(top) = ceiling else {
        return (Some(asked.to_owned()), false);
    };
    match ModelFamily::of(top) {
        None => (own(), false),
        Some(top_family) if family > top_family => (own(), true),
        Some(_) => (Some(asked.to_owned()), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn think(model: Option<&str>, effort: Option<Effort>) -> Thinking {
        Thinking {
            model: model.map(str::to_owned),
            effort,
        }
    }

    #[test]
    fn efforts_are_ordered() {
        assert!(Effort::ALL.windows(2).all(|w| w[0] < w[1]));
        assert!(Effort::Low < Effort::Max);
    }

    #[test]
    fn families_by_name() {
        for (name, family) in [
            ("haiku", ModelFamily::Haiku),
            ("sonnet", ModelFamily::Sonnet),
            ("opus", ModelFamily::Opus),
            ("Opus", ModelFamily::Opus),
            ("claude-opus-5-5", ModelFamily::Opus),
            ("claude-sonnet-5-5", ModelFamily::Sonnet),
            ("CLAUDE-HAIKU-4-5", ModelFamily::Haiku),
            ("claude-3-5-haiku-20241022", ModelFamily::Haiku),
            ("us.anthropic.claude-sonnet-4-5-v1:0", ModelFamily::Sonnet),
            ("sonnet[1m]", ModelFamily::Sonnet),
            ("opus-opus", ModelFamily::Opus),
        ] {
            assert_eq!(ModelFamily::of(name), Some(family), "{name}");
        }
        for none in [
            "",
            "fable",
            "gpt-5",
            "opusx",
            "claude-opusx-1",
            "opus-sonnet",
            "default",
        ] {
            assert_eq!(ModelFamily::of(none), None, "{none}");
        }
        assert!(ModelFamily::Haiku < ModelFamily::Sonnet);
        assert!(ModelFamily::Sonnet < ModelFamily::Opus);
    }

    #[test]
    fn nothing_asked_runs_the_steps_own() {
        let step = think(Some("opus"), Some(Effort::High));
        assert_eq!(
            Thinking::default().capped_by(&step),
            Applied {
                thinking: step.clone(),
                capped: false
            }
        );
        assert_eq!(
            Thinking::default().capped_by(&Thinking::default()),
            Applied::default()
        );
    }

    #[test]
    fn an_ask_at_or_below_the_ceiling_applies() {
        let step = think(Some("opus"), Some(Effort::High));
        let asked = think(Some("claude-sonnet-5-5"), Some(Effort::Low));
        assert_eq!(
            asked.capped_by(&step),
            Applied {
                thinking: asked.clone(),
                capped: false
            }
        );
        // The same family keeps the asked name.
        let asked = think(Some("claude-opus-5-5"), Some(Effort::High));
        assert_eq!(asked.capped_by(&step).thinking, asked);
    }

    #[test]
    fn an_ask_above_the_ceiling_runs_at_the_ceiling() {
        let step = think(Some("sonnet"), Some(Effort::Medium));
        assert_eq!(
            think(Some("claude-opus-5-5"), Some(Effort::Max)).capped_by(&step),
            Applied {
                thinking: step.clone(),
                capped: true
            }
        );
        assert_eq!(
            think(Some("haiku"), Some(Effort::Xhigh)).capped_by(&step),
            Applied {
                thinking: think(Some("haiku"), Some(Effort::Medium)),
                capped: true
            }
        );
        assert_eq!(
            think(Some("opus"), None).capped_by(&step),
            Applied {
                thinking: step.clone(),
                capped: true
            }
        );
    }

    #[test]
    fn a_step_without_a_value_has_no_ceiling() {
        let asked = think(Some("opus"), Some(Effort::Max));
        assert_eq!(
            asked.capped_by(&Thinking::default()),
            Applied {
                thinking: asked.clone(),
                capped: false
            }
        );
        let step = think(None, Some(Effort::Low));
        assert_eq!(
            asked.capped_by(&step),
            Applied {
                thinking: think(Some("opus"), Some(Effort::Low)),
                capped: true
            }
        );
    }

    #[test]
    fn a_model_of_no_known_family_is_neither_chosen_nor_capped() {
        let step = think(Some("sonnet"), None);
        assert_eq!(
            think(Some("fable"), None).capped_by(&step),
            Applied {
                thinking: step.clone(),
                capped: false
            }
        );
        // With no step model, the unknown ask is still not chosen.
        assert_eq!(
            think(Some("fable"), Some(Effort::Low)).capped_by(&Thinking::default()),
            Applied {
                thinking: think(None, Some(Effort::Low)),
                capped: false
            }
        );
        // A step model of no known family cannot be compared: the step's own applies.
        let odd = think(Some("house-model"), None);
        assert_eq!(
            think(Some("haiku"), None).capped_by(&odd),
            Applied {
                thinking: odd.clone(),
                capped: false
            }
        );
    }

    #[test]
    fn a_step_is_its_own_default_and_ceiling() {
        let step: crate::StationStep = serde_json::from_value(serde_json::json!({
            "station": "build",
            "budget": { "tokens": 1, "seconds": 1, "usd_micros": 1 },
            "model": "opus",
            "effort": "high"
        }))
        .unwrap();
        assert_eq!(step.thinking(), think(Some("opus"), Some(Effort::High)));
    }
}
