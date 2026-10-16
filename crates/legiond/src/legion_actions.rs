//! What Legion does on its own (check-ins, restarts, notices, handovers)
//! goes through the door as an action from Legion, like anyone else's, so
//! hooks and the record see it.

use std::sync::Arc;

use legion_proto::{Action, ActionResult, Body, Entry, Envelope, NewEntry, Outcome, Reply, Subject, LEGION};

use crate::{daemon::Daemon, door::Cause};

/// What the door answered an action with: its reply, or why it failed.
pub fn reply_of(result: Envelope) -> Result<Reply, String> {
    match result.body {
        Body::Result(ActionResult { outcome: Outcome::Ok(reply), .. }) => Ok(reply),
        Body::Result(ActionResult { outcome: Outcome::Error(error), .. }) => Err(error),
        other => Err(format!("the door answered with a {}", other.type_name())),
    }
}

impl Daemon {
    /// Takes `action` as Legion on this machine, because of `cause` if
    /// anything led to it. No one waits on its result, so watchers are told
    /// of the action itself, and the events it leads to name it as their cause.
    pub fn act_as_legion(self: &Arc<Self>, subject: Subject, action: Action, cause: Option<Cause>) -> Result<Reply, String> {
        let envelope = Envelope { cause: cause.map(Cause::id), ..Envelope::new(self.events.legion_actor(), subject, Body::Action(action)) };
        self.events.send_envelope(envelope.clone());
        reply_of(self.act(envelope))
    }

    /// Adds Legion's own entry to a deployment's log. A failure is also said
    /// in legiond's output, since often no one else would hear of it.
    pub fn post_as_legion(self: &Arc<Self>, deployment_id: &str, entry: NewEntry, cause: Option<Cause>) -> Result<Entry, String> {
        let subject = Subject { deployment: Some(deployment_id.to_string()), mission: entry.mission.clone(), ..Subject::default() };
        let NewEntry { kind, to, text, answers, .. } = entry;
        let posted = match self.act_as_legion(subject, Action::EntryPost { kind, to, text, answers }, cause) {
            Ok(Reply::Entry { entry }) => Ok(entry),
            Ok(other) => Err(format!("posting an entry answered {other:?}")),
            Err(error) => Err(error),
        };
        posted.inspect_err(|error| eprintln!("{LEGION}d: {error}"))
    }
}
