//! `settings set`: the folder's check command and the permission mode its
//! sessions start in.

use legion_proto::{Action, FolderDetail, Reply, Subject};

use crate::{arguments::SettingsAction, ask::item, commands::show, context::Context};

/// Claude Code's permission modes, as a session's settings name them.
pub const PERMISSION_MODES: &[(&str, &str)] = &[
    ("auto", "Claude decides what's safe; asks about the rest"),
    ("acceptEdits", "file edits go ahead; other tools ask"),
    ("manual", "every tool asks"),
    ("bypassPermissions", "nothing asks"),
    ("dontAsk", "refuses what would ask"),
    ("plan", "plans only, changes nothing"),
];
/// The list's choice for leaving the mode as it is.
const KEEP: &str = "keep";

pub fn pick_mode(ctx: &Context, given: Option<String>, prompt: &str, current: Option<&str>) -> Result<Option<String>, String> {
    if given.is_some() || !ctx.ask.is_interactive() {
        return Ok(given);
    }
    let keep_hint = current.map_or("Claude Code's own default".to_string(), |mode| format!("now {mode}"));
    let items = std::iter::once(item(KEEP.to_string(), "Leave it", keep_hint))
        .chain(PERMISSION_MODES.iter().map(|(mode, hint)| item(mode.to_string(), mode, hint)))
        .collect();
    let picked = ctx.ask.pick(None, prompt, items, "--mode", "")?;
    Ok(Some(picked).filter(|mode| mode != KEEP))
}

/// Asks for whichever setting wasn't given and sends `settings.set` when
/// either changes; its reply when it did.
pub async fn set(ctx: &mut Context, detail: &FolderDetail, check: Option<String>, mode: Option<String>) -> Result<Option<Reply>, String> {
    // Left empty, the check stays as it is.
    let placeholder = detail.check.clone().unwrap_or_else(|| "npm test".into());
    let check = ctx.ask.optional_text(check, "The command that checks a mission's work (optional)", &placeholder)?;
    let mode = pick_mode(ctx, mode, "Which permission mode should sessions start in?", detail.permission_mode.as_deref())?;
    if check.is_none() && mode.is_none() {
        return Ok(None);
    }
    ctx.send(Action::SettingsSet { check, permission_mode: mode }, Subject::in_folder(detail.folder.path.clone())).await.map(Some)
}

pub async fn run(ctx: &mut Context, action: Option<SettingsAction>, check: Option<String>, mode: Option<String>) -> Result<(), String> {
    let SettingsAction::Set = ctx.ask.action(action, "legion settings")?;
    let detail = ctx.folder().await?;
    let reply = set(ctx, &detail, check, mode).await?.ok_or("say what to set: --check or --mode")?;
    show(&reply);
    Ok(())
}
