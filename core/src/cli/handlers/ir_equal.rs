//! `petal ir-equal`: whether two files compile to the same program.

use std::path::PathBuf;
use std::process;

use crate::cli::SourceInput;

use super::source_origin;

/// `petal ir-equal <a.ptl> <b.ptl>` — the standalone IR comparison, which is
/// also what the TS verifier's `ir-equal` step shells out to. Exit 0 when the
/// two compile to the same program, 1 with the first difference when they
/// don't, 2 when a side fails to compile (an answer of "can't tell", which
/// must not be mistaken for "not equal").
///
/// Under `named_args` calls may differ in writing an argument by name instead
/// of by position, wherever both provably bind alike: the comparison `petal
/// suggest --apply` proves its named-argument rewrites with.
pub(in crate::cli) fn handle_ir_equal(
    json: bool,
    other_path: &str,
    named_args: bool,
    source: &str,
    source_input: &SourceInput,
    include_dirs: &[PathBuf],
) {
    let other = match crate::source_fs::read_to_string(other_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Error reading file '{}': {}", other_path, e);
            process::exit(2);
        }
    };
    let origin = source_origin(source_input);
    let result = match named_args {
        false => {
            crate::ir_equiv::sources_equivalent(source, &other, include_dirs, origin.as_deref())
        }
        true => {
            let opts = crate::suggest::SuggestOptions {
                include_dirs: include_dirs.to_vec(),
                ..Default::default()
            };
            crate::suggest::sources_equivalent_modulo_named_args(
                source,
                &other,
                origin.as_deref(),
                &opts,
            )
        }
    };
    match result {
        Err(msg) => {
            if json {
                println!("{}", serde_json::json!({ "equal": false, "error": msg }));
            } else {
                eprintln!("Error: {}", msg);
            }
            process::exit(2);
        }
        Ok(Ok(())) => {
            if json {
                println!("{}", serde_json::json!({ "equal": true }));
            } else {
                println!("IR is equivalent");
            }
        }
        Ok(Err(diff)) => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({ "equal": false, "diff": diff.to_json() })
                );
            } else {
                println!("IR differs\n{}", diff);
            }
            process::exit(1);
        }
    }
}
