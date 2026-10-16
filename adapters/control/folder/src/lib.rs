//! The folder control adapter: missions dropped into a folder as Markdown
//! files. A file's first `# ` line is the mission's title and everything after
//! it the body. Each file is moved out once it's read, to `taken/` or
//! `refused/`, so it's never read twice.

use std::{
    fs,
    path::{Path, PathBuf},
};

pub const MISSION_FILE_EXTENSION: &str = "md";
pub const TAKEN_FOLDER_NAME: &str = "taken";
pub const REFUSED_FOLDER_NAME: &str = "refused";
const TITLE_PREFIX: &str = "# ";

#[derive(Debug, PartialEq, Eq)]
pub struct DroppedMission {
    pub title: String,
    pub body: String,
}

/// Where a read file is moved to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filing {
    Taken,
    Refused,
}

impl Filing {
    pub fn folder_name(self) -> &'static str {
        match self {
            Filing::Taken => TAKEN_FOLDER_NAME,
            Filing::Refused => REFUSED_FOLDER_NAME,
        }
    }
}

/// Lines before the title are skipped, so a file can open with a note.
pub fn parse_dropped_mission(text: &str) -> Result<DroppedMission, String> {
    let mut lines = text.lines().skip_while(|line| !line.starts_with(TITLE_PREFIX));
    let title_line = lines.next().ok_or_else(|| format!("no title: the file needs a line starting with {TITLE_PREFIX:?}"))?;
    let title = title_line.trim_start_matches(TITLE_PREFIX).trim().to_string();
    if title.is_empty() {
        return Err("the title line is empty".into());
    }
    let body = lines.collect::<Vec<_>>().join("\n").trim().to_string();
    Ok(DroppedMission { title, body })
}

/// The mission files waiting in `inbox`, oldest name first. Files in its
/// subfolders have already been read.
pub fn dropped_mission_files(inbox: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(inbox) else { return Vec::new() };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.extension().is_some_and(|extension| extension == MISSION_FILE_EXTENSION))
        .collect();
    files.sort();
    files
}

pub fn read_dropped_mission(file: &Path) -> Result<DroppedMission, String> {
    let text = fs::read_to_string(file).map_err(|error| format!("can't read {}: {error}", file.display()))?;
    parse_dropped_mission(&text)
}

/// Moves a read file into `inbox`'s `taken/` or `refused/` folder.
pub fn file_away(inbox: &Path, file: &Path, filing: Filing) -> Result<PathBuf, String> {
    let folder = inbox.join(filing.folder_name());
    fs::create_dir_all(&folder).map_err(|error| format!("can't create {}: {error}", folder.display()))?;
    let file_name = file.file_name().ok_or_else(|| format!("{} has no file name", file.display()))?;
    let destination = folder.join(file_name);
    fs::rename(file, &destination).map_err(|error| format!("can't move {} to {}: {error}", file.display(), destination.display()))?;
    Ok(destination)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_inbox(name: &str) -> PathBuf {
        let inbox = std::env::temp_dir().join(format!("legion-control-folder-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&inbox);
        fs::create_dir_all(&inbox).unwrap();
        inbox
    }

    #[test]
    fn the_first_heading_is_the_title_and_the_rest_the_body() {
        let mission = parse_dropped_mission("# Add a hello file\n\nWrite hello.txt.\nSay hi.\n").unwrap();
        assert_eq!(mission, DroppedMission { title: "Add a hello file".into(), body: "Write hello.txt.\nSay hi.".into() });
    }

    #[test]
    fn lines_before_the_title_are_skipped() {
        let mission = parse_dropped_mission("from the web form\n\n# Fix the logo\nIt's blurry.").unwrap();
        assert_eq!((mission.title.as_str(), mission.body.as_str()), ("Fix the logo", "It's blurry."));
    }

    #[test]
    fn a_mission_without_a_body_is_fine() {
        assert_eq!(parse_dropped_mission("# Just a title").unwrap().body, "");
    }

    #[test]
    fn a_file_without_a_title_is_refused() {
        assert!(parse_dropped_mission("no heading here").unwrap_err().contains("no title"));
        assert!(parse_dropped_mission("#   \nbody").unwrap_err().contains("empty"));
    }

    #[test]
    fn only_markdown_files_at_the_top_are_waiting() {
        let inbox = scratch_inbox("waiting");
        fs::write(inbox.join("b.md"), "# B").unwrap();
        fs::write(inbox.join("a.md"), "# A").unwrap();
        fs::write(inbox.join("notes.txt"), "skip").unwrap();
        fs::create_dir_all(inbox.join(TAKEN_FOLDER_NAME)).unwrap();
        fs::write(inbox.join(TAKEN_FOLDER_NAME).join("old.md"), "# Old").unwrap();
        assert_eq!(dropped_mission_files(&inbox), vec![inbox.join("a.md"), inbox.join("b.md")]);
        fs::remove_dir_all(&inbox).unwrap();
    }

    #[test]
    fn a_missing_inbox_has_nothing_waiting() {
        assert!(dropped_mission_files(Path::new("/no/such/legion/inbox")).is_empty());
    }

    #[test]
    fn a_filed_file_leaves_the_inbox() {
        let inbox = scratch_inbox("filing");
        let file = inbox.join("a.md");
        fs::write(&file, "# A").unwrap();
        let taken = file_away(&inbox, &file, Filing::Taken).unwrap();
        assert_eq!(taken, inbox.join(TAKEN_FOLDER_NAME).join("a.md"));
        assert!(taken.exists() && dropped_mission_files(&inbox).is_empty());
        fs::write(&file, "nothing").unwrap();
        assert!(file_away(&inbox, &file, Filing::Refused).unwrap().starts_with(inbox.join(REFUSED_FOLDER_NAME)));
        fs::remove_dir_all(&inbox).unwrap();
    }
}
