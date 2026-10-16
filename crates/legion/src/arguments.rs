//! The legion command's arguments. Each command does one kind of thing; the
//! word after it picks what to do (it asks when left out), and each input
//! has one flag. Whatever isn't given is asked for, in a terminal.
//! `legion <noun> <verb>` sends the action `<noun>.<verb>` (docs/actions.md).

use clap::{Parser, Subcommand, ValueEnum};
use legion_proto::ENV_DEPLOYMENT;

#[derive(Parser)]
#[command(name = "legion", about = "Run Legion. Each command asks for what you leave out; q quits live views.")]
pub struct CommandLine {
    /// Another Legion folder than the one you're in, by name or path.
    #[arg(long, global = true)]
    pub folder: Option<String>,
    /// The deployment, by name or ID, when the folder runs more than one.
    #[arg(long, global = true, env = ENV_DEPLOYMENT)]
    pub deployment: Option<String>,
    /// What to do; every command is listed without one.
    #[command(subcommand)]
    pub command: Option<Top>,
}

#[derive(Subcommand)]
pub enum Top {
    /// What's going on in this Legion: deployments, sessions, missions and questions.
    Status {
        /// Every Legion folder on this machine, not just this one.
        #[arg(long)]
        all: bool,
        /// Keep it on screen, updated every 2 seconds.
        #[arg(long)]
        watch: bool,
    },
    /// Add this folder to Legion (setting it up), read its setup, or remove it.
    Folder {
        action: Option<FolderAction>,
        /// The command that checks a mission's work, such as `npm test`.
        #[arg(long)]
        check: Option<String>,
        /// The permission mode sessions start in: acceptEdits, auto, bypassPermissions, manual, dontAsk or plan.
        #[arg(long)]
        mode: Option<String>,
        #[arg(long, short)]
        yes: bool,
    },
    /// Set the folder's check command and the permission mode its sessions start in.
    Settings {
        action: Option<SettingsAction>,
        /// The command that checks a mission's work, such as `npm test`; empty takes it away.
        #[arg(long)]
        check: Option<String>,
        /// The permission mode sessions start in: acceptEdits, auto, bypassPermissions, manual, dontAsk or plan.
        #[arg(long)]
        mode: Option<String>,
    },
    /// Add, set, define, remove or list operators.
    Operator {
        action: Option<OperatorAction>,
        #[arg(long)]
        name: Option<String>,
        /// What it does.
        #[arg(long, conflicts_with = "file")]
        text: Option<String>,
        /// What it does, from a file; without this or --text, define opens it in your editor.
        #[arg(long)]
        file: Option<String>,
        /// How many copies may run at once.
        #[arg(long)]
        limit: Option<u32>,
        /// opus, sonnet, haiku, or default.
        #[arg(long)]
        model: Option<String>,
        /// The permission mode its sessions start in.
        #[arg(long)]
        mode: Option<String>,
        #[arg(long, short)]
        yes: bool,
    },
    /// Add, edit, remove or list pipelines.
    Pipeline {
        action: Option<PipelineAction>,
        #[arg(long)]
        name: Option<String>,
        /// Its operators, comma-separated, in order for an in-order route.
        #[arg(long, value_delimiter = ',')]
        operators: Option<Vec<String>>,
        #[arg(long)]
        route: Option<Route>,
        /// For edit: the pipeline's new text, from a file; without it, edit opens the pipeline in your editor.
        #[arg(long)]
        file: Option<String>,
        #[arg(long, short)]
        yes: bool,
    },
    /// Start, list, rename, repipe (change its pipeline), close, reopen or delete deployments.
    Deployment {
        action: Option<DeploymentAction>,
        /// The pipeline to run, or for repipe to move to; `none` for no pipeline, where the commander picks who goes next.
        #[arg(long)]
        pipeline: Option<String>,
        /// With no pipeline, the team, comma-separated, when it isn't every operator.
        #[arg(long, value_delimiter = ',')]
        team: Option<Vec<String>>,
        /// The deployment's name; for rename, its new name.
        #[arg(long)]
        name: Option<String>,
        #[arg(long, short)]
        yes: bool,
    },
    /// Add, list, read, pause, resume, mark done or finish missions.
    Mission {
        action: Option<MissionAction>,
        #[arg(long)]
        title: Option<String>,
        /// The mission, or the note for a pause or resume, or why it is marked done.
        #[arg(long, conflicts_with = "file")]
        text: Option<String>,
        /// The same, from a file.
        #[arg(long)]
        file: Option<String>,
        /// The mission's ID, or enough of its end to pick it out, as Legion shows it.
        #[arg(long)]
        mission: Option<String>,
        /// Keep it on screen, updated every 2 seconds: the list, or one mission's way through its statuses.
        #[arg(long)]
        watch: bool,
    },
    /// Post to the deployment log: send someone a message, or answer a question waiting on you.
    Entry {
        action: Option<EntryAction>,
        /// A message's running position, such as commander or builder-2.
        #[arg(long, conflicts_with = "question")]
        to: Option<String>,
        /// The entry number of the question it answers.
        #[arg(long)]
        question: Option<i64>,
        #[arg(long, conflicts_with = "file")]
        text: Option<String>,
        #[arg(long)]
        file: Option<String>,
    },
    /// Stop a session, read its screen, or press a key in it.
    Session {
        action: Option<SessionAction>,
        /// A running position, such as builder-2.
        #[arg(long)]
        position: Option<String>,
        /// enter, esc, up, down or tab.
        #[arg(long)]
        key: Option<String>,
        /// Keep the screen on view, updated as it changes.
        #[arg(long)]
        watch: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// The deployment log.
    Log {
        /// Keep showing new entries as they land.
        #[arg(long)]
        watch: bool,
        /// Only this mission's entries, by its ID or enough of its end to pick it out.
        #[arg(long)]
        mission: Option<String>,
        /// Entries from or to this position.
        #[arg(long)]
        position: Option<String>,
        /// Only these kinds, comma-separated, such as question,answer.
        #[arg(long, value_delimiter = ',')]
        kind: Vec<String>,
        /// Only entries this recent: 30m, 2h, 1d.
        #[arg(long)]
        since: Option<String>,
        /// Write it to a file instead: .md for Markdown, anything else for JSON lines.
        #[arg(long)]
        export: Option<String>,
    },
    /// Link this Legion with others: see, open, close or subscribe to channels, and set permissions.
    Channel {
        action: Option<ChannelAction>,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        key: Option<String>,
        /// host:port
        #[arg(long)]
        address: Option<String>,
        /// off, ask or free.
        #[arg(long)]
        send: Option<String>,
        /// off, ask or free.
        #[arg(long)]
        receive: Option<String>,
        #[arg(long)]
        watch: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// Install or remove the background service.
    Service {
        action: Option<ServiceChoice>,
        /// The Claude command sessions run with.
        #[arg(long)]
        claude: Option<String>,
        /// The add-on folder; legiond's own without it.
        #[arg(long)]
        addon: Option<String>,
        #[arg(long, short)]
        yes: bool,
    },
    /// Serve Legion's tools to the Claude session legiond started this in.
    #[command(hide = true)]
    Mcp,
}

/// An action word: its name on the command line, and how the menu says it.
pub trait Choice: ValueEnum + Clone + Eq {
    fn label(&self) -> &'static str;
    fn every() -> Vec<Self> {
        Self::value_variants().to_vec()
    }
    fn word(&self) -> String {
        self.to_possible_value().map(|value| value.get_name().to_string()).unwrap_or_default()
    }
}

macro_rules! choices {
    ($name:ident { $($variant:ident => $label:expr),+ $(,)? }) => {
        #[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name { $($variant),+ }
        impl Choice for $name {
            fn label(&self) -> &'static str {
                match self { $($name::$variant => $label),+ }
            }
        }
    };
}

choices!(FolderAction { Add => "Add this folder to Legion, setting it up", Read => "Show its operators, pipelines and settings", Remove => "Remove this folder from Legion" });
choices!(SettingsAction { Set => "Set the check command and the permission mode" });
choices!(OperatorAction {
    Add => "Add an operator",
    Set => "Set an operator's copies, model or permission mode",
    Define => "Change what an operator does",
    Remove => "Remove an operator",
    List => "List the operators",
});
choices!(PipelineAction { Add => "Add a pipeline", Edit => "Edit a pipeline's file", Remove => "Remove a pipeline", List => "List the pipelines" });
choices!(DeploymentAction {
    Start => "Start a deployment",
    List => "List the deployments",
    Rename => "Rename a deployment",
    Repipe => "Move a deployment to another pipeline",
    Close => "Close a deployment",
    Reopen => "Reopen a closed deployment",
    Delete => "Delete a closed deployment for good",
});
choices!(MissionAction {
    Add => "Add a mission",
    List => "List the missions",
    Read => "Read a mission",
    Pause => "Pause a mission",
    Resume => "Resume a paused mission",
    Done => "Mark a mission done, and finish it",
    Finish => "Finish a done mission",
});
choices!(EntryAction { Post => "Send a message, or answer a question" });
choices!(SessionAction { Stop => "Stop a session", Screen => "Read a session's screen", Key => "Press a key in a session" });
choices!(ChannelAction {
    Status => "Show the channels",
    Open => "Host a channel",
    Close => "Stop hosting the channel",
    Subscribe => "Subscribe to another Legion's channel",
    Unsubscribe => "Unsubscribe from a channel",
    Permissions => "Set a deployment's channel permissions: whether it can send and receive",
    Log => "Show what the channels carried",
});
choices!(ServiceChoice { Install => "Install the service and start it", Remove => "Stop the service and remove it" });
choices!(Route { Commander => "No set order: after each step the commander picks who goes next", InOrder => "In order: each operator passes to the next" });
