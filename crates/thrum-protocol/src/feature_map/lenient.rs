//! A report read leniently: what a run answered, kept screen by screen.
//!
//! The format is strict ([`FeatureMapReport::parse`], `schemas/feature-map.v2.json`), and one
//! over-long shortcut used to cost a run the whole screen it was on. Here a screen is refused
//! only when what identifies it does not hold: its slug, whether it was reached, and why not
//! when it was not. Anything else of it that does not hold (too long, another shape, a field
//! the format does not know) is left out of that screen and named, and the screen is kept. A
//! list keeps the entries that hold; a menu path, which is one path, is kept whole or not at
//! all. A flow is refused when its slug or one of its steps does not hold: a path with a hole
//! is another path.
//!
//! What [`FeatureMapReport::salvage`] keeps always passes [`FeatureMapReport::validate`], and
//! a report that already holds is kept as it is, with nothing to say.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use super::{
    API_PATH_MAX, AREA_MAX, ActionKind, ActionObservation, ApiCall, FeatureMapError,
    FeatureMapReport, FlowObservation, FlowStep, ITEM_MAX, KEYS_MAX, LABEL_MAX, LIST_MAX,
    MAX_FLOWS, MAX_SCREENS, MENU_MAX, STEP_MAX, ScreenKind, ScreenObservation, Shortcut, TEXT_MAX,
    TITLE_MAX, URL_MAX, action_key, is_api_path, is_app_path, is_picture_name, is_slug,
};

/// What a lenient reading kept, and what it left out and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Salvaged {
    /// The report of what holds; `None` when no screen does.
    pub report: Option<FeatureMapReport>,
    /// One line for each thing left out: a field of a screen, a screen, a flow.
    pub left_out: Vec<String>,
}

/// The fields of a screen the format knows, in the order their problems are named.
const SCREEN_FIELDS: [&str; 17] = [
    "slug",
    "reached",
    "reason",
    "title",
    "kind",
    "area",
    "parent",
    "step",
    "url",
    "menu",
    "summary",
    "notes",
    "fields",
    "actions",
    "shortcuts",
    "api",
    "screenshot",
];
const ACTION_FIELDS: [&str; 7] = [
    "label",
    "kind",
    "to",
    "state",
    "changes_data",
    "condition",
    "stale",
];

fn count(text: &str) -> usize {
    text.chars().count()
}

fn cut(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// One screen's or flow's fields as they are read: what does not hold is named under `who`.
struct Reader<'a> {
    object: &'a Map<String, Value>,
    /// `help`, `flow issue-a-ticket`, `help: action "Save"`.
    who: String,
    out: &'a mut Vec<String>,
}

impl<'a> Reader<'a> {
    fn leave(&mut self, field: &str, why: impl std::fmt::Display) {
        self.out
            .push(format!("{}: {field} left out: {why}", self.who));
    }

    /// The field's value; `null` reads as left out, as the strict format reads it.
    fn get(&self, field: &str) -> Option<&'a Value> {
        let object: &'a Map<String, Value> = self.object;
        object.get(field).filter(|v| !v.is_null())
    }

    /// A text that must hold one, at most `max` characters.
    fn text(&mut self, field: &str, max: usize) -> Option<String> {
        match self.get(field)? {
            Value::String(s) if s.trim().is_empty() => {
                self.leave(field, "it is empty");
                None
            }
            Value::String(s) if count(s) > max => {
                self.leave(field, format!("it is longer than {max} characters"));
                None
            }
            Value::String(s) => Some(s.clone()),
            _ => {
                self.leave(field, "it is not a text");
                None
            }
        }
    }

    /// The fields the format does not know.
    fn unknown(&mut self, known: &[&str]) {
        let unknown: Vec<String> = self
            .object
            .keys()
            .filter(|k| !known.contains(&k.as_str()))
            .cloned()
            .collect();
        for field in unknown {
            self.leave(&field, "the format has no such field");
        }
    }

    /// A list whose entries are read one by one: those that hold are kept, at most `most`.
    fn list<T>(
        &mut self,
        field: &str,
        most: usize,
        mut entry: impl FnMut(&Value) -> Result<T, String>,
    ) -> Vec<T> {
        let Some(value) = self.get(field) else {
            return Vec::new();
        };
        let Some(list) = value.as_array() else {
            self.leave(field, "it is not a list");
            return Vec::new();
        };
        let mut kept = Vec::new();
        let mut bad = 0usize;
        let mut first = None;
        for v in list {
            match entry(v) {
                Ok(t) => kept.push(t),
                Err(why) => {
                    bad += 1;
                    first.get_or_insert(why);
                }
            }
        }
        if let Some(why) = first {
            self.out.push(format!(
                "{}: {bad} of its {field} left out: {why}",
                self.who
            ));
        }
        if kept.len() > most {
            self.out.push(format!(
                "{}: {field} cut at {most}, {} left out",
                self.who,
                kept.len() - most
            ));
            kept.truncate(most);
        }
        kept
    }
}

/// A list's entry that is a text of at most `max` characters.
fn label(v: &Value, max: usize) -> Result<String, String> {
    match v {
        Value::String(s) if s.trim().is_empty() => Err("one is empty".to_owned()),
        Value::String(s) if count(s) > max => Err(format!("one is longer than {max} characters")),
        Value::String(s) => Ok(s.clone()),
        _ => Err("one is not a text".to_owned()),
    }
}

fn shortcut(v: &Value) -> Result<Shortcut, String> {
    let s: Shortcut =
        serde_json::from_value(v.clone()).map_err(|e| format!("one does not read: {e}"))?;
    if s.keys.trim().is_empty() || s.does.trim().is_empty() {
        return Err("one has no keys or does not say what they do".to_owned());
    }
    if count(&s.keys) > KEYS_MAX {
        return Err(format!("one's keys are longer than {KEYS_MAX} characters"));
    }
    if count(&s.does) > ITEM_MAX {
        return Err(format!(
            "one says what it does in more than {ITEM_MAX} characters"
        ));
    }
    Ok(s)
}

fn api_call(v: &Value) -> Result<ApiCall, String> {
    let call: ApiCall =
        serde_json::from_value(v.clone()).map_err(|e| format!("one does not read: {e}"))?;
    if !is_api_path(&call.path) || count(&call.path) > API_PATH_MAX {
        return Err(format!(
            "{:?} is not a path: it starts with /, holds no space and no query",
            call.path
        ));
    }
    Ok(call)
}

/// One action: a label alone, or an object whose label holds. What else of it does not hold is
/// left out of it and named in `out`; an action that says it is stale without saying why is no
/// action (it would read as seen).
fn action(
    v: &Value,
    screen: &str,
    labels: &mut BTreeSet<String>,
    out: &mut Vec<String>,
) -> Result<ActionObservation, String> {
    let (text, object) = match v {
        Value::String(s) => (Some(s.as_str()), None),
        Value::Object(o) => (o.get("label").and_then(Value::as_str), Some(o)),
        _ => return Err("one is neither a label nor an action".to_owned()),
    };
    let Some(text) = text.filter(|l| !l.trim().is_empty()) else {
        return Err("one has no label".to_owned());
    };
    if count(text) > ITEM_MAX {
        return Err(format!("one's label is longer than {ITEM_MAX} characters"));
    }
    if !labels.insert(action_key(text)) {
        return Err(format!("{text:?} is named twice"));
    }
    let mut a = ActionObservation::label(text);
    let Some(object) = object else { return Ok(a) };
    let mut r = Reader {
        object,
        who: format!("{screen}: action {text:?}"),
        out,
    };
    match r.get("stale") {
        None => {}
        Some(Value::String(why)) if !why.trim().is_empty() => {
            if count(why) > TEXT_MAX {
                r.leave(
                    "the end of stale",
                    format!("it is longer than {TEXT_MAX} characters"),
                );
            }
            a.stale = Some(cut(why, TEXT_MAX));
            let more: Vec<&str> = ACTION_FIELDS[1..6]
                .iter()
                .copied()
                .filter(|f| r.get(f).is_some())
                .collect();
            for field in more {
                r.leave(field, "a stale action carries only its label and why");
            }
            r.unknown(&ACTION_FIELDS);
            return Ok(a);
        }
        Some(_) => {
            labels.remove(&action_key(text));
            return Err(format!("{text:?} is stale and does not say why"));
        }
    }
    if let Some(kind) = r.get("kind") {
        match kind.as_str().and_then(ActionKind::parse) {
            Some(k) => a.kind = Some(k),
            None => r.leave(
                "kind",
                "it is not one of menu, button, tab, tile, row, link, shortcut",
            ),
        }
    }
    if let Some(to) = r.get("to") {
        match to.as_str().filter(|t| is_slug(t)) {
            Some(t) => a.to = Some(t.to_owned()),
            None => r.leave("to", "it is not a slug"),
        }
    }
    a.state = r.text("state", ITEM_MAX);
    if let Some(changes) = r.get("changes_data") {
        match changes.as_bool() {
            Some(b) => a.changes_data = Some(b),
            None => r.leave("changes_data", "it is not true or false"),
        }
    }
    a.condition = r.text("condition", STEP_MAX);
    r.unknown(&ACTION_FIELDS);
    Ok(a)
}

/// One screen, or `None` with why when what identifies it does not hold.
fn screen(
    v: &Value,
    at: usize,
    slugs: &mut BTreeSet<String>,
    out: &mut Vec<String>,
) -> Option<ScreenObservation> {
    let Some(object) = v.as_object() else {
        out.push(format!("screens[{at}]: not a screen but {}", kind_of(v)));
        return None;
    };
    let slug = match object.get("slug") {
        Some(Value::String(s)) if is_slug(s) => s.clone(),
        Some(Value::String(s)) => {
            out.push(
                FeatureMapError::BadSlug {
                    at,
                    slug: s.clone(),
                }
                .to_string(),
            );
            return None;
        }
        _ => {
            out.push(format!("screens[{at}]: it has no slug"));
            return None;
        }
    };
    if slugs.contains(&slug) {
        out.push(FeatureMapError::DuplicateSlug { at, slug }.to_string());
        return None;
    }
    let Some(reached) = object.get("reached").and_then(Value::as_bool) else {
        out.push(format!(
            "screens[{at}] ({slug}): reached is not true or false"
        ));
        return None;
    };
    let mut s = ScreenObservation::reached(slug.clone());
    let mut r = Reader {
        object,
        who: slug.clone(),
        out,
    };
    if !reached {
        let reason = match r.get("reason") {
            Some(Value::String(why)) if !why.trim().is_empty() => why,
            _ => {
                r.out
                    .push(FeatureMapError::NoReason { at, slug }.to_string());
                return None;
            }
        };
        if count(reason) > TEXT_MAX {
            r.leave(
                "the end of reason",
                format!("it is longer than {TEXT_MAX} characters"),
            );
        }
        s.reached = false;
        s.reason = Some(cut(reason, TEXT_MAX));
        let more: Vec<&str> = SCREEN_FIELDS[3..]
            .iter()
            .copied()
            .filter(|f| match r.get(f) {
                // Empty notes say nothing, on any screen.
                Some(Value::String(n)) if *f == "notes" => !n.trim().is_empty(),
                Some(Value::Array(list)) => !list.is_empty(),
                Some(_) => true,
                None => false,
            })
            .collect();
        for field in more {
            r.leave(
                field,
                "a screen not reached carries only its slug and reason",
            );
        }
        r.unknown(&SCREEN_FIELDS);
        slugs.insert(slug);
        return Some(s);
    }
    if r.get("reason").is_some() {
        r.leave("reason", "it is only for a screen not reached");
    }
    s.title = r.text("title", TITLE_MAX);
    if let Some(kind) = r.get("kind") {
        match kind.as_str().and_then(ScreenKind::parse) {
            Some(k) => s.kind = Some(k),
            None => r.leave("kind", "it is not one of page, record, tab, dialog, form"),
        }
    }
    s.area = r.text("area", AREA_MAX);
    if let Some(parent) = r.get("parent") {
        match parent.as_str().filter(|p| is_slug(p) && *p != slug) {
            Some(p) => s.parent = Some(p.to_owned()),
            None => r.leave("parent", "it is not the slug of another screen"),
        }
    }
    s.step = r.text("step", STEP_MAX);
    if s.step.is_some() && s.parent.is_none() {
        s.step = None;
        r.leave(
            "step",
            "it says how the screen is reached from its parent, and it has none",
        );
    }
    s.url = r.text("url", URL_MAX);
    if s.url.as_deref().is_some_and(|u| !is_app_path(u)) {
        s.url = None;
        r.leave(
            "url",
            "it is not a path from the app's base address: it starts with one /, and holds no \
             space",
        );
    }
    // A menu path is one path: a label that does not hold leaves none of it.
    if let Some(menu) = r.get("menu") {
        let labels: Option<Vec<String>> = menu
            .as_array()
            .map(|list| list.iter().map(|v| label(v, LABEL_MAX)).collect())
            .and_then(Result::ok);
        match labels {
            Some(labels) if labels.len() <= MENU_MAX => s.menu = labels,
            Some(_) => r.leave("menu", format!("it has more than {MENU_MAX} entries")),
            None => r.leave(
                "menu",
                format!("it is not a list of labels of 1 to {LABEL_MAX} characters"),
            ),
        }
    }
    s.summary = r.text("summary", TEXT_MAX);
    match r.get("notes") {
        None => {}
        Some(Value::String(n)) if count(n) > TEXT_MAX => {
            r.leave("notes", format!("it is longer than {TEXT_MAX} characters"));
        }
        Some(Value::String(n)) => s.notes = Some(n.clone()),
        Some(_) => r.leave("notes", "it is not a text"),
    }
    s.fields = r.list("fields", LIST_MAX, |v| label(v, ITEM_MAX));
    let mut labels = BTreeSet::new();
    let mut said = Vec::new();
    s.actions = r.list("actions", LIST_MAX, |v| {
        action(v, &slug, &mut labels, &mut said)
    });
    r.out.append(&mut said);
    s.shortcuts = r.list("shortcuts", LIST_MAX, shortcut);
    s.api = r.list("api", LIST_MAX, api_call);
    s.screenshot = r.text("screenshot", URL_MAX);
    if s.screenshot.as_deref().is_some_and(|n| !is_picture_name(n)) {
        s.screenshot = None;
        r.leave(
            "screenshot",
            "it is not the plain file name of a picture (.png, .jpg, .jpeg, .gif, .webp)",
        );
    }
    r.unknown(&SCREEN_FIELDS);
    slugs.insert(slug);
    Some(s)
}

/// One flow, or `None` with why when its slug or a step does not hold.
fn flow(
    v: &Value,
    at: usize,
    slugs: &mut BTreeSet<String>,
    out: &mut Vec<String>,
) -> Option<FlowObservation> {
    let Some(object) = v.as_object() else {
        out.push(format!("flows[{at}]: not a flow but {}", kind_of(v)));
        return None;
    };
    let slug = match object.get("slug") {
        Some(Value::String(s)) if is_slug(s) => s.clone(),
        Some(Value::String(s)) => {
            out.push(
                FeatureMapError::BadFlowSlug {
                    at,
                    slug: s.clone(),
                }
                .to_string(),
            );
            return None;
        }
        _ => {
            out.push(format!("flows[{at}]: it has no slug"));
            return None;
        }
    };
    if slugs.contains(&slug) {
        out.push(FeatureMapError::DuplicateFlow { at, slug }.to_string());
        return None;
    }
    let steps: Vec<FlowStep> =
        match serde_json::from_value(object.get("steps").cloned().unwrap_or(Value::Null)) {
            Ok(steps) => steps,
            Err(e) => {
                out.push(format!("flows[{at}] ({slug}): its steps do not read: {e}"));
                return None;
            }
        };
    let found = FlowObservation {
        slug: slug.clone(),
        title: None,
        summary: None,
        steps,
    };
    let mut problems = Vec::new();
    found.check(at, &mut problems);
    if !problems.is_empty() {
        out.extend(problems.iter().map(ToString::to_string));
        return None;
    }
    let mut r = Reader {
        object,
        who: format!("flow {slug}"),
        out,
    };
    let title = r.text("title", TITLE_MAX);
    let summary = r.text("summary", TEXT_MAX);
    r.unknown(&["slug", "title", "summary", "steps"]);
    slugs.insert(slug);
    Some(FlowObservation {
        title,
        summary,
        ..found
    })
}

fn kind_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "true or false",
        Value::Number(_) => "a number",
        Value::String(_) => "a text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

impl FeatureMapReport {
    /// What holds of `screens` (a JSON list of screens) and `flows` (a list of flows, when
    /// given), read leniently: see the module. Screens after the first [`MAX_SCREENS`] and
    /// flows after the first [`MAX_FLOWS`] are left out.
    pub fn salvage(screens: &Value, flows: Option<&Value>) -> Salvaged {
        let mut out = Vec::new();
        let Some(list) = screens.as_array() else {
            return Salvaged {
                report: None,
                left_out: vec![format!(
                    "screens is not a list of screens but {}",
                    kind_of(screens)
                )],
            };
        };
        if list.is_empty() {
            out.push(FeatureMapError::NoScreens.to_string());
        }
        let mut slugs = BTreeSet::new();
        let mut kept = Vec::new();
        for (at, v) in list.iter().enumerate() {
            if kept.len() == MAX_SCREENS {
                out.push(format!(
                    "{} screens after the first {MAX_SCREENS}",
                    list.len() - at
                ));
                break;
            }
            kept.extend(screen(v, at, &mut slugs, &mut out));
        }
        let mut walked = Vec::new();
        match flows.filter(|f| !f.is_null()) {
            None => {}
            Some(Value::Array(list)) => {
                let mut slugs = BTreeSet::new();
                for (at, v) in list.iter().enumerate() {
                    if walked.len() == MAX_FLOWS {
                        out.push(format!(
                            "{} flows after the first {MAX_FLOWS}",
                            list.len() - at
                        ));
                        break;
                    }
                    walked.extend(flow(v, at, &mut slugs, &mut out));
                }
            }
            Some(other) => out.push(format!(
                "flows is not a list of flows but {}",
                kind_of(other)
            )),
        }
        let mut report = FeatureMapReport::new(kept).with_flows(walked);
        // What was kept holds; were a rule ever missed above, what breaks it goes too.
        if let Err(errors) = report.validate() {
            let screens: BTreeSet<usize> = errors.iter().filter_map(|e| e.screen()).collect();
            let flows: BTreeSet<usize> = errors.iter().filter_map(|e| e.flow()).collect();
            out.extend(
                errors
                    .iter()
                    .filter(|e| **e != FeatureMapError::NoScreens)
                    .map(ToString::to_string),
            );
            let mut at = 0;
            report.screens.retain(|_| {
                at += 1;
                !screens.contains(&(at - 1))
            });
            let mut at = 0;
            report.flows.retain(|_| {
                at += 1;
                !flows.contains(&(at - 1))
            });
        }
        Salvaged {
            report: report.validate().is_ok().then_some(report),
            left_out: out,
        }
    }

    /// What holds of a file, `feature-map/v1` or `feature-map/v2`, read leniently. A file that
    /// is no report at all (not JSON, another `schema`) holds nothing.
    pub fn salvage_file(bytes: &[u8]) -> Salvaged {
        let nothing = |why: String| Salvaged {
            report: None,
            left_out: vec![format!("not feature-map/v1 or feature-map/v2: {why}")],
        };
        let value: Value = match serde_json::from_slice(bytes) {
            Ok(v) => v,
            Err(e) => return nothing(e.to_string()),
        };
        let Some(object) = value.as_object() else {
            return nothing(format!("the file holds {}", kind_of(&value)));
        };
        match object.get("schema").and_then(Value::as_str) {
            Some("feature-map/v1" | "feature-map/v2") => {}
            Some(other) => {
                return nothing(format!(
                    "schema {other:?}: a report is feature-map/v1 or feature-map/v2"
                ));
            }
            None => return nothing("missing field `schema`".to_owned()),
        }
        let mut salvaged = FeatureMapReport::salvage(
            object.get("screens").unwrap_or(&Value::Null),
            object.get("flows"),
        );
        for field in object.keys() {
            if !["schema", "screens", "flows"].contains(&field.as_str()) {
                salvaged
                    .left_out
                    .push(format!("{field} left out: the format has no such field"));
            }
        }
        salvaged
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_optional_field_that_does_not_hold_is_left_out_and_the_screen_is_kept() {
        // The second live survey's Help screen: one shortcut longer than the format takes.
        let long_keys = "Ctrl+Shift+Alt+".repeat(4);
        let screens = json!([
            { "slug": "help", "reached": true, "title": "Help",
              "shortcuts": [{ "keys": "Ctrl+K", "does": "search" },
                            { "keys": long_keys, "does": "open the palette" }] },
            { "slug": "invoices", "reached": true, "title": "Invoices",
              "area": "a".repeat(AREA_MAX + 1), "url": "https://stage.example.test/invoices",
              "menu": ["Accounting", ""], "summary": 7, "notes": "", "colour": "red",
              "fields": ["Number", "", "Customer"], "api": [{ "method": "GET", "path": "/a?b=1" }],
              "screenshot": "../x.png", "kind": "window", "parent": "invoices",
              "step": "open a row", "reason": "none" },
        ]);
        let Salvaged { report, left_out } = FeatureMapReport::salvage(&screens, None);
        let report = report.unwrap();
        assert_eq!(report.validate(), Ok(()));
        assert_eq!(report.screens.len(), 2);
        assert_eq!(
            report.screens[0].shortcuts,
            [Shortcut {
                keys: "Ctrl+K".to_owned(),
                does: "search".to_owned()
            }]
        );
        let invoices = &report.screens[1];
        assert_eq!(invoices.title.as_deref(), Some("Invoices"));
        assert_eq!(invoices.fields, ["Number", "Customer"]);
        assert_eq!(invoices.notes.as_deref(), Some(""));
        assert_eq!(
            (
                &invoices.area,
                &invoices.url,
                &invoices.summary,
                &invoices.kind
            ),
            (&None, &None, &None, &None)
        );
        assert!(invoices.menu.is_empty() && invoices.api.is_empty());
        assert_eq!(
            left_out,
            [
                "help: 1 of its shortcuts left out: one's keys are longer than 40 characters",
                "invoices: reason left out: it is only for a screen not reached",
                "invoices: kind left out: it is not one of page, record, tab, dialog, form",
                "invoices: area left out: it is longer than 60 characters",
                "invoices: parent left out: it is not the slug of another screen",
                "invoices: step left out: it says how the screen is reached from its parent, \
                 and it has none",
                "invoices: url left out: it is not a path from the app's base address: it \
                 starts with one /, and holds no space",
                "invoices: menu left out: it is not a list of labels of 1 to 60 characters",
                "invoices: summary left out: it is not a text",
                "invoices: 1 of its fields left out: one is empty",
                "invoices: 1 of its api left out: \"/a?b=1\" is not a path: it starts with /, \
                 holds no space and no query",
                "invoices: screenshot left out: it is not the plain file name of a picture \
                 (.png, .jpg, .jpeg, .gif, .webp)",
                "invoices: colour left out: the format has no such field",
            ]
        );
    }

    #[test]
    fn a_screen_is_refused_only_for_what_identifies_it() {
        let screens = json!([
            "not a screen",
            { "reached": true },
            { "slug": "Bad Slug", "reached": true },
            { "slug": "invoices", "reached": true },
            { "slug": "invoices", "reached": true },
            { "slug": "statement" },
            { "slug": "aging", "reached": false },
            { "slug": "ledger", "reached": false, "reason": " " },
            { "slug": "banks", "reached": false, "reason": "the menu has no Banks entry",
              "url": "/banks", "notes": "", "fields": [] },
        ]);
        let Salvaged { report, left_out } = FeatureMapReport::salvage(&screens, None);
        let kept: Vec<(String, bool)> = report
            .unwrap()
            .screens
            .into_iter()
            .map(|s| (s.slug, s.reached))
            .collect();
        assert_eq!(
            kept,
            [("invoices".to_owned(), true), ("banks".to_owned(), false)]
        );
        assert_eq!(
            left_out,
            [
                "screens[0]: not a screen but a text",
                "screens[1]: it has no slug",
                "screens[2]: slug \"Bad Slug\" is not lower-case letters, digits and -, starting \
                 with a letter or digit, at most 64",
                "screens[4]: invoices is named twice",
                "screens[5] (statement): reached is not true or false",
                "screens[6] (aging): a screen not reached says why in reason",
                "screens[7] (ledger): a screen not reached says why in reason",
                "banks: url left out: a screen not reached carries only its slug and reason",
            ]
        );
        // Nothing that holds: no report, and why.
        let none = FeatureMapReport::salvage(&json!([{ "slug": "X", "reached": true }]), None);
        assert_eq!(none.report, None);
        assert_eq!(none.left_out.len(), 1);
        assert_eq!(
            FeatureMapReport::salvage(&json!({ "screens": [] }), None),
            Salvaged {
                report: None,
                left_out: vec!["screens is not a list of screens but an object".to_owned()],
            }
        );
        assert_eq!(
            FeatureMapReport::salvage(&json!([]), None),
            Salvaged {
                report: None,
                left_out: vec!["screens is empty".to_owned()],
            }
        );
    }

    #[test]
    fn an_action_keeps_what_holds_of_it_and_a_flow_with_a_bad_step_is_refused() {
        let screens = json!([{ "slug": "invoices-new", "reached": true, "title": "New invoice",
            "actions": [
                "Export",
                { "label": "Ticket", "kind": "tile", "to": "invoices-new-ticket" },
                { "label": "Save as Draft", "kind": "knob", "to": "The Invoice", "state": "",
                  "changes_data": "yes", "condition": "Customer is disabled until a Branch is chosen",
                  "icon": "disk" },
                { "label": "export" },
                { "kind": "button" },
                { "label": "Import", "stale": "the form has no Import button", "to": "imports" },
                { "label": "Print", "stale": true },
                7,
            ] }]);
        let flows = json!([
            { "slug": "issue-a-ticket-invoice", "title": "Issue a ticket invoice", "walked": 3,
              "steps": [{ "entry": "invoices-new", "action": "Ticket" },
                        { "entry": "invoices-new", "note": "Choose a Branch" }] },
            { "slug": "refund", "title": "Refund", "steps": [{ "entry": "Invoices" }] },
            { "slug": "void", "steps": "open it, void it" },
            { "slug": "issue-a-ticket-invoice", "steps": [{ "entry": "a", "note": "b" }] },
        ]);
        let Salvaged { report, left_out } = FeatureMapReport::salvage(&screens, Some(&flows));
        let report = report.unwrap();
        assert_eq!(report.validate(), Ok(()));
        let actions = &report.screens[0].actions;
        assert_eq!(
            actions.iter().map(|a| a.label.as_str()).collect::<Vec<_>>(),
            ["Export", "Ticket", "Save as Draft", "Import"]
        );
        assert_eq!(actions[1].kind, Some(ActionKind::Tile));
        assert_eq!(
            actions[2],
            ActionObservation {
                condition: Some("Customer is disabled until a Branch is chosen".to_owned()),
                ..ActionObservation::label("Save as Draft")
            }
        );
        assert_eq!(
            actions[3],
            ActionObservation {
                stale: Some("the form has no Import button".to_owned()),
                ..ActionObservation::label("Import")
            }
        );
        assert_eq!(report.flows.len(), 1);
        assert_eq!(report.flows[0].steps.len(), 2);
        assert_eq!(
            left_out,
            [
                "invoices-new: 4 of its actions left out: \"export\" is named twice",
                "invoices-new: action \"Save as Draft\": kind left out: it is not one of menu, \
                 button, tab, tile, row, link, shortcut",
                "invoices-new: action \"Save as Draft\": to left out: it is not a slug",
                "invoices-new: action \"Save as Draft\": state left out: it is empty",
                "invoices-new: action \"Save as Draft\": changes_data left out: it is not true or \
                 false",
                "invoices-new: action \"Save as Draft\": icon left out: the format has no such \
                 field",
                "invoices-new: action \"Import\": to left out: a stale action carries only its \
                 label and why",
                "flow issue-a-ticket-invoice: walked left out: the format has no such field",
                "flows[1] (refund): step 1: entry \"Invoices\" is not a slug",
                "flows[1] (refund): step 1 names no action and says nothing in note",
                "flows[2] (void): its steps do not read: invalid type: string \"open it, void \
                 it\", expected a sequence",
                "flows[3]: issue-a-ticket-invoice is named twice",
            ]
        );
    }

    #[test]
    fn a_report_that_holds_is_kept_as_it_is_and_a_file_of_either_version_reads() {
        let mut form = ScreenObservation::reached("invoices-new-ticket");
        form.title = Some("Ticket".to_owned());
        form.kind = Some(ScreenKind::Form);
        form.parent = Some("invoices-new".to_owned());
        form.step = Some("click the \"Ticket\" tile".to_owned());
        form.actions = vec![ActionObservation {
            kind: Some(ActionKind::Button),
            to: Some("invoices-new".to_owned()),
            state: Some("an item line is added".to_owned()),
            changes_data: Some(false),
            ..ActionObservation::label("Add")
        }];
        let mut gone = ScreenObservation::reached("aging");
        gone.reached = false;
        gone.reason = Some("the menu has no Aging entry".to_owned());
        let report = FeatureMapReport::new(vec![form, gone]).with_flows(vec![FlowObservation {
            slug: "add-a-ticket".to_owned(),
            title: Some("Add a ticket".to_owned()),
            summary: Some("One ticket line on a new invoice.".to_owned()),
            steps: vec![FlowStep {
                entry: "invoices-new-ticket".to_owned(),
                action: Some("Add".to_owned()),
                note: None,
            }],
        }]);
        let file = serde_json::to_vec(&report).unwrap();
        assert_eq!(
            FeatureMapReport::salvage_file(&file),
            Salvaged {
                report: Some(report),
                left_out: Vec::new(),
            }
        );
        // A v1 file with one field too long: the screen stays, in an older runner's format too.
        let v1 = json!({ "schema": "feature-map/v1", "run": 4, "screens": [
            { "slug": "help", "reached": true, "title": "Help", "actions": ["Print"],
              "shortcuts": [{ "keys": "k".repeat(KEYS_MAX + 1), "does": "search" }] }] });
        let salvaged = FeatureMapReport::salvage_file(v1.to_string().as_bytes());
        let kept = salvaged.report.unwrap();
        assert_eq!(kept.screens[0].actions, [ActionObservation::label("Print")]);
        assert_eq!(
            salvaged.left_out,
            [
                "help: 1 of its shortcuts left out: one's keys are longer than 40 characters",
                "run left out: the format has no such field",
            ]
        );
        for (file, why) in [
            ("nothing", "expected ident at line 1 column 2"),
            ("[]", "the file holds a list"),
            (
                r#"{"schema":"feature-map/v3","screens":[]}"#,
                "schema \"feature-map/v3\": a report is feature-map/v1 or feature-map/v2",
            ),
            (r#"{"screens":[]}"#, "missing field `schema`"),
        ] {
            assert_eq!(
                FeatureMapReport::salvage_file(file.as_bytes()),
                Salvaged {
                    report: None,
                    left_out: vec![format!("not feature-map/v1 or feature-map/v2: {why}")],
                },
                "{file}"
            );
        }
    }

    #[test]
    fn more_than_the_format_takes_is_cut_and_said() {
        let fields: Vec<String> = (0..LIST_MAX + 3).map(|n| format!("Field {n}")).collect();
        let screens: Vec<Value> = (0..MAX_SCREENS + 2)
            .map(|n| json!({ "slug": format!("s-{n}"), "reached": true, "fields": fields }))
            .collect();
        let steps: Vec<Value> = (0..crate::feature_map::MAX_STEPS + 1)
            .map(|_| json!({ "entry": "s-0", "note": "wait" }))
            .collect();
        let flows = json!([{ "slug": "long", "steps": steps }]);
        let Salvaged { report, left_out } =
            FeatureMapReport::salvage(&Value::Array(screens), Some(&flows));
        let report = report.unwrap();
        assert_eq!(report.screens.len(), MAX_SCREENS);
        assert_eq!(report.screens[0].fields.len(), LIST_MAX);
        assert!(report.flows.is_empty());
        assert_eq!(left_out.len(), MAX_SCREENS + 2);
        assert_eq!(left_out[0], "s-0: fields cut at 40, 3 left out");
        assert_eq!(left_out[MAX_SCREENS], "2 screens after the first 200");
        assert_eq!(
            left_out[MAX_SCREENS + 1],
            "flows[0] (long): 41 steps; 1 to 40"
        );
    }
}
