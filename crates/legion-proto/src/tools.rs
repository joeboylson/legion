//! Legion's tools inside Claude: what each is called, what it takes, who
//! gets it, and the action it becomes. The legion command serves them;
//! legiond names them in each session's prompt. legiond still checks every
//! action against the caller's role; the lists here only keep each session
//! from seeing tools it can't use.

use crate::{role_of_position, Action, EntryKind, LogFilter, Role, Subject, COMMANDER, NAME, PIPELINE_END};
use serde_json::{json, Map, Value};

/// Who gets a tool, by role.
pub type ToolAudience = &'static [Role];

/// Reading the deployment: everyone, the strategist too.
const READERS: ToolAudience = &[Role::Commander, Role::Operator, Role::Strategist];
/// The commander and operators, who do and route the work.
const CREW: ToolAudience = &[Role::Commander, Role::Operator];
const COMMANDER_ONLY: ToolAudience = &[Role::Commander];
/// Reporting on a pipeline step: only the operators doing the steps.
const OPERATORS_ONLY: ToolAudience = &[Role::Operator];
/// Looking at screens: the commander, and the strategist looking for slow work.
const WATCHERS: ToolAudience = &[Role::Commander, Role::Strategist];
/// Writing down what to do differently next run.
const POSTMORTEM_WRITERS: ToolAudience = &[Role::Commander, Role::Strategist];
const STRATEGIST_ONLY: ToolAudience = &[Role::Strategist];

/// Every speed-up suggestion ends with this.
pub const COMMANDER_DECIDES: &str = "This is only a suggestion: the commander has the final say.";

pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub audience: ToolAudience,
    /// Each argument: name, description, and whether it's a number.
    pub arguments: &'static [ToolArgument],
}

pub struct ToolArgument {
    pub name: &'static str,
    pub description: &'static str,
    pub kind: ArgumentKind,
    pub is_required: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ArgumentKind {
    Text,
    Number,
}

const fn required(name: &'static str, kind: ArgumentKind, description: &'static str) -> ToolArgument {
    ToolArgument { name, description, kind, is_required: true }
}

const fn optional(name: &'static str, kind: ArgumentKind, description: &'static str) -> ToolArgument {
    ToolArgument { name, description, kind, is_required: false }
}

use ArgumentKind::{Number, Text};

const MISSION: ToolArgument = required("mission", Text, "The mission's ID, as Legion shows it.");
const ABOUT_MISSION: ToolArgument = optional("mission", Text, "The ID of the mission it's about, if any.");

pub const TOOLS: &[Tool] = &[
    Tool { name: "missions", description: "List the deployment's missions and where each stands.", audience: READERS, arguments: &[] },
    Tool { name: "mission_read", description: "Read a mission.", audience: READERS, arguments: &[MISSION] },
    Tool { name: "sessions", description: "List who's running in the deployment, and what each is doing.", audience: READERS, arguments: &[] },
    Tool {
        name: "log",
        description: "Read the deployment log, or part of it.",
        audience: READERS,
        arguments: &[
            optional("mission", Text, "Only this mission's entries, by its ID."),
            optional("position", Text, "Only entries from or to this position."),
        ],
    },
    Tool {
        name: "callouts",
        description: "Read every callout the team has made in this folder, oldest first.",
        audience: READERS,
        arguments: &[],
    },
    Tool {
        name: "callout",
        description: "Call out a one-line heads-up for everyone working here, like a kitchen calling \"behind\": a gotcha, a slow or flaky command, a file not to touch. Legion records it in the folder's callouts and tells everyone running.",
        audience: READERS,
        arguments: &[required("text", Text, "The heads-up, in one short line.")],
    },
    Tool {
        name: "toolbox",
        description: "List the team's shared tools, or read one tool's text by its file name.",
        audience: READERS,
        arguments: &[optional("tool", Text, "A tool's file name, to read it.")],
    },
    Tool {
        name: "send",
        description: "Message another position in the deployment (commander, planner, builder-2 …).",
        audience: CREW,
        arguments: &[required("to", Text, "The position."), required("text", Text, "The message.")],
    },
    Tool { name: "note", description: "Add a note to the deployment log.", audience: CREW, arguments: &[required("text", Text, "The note."), ABOUT_MISSION] },
    Tool {
        name: "ask",
        description: "Ask the admin a question you can't settle yourself. The answer comes back as a message.",
        audience: CREW,
        arguments: &[required("question", Text, "The question, with your recommendation."), ABOUT_MISSION],
    },
    Tool {
        name: "flag_decision",
        description: "Tell the admin about a choice you made that they may want a say in, such as a design choice or a trade-off, without stopping. Carry on with your choice; if the admin disagrees, their answer comes back as a message. Use ask instead only when you can't go on without an answer.",
        audience: CREW,
        arguments: &[required("decision", Text, "What you chose, the other option, and why."), ABOUT_MISSION],
    },
    Tool {
        name: "share_tool",
        description: "Put a tool you made into the team's toolbox: a script, checker or setup step you or the next operator would otherwise do by hand again. Legion copies it to the shared tools folder, where every mission sees it at once, and tells everyone running.",
        audience: CREW,
        arguments: &[required("file", Text, "The tool's full path."), required("summary", Text, "What it does and how to run it, in one line.")],
    },
    Tool {
        name: "suggest",
        description: "Suggest a mission to the admin. Only the admin creates missions.",
        audience: CREW,
        arguments: &[required("text", Text, "What the mission would do, and why.")],
    },
    Tool {
        name: "handoff",
        description: "Your step is done: hand the mission to whoever the pipeline table names next. Tells the commander.",
        audience: OPERATORS_ONLY,
        arguments: &[MISSION, required("next", Text, "The operator for the next step, or several, comma-separated, when the table names a list."), required("note", Text, "What you did.")],
    },
    Tool {
        name: "part_done",
        description: "Your part of a split mission is built and committed. Legion merges it into the mission and tells the commander. Use this instead of handoff when you're on a part.",
        audience: OPERATORS_ONLY,
        arguments: &[MISSION, required("part", Number, "Your part's number."), required("note", Text, "What you did.")],
    },
    Tool {
        name: "done",
        description: "The mission has reached the end of the pipeline. Tells the commander.",
        audience: OPERATORS_ONLY,
        arguments: &[MISSION, required("summary", Text, "What happened, and anything left open.")],
    },
    Tool {
        name: "blocked",
        description: "The mission can't go on. Tells the commander.",
        audience: OPERATORS_ONLY,
        arguments: &[MISSION, required("reason", Text, "What's blocking it, and what would unblock it.")],
    },
    Tool {
        name: "start",
        description: "Start an operator, on a mission if given. Legion refuses more copies than the operator's limit.",
        audience: COMMANDER_ONLY,
        arguments: &[
            required("operator", Text, "The operator, as named in the pipeline."),
            optional("mission", Text, "The ID of the mission to start it on."),
            optional("part", Number, "The part of a split mission to start it on."),
        ],
    },
    Tool {
        name: "split",
        description: "Split a mission's current step into parts that copies of one operator can work at the same time, each in its own checkout. Only for parts that don't touch the same files. Legion merges each part back into the mission as it's done, and tells you when all are in.",
        audience: COMMANDER_ONLY,
        arguments: &[MISSION, required("parts", Text, "One part per line: what that part does, in a sentence.")],
    },
    Tool {
        name: "stop",
        description: "End a position's session. Takes the position, as the sessions tool lists it, not an operator name.",
        audience: COMMANDER_ONLY,
        arguments: &[required("position", Text, "The position to end, e.g. planner or builder-2.")],
    },
    Tool { name: "screen", description: "Read a position's screen.", audience: WATCHERS, arguments: &[required("position", Text, "The position.")] },
    Tool {
        name: "finish",
        description: "Move the base branch up to a done mission's branch. Anything that doesn't go cleanly goes to the admin.",
        audience: COMMANDER_ONLY,
        arguments: &[MISSION],
    },
    Tool {
        name: "mark_done",
        description: "Mark a mission done when no operator will: Legion logs that you did and why, then finishes it like the finish tool, check included.",
        audience: COMMANDER_ONLY,
        arguments: &[MISSION, required("why", Text, "Why it's done without an operator reporting it.")],
    },
    Tool {
        name: "pause",
        description: "Pause a mission. Tells whoever holds it to stop at the next good point.",
        audience: COMMANDER_ONLY,
        arguments: &[MISSION, required("why", Text, "Why it's paused.")],
    },
    Tool { name: "resume", description: "Resume a paused mission.", audience: COMMANDER_ONLY, arguments: &[MISSION, required("note", Text, "What changed.")] },
    Tool {
        name: "answer",
        description: "Pass the admin's answer back to whoever asked, by the question's entry number.",
        audience: COMMANDER_ONLY,
        arguments: &[required("question_entry", Number, "The question's entry number."), required("text", Text, "The admin's answer.")],
    },
    Tool {
        name: "postmortem",
        description: "Record what to do differently next run: gotchas and learnings, in a few short lines. The next commander and strategist read it.",
        audience: POSTMORTEM_WRITERS,
        arguments: &[required("text", Text, "The postmortem."), ABOUT_MISSION],
    },
    Tool {
        name: "suggest_speedup",
        description: "Suggest one change to the commander that would get the work done sooner, with its pros and cons. The commander decides whether to take it.",
        audience: STRATEGIST_ONLY,
        arguments: &[
            required("suggestion", Text, "The change: what to do, to which mission or operator."),
            required("pros", Text, "What it gains, such as minutes saved or work no longer done twice."),
            required("cons", Text, "What it costs or risks."),
            ABOUT_MISSION,
        ],
    },
    Tool {
        name: "channel_deployments",
        description: "List the other teams you can message: every open deployment on Legions linked to this one by a channel, with its pipeline, operators and what its commander says it does.",
        audience: COMMANDER_ONLY,
        arguments: &[],
    },
    Tool {
        name: "channel_describe",
        description: "Tell the other teams what your team is and can do, in a sentence or two. They see it in channel_deployments.",
        audience: COMMANDER_ONLY,
        arguments: &[required("text", Text, "What your team is and can do.")],
    },
    Tool {
        name: "channel_send",
        description: "Send a message to another team's commander over a channel. The admin may have to approve it first: then Legion says it's held and messages you once it's sent or held back. If the other deployment has closed, the message doesn't get through and Legion tells you.",
        audience: COMMANDER_ONLY,
        arguments: &[required("to", Text, "The team's key, as channel_deployments lists it."), required("text", Text, "The message.")],
    },
];

pub fn tools_for_position(position: &str) -> Vec<&'static Tool> {
    let role = role_of_position(position);
    TOOLS.iter().filter(|tool| tool.audience.contains(&role)).collect()
}

/// How a speed-up suggestion reads when it reaches the commander.
pub fn speedup_text(suggestion: &str, pros: &str, cons: &str) -> String {
    format!("Speed-up suggestion: {suggestion}\nPros: {pros}\nCons: {cons}\n{COMMANDER_DECIDES}")
}

/// The JSON Schema Claude reads for a tool's arguments.
pub fn input_schema(tool: &Tool) -> Value {
    let properties: Map<String, Value> = tool
        .arguments
        .iter()
        .map(|argument| {
            let json_type = match argument.kind {
                ArgumentKind::Text => "string",
                ArgumentKind::Number => "integer",
            };
            (argument.name.to_string(), json!({ "type": json_type, "description": argument.description }))
        })
        .collect();
    let required_names: Vec<&str> = tool.arguments.iter().filter(|argument| argument.is_required).map(|argument| argument.name).collect();
    json!({ "type": "object", "properties": properties, "required": required_names })
}

/// A tool as a shell command: `flag_decision` is `legion flag-decision`.
pub fn command_name(tool: &str) -> String {
    format!("{NAME} {}", tool.replace('_', "-"))
}

pub fn tool_listing(tool: &Tool) -> Value {
    json!({ "name": tool.name, "description": tool.description, "inputSchema": input_schema(tool) })
}

fn text_argument(arguments: &Value, name: &str) -> Result<String, String> {
    arguments.get(name).and_then(Value::as_str).map(str::to_string).ok_or_else(|| format!("{name} is missing"))
}

/// A text argument holding one item per line, blank lines left out.
fn lines_argument(arguments: &Value, name: &str) -> Result<Vec<String>, String> {
    let items: Vec<String> = text_argument(arguments, name)?.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_string).collect();
    if items.is_empty() {
        return Err(format!("{name} has nothing in it"));
    }
    Ok(items)
}

fn optional_number_argument(arguments: &Value, name: &str) -> Result<Option<u64>, String> {
    match arguments.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or_else(|| format!("{name} must be a whole number")),
    }
}

fn number_argument(arguments: &Value, name: &str) -> Result<u64, String> {
    optional_number_argument(arguments, name)?.ok_or_else(|| format!("{name} is missing"))
}

fn part_number(arguments: &Value, name: &str) -> Result<Option<u32>, String> {
    optional_number_argument(arguments, name)?
        .map(|number| u32::try_from(number).map_err(|_| format!("{name} is too large")))
        .transpose()
}

/// legiond works out which mission the text names.
fn mission_key(arguments: &Value) -> Option<String> {
    arguments.get("mission").and_then(Value::as_str).map(str::to_string)
}

fn required_mission(arguments: &Value) -> Result<String, String> {
    text_argument(arguments, "mission")
}

fn post(kind: EntryKind, to: Option<String>, text: String) -> Action {
    Action::EntryPost { kind, to, text, answers: None }
}

/// The action a tool call becomes, and what it's about, in the caller's own deployment.
pub fn action_for_tool_call(name: &str, arguments: &Value, deployment: &str, position: &str) -> Result<(Action, Subject), String> {
    let is_offered = tools_for_position(position).iter().any(|tool| tool.name == name);
    if !is_offered {
        return Err(format!("no tool {name:?} for {position}"));
    }
    let in_deployment = Subject::in_deployment(deployment);
    let about_mission = |mission: Option<String>| Subject { mission, ..in_deployment.clone() };
    let on_mission = || required_mission(arguments).map(|mission| in_deployment.clone().on_mission(mission));
    let at_position = || text_argument(arguments, "position").map(|position| in_deployment.clone().at_position(position));
    let called = match name {
        "missions" => (Action::MissionList {}, in_deployment),
        "mission_read" => (Action::MissionRead {}, on_mission()?),
        "sessions" => (Action::SessionList {}, in_deployment),
        "log" => {
            let filter = LogFilter {
                mission: mission_key(arguments),
                position: arguments.get("position").and_then(Value::as_str).map(str::to_string),
                ..Default::default()
            };
            (Action::LogRead { filter }, in_deployment)
        }
        "send" => (post(EntryKind::Message, Some(text_argument(arguments, "to")?), text_argument(arguments, "text")?), in_deployment),
        "note" => (post(EntryKind::Note, None, text_argument(arguments, "text")?), about_mission(mission_key(arguments))),
        "ask" => (post(EntryKind::Question, None, text_argument(arguments, "question")?), about_mission(mission_key(arguments))),
        "flag_decision" => (post(EntryKind::Decision, None, text_argument(arguments, "decision")?), about_mission(mission_key(arguments))),
        "share_tool" => (Action::ToolShare { file: text_argument(arguments, "file")?, summary: text_argument(arguments, "summary")? }, in_deployment),
        "suggest" => (post(EntryKind::Suggestion, None, text_argument(arguments, "text")?), in_deployment),
        "handoff" => {
            let (next, note) = (text_argument(arguments, "next")?, text_argument(arguments, "note")?);
            // The table ends at done, so a handoff there is the done tool.
            let handoff = match next.trim().eq_ignore_ascii_case(PIPELINE_END) {
                true => post(EntryKind::Done, None, note),
                false => post(EntryKind::Handoff, None, format!("→ {next}: {note}")),
            };
            (handoff, on_mission()?)
        }
        "done" => (post(EntryKind::Done, None, text_argument(arguments, "summary")?), on_mission()?),
        "blocked" => (post(EntryKind::Blocked, None, text_argument(arguments, "reason")?), on_mission()?),
        "start" => {
            let subject = Subject { part: part_number(arguments, "part")?, ..about_mission(mission_key(arguments)) };
            (Action::SessionStart { operator: text_argument(arguments, "operator")?, prompt: None }, subject)
        }
        "split" => (Action::MissionSplit { parts: lines_argument(arguments, "parts")? }, on_mission()?),
        "part_done" => {
            let part = part_number(arguments, "part")?.ok_or("part is missing")?;
            (Action::PartFinish { note: text_argument(arguments, "note")? }, on_mission()?.on_part(part))
        }
        "stop" => (Action::SessionStop {}, at_position()?),
        "screen" => (Action::SessionScreen {}, at_position()?),
        "finish" => (Action::MissionFinish {}, on_mission()?),
        "mark_done" => (Action::MissionDone { why: text_argument(arguments, "why")? }, on_mission()?),
        "pause" => (post(EntryKind::Paused, None, text_argument(arguments, "why")?), on_mission()?),
        "resume" => (post(EntryKind::Resumed, None, text_argument(arguments, "note")?), on_mission()?),
        "answer" => {
            let question = i64::try_from(number_argument(arguments, "question_entry")?).map_err(|_| "question_entry is too large")?;
            (Action::EntryPost { kind: EntryKind::Answer, to: None, text: text_argument(arguments, "text")?, answers: Some(question) }, in_deployment)
        }
        "postmortem" => (post(EntryKind::Postmortem, None, text_argument(arguments, "text")?), about_mission(mission_key(arguments))),
        "callout" => (Action::CalloutAdd { text: text_argument(arguments, "text")? }, in_deployment),
        "callouts" => (Action::CalloutList {}, in_deployment),
        "toolbox" => (Action::ToolboxRead { tool: arguments.get("tool").and_then(Value::as_str).map(str::to_string) }, in_deployment),
        "suggest_speedup" => {
            let text = speedup_text(&text_argument(arguments, "suggestion")?, &text_argument(arguments, "pros")?, &text_argument(arguments, "cons")?);
            (post(EntryKind::Message, Some(COMMANDER.into()), text), about_mission(mission_key(arguments)))
        }
        "channel_deployments" => (Action::ChannelDeployments {}, in_deployment),
        "channel_describe" => (Action::ChannelDescribe { text: text_argument(arguments, "text")? }, in_deployment),
        "channel_send" => (Action::ChannelSend { to: text_argument(arguments, "to")?, text: text_argument(arguments, "text")? }, in_deployment),
        unknown => return Err(format!("no tool {unknown:?}")),
    };
    Ok(called)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(tools: &[&Tool]) -> Vec<&'static str> {
        tools.iter().map(|tool| tool.name).collect()
    }

    #[test]
    fn every_tool_has_a_unique_name_and_maps_to_an_action() {
        let mut all_names = names(&TOOLS.iter().collect::<Vec<_>>());
        all_names.sort();
        all_names.dedup();
        assert_eq!(all_names.len(), TOOLS.len());
        let full_arguments = json!({
            "mission": "BNCD7Q", "position": "builder", "to": "reviewer", "text": "t", "question": "q", "question_entry": 2, "next": "reviewer",
            "note": "n", "summary": "s", "reason": "r", "operator": "builder", "why": "w", "file": "/tools/t.sh",
            "parts": "one\ntwo", "part": 1, "decision": "d", "suggestion": "s", "pros": "p", "cons": "c"
        });
        for tool in TOOLS {
            let caller = match tool.audience[0] {
                Role::Commander => COMMANDER,
                Role::Strategist => crate::STRATEGIST,
                Role::Operator => "builder",
            };
            assert!(action_for_tool_call(tool.name, &full_arguments, "deployment", caller).is_ok(), "{}", tool.name);
        }
    }

    #[test]
    fn operators_dont_see_commander_tools() {
        let operator_tools = names(&tools_for_position("builder"));
        assert!(operator_tools.contains(&"handoff"));
        assert!(!operator_tools.contains(&"start") && !operator_tools.contains(&"postmortem"));
        let commander_tools = names(&tools_for_position(COMMANDER));
        assert!(commander_tools.contains(&"finish"));
        assert!(!commander_tools.contains(&"done") && !commander_tools.contains(&"handoff"));
    }

    #[test]
    fn the_strategist_only_reads_and_suggests() {
        let strategist_tools = names(&tools_for_position(crate::STRATEGIST));
        assert_eq!(strategist_tools, ["missions", "mission_read", "sessions", "log", "callouts", "callout", "toolbox", "screen", "postmortem", "suggest_speedup"]);
        assert!(!names(&tools_for_position("builder")).contains(&"suggest_speedup"));
    }

    #[test]
    fn a_speedup_goes_to_the_commander_with_pros_cons_and_who_decides() {
        let arguments = json!({ "suggestion": "run the checks at once", "pros": "saves 5 minutes", "cons": "two sessions busy", "mission": "bncd7q" });
        let (Action::EntryPost { kind, to, text, .. }, subject) = action_for_tool_call("suggest_speedup", &arguments, "deployment", crate::STRATEGIST).unwrap() else { panic!() };
        assert_eq!((kind, to.as_deref(), subject.mission.as_deref()), (EntryKind::Message, Some(COMMANDER), Some("bncd7q")));
        assert_eq!(text, format!("Speed-up suggestion: run the checks at once\nPros: saves 5 minutes\nCons: two sessions busy\n{COMMANDER_DECIDES}"));
    }

    #[test]
    fn everyone_reads_the_toolbox_and_reads_and_writes_callouts() {
        for position in ["builder", COMMANDER, crate::STRATEGIST] {
            let offered = names(&tools_for_position(position));
            assert!(["toolbox", "callouts", "callout"].iter().all(|tool| offered.contains(tool)), "{position}");
        }
    }

    #[test]
    fn a_tool_not_offered_is_refused() {
        let call = action_for_tool_call("start", &json!({ "operator": "x" }), "deployment", "builder");
        assert!(call.unwrap_err().contains("no tool"));
    }

    #[test]
    fn missing_or_wrong_arguments_are_named() {
        assert_eq!(action_for_tool_call("send", &json!({ "text": "hi" }), "deployment", "builder").unwrap_err(), "to is missing");
        assert_eq!(action_for_tool_call("done", &json!({ "summary": "s" }), "deployment", "builder").unwrap_err(), "mission is missing");
        assert!(action_for_tool_call("part_done", &json!({ "mission": "BNCD7Q", "part": "two", "note": "n" }), "deployment", "builder").unwrap_err().contains("whole number"));
    }

    #[test]
    fn a_handoff_names_the_next_operator() {
        let call = action_for_tool_call("handoff", &json!({ "mission": "BNCD7Q", "next": "reviewer", "note": "built" }), "deployment", "builder").unwrap();
        let (Action::EntryPost { kind, text, .. }, subject) = call else { panic!() };
        assert_eq!((kind, subject.mission.as_deref(), text.as_str()), (EntryKind::Handoff, Some("BNCD7Q"), "→ reviewer: built"));
    }

    #[test]
    fn a_handoff_to_done_is_the_done_tool_with_the_note_as_summary() {
        let call = action_for_tool_call("handoff", &json!({ "mission": "BNCD7Q", "next": " Done ", "note": "all clean" }), "deployment", "checker").unwrap();
        let (Action::EntryPost { kind, text, .. }, subject) = call else { panic!() };
        assert_eq!((kind, subject.mission.as_deref(), text.as_str()), (EntryKind::Done, Some("BNCD7Q"), "all clean"));
    }

    #[test]
    fn only_the_commander_marks_a_mission_done() {
        let arguments = json!({ "mission": "BNCD7Q", "why": "the checker handed off to done" });
        assert!(action_for_tool_call("mark_done", &arguments, "deployment", "builder").is_err());
        let call = action_for_tool_call("mark_done", &arguments, "deployment", COMMANDER).unwrap();
        assert!(matches!(call, (Action::MissionDone { why }, subject) if subject.mission.as_deref() == Some("BNCD7Q") && why == "the checker handed off to done"));
    }

    #[test]
    fn calls_act_in_the_callers_deployment() {
        let call = action_for_tool_call("missions", &json!({}), "deployment-7", "builder").unwrap();
        assert!(matches!(call, (Action::MissionList {}, subject) if subject.deployment.as_deref() == Some("deployment-7")));
    }

    #[test]
    fn schemas_list_required_arguments() {
        let handoff = TOOLS.iter().find(|tool| tool.name == "handoff").unwrap();
        let schema = input_schema(handoff);
        assert_eq!(schema["required"], json!(["mission", "next", "note"]));
        assert_eq!(schema["properties"]["mission"]["type"], "string");
    }

    #[test]
    fn a_tool_runs_as_a_dashed_legion_command() {
        assert_eq!(command_name("flag_decision"), "legion flag-decision");
        assert_eq!(command_name("send"), "legion send");
    }
}
