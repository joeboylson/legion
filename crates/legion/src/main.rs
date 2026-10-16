//! The legion command. Everything it does goes through legiond, except
//! installing the service.
//!
//! Each command does one kind of thing. Whatever it needs and wasn't given
//! as a flag, it asks for in a terminal; without one, it says which flag is
//! missing. Inside a session legiond started, only `mcp` is used.

mod arguments;
mod ask;
mod commands;
mod context;
mod live;
mod mcp_server;
mod pretty;
mod reply_format;
mod service;
mod time_span;

use clap::{CommandFactory, Parser};
use legion_proto::NAME;

use crate::{
    arguments::{CommandLine, ServiceChoice, Top},
    ask::Asker,
    commands::{
        channel::ChannelInputs,
        deployment::DeploymentInputs,
        entry::EntryInputs,
        log::LogInputs,
        mission::MissionInputs,
        operator::OperatorInputs,
        pipeline::PipelineInputs,
        session::SessionInputs,
    },
    context::Context,
};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("{NAME}: {error}");
        std::process::exit(1);
    }
}

fn run_service(action: Option<ServiceChoice>, claude: Option<String>, addon: Option<String>, yes: bool) -> Result<(), String> {
    let ask = Asker::new();
    match ask.action(action, "legion service")? {
        ServiceChoice::Install => {
            let claude = ask.text_or_default(claude, "Which Claude command should sessions run?", "claude")?;
            println!("{}", service::install(claude, addon)?);
        }
        ServiceChoice::Remove => {
            if ask.confirm(yes, &format!("Stop {NAME}d and remove the service? Every session ends."))? {
                println!("{}", service::remove()?);
            }
        }
    }
    Ok(())
}

async fn run() -> Result<(), String> {
    let command_line = CommandLine::parse();
    // On its own, it lists what it can do, the same as --help.
    let Some(command) = command_line.command else {
        return CommandLine::command().print_help().map_err(|error| error.to_string());
    };
    match command {
        Top::Mcp => return mcp_server::serve_tools().await,
        Top::Service { action, claude, addon, yes } => return run_service(action, claude, addon, yes),
        _ => {}
    }
    let has_named_deployment = command_line.deployment.is_some();
    let mut ctx = Context::connect(command_line.folder, command_line.deployment).await?;
    match command {
        Top::Mcp | Top::Service { .. } => Ok(()),
        Top::Status { all, watch } => commands::status::run(&mut ctx, all, watch).await,
        Top::Folder { action, check, mode, yes } => commands::folder::run(&mut ctx, action, check, mode, yes).await,
        Top::Settings { action, check, mode } => commands::settings::run(&mut ctx, action, check, mode).await,
        Top::Operator { action, name, text, file, limit, model, mode, yes } => {
            commands::operator::run(&mut ctx, action, OperatorInputs { name, text, file, limit, model, mode, yes }).await
        }
        Top::Pipeline { action, name, operators, route, file, yes } => commands::pipeline::run(&mut ctx, action, PipelineInputs { name, operators, route, file, yes }).await,
        Top::Deployment { action, pipeline, team, name, yes } => commands::deployment::run(&mut ctx, action, DeploymentInputs { pipeline, team, name, yes }).await,
        Top::Mission { action, title, text, file, mission, watch } => {
            commands::mission::run(&mut ctx, action, MissionInputs { title, text, file, mission, watch }, has_named_deployment).await
        }
        Top::Entry { action, to, question, text, file } => commands::entry::run(&mut ctx, action, EntryInputs { to, question, text, file }).await,
        Top::Session { action, position, key, watch, yes } => commands::session::run(&mut ctx, action, SessionInputs { position, key, watch, yes }).await,
        Top::Log { watch, mission, position, kind, since, export } => commands::log::run(&mut ctx, LogInputs { watch, mission, position, kinds: kind, since, export }).await,
        Top::Channel { action, port, key, address, send, receive, watch, yes } => {
            commands::channel::run(&mut ctx, action, ChannelInputs { port, key, address, send, receive, watch, yes }).await
        }
    }
}
