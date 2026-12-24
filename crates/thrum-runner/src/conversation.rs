//! A station that talks with the reporter: the agent answers turn by turn, each
//! reply goes to the item's conversation, and the runner waits for the person's next message
//! before the next turn. Claude Code keeps one session for the whole run; a plain agent gets
//! the whole transcript every turn.

use std::path::Path;
use std::time::Duration;

use thrum_protocol::{ActorKind, Message, Verdict};
use tokio::time::Instant;
use uuid::Uuid;

use crate::agent::{self, AgentResult, Answer, Format, Session, StationOutput};
use crate::attachments::{self, Saved};
use crate::client::{Board, Leased};
use crate::prompt;
use crate::run::{RunnerConfig, thinking, uncorrected};

/// The longest one wait for the person asks of the board.
const POLL_SECONDS: u64 = 25;

/// Talk until the agent finishes. The flag says the final answer is the agent's own, whose
/// last message is still to be said ([`farewell`]); a reporter who went quiet or a run out of
/// time already heard the last word.
#[allow(clippy::too_many_arguments)]
pub async fn talk(
    cfg: &RunnerConfig,
    board: &Board,
    leased: &Leased,
    base: &str,
    env: &[(String, String)],
    cwd: &Path,
    session: Uuid,
    mcp: Option<&Path>,
) -> (AgentResult, bool) {
    let job = &leased.job;
    let attachments_dir = &cwd.join(attachments::DIR);
    let conversation = job
        .conversation
        .as_ref()
        .expect("talk is only called for a job with a conversation");
    let deadline = Instant::now() + Duration::from_secs(job.budget.seconds);
    let idle = Duration::from_secs(conversation.idle_seconds);
    let mut transcript: Vec<Message> = conversation.messages.clone();
    let mut seen = transcript.iter().map(|m| m.id).max().unwrap_or(0);
    let mut spent = AgentResult {
        output: Err(String::new()),
        cause: None,
        model: cfg.agent.model.clone(),
        tokens_in: 0,
        tokens_out: 0,
        usd_micros: 0,
    };
    let mut saved = Saved::new();
    attachments::fetch(board, leased, &transcript, attachments_dir, &mut saved).await;
    let mut prompt_text = prompt::conversation(job, base, &transcript, &saved);
    // Why the last answer was not read, once the agent was asked again for its shape: a
    // second such answer in the same turn ends the run.
    let mut unread: Option<String> = None;
    for turn in 0u32.. {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            spent.output = Ok(Answer::Final(handover(&format!(
                "The conversation ran past its time budget of {} s; a person takes it from here.",
                job.budget.seconds
            ))));
            return (spent, false);
        }
        let args = match cfg.agent.format {
            Format::Claude => {
                let mut args = agent::claude_args(
                    job.station.kind,
                    &cfg.allowed,
                    if turn == 0 {
                        Session::Start(session)
                    } else {
                        Session::Resume(session)
                    },
                    thinking(cfg, job),
                );
                // What is left of the conversation's dollars.
                args.extend(crate::run::dollar_budget(crate::run::dollars_left(
                    job,
                    spent.usd_micros,
                )));
                if let Some(config) = mcp {
                    args.extend(agent::mcp_args(
                        job.station.kind,
                        config,
                        &leased.connections.tools,
                    ));
                }
                args
            }
            Format::Plain => Vec::new(),
        };
        let mut env = env.to_vec();
        env.push(("THRUM_TURN".to_owned(), turn.to_string()));
        let r = agent::run(
            &cfg.agent,
            agent::Run {
                prompt: &prompt_text,
                env,
                cwd,
                timeout: left,
                args,
                isolated: false,
            },
        )
        .await;
        spent.tokens_in = spent.tokens_in.saturating_add(r.tokens_in);
        spent.tokens_out = spent.tokens_out.saturating_add(r.tokens_out);
        spent.usd_micros = spent.usd_micros.saturating_add(r.usd_micros);
        if r.model.is_some() {
            spent.model = r.model;
        }
        match r.output {
            Err(_) if r.cause == Some(thrum_protocol::Cause::TimeBudget) => {
                spent.output = Err(format!(
                    "the agent ran past the conversation's budget of {} s and was stopped",
                    job.budget.seconds
                ));
                spent.cause = r.cause;
                return (spent, false);
            }
            Err(reason) => {
                spent.output = Err(reason);
                spent.cause = r.cause;
                return (spent, false);
            }
            Ok(Answer::Final(out)) => {
                // Its last message is said once the answer is known to stand
                // ([`farewell`]): a correction must not say it twice.
                spent.output = Ok(Answer::Final(out));
                return (spent, true);
            }
            Ok(Answer::Unshaped(reason)) => {
                if let Some(first) = unread.take() {
                    spent.output = Err(uncorrected(&[first], &reason));
                    return (spent, false);
                }
                tracing::info!(job = %job.id, %reason, "the answer is not one JSON object; asking once again");
                let ask = prompt::unshaped(&reason, true);
                prompt_text = match cfg.agent.format {
                    Format::Claude => ask,
                    Format::Plain => format!(
                        "{}\n\n{ask}",
                        prompt::conversation(job, base, &transcript, &saved)
                    ),
                };
                unread = Some(reason);
            }
            Ok(Answer::Reply(text)) => {
                unread = None;
                let asked = text.trim().to_owned();
                match board.say(leased, &text).await {
                    Ok(posted) => transcript.push(posted),
                    Err(e) => {
                        spent.output = Err(format!("the board took the job back: {e:#}"));
                        return (spent, false);
                    }
                }
                let heard = match listen(board, leased, &mut seen, idle.min(left)).await {
                    Ok(heard) => heard,
                    Err(e) => {
                        spent.output = Err(format!("the board took the job back: {e:#}"));
                        return (spent, false);
                    }
                };
                if heard.is_empty() {
                    spent.output = Ok(Answer::Final(gone_quiet(&asked, conversation.idle_seconds)));
                    return (spent, false);
                }
                attachments::fetch(board, leased, &heard, attachments_dir, &mut saved).await;
                transcript.extend(heard.iter().cloned());
                prompt_text = match cfg.agent.format {
                    Format::Claude => prompt::turn(&heard, &saved),
                    Format::Plain => prompt::conversation(job, base, &transcript, &saved),
                };
            }
        }
    }
    unreachable!("the turns never run out")
}

/// What people wrote after `seen`, waiting up to `idle` for the first of it.
async fn listen(
    board: &Board,
    leased: &Leased,
    seen: &mut i64,
    idle: Duration,
) -> anyhow::Result<Vec<Message>> {
    let until = Instant::now() + idle;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(Vec::new());
        }
        let wait = left.as_secs().clamp(1, POLL_SECONDS);
        let got = board.messages(leased, *seen, wait).await?;
        if let Some(last) = got.iter().map(|m| m.id).max() {
            *seen = (*seen).max(last);
        }
        let people: Vec<Message> = got
            .into_iter()
            .filter(|m| m.from != ActorKind::Agent)
            .collect();
        if !people.is_empty() {
            return Ok(people);
        }
    }
}

/// The conversation's last message: the final answer's `reply`, else the questions a
/// `needs_human` answer leaves open.
pub async fn farewell(board: &Board, leased: &Leased, out: &StationOutput) {
    if let Some(text) = out.reply.clone().or_else(|| questions_of(out)) {
        if let Err(e) = board.say(leased, &text).await {
            tracing::warn!(error = %e, "the last message did not reach the board");
        }
    }
}

fn questions_of(out: &StationOutput) -> Option<String> {
    if out.verdict != Verdict::NeedsHuman {
        return None;
    }
    thrum_protocol::section_text(&out.body, "Questions").filter(|q| !q.is_empty())
}

/// The reporter went quiet: the open question stays open, and the item waits for them.
fn gone_quiet(question: &str, idle_seconds: u64) -> StationOutput {
    StationOutput {
        verdict: Verdict::NeedsHuman,
        summary: format!(
            "The reporter has not answered for {} minutes; the item waits for them.",
            idle_seconds.div_ceil(60)
        ),
        body: format!(
            "## Questions\n\n{}\n\n## Handover\n\nThe conversation picks up again when the \
             reporter writes.\n",
            question.trim()
        ),
        links: Vec::new(),
        reply: None,
        pull_request: None,
        parts: Vec::new(),
        next: None,
        decisions: Vec::new(),
        findings: Vec::new(),
        previous_findings: Vec::new(),
        duplicate_of: None,
        waits_for: Vec::new(),
        features: Vec::new(),
        feature_map: None,
        feature_results: None,
    }
}

fn handover(reason: &str) -> StationOutput {
    StationOutput {
        verdict: Verdict::NeedsHuman,
        summary: reason.to_owned(),
        body: format!("## Handover\n\n{reason}\n"),
        links: Vec::new(),
        reply: None,
        pull_request: None,
        parts: Vec::new(),
        next: None,
        decisions: Vec::new(),
        findings: Vec::new(),
        previous_findings: Vec::new(),
        duplicate_of: None,
        waits_for: Vec::new(),
        features: Vec::new(),
        feature_map: None,
        feature_results: None,
    }
}
