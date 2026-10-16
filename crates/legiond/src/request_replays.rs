//! An action runs once, however many times it's asked: a caller whose
//! connection dropped asks again with the same envelope ID and gets the first
//! run's result instead of a second run.

use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use legion_proto::{Actor, NAME};
use tokio::sync::OnceCell;
use ulid::Ulid;

/// How many finished calls are kept to answer a repeat.
const MAX_KEPT_CALLS: usize = 256;
/// A repeat comes within one call's retry, so a finished call is kept only briefly.
const MAX_KEPT_AGE: Duration = Duration::from_secs(15 * 60);

/// The actor is part of the key, so one session can't read another's result.
pub type CallKey = (Actor, Ulid);

struct Call<Answer> {
    /// The action's name, so an ID reused for another action is refused rather than given this one's answer.
    name: String,
    answer: Arc<OnceCell<Answer>>,
    asked_at: Instant,
}

pub struct RequestReplays<Answer> {
    calls: Mutex<HashMap<CallKey, Call<Answer>>>,
}

impl<Answer> Default for RequestReplays<Answer> {
    fn default() -> Self {
        RequestReplays { calls: Mutex::default() }
    }
}

/// Forgets finished calls that are old, then the oldest finished ones past the cap.
fn forget_stale<Answer>(calls: &mut HashMap<CallKey, Call<Answer>>, now: Instant) {
    calls.retain(|_, call| !call.answer.initialized() || now.duration_since(call.asked_at) < MAX_KEPT_AGE);
    let excess = calls.len().saturating_sub(MAX_KEPT_CALLS);
    if excess == 0 {
        return;
    }
    let mut finished: Vec<(Instant, CallKey)> = calls.iter().filter(|(_, call)| call.answer.initialized()).map(|(key, call)| (call.asked_at, key.clone())).collect();
    finished.sort_by_key(|(asked_at, _)| *asked_at);
    finished.into_iter().take(excess).for_each(|(_, key)| {
        calls.remove(&key);
    });
}

impl<Answer: Clone + Send + Sync + 'static> RequestReplays<Answer> {
    /// Runs `work` for the first ask of this key; a repeat waits for that run
    /// and gets its answer. The run goes on if the asker goes away. An error
    /// when the run itself failed, or when the ID was first used for another action.
    pub async fn run_once<Work>(&self, key: CallKey, name: &str, work: Work) -> Result<Answer, String>
    where
        Work: Future<Output = Answer> + Send + 'static,
    {
        let answer = {
            let mut calls = self.calls.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let now = Instant::now();
            forget_stale(&mut calls, now);
            let id = key.1;
            let call = calls.entry(key).or_insert_with(|| Call { name: name.to_string(), answer: Arc::default(), asked_at: now });
            if call.name != name {
                return Err(format!("envelope {id} was already sent as {}, so it can't be {name}", call.name));
            }
            call.answer.clone()
        };
        // In its own task so the first run isn't dropped with its asker, which would let a repeat run it again.
        let task = tokio::spawn(async move { answer.get_or_init(|| work).await.clone() });
        task.await.map_err(|error| format!("{NAME}d failed: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use legion_proto::{Caller, Via};

    use super::*;

    fn counting_work(runs: &Arc<AtomicUsize>, delay: Duration) -> impl Future<Output = String> + Send + 'static {
        let runs = runs.clone();
        async move {
            tokio::time::sleep(delay).await;
            format!("run {}", runs.fetch_add(1, Ordering::SeqCst) + 1)
        }
    }

    const NAME_ADD: &str = "mission.add";

    fn admin_key(id: Ulid) -> CallKey {
        (Actor::from_caller(None, Via::Cli), id)
    }

    #[tokio::test]
    async fn a_repeat_after_the_run_gets_the_same_answer() {
        let replays = RequestReplays::default();
        let runs = Arc::new(AtomicUsize::new(0));
        let id = Ulid::new();
        let first = replays.run_once(admin_key(id), NAME_ADD, counting_work(&runs, Duration::ZERO)).await;
        let second = replays.run_once(admin_key(id), NAME_ADD, counting_work(&runs, Duration::ZERO)).await;
        assert_eq!((first, second), (Ok("run 1".into()), Ok("run 1".into())));
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_repeat_while_it_runs_waits_even_if_the_first_asker_left() {
        let replays = Arc::new(RequestReplays::default());
        let runs = Arc::new(AtomicUsize::new(0));
        let id = Ulid::new();
        let first = tokio::spawn({
            let (replays, work) = (replays.clone(), counting_work(&runs, Duration::from_millis(100)));
            async move { replays.run_once(admin_key(id), NAME_ADD, work).await }
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        first.abort();
        let repeat = replays.run_once(admin_key(id), NAME_ADD, counting_work(&runs, Duration::ZERO)).await;
        assert_eq!(repeat, Ok("run 1".into()));
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn another_actor_with_the_same_id_runs_its_own() {
        let replays = RequestReplays::default();
        let runs = Arc::new(AtomicUsize::new(0));
        let id = Ulid::new();
        let session = Actor::from_caller(Some(Caller { deployment: "d".into(), position: "p".into() }), Via::Mcp);
        replays.run_once(admin_key(id), NAME_ADD, counting_work(&runs, Duration::ZERO)).await.unwrap();
        replays.run_once((session, id), NAME_ADD, counting_work(&runs, Duration::ZERO)).await.unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn an_id_reused_for_another_action_is_refused() {
        let replays = RequestReplays::default();
        let runs = Arc::new(AtomicUsize::new(0));
        let id = Ulid::new();
        replays.run_once(admin_key(id), NAME_ADD, counting_work(&runs, Duration::ZERO)).await.unwrap();
        let reused = replays.run_once(admin_key(id), "mission.finish", counting_work(&runs, Duration::ZERO)).await;
        assert!(reused.unwrap_err().contains("already sent as mission.add"));
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn only_finished_calls_are_forgotten() {
        let finished = || Arc::new(OnceCell::new_with(Some(String::new())));
        let now = Instant::now();
        let mut calls: HashMap<CallKey, Call<String>> = (0..MAX_KEPT_CALLS + 3).map(|_| (admin_key(Ulid::new()), Call { name: NAME_ADD.into(), answer: finished(), asked_at: now })).collect();
        let running = admin_key(Ulid::new());
        calls.insert(running.clone(), Call { name: NAME_ADD.into(), answer: Arc::default(), asked_at: now - MAX_KEPT_AGE });
        forget_stale(&mut calls, now);
        assert_eq!(calls.len(), MAX_KEPT_CALLS);
        assert!(calls.contains_key(&running));
    }
}
