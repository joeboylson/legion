//! `folder`: add this folder to Legion (setting up `.legion/` in it), read
//! its setup, or remove it from Legion.

use std::path::PathBuf;

use legion_proto::{Action, Reply, Subject, NAME};

use crate::{
    arguments::FolderAction,
    commands::{settings, show},
    context::{find_setup_root, Context},
    pretty::{operators_table, pipelines_table},
};

/// Where `folder add` works: --folder, the Legion folder you're in, or here.
fn add_path(ctx: &Context) -> Result<PathBuf, String> {
    let here = std::env::current_dir().map_err(|error| error.to_string())?;
    match ctx.folder_key() {
        Ok(key) if PathBuf::from(&key).is_absolute() => Ok(PathBuf::from(key)),
        Ok(key) => Ok(here.join(key)),
        Err(_) => Ok(find_setup_root(&here).unwrap_or(here)),
    }
}

pub async fn run(ctx: &mut Context, action: Option<FolderAction>, check: Option<String>, mode: Option<String>, yes: bool) -> Result<(), String> {
    let is_set_up = ctx.folder_key().is_ok();
    let action = match (action, is_set_up) {
        (Some(action), _) => action,
        (None, false) => FolderAction::Add,
        (None, true) => ctx.ask.action(None, "legion folder")?,
    };
    match action {
        FolderAction::Add => add(ctx, check, mode).await,
        FolderAction::Read => {
            let detail = ctx.folder().await?;
            let check = detail.check.as_deref().unwrap_or("none");
            let mode = detail.permission_mode.as_deref().unwrap_or("Claude Code's default");
            println!("{} {}", console::style(&detail.folder.name).bold(), console::style(&detail.folder.path).dim());
            println!("check: {check}   permission mode: {mode}   data: {}\n", detail.outside_folder);
            println!("{}\n{}", pipelines_table(&detail), operators_table(&detail));
            Ok(())
        }
        FolderAction::Remove => {
            let detail = ctx.folder().await?;
            let prompt = format!("Remove {} from Legion? Its .{NAME}/ setup, missions and log stay on disk.", detail.folder.name);
            if !ctx.ask.confirm(yes, &prompt)? {
                return Ok(());
            }
            show(&ctx.send(Action::FolderRemove {}, Subject::in_folder(detail.folder.path.clone())).await?);
            Ok(())
        }
    }
}

async fn add(ctx: &mut Context, check: Option<String>, mode: Option<String>) -> Result<(), String> {
    let path = add_path(ctx)?;
    ctx.ask.intro(NAME);
    let Reply::Folder { folder, created_setup } = ctx.send(Action::FolderAdd {}, Subject::in_folder(path.to_string_lossy())).await? else { return Err("unexpected reply".into()) };
    match created_setup {
        true => ctx.ask.success(format!("Set up .{NAME}/ in {} with a starting team (planner, builder, reviewer). Commit it so others get it.", folder.path)),
        false => ctx.ask.note(format!("{} is set up already; you can change its settings.", folder.name)),
    }
    let detail = ctx.read_folder(&folder.path).await?;
    settings::set(ctx, &detail, check, mode).await?;
    ctx.ask.outro(&format!("Ready. Add operators with `{NAME} operator add`, then a mission with `{NAME} mission add`."));
    Ok(())
}
