//! What a native declares about itself: the inputs it reads, its effects,
//! its kind and its constness.

use serde::Serialize;

#[cfg(doc)]
use super::{NativeFnTable, PetalCxt};

/// The external inputs a native can read, as a bitmask — one bit per class
/// of host state that changes independently of the others. Declared at the
/// leaf where the knowledge lives ([`NativeEffects::reads`]) and propagated
/// interprocedurally by the reactive layers, so a scope, a block or a frame
/// can be re-run only when the class it depends on actually moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize)]
pub struct InputClasses(pub u16);

impl InputClasses {
    /// Reads nothing outside the program's own state.
    pub const NONE: InputClasses = InputClasses(0);
    /// Pointer position and buttons.
    pub const POINTER: InputClasses = InputClasses(1 << 0);
    /// Key state and typed text.
    pub const KEYBOARD: InputClasses = InputClasses(1 << 1);
    /// Wall-clock or frame time.
    pub const CLOCK: InputClasses = InputClasses(1 << 2);
    /// Window or pane geometry.
    pub const VIEWPORT: InputClasses = InputClasses(1 << 3);
    /// Host-owned data the binding table does not cover (a data provider, a
    /// query cache, an editor buffer) — the same thing `note_host_read` says
    /// at runtime ([`PetalCxt::note_host_read`]).
    pub const HOST_DATA: InputClasses = InputClasses(1 << 4);
    // Bit 5 was the pending-value resource table, removed with pending
    // values (the `query` package's answers are a host-data read).
    /// The per-run random stream (which the native also advances).
    pub const RNG: InputClasses = InputClasses(1 << 6);
    /// A host→script binding outside the named classes: one chosen by
    /// *argument* (`binding(sym)`, whichever binding the symbol names), or a
    /// host-specific one — a font metric table, an injected theme, a model
    /// record. The class is resolved per binding symbol rather than at the
    /// leaf.
    pub const BINDINGS: InputClasses = InputClasses(1 << 7);
    /// A game's physics world, revised once per physics step: a `query`
    /// native (`raycast`, `body_state`, `contacts`) reads it. Like
    /// [`HOST_DATA`](Self::HOST_DATA), a read is validated by a revision
    /// rather than by calling the native again, but by its own one
    /// ([`crate::env::Env::note_class_changed`]), so a scope that reads only
    /// host data is not invalidated by every physics step.
    pub const PHYSICS: InputClasses = InputClasses(1 << 8);
    /// State replicated from a network peer, revised when a message is
    /// applied. Validated by its own revision, as `PHYSICS` is.
    pub const NET: InputClasses = InputClasses(1 << 9);
    /// The frame's camera and viewport, as a projection (`world_to_screen`,
    /// `screen_ray`) reads them. Validated by its own revision, which the
    /// host *sets* to a fingerprint of the camera
    /// ([`crate::env::Env::set_class_revision`]) rather than bumping: a
    /// camera that a run sets to what it was in the run before reads as
    /// unchanged, though the host resets it at the start of every run.
    pub const CAMERA: InputClasses = InputClasses(1 << 10);

    /// The player's input devices: [`POINTER`](Self::POINTER) and
    /// [`KEYBOARD`](Self::KEYBOARD). The dependency classes report them as one
    /// class, `INPUT`.
    pub const INPUT: InputClasses = InputClasses(Self::POINTER.0 | Self::KEYBOARD.0);
    /// The classes validated by a revision the host bumps (a read records the
    /// revision it saw), as opposed to by re-evaluating a probe: each has its
    /// own counter ([`crate::run_deps::RunDeps::class_now`]).
    pub const REVISIONED: InputClasses =
        InputClasses(Self::PHYSICS.0 | Self::NET.0 | Self::CAMERA.0);

    /// Every class, by name, in bit order: what a report prints.
    pub const NAMED: [(InputClasses, &'static str); 10] = [
        (Self::POINTER, "POINTER"),
        (Self::KEYBOARD, "KEYBOARD"),
        (Self::CLOCK, "CLOCK"),
        (Self::VIEWPORT, "VIEWPORT"),
        (Self::HOST_DATA, "HOST_DATA"),
        (Self::RNG, "RNG"),
        (Self::BINDINGS, "BINDINGS"),
        (Self::PHYSICS, "PHYSICS"),
        (Self::NET, "NET"),
        (Self::CAMERA, "CAMERA"),
    ];

    pub const fn union(self, other: InputClasses) -> InputClasses {
        InputClasses(self.0 | other.0)
    }

    pub const fn contains(self, other: InputClasses) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether any class of `other` is in this set.
    pub const fn intersects(self, other: InputClasses) -> bool {
        self.0 & other.0 != 0
    }

    /// The names of the classes in this set, in bit order (`CLOCK | PHYSICS`).
    pub fn names(self) -> Vec<&'static str> {
        Self::NAMED
            .iter()
            .filter(|(c, _)| self.intersects(*c))
            .map(|(_, n)| *n)
            .collect()
    }
}

impl std::ops::BitOr for InputClasses {
    type Output = InputClasses;
    fn bitor(self, rhs: InputClasses) -> InputClasses {
        self.union(rhs)
    }
}

/// What a native does, declared once at registration
/// ([`NativeFnTable::register`]) so the reactive layers — the frame gate,
/// memoized scopes, dependency classes — can ask instead of inferring it
/// from activity counters after the call. Every native has one: registration
/// takes the row, so there is no such thing as an undeclared native.
///
/// A declaration is the *union over every path* through the native: a native
/// that reads host data on only one of its paths still declares
/// [`HOST_DATA`](InputClasses::HOST_DATA). Under-declaring is the
/// bug this row exists to prevent (a memoized scope that called the native
/// would replay stale); over-declaring only costs a validation.
///
/// Nothing here says how much a native *costs*; scope-worthiness is a
/// separate decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeEffects {
    /// What this native reads, by input class. Empty = nothing external.
    pub reads: InputClasses,
    /// The result is a pure function of the arguments and `reads`, and the
    /// call may be re-evaluated at validation time without observable
    /// consequence (`hovered`, `mouse_x`, `time`). A probe is what gives a
    /// memoized scope its early cutoff: an unchanged answer keeps the scope
    /// valid even though the input moved.
    pub probe: bool,
    /// Pushes into an output buffer (a draw command, an event).
    pub emits: bool,
    /// Does something no replay can reproduce: prints, reseeds noise,
    /// advances a counter, reaches through a
    /// handle into host state, publishes a method.
    pub effect: bool,
    /// The native is a **constant function**: the same arguments give the
    /// same result for the life of the program, on any path through it. It
    /// reads no dynamic input at all — not the tracked classes in `reads`,
    /// and not the untracked ones either (the noise seed, a font provider, a
    /// theme, the program's source, the validity of a handle) — and does
    /// nothing observable besides returning (raising on bad arguments is
    /// fine: the same arguments raise the same way every time).
    ///
    /// This is stronger than [`PURE`](Self::PURE), which only says "reads no
    /// *tracked* input and has no effect" and is what a memoized scope needs.
    /// A static value (`docs/internals/static-values.md`) built from a call
    /// to this native is computed once and kept until the source changes, so
    /// a wrong `true` here is a stale value forever, where a wrong `PURE`
    /// costs a missed replay. It is therefore opt-in: every row is dynamic
    /// unless it says otherwise ([`CONST`](Self::CONST)), and when in doubt
    /// a native stays dynamic.
    ///
    /// Ask through [`is_const`](Self::is_const), not this field: a row that
    /// sets it alongside a read, an emit or an effect contradicts itself and
    /// is treated as dynamic.
    pub constant: bool,
    /// The [`effect`](Self::effect) stays inside the execution: it lands in
    /// the `ExecutionContext` (the print buffer, the noise seed, a counter,
    /// an output buffer) or in the running stack, which
    /// a forked execution owns a copy of. A speculative run
    /// (`crate::dm::spec`) calls a contained native as usual, and its
    /// effect is discarded with the fork. An effect that is **not**
    /// contained reaches the host (a file, a network request, an editor
    /// document, a `Cell` the closure captured), and a speculative run
    /// suppresses the call instead. Meaningless without `effect`. Off by
    /// default: an embedder's effect is escaping until it says otherwise.
    pub contained: bool,
    /// The native's result must not receive feedback from direct
    /// manipulation: a literal whose only route to a dragged value goes
    /// through this native's arguments is not offered as a way to move it
    /// (docs/internals/direct-manipulation-design.md §2.5). Read by parameter
    /// discovery; nothing at run time looks at it.
    pub no_feedback: bool,
    /// The call **declares** something keyed and idempotent that the host
    /// reconciles after the run (`body`, `point_light`, `particles`,
    /// `loop_sound`): with [`emits`](Self::emits), it pushes the declaration
    /// into an output buffer. Replay rule: the same as an emit (a replayed
    /// scope's declarations are spliced back, or handed over as one segment);
    /// what the flag adds is the host's side of the contract, that a
    /// declaration no visited scope repeats is reaped. The reactive layers
    /// treat it as an emit; reports and the dependency classes name it.
    pub declares: bool,
    /// A one-shot **command**, issued per call (`apply_impulse`, `sfx`,
    /// `burst`), whose consequence the script cannot observe during the
    /// run that issues it (the host applies it later, or it reads nothing
    /// a later call in the run reads). It must return nil.
    ///
    /// Replay rule: a memoized scope records the call (native and
    /// arguments) and **re-issues** it when the scope is replayed, which is
    /// what running the code again would do. A command call whose arguments
    /// cannot be fingerprinted (a closure, a cell) or that
    /// returns something other than nil makes the scope effectful instead.
    /// A scope that issued a command is never re-executed speculatively,
    /// and a re-execution defers its commands rather than issuing them. A
    /// speculative run (direct manipulation) treats a command as an effect:
    /// suppressed unless [`contained`](Self::contained).
    pub command: bool,
    /// The answer of this native's read changes on every run (`time`,
    /// `frame_count`; not `dt` under a fixed step, which repeats). A scope
    /// that calls such a native directly on every path can never be replayed
    /// itself, because its probe always fails, so the dependency classes
    /// mark the function and its calls skip recording at compile time
    /// (`crate::static_classify::dep_classes`). Only a performance hint: a
    /// wrong `ticks` costs replays, never correctness.
    pub ticks: bool,
}

impl NativeEffects {
    /// Reads nothing, emits nothing, does nothing a replay could not
    /// reproduce: a pure function of its arguments. The row most natives
    /// want; the rest start from it.
    pub const PURE: NativeEffects = NativeEffects {
        reads: InputClasses::NONE,
        probe: false,
        emits: false,
        effect: false,
        constant: false,
        contained: false,
        no_feedback: false,
        declares: false,
        command: false,
        ticks: false,
    };

    /// [`PURE`](Self::PURE), and a constant function besides: same arguments,
    /// same result, for the life of the program, reading no dynamic input of
    /// any kind (see [`constant`](Self::constant)). A call with static
    /// arguments may be evaluated once and its result kept.
    ///
    /// Not the default, and not implied by `PURE` — `noise` (the noise seed),
    /// `is_valid` (a handle's liveness) and a text-measuring native (the
    /// host's fonts) are all pure and none is constant. Declare it only for a
    /// native whose body you have read.
    pub const CONST: NativeEffects = NativeEffects {
        constant: true,
        ..NativeEffects::PURE
    };

    /// Something a replay cannot reproduce (`print`, `noise_seed`).
    pub const EFFECT: NativeEffects = NativeEffects {
        effect: true,
        ..NativeEffects::PURE
    };

    /// Pushes into an output buffer.
    pub const EMITS: NativeEffects = NativeEffects {
        emits: true,
        ..NativeEffects::PURE
    };

    /// A **declare** native: pushes a keyed, idempotent declaration into an
    /// output buffer for the host to reconcile (see
    /// [`declares`](Self::declares)). Replays like an emit.
    pub const DECLARES: NativeEffects = NativeEffects {
        declares: true,
        ..NativeEffects::EMITS
    };

    /// A **command** native: a one-shot call whose consequence the run cannot
    /// observe, re-issued when a memoized scope that called it is replayed
    /// (see [`command`](Self::command)).
    pub const COMMAND: NativeEffects = NativeEffects {
        command: true,
        ..NativeEffects::PURE
    };

    /// A **query** native: reads the world through a revisioned class
    /// (`query(InputClasses::PHYSICS)` for `raycast` or `body_state`). A
    /// memoized scope that called it stays valid while the class's revision
    /// is unchanged; the host bumps it ([`crate::env::Env::note_class_changed`])
    /// after each step. The same row as [`reads`](Self::reads), named for
    /// what it is.
    pub const fn query(reads: InputClasses) -> NativeEffects {
        NativeEffects::reads(reads)
    }

    /// A pure function of its arguments and the given input classes, safe to
    /// re-evaluate at validation.
    pub const fn probe(reads: InputClasses) -> NativeEffects {
        NativeEffects {
            reads,
            probe: true,
            ..NativeEffects::PURE
        }
    }

    /// Reads the given classes but is not re-evaluable as a probe (its
    /// answer is not a pure function of them, or re-running it would show).
    pub const fn reads(reads: InputClasses) -> NativeEffects {
        NativeEffects {
            reads,
            ..NativeEffects::PURE
        }
    }

    /// This row pushing into an output buffer.
    pub const fn with_emits(self) -> NativeEffects {
        NativeEffects {
            emits: true,
            ..self
        }
    }

    /// This row with an effect.
    pub const fn with_effect(self) -> NativeEffects {
        NativeEffects {
            effect: true,
            ..self
        }
    }

    /// This row with its effect [`contained`](Self::contained): whatever it
    /// does lands in the execution context or the stack, so a speculative
    /// run may call it.
    pub const fn contained(self) -> NativeEffects {
        NativeEffects {
            contained: true,
            ..self
        }
    }

    /// This row marked [`no_feedback`](Self::no_feedback).
    pub const fn no_feedback(self) -> NativeEffects {
        NativeEffects {
            no_feedback: true,
            ..self
        }
    }

    /// This row [`declaring`](Self::declares): an emit the host reconciles.
    pub const fn with_declares(self) -> NativeEffects {
        NativeEffects {
            declares: true,
            emits: true,
            ..self
        }
    }

    /// This row as a [`command`](Self::command).
    pub const fn with_command(self) -> NativeEffects {
        NativeEffects {
            command: true,
            ..self
        }
    }

    /// This row with a read whose answer changes on every run
    /// ([`ticks`](Self::ticks)).
    pub const fn ticks(self) -> NativeEffects {
        NativeEffects {
            ticks: true,
            ..self
        }
    }

    /// Whether a speculative run must not call this native: it has an
    /// effect, or is a command, that is not [`contained`](Self::contained).
    pub const fn is_escaping(&self) -> bool {
        (self.effect || self.command) && !self.contained
    }

    /// The kind of engine native this row describes, in the vocabulary of
    /// the retained optimization plan: what a report calls it.
    pub const fn kind(&self) -> NativeKind {
        if self.effect {
            NativeKind::Effect
        } else if self.command {
            NativeKind::Command
        } else if self.declares {
            NativeKind::Declare
        } else if self.emits {
            NativeKind::Emit
        } else if self.reads.intersects(InputClasses(
            InputClasses::REVISIONED.0 | InputClasses::HOST_DATA.0,
        )) {
            NativeKind::Query
        } else if !self.reads.is_empty() {
            NativeKind::Read
        } else if self.is_const() {
            NativeKind::Const
        } else {
            NativeKind::Pure
        }
    }

    /// Whether a call to this native with constant arguments is itself a
    /// constant: the row opted in ([`CONST`](Self::CONST)) and declares no
    /// read, probe, emit or effect. The last part makes a self-contradicting
    /// row (`CONST.with_effect()`, a C host passing `PB_FX_CONST |
    /// PB_FX_EFFECT`) dynamic, which is the safe reading.
    ///
    /// This is the one question the static-value classifier asks of a native
    /// row; [`NativeFnTable::constness`] is the same question asked of a
    /// registered native, and also knows about the higher-order builtins.
    pub const fn is_const(self) -> bool {
        self.constant
            && self.reads.is_empty()
            && !self.probe
            && !self.emits
            && !self.effect
            && !self.command
            && !self.declares
    }

    /// This row as readable JSON, for a tool that classifies calls (the
    /// dataflow view's `natives` table): `kind` ([`NativeKind::as_str`]),
    /// `reads` (the input classes, lowercase, in bit order: `"pointer"`,
    /// `"clock"`, `"host_data"` …), and one boolean per flag: `emits`,
    /// `effect`, `declares`, `command`, `probe`, `ticks`, `contained`, and
    /// `constant` — the answer of [`is_const`](Self::is_const), not the raw
    /// field.
    pub fn to_json(&self) -> serde_json::Value {
        let reads: Vec<String> = self
            .reads
            .names()
            .into_iter()
            .map(|n| n.to_ascii_lowercase())
            .collect();
        serde_json::json!({
            "kind": self.kind().as_str(),
            "reads": reads,
            "emits": self.emits,
            "effect": self.effect,
            "declares": self.declares,
            "command": self.command,
            "probe": self.probe,
            "constant": self.is_const(),
            "ticks": self.ticks,
            "contained": self.contained,
        })
    }
}

/// What a native row amounts to, for a report: the four kinds of engine
/// native (declare, emit, command, query) and the rest. Derived from the row
/// by [`NativeEffects::kind`]; the row is what the runtime reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeKind {
    /// A constant function.
    Const,
    /// A function of its arguments, reading no tracked input.
    Pure,
    /// Reads an input class that is re-evaluated (a probe) or that nothing
    /// can validate (not a probe: the scope is effectful).
    Read,
    /// Reads host data or a revisioned class (`PHYSICS`, `NET`): valid while
    /// the revision holds.
    Query,
    /// Pushes this frame's output (a draw).
    Emit,
    /// Pushes a keyed declaration the host reconciles.
    Declare,
    /// A one-shot command, re-issued on replay.
    Command,
    /// Something no replay reproduces.
    Effect,
}

impl NativeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            NativeKind::Const => "const",
            NativeKind::Pure => "pure",
            NativeKind::Read => "read",
            NativeKind::Query => "query",
            NativeKind::Emit => "emit",
            NativeKind::Declare => "declare",
            NativeKind::Command => "command",
            NativeKind::Effect => "effect",
        }
    }
}

/// Whether a call to a registered native can be part of a static value — the
/// answer [`NativeFnTable::constness`] gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeConstness {
    /// Not known to be constant. The default for every native, and the
    /// answer for a name that is not registered at all (a `native fn`
    /// compiled without its host, as `petal lint` and the LSP do).
    Dynamic,
    /// A constant function of its arguments ([`NativeEffects::is_const`]).
    Const,
    /// A higher-order builtin the VM drives (`map`, `filter`, `reduce`,
    /// `sort_by`, `any`, `all`, `find`, and `sort` for its comparator form):
    /// the native adds nothing dynamic of its own, so the call is constant
    /// exactly when every function it is handed is one that reads and does nothing
    /// dynamic when called (the proposal's *static-pure*). With no function
    /// argument at all (`sort(xs)`) that condition is vacuous.
    ConstIfCallbacksAre,
}
