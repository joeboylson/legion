//! An OpenCode session whose last model step filled its model's context past
//! clearAt is asked for a handoff note when its turn ends, and started again
//! with a fresh conversation once the note's turn ends.

mod common;

use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

use common::{argument_after, wait_for, ThrowawayLegion, OPERATOR};

const LIMIT: u64 = 1000;
const HELD: u64 = 900;

fn template() -> String {
    let template = serde_json::json!({
        "name": "fake",
        "command": common::fake_harness(),
        "args": ["--port", "{port}", "--password", "{password}", "--session", "{session}", "--prompt", "{firstPrompt}"],
        "tools": "mcp",
        "toolName": "legion_{tool}",
        "configFile": { "providers": { "{modelProvider}": { "models": { "{model}": { "limit": { "context": LIMIT, "output": 100 } } } } } }
    });
    serde_json::to_string_pretty(&template).unwrap()
}

fn answer(body: &str) -> String {
    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}

/// Plays OpenCode's server: busy while `is_running`, one session, and one finished step that held HELD tokens.
fn serve(port: u16, tag: String, is_running: Arc<AtomicBool>, prompts: Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut raw = vec![0u8; 8192];
            let count = stream.read(&mut raw).unwrap_or(0);
            let request = String::from_utf8_lossy(&raw[..count]).to_string();
            let reply = if request.starts_with("GET /api/session/active") {
                match is_running.load(Ordering::SeqCst) {
                    true => answer(r#"{"data":{"ses_1":{"type":"running"}}}"#),
                    false => answer(r#"{"data":{}}"#),
                }
            } else if request.starts_with("GET /api/session?search=") {
                answer(&format!(r#"{{"data":[{{"id":"ses_1","title":{tag:?}}}]}}"#))
            } else if request.starts_with("GET /api/session/ses_1/message") {
                answer(&format!(r#"{{"data":[{{"type":"idle"}},{{"type":"assistant","tokens":{{"input":{HELD},"output":0,"reasoning":0,"cache":{{"read":0,"write":0}}}}}}]}}"#))
            } else if request.starts_with("POST /api/session/ses_1/prompt ") {
                prompts.lock().unwrap().push(request.clone());
                answer("{}")
            } else {
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
            };
            let _ = stream.write_all(reply.as_bytes());
        }
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_opencode_conversation_is_handed_over_at_clear_at() {
    let mut legion = ThrowawayLegion::start("opencode-handover").await;
    legion.set_up_folder().await;
    let settings_path = legion.setup_file("legion.json");
    let mut settings: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
    settings["models"] = serde_json::json!({ "fake-model": { "harness": "fake", "address": "http://fake:1/v1", "model": "fake-1" } });
    settings["clearAt"] = serde_json::json!(50);
    std::fs::write(&settings_path, settings.to_string()).unwrap();
    std::fs::create_dir_all(legion.setup_file("harnesses")).unwrap();
    std::fs::write(legion.setup_file("harnesses/fake.json"), template()).unwrap();
    let deployment = legion.start_deployment_with_a_mission().await;
    legion.set_operator_model("fake-model").await;
    legion.start_operator(&deployment).await.unwrap();

    let launch = legion.record_of(OPERATOR);
    let port: u16 = argument_after(&launch, "--port").parse().unwrap();
    let is_running = Arc::new(AtomicBool::new(true));
    let prompts = Arc::new(Mutex::new(Vec::new()));
    serve(port, argument_after(&launch, "--session"), is_running.clone(), prompts.clone());

    // The first turn ends: the session is 90% full against a 50% clearAt.
    std::thread::sleep(std::time::Duration::from_secs(4));
    is_running.store(false, Ordering::SeqCst);
    let asked = wait_for(|| prompts.lock().unwrap().iter().find(|request| request.contains("Handoff:")).cloned());
    assert!(asked.contains("Your conversation is 90% full; this squad clears it at 50%."), "{asked}");

    // The note's turn runs and ends: the position starts again, fresh.
    is_running.store(true, Ordering::SeqCst);
    std::thread::sleep(std::time::Duration::from_secs(4));
    is_running.store(false, Ordering::SeqCst);
    let fresh = wait_for(|| Some(legion.record_of(OPERATOR)).filter(|record| record.contains("started you with a fresh conversation")));
    assert_ne!(argument_after(&fresh, "--port"), port.to_string(), "a new server for the new conversation");
}
