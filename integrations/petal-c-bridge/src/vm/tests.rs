use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

fn out_ints(vm: &mut Vm) -> Vec<i64> {
    let sym = vm.env.intern_symbol("out");
    vm.env
        .take_output_buffer(sym)
        .into_iter()
        .map(|v| match v {
            Value::Int(i) => i,
            other => panic!("expected an int, got {other:?}"),
        })
        .collect()
}

static FREED: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn add_one(call: *mut natives::PbCall, userdata: *mut c_void) -> i32 {
    let base = unsafe { *(userdata as *const i64) };
    let arg = unsafe { &*pb_call_arg(call, 0) };
    crate::builder::pb_builder_int(pb_call_result(call), base + arg.integer);
    0
}

unsafe extern "C" fn free_i64(userdata: *mut c_void) {
    drop(unsafe { Box::from_raw(userdata as *mut i64) });
    FREED.fetch_add(1, Ordering::SeqCst);
}

use crate::natives::{pb_call_arg, pb_call_result};

/// `PB_FX_CONST` is the only way a C native becomes a constant function:
/// flags `0` (`PB_FX_PURE`) stay dynamic, and the flag is ignored next
/// to an effect or a read.
#[test]
fn only_pb_fx_const_makes_a_native_constant() {
    use petal::native_fn::NativeConstness;
    let mut vm = Vm::new();
    for (name, flags, want) in [
        ("k_pure", 0, NativeConstness::Dynamic),
        ("k_const", natives::FX_CONST, NativeConstness::Const),
        (
            // The deprecated pending flags are accepted and ignored.
            "k_const_pending",
            natives::FX_CONST | natives::FX_PENDING_ALLOW,
            NativeConstness::Const,
        ),
        (
            "k_const_effect",
            natives::FX_CONST | natives::FX_EFFECT,
            NativeConstness::Dynamic,
        ),
        (
            "k_const_reads",
            natives::FX_CONST | natives::FX_READS_HOST_DATA,
            NativeConstness::Dynamic,
        ),
        (
            "k_const_probe",
            natives::FX_CONST | natives::FX_PROBE,
            NativeConstness::Dynamic,
        ),
        ("k_effect", natives::FX_EFFECT, NativeConstness::Dynamic),
    ] {
        let cb = HostCallback::new(name, flags, add_one, std::ptr::null_mut(), None);
        let id = natives::register_callback(&mut vm.env, cb);
        assert_eq!(vm.env.native_constness(id), want, "{name}");
        assert_eq!(vm.env.native_constness_of_name(name), want, "{name}");
    }
    let sym = vm.env.intern_symbol("out");
    let id = natives::register_emitter(&mut vm.env, "k_emit", sym, "tag");
    assert_eq!(vm.env.native_constness(id), NativeConstness::Dynamic);
}

#[test]
fn boxed_native_owns_and_frees_its_userdata() {
    FREED.store(0, Ordering::SeqCst);
    let mut vm = Vm::new();
    let ud = Box::into_raw(Box::new(100i64)) as *mut c_void;
    let cb = HostCallback::new("add_base", 0, add_one, ud, Some(free_i64));
    natives::register_callback(&mut vm.env, cb);
    vm.load(
        "import io; native fn add_base(n)\npush_output(symbol(\"out\"), add_base(5))\n",
        None,
        "t".into(),
    )
    .unwrap();
    vm.run().unwrap();
    assert_eq!(out_ints(&mut vm), vec![105]);
    // A reload keeps the same closure (and userdata).
    vm.reload_with("import io; native fn add_base(n)\npush_output(symbol(\"out\"), add_base(7))\n")
        .unwrap();
    vm.run().unwrap();
    assert_eq!(out_ints(&mut vm), vec![107]);
    assert_eq!(FREED.load(Ordering::SeqCst), 0);
    drop(vm);
    assert_eq!(FREED.load(Ordering::SeqCst), 1);
}

/// A crate layering its own entry points: it configures a `Vm`, hands
/// out the `pb_vm*`, keeps driving the same VM from Rust, and publishes
/// its own failures through `pb_vm_last_error`.
#[test]
fn a_rust_owned_vm_is_shared_with_c() {
    let mut vm = Vm::new();
    vm.load(
        "import io; state n = 0\nn += 1\npush_output(symbol(\"out\"), n)\n",
        None,
        "t".into(),
    )
    .unwrap();
    let ptr = VmHandle::into_raw(vm);
    assert_eq!(pb_vm_run(ptr), Status::Ok);
    {
        let vm = unsafe { VmHandle::vm_mut(ptr) }.unwrap();
        assert_eq!(out_ints(vm), vec![1]);
        vm.run().unwrap();
        assert_eq!(out_ints(vm), vec![2]);
        vm.restart().unwrap();
        vm.run().unwrap();
        assert_eq!(out_ints(vm), vec![1]);
        vm.set_last_error(Some(BridgeError::new(Status::NotFound, "no such screen")));
    }
    let err = pb_vm_last_error(ptr);
    assert!(!err.is_null());
    assert_eq!(unsafe { &*err }.code, Status::NotFound);
    unsafe { VmHandle::vm_mut(ptr) }
        .unwrap()
        .set_last_error(None);
    assert!(pb_vm_last_error(ptr).is_null());
    assert!(unsafe { VmHandle::vm_mut(std::ptr::null_mut()) }.is_none());
    pb_vm_destroy(ptr);
}

#[test]
fn vec3_binds_and_decodes_natively() {
    let mut vm = Vm::new();
    vm.bind("v", HostValue::Vec3(1.0, 2.0, 3.0));
    vm.load(
        "import io; import vec2; let v = binding(symbol(\"v\"))\npush_output(symbol(\"out\"), v + vec3(0.5, 0, -1))\n",
        None,
        "t".into(),
    )
    .unwrap();
    vm.run().unwrap();
    let sym = vm.env.intern_symbol("out");
    let vals = vm.env.take_output_buffer(sym);
    let mut arena = crate::view::ViewArena::new();
    let first = arena.decode(&vals, vm.env.heap(), &crate::view::Names::NONE);
    arena.finish();
    let node = unsafe { &*arena.node_ptr(first) };
    assert_eq!(node.kind, crate::view::Kind::Vec3 as u32);
    assert_eq!((node.number, node.y, node.z), (1.5, 2.0, 2.0));
}

/// A `map` crosses in both directions: built with `pb_builder_begin_dict`,
/// it is a script `Map` (content-keyed), and it decodes back as `PB_DICT`
/// with key and value children alternating.
#[test]
fn dict_binds_and_decodes_as_alternating_children() {
    let mut vm = Vm::new();
    vm.bind(
        "m",
        HostValue::Dict(vec![
            (HostValue::Int(1), HostValue::Str("one".into())),
            (HostValue::List(vec![HostValue::Int(2)]), HostValue::Bool(true)),
        ]),
    );
    vm.load(
        "import io; let m = binding(symbol(\"m\"))\n\
         m[3] = m[[2]]\n\
         push_output(symbol(\"out\"), m)\n",
        None,
        "t".into(),
    )
    .unwrap();
    vm.run().unwrap();
    let sym = vm.env.intern_symbol("out");
    let vals = vm.env.take_output_buffer(sym);
    let mut arena = crate::view::ViewArena::new();
    let first = arena.decode(&vals, vm.env.heap(), &crate::view::Names::NONE);
    arena.finish();
    let node = unsafe { &*arena.node_ptr(first) };
    assert_eq!(node.kind, crate::view::Kind::Dict as u32);
    assert_eq!(node.count, 6);
    let child = |i: usize| unsafe { &*node.items.add(i) };
    assert_eq!((child(0).kind, child(0).integer), (crate::view::Kind::Int as u32, 1));
    assert_eq!(child(2).kind, crate::view::Kind::List as u32);
    assert_eq!((child(4).integer, child(5).kind), (3, crate::view::Kind::Bool as u32));
}

/// A handle decodes as slot in `integer`, serial in `count` and the class
/// name in `str` (docs/usage/embedding-c.md, the value table).
#[test]
fn a_handle_decodes_slot_serial_and_class_name() {
    let mut vm = Vm::new();
    let class = vm.env.register_handle_class(petal::HandleClass {
        name: "Actor".to_string(),
        is_valid: Box::new(|_, _| true),
        describe: Box::new(|slot, serial| format!("Actor({slot}, {serial})")),
        call_method: Box::new(|_, m| Err(format!("no method {m}"))),
    });
    let h = vm.env.make_handle(class, 7, 3);
    let (p, n) = vm.keep_view(&[h]);
    assert_eq!(n, 1);
    let node = unsafe { &*p };
    assert_eq!(node.kind, crate::view::Kind::Handle as u32);
    assert_eq!((node.integer, node.count), (7, 3));
    assert_eq!(node.number, class.0 as f64, "the class index");
    let name = unsafe { std::slice::from_raw_parts(node.str_ as *const u8, node.str_len) };
    assert_eq!(name, b"Actor");
}

/// A run that fails is not rolled back: `state` keeps what it wrote before
/// the error, and the next run carries on from there
/// (docs/game-engine-features/frame-contract.md, "Errors").
#[test]
fn a_failed_run_keeps_the_state_it_wrote_and_the_next_run_goes_on() {
    let mut vm = Vm::new();
    vm.load(
        "state n = 0\nn += 1\nprint(n)\nif n == 2 then print(1 / 0) end\n",
        None,
        "t".into(),
    )
    .unwrap();
    vm.run().unwrap();
    assert!(vm.run().is_err(), "the second run divides by zero");
    vm.run().unwrap();
    assert_eq!(vm.env.take_output(), ["1", "2", "3"]);
}

#[test]
fn reload_compile_errors_are_structured_without_recompiling() {
    let mut vm = Vm::new();
    vm.load(
        "import io; state n = 0\nn += 1\npush_output(symbol(\"out\"), n)\n",
        None,
        "main.ptl".into(),
    )
    .unwrap();
    vm.run().unwrap();
    let err = vm.reload_with("state n = 0\nn += (\n").unwrap_err();
    assert_eq!(err.code, Status::Compile);
    assert!(!err.phase.is_empty());
    assert_eq!(err.items[0].file, "main.ptl");
    assert!(err.items[0].line >= 2);
    // The old program still runs, with its state.
    vm.run().unwrap();
    assert_eq!(out_ints(&mut vm), vec![2]);
}

/// A `const` built with a native this VM did not register constant
/// loads and runs as a `let`; the diagnostics text is where the host
/// learns of it, on the load and again on a reload, and it is gone once
/// the native is constant or the declaration is a `let`.
#[test]
fn a_const_that_is_not_constant_is_in_the_diagnostics_text() {
    use petal::native_fn::NativeEffects;
    fn ticks(cxt: &mut petal::native_fn::PetalCxt) -> Result<u32, String> {
        cxt.push_int(7);
        Ok(1)
    }
    fn text(vm: &mut Vm, errors_only: bool) -> String {
        let pid = vm.loaded().unwrap().program_id;
        if errors_only {
            vm.env.error_diagnostics_text(pid)
        } else {
            vm.env.diagnostics_text(pid)
        }
    }
    let src = "import io
native fn ticks() -> int
const T = ticks()
let unused = 1
push_output(symbol(\"out\"), T)
";
    let mut vm = Vm::new();
    vm.env.register_native("ticks", ticks, NativeEffects::PURE);
    vm.load(src, None, "main.ptl".into()).unwrap();
    vm.run().unwrap();
    assert_eq!(out_ints(&mut vm), vec![7]);
    let errors = text(&mut vm, true);
    assert!(
        errors.contains("error: `T` is declared `const` but is not constant"),
        "{errors}"
    );
    assert!(errors.contains("ticks, which is not declared constant"), "{errors}");
    assert!(!errors.contains("warning:"), "{errors}");
    assert!(text(&mut vm, false).contains(&errors));

    // Still there after a reload that keeps the `const`...
    vm.reload_with(&src.replace("let unused = 1", "let unused = 2")).unwrap();
    assert!(text(&mut vm, true).contains("`T` is declared `const`"));
    // ...and gone when the declaration stops claiming it.
    vm.reload_with(&src.replace("const T", "let T")).unwrap();
    assert_eq!(text(&mut vm, true), "");

    // The same script under a VM that registers the native constant has
    // nothing to say.
    let mut vm = Vm::new();
    vm.env.register_native("ticks", ticks, NativeEffects::CONST);
    vm.load(src, None, "main.ptl".into()).unwrap();
    vm.run().unwrap();
    assert_eq!(text(&mut vm, true), "");
}

/// `pb_vm_last_reload_json` says what the reload did to the constants,
/// and which `state` kept a value its initializer no longer gives.
#[test]
fn the_reload_report_names_constants_and_stale_seeds() {
    let src = "import io
let TILES = [{w: 2}, {w: 3}]
let NAMES = [\"ab\", \"c\"]
state widths = map(TILES, fn(t) t.w end)
state n = 0
n += 1
push_output(symbol(\"out\"), n + len(NAMES[n % 2]) + TILES[n % 2].w + widths[0])
";
    let mut vm = Vm::new();
    vm.load(src, None, "main.ptl".into()).unwrap();
    vm.run().unwrap();
    assert_eq!(out_ints(&mut vm), vec![1 + 1 + 3 + 2]);

    // A table edited by shape: it is rebuilt, the other one is kept,
    // and the state seeded from it is stale.
    vm.reload_with(&src.replace("{w: 3}]", "{w: 3}, {w: 4}]")).unwrap();
    let json = reload_report_json(vm.last_reload().unwrap());
    assert_eq!(json["outcome"], "recompiled");
    let statics = &json["statics"];
    assert_eq!(statics["rebuilt_names"], serde_json::json!(["TILES"]), "{statics}");
    assert!(statics["kept"].as_u64().unwrap() >= 1, "{statics}");
    assert_eq!(statics["stale_seeds"][0]["name"], "widths");
    assert_eq!(statics["stale_seeds"][0]["read"], "TILES");
    assert_eq!(statics["cleared"], serde_json::Value::Null);
    vm.run().unwrap();
    assert_eq!(out_ints(&mut vm), vec![2 + 2 + 2 + 2]);

    // With the cache off there is nothing to report.
    vm.env.set_static_cache(false);
    vm.run().unwrap();
    vm.reload_with(src).unwrap();
    assert!(reload_report_json(vm.last_reload().unwrap()).get("statics").is_none());
}

#[test]
fn missing_function_is_not_found_and_failures_are_runtime() {
    let mut vm = Vm::new();
    vm.load(
        "fn f(x)\n  assert(x > 0, \"x must be positive\")\n  x\nend\n",
        None,
        "t".into(),
    )
    .unwrap();
    vm.run().unwrap();
    assert!(vm.has_function("f"));
    assert!(!vm.has_function("g"));
    assert_eq!(vm.call("g", &[]).unwrap_err().code, Status::NotFound);
    let err = vm.call("f", &[HostValue::Int(-1)]).unwrap_err();
    assert_eq!(err.code, Status::Runtime);
    assert!(
        err.message.contains("x must be positive"),
        "{}",
        err.message
    );
    assert!(vm.call("f", &[HostValue::Int(3)]).is_ok());
}

/// A failed host call must not leave its frames under the next one
/// (a downstream engine's `agent_call`: every later trace listed the earlier
/// failures again).
#[test]
fn a_failed_call_does_not_show_up_in_a_later_trace() {
    let mut vm = Vm::new();
    vm.load(
        "fn find(id)\n  assert(id > 0, \"no such id\")\n  id\nend\n\
         fn agent_call(id)\n  find(id) + 1\nend\n\
         fn other(x)\n  assert(false, \"other failed\")\nend\n",
        None,
        "t".into(),
    )
    .unwrap();
    vm.run().unwrap();
    let first = vm.call("agent_call", &[HostValue::Int(0)]).unwrap_err().message;
    assert_eq!(first.matches("in find()").count(), 1, "{first}");
    for _ in 0..3 {
        let again = vm.call("agent_call", &[HostValue::Int(0)]).unwrap_err().message;
        assert_eq!(again, first);
    }
    // A different failure names only its own calls.
    let other = vm.call("other", &[HostValue::Int(0)]).unwrap_err().message;
    assert!(!other.contains("find()") && !other.contains("agent_call"), "{other}");
    // The JSON entry point is the same call.
    let err = vm.call_json("agent_call", Some("[0]")).unwrap_err();
    assert_eq!((err.code, err.message), (Status::Runtime, first));
    assert!(vm.call_json("agent_call", Some("[2]")).is_ok());
    // And a frame after all that runs.
    vm.run().unwrap();
}

/// Nor do the frames of a run that failed: a hook called after a frame
/// errored reports its own failure, not the frame's.
#[test]
fn a_failed_run_does_not_show_up_in_a_later_call_trace() {
    let mut vm = Vm::new();
    vm.load(
        "fn hook(x)\n  assert(x > 0, \"bad x\")\n  x\nend\n\
         fn frame(n)\n  assert(n < 2, \"frame failed\")\nend\n\
         state n = 0\nn += 1\nframe(n)\n",
        None,
        "t".into(),
    )
    .unwrap();
    vm.run().unwrap();
    let clean = vm.call("hook", &[HostValue::Int(0)]).unwrap_err().message;
    let failed = vm.run().unwrap_err().message;
    assert!(failed.contains("in frame()"), "{failed}");
    let after = vm.call("hook", &[HostValue::Int(0)]).unwrap_err().message;
    assert_eq!(after, clean);
    assert!(vm.call("hook", &[HostValue::Int(1)]).is_ok());
}

fn printed(vm: &mut Vm) -> String {
    vm.run().unwrap();
    vm.env.take_output().join("|")
}

/// Every kind of value a `state` can hold and a document can carry.
const WORLD: &str = "import io; import vec2
enum Kind
  empty,
  road(lanes),
  tower(height, owner),
end
class Tile
  kind,
  at,
end
let grown = fn(t) Tile(Kind.tower(t, \"me\"), vec2(t, 0.5)) end
state tick = 0
tick += 1
state grid = {size: {w: 2, h: 1}, cells: [Tile(Kind.empty, vec2(0, 0)), Tile(Kind.road(2), vec2(1, 0))]}
state var log = [\"start\"]
state table = freeze({b: [1, 2.5, nil, true], a: {deep: [[1], [2, [3]]]}})
state where = vec3(1, 2, 3)
state odd = {far: 1e308 * 10.0, none: nil, tag: symbol(\"north\")}
state samples = f64_array(2)
fn bump(key)
  state count = 0
  count += tick
  count
end
let counts = for k in [\"a\", \"b\"] do bump(k) end
if tick % 2 == 0 then
  grid = {size: grid.size, cells: grid.cells ++ [grown(tick)]}
  set log = log ++ [\"t{tick}\"]
end
print(tick, grid, log, table, frozen(table), where, odd.far, odd.none, odd.tag == symbol(\"north\"), samples, counts)
";

#[test]
fn state_saved_from_one_vm_loads_into_another() {
    let mut a = Vm::new();
    a.load(WORLD, None, "world.ptl".into()).unwrap();
    for _ in 0..4 {
        printed(&mut a);
    }
    let saved = a.save_state().unwrap();
    let report: serde_json::Value = serde_json::from_str(a.state_report()).unwrap();
    assert_eq!(report["op"], "save");
    assert_eq!(report["skipped"], serde_json::json!([]), "everything in WORLD can be saved");
    assert_eq!(report["slots"], 9, "seven top-level slots and one inside `bump` per loop iteration");
    // Saving is a read: twice gives the same bytes.
    assert_eq!(a.save_state().unwrap(), saved);
    let (a5, a6) = (printed(&mut a), printed(&mut a));

    // A second VM running the same program, loaded before its first run,
    // carries on exactly where the first was.
    let mut b = Vm::new();
    b.load(WORLD, None, "world.ptl".into()).unwrap();
    b.load_state(&saved).unwrap();
    let report: serde_json::Value = serde_json::from_str(b.state_report()).unwrap();
    assert_eq!((&report["op"], &report["dropped"]), (&serde_json::json!("load"), &serde_json::json!([])));
    // The one thing a document does not carry: `frozen(table)`.
    let unfrozen = |s: &str| s.replacen("} true vec3", "} false vec3", 1);
    assert!(a5.contains("} true vec3"), "{a5}");
    assert_eq!(printed(&mut b), unfrozen(&a5));
    assert_eq!(printed(&mut b), unfrozen(&a6));
    assert_eq!(b.save_state().unwrap(), a.save_state().unwrap());

    // Undo in place: the first VM goes back to the save point and replays
    // the same two frames, any number of times, with memoization on or off.
    for memo in [true, false, true] {
        let policy = a.env.policy().with_memo(memo);
        a.env.set_policy(policy);
        a.load_state(&saved).unwrap();
        assert_eq!(printed(&mut a), unfrozen(&a5));
        assert_eq!(printed(&mut a), unfrozen(&a6));
    }
}

#[test]
fn state_survives_a_code_edit_by_the_reload_rules() {
    let v1 = "state kept = 0\nkept += 1\nstate removed = 100\nremoved += 1\n\
              state on_done = fn() 1 end\nprint(kept, removed)\n";
    let v2 = "state kept = 0\nkept += 1\nstate added = 50\nadded += 1\n\
              state on_done = fn() 1 end\nprint(kept, added, on_done())\n";
    let mut vm = Vm::new();
    vm.load(v1, None, "main.ptl".into()).unwrap();
    printed(&mut vm);
    assert_eq!(printed(&mut vm), "2 102");
    let saved = vm.save_state().unwrap();
    // What cannot be stored is named, not written as text.
    let report: serde_json::Value = serde_json::from_str(vm.state_report()).unwrap();
    assert_eq!(report["slots"], 2);
    assert_eq!(report["skipped"], serde_json::json!([{"name": "on_done", "holds": "a function"}]));
    assert!(!saved.contains("on_done"), "{saved}");

    // A new process, with the edited program.
    let mut vm = Vm::new();
    vm.load(v2, None, "main.ptl".into()).unwrap();
    vm.load_state(&saved).unwrap();
    let report: serde_json::Value = serde_json::from_str(vm.state_report()).unwrap();
    assert_eq!(report, serde_json::json!({"op": "load", "slots": 1, "dropped": ["removed"]}));
    // `kept` carries on; `added` and the function start from their initializers.
    assert_eq!(printed(&mut vm), "3 51 1");
    // The next save no longer has the removed slot.
    assert!(!vm.save_state().unwrap().contains("removed"));

    // The same VM, reloaded in place and then put back to the save point.
    let mut vm = Vm::new();
    vm.load(v1, None, "main.ptl".into()).unwrap();
    printed(&mut vm);
    printed(&mut vm);
    printed(&mut vm);
    vm.reload_with(v2).unwrap();
    assert_eq!(printed(&mut vm), "4 51 1");
    vm.load_state(&saved).unwrap();
    assert_eq!(printed(&mut vm), "3 51 1");
}

#[test]
fn an_unusable_state_document_changes_nothing() {
    let mut vm = Vm::new();
    assert_eq!(vm.save_state().unwrap_err().code, Status::NotLoaded);
    assert_eq!(vm.load_state("{}").unwrap_err().code, Status::NotLoaded);
    vm.load("state n = 0\nn += 1\nprint(n)\n", None, "t".into()).unwrap();
    assert_eq!(printed(&mut vm), "1");
    for (doc, why) in [
        ("{", "not valid JSON"),
        ("[]", "not a Petal state storage file"),
        ("{\"format\": \"petal-state\", \"version\": 99, \"slots\": []}", "version 99"),
        (
            "{\"format\": \"petal-state\", \"version\": 1, \"slots\": [{\"name\": \"other\", \"value\": 1}]}",
            "written by a different script",
        ),
        (
            "{\"format\": \"petal-state\", \"version\": 1, \"slots\": [{\"name\": \"n\", \"value\": {\"$petal\": \"what\"}}]}",
            "unknown value tag",
        ),
    ] {
        let err = vm.load_state(doc).unwrap_err();
        assert_eq!(err.code, Status::InvalidArg, "{doc}");
        assert!(err.message.contains(why), "{}", err.message);
    }
    assert_eq!(printed(&mut vm), "2");
    // A hand-written document, by name; and an empty one clears the state.
    vm.load_state("{\"format\": \"petal-state\", \"version\": 1, \"slots\": [{\"name\": \"n\", \"value\": 40}]}")
        .unwrap();
    assert_eq!(printed(&mut vm), "41");
    vm.load_state("{\"format\": \"petal-state\", \"version\": 1, \"slots\": []}").unwrap();
    assert_eq!(printed(&mut vm), "1");

    let dir = std::env::temp_dir().join(format!("petal-c-bridge-state-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("save.json");
    printed(&mut vm);
    vm.save_state_file(&file).unwrap();
    printed(&mut vm);
    vm.load_state_file(&file).unwrap();
    assert_eq!(printed(&mut vm), "3");
    assert_eq!(vm.load_state_file(&dir.join("nope.json")).unwrap_err().code, Status::Io);
    assert_eq!(vm.save_state_file(&dir.join("no/such/dir.json")).unwrap_err().code, Status::Io);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_json_call_binds_by_name_and_follows_the_declared_types() {
    let mut vm = Vm::new();
    vm.load(
        "enum Kind\n  road(lanes),\n  empty,\nend\n\
         fn toll(id: string, cents: int = 25, rate: float = 0.5, note = \"-\")\n  \
           \"{id} {cents} {type(cents)} {rate} {type(rate)} {note}\"\nend\n\
         fn lanes(k)\n  match k\n    when Kind.road(n) -> n\n    when _ -> 0\n  end\nend\n\
         fn over(a)\n  \"one\"\nend\nfn over(a, b)\n  \"two\"\nend\n\
         fn none()\n  7\nend\n",
        None,
        "t".into(),
    )
    .unwrap();
    vm.run().unwrap();
    fn text(vm: &mut Vm, function: &str, args: Option<&str>) -> String {
        let p = vm.call_json(function, args).unwrap();
        let node = unsafe { &*p };
        if node.kind == crate::view::Kind::Int as u32 {
            return node.integer.to_string();
        }
        unsafe { std::ffi::CStr::from_ptr(node.str_) }.to_str().unwrap().to_string()
    }
    // By name: defaults fill what is left out, in any order.
    assert_eq!(text(&mut vm, "toll", Some(r#"{"id": "a"}"#)), "a 25 int 0.5 float -");
    assert_eq!(
        text(&mut vm, "toll", Some(r#"{"note": "n", "rate": 2, "id": "a"}"#)),
        "a 25 int 2.0 float n"
    );
    // By position; a whole float for an int, a whole number for a float.
    assert_eq!(text(&mut vm, "toll", Some(r#"["b", 40.0, 3]"#)), "b 40 int 3.0 float -");
    assert_eq!(text(&mut vm, "none", None), "7");
    assert_eq!(text(&mut vm, "none", Some("{}")), "7");
    // Values are spelled as in a state document.
    assert_eq!(
        text(&mut vm, "lanes", Some(r#"[{"$petal": "enum", "tag": "Kind.road", "data": [3]}]"#)),
        "3"
    );
    // An overload set is resolved by count; nothing is coerced.
    assert_eq!(text(&mut vm, "over", Some("[1, 2]")), "two");

    let err = |vm: &mut Vm, function: &str, args: &str| vm.call_json(function, Some(args)).unwrap_err();
    let e = err(&mut vm, "toll", r#"{"id": "a", "cents": "abc"}"#);
    assert_eq!(e.code, Status::InvalidArg);
    assert_eq!(e.message, "toll(): parameter 'cents' is declared int, got a string (\"abc\")");
    assert_eq!(err(&mut vm, "toll", r#"["a", 2.5]"#).code, Status::InvalidArg);
    assert_eq!(err(&mut vm, "toll", "3").code, Status::InvalidArg);
    assert_eq!(err(&mut vm, "nope", "[]").code, Status::NotFound);
    let e = err(&mut vm, "toll", r#"{"cents": 1}"#);
    assert_eq!(e.code, Status::Runtime);
    assert!(e.message.contains("missing a value for parameter 'id'"), "{}", e.message);
    let e = err(&mut vm, "toll", r#"{"id": "a", "bogus": 1}"#);
    assert!(e.message.contains("no parameter named 'bogus'"), "{}", e.message);
    let e = err(&mut vm, "lanes", r#"[{"$petal": "what"}]"#);
    assert_eq!(e.code, Status::InvalidArg);
    assert!(e.message.contains("lanes(): argument 1"), "{}", e.message);

    let info = vm.function_json("toll").unwrap();
    assert_eq!(info["name"], "toll");
    assert_eq!(
        info["params"][1],
        serde_json::json!({"name": "cents", "type": "int", "has_default": true, "default_source": "25"})
    );
    assert_eq!(info["params"][3]["type"], serde_json::Value::Null);
    assert_eq!(vm.function_json("over").unwrap()["params"], serde_json::Value::Null);
    assert!(vm.function_json("nope").is_none());
}

#[test]
fn diagnostics_are_available_as_json() {
    let mut vm = Vm::new();
    assert!(vm.diagnostics_json().is_none());
    vm.load("let n: int = \"one\"\nprint(n)\n", None, "main.ptl".into()).unwrap();
    let json = vm.diagnostics_json().unwrap();
    assert_eq!((json["errors"].as_u64(), json["warnings"].as_u64()), (Some(0), Some(1)), "{json}");
    let item = &json["items"][0];
    assert_eq!(item["severity"], "warning");
    assert_eq!(item["line"], 1);
    assert!(item["message"].as_str().unwrap().contains("int"), "{item}");
    // A clean reload clears them.
    vm.reload_with("let n: int = 1\nprint(n)\n").unwrap();
    assert_eq!(vm.diagnostics_json().unwrap()["items"], serde_json::json!([]));
}

/// After a reload the host prints what the edit introduced, not every
/// standing warning again.
#[test]
fn a_reload_reports_only_the_findings_the_edit_introduced() {
    let base = "fn double(x: int) x end\nlet a = double(\"one\")\nlet b = 4\nprint(a, b)\n";
    let mut vm = Vm::new();
    vm.load(base, None, "main.ptl".into()).unwrap();
    assert_eq!(vm.diagnostics_json().unwrap()["warnings"], 1);
    assert_eq!(vm.new_diagnostics_text(false), "", "before any reload");

    // The edit adds a second mistake, two lines below a new comment.
    let edited = base.replace("let b = 4", "// moved\nlet b: string = 4");
    vm.reload_with(&edited).unwrap();
    assert_eq!(vm.diagnostics_json().unwrap()["warnings"], 2);
    let new = vm.new_diagnostics_text(false);
    assert_eq!(new.matches("warning:").count(), 1, "{new}");
    assert!(new.contains("line 4"), "{new}");
    assert_eq!(vm.new_diagnostics_text(true), "", "a warning is not an error");

    // An edit that changes a value is not checked again; one that fixes
    // the mistake introduces nothing.
    vm.reload_with(&edited.replace("print(a, b)", "print(b, a)")).unwrap();
    assert_eq!(vm.new_diagnostics_text(false), "");
}

#[test]
fn sources_changed_tracks_the_entry_file() {
    let dir = std::env::temp_dir().join(format!("petal-c-bridge-watch-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.ptl");
    std::fs::write(&main, "import io; push_output(symbol(\"out\"), 1)\n").unwrap();
    let mut vm = Vm::new();
    let src = std::fs::read_to_string(&main).unwrap();
    vm.load(&src, Some(&main), main.display().to_string())
        .unwrap();
    assert_eq!(vm.source_paths(), vec![main.clone()]);
    assert!(!vm.sources_changed());
    assert!(vm.changed_sources().is_empty());
    // A length change is detected even within one mtime tick.
    std::fs::write(&main, "import io; push_output(symbol(\"out\"), 22)\n").unwrap();
    assert!(vm.sources_changed());
    assert_eq!(vm.changed_sources(), vec![main.clone()]);
    vm.reload().unwrap();
    assert!(!vm.sources_changed());
    assert!(vm.changed_sources().is_empty());
    vm.run().unwrap();
    assert_eq!(out_ints(&mut vm), vec![22]);
    std::fs::remove_dir_all(&dir).ok();
}

/// A reload does only what the edit calls for, a value can be set
/// without the file changing, and the running text is what to write when
/// the drag ends.
#[test]
fn reload_takes_the_cheap_path_and_set_config_needs_no_file_write() {
    let dir =
        std::env::temp_dir().join(format!("petal-c-bridge-config-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.ptl");
    let config = dir.join("config.ptl");
    let entry = "import io; import ./config
state n = 0
n += config.LOOK.step
push_output(symbol(\"out\"), n)
";
    let knobs = "// knobs
pub let LOOK = tunable({step: 2, fog: 0.5})
";
    std::fs::write(&main, entry).unwrap();
    std::fs::write(&config, knobs).unwrap();
    let mut vm = Vm::new();
    vm.load_file(&main).unwrap();
    vm.run().unwrap();
    assert_eq!(out_ints(&mut vm), vec![2]);
    assert!(vm.last_reload().is_none());
    let work = vm.env.work_counters();

    // A value edit in the module file: patched, nothing compiled.
    std::fs::write(&config, "// knobs
pub let LOOK = tunable({step: 10, fog: 0.5})
").unwrap();
    assert!(vm.sources_changed());
    vm.reload().unwrap();
    assert_eq!(vm.last_reload().unwrap().outcome, ReloadOutcome::Patched);
    assert!(!vm.sources_changed());
    vm.run().unwrap();
    assert_eq!(out_ints(&mut vm), vec![12]);

    // A comment: relocated.
    std::fs::write(&main, format!("// the game
{entry}")).unwrap();
    vm.reload().unwrap();
    assert_eq!(vm.last_reload().unwrap().outcome, ReloadOutcome::Relocated);
    assert_eq!(vm.env.work_counters(), work);

    // A drag: the value changes, the file does not.
    vm.set_tunable(None, "LOOK.step", &StaticValue::int(100)).unwrap();
    assert_eq!(vm.last_reload().unwrap().outcome, ReloadOutcome::Patched);
    assert!(!vm.sources_changed());
    vm.run().unwrap();
    assert_eq!(out_ints(&mut vm), vec![112]);
    assert_eq!(vm.env.work_counters(), work);
    let json = reload_report_json(vm.last_reload().unwrap());
    assert_eq!(json["outcome"], "patched");
    assert_eq!(json["values"][0]["path"], "LOOK.step");
    assert_eq!(json["values"][0]["new"], 100);
    // A different type needs the file and a reload; nothing changes.
    let err = vm
        .set_tunable(Some(&config), "LOOK.step", &StaticValue::float(1.5))
        .unwrap_err();
    assert_eq!(err.code, Status::NeedsReload);
    assert_eq!(
        vm.set_config(None, "NOPE", &StaticValue::int(1)).unwrap_err().code,
        Status::NotFound
    );

    // The drag ends: the host writes the running text, and the reload
    // that follows has nothing to do.
    let text = vm.source_text(Some(&config)).unwrap().to_string();
    assert_eq!(text, "// knobs\npub let LOOK = tunable({step: 100, fog: 0.5})\n");
    std::fs::write(&config, &text).unwrap();
    assert!(vm.sources_changed());
    vm.reload().unwrap();
    assert_eq!(vm.last_reload().unwrap().outcome, ReloadOutcome::Unchanged);
    assert_eq!(vm.env.work_counters(), work);
    assert_eq!(vm.source_text(None).unwrap(), format!("// the game\n{entry}"));
    assert_eq!(vm.source_text(Some(&main)).unwrap(), format!("// the game\n{entry}"));

    // A structural edit recompiles.
    std::fs::write(&main, format!("{entry}push_output(symbol(\"out\"), 7)\n")).unwrap();
    vm.reload().unwrap();
    assert_eq!(vm.last_reload().unwrap().outcome, ReloadOutcome::Recompiled);
    vm.run().unwrap();
    assert_eq!(out_ints(&mut vm), vec![212, 7]);
    std::fs::remove_dir_all(&dir).ok();
}

/// A `let X = tunable(…)` setting, with no `config`: set by name, and
/// reported as `tunable` in the reload JSON
/// (docs/tasks/lifecycle-annotation-functions-refactor.md).
#[test]
fn a_tunable_setting_is_set_and_reported_as_tunable() {
    let dir =
        std::env::temp_dir().join(format!("petal-c-bridge-tunable-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.ptl");
    let entry = "import io
let STEP = tunable(2, 0, 10)
let MODE = tunable(\"a\", options: [\"a\", \"b\"])
push_output(symbol(\"out\"), if MODE == \"a\" then STEP else -STEP end)
";
    std::fs::write(&main, entry).unwrap();
    let mut vm = Vm::new();
    vm.load_file(&main).unwrap();
    vm.run().unwrap();
    assert_eq!(out_ints(&mut vm), vec![2]);

    vm.set_tunable(None, "STEP", &StaticValue::int(7)).unwrap();
    let json = reload_report_json(vm.last_reload().unwrap());
    assert_eq!(json["values"][0]["path"], "STEP");
    assert_eq!(json["values"][0]["tunable"], true);
    assert_eq!(json["values"][0]["config"], true, "the deprecated mirror");
    // The old name still works.
    vm.set_config(None, "MODE", &StaticValue::Str("b".into())).unwrap();
    vm.run().unwrap();
    assert_eq!(out_ints(&mut vm), vec![-7]);
    assert!(
        vm.source_text(None)
            .unwrap()
            .contains("let STEP = tunable(7, 0, 10)\nlet MODE = tunable(\"b\", options:")
    );

    // A type change recompiles, and names the construct a `tunable let`.
    std::fs::write(&main, entry.replace("tunable(2, 0, 10)", "tunable(2.5, 0, 10)")).unwrap();
    vm.reload().unwrap();
    let json = reload_report_json(vm.last_reload().unwrap());
    assert_eq!(json["constructs"][0]["kind"], "tunable let", "{json}");
    assert_eq!(json["constructs"][0]["name"], "STEP");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn scenarios_feed_the_input_state() {
    let scenario = petal_ui_headless::scenario::Scenario::from_json_str(
        r#"{"events": [{"at": 1, "key": "space"}, {"at": 1, "mouse_move": [3, 4]}]}"#,
    )
    .unwrap();
    let mut vm = Vm::new();
    vm.load(
        "import io; import ui; push_output(symbol(\"out\"), if key_pressed(\"space\") then 1 else 0 end)\n\
         push_output(symbol(\"out\"), mouse_x())\n",
        None,
        "t".into(),
    )
    .unwrap();
    let mut seen = Vec::new();
    for frame in 0..3 {
        let applied = vm.apply_scenario(&scenario, frame);
        assert_eq!(applied, if frame == 1 { 3 } else { 0 });
        vm.input.begin_frame(1.0 / 60.0);
        petal_ui::input::bind_input(&mut vm.env, &vm.input);
        vm.run().unwrap();
        seen.push(out_ints(&mut vm));
    }
    assert_eq!(seen, vec![vec![0, 0], vec![1, 3], vec![0, 3]]);
}

/// One frame of `vm`, as the `pb_draw_cmd`s `pb_vm_drain_draw` hands out.
fn drawn(vm: &mut Vm) -> DrawList {
    vm.input.begin_frame(1.0 / 60.0);
    petal_ui::input::bind_input(&mut vm.env, &vm.input);
    vm.run().unwrap();
    let commands = petal_ui::draw::take_draw_commands(&mut vm.env);
    let names = Names { symbol: None, handle_class: None };
    let mut list = DrawList::default();
    for c in &commands {
        list.push(c, vm.env.heap(), &names);
    }
    list
}

const RETAINED: &str = "import ui\n\
    cached_layer(1, rect(10, 20, 30, 40), fn()\n  \
      draw_rects([0, 0, 4, 4, 0, 4, 0, 4, 4, 1], [:ff0000, {r: 0, g: 255, b: 0, a: 128}])\n\
    end)\n\
    button(rect(100, 100, 80, 20), \"Go\")\n";

#[test]
fn batches_and_retained_layers_are_lowered_by_default() {
    use crate::draw::DrawKind as K;
    let mut vm = Vm::new();
    vm.load(RETAINED, None, "t".into()).unwrap();
    let list = drawn(&mut vm);
    let kinds: Vec<u32> = list.cmds.iter().take(4).map(|c| c.kind).collect();
    assert_eq!(
        kinds,
        [K::ClipPush as u32, K::Rect as u32, K::Rect as u32, K::ClipPop as u32]
    );
    // The content, moved to where the layer is drawn.
    assert_eq!((list.cmds[1].x, list.cmds[1].y), (10, 20));
    assert_eq!((list.cmds[2].x, list.cmds[2].color.a), (14, 128));
}

#[test]
fn a_host_that_asks_gets_batches_and_retained_layers_as_commands() {
    use crate::draw::DrawKind as K;
    let mut vm = Vm::new();
    vm.load(RETAINED, None, "t".into()).unwrap();
    petal_ui::compose::set_host_caps(
        &mut vm.env,
        petal_ui::compose::HostCaps::from_bits(3),
    );
    let list = drawn(&mut vm);
    let kinds: Vec<u32> = list.cmds.iter().take(4).map(|c| c.kind).collect();
    assert_eq!(
        kinds,
        [K::CacheBegin as u32, K::Rects as u32, K::CacheEnd as u32, K::CacheDraw as u32]
    );
    let (begin, batch, draw) = (&list.cmds[0], &list.cmds[1], &list.cmds[3]);
    assert_eq!((begin.w, begin.h), (30, 40));
    assert_eq!((draw.id, draw.x, draw.y), (begin.id, 10, 20));
    assert_eq!(batch.point_count, 2);
    // SAFETY: `points` holds `point_count` fives, owned by `list`.
    let ints = unsafe { std::slice::from_raw_parts(batch.points, 10) };
    assert_eq!(&ints[..4], [0, 0, 4, 4]);
    assert_eq!(ints[4] as u32, 0xff0000ff, "r << 24 | g << 16 | b << 8 | a");
    assert_eq!(ints[9] as u32, 0x00ff0080);

    // The next frame only draws the layer the host kept.
    let list = drawn(&mut vm);
    assert_eq!(list.cmds[0].kind, K::CacheDraw as u32);
}

#[test]
fn the_target_registry_is_readable_from_the_host() {
    let mut vm = Vm::new();
    vm.load(RETAINED, None, "t".into()).unwrap();
    drawn(&mut vm);
    let go = petal_ui::hit::target(&mut vm.env, "Go").expect("the button registered");
    assert_eq!(go.center(), (140, 110));
    let mut list = crate::draw::TargetList::default();
    list.push(&go);
    // SAFETY: the id is a NUL-terminated string owned by `list`.
    let id = unsafe { std::ffi::CStr::from_ptr(list.targets[0].id) };
    assert_eq!(id.to_str().unwrap(), "Go");
    assert_eq!(list.targets[0].blocks, 1);
}

#[test]
fn an_image_carries_its_tint_source_rect_and_slice() {
    let mut vm = Vm::new();
    vm.load(
        "import ui\n\
         draw_image(\"a.png\", rect(1, 2, 30, 40), {tint: :ff8000, src: rect(16, 0, 8, 8), slice: {l: 1, t: 2, r: 3, b: 4}})\n\
         draw_image(\"a.png\", rect(1, 2, 30, 40))\n",
        None,
        "t".into(),
    )
    .unwrap();
    let list = drawn(&mut vm);
    let c = &list.cmds[0];
    assert_eq!((c.color.r, c.color.g, c.color.b, c.color.a), (255, 128, 0, 255));
    assert_eq!((c.x1, c.y1, c.x2, c.y2), (16, 0, 8, 8));
    assert_eq!((c.x3, c.y3, c.cx, c.cy), (1, 2, 3, 4));
    let plain = &list.cmds[1];
    assert_eq!((plain.color.r, plain.color.g, plain.color.b), (255, 255, 255));
    assert_eq!((plain.x2, plain.x3, plain.cx), (0, 0, 0));
}

// ── Tests ────────────────────────────────────────────────────────────

static WAIT: AtomicUsize = AtomicUsize::new(0);

/// `wait_frames(n)`: note `n`, suspend the test.
unsafe extern "C" fn wait_frames(call: *mut natives::PbCall, _ud: *mut c_void) -> i32 {
    let n = unsafe { &*natives::pb_call_arg(call, 0) }.integer;
    if natives::pb_call_suspend(call) != 0 {
        return 1;
    }
    WAIT.store(n as usize, Ordering::SeqCst);
    0
}

/// `expect_small(n)`: a host expectation, with where it was called.
unsafe extern "C" fn expect_small(call: *mut natives::PbCall, _ud: *mut c_void) -> i32 {
    let n = unsafe { &*natives::pb_call_arg(call, 0) }.integer;
    let (mut file, mut line, mut col) = (std::ptr::null(), 0u32, 0u32);
    let known = unsafe { natives::pb_call_location(call, &mut file, &mut line, &mut col) };
    assert!(known && line > 0 && col > 0);
    let msg = cstring_lossy(&format!("{n} is not small"));
    unsafe { natives::pb_call_expect(call, n < 10, c"expect_small".as_ptr(), msg.as_ptr()) };
    0
}

const TESTED: &str = "import io\n\
    native fn wait_frames(n)\n\
    native fn expect_small(n)\n\
    state var ticks = 0\n\
    set ticks = ticks + 1\n\
    fn double(x) x * 2 end\n\
    test \"doubling\" do\n  \
      expect_eq(double(2), 4)\n  \
      expect_eq(double(3), 7, \"three\")\n  \
      expect_small(3)\n  \
      expect_small(30)\n\
    end\n\
    test \"three frames pass\" do\n  \
      let before = get ticks\n  \
      wait_frames(3)\n  \
      expect_eq(get ticks, before + 3)\n\
    end\n\
    test \"raises\" do\n  \
      expect(true)\n  \
      let xs = [1]\n  \
      print(xs[5])\n\
    end\n";

fn tested_vm() -> Vm {
    let mut vm = Vm::new();
    for (name, f) in [
        ("wait_frames", wait_frames as PbNativeFn),
        ("expect_small", expect_small as PbNativeFn),
    ] {
        let cb = HostCallback::new(name, natives::FX_EFFECT, f, std::ptr::null_mut(), None);
        natives::register_callback(&mut vm.env, cb);
    }
    vm.load(TESTED, None, "game.ptl".into()).unwrap();
    vm.run().unwrap();
    vm
}

fn json(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn the_tests_of_a_program_are_listed_and_run() {
    let mut vm = tested_vm();
    let tests = vm.tests_json().unwrap();
    let names: Vec<&str> =
        tests.as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["doubling", "three frames pass", "raises"]);
    assert_eq!(tests[0]["function"], "__test_0");
    assert_eq!(tests[0]["module"], serde_json::Value::Null);
    assert_eq!(tests[0]["line"], 7);

    let r = json(vm.run_test("__test_0").unwrap());
    assert_eq!(r["name"], "doubling");
    assert_eq!(r["passed"], false);
    assert_eq!((r["checks"].as_u64(), r["failed"].as_u64()), (Some(4), Some(2)));
    assert_eq!(r["error"], serde_json::Value::Null);
    let f = &r["failures"];
    assert_eq!(f[0]["check"], "expect_eq");
    assert_eq!((f[0]["line"].as_u64(), f[0]["expected"].as_str()), (Some(9), Some("7")));
    assert_eq!(f[0]["note"], "three");
    // The host's own expectation, at the script call that made it.
    assert_eq!(f[1]["check"], "expect_small");
    assert_eq!(f[1]["message"], "30 is not small");
    assert_eq!(f[1]["line"], 11);
    assert_eq!(vm.test_result(), r.to_string());

    // A test that raises: the error, and what it checked before it.
    let r = json(vm.run_test("__test_2").unwrap());
    assert_eq!(r["passed"], false);
    assert_eq!(r["checks"], 1);
    assert!(r["error"].as_str().unwrap().contains("out of"), "{r}");
    // The frame loop is unharmed.
    vm.run().unwrap();

    // No such test, and nothing in progress to resume or abort.
    assert_eq!(vm.test_begin("nope").unwrap_err().code, Status::NotFound);
    assert_eq!(vm.test_resume(0).unwrap_err().code, Status::InvalidArg);
    assert_eq!(vm.test_abort("x").unwrap_err().code, Status::InvalidArg);
}

#[test]
fn a_test_waits_across_the_hosts_frames() {
    let mut vm = tested_vm();
    vm.test_begin("__test_1").unwrap();
    assert_eq!(vm.test_in_progress(), Some("__test_1"));
    WAIT.store(0, Ordering::SeqCst);
    let mut frames = 0;
    let result = loop {
        match vm.test_resume(0).unwrap() {
            petal::env::TestStep::Finished(r) => break r,
            petal::env::TestStep::Suspended => {
                for _ in 0..WAIT.swap(0, Ordering::SeqCst) {
                    vm.run().unwrap();
                    frames += 1;
                }
            }
            petal::env::TestStep::OutOfSteps => unreachable!(),
        }
    };
    assert_eq!(frames, 3);
    assert!(result.passed, "{result:?}");
    assert_eq!(result.checks, 1);
    assert_eq!(vm.test_in_progress(), None);

    // Outside a test the native cannot wait: the call fails with the reason.
    vm.load(
        "native fn wait_frames(n)\nwait_frames(1)\n",
        None,
        "t".into(),
    )
    .unwrap();
    let err = vm.run().unwrap_err();
    assert!(err.message.contains("inside a test"), "{}", err.message);
}

#[test]
fn a_test_can_be_bounded_and_aborted() {
    let mut vm = Vm::new();
    vm.load(
        "test \"forever\" do\n  var i = 0\n  expect(true)\n  while true do set i = i + 1 end\nend\n",
        None,
        "t".into(),
    )
    .unwrap();
    vm.run().unwrap();
    vm.test_begin("__test_0").unwrap();
    assert_eq!(vm.test_resume(10_000).unwrap(), petal::env::TestStep::OutOfSteps);
    assert_eq!(vm.test_resume(10_000).unwrap(), petal::env::TestStep::OutOfSteps);
    vm.test_abort("took too long").unwrap();
    let r = json(vm.test_result());
    assert_eq!(r["error"], "took too long");
    assert_eq!((r["passed"].as_bool(), r["checks"].as_u64()), (Some(false), Some(1)));
    vm.run().unwrap();
}

#[test]
fn expectations_outside_tests_are_taken_by_the_host() {
    let mut vm = Vm::new();
    vm.load("expect_eq(1 + 1, 3)\nexpect(true)\n", None, "t".into()).unwrap();
    vm.run().unwrap();
    vm.run().unwrap();
    let taken = vm.take_expect_failures().unwrap();
    assert_eq!((taken["checked"].as_u64(), taken["failed"].as_u64()), (Some(4), Some(2)));
    assert_eq!(taken["failures"].as_array().unwrap().len(), 2);
    assert_eq!(taken["failures"][0]["line"], 1);
    let again = vm.take_expect_failures().unwrap();
    assert_eq!(again["failures"].as_array().unwrap().len(), 0);
}

#[test]
fn the_slow_native_threshold_is_the_hosts_to_set() {
    let vm = Vm::into_handle_for_test();
    assert_eq!(pb_vm_set_profile_slow_native_us(vm, 250.0), Status::Ok);
    assert_eq!(pb_vm_set_profile_slow_native_us(vm, -1.0), Status::InvalidArg);
    let slow = unsafe { VmHandle::vm_mut(vm) }.unwrap().env.profile_mut().slow_native;
    assert_eq!(slow, std::time::Duration::from_micros(250));
    pb_vm_destroy(vm);
}

// ── The frame gate through the bridge ───────────────────────────────────

/// `pb_vm_run_needed` as C sees it: the reason code and the binding's name.
fn gate(ptr: *mut VmHandle) -> (i32, String) {
    let mut reason = -1;
    let mut name: *const c_char = std::ptr::null();
    assert_eq!(unsafe { pb_vm_run_needed(ptr, &mut reason, &mut name) }, Status::Ok);
    let name = if name.is_null() {
        String::new()
    } else {
        unsafe { std::ffi::CStr::from_ptr(name) }.to_string_lossy().into_owned()
    };
    (reason, name)
}

fn read(ptr: *mut VmHandle, binding: &str) -> bool {
    let name = CString::new(binding).unwrap();
    let mut out = false;
    assert_eq!(unsafe { pb_vm_last_run_read(ptr, name.as_ptr(), &mut out) }, Status::Ok);
    out
}

/// Each reason the gate gives, through the C ABI.
#[test]
fn run_needed_gives_each_reason() {
    // Not loaded.
    let ptr = VmHandle::into_raw(Vm::new());
    let mut reason = -1;
    assert_eq!(unsafe { pb_vm_run_needed(ptr, &mut reason, std::ptr::null_mut()) }, Status::NotLoaded);
    assert_eq!(reason, 0);
    {
        let vm = unsafe { VmHandle::vm_mut(ptr) }.unwrap();
        vm.load(
            "import io; let t = binding(symbol(\"tick\"))\npush_output(symbol(\"out\"), t)\n",
            None,
            "t".into(),
        )
        .unwrap();
        vm.bind("tick", HostValue::Int(1));
    }
    assert_eq!(gate(ptr), (1, String::new())); // no record yet
    assert_eq!(pb_vm_run(ptr), Status::Ok);
    assert_eq!(gate(ptr), (0, String::new())); // would reproduce the last run
    assert!(read(ptr, "tick"));
    assert!(!read(ptr, "dt"));
    unsafe { VmHandle::vm_mut(ptr) }.unwrap().bind("tick", HostValue::Int(1));
    assert_eq!(gate(ptr).0, 0); // the same value: still not needed
    unsafe { VmHandle::vm_mut(ptr) }.unwrap().bind("tick", HostValue::Int(2));
    assert_eq!(gate(ptr), (3, "tick".to_string()));
    assert_eq!(pb_vm_run(ptr), Status::Ok);
    assert_eq!(gate(ptr).0, 0);
    assert_eq!(pb_vm_invalidate_run(ptr), Status::Ok);
    assert_eq!(gate(ptr).0, 2);
    assert_eq!(pb_vm_run(ptr), Status::Ok);
    assert_eq!(gate(ptr).0, 0);
    assert!(pb_vm_unsettled_report(ptr).is_null());

    // A state that moves on every run: unsettled, with a report.
    let vm = unsafe { VmHandle::vm_mut(ptr) }.unwrap();
    vm.reload_with("import io; state n = 0\nn += 1\npush_output(symbol(\"out\"), n)\n").unwrap();
    assert_eq!(pb_vm_run(ptr), Status::Ok);
    assert_eq!(gate(ptr).0, 5);
    assert!(!pb_vm_unsettled_report(ptr).is_null());

    // Randomness.
    let vm = unsafe { VmHandle::vm_mut(ptr) }.unwrap();
    vm.reload_with("import io; push_output(symbol(\"out\"), random())\n").unwrap();
    assert_eq!(pb_vm_run(ptr), Status::Ok);
    assert_eq!(gate(ptr).0, 6);
    pb_vm_destroy(ptr);
}

static HOST_VALUE: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn host_value(call: *mut natives::PbCall, _ud: *mut c_void) -> i32 {
    crate::builder::pb_builder_int(pb_call_result(call), HOST_VALUE.load(Ordering::SeqCst) as i64);
    0
}

/// A watched counter that moved between runs is seen by the gate before the
/// next run (as `run` would see it), and only scripts that read the class
/// are affected.
#[test]
fn run_needed_sees_a_watched_counter() {
    let mut vm = Vm::new();
    let cb = HostCallback::new("host_value", natives::FX_READS_HOST_DATA, host_value, std::ptr::null_mut(), None);
    natives::register_callback(&mut vm.env, cb);
    vm.load(
        "import io; native fn host_value() -> int\npush_output(symbol(\"out\"), host_value())\n",
        None,
        "t".into(),
    )
    .unwrap();
    let counter: *mut u64 = Box::into_raw(Box::new(0u64));
    unsafe { vm.watch_class(natives::FX_READS_HOST_DATA, counter) }.unwrap();
    let ptr = VmHandle::into_raw(vm);
    assert_eq!(pb_vm_run(ptr), Status::Ok);
    assert_eq!(gate(ptr).0, 0);
    // The host changes its data and bumps the counter it asked the bridge to watch.
    HOST_VALUE.store(9, Ordering::SeqCst);
    unsafe { *counter += 1 };
    assert_eq!(gate(ptr).0, 4);
    assert_eq!(gate(ptr).0, 4); // asking again does not lose it
    assert_eq!(pb_vm_run(ptr), Status::Ok);
    assert_eq!(out_ints(unsafe { VmHandle::vm_mut(ptr) }.unwrap()), vec![9]);
    assert_eq!(gate(ptr).0, 0);
    pb_vm_destroy(ptr);
    drop(unsafe { Box::from_raw(counter) });
}

/// A clock question gives a deadline; when the clock passes it the gate
/// says so.
#[test]
fn run_needed_reports_a_clock_deadline() {
    let mut vm = Vm::new();
    vm.load(
        "import io; import ui/input\nif time() - 1.0 < 2.0 then push_output(symbol(\"out\"), 1) end\n",
        None,
        "t".into(),
    )
    .unwrap();
    vm.begin_frame(0.05, 0, 1.5);
    let ptr = VmHandle::into_raw(vm);
    assert_eq!(pb_vm_run(ptr), Status::Ok);
    let (mut has, mut at) = (false, 0.0);
    assert_eq!(unsafe { pb_vm_next_deadline(ptr, &mut has, &mut at) }, Status::Ok);
    assert!(has);
    // The answer changes at 3.0; core reports it a little early, never late.
    assert!(at <= 3.0 && at > 2.999, "deadline {at}");
    unsafe { VmHandle::vm_mut(ptr) }.unwrap().begin_frame(0.05, 1, 2.5);
    assert_eq!(gate(ptr).0, 0); // before the deadline: the answer still holds
    unsafe { VmHandle::vm_mut(ptr) }.unwrap().begin_frame(0.05, 2, 3.5);
    assert_eq!(gate(ptr).0, 7);
    pb_vm_destroy(ptr);
}

// ── Handle classes through the C ABI (docs/proposals/c-bridge-handle-classes.md) ──

/// A host's one-object table: live while `gen` equals the handle's serial.
struct Table {
    generation: std::sync::atomic::AtomicU32,
}

unsafe extern "C" fn table_valid(slot: u32, serial: u32, ud: *mut c_void) -> bool {
    let t = unsafe { &*(ud as *const Table) };
    slot == 4 && serial == t.generation.load(Ordering::SeqCst)
}

unsafe extern "C" fn table_describe(slot: u32, serial: u32, out: *mut c_char, cap: usize, _ud: *mut c_void) {
    let text = format!("mob {slot}/{serial}\0");
    let n = text.len().min(cap);
    unsafe { std::ptr::copy_nonoverlapping(text.as_ptr() as *const c_char, out, n) };
}

static TABLE_FREES: AtomicUsize = AtomicUsize::new(0);
unsafe extern "C" fn table_free(ud: *mut c_void) {
    drop(unsafe { Box::from_raw(ud as *mut Table) });
    TABLE_FREES.fetch_add(1, Ordering::SeqCst);
}

fn bools(vm: &mut Vm) -> Vec<bool> {
    let sym = vm.env.intern_symbol("out");
    vm.env
        .take_output_buffer(sym)
        .into_iter()
        .map(|v| match v {
            Value::Bool(b) => b,
            other => panic!("expected a bool, got {other:?}"),
        })
        .collect()
}

fn register_table(ptr: *mut VmHandle, name: &str, table: *mut Table) -> (Status, u32) {
    let name = std::ffi::CString::new(name).unwrap();
    let mut class = u32::MAX;
    let st = unsafe {
        pb_vm_register_handle_class(
            ptr,
            name.as_ptr(),
            Some(table_valid),
            Some(table_describe),
            table as *mut c_void,
            Some(table_free),
            &mut class,
        )
    };
    (st, class)
}

fn bind_handle(ptr: *mut VmHandle, name: &str, class: u32, slot: u32, serial: u32) {
    let b = crate::builder::pb_builder_new();
    crate::builder::pb_builder_handle(b, class, slot, serial);
    let name = std::ffi::CString::new(name).unwrap();
    assert_eq!(unsafe { pb_vm_set_value(ptr, name.as_ptr(), b) }, Status::Ok);
    unsafe { crate::builder::pb_builder_free(b) };
}

/// The host registers a class, binds a handle, and destroys the object: the
/// script's `is_valid` goes from true to false without an error, and a gated
/// host learns it needs a run from note_host_data_changed.
#[test]
fn a_handle_class_registered_through_the_c_abi() {
    let mut vm = Vm::new();
    vm.load(
        "import io\nlet h = binding(symbol(\"target\"))\npush_output(symbol(\"out\"), is_valid(h))\npush_output(symbol(\"out\"), type(h) == \"handle\")\npush_output(symbol(\"out\"), h == h)\n",
        None,
        "t".into(),
    )
    .unwrap();
    let ptr = VmHandle::into_raw(vm);
    let table = Box::into_raw(Box::new(Table { generation: 1.into() }));
    let (st, class) = register_table(ptr, "Mob", table);
    assert_eq!(st, Status::Ok);
    bind_handle(ptr, "target", class, 4, 1);
    let st = pb_vm_run(ptr);
    assert_eq!(st, Status::Ok, "{}", unsafe { std::ffi::CStr::from_ptr((*pb_vm_last_error(ptr)).message) }.to_string_lossy());
    assert_eq!(bools(unsafe { VmHandle::vm_mut(ptr) }.unwrap()), vec![true, true, true]);
    assert_eq!(gate(ptr).0, 0);
    // The engine destroys the object: its generation moves on.
    unsafe { &*table }.generation.store(2, Ordering::SeqCst);
    assert_eq!(gate(ptr).0, 0, "the gate cannot see it until the host says so");
    assert_eq!(pb_vm_note_host_data_changed(ptr), Status::Ok);
    assert_eq!(gate(ptr).0, 4);
    assert_eq!(pb_vm_run(ptr), Status::Ok);
    assert_eq!(bools(unsafe { VmHandle::vm_mut(ptr) }.unwrap()), vec![false, true, true]);
    // The class's description is the host's.
    {
        let vm = unsafe { VmHandle::vm_mut(ptr) }.unwrap();
        let c = &vm.env.handle_classes()[class as usize];
        assert_eq!(c.name, "Mob");
        assert_eq!((c.describe)(4, 2), "mob 4/2");
    }
    let before = TABLE_FREES.load(Ordering::SeqCst);
    pb_vm_destroy(ptr);
    assert_eq!(TABLE_FREES.load(Ordering::SeqCst), before + 1, "the userdata is freed with the VM");
}

/// A repeated name is refused (and its userdata freed now); a handle of a
/// class the VM does not have is never valid; a handle method fails with a
/// message, not a crash; a handle reaches the host decoded with its class.
#[test]
fn handle_class_edges() {
    let mut vm = Vm::new();
    vm.load(
        "import io\nlet h = binding(symbol(\"stray\"))\npush_output(symbol(\"out\"), is_valid(h))\npush_output(symbol(\"seen\"), binding(symbol(\"target\")))\n",
        None,
        "t".into(),
    )
    .unwrap();
    let ptr = VmHandle::into_raw(vm);
    let (st, class) = register_table(ptr, "Mob", Box::into_raw(Box::new(Table { generation: 1.into() })));
    assert_eq!(st, Status::Ok);
    let before = TABLE_FREES.load(Ordering::SeqCst);
    let (st2, _) = register_table(ptr, "Mob", Box::into_raw(Box::new(Table { generation: 1.into() })));
    assert_eq!(st2, Status::InvalidArg);
    assert_eq!(TABLE_FREES.load(Ordering::SeqCst), before + 1, "a refused class's userdata is freed at once");
    bind_handle(ptr, "stray", 9, 4, 1); // class 9 does not exist
    bind_handle(ptr, "target", class, 4, 1);
    assert_eq!(pb_vm_run(ptr), Status::Ok);
    let vm = unsafe { VmHandle::vm_mut(ptr) }.unwrap();
    assert_eq!(bools(vm), vec![false]);
    let seen_sym = vm.env.intern_symbol("seen");
    let seen = vm.env.take_output_buffer(seen_sym);
    let (p, n) = vm.keep_view(&seen);
    assert_eq!(n, 1);
    let node = unsafe { &*p };
    assert_eq!(node.kind, crate::view::Kind::Handle as u32);
    assert_eq!((node.integer, node.count, node.number), (4, 1, class as f64));
    let name = unsafe { std::slice::from_raw_parts(node.str_ as *const u8, node.str_len) };
    assert_eq!(name, b"Mob");
    // A method on a bridge class fails as a script error.
    vm.load("import io\nlet h = binding(symbol(\"target\"))\nh.attack()\n", None, "m".into()).unwrap();
    assert_eq!(pb_vm_run(ptr), Status::Runtime);
    let message = unsafe { std::ffi::CStr::from_ptr((*pb_vm_last_error(ptr)).message) }.to_string_lossy().into_owned();
    assert!(message.contains("Mob has no methods"), "{message}");
    pb_vm_destroy(ptr);
}
