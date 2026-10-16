//! Telling watchers what happened: each event goes out as an envelope from
//! Legion on this machine, and into the action record.

use legion_proto::{Actor, Body, Envelope, EventBody, Subject};
use tokio::sync::broadcast;
use ulid::Ulid;

use crate::{
    action_record::RecordQueue,
    constants::{EVENT_BUFFER_SIZE, UNKNOWN_MACHINE_NAME},
};

#[derive(Clone)]
pub struct Events {
    sender: broadcast::Sender<Envelope>,
    /// This machine's name, as the channels' other ends see it.
    machine: String,
    /// Every event is written to the action record as it's sent.
    record: RecordQueue,
}

impl Events {
    pub fn new(machine: String, record: RecordQueue) -> Events {
        let (sender, _) = broadcast::channel(EVENT_BUFFER_SIZE);
        Events { sender, machine, record }
    }

    pub fn machine(&self) -> &str {
        &self.machine
    }

    /// Legion itself, on this machine.
    pub fn legion_actor(&self) -> Actor {
        Actor::legion(&self.machine)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Envelope> {
        self.sender.subscribe()
    }

    /// Tells watchers what happened because of `cause`, and records it; the event's ID.
    pub fn send(&self, event: EventBody, subject: Subject, cause: Option<Ulid>) -> Ulid {
        let envelope = Envelope { cause, ..Envelope::new(self.legion_actor(), subject, Body::Event(event)) };
        let id = envelope.id;
        self.send_envelope(envelope.clone());
        self.record(envelope);
        id
    }

    /// Writes an envelope to the action record, after what was queued before it.
    pub fn record(&self, envelope: Envelope) {
        self.record.add(envelope);
    }

    pub fn send_envelope(&self, envelope: Envelope) {
        // No one watching is fine.
        let _ = self.sender.send(envelope);
    }
}

pub fn machine_name() -> String {
    std::process::Command::new("hostname")
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| UNKNOWN_MACHINE_NAME.into())
}
