//! `petal suggest`: safe refactors, each proved before it is offered.

use std::path::PathBuf;
use std::process;

use crate::cli::{SourceInput, die_plain};

use super::source_origin;

/// `petal suggest` — suggest safe refactors for a file.
///
/// Report-only by default. `--apply` writes, but each kind of suggestion only
/// behind the proof that makes accepting it safe; `--verify` runs the same
/// proofs and reports without writing.
///
/// **Type annotations** are *claims* about a type, and the checker is the
/// thing that verifies claims:
///
/// 1. the rewritten source must still compile;
/// 2. it must not have gained a type-checker warning.
///
/// So writing an annotation and then finding the checker unhappy with it
/// means the inference was wrong, and it is dropped.
///
/// **Named arguments** are claimed to change nothing at all, which is a
/// stronger claim with a stronger proof: the rewritten source must compile to
/// the same IR, where a call may differ from its original only in how its
/// arguments are written and only if both provably bind alike
/// (`suggest::verify_named_args`) — and it must gain no warning either. They
/// are proven on top of the accepted annotations, so the two kinds cannot
/// vouch for each other.
///
/// **Return types** for loop-tailed functions come in two strengths. `-> list`
/// names what the function already returns, so it gets the strong proof: the
/// same IR, and no new warning. `-> nil` is the one rewrite here that is
/// *meant* to change the program — it turns the implicit return off, so the
/// loop stops building a list nobody reads — and so it cannot be held to the
/// IR: it must compile and gain no warning, and rests otherwise on the call
/// sites the analysis read (`suggest::return_types`). A function whose callers
/// are not all in view is reported with both options and never written.
///
/// Nothing is written unless at least one suggestion survives.
pub(in crate::cli) fn handle_suggest(
    args: &crate::cli::SuggestArgs,
    source: &str,
    source_input: &SourceInput,
    include_dirs: &[PathBuf],
) {
    use crate::suggest::{NamedArgs, ReturnType, Suggestion};

    let origin = source_origin(source_input);
    let opts = crate::suggest::SuggestOptions {
        include_dirs: include_dirs.to_vec(),
        from: args.from.clone(),
        kinds: args.kinds,
    };
    let outcome = match crate::suggest::suggest_source(source, origin.as_deref(), &opts) {
        Ok(o) => o,
        Err(e) => die_plain(&e),
    };

    if args.json {
        print_suggest_json(&outcome);
        return;
    }
    for note in &outcome.notes {
        eprintln!("suggest: {note}");
    }
    let functions = format!(
        "{} function{}",
        outcome.functions,
        if outcome.functions == 1 { "" } else { "s" }
    );
    if outcome.suggestions.is_empty()
        && outcome.named_args.is_empty()
        && outcome.return_types.is_empty()
        && outcome.advice.is_empty()
    {
        println!("no suggestions ({functions} examined)");
        return;
    }

    let name = match source_input {
        SourceInput::File(p) => p.as_str(),
        _ => "<inline>",
    };
    let annotation = |s: &Suggestion| match s.slot {
        crate::typecheck::infer::Slot::Return => format!("-> {}", s.ty),
        crate::typecheck::infer::Slot::Param(_) => format!("{}: {}", s.param, s.ty),
    };
    let mut last: Option<&(String, usize)> = None;
    for s in &outcome.suggestions {
        if last != Some(&s.function) {
            println!("\n{}:{}  fn {}", name, s.line, s.function.0);
            last = Some(&s.function);
        }
        println!("  suggest: {}", annotation(s));
        println!("  because: {}", s.because);
    }
    for n in &outcome.named_args {
        println!("\n{}:{}:{}  call {}", name, n.line, n.column, n.callee);
        println!("  suggest: {}", one_line(&n.after));
        println!("  because: {}", n.because);
    }
    // A loop tail's return type. Where the callers in view do not settle it
    // there is a choice rather than a suggestion, and nothing to write.
    for r in &outcome.return_types {
        println!("\n{}:{}  fn {}", name, r.line, r.function.0);
        match r.ty {
            Some(ty) => println!("  suggest: -> {ty}"),
            None => println!("  choose: -> list or -> nil"),
        }
        println!("  because: {}", r.because);
    }
    // Advice is a comment about the code, not a rewrite of it: there is no
    // `suggest:` line because there is no text to write.
    for a in &outcome.advice {
        println!("\n{}:{}:{}  {}", name, a.line, a.column, a.subject);
        println!("  advice: {}", a.message);
        println!("  rule: {}", a.rule);
    }

    let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let mut summary = Vec::new();
    if !outcome.suggestions.is_empty() || (args.kinds.types && !args.kinds.named_args) {
        summary.push(format!(
            "{} across {functions}",
            count(outcome.suggestions.len(), "type annotation")
        ));
    }
    if !outcome.named_args.is_empty() {
        summary.push(format!(
            "{} that could name {} arguments",
            count(outcome.named_args.len(), "call"),
            if outcome.named_args.len() == 1 { "its" } else { "their" }
        ));
    }
    let return_edits: Vec<ReturnType> = outcome
        .return_types
        .iter()
        .filter(|r| r.is_edit())
        .cloned()
        .collect();
    if !outcome.return_types.is_empty() {
        let open = outcome.return_types.len() - return_edits.len();
        summary.push(format!(
            "{} for a loop's implicit return{}",
            count(outcome.return_types.len(), "return type"),
            match open {
                0 => String::new(),
                n => format!(" ({n} left to choose, never applied)"),
            }
        ));
    }
    if !outcome.advice.is_empty() {
        summary.push(format!(
            "{} piece{} of advice (a comment, never applied)",
            outcome.advice.len(),
            if outcome.advice.len() == 1 { "" } else { "s" }
        ));
    }
    println!("\n{}.", summary.join("; "));

    // Advice, or a choice left to the author, leaves nothing to write or to
    // prove.
    if outcome.suggestions.is_empty() && outcome.named_args.is_empty() && return_edits.is_empty() {
        return;
    }
    if !args.apply && !args.verify {
        println!("Re-run with --apply to write them.");
        return;
    }

    // Each side of a proof is compiled once. The original is allowed not to
    // compile here only in the sense that it cannot: `suggest_source` above
    // already compiled it.
    use crate::suggest::Compiled;
    let compile = |src: &str, what: &str| {
        Compiled::new(src, origin.as_deref(), &opts)
            .map_err(|e| format!("the {what} source does not compile ({e})"))
    };
    let no_new_warning = |before: &Compiled, after: &Compiled, what: &str| {
        // Baselined against the original: plenty of working files carry a
        // warning already (a capture-lag note, a discarded result), and
        // counting those would refuse every suggestion in them for a reason
        // that has nothing to do with the suggestion.
        match after.warnings_gained_over(before).as_slice() {
            [] => Ok(()),
            gained => Err(format!(
                "the {what} source gains {} type warning(s): {}",
                gained.len(),
                gained[0]
            )),
        }
    };
    let original = match compile(source, "original") {
        Ok(c) => c,
        Err(e) => die_plain(&e),
    };

    // Annotations first. The fast path: the whole batch verifies, which is
    // what happens almost always. Only when it does not is it worth paying
    // for the search below.
    let annotated = |accepted: &[Suggestion]| crate::suggest::apply(source, accepted);
    let check_annotations = |candidate: &[Suggestion]| {
        let after = compile(&annotated(candidate), "annotated")?;
        no_new_warning(&original, &after, "annotated")
            .map_err(|e| format!("{e} — the inference was wrong"))
    };
    let mut accepted = outcome.suggestions.clone();
    let mut rejected: Vec<(&Suggestion, String)> = Vec::new();
    if !accepted.is_empty() && check_annotations(&accepted).is_err() {
        // One wrong inference must not cost the other thirty. Re-admit the
        // suggestions one at a time, keeping each that still verifies, so the
        // offender is isolated and named instead of sinking the file.
        accepted = Vec::new();
        for s in &outcome.suggestions {
            let mut candidate = accepted.clone();
            candidate.push(s.clone());
            match check_annotations(&candidate) {
                Ok(()) => accepted = candidate,
                Err(e) => rejected.push((s, e)),
            }
        }
    }

    // Then the loop-tail return types, each on top of the accepted
    // annotations and of the return types already kept. One at a time: there
    // are few, and the two strengths have different proofs.
    let mut returns: Vec<ReturnType> = Vec::new();
    let mut unreturned: Vec<(&ReturnType, String)> = Vec::new();
    if !return_edits.is_empty() {
        let with_returns =
            |kept: &[ReturnType]| crate::suggest::apply_all(source, &accepted, kept, &[]);
        let mut base = match compile(&with_returns(&returns), "annotated") {
            Ok(c) => c,
            Err(e) => die_plain(&e),
        };
        for r in outcome.return_types.iter().filter(|r| r.is_edit()) {
            let mut candidate = returns.clone();
            candidate.push(r.clone());
            let checked = compile(&with_returns(&candidate), "rewritten").and_then(|after| {
                no_new_warning(&base, &after, "rewritten")?;
                // `-> list` only tells the checker what was already true.
                // `-> nil` changes the function on purpose, so there is no
                // IR to hold it to.
                if r.ty == Some("list") {
                    base.same_program(&after).map_err(|diff| {
                        format!(
                            "`-> list` changed the compiled program ({}: {} differs)",
                            diff.location, diff.what
                        )
                    })?;
                }
                Ok(after)
            });
            match checked {
                Ok(after) => {
                    returns = candidate;
                    base = after;
                }
                Err(e) => unreturned.push((r, e)),
            }
        }
    }

    // Then the named arguments, proven against the annotated source: the
    // only difference between the two sides is the names.
    let mut named = outcome.named_args.clone();
    let mut unproven: Vec<(&NamedArgs, String)> = Vec::new();
    if !named.is_empty() {
        let base = match compile(
            &crate::suggest::apply_all(source, &accepted, &returns, &[]),
            "annotated",
        ) {
            Ok(c) => c,
            Err(e) => die_plain(&e),
        };
        let check_named = |candidate: &[NamedArgs]| -> Result<(), String> {
            let rewritten = crate::suggest::apply_all(source, &accepted, &returns, candidate);
            let after = compile(&rewritten, "rewritten")?;
            base.same_program_modulo_named_args(&after)
                .map_err(|diff| crate::suggest::not_the_same_program(&diff))?;
            no_new_warning(&base, &after, "rewritten")
        };
        if check_named(&named).is_err() {
            named = Vec::new();
            for n in &outcome.named_args {
                let mut candidate = named.clone();
                candidate.push(n.clone());
                match check_named(&candidate) {
                    Ok(()) => named = candidate,
                    Err(e) => unproven.push((n, e)),
                }
            }
        }
    }

    for (s, why) in &rejected {
        eprintln!(
            "suggest: dropped `{}` on `{}` (line {}) — {why}",
            annotation(s),
            s.function.0,
            s.line
        );
    }
    for (r, why) in &unreturned {
        eprintln!(
            "suggest: dropped `->{}` on `{}` (line {}) — {why}",
            r.text.trim_start_matches(" ->"),
            r.function.0,
            r.line
        );
    }
    for (n, why) in &unproven {
        eprintln!(
            "suggest: dropped `{}` (line {}) — {why}",
            one_line(&n.after),
            n.line
        );
    }
    if !accepted.is_empty() {
        eprintln!(
            "verify: {name}: {} compile{} with no new type warning",
            count(accepted.len(), "type annotation"),
            if accepted.len() == 1 { "s" } else { "" }
        );
    }
    let lists = returns.iter().filter(|r| r.ty == Some("list")).count();
    if lists > 0 {
        eprintln!(
            "verify: {name}: {} proven IR-equal — the same program",
            count(lists, "`-> list` return type"),
        );
    }
    if returns.len() > lists {
        let nils = returns.len() - lists;
        eprintln!(
            "verify: {name}: {} compile{} with no new type warning — the function no \
             longer returns its loop's list, which no call in view reads",
            count(nils, "`-> nil` return type"),
            if nils == 1 { "s" } else { "" }
        );
    }
    if !named.is_empty() {
        eprintln!(
            "verify: {name}: {} proven IR-equal — the same program",
            count(named.len(), "named-argument rewrite"),
        );
    }

    let total = outcome.suggestions.len() + return_edits.len() + outcome.named_args.len();
    let kept = accepted.len() + returns.len() + named.len();
    if args.verify && !args.apply {
        if kept < total {
            eprintln!("verify: {} of {total} suggestions did not pass.", total - kept);
            process::exit(3);
        }
        return;
    }
    let rewritten = crate::suggest::apply_all(source, &accepted, &returns, &named);
    let SourceInput::File(path) = source_input else {
        // Inline code has nowhere to be written; print the result instead.
        print!("{rewritten}");
        return;
    };
    if kept == 0 {
        eprintln!("suggest: refusing to write {path}: no suggestion passed its proof");
        process::exit(3);
    }
    let why = crate::source_fs::EditReason::new("suggest --apply", format!("{kept} proven suggestion(s)"));
    if let Err(e) = crate::source_fs::write(path, &rewritten, &why) {
        eprintln!("Error writing '{path}': {e}");
        process::exit(1);
    }
    println!("Applied {kept} of {total} to {path}.");
}

/// A suggestion's rewritten text on one line, for the report: runs of
/// whitespace that cross a line break collapse to a single space.
fn one_line(text: &str) -> String {
    let mut out = String::new();
    for (i, line) in text.lines().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(if i > 0 { line.trim() } else { line.trim_end() });
    }
    out
}

fn print_suggest_json(outcome: &crate::suggest::SuggestOutcome) {
    let mut items: Vec<(usize, serde_json::Value)> = outcome
        .suggestions
        .iter()
        .map(|s| {
            let slot = match s.slot {
                crate::typecheck::infer::Slot::Return => serde_json::json!("return"),
                crate::typecheck::infer::Slot::Param(i) => serde_json::json!(i),
            };
            let item = serde_json::json!({
                "kind": "type-annotation",
                "function": s.function.0,
                "arity": s.function.1,
                "slot": slot,
                "param": s.param,
                "type": s.ty,
                "line": s.line,
                "insert_at": s.at,
                "insert_text": s.text,
                "edits": [{ "insert_at": s.at, "insert_text": s.text }],
                "because": s.because,
                "evidence": s.evidence.iter().map(|e| serde_json::json!({
                    "kind": e.kind,
                    "detail": e.detail,
                    "line": e.line,
                })).collect::<Vec<_>>(),
            });
            (s.at, item)
        })
        .collect();
    items.extend(outcome.named_args.iter().map(|n| {
        let item = serde_json::json!({
            "kind": "named-args",
            "callee": n.callee,
            "line": n.line,
            "column": n.column,
            "names": n.names,
            "call": n.before,
            "rewrite": n.after,
            "edits": n.edits.iter().map(|e| serde_json::json!({
                "insert_at": e.at,
                "insert_text": e.text,
            })).collect::<Vec<_>>(),
            "because": n.because,
        });
        (n.edits.first().map_or(0, |e| e.at), item)
    }));
    // A loop tail's return type. `type` is null and `edits` empty when the
    // callers in view do not settle it; `options` is what the author would
    // choose between either way.
    items.extend(outcome.return_types.iter().map(|r| {
        let edits = match r.is_edit() {
            true => vec![serde_json::json!({ "insert_at": r.at, "insert_text": r.text })],
            false => Vec::new(),
        };
        let item = serde_json::json!({
            "kind": "return-type",
            "function": r.function.0,
            "arity": r.function.1,
            "line": r.line,
            "type": r.ty,
            "options": ["list", "nil"],
            "usage": r.usage.name(),
            "preserves_ir": r.ty != Some("nil"),
            "edits": edits,
            "because": r.because,
        });
        (r.at, item)
    }));
    // Advice has a place and a comment but no rewrite, so its `edits` is
    // empty: a consumer that applies edits blindly does nothing with it.
    items.extend(outcome.advice.iter().map(|a| {
        let item = serde_json::json!({
            "kind": "advice",
            "rule": a.rule,
            "subject": a.subject,
            "line": a.line,
            "column": a.column,
            "message": a.message,
            "edits": [],
        });
        (a.at, item)
    }));
    // One list, in source order, whatever the kind.
    items.sort_by_key(|(at, _)| *at);
    let items: Vec<serde_json::Value> = items.into_iter().map(|(_, item)| item).collect();
    println!(
        "{}",
        serde_json::json!({
            "ok": true,
            "functions": outcome.functions,
            "notes": outcome.notes,
            "suggestions": items,
        })
    );
}
