//! What gruntas brings to a turn beyond the backend's own reading: the
//! skills a person can ask for by `/name` (`skills`), and the MCP servers
//! the backend reaches through gruntas's bridge (`crate::mcp`).
//!
//! A backend reads its own vendor's files itself — Claude Code its
//! `CLAUDE.md`, skills and hooks, Codex its `AGENTS.md` — so none of those
//! is handed to one twice.

pub mod skills;

use crate::permissions::Config;
use std::path::Path;

pub use skills::Skill;

/// One turn's skills and MCP servers.
#[derive(Debug, Clone, Default)]
pub struct Compat {
    pub skills: Vec<Skill>,
    /// The MCP servers the turn may use, started on first use
    /// (`crate::mcp`).
    pub mcp: std::sync::Arc<crate::mcp::Mcp>,
}

impl Compat {
    /// Everything that applies in `cwd`.
    pub fn load(cfg: &Config, cwd: &Path) -> Compat {
        // What it leaves out for a name or config it cannot use was said
        // only on gruntas's own turns.
        let (servers, _) = crate::mcp::discover(cfg, cwd);
        let mcp = std::sync::Arc::new(crate::mcp::Mcp::new(servers));
        Compat { skills: skills::discover(cfg, cwd), mcp }
    }

    /// What a turn at `cwd` has. A teammate's session (`teammates`) starts
    /// no server: one runs outside the sandbox, as the owner, with the
    /// owner's logins. A turn held to a chat's limits (`chat`) starts none
    /// that is a program.
    pub fn of_turn(cfg: &Config, cwd: &Path, teammates: bool, chat: bool) -> Compat {
        let all = Compat::load(cfg, cwd);
        match (teammates, chat) {
            (true, _) => Compat { skills: all.skills, ..Default::default() },
            (_, true) => all.without_programs(),
            _ => all,
        }
    }

    /// This without the MCP servers gruntas starts as programs, for a turn
    /// held to a chat's limits (`crate::confine`): each runs outside its
    /// sandbox, as the person, in a directory its commands write (`npx`
    /// takes a package there first), and starts before any call is asked
    /// about. One reached over HTTP runs nothing here, and stays.
    fn without_programs(self) -> Compat {
        let servers = self.mcp.servers().iter().filter(|s| s.config.command.is_none()).cloned().collect();
        Compat { mcp: std::sync::Arc::new(crate::mcp::Mcp::new(servers)), ..self }
    }
}
