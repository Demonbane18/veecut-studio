//! What VeeCut knows about one agent, as data and a few functions. Each agent module holds one
//! `const SPEC`, and `AgentKind::spec` picks it, so an agent on an existing protocol is one
//! module plus its enum variant.

use std::path::Path;

use anyhow::Result;

use crate::config::Config;

use super::models::{EffortChoice, ModelChoice};
use super::picks::Picks;
use super::protocol::Protocol;
use super::readiness::{AgentStatus, CheckOutput};
use super::{AgentKind, Selection};

type ListModels = fn(AgentKind) -> Result<Vec<ModelChoice>>;

/// One agent: its names and hints, its headless command, its readiness check, and the models
/// and efforts its pickers offer.
pub(super) struct Spec {
    /// Short name used in config.toml, in serialized notes and on the command line.
    pub(super) name: &'static str,
    pub(super) label: &'static str,
    /// What a person learns before they connect it.
    pub(super) about: About,
    /// The CLI VeeCut looks up and starts.
    pub(super) program: &'static str,
    /// How to install the agent. A function, so the text can differ on Windows.
    pub(super) install_hint: fn() -> &'static str,
    /// The CLI's own sign-in command, for display and copying.
    pub(super) sign_in: &'static str,
    /// The model a run uses when none is chosen; `None` leaves the choice to the CLI.
    pub(super) default_model: Option<&'static str>,
    /// How the command communicates, including configured overrides for ACP.
    pub(super) protocol: Protocol,
    /// The headless command for a selection, with `lean_args` included. `{prompt}` marks the
    /// prompt for output-only protocols; ACP sends it on stdin instead.
    pub(super) argv: fn(&Selection) -> Vec<String>,
    /// Per-run flags that keep a default command to VeeCut's own context instead of loading the
    /// owner's global skills, plugins and MCP servers into every request. Each is a documented
    /// CLI option; none writes settings, and sign-in is never touched.
    pub(super) lean_args: &'static [&'static str],
    /// Environment that goes with `lean_args` for a run.
    pub(super) env: fn(AgentKind, &Scope) -> Vec<(&'static str, String)>,
    /// Last additions to a default command for a run, once the prompt is in place.
    pub(super) prepare: fn(&mut Vec<String>, &Scope),
    /// How readiness is checked once the CLI is found.
    pub(super) probe: Probe,
    /// Built-in models, best starting point first: an id and the text `model_choice` makes the
    /// picker entry from.
    pub(super) models: &'static [(&'static str, &'static str)],
    /// The picker entry for an id and its text.
    pub(super) model_choice: fn(&str, &str) -> ModelChoice,
    /// The live model list, for an agent whose CLI reports one. Runs the CLI, so it is slow.
    pub(super) discover_models: Option<ListModels>,
    /// Effort levels for a model (`None` is the agent's own pick), lowest first. Empty means no
    /// effort control.
    pub(super) efforts: fn(Option<&str>) -> Vec<EffortChoice>,
    /// Added to the message of a signed-out run; empty when there is nothing to add.
    pub(super) signed_out_note: &'static str,
    /// Qualifier for reported cost, when the amount is not a bill.
    pub(super) cost_note: Option<&'static str>,
    /// What a readiness check proves, so a passing check is not mistaken for a working run.
    pub(super) check_covers: &'static str,
    /// Answer events are successive chunks instead of complete replies.
    pub(super) streams_answer: bool,
}

/// Where a default command runs and what it may do and see there.
pub(super) struct Scope<'a> {
    /// The workspace root.
    pub(super) root: &'a Path,
    pub(super) picks: &'a Picks,
    /// It may write files and run programs; [`super::free_hand`] holds the run.
    pub(super) free_hand: bool,
}

#[cfg(test)]
impl<'a> Scope<'a> {
    /// A run in `root` without a free hand and with nothing picked or installed.
    pub(super) fn plain(root: &'a Path) -> Self {
        static NONE: Picks = Picks {
            asked: Vec::new(),
            applied: Vec::new(),
            hidden: Vec::new(),
        };
        Self {
            root,
            picks: &NONE,
            free_hand: false,
        }
    }
}

/// What a person learns about an agent before they connect it, in plain words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct About {
    /// Whose account or plan it runs on, as a full sentence.
    pub account: &'static str,
    /// Who gets the note and what the agent reads, to follow "goes to".
    pub sends_to: &'static str,
    /// It also has tools of its own that VeeCut cannot switch off, with the rules set in the
    /// agent. Without them it can change nothing but the project, and only through VeeCut.
    pub own_tools: bool,
}

/// How readiness is checked for an installed CLI. No check signs in or edits settings.
pub(super) enum Probe {
    /// No supported sign-in check.
    None,
    /// Runs the CLI with `args`; `signed_in` reads the answer, `None` when it is not recognized.
    Auth {
        args: &'static [&'static str],
        signed_in: fn(&CheckOutput) -> Option<bool>,
    },
    /// The agent's own check, given the program that was found and VeeCut's configuration.
    Custom(fn(AgentKind, &Path, &Config) -> AgentStatus),
    /// Opens an ACP session without a prompt, for a CLI that has no command for its sign-in.
    Session,
}

/// `prepare` for a command that needs nothing more.
pub(super) fn unchanged(_: &mut Vec<String>, _: &Scope) {}

/// `env` for an agent that needs no variables.
pub(super) fn no_env(_: AgentKind, _: &Scope) -> Vec<(&'static str, String)> {
    Vec::new()
}

/// The selection's model and effort, trimmed; a blank one counts as not chosen.
pub(super) fn chosen(selection: &Selection) -> (Option<&str>, Option<&str>) {
    fn clean(value: &Option<String>) -> Option<&str> {
        value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }
    (clean(&selection.model), clean(&selection.effort))
}
