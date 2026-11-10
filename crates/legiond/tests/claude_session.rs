//! A folder with no `models` and no harnesses starts Claude Code exactly as
//! it did before harness templates: same arguments, same environment.

mod common;

use common::{ThrowawayLegion, OPERATOR};

const GOLDEN: &str = include_str!("testdata/claude_operator_launch.txt");

#[tokio::test(flavor = "multi_thread")]
async fn claude_starts_as_before() {
    let mut legion = ThrowawayLegion::start("claude").await;
    legion.set_up_folder().await;
    let deployment = legion.start_operator_on_a_mission().await;
    let launch = legion.normalized(&legion.record_of(OPERATOR), &deployment);
    if launch != GOLDEN.trim_end() {
        let path = std::env::temp_dir().join("claude_operator_launch.txt");
        std::fs::write(&path, &launch).unwrap();
        panic!("Claude's launch changed; this run's is in {}", path.display());
    }
}

/// The machine's own MCP servers come along in a file only its owner reads;
/// a folder's `.mcp.json` ones only when legion.json names them.
#[tokio::test(flavor = "multi_thread")]
async fn claude_keeps_the_machines_mcp_servers_and_only_named_folder_ones() {
    let mut legion = ThrowawayLegion::start("claude-mcp").await;
    let user_servers = serde_json::json!({ "mcpServers": { "opie": { "type": "http", "url": "https://opie.example/mcp/" } } });
    std::fs::write(legion.home.join(".claude.json"), user_servers.to_string()).unwrap();
    std::fs::write(legion.repo.join(".mcp.json"), r#"{"mcpServers": {"unasked": {"command": "x"}}}"#).unwrap();
    legion.set_up_folder().await;
    let deployment = legion.start_operator_on_a_mission().await;
    let launch = legion.normalized(&legion.record_of(OPERATOR), &deployment);
    let kept_file = format!("<home>/.local/share/legion/prompts/<deployment>-{OPERATOR}.mcp.json");
    assert!(launch.contains(&format!("arg: --strict-mcp-config\narg: --mcp-config\narg: {{\"mcpServers\":{{\"legion\"")), "{launch}");
    assert!(launch.contains(&format!("\narg: {kept_file}\narg: --append-system-prompt-file")), "{launch}");
    let written = std::fs::read_to_string(legion.data_file(&format!("prompts/{deployment}-{OPERATOR}.mcp.json"))).unwrap();
    assert!(written.contains("opie.example") && !written.contains("unasked"), "{written}");
}
