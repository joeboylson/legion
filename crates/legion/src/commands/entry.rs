//! `entry post`: the admin talking to the team, by sending someone a
//! message or answering a question waiting on them.

use legion_proto::{Action, Deployment, Entry, EntryKind, LogFilter, Reply, Subject};

use crate::{
    arguments::EntryAction,
    ask::item,
    commands::{
        session::{running, session_items},
        show,
    },
    context::{open_deployments, Context},
};

pub struct EntryInputs {
    pub to: Option<String>,
    pub question: Option<i64>,
    pub text: Option<String>,
    pub file: Option<String>,
}

/// What the admin posts: a message to someone, or an answer to a question.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Posting {
    Message,
    Answer,
}

fn first_line(text: &str) -> String {
    text.lines().find(|line| !line.trim().is_empty()).unwrap_or("").chars().take(90).collect()
}

async fn open_questions(ctx: &mut Context, deployment: &str) -> Result<Vec<Entry>, String> {
    let filter = LogFilter { open_questions: true, ..Default::default() };
    match ctx.send(Action::LogRead { filter }, Subject::in_deployment(deployment)).await? {
        Reply::Entries { entries } => Ok(entries),
        other => Err(format!("unexpected reply: {other:?}")),
    }
}

/// The deployment to answer in: named, or picked from those with questions
/// waiting, each with how many. In a Legion folder, its own; anywhere else,
/// every one on this machine.
async fn deployment_with_questions(ctx: &mut Context) -> Result<Deployment, String> {
    if ctx.has_named_deployment() {
        return ctx.deployment().await;
    }
    let candidates: Vec<Deployment> = match ctx.folder_key() {
        Ok(_) => open_deployments(&ctx.folder().await?),
        Err(_) => match ctx.send(Action::DeploymentList {}, Subject::default()).await? {
            Reply::Deployments { deployments } => deployments.into_iter().filter(|deployment| deployment.closed_ms.is_none()).collect(),
            other => return Err(format!("unexpected reply: {other:?}")),
        },
    };
    let mut waiting = Vec::new();
    for deployment in candidates {
        let count = open_questions(ctx, &deployment.id).await?.len();
        if count > 0 {
            waiting.push((deployment, count));
        }
    }
    let lines: Vec<String> = waiting.iter().map(|(deployment, count)| format!("{}: {}", deployment.name, questions_label(*count))).collect();
    if !lines.is_empty() {
        ctx.ask.note(format!("Waiting on you:\n{}", lines.join("\n")));
    }
    let items = waiting.iter().map(|(deployment, count)| item(deployment.id.clone(), &deployment.name, questions_label(*count))).collect();
    let id = ctx.ask.pick(None, "Which deployment's questions?", items, "--deployment", "no questions are waiting on you")?;
    waiting.into_iter().map(|(deployment, _)| deployment).find(|deployment| deployment.id == id).ok_or_else(|| format!("no deployment {id}"))
}

fn questions_label(count: usize) -> String {
    match count {
        1 => "1 question".into(),
        count => format!("{count} questions"),
    }
}

async fn answer(ctx: &mut Context, inputs: EntryInputs) -> Result<(), String> {
    let deployment = deployment_with_questions(ctx).await?;
    let entries = open_questions(ctx, &deployment.id).await?;
    let items = entries.iter().map(|entry| item(entry.id, format!("#{} {}", entry.id, first_line(&entry.text)), format!("from {}", entry.from))).collect();
    let number = ctx.ask.pick(inputs.question, "Which question?", items, "--question", "no questions are waiting on you")?;
    if let Some(asked) = entries.iter().find(|entry| entry.id == number) {
        ctx.ask.note(format!("{} asks:\n{}", asked.from, asked.text.trim()));
    }
    let text = ctx.ask.long_text(inputs.text, inputs.file, "Your answer", "yes")?;
    let posted = ctx.send(Action::EntryPost { kind: EntryKind::Answer, to: None, text, answers: Some(number) }, Subject::in_deployment(deployment.id)).await?;
    show(&posted);
    Ok(())
}

async fn send(ctx: &mut Context, inputs: EntryInputs) -> Result<(), String> {
    let deployment = ctx.deployment().await?;
    let sessions = running(ctx, &deployment.id).await?;
    let to = ctx.ask.pick(inputs.to, "Who to?", session_items(&sessions), "--to", "nobody is running in this deployment")?;
    let text = ctx.ask.long_text(inputs.text, inputs.file, &format!("Message for {to}"), "Please check the failing test first.")?;
    let posted = ctx.send(Action::EntryPost { kind: EntryKind::Message, to: Some(to), text, answers: None }, Subject::in_deployment(deployment.id)).await?;
    show(&posted);
    Ok(())
}

pub async fn run(ctx: &mut Context, action: Option<EntryAction>, inputs: EntryInputs) -> Result<(), String> {
    let EntryAction::Post = ctx.ask.action(action, "legion entry")?;
    let posting = match (inputs.to.is_some(), inputs.question.is_some()) {
        (true, _) => Posting::Message,
        (_, true) => Posting::Answer,
        (false, false) => {
            let postings = vec![item(Posting::Message, "Send someone a message", "--to"), item(Posting::Answer, "Answer a question waiting on you", "--question")];
            ctx.ask.pick(None, "What to post?", postings, "--to or --question", "")?
        }
    };
    match posting {
        Posting::Message => send(ctx, inputs).await,
        Posting::Answer => answer(ctx, inputs).await,
    }
}
