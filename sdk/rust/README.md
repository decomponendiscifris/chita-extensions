# chita-ext-sdk

The Rust SDK for writing extensions for [Chita](https://github.com/decomponendiscifris/chita-releases),
a very fast file manager for the Mac.

An extension is a WebAssembly module that Chita runs in its own sandbox. This crate holds what
it is written with: the requests it can make, what it gets back, and the entry points Chita
calls.

```toml
[lib]
crate-type = ["cdylib", "rlib"]

[dependencies]
chita-ext-sdk = "0.2"
```

```rust
use chita_ext_sdk::{CommandArgument, CommandResult};

chita_ext_sdk::extension! {
    command: run_command,
}

/// A command from the manifest (`extension.json`).
pub fn run_command(argument: CommandArgument) -> CommandResult {
    let entries = chita_ext_sdk::list_folder(".").unwrap_or_default();
    CommandResult::message(format!(
        "{} items here, {} selected.",
        entries.len(),
        argument.selection.len()
    ))
}
```

The extensions themselves, the AssemblyScript SDK and examples are in
[chita-extensions](https://github.com/decomponendiscifris/chita-extensions).

## Versions

| SDK | Extension API (`api` in the manifest) | Chita |
| --- | --- | --- |
| 0.2 | 2 | 0.2.0 or later |
| 0.1 | 1 | 0.1.0 or later |

### Next

- Focus, where Chita shows only the content: `ScreenArgument::focus` says the window is in
  it, and a screen that changes with it says so with `Screen::follows_focus`, to be asked for
  again when the user goes in or out. Chita 0.3.0 or later; before, it's never in Focus.

### 0.2.0

- Sites, through Chita and with the user's yes: `Connection`, `Response`.
- The user's accounts and servers, without their tokens: `accounts`, `site_account`, `servers`.
- Screens with details beside the list, composers, pickers, menus, pictures, comparisons and
  what people wrote (`Post`), and diffs with actions on their lines.
- Questions with several fields: `Field`.
- Files read only in part (`read_file_start`), and tools given input or read as bytes
  (`run_tool_with_input`, `run_tool_bytes`).

Moving from 0.1: extensions written with the functions and builders build as they are.
`protocol::Ask` and several structs have new fields, so code that writes them out field by
field has to add them. A manifest that uses any of this needs `"api": 2`.

MIT licensed.
