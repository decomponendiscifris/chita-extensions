//! A Chita extension. `chita ext dev .` builds it, shows it in Chita and builds it again as
//! you save; `chita ext run dist command --id hello` calls it in the terminal; `cargo test`
//! tests it.

use chita_ext_sdk::{ColumnArgument, CommandArgument, CommandResult, Panel, PanelArgument};

chita_ext_sdk::extension! {
    command: run_command,
    column: column_texts,
    panel: show_panel,
}

/// A command from the manifest: the folder being viewed and the selection come with it.
pub fn run_command(argument: CommandArgument) -> CommandResult {
    match argument.command.as_str() {
        "hello" => CommandResult::message(format!(
            "Hello from {}, with {} item(s) selected.",
            argument.folder.as_deref().unwrap_or("nowhere"),
            argument.selection.len()
        )),
        other => CommandResult::message(format!("No command {other}.")),
    }
}

/// One text per path, for the column.
pub fn column_texts(argument: ColumnArgument) -> Vec<String> {
    // The folder's entries, as granted by the manifest ("folder").
    let entries = chita_ext_sdk::list_folder(".").unwrap_or_default();
    argument
        .paths
        .iter()
        .map(|path| {
            let name = path.rsplit('/').next().unwrap_or_default();
            entries
                .iter()
                .find(|e| e.name == name && !e.is_folder)
                .map(|e| e.size.to_string())
                .unwrap_or_default()
        })
        .collect()
}

/// What the preview shows for the folder.
pub fn show_panel(argument: PanelArgument) -> Panel {
    let entries = chita_ext_sdk::list_folder(".").unwrap_or_default();
    Panel::default()
        .row("Folder", argument.folder.unwrap_or_default())
        .row("Entries", entries.len().to_string())
        .row("Selected", argument.selection.len().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chita_ext_sdk::testing::answer_with;
    use chita_ext_sdk::{Answer, Ask, Entry};

    /// What Chita answers here: a folder with one file in it.
    fn a_folder() {
        answer_with(|ask| match ask {
            Ask::ListFolder { .. } => Answer::Folder {
                entries: vec![Entry {
                    name: "note.txt".into(),
                    is_folder: false,
                    size: 12,
                    modified: 0,
                    executable: false,
                }],
            },
            _ => Answer::Refused {
                reason: "not granted".into(),
            },
        });
    }

    #[test]
    fn the_command_says_hello() {
        let result = run_command(CommandArgument {
            command: "hello".into(),
            folder: Some("/notes".into()),
            ..Default::default()
        });
        assert!(result.message.unwrap().contains("/notes"));
    }

    #[test]
    fn the_column_shows_sizes() {
        a_folder();
        let texts = column_texts(ColumnArgument {
            column: "size".into(),
            folder: "/notes".into(),
            paths: vec!["/notes/note.txt".into(), "/notes/gone".into()],
            ..Default::default()
        });
        assert_eq!(texts, ["12", ""]);
    }
}
