//! Native function FFI — Lua-inspired plugin system.
//!
//! Allows Rust functions to be registered and called from Petal code
//! via a stack-based API.

use serde::Serialize;

mod cxt;
mod effects;
mod signature;
mod table;

pub(crate) use cxt::CallKeySource;
pub use cxt::PetalCxt;
pub use effects::{InputClasses, NativeConstness, NativeEffects, NativeKind};
pub use signature::{NativeSignature, bind_native_args, undeclared_named_args};
pub use table::NativeFnTable;

/// Identifier for a registered native function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct NativeFnId(pub u32);

/// Result type for native functions: Ok(count) = number of results pushed.
pub type NativeResult = Result<u32, String>;

/// Signature for native functions.
pub type NativeFn = fn(&mut PetalCxt) -> NativeResult;

/// A native that owns captured state: a closure rather than a bare function
/// pointer. Registered with [`NativeFnTable::register_boxed`] /
/// [`Env::register_native_boxed`](crate::env::Env::register_native_boxed).
///
/// This is what an embedder reaches for when one Rust function serves many
/// natives — a C bridge forwarding to a host callback plus its `userdata`, a
/// scripting layer registering one native per host command — so it does not
/// need a pool of monomorphized trampolines or a global dispatch table.
///
/// It is `Fn`, not `FnMut`: the table is shared by every run of the `Env`, so
/// a native that mutates its captures does so through `Cell`/`RefCell`. It
/// need not be `Send` (an `Env` is not). The captured state belongs to the
/// `Env`, not to an execution: a forked execution
/// ([`Env::fork_execution`](crate::env::Env::fork_execution),
/// `set_speculative` aside) calls the same closure and sees the same captures.
pub type BoxedNativeFn = Box<dyn Fn(&mut PetalCxt) -> NativeResult>;
