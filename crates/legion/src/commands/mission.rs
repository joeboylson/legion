//! `mission`: add, list, read, pause, resume, mark done or finish missions.

use legion_proto::{Action, Deployment, EntryKind, LogFilter, Mission, MissionStatus, Reply, Subject, NAME};

use crate::{
    arguments::MissionAction,
    ask::{item, Item},
    commands::{deployment, show},
    context::{open_deployments, Context},
    live::{present, start},
    pretty::{mission_view, missions_table},
};

pub struct MissionInputs {
    pub title: Option<String>,
    pub text: Option<String>,
    pub file: Option<String>,
    /// The mission's ID, or enough of its end to pick it out.
    pub mission: Option<String>,
    pub watch: bool,
}

/// The deployment a new mission goes to. With none running and a person
/// at the keyboard, it helps start one.
async fn deployment_for_new_mission(ctx: &mut Context, has_named_deployment: bool) -> Result<Deployment, String> {
    if has_named_deployment {
        return ctx.deployment().await;
    }
    let detail = ctx.folder().await?;
    if !open_deployments(&detail).is_empty() || !ctx.ask.is_interactive() {
        return ctx.deployment().await;
    }
    ctx.ask.intro(NAME);
    ctx.ask.note("No deployment is running here yet. Let's start one for this mission.");
    deployment::start(ctx, deployment::DeploymentInputs::none()).await
}

async fn missions(ctx: &mut Context, deployment: &Deployment) -> Result<Vec<Mission>, String> {
    match ctx.send(Action::MissionList {}, Subject::in_deployment(deployment.id.clone())).await? {
        Reply::Missions { missions } => Ok(missions),
        other => Err(format!("unexpected reply: {other:?}")),
    }
}

fn mission_items(missions: &[Mission], wanted: impl Fn(&Mission) -> bool) -> Vec<Item<String>> {
    missions
        .iter()
        .filter(|mission| wanted(mission))
        .map(|mission| item(mission.id.as_str().to_string(), format!("#{} {}", mission.id.tail(), mission.title), format!("{:?}", mission.status).to_lowercase()))
        .collect()
}

/// A pause or resume is an entry on the mission: `entry.post`, as the commander's tools post it.
async fn post(ctx: &mut Context, deployment: &Deployment, kind: EntryKind, mission: String, text: String) -> Result<(), String> {
    let on_mission = Subject::in_deployment(deployment.id.clone()).on_mission(mission);
    show(&ctx.send(Action::EntryPost { kind, to: None, text, answers: None }, on_mission).await?);
    Ok(())
}

pub async fn run(ctx: &mut Context, action: Option<MissionAction>, inputs: MissionInputs, has_named_deployment: bool) -> Result<(), String> {
    let action = ctx.ask.action(action, "legion mission")?;
    if action == MissionAction::Add {
        let deployment = deployment_for_new_mission(ctx, has_named_deployment).await?;
        let title = ctx.ask.text(inputs.title, "Mission title", "Autumn rain haiku", "--title")?;
        let body = ctx.ask.long_text(inputs.text, inputs.file, "What should it get done?", "Details, links, and what done looks like.")?;
        let Reply::Missions { missions: added } = ctx.send(Action::MissionAdd { title, body }, Subject::in_deployment(deployment.id.clone())).await? else { return Err("unexpected reply".into()) };
        let added_tail = added.first().map(|mission| format!("#{} ", mission.id.tail())).unwrap_or_default();
        ctx.ask.outro(&format!("Added mission {added_tail}to {}. `{NAME} status --watch` shows how it's going.", deployment.name));
        return Ok(());
    }
    let deployment = ctx.deployment().await?;
    let all = missions(ctx, &deployment).await?;
    let empty = format!("{} has no missions yet: add one with `{NAME} mission add`", deployment.name);
    match action {
        MissionAction::Add => Ok(()),
        MissionAction::List => {
            let live = start(inputs.watch, ctx.ask.is_interactive())?;
            loop {
                let shown = missions(ctx, &deployment).await?;
                let text = if shown.is_empty() { empty.clone() } else { missions_table(&shown) };
                if !present(live.as_ref(), &text)? {
                    return Ok(());
                }
            }
        }
        MissionAction::Read => {
            let mission_key = ctx.ask.pick(inputs.mission, "Which mission?", mission_items(&all, |_| true), "--mission", &empty)?;
            if !inputs.watch {
                show(&ctx.send(Action::MissionRead {}, Subject::in_deployment(deployment.id).on_mission(mission_key)).await?);
                return Ok(());
            }
            // Watched, it shows where it stands and each step so far, as they come.
            let live = start(true, ctx.ask.is_interactive())?;
            loop {
                let Reply::Mission { mission, .. } = ctx.send(Action::MissionRead {}, Subject::in_deployment(deployment.id.clone()).on_mission(mission_key.clone())).await? else { return Err("unexpected reply".into()) };
                let filter = LogFilter { mission: Some(mission.id.as_str().into()), ..Default::default() };
                let Reply::Entries { entries } = ctx.send(Action::LogRead { filter }, Subject::in_deployment(deployment.id.clone())).await? else { return Err("unexpected reply".into()) };
                if !present(live.as_ref(), &mission_view(&mission, &entries))? {
                    return Ok(());
                }
            }
        }
        MissionAction::Pause => {
            let is_going = |mission: &Mission| matches!(mission.status, MissionStatus::Started | MissionStatus::HandedOff | MissionStatus::Blocked);
            let mission_key = ctx.ask.pick(inputs.mission, "Which mission?", mission_items(&all, is_going), "--mission", "no mission is in progress")?;
            let why = ctx.ask.long_text(inputs.text, inputs.file, "Why pause it?", "Waiting on the design review.")?;
            post(ctx, &deployment, EntryKind::Paused, mission_key, why).await
        }
        MissionAction::Resume => {
            let mission_key = ctx.ask.pick(inputs.mission, "Which mission?", mission_items(&all, |mission| mission.status == MissionStatus::Paused), "--mission", "no mission is paused")?;
            let note = ctx.ask.long_text(inputs.text, inputs.file, "Anything to tell whoever picks it up?", "The review is done: go ahead.")?;
            post(ctx, &deployment, EntryKind::Resumed, mission_key, note).await
        }
        MissionAction::Done => {
            let not_done = |mission: &Mission| mission.status != MissionStatus::Done;
            let mission_key = ctx.ask.pick(inputs.mission, "Which mission?", mission_items(&all, not_done), "--mission", "every mission is done already")?;
            let why = ctx.ask.long_text(inputs.text, inputs.file, "Why is it done?", "The checker handed off to done and it was missed.")?;
            show(&ctx.send(Action::MissionDone { why }, Subject::in_deployment(deployment.id).on_mission(mission_key)).await?);
            Ok(())
        }
        MissionAction::Finish => {
            let mission_key = ctx.ask.pick(inputs.mission, "Which mission?", mission_items(&all, |mission| mission.status == MissionStatus::Done), "--mission", "no mission is done yet")?;
            show(&ctx.send(Action::MissionFinish {}, Subject::in_deployment(deployment.id).on_mission(mission_key)).await?);
            Ok(())
        }
    }
}
