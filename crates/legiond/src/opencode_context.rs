//! How full an OpenCode session's conversation is: the size of the last
//! prompt its server saw against the model's context limit, which the
//! session's own config file gives, else the server's own model list.

use serde_json::Value;

use crate::{
    constants::{OPENCODE_MESSAGES_PAGE, OPENCODE_MODELS_PATH, OPENCODE_SESSIONS_PATH},
    opencode_server::{get, OpenCodeServer},
};

/// The context limit of the model the config names, if it has one.
pub fn context_limit(config: &str, provider: &str, model: &str) -> Option<u64> {
    let config: Value = serde_json::from_str(config).ok()?;
    config.pointer(&format!("/providers/{provider}/models/{model}/limit/context"))?.as_u64().filter(|limit| *limit > 0)
}

/// What the server holds for a model, for a config that gives no limit.
fn context_limit_in(body: &str, provider: &str, model: &str) -> Result<u64, String> {
    let reply: Value = serde_json::from_str(body).map_err(|error| format!("not JSON: {error}"))?;
    let models = reply.get("data").and_then(Value::as_array).ok_or("no data list")?;
    models
        .iter()
        .find(|entry| entry.get("providerID").and_then(Value::as_str) == Some(provider) && entry.get("id").and_then(Value::as_str) == Some(model))
        .and_then(|entry| entry.pointer("/limit/context")?.as_u64())
        .filter(|limit| *limit > 0)
        .ok_or_else(|| format!("no context limit for {provider}/{model}"))
}

fn count(tokens: &Value, path: &str) -> u64 {
    tokens.pointer(path).and_then(Value::as_u64).unwrap_or(0)
}

/// The newest finished model step: what it held, and the model it ran on.
#[derive(Debug, PartialEq, Eq)]
struct Step {
    provider: Option<String>,
    model: Option<String>,
    held: u64,
}

/// What a step held: its prompt, cached or not, and what it wrote, which the
/// next prompt carries.
fn tokens_held(tokens: &Value) -> u64 {
    ["/input", "/output", "/cache/read", "/cache/write"].iter().map(|path| count(tokens, path)).sum()
}

/// From a page of messages, newest first. A step still running has used
/// nothing yet, so it is skipped; None before any step has finished.
fn last_step_in(body: &str) -> Result<Option<Step>, String> {
    let reply: Value = serde_json::from_str(body).map_err(|error| format!("not JSON: {error}"))?;
    let messages = reply.get("data").and_then(Value::as_array).ok_or("no data list")?;
    let text = |message: &Value, path: &str| message.pointer(path).and_then(Value::as_str).map(str::to_string);
    Ok(messages
        .iter()
        .filter(|message| message.get("type").and_then(Value::as_str) == Some("assistant"))
        .filter_map(|message| Some((message, tokens_held(message.get("tokens")?))))
        .find(|(_, held)| *held > 0)
        .map(|(message, held)| Step { provider: text(message, "/model/providerID"), model: text(message, "/model/id"), held }))
}

fn percent_of(held: u64, limit: u64) -> u8 {
    (held.saturating_mul(100) / limit).min(100) as u8
}

/// The percentage the newest finished step filled. The session's config
/// limit wins; without one the server is asked what it plans around.
pub async fn read_percent(server: &OpenCodeServer, opencode_session: &str) -> Result<Option<u8>, String> {
    let path = format!("{OPENCODE_SESSIONS_PATH}/{opencode_session}/message?limit={OPENCODE_MESSAGES_PAGE}");
    let Some(step) = last_step_in(&get(server, &path).await?)? else { return Ok(None) };
    let limit = match server.context_limit {
        Some(limit) => limit,
        None => {
            let (provider, model) = step.provider.as_deref().zip(step.model.as_deref()).ok_or("the step names no model")?;
            context_limit_in(&get(server, OPENCODE_MODELS_PATH).await?, provider, model)?
        }
    };
    Ok(Some(percent_of(step.held, limit)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opencode_testing::{fake_server, ok};

    const CONFIG: &str = r#"{"providers":{"spark-big":{"models":{"qwen":{"limit":{"context":131072,"output":8192}},"plain":{"name":"plain"}}}}}"#;
    const MODELS: &str = r#"{"data":[{"id":"qwen","providerID":"other","limit":{"context":1000}},{"id":"qwen","providerID":"spark-big","limit":{"context":131072}}]}"#;

    #[test]
    fn the_limit_comes_from_the_models_entry() {
        assert_eq!(context_limit(CONFIG, "spark-big", "qwen"), Some(131072));
        assert_eq!(context_limit(CONFIG, "spark-big", "plain"), None);
        assert_eq!(context_limit(CONFIG, "other", "qwen"), None);
        assert_eq!(context_limit("nope", "spark-big", "qwen"), None);
        assert_eq!(context_limit(r#"{"providers":{"p":{"models":{"m":{"limit":{"context":0}}}}}}"#, "p", "m"), None);
    }

    #[test]
    fn the_servers_models_give_a_limit_by_provider_and_model() {
        assert_eq!(context_limit_in(MODELS, "spark-big", "qwen"), Ok(131072));
        assert!(context_limit_in(MODELS, "spark-big", "other").is_err());
        assert!(context_limit_in("<html>", "a", "b").is_err());
    }

    fn step(input: u64, output: u64, read: u64, write: u64) -> String {
        format!(r#"{{"type":"assistant","model":{{"id":"qwen","providerID":"spark-big"}},"tokens":{{"input":{input},"output":{output},"reasoning":0,"cache":{{"read":{read},"write":{write}}}}}}}"#)
    }

    fn held_in(body: &str) -> Option<u64> {
        last_step_in(body).unwrap().map(|step| step.held)
    }

    #[test]
    fn the_newest_finished_step_is_the_one_read() {
        let body = format!(r#"{{"data":[{{"type":"idle"}},{},{}]}}"#, step(60000, 5536, 0, 0), step(10, 10, 0, 0));
        assert_eq!(held_in(&body), Some(65536));
    }

    #[test]
    fn cached_prompt_tokens_count_too() {
        assert_eq!(held_in(&format!(r#"{{"data":[{}]}}"#, step(1000, 0, 60000, 4536))), Some(65536));
    }

    #[test]
    fn a_step_still_running_is_skipped_and_none_yet_is_none() {
        assert_eq!(held_in(&format!(r#"{{"data":[{},{}]}}"#, step(0, 0, 0, 0), step(13107, 0, 0, 0))), Some(13107));
        assert_eq!(held_in(r#"{"data":[{"type":"user"}]}"#), None);
    }

    #[test]
    fn the_percent_is_whole_and_never_past_a_hundred() {
        assert_eq!(percent_of(65536, 131072), 50);
        assert_eq!(percent_of(13107, 131072), 9);
        assert_eq!(percent_of(500, 100), 100);
    }

    #[test]
    fn a_reply_that_isnt_a_message_list_is_an_error() {
        assert!(last_step_in("<html>").is_err());
        assert!(last_step_in(r#"{"error":"x"}"#).is_err());
    }

    fn server_with(limit: Option<u64>, replies: Vec<Option<String>>) -> (OpenCodeServer, std::thread::JoinHandle<Vec<String>>) {
        let (server, serving) = fake_server(replies);
        (OpenCodeServer { context_limit: limit, ..server }, serving)
    }

    #[tokio::test]
    async fn a_config_limit_needs_only_the_messages() {
        let (server, serving) = server_with(Some(131072), vec![ok(&format!(r#"{{"data":[{}]}}"#, step(65536, 0, 0, 0)))]);
        assert_eq!(read_percent(&server, "ses_1").await, Ok(Some(50)));
        let requests = serving.join().unwrap();
        assert!(requests[0].starts_with(&format!("GET /api/session/ses_1/message?limit={OPENCODE_MESSAGES_PAGE} HTTP/1.1")), "{}", requests[0]);
    }

    #[tokio::test]
    async fn without_a_config_limit_the_server_is_asked_which_its_model_has() {
        let (server, serving) = server_with(None, vec![ok(&format!(r#"{{"data":[{}]}}"#, step(65536, 0, 0, 0))), ok(MODELS)]);
        assert_eq!(read_percent(&server, "ses_1").await, Ok(Some(50)));
        assert!(serving.join().unwrap()[1].starts_with("GET /api/model HTTP/1.1"));
    }

    #[tokio::test]
    async fn no_finished_step_asks_nothing_more_and_an_unknown_model_is_an_error() {
        let (server, serving) = server_with(None, vec![ok(r#"{"data":[]}"#)]);
        assert_eq!(read_percent(&server, "ses_1").await, Ok(None));
        serving.join().unwrap();
        let (server, serving) = server_with(None, vec![ok(&format!(r#"{{"data":[{}]}}"#, step(1, 0, 0, 0))), ok(r#"{"data":[]}"#)]);
        assert_eq!(read_percent(&server, "ses_1").await, Err("no context limit for spark-big/qwen".to_string()));
        serving.join().unwrap();
    }
}
