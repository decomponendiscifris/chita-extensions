//! The servers a repository fetches from and pushes to (git's remotes): listed by name
//! and address, added, renamed, given another address, removed.

use chita_ext_sdk::{Action, ScreenRow, Section, tr, tr_with};

/// A server: its name, and the address git fetches from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub name: String,
    pub address: String,
}

impl Server {
    /// Reads `git remote -v`: a line each for fetch and push, the fetch one kept.
    pub fn parse(remote_v: &str) -> Vec<Server> {
        let mut servers: Vec<Server> = Vec::new();
        for line in remote_v.lines() {
            let Some((name, rest)) = line.split_once('\t') else {
                continue;
            };
            let Some(address) = rest.strip_suffix(" (fetch)") else {
                continue;
            };
            if !servers.iter().any(|s| s.name == name) {
                servers.push(Server {
                    name: name.to_owned(),
                    address: address.to_owned(),
                });
            }
        }
        servers
    }
}

/// An address as shown: a password or token written into it (`https://me:token@host`)
/// is never on screen.
pub fn shown_address(address: &str) -> String {
    let Some((scheme, rest)) = address.split_once("://") else {
        return address.to_owned();
    };
    let host_end = rest.find('/').unwrap_or(rest.len());
    match rest[..host_end].rsplit_once('@') {
        Some((user, host)) => {
            let user = user.split(':').next().unwrap_or(user);
            format!("{scheme}://{user}@{host}{}", &rest[host_end..])
        }
        None => address.to_owned(),
    }
}

/// The Servers section of Branches.
pub fn section(servers: &[Server]) -> Section {
    let mut section = Section::new("servers", tr("Servers"))
        .help(tr(
            "Where Fetch and Pull bring commits from, and Push sends them.",
        ))
        .action(Action::new("server-add", tr("Add Server to Repository\u{2026}")).symbol("plus"));
    for server in servers {
        section = section.row(
            ScreenRow::new(format!("server:{}", server.name), server.name.clone())
                .subtitle(shown_address(&server.address))
                .symbol("server.rack", "gray")
                .action(Action::new("server-url", tr("Change Address\u{2026}")).symbol("link").group("server"))
                .action(Action::new("server-rename", tr("Rename\u{2026}")).symbol("pencil").group("server"))
                .action(
                    Action::new("server-remove", tr("Remove\u{2026}"))
                        .symbol("minus.circle")
                        .group("server")
                        .destructive(tr_with(
                            "Remove the server {server} from this repository? Its branches here go with it; nothing changes on the server.",
                            &[("server", &server.name)],
                        )),
                ),
        );
    }
    section
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_are_read_and_their_passwords_never_shown() {
        let said = "origin\thttps://me:secret@example.com/a.git (fetch)\norigin\thttps://me:secret@example.com/a.git (push)\nup\tgit@github.com:o/r.git (fetch)\nup\tgit@github.com:o/r.git (push)\n";
        let servers = Server::parse(said);
        assert_eq!(servers.len(), 2);
        assert_eq!(
            shown_address(&servers[0].address),
            "https://me@example.com/a.git"
        );
        assert_eq!(shown_address(&servers[1].address), "git@github.com:o/r.git");
        assert_eq!(
            shown_address("https://example.com/x@y.git"),
            "https://example.com/x@y.git"
        );
        let rows = &section(&servers).rows;
        assert_eq!(rows[0].id, "server:origin");
        assert!(!rows[0].subtitle.contains("secret"));
    }
}
