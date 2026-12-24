//! Printed lines as observable emits
//! ([`CaptureSpec::prints`](super::spec::CaptureSpec::prints)).
//!
//! A program that prints its drawing (SVG, a table) has numbers an observer
//! can name by where they are in the text. Each line becomes one emit on the
//! channel `print`, after the run's real ones: its value is the list of the
//! numbers on it, in order. A line that carries an `id="..."` also has its
//! attributes as a record (raw argument 0), and is matched between runs by
//! that id rather than by its line number.
//!
//! A printed number is usually rounded, so it moves in steps: the solver
//! falls back to a wider probe, and answers are only as fine as the print.

use std::collections::HashMap;

use crate::constant_table::ConstantValue;
use crate::dm::observe::{EmitKey, ObsValue, hash_str};
use crate::dm::spec::EmitRecord;
use crate::execution_context::EmitSite;
use crate::program::{Program, TermId, TermOp};
use crate::symbol::SymbolId;

/// The channel name printed lines are recorded on.
pub const CHANNEL: &str = "print";

/// The numbers written in `line`, left to right. Digits inside a word
/// (`title-1`, `#2b2a26`, `h2`) are not numbers; a unit after one is fine
/// (`12px`).
pub fn numbers(line: &str) -> Vec<f64> {
    let b = line.as_bytes();
    let wordy = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'#' || c >= 0x80;
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let signed = b[i] == b'-' || b[i] == b'+';
        let at = i + usize::from(signed);
        if !b.get(at).is_some_and(u8::is_ascii_digit) {
            i += 1;
            continue;
        }
        let mut end = at;
        let digits = |mut k: usize| {
            while b.get(k).is_some_and(u8::is_ascii_digit) {
                k += 1;
            }
            k
        };
        end = digits(end);
        if b.get(end) == Some(&b'.') && b.get(end + 1).is_some_and(u8::is_ascii_digit) {
            end = digits(end + 1);
        }
        if matches!(b.get(end), Some(b'e' | b'E')) {
            let k = end + 1 + usize::from(matches!(b.get(end + 1), Some(b'-' | b'+')));
            if b.get(k).is_some_and(u8::is_ascii_digit) {
                end = digits(k);
            }
        }
        // Inside a word (`a1`, `title-1`): skip it whole.
        if i > 0 && wordy(b[i - 1]) {
            i = end;
            while i < b.len() && wordy(b[i]) {
                i += 1;
            }
            continue;
        }
        if let Ok(v) = line[i..end].parse() {
            out.push(v);
        }
        i = end;
    }
    out
}

/// The `name="value"` attributes of `line`, numbers as numbers, when one of
/// them is `id`.
fn attributes(line: &str) -> Option<(String, Vec<(String, ObsValue)>)> {
    let mut id = None;
    let mut fields = Vec::new();
    let mut rest = line;
    while let Some(eq) = rest.find("=\"") {
        let name: String = {
            let head = &rest[..eq];
            let start = head
                .char_indices()
                .rev()
                .take_while(|(_, c)| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
                .last()
                .map_or(eq, |(i, _)| i);
            head[start..].to_string()
        };
        let body = &rest[eq + 2..];
        let Some(close) = body.find('"') else { break };
        let text = &body[..close];
        if !name.is_empty() {
            if name == "id" {
                id = Some(text.to_string());
            }
            let value = match text.parse::<f64>() {
                Ok(v) if v.is_finite() && name != "id" => ObsValue::Num(v),
                _ => ObsValue::str(text),
            };
            fields.push((name, value));
        }
        rest = &body[close + 1..];
    }
    id.map(|id| (id, fields))
}

/// One emit per printed line (a print of several lines is several).
pub(crate) fn emits_of_lines(printed: &[String], channel: SymbolId) -> Vec<EmitRecord> {
    let mut seen: HashMap<u64, u32> = HashMap::new();
    printed
        .iter()
        .flat_map(|p| p.split('\n'))
        .enumerate()
        .map(|(n, line)| {
            let value = ObsValue::List(numbers(line).into_iter().map(ObsValue::Num).collect());
            let mut native_args: smallvec::SmallVec<[ObsValue; 8]> = smallvec::SmallVec::new();
            let key = match attributes(line) {
                Some((id, fields)) => {
                    native_args.push(ObsValue::Record(fields));
                    let path_hash = hash_str(&id);
                    let nth = seen.entry(path_hash).or_insert(0);
                    let occurrence = *nth;
                    *nth += 1;
                    EmitKey { chain_hash: hash_str("printed id"), path_hash, occurrence }
                }
                None => {
                    native_args.push(value.clone());
                    EmitKey { chain_hash: hash_str("printed line"), path_hash: 0, occurrence: n as u32 }
                }
            };
            let chain = EmitSite { chain: smallvec::SmallVec::new() };
            EmitRecord { channel, key, chain, seq: u64::MAX, native: None, native_args, value }
        })
        .collect()
}

/// Every argument of every `print` in `program`.
pub(crate) fn printed_terms(program: &Program) -> Vec<TermId> {
    program
        .terms
        .iter()
        .filter(|t| match t.op {
            TermOp::BuiltinCall(c) => {
                matches!(program.constants.get(c), ConstantValue::String(n) if n.as_str() == "print")
            }
            _ => false,
        })
        .flat_map(|t| t.inputs.iter().copied())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_read_and_digits_in_words_are_not() {
        assert_eq!(numbers("moon: x=616.25, y = -3 (12px)"), vec![616.25, -3.0, 12.0]);
        assert_eq!(numbers("title-1 #2b2a26 h2 v1.5 7"), vec![7.0]);
        assert_eq!(numbers("1e3 2.5e-2 3..4"), vec![1000.0, 0.025, 3.0, 4.0]);
    }

    #[test]
    fn a_line_with_an_id_has_its_attributes() {
        let sym = SymbolId(0);
        let line = r#"<circle id="moon" cx="616" cy="222.5" fill="none"/>"#.to_string();
        let e = &emits_of_lines(&["plain 4".into(), line], sym);
        assert_eq!(e[0].native_args[0], ObsValue::List(vec![ObsValue::Num(4.0)]));
        let cy = [crate::dm::PathStep::Field("cy".into())];
        assert_eq!(e[1].native_args[0].at(&cy), Some(&ObsValue::Num(222.5)));
    }
}
