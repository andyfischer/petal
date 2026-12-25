//! The `petal` binary: the command-line interface in `petal::cli`, with the
//! package manager (`petal-pkgman`) registered. The package manager is not
//! part of the `petal` library, so the runtimes embedded in other programs —
//! the browser, SDL and C hosts — do not carry it; this binary is where it
//! comes in.
//!
//! The same goes for sessions (`petal-session`, which links SQLite): this
//! binary runs `petal session …` and, under `--session` / `PETAL_SESSION`,
//! puts the session under every file the command reads and writes.

mod pm;
mod session;
mod ui_host;
mod ui_layout;

use petal::cli::{self, Command};

fn main() {
    // Git dependencies resolve through it for every Env this process makes:
    // the commands that compile, the language server, the test runner.
    petal_pkgman::register();
    // The hosts `--host` can name: `petal run --host ui-headless app.ptl`.
    cli::hosts::register(vec![ui_host::host()]);
    let args = cli::parse_args();
    match &args.command {
        Command::Pm(command) => {
            pm::handle(command);
            return;
        }
        Command::Session(command) => {
            session::handle(command);
            return;
        }
        _ => {}
    }
    // Before `execute` makes any `Env`: each takes the process default.
    session::install_selected();
    cli::execute(args);
}
