//! The arguments a session's `claude` starts with.

use std::path::Path;

use legion_proto::{ENV_POSITION, ENV_DEPLOYMENT, ENV_SOCKET, NAME};
use serde_json::json;

use crate::{
    constants::{legion_tools_rule, LEGION_TOOLS_SUBCOMMAND, SESSION_SETTINGS_JSON},
    harness::HarnessTemplate,
    model_choice::ModelChoice,
    setup::PermissionMode,
};

/// What a session is told and allowed, before Legion adds its own tools.
pub struct LaunchPlan {
    pub position: String,
    pub system_prompt: String,
    pub model_choice: ModelChoice,
    /// The model's harness template; None runs Claude Code.
    pub template: Option<HarnessTemplate>,
    pub permission_mode: Option<PermissionMode>,
    pub allowed_tools: Vec<String>,
    pub disallowed_tools: Vec<String>,
    pub first_prompt: String,
    /// The percentage its conversation hands over at; None for never.
    pub clear_at: Option<u8>,
}

/// The MCP config that gives a session Legion's tools, speaking for its deployment
/// and position.
pub fn legion_tools_config(binary_folder: &Path, socket_path: &Path, deployment_id: &str, position: &str) -> String {
    let command = binary_folder.join(NAME).to_string_lossy().into_owned();
    let environment = json!({
        ENV_DEPLOYMENT: deployment_id,
        ENV_POSITION: position,
        ENV_SOCKET: socket_path.to_string_lossy(),
    });
    let server = json!({ "command": command, "args": [LEGION_TOOLS_SUBCOMMAND], "env": environment });
    json!({ "mcpServers": { NAME: server } }).to_string()
}

/// `system_prompt_file` holds the plan's system prompt. Passed as a file, the
/// prompt stays out of the session's command line, where a `pkill -f` run by
/// any session could match its words and end it.
/// Only Legion's tools and `kept_servers_file`'s servers load
/// (`--strict-mcp-config`): claude.ai's connectors and plugins' servers stay
/// out, since each server's tools fill every session's first turn.
pub fn session_arguments(plan: &LaunchPlan, tools_config: &str, kept_servers_file: Option<&Path>, system_prompt_file: &Path) -> Vec<String> {
    let settings = ["--settings".to_string(), SESSION_SETTINGS_JSON.to_string()];
    let kept_servers = kept_servers_file.map(|path| path.to_string_lossy().into_owned());
    let tools = ["--strict-mcp-config".to_string(), "--mcp-config".to_string(), tools_config.to_string()].into_iter().chain(kept_servers);
    let system_prompt = ["--append-system-prompt-file".to_string(), system_prompt_file.to_string_lossy().into_owned()];
    let allowed = std::iter::once("--allowedTools".to_string())
        .chain(std::iter::once(legion_tools_rule()))
        .chain(plan.allowed_tools.iter().cloned());
    let disallowed: Vec<String> = match plan.disallowed_tools.as_slice() {
        [] => Vec::new(),
        rules => std::iter::once("--disallowedTools".to_string()).chain(rules.iter().cloned()).collect(),
    };
    let model: Vec<String> = plan.model_choice.model.iter().flat_map(|model| ["--model".to_string(), model.clone()]).collect();
    let permission_mode: Vec<String> =
        plan.permission_mode.iter().flat_map(|mode| ["--permission-mode".to_string(), mode.flag_value().to_string()]).collect();
    // A list flag would take the first prompt as one more entry without `--`.
    let first_prompt = ["--".to_string(), plan.first_prompt.clone()];
    settings
        .into_iter()
        .chain(tools)
        .chain(system_prompt)
        .chain(allowed)
        .chain(disallowed)
        .chain(model)
        .chain(permission_mode)
        .chain(first_prompt)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::Value;

    use super::*;
    use crate::model_choice::model_choice;

    fn plan(allowed: &[&str], disallowed: &[&str], model: Option<&str>) -> LaunchPlan {
        LaunchPlan {
            position: "builder".into(),
            system_prompt: "be good".into(),
            model_choice: model_choice(model, &BTreeMap::new()),
            template: None,
            permission_mode: None,
            allowed_tools: allowed.iter().map(|rule| rule.to_string()).collect(),
            disallowed_tools: disallowed.iter().map(|rule| rule.to_string()).collect(),
            first_prompt: "go".into(),
            clear_at: None,
        }
    }

    #[test]
    fn always_allows_legions_tools_and_ends_with_the_prompt() {
        let arguments = session_arguments(&plan(&[], &[], None), "{}", None, Path::new("prompt.md"));
        assert!(arguments.contains(&legion_tools_rule()));
        assert_eq!(arguments[arguments.len() - 2..], ["--".to_string(), "go".to_string()]);
        assert!(!arguments.contains(&"--disallowedTools".to_string()));
        assert!(!arguments.contains(&"--model".to_string()));
    }

    #[test]
    fn the_system_prompt_goes_by_file_not_on_the_command_line() {
        let arguments = session_arguments(&plan(&[], &[], None), "{}", None, Path::new("/prompts/builder.md"));
        let flag_at = arguments.iter().position(|argument| argument == "--append-system-prompt-file").unwrap();
        assert_eq!(arguments[flag_at + 1], "/prompts/builder.md");
        assert!(!arguments.contains(&"be good".to_string()));
    }

    #[test]
    fn operator_rules_and_model_are_passed_on() {
        let arguments = session_arguments(&plan(&["Edit(src/**)"], &["Bash(rm:*)"], Some("haiku")), "{}", None, Path::new("prompt.md"));
        let position_of = |value: &str| arguments.iter().position(|argument| argument == value).unwrap();
        assert!(position_of("Edit(src/**)") > position_of("--allowedTools"));
        assert_eq!(position_of("Bash(rm:*)"), position_of("--disallowedTools") + 1);
        assert_eq!(arguments[position_of("--model") + 1], "haiku");
    }

    #[test]
    fn a_permission_mode_is_passed_on() {
        let with_mode = LaunchPlan { permission_mode: Some(PermissionMode::Auto), ..plan(&[], &[], None) };
        let arguments = session_arguments(&with_mode, "{}", None, Path::new("prompt.md"));
        let flag_at = arguments.iter().position(|argument| argument == "--permission-mode").unwrap();
        assert_eq!(arguments[flag_at + 1], "auto");
        assert!(!session_arguments(&plan(&[], &[], None), "{}", None, Path::new("prompt.md")).contains(&"--permission-mode".to_string()));
    }

    #[test]
    fn skills_from_claude_ai_stay_out_and_tools_come_in() {
        let arguments = session_arguments(&plan(&[], &[], None), "CONFIG", None, Path::new("prompt.md"));
        assert_eq!(arguments[0..5], ["--settings", SESSION_SETTINGS_JSON, "--strict-mcp-config", "--mcp-config", "CONFIG"].map(String::from));
        assert_eq!(arguments[5], "--append-system-prompt-file");
    }

    #[test]
    fn kept_servers_load_from_their_file_beside_legions() {
        let arguments = session_arguments(&plan(&[], &[], None), "CONFIG", Some(Path::new("/prompts/d-builder.mcp.json")), Path::new("prompt.md"));
        assert_eq!(arguments[3..6], ["--mcp-config", "CONFIG", "/prompts/d-builder.mcp.json"].map(String::from));
    }

    #[test]
    fn the_tools_speak_for_the_sessions_deployment_and_position() {
        let config: Value = serde_json::from_str(&legion_tools_config(Path::new("/bin"), Path::new("/data/legiond.sock"), "deployment-1", "builder-2")).unwrap();
        let server = &config["mcpServers"][NAME];
        assert_eq!(server["command"], format!("/bin/{NAME}"));
        assert_eq!(server["args"][0], LEGION_TOOLS_SUBCOMMAND);
        assert_eq!(server["env"][ENV_DEPLOYMENT], "deployment-1");
        assert_eq!(server["env"][ENV_POSITION], "builder-2");
        assert_eq!(server["env"][ENV_SOCKET], "/data/legiond.sock");
    }
}
