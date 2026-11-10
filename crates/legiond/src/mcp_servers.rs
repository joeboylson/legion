//! Which MCP servers a Claude session keeps beside Legion's own. Claude Code
//! loads every server it can find (claude.ai's connectors, plugins' servers),
//! and each one's tools fill the first turn whether the session uses them or
//! not. Legion starts sessions with `--strict-mcp-config` and passes only
//! Legion's server and the ones kept here.

use std::{
    io::Write,
    path::{Path, PathBuf},
};

use legion_proto::NAME;
use serde_json::{json, Map, Value};

/// Claude Code's own config, under the home folder: user-scope servers in
/// `mcpServers`, and each folder's local-scope servers under `projects`.
const CLAUDE_CONFIG_FILE_NAME: &str = ".claude.json";
/// A folder's shared, project-scope servers.
const PROJECT_SERVERS_FILE_NAME: &str = ".mcp.json";
pub const KEPT_SERVERS_FILE_EXTENSION: &str = "mcp.json";

/// The servers Claude Code would load from its config files for a folder.
#[derive(Default, Debug)]
pub struct ServerSources {
    /// User scope and the folder's local scope: servers someone on this
    /// machine added with `claude mcp add`, for every folder or this one.
    pub added_here: Map<String, Value>,
    /// The folder's `.mcp.json`: anyone with the repo can put one there.
    pub in_the_folder: Map<String, Value>,
}

fn servers_in(value: Option<&Value>) -> Map<String, Value> {
    value.and_then(|config| config.get("mcpServers")).and_then(Value::as_object).cloned().unwrap_or_default()
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

pub fn read_sources(home: &Path, folder: &Path) -> ServerSources {
    let claude_config = read_json(&home.join(CLAUDE_CONFIG_FILE_NAME));
    let mut added_here = servers_in(claude_config.as_ref());
    let folder_key = folder.to_string_lossy();
    let local = claude_config.as_ref().and_then(|config| config.get("projects")).and_then(|projects| projects.get(folder_key.as_ref()));
    added_here.extend(servers_in(local));
    ServerSources { added_here, in_the_folder: servers_in(read_json(&folder.join(PROJECT_SERVERS_FILE_NAME)).as_ref()) }
}

/// The servers a session keeps. With no list in the folder's settings, every
/// server added on this machine stays; a folder's `.mcp.json` servers stay
/// only when the list names them, since nobody here approved them. Legion's
/// own server always comes from Legion.
pub fn kept_servers(sources: &ServerSources, named: Option<&[String]>) -> Map<String, Value> {
    let is_named = |name: &str| named.is_some_and(|names| names.iter().any(|named_one| named_one == name));
    let added = sources.added_here.iter().filter(|(name, _)| named.is_none() || is_named(name));
    let in_folder = sources.in_the_folder.iter().filter(|(name, _)| is_named(name));
    in_folder.chain(added).filter(|(name, _)| name.as_str() != NAME).map(|(name, server)| (name.clone(), server.clone())).collect()
}

/// Writes the kept servers next to the session's prompt and says where, or
/// None when there are none. The file can hold tokens, so only its owner
/// may read it, and it never goes on the command line.
pub fn write_kept_servers(prompt_file: &Path, servers: Map<String, Value>) -> Result<Option<PathBuf>, String> {
    let path = prompt_file.with_extension(KEPT_SERVERS_FILE_EXTENSION);
    if servers.is_empty() {
        let _ = std::fs::remove_file(&path);
        return Ok(None);
    }
    let text = json!({ "mcpServers": servers }).to_string();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&path).map_err(|error| format!("can't write {}: {error}", path.display()))?;
    file.write_all(text.as_bytes()).map_err(|error| format!("can't write {}: {error}", path.display()))?;
    // A file left by an earlier Legion keeps its old mode through open.
    #[cfg(unix)]
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).map_err(|error| format!("can't protect {}: {error}", path.display()))?;
    Ok(Some(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder_with(name: &str, claude_config: Value, project_servers: Option<Value>) -> (PathBuf, PathBuf) {
        let home = std::env::temp_dir().join(format!("legion-mcp-{name}-{}", std::process::id()));
        let folder = home.join("repo");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(home.join(CLAUDE_CONFIG_FILE_NAME), claude_config.to_string()).unwrap();
        if let Some(servers) = project_servers {
            std::fs::write(folder.join(PROJECT_SERVERS_FILE_NAME), servers.to_string()).unwrap();
        }
        (home, folder)
    }

    fn names(servers: &Map<String, Value>) -> Vec<&str> {
        servers.keys().map(String::as_str).collect()
    }

    #[test]
    fn servers_added_here_stay_and_a_folders_own_need_naming() {
        let (home, folder) = folder_with("sources", json!({}), Some(json!({ "mcpServers": { "shared": { "command": "s" } } })));
        let config = json!({
            "mcpServers": { "opie": { "type": "http", "url": "https://o" }, "demi": { "type": "http", "url": "https://d" }, NAME: { "command": "old" } },
            "projects": { folder.to_string_lossy(): { "mcpServers": { "local-db": { "command": "db" } } }, "/elsewhere": { "mcpServers": { "other": {} } } }
        });
        std::fs::write(home.join(CLAUDE_CONFIG_FILE_NAME), config.to_string()).unwrap();
        let sources = read_sources(&home, &folder);
        assert_eq!(names(&kept_servers(&sources, None)), ["demi", "local-db", "opie"]);
        let named = ["opie".to_string(), "shared".to_string()];
        assert_eq!(names(&kept_servers(&sources, Some(&named))), ["opie", "shared"]);
        assert!(kept_servers(&sources, Some(&[])).is_empty());
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn no_config_keeps_nothing() {
        let home = std::env::temp_dir().join(format!("legion-mcp-none-{}", std::process::id()));
        assert!(kept_servers(&read_sources(&home, &home.join("repo")), None).is_empty());
    }

    #[test]
    fn the_kept_servers_file_is_its_owners_alone() {
        let (home, folder) = folder_with("file", json!({}), None);
        let prompt = folder.join("d-builder.md");
        let mut servers = Map::new();
        servers.insert("opie".into(), json!({ "type": "http", "headers": { "Authorization": "secret" } }));
        let path = write_kept_servers(&prompt, servers).unwrap().unwrap();
        assert_eq!(path, folder.join("d-builder.mcp.json"));
        let written: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written["mcpServers"]["opie"]["type"], "http");
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&path).unwrap().permissions()) & 0o777, 0o600);
        assert_eq!(write_kept_servers(&prompt, Map::new()).unwrap(), None);
        assert!(!path.exists());
        std::fs::remove_dir_all(home).unwrap();
    }
}
