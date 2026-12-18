//! Hosts the `petal` binary links: `petal run --host <name>` and
//! `petal test --host <name>`.
//!
//! The `petal` library names no host (`core` depends on nothing above it),
//! so a binary that links one registers it here before it parses the
//! command line, as the `petal` binary (`cli/`) registers the headless
//! petal-ui host. A build with none registered refuses `--host` and says
//! what it has.

use std::path::PathBuf;
use std::sync::OnceLock;

use crate::env::Env;

/// A host this binary can run a program under.
pub struct RunHost {
    /// What `--host` names it by (`ui-headless`).
    pub name: &'static str,
    /// The host interface it provides (`ui`): a program that imports it, or
    /// a package that requires it, is pointed at this host.
    pub interface: &'static str,
    /// One line for listings and errors.
    pub summary: &'static str,
    /// `petal run --host <name> …`: every argument after `run` but the
    /// `--host` pair, and the `-I` directories, which come off the command
    /// line first. Returns the exit code.
    pub run: fn(args: &[String], include_dirs: &[PathBuf]) -> i32,
    /// `petal test --host <name>`: register the host's natives on each `Env`
    /// the test runner makes (see [`crate::test_runner::Options::with_setup`]).
    pub test_setup: fn(&mut Env) -> Result<(), String>,
}

static HOSTS: OnceLock<Vec<RunHost>> = OnceLock::new();

/// Register the hosts this binary links. Call it once, before
/// [`crate::cli::parse_args`]; a second call is ignored.
pub fn register(hosts: Vec<RunHost>) {
    let _ = HOSTS.set(hosts);
}

/// The registered hosts, in registration order.
pub fn all() -> &'static [RunHost] {
    HOSTS.get().map(Vec::as_slice).unwrap_or(&[])
}

/// The host `--host` names, or the message to exit with.
pub fn find(name: &str) -> Result<&'static RunHost, String> {
    if let Some(host) = all().iter().find(|h| h.name == name) {
        return Ok(host);
    }
    // `--host ui` means the one host providing `ui`.
    let by_interface: Vec<&RunHost> = all().iter().filter(|h| h.interface == name).collect();
    if let [host] = by_interface.as_slice() {
        return Ok(host);
    }
    Err(match all() {
        [] => format!("Unknown host '{name}': this build of petal links no host"),
        hosts => format!(
            "Unknown host '{name}'. This petal has: {}",
            hosts
                .iter()
                .map(|h| format!("{} ({})", h.name, h.summary))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    })
}

/// The host that provides `interface`, if this binary links one.
pub fn for_interface(interface: &str) -> Option<&'static RunHost> {
    all().iter().find(|h| h.interface == interface)
}

/// Make a load error about a host interface a registered host provides
/// name the command that runs the program under it: `petal <command> --host
/// <name> <file>` (see [`crate::native_decl::set_interface_hint`]).
pub(crate) fn set_load_hints(command: &str, file: Option<&str>) {
    let file = file.unwrap_or("<file>");
    for host in all() {
        let what = match command {
            "test" => "runs its tests",
            _ => "runs it",
        };
        crate::native_decl::set_interface_hint(
            host.interface,
            format!(
                "`petal {command}` alone does not provide `{}`. `petal {command} --host {} {file}` \
                 {what} under {} (see `petal help {command}`)",
                host.interface, host.name, host.summary
            ),
        );
    }
}
