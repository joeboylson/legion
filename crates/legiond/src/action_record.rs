//! The action record: every action that changes something, its result, and
//! every event, kept in the store of the deployment it's about, scrubbed of
//! anything that looks like a secret. What's about no deployment (adding a
//! folder, the channels, a deployment already deleted) goes in the machine's
//! own record. Hooks and adapters will read it forward from a saved place.
//!
//! Envelopes reach the record through a queue that one thread writes from,
//! in the order they were sent. Writing takes the state lock and, with
//! Postgres, a trip across the network, and events are sent from code that
//! may hold that lock already; queued, neither delays an action or deadlocks.

use std::{
    iter,
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc,
    },
    thread,
};

use legion_proto::{Body, Envelope, EventBody, MissionId, Subject, LEGION};
use legion_store::{day_of, now_ms, DecisionRecord, Store};

use crate::{
    daemon::{Daemon, State},
    record_retention::{is_record_keeping_due, record_retention, RECORD_SIZE_CAP_BYTES},
    record_scrubbing::scrubbed_envelope,
};

const RECORD_WRITER_THREAD_NAME: &str = "legion-action-record";

/// Where envelopes wait to be written to the record.
#[derive(Clone)]
pub struct RecordQueue {
    sender: Sender<Envelope>,
}

impl RecordQueue {
    /// The queue, and the end its writer reads from.
    pub fn new() -> (RecordQueue, Receiver<Envelope>) {
        let (sender, receiver) = mpsc::channel();
        (RecordQueue { sender }, receiver)
    }

    pub fn add(&self, envelope: Envelope) {
        if let Err(unsent) = self.sender.send(envelope) {
            eprintln!("{LEGION}d: the action record isn't being written; {} {} isn't recorded", unsent.0.body.name(), unsent.0.id);
        }
    }
}

/// The store whose record an envelope about `subject` goes in, and the
/// deployment that record is for: none for the machine's own.
fn record_store_of<'state>(state: &'state State, subject: &Subject) -> (Option<String>, &'state dyn Store) {
    let found_deployment = subject.deployment.as_deref().and_then(|key| state.find_deployment(key).ok());
    let deployment_store = found_deployment.and_then(|(folder_index, deployment)| state.folders[folder_index].store(&deployment.id).ok().map(|store| (Some(deployment.id), store)));
    let machine_store: &dyn Store = state.machine_record.as_ref();
    deployment_store.unwrap_or((None, machine_store))
}

/// Keeps a decision, or how one turned out, in the decisions table too.
/// A decision is kept in its deployment's store; one about none has nowhere to go.
fn keep_decision(store: &dyn Store, deployment_id: Option<String>, envelope: &Envelope) -> Result<(), String> {
    match (&envelope.body, deployment_id) {
        (Body::Event(EventBody::DecisionMade { decision }), Some(deployment)) => store.add_decision(&DecisionRecord {
            id: envelope.id,
            at_ms: envelope.at,
            deployment,
            mission: envelope.subject.mission.clone().map(MissionId::new),
            decision: decision.clone(),
            judgment: None,
            judged_at_ms: None,
        }),
        (Body::Event(EventBody::DecisionJudged { judgment }), Some(_)) => {
            let decision_id = envelope.cause.ok_or("a judgment names the decision it judges as its cause")?;
            store.judge_decision(decision_id, judgment, envelope.at)
        }
        _ => Ok(()),
    }
}

/// Forgets what one store no longer keeps, and moves any reader that hadn't read it yet.
fn keep_store_record(store: &dyn Store, today: i64) -> Result<(), String> {
    let retention = record_retention(&store.record_days()?, &store.reader_places()?, today, RECORD_SIZE_CAP_BYTES);
    let Some(forget_through) = retention.forget_through else { return Ok(()) };
    store.forget_envelopes_through(forget_through)?;
    retention.fallen_behind.iter().try_for_each(|place| store.save_reader_place(place))?;
    let fallen_behind: Vec<&str> = retention.fallen_behind.iter().map(|place| place.reader.as_str()).collect();
    eprintln!("{LEGION}d: forgot the action record through place {forget_through}; fell behind: {fallen_behind:?}");
    Ok(())
}

impl Daemon {
    /// Writes queued envelopes to the record from now on, on a thread of its own.
    pub fn start_action_record(self: &Arc<Self>, queued: Receiver<Envelope>) -> Result<(), String> {
        let writing_daemon = self.clone();
        thread::Builder::new()
            .name(RECORD_WRITER_THREAD_NAME.into())
            .spawn(move || queued.iter().for_each(|envelope| writing_daemon.write_to_record(&envelope)))
            .map(|_| ())
            .map_err(|error| format!("can't start writing the action record: {error}"))
    }

    /// A record that can't be written is said in legiond's output; the action stands.
    fn write_to_record(&self, envelope: &Envelope) {
        let written = scrubbed_envelope(envelope).and_then(|scrubbed| {
            let state = self.state.lock().unwrap();
            let (deployment_id, store) = record_store_of(&state, &scrubbed.subject);
            store.append_envelope(deployment_id.as_deref(), &scrubbed)?;
            keep_decision(store, deployment_id, &scrubbed)
        });
        if let Err(error) = written {
            eprintln!("{LEGION}d: couldn't record {} {}: {error}", envelope.body.name(), envelope.id);
        }
    }

    /// Keeps every store's record to its limits, once a day.
    pub fn keep_action_records(&self) {
        let now = now_ms();
        let mut state = self.state.lock().unwrap();
        if !is_record_keeping_due(state.record_kept_ms, now) {
            return;
        }
        state.record_kept_ms = Some(now);
        let machine_store: &dyn Store = state.machine_record.as_ref();
        let folder_stores = state.folders.iter().flat_map(|folder| folder.stores());
        folder_stores.chain(iter::once(machine_store)).for_each(|store| {
            if let Err(error) = keep_store_record(store, day_of(now)) {
                eprintln!("{LEGION}d: couldn't keep the action record to its limits: {error}");
            }
        });
    }
}
