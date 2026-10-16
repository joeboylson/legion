//! An envelope split into the columns the action record is queried and
//! exported by, beside the whole envelope as JSON. Every adapter stores the
//! same columns, so they're worked out here once.

use legion_proto::{Body, Envelope};

use crate::records::RecordedEnvelope;

pub struct EnvelopeColumns {
    pub id: String,
    pub at_ms: i64,
    pub type_name: &'static str,
    pub name: String,
    pub actor_kind: String,
    pub actor_machine: Option<String>,
    pub actor_deployment: Option<String>,
    pub actor_position: Option<String>,
    pub actor_via: Option<String>,
    pub subject_folder: Option<String>,
    pub subject_deployment: Option<String>,
    pub subject_mission: Option<String>,
    pub subject_part: Option<i64>,
    pub subject_position: Option<String>,
    pub cause: Option<String>,
    pub reply_to: Option<String>,
    pub json: serde_json::Value,
}

fn json_error(error: serde_json::Error) -> String {
    format!("envelope as JSON: {error}")
}

pub fn envelope_columns(envelope: &Envelope) -> Result<EnvelopeColumns, String> {
    let json = serde_json::to_value(envelope).map_err(json_error)?;
    let actor_kind = json["actor"]["kind"].as_str().ok_or("an envelope's actor has no kind")?.to_string();
    let reply_to = match &envelope.body {
        Body::Result(result) => result.reply_to.map(|id| id.to_string()),
        Body::Action(_) | Body::Event(_) => None,
    };
    let actor = &envelope.actor;
    let subject = &envelope.subject;
    Ok(EnvelopeColumns {
        id: envelope.id.to_string(),
        at_ms: envelope.at,
        type_name: envelope.body.type_name(),
        name: envelope.body.name(),
        actor_kind,
        actor_machine: actor.machine.clone(),
        actor_deployment: actor.deployment.clone(),
        actor_position: actor.position.clone(),
        actor_via: actor.via.as_ref().map(ToString::to_string),
        subject_folder: subject.folder.clone(),
        subject_deployment: subject.deployment.clone(),
        subject_mission: subject.mission.clone(),
        subject_part: subject.part.map(i64::from),
        subject_position: subject.position.clone(),
        cause: envelope.cause.map(|cause| cause.to_string()),
        reply_to,
        json,
    })
}

/// An envelope read back from the record at its place.
pub fn recorded_envelope(sequence: i64, json: serde_json::Value) -> Result<RecordedEnvelope, String> {
    let envelope = serde_json::from_value(json).map_err(json_error)?;
    Ok(RecordedEnvelope { sequence, envelope })
}

#[cfg(test)]
mod tests {
    use legion_proto::{Action, ActionResult, Actor, Outcome, Reply, Subject, Via};

    use super::*;

    #[test]
    fn a_result_is_split_into_its_columns() {
        let action = Envelope::new(Actor::from_caller(None, Via::Cli), Subject::in_deployment("d").on_part(2), Body::Action(Action::LegionPing {}));
        let body = Body::Result(ActionResult { name: "legion.ping".into(), reply_to: Some(action.id), outcome: Outcome::Ok(Reply::Done) });
        let result = Envelope { cause: Some(action.id), ..Envelope::new(Actor::legion("m"), action.subject.clone(), body) };
        let columns = envelope_columns(&result).unwrap();
        assert_eq!((columns.type_name, columns.name.as_str(), columns.actor_kind.as_str(), columns.actor_machine.as_deref()), ("result", "legion.ping", "legion", Some("m")));
        assert_eq!((columns.subject_deployment.as_deref(), columns.subject_part), (Some("d"), Some(2)));
        assert_eq!(columns.reply_to, Some(action.id.to_string()));
        assert_eq!(columns.cause, Some(action.id.to_string()));
        let read_back = recorded_envelope(7, columns.json.clone()).unwrap();
        assert_eq!((read_back.sequence, read_back.envelope.id), (7, result.id));
    }

    #[test]
    fn an_action_names_how_it_came_in() {
        let action = Envelope::new(Actor::from_caller(None, Via::Control("folder".into())), Subject::default(), Body::Action(Action::LegionPing {}));
        let columns = envelope_columns(&action).unwrap();
        assert_eq!((columns.actor_kind.as_str(), columns.actor_via.as_deref(), columns.reply_to), ("admin", Some("control:folder"), None));
    }
}
