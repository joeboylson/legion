//! `session`: stop a session, read its screen, or press a key in it.
//! Sessions are started by their commander, never by hand.

use legion_proto::{Action, Reply, SessionInfo, Subject};

use crate::{
    arguments::SessionAction,
    ask::{item, Item},
    commands::show,
    context::Context,
    live::{present, start},
};

const KEYS: &[(&str, &str)] = &[("enter", "Enter"), ("esc", "Esc"), ("up", "Up arrow"), ("down", "Down arrow"), ("tab", "Tab")];

pub struct SessionInputs {
    pub position: Option<String>,
    pub key: Option<String>,
    pub watch: bool,
    pub yes: bool,
}

pub async fn running(ctx: &mut Context, deployment: &str) -> Result<Vec<SessionInfo>, String> {
    match ctx.send(Action::SessionList {}, Subject::in_deployment(deployment)).await? {
        Reply::Sessions { sessions } => Ok(sessions),
        other => Err(format!("unexpected reply: {other:?}")),
    }
}

pub fn session_items(sessions: &[SessionInfo]) -> Vec<Item<String>> {
    sessions
        .iter()
        .map(|session| {
            let mission = session.mission.as_ref().map(|mission| format!(" on #{}", mission.tail())).unwrap_or_default();
            item(session.position.clone(), &session.position, format!("{}{mission}", session.activity.label()))
        })
        .collect()
}

pub async fn run(ctx: &mut Context, action: Option<SessionAction>, inputs: SessionInputs) -> Result<(), String> {
    let action = ctx.ask.action(action, "legion session")?;
    let deployment = ctx.deployment().await?;
    let sessions = running(ctx, &deployment.id).await?;
    let in_deployment = Subject::in_deployment(deployment.id);
    match action {
        SessionAction::Stop => {
            let position = ctx.ask.pick(inputs.position, "Stop which session?", session_items(&sessions), "--position", "nobody is running")?;
            if !ctx.ask.confirm(inputs.yes, &format!("Stop {position}?"))? {
                return Ok(());
            }
            show(&ctx.send(Action::SessionStop {}, in_deployment.at_position(position)).await?);
            Ok(())
        }
        SessionAction::Screen => {
            let position = ctx.ask.pick(inputs.position, "Whose screen?", session_items(&sessions), "--position", "nobody is running")?;
            let at_position = in_deployment.at_position(position);
            let live = start(inputs.watch, ctx.ask.is_interactive())?;
            loop {
                let Reply::Screen { text, ansi, .. } = ctx.send(Action::SessionScreen {}, at_position.clone()).await? else { return Err("unexpected reply".into()) };
                if !present(live.as_ref(), if live.is_some() { &ansi } else { &text })? {
                    return Ok(());
                }
            }
        }
        SessionAction::Key => {
            let position = ctx.ask.pick(inputs.position, "Which session?", session_items(&sessions), "--position", "nobody is running")?;
            let keys = KEYS.iter().map(|(key, label)| item(key.to_string(), label, "")).collect();
            let key = ctx.ask.pick(inputs.key, "Press which key?", keys, "--key", "")?;
            show(&ctx.send(Action::SessionKey { key }, in_deployment.at_position(position)).await?);
            Ok(())
        }
    }
}
