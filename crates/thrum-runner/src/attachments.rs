//! The conversation's files, fetched for the agent: each is saved in the job's directory and
//! named in the prompt, so the agent opens it (Claude Code's Read tool shows pictures).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use thrum_protocol::Message;

use crate::client::{Board, Leased};

/// The directory, inside the agent's working directory beside the checkouts, that the
/// conversation's files are saved in.
pub const DIR: &str = "_thrum_attachments";

/// Where each file of the conversation was saved, by message id and position.
pub type Saved = BTreeMap<(i64, usize), PathBuf>;

/// Fetch the files of `messages` not yet in `saved` into `dir`. A file that cannot be fetched
/// is left out and logged; the prompt says so.
pub async fn fetch(
    board: &Board,
    leased: &Leased,
    messages: &[Message],
    dir: &Path,
    saved: &mut Saved,
) {
    for m in messages {
        for (n, f) in m.files.iter().enumerate() {
            if saved.contains_key(&(m.id, n)) {
                continue;
            }
            let safe: String = f
                .name
                .chars()
                .map(|c| {
                    if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let path = dir.join(format!("{}-{n}-{safe}", m.id));
            let fetched = async {
                let bytes = board.message_file(leased, m.id, n).await?;
                tokio::fs::create_dir_all(dir).await?;
                tokio::fs::write(&path, bytes).await?;
                anyhow::Ok(())
            }
            .await;
            match fetched {
                Ok(()) => {
                    saved.insert((m.id, n), path);
                }
                Err(e) => {
                    tracing::warn!(message = m.id, file = %f.name, error = %e, "could not fetch an attachment")
                }
            }
        }
    }
}
