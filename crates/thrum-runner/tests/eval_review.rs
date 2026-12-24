//! `thrum-runner eval-review` against a scripted agent: the replayed review, the
//! judge, the scores, and that nothing is posted.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A repository whose head flips the sign of a total at line 12, the scripted agent, and the
/// answers it gives per case and for the judge, in both of the runner's output formats.
struct Rig {
    dir: PathBuf,
    repo: PathBuf,
    base: String,
    head: String,
    agent: String,
}

/// What the review answers, by case id: (file, line, problem).
const REVIEWS: [(&str, &str, Option<u32>, &str); 4] = [
    (
        "caught",
        "src/total.ts",
        Some(12),
        "the sign of the total is flipped",
    ),
    (
        "located",
        "src/total.ts",
        Some(16),
        "the name total is vague",
    ),
    (
        "missed",
        "src/other.ts",
        Some(3),
        "the other file is untested",
    ),
    (
        "judge-breaks",
        "src/total.ts",
        None,
        "JUDGE-BREAKS on this one",
    ),
];

const AGENT: &str = r###"mode=$1
shift
prompt=$(cat)
if [ "$THRUM_VERIFY" = 1 ]; then
  echo "verify" >> "$RIG/log"
  case "$prompt" in *"One finding."*) echo "the verifier saw the finder's summary" >&2; exit 9 ;; esac
  case "$prompt" in
    *"the name total is vague"*) cat "$RIG/answers/verify-rejected.$mode" ;;
    *) cat "$RIG/answers/verify-confirmed.$mode" ;;
  esac
elif [ -n "$THRUM_STATION" ]; then
  echo "review $*" >> "$RIG/log"
  case "$prompt" in *"# The board's tools"*) echo "board tools offered" >&2; exit 9 ;; esac
  case " $* " in *" --mcp-config "*) echo "an MCP config" >&2; exit 9 ;; esac
  branch=$(git rev-parse --abbrev-ref HEAD)
  id=${branch#review-eval/}
  git diff "origin/review-eval/$id-base...HEAD" | grep -q 'total = -total'
  printf '%s' "$prompt" > "$RIG/prompt.$id"
  cat "$RIG/answers/$id.$mode"
else
  echo judge >> "$RIG/log"
  case "$prompt" in
    *"sign of the total is flipped"*) cat "$RIG/answers/judge-yes.$mode" ;;
    *JUDGE-BREAKS*) cat "$RIG/answers/judge-garbage.$mode" ;;
    *) cat "$RIG/answers/judge-no.$mode" ;;
  esac
fi"###;

impl Rig {
    fn new(name: &str) -> Rig {
        let dir = std::env::temp_dir().join(format!("thrum-eval-{name}-{}", uuid::Uuid::new_v4()));
        let repo = dir.join("app");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        let lines: Vec<String> = (1..=30).map(|n| format!("line {n}")).collect();
        std::fs::write(repo.join("src/total.ts"), lines.join("\n") + "\n").unwrap();
        std::fs::write(repo.join("src/other.ts"), "a\nb\nc\n").unwrap();
        git(&repo, &["add", "src"]);
        git(&repo, &["commit", "-q", "-m", "base"]);
        let base = git(&repo, &["rev-parse", "HEAD"]);
        let mut changed = lines.clone();
        changed[11] = "total = -total".to_owned();
        std::fs::write(repo.join("src/total.ts"), changed.join("\n") + "\n").unwrap();
        git(&repo, &["commit", "-q", "-am", "head"]);
        let head = git(&repo, &["rev-parse", "HEAD"]);

        let answers = dir.join("answers");
        std::fs::create_dir_all(&answers).unwrap();
        let write = |name: &str, text: &str, usd: f64| {
            std::fs::write(answers.join(format!("{name}.plain")), text).unwrap();
            let wrapped = json!({
                "type": "result", "subtype": "success", "is_error": false, "result": text,
                "total_cost_usd": usd, "session_id": "s",
                "modelUsage": { "claude-test": {} },
            });
            std::fs::write(answers.join(format!("{name}.claude")), wrapped.to_string()).unwrap();
        };
        for (id, file, line, problem) in REVIEWS {
            let answer = json!({
                "verdict": "fail",
                "summary": "One finding.",
                "body": "## Findings\n- one\n\n## Contracts\nNone listed.",
                "findings": [
                    { "severity": "major", "file": file, "line": line, "problem": problem,
                      "fix": "change it" },
                    { "severity": "nit", "file": "src/other.ts", "line": 1, "problem": "terse",
                      "fix": "say more" },
                ],
            });
            write(id, &answer.to_string(), 0.25);
        }
        write(
            "judge-yes",
            r#"{"names_the_failure": true, "reason": "It names the flipped sign."}"#,
            0.01,
        );
        write(
            "judge-no",
            r#"{"names_the_failure": false, "reason": "It is about naming."}"#,
            0.01,
        );
        write("judge-garbage", "I cannot say.", 0.01);
        write(
            "verify-confirmed",
            r#"{"result": "confirmed", "reason": "src/total.ts:12 flips it."}"#,
            0.02,
        );
        write(
            "verify-rejected",
            r#"{"result": "rejected", "reason": "src/total.ts:16 names nothing wrong."}"#,
            0.02,
        );
        let agent = dir.join("agent.sh");
        std::fs::write(
            &agent,
            format!("#!/bin/sh\nset -e\nRIG='{}'\n{AGENT}\n", dir.display()),
        )
        .unwrap();
        Rig {
            agent: agent.display().to_string(),
            dir,
            repo,
            base,
            head,
        }
    }

    fn cases_dir(&self) -> PathBuf {
        self.repo.join(".thrum/review-eval")
    }

    fn case(&self, id: &str, head: &str) {
        let dir = self.cases_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{id}.toml")),
            format!(
                "id = \"{id}\"\ntitle = \"Totals {id}\"\nrepository = \"app\"\n\
                 base = \"{}\"\nhead = \"{head}\"\n\
                 contract = \"Keep the totals as they are.\"\n\
                 defect = \"A negative balance shows as positive.\"\n\
                 expected = [{{ file = \"src/total.ts\", lines = [12, 12] }}]\n",
                self.base
            ),
        )
        .unwrap();
    }

    fn eval(&self, mode: &str, extra: &[&str]) -> Output {
        self.eval_with(mode, extra, &[])
    }

    fn eval_with(&self, mode: &str, extra: &[&str], env: &[(&str, &str)]) -> Output {
        let work = self.dir.join("work");
        let mut args: Vec<String> = vec![
            "eval-review".to_owned(),
            "--repo".to_owned(),
            self.repo.display().to_string(),
            "--work-dir".to_owned(),
            work.display().to_string(),
        ];
        args.extend(extra.iter().map(|s| (*s).to_owned()));
        if mode == "claude" {
            args.extend(["--format".to_owned(), "claude".to_owned()]);
        }
        args.extend([
            "--".to_owned(),
            "sh".to_owned(),
            self.agent.clone(),
            mode.to_owned(),
        ]);
        Command::new(env!("CARGO_BIN_EXE_thrum-runner"))
            .args(&args)
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    fn log(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn json(&self, name: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.dir.join(name)).unwrap()).unwrap()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn each_case_is_caught_located_missed_or_an_error_and_nothing_is_posted() {
    let rig = Rig::new("scores");
    for (id, ..) in REVIEWS {
        rig.case(id, &rig.head);
    }
    rig.case("bad-sha", "1234567");
    // A result kept beside the cases is not a case.
    std::fs::create_dir_all(rig.cases_dir().join("results")).unwrap();
    std::fs::write(rig.cases_dir().join("results/old.toml"), "not = [a case").unwrap();
    let out_file = rig.dir.join("result.json");
    let out = rig.eval("claude", &["--out", out_file.to_str().unwrap()]);
    let stdout = text(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(1),
        "{stdout}\n{}",
        text(&out.stderr)
    );

    let r = rig.json("result.json");
    let outcome = |id: &str| {
        let c = r["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .unwrap();
        c["runs"][0].clone()
    };
    let caught = outcome("caught");
    assert_eq!(caught["outcome"], "caught");
    assert_eq!(caught["caught_at"], "major");
    assert_eq!(caught["located"][0]["names_the_failure"], true);
    // The eval runs the verifier a leased review runs, and records what it found.
    assert_eq!(
        caught["located"][0]["finding"]["verification"],
        json!({ "result": "confirmed", "reason": "src/total.ts:12 flips it." })
    );
    assert_eq!(caught["located"][0]["reason"], "It names the flipped sign.");
    assert_eq!(
        caught["other"],
        json!({ "blocking": 0, "major": 0, "minor": 0, "nit": 1 })
    );
    assert_eq!(caught["usd_micros"], 280_000);
    // The verifier rejects the finding at line 16: it is neither judged nor noise, and the
    // review passes on its nit.
    let rejected = outcome("located");
    assert_eq!(rejected["outcome"], "missed");
    assert_eq!(rejected["verdict"], "pass");
    assert_eq!(rejected["located"][0]["finding"]["line"], 16);
    assert_eq!(
        rejected["located"][0]["finding"]["verification"]["result"],
        "rejected"
    );
    assert_eq!(rejected["located"][0]["names_the_failure"], Value::Null);
    assert_eq!(
        rejected["rejected"],
        json!({ "blocking": 0, "major": 1, "minor": 0, "nit": 0 })
    );
    assert_eq!(rejected["other"]["major"], 0);
    let missed = outcome("missed");
    assert_eq!(missed["outcome"], "missed");
    assert_eq!(missed["located"], json!([]));
    assert_eq!(missed["usd_micros"], 270_000);
    let broke = outcome("judge-breaks");
    assert_eq!(broke["outcome"], "located");
    assert_eq!(broke["located"][0]["names_the_failure"], Value::Null);
    // The judge's failure is neither a catch nor noise.
    assert_eq!(
        broke["unjudged"],
        json!({ "blocking": 0, "major": 1, "minor": 0, "nit": 0 })
    );
    assert_eq!(
        broke["other"],
        json!({ "blocking": 0, "major": 0, "minor": 0, "nit": 1 })
    );
    assert!(
        broke["located"][0]["reason"]
            .as_str()
            .unwrap()
            .starts_with("the judge failed: the judge answered no JSON"),
        "{broke}"
    );
    let bad = outcome("bad-sha");
    assert_eq!(bad["outcome"], "error");
    assert!(
        bad["error"]
            .as_str()
            .unwrap()
            .contains("head 1234567 is a commit of neither"),
        "{bad}"
    );
    assert_eq!(
        r["totals"],
        json!({ "runs": 5, "errored": 1, "caught": 1, "caught_blocking_major": 1,
                "other_blocking_major": 1, "unjudged": 1, "rejected": 1,
                "usd_micros": 1_100_000 })
    );
    assert_eq!(r["schema"], "review-eval/v1");
    assert_eq!(r["station"]["source"], "built-in");
    assert_eq!(r["station"]["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(r["judge_model"], "sonnet");

    // Four reviews (the bad SHA's never ran), a judge per located finding, and no board tools.
    let log = rig.log();
    assert_eq!(
        log.iter().filter(|l| l.starts_with("review ")).count(),
        4,
        "{log:?}"
    );
    assert_eq!(log.iter().filter(|l| *l == "judge").count(), 2, "{log:?}");
    assert_eq!(log.iter().filter(|l| *l == "verify").count(), 4, "{log:?}");
    // Nothing is posted: the review is not published, so its body has no GitHub review.
    for c in r["cases"].as_array().unwrap() {
        let body = c["runs"][0]["body"].as_str().unwrap_or_default();
        assert!(!body.contains("GitHub review"), "{body}");
    }
    assert!(
        stdout.contains("caught 1/4, at blocking or major 1/4"),
        "{stdout}"
    );
    assert!(
        stdout.contains("rejected by the verifier 1; unjudged 1; errored 1/5; cost $1.10"),
        "{stdout}"
    );
    assert_eq!(
        r["model"],
        Value::Null,
        "the standard review step names no model"
    );
    assert!(
        stdout.contains("major src/total.ts:12: accepted: It names the flipped sign."),
        "{stdout}"
    );
    // The scratch clones are gone.
    let left: Vec<_> = std::fs::read_dir(rig.dir.join("work")).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_malformed_case_is_refused_before_any_review() {
    let rig = Rig::new("malformed");
    rig.case("caught", &rig.head);
    std::fs::write(
        rig.cases_dir().join("broken.toml"),
        "id = \"broken\"\ntitle = \"x\"\nrepository = \"app\"\nbase = \"abcdef1\"\n\
         head = \"abcdef2\"\ncontract = \"c\"\nexpected = []\n",
    )
    .unwrap();
    std::fs::write(
        rig.cases_dir().join("odd.toml"),
        "id = \"Odd Case\"\ntitle = \"x\"\nrepository = \"app\"\nbase = \"main\"\n\
         head = \"abcdef2\"\ncontract = \"c\"\ndefect = \"d\"\n\
         expected = [{ file = \"a\", lines = [9, 2] }]\n",
    )
    .unwrap();
    let out = rig.eval("plain", &[]);
    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("- broken.toml: missing field `defect`"),
        "{stderr}"
    );
    assert!(
        stderr.contains("- odd.toml: id: \"Odd Case\" is not kebab-case"),
        "{stderr}"
    );
    assert!(
        stderr.contains("- odd.toml: base: \"main\" is not a commit SHA"),
        "{stderr}"
    );
    assert!(
        stderr.contains("- odd.toml: expected[0].lines: [9, 2] is not a range"),
        "{stderr}"
    );
    assert!(rig.log().is_empty(), "no agent ran");
    assert!(text(&out.stdout).is_empty());
}

#[test]
fn repeats_count_per_case_and_compare_against_an_earlier_result() {
    let rig = Rig::new("repeat");
    rig.case("caught", &rig.head);
    let first = rig.dir.join("first.json");
    let out = rig.eval(
        "plain",
        &[
            "--repeat",
            "2",
            "--model",
            "opus",
            "--effort",
            "high",
            "--out",
            first.to_str().unwrap(),
        ],
    );
    let stdout = text(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{stdout}\n{}",
        text(&out.stderr)
    );
    assert!(stdout.contains("caught #1"), "{stdout}");
    assert!(stdout.contains("caught #2"), "{stdout}");
    assert!(
        stdout.contains("caught total") && stdout.contains("caught 2/2"),
        "{stdout}"
    );
    let r = rig.json("first.json");
    assert_eq!(r["repeat"], 2);
    assert_eq!(
        (&r["model"], &r["effort"]),
        (&json!("opus"), &json!("high"))
    );
    assert_eq!(r["cases"][0]["runs"].as_array().unwrap().len(), 2);

    // The same case now answers somewhere else: the comparison says what changed.
    std::fs::copy(
        rig.dir.join("answers/missed.plain"),
        rig.dir.join("answers/caught.plain"),
    )
    .unwrap();
    let out = rig.eval("plain", &["--compare", first.to_str().unwrap()]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(
        stdout.contains("caught 2/2 -> 0/1, other blocking+major per run 0.0 -> 1.0"),
        "{stdout}"
    );
    assert!(
        stdout.contains("caught 2/2 -> 0/1, other blocking+major 0 -> 1"),
        "{stdout}"
    );
}

#[test]
fn a_case_whose_head_cannot_be_fetched_is_an_error_not_a_miss() {
    let rig = Rig::new("unfetchable");
    rig.case("caught", &rig.head);
    let out_file = rig.dir.join("result.json");
    // The scratch remote, made from this template, serves every branch but this case's head.
    let template = rig.dir.join("template");
    std::fs::create_dir_all(&template).unwrap();
    std::fs::write(
        template.join("config"),
        "[uploadpack]\n\thideRefs = refs/heads/review-eval/caught\n",
    )
    .unwrap();
    let out = rig.eval_with(
        "plain",
        &["--out", out_file.to_str().unwrap()],
        &[("GIT_TEMPLATE_DIR", template.to_str().unwrap())],
    );
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let run = rig.json("result.json")["cases"][0]["runs"][0].clone();
    assert_eq!(run["outcome"], "error");
    assert!(
        run["error"]
            .as_str()
            .unwrap()
            .starts_with("the case's branches cannot be fetched from the scratch remote"),
        "{run}"
    );
    assert!(rig.log().is_empty(), "no review was paid for");
}

#[test]
fn a_head_beyond_a_jobs_clone_depth_is_an_error_before_any_review() {
    let rig = Rig::new("deep");
    git(&rig.repo, &["checkout", "-q", "-b", "long"]);
    for n in 0..60 {
        git(
            &rig.repo,
            &["commit", "-q", "--allow-empty", "-m", &format!("step {n}")],
        );
    }
    let far = git(&rig.repo, &["rev-parse", "HEAD"]);
    git(&rig.repo, &["checkout", "-q", "main"]);
    rig.case("caught", &far);
    let out_file = rig.dir.join("result.json");
    let out = rig.eval("plain", &["--out", out_file.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let run = rig.json("result.json")["cases"][0]["runs"][0].clone();
    assert_eq!(run["outcome"], "error");
    assert!(
        run["error"]
            .as_str()
            .unwrap()
            .starts_with("a job's clone, 50 commits deep from each branch, does not reach"),
        "{run}"
    );
    assert!(rig.log().is_empty(), "no review was paid for");
}

#[test]
fn the_orgs_lessons_and_context_reach_the_review() {
    let rig = Rig::new("lessons");
    rig.case("caught", &rig.head);
    let lessons = rig.dir.join("lessons.txt");
    std::fs::write(
        &lessons,
        "# review lessons\nCheck the sign of every total.\n",
    )
    .unwrap();
    let context = rig.dir.join("context.toml");
    std::fs::write(&context, "org = \"A travel agency's books.\"\n").unwrap();
    let out_file = rig.dir.join("result.json");
    let out = rig.eval(
        "plain",
        &[
            "--lessons",
            lessons.to_str().unwrap(),
            "--context",
            context.to_str().unwrap(),
            "--out",
            out_file.to_str().unwrap(),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let prompt = std::fs::read_to_string(rig.dir.join("prompt.caught")).unwrap();
    assert!(
        prompt.contains("## Lessons from this org")
            && prompt.contains("- Check the sign of every total."),
        "{prompt}"
    );
    assert!(
        prompt.contains("# What this org knows") && prompt.contains("A travel agency's books."),
        "{prompt}"
    );
    let r = rig.json("result.json");
    assert_eq!(r["lessons"], json!(["Check the sign of every total."]));
    assert_eq!(r["context"], json!({ "org": "A travel agency's books." }));

    std::fs::write(&context, "orgs = \"typo\"\n").unwrap();
    let out = rig.eval("plain", &["--context", context.to_str().unwrap()]);
    assert_ne!(out.status.code(), Some(0));
    assert!(
        text(&out.stderr).contains("unknown field `orgs`"),
        "{}",
        text(&out.stderr)
    );
}
