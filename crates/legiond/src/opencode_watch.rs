//! Keeps each OpenCode session's activity current by asking its server.

use std::{sync::Arc, time::Duration};

use tokio::task::JoinSet;

use legion_proto::LEGION;

use crate::{
    daemon::{ActivityReport, Daemon},
    opencode_context::read_percent,
    opencode_delivery::find_session_id,
    opencode_server::OpenCodeServer,
    opencode_state::{activity_from, ask_server, progress_after, Progress, Reply},
};

struct Question {
    session_id: String,
    server: OpenCodeServer,
    progress: Progress,
    waited: Duration,
    /// Its conversation's ID on that server, if already known.
    opencode_session: Option<String>,
    /// Only a session that hands over at a fullness is asked how full it is.
    wants_percent: bool,
}

/// What the server said about its conversation's fullness.
#[derive(Default)]
struct Fullness {
    opencode_session: Option<String>,
    percent: Option<u8>,
    /// Why the percent couldn't be read.
    problem: Option<String>,
}

/// How full the conversation is, once the server holds one. A failed ask
/// leaves the last percent standing.
async fn read_fullness(question: &Question) -> Fullness {
    if !question.wants_percent {
        return Fullness::default();
    }
    let found = match &question.opencode_session {
        Some(known) => Ok(known.clone()),
        None => find_session_id(&question.server).await,
    };
    let Ok(opencode_session) = found else { return Fullness::default() };
    let (percent, problem) = match read_percent(&question.server, &opencode_session).await {
        Ok(percent) => (percent, None),
        Err(problem) => (None, Some(problem)),
    };
    Fullness { opencode_session: Some(opencode_session), percent, problem }
}

impl Daemon {
    /// Asks every OpenCode session's server, one task each so a hung one
    /// delays no other, with the lock held for neither the asking nor the
    /// applying's slow parts. Each answer goes through the path a Claude
    /// session's reports take.
    pub async fn read_opencode_states(self: Arc<Self>) {
        let questions: Vec<Question> = {
            let state = self.state.lock().unwrap();
            state
                .sessions
                .iter()
                .filter_map(|(session_id, session)| {
                    let server = session.server.clone()?;
                    Some(Question { session_id: session_id.clone(), server, progress: session.server_progress, waited: session.started_at.elapsed(), opencode_session: session.opencode_session.clone(), wants_percent: session.clear_at.is_some() })
                })
                .collect()
        };
        let mut asking = JoinSet::new();
        questions.into_iter().for_each(|question| {
            asking.spawn(async move {
                let reply = ask_server(&question.server, question.progress).await;
                let fullness = match reply {
                    Reply::Answered { has_session: true, .. } => read_fullness(&question).await,
                    _ => Fullness::default(),
                };
                (question, reply, fullness)
            });
        });
        while let Some(Ok((question, reply, fullness))) = asking.join_next().await {
            let applying = self.clone();
            // Applying logs to the store, which blocks.
            let _ = tokio::task::spawn_blocking(move || applying.apply_opencode_reply(question, reply, fullness)).await;
        }
    }

    fn apply_opencode_reply(&self, question: Question, reply: Reply, fullness: Fullness) {
        let activity = activity_from(reply, question.progress, question.waited);
        let progress = progress_after(reply, question.progress);
        match self.state.lock().unwrap().sessions.get_mut(&question.session_id) {
            Some(session) => {
                session.server_progress = progress;
                session.opencode_session = fullness.opencode_session.or(session.opencode_session.take());
                // Said once per kind of trouble, not every few seconds.
                if fullness.problem.is_some() && fullness.problem != session.context_problem {
                    eprintln!("{LEGION}d: can't tell how full {}'s conversation is: {}", question.session_id, fullness.problem.as_deref().unwrap_or_default());
                }
                session.context_problem = fullness.problem;
            }
            None => return,
        }
        let report = ActivityReport { activity, detail: None, addon_version: None, model: None, context_percent: fullness.percent, final_answer: None };
        self.record_activity(&question.session_id, report);
    }
}
