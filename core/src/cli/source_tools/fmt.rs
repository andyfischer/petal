//! `petal fmt`.

use std::process;

use crate::apply_change::ptl_files_under;
use crate::source_fs::EditReason;

use super::collect_inputs;

pub(in crate::cli) fn handle_fmt(paths: &[String], inline: Option<&str>, check: bool, diff: bool) {
    let mut errors = 0usize;
    let inputs = collect_inputs(paths, inline, ptl_files_under, &mut errors);
    let mut unformatted = 0usize;
    let mut written = 0usize;

    for input in &inputs {
        let formatted = match crate::fmt::format_source(&input.source) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("error: {}: {}", input.name, e);
                errors += 1;
                continue;
            }
        };
        // stdin and `-e` have nowhere to be written back: print the result.
        if input.path.is_none() && !check && !diff {
            print!("{formatted}");
            continue;
        }
        if formatted == input.source {
            continue;
        }
        unformatted += 1;
        if diff {
            input.print_diff(&formatted, "formatted");
        } else if check {
            println!("{}", input.name);
        } else if let Some(path) = &input.path
            && input.write(
                path,
                &formatted,
                &EditReason::new("fmt", "format"),
                &mut errors,
            )
        {
            written += 1;
        }
    }

    let files = inputs.iter().filter(|i| i.path.is_some()).count();
    if check || diff {
        if files > 0 {
            eprintln!(
                "{unformatted} of {files} file(s) need formatting{}",
                if unformatted > 0 {
                    " (run `petal fmt`)"
                } else {
                    ""
                }
            );
        }
        if unformatted > 0 || errors > 0 {
            process::exit(1);
        }
    } else if files > 0 {
        eprintln!("formatted {written} of {files} file(s)");
    }
    if errors > 0 {
        process::exit(1);
    }
}
