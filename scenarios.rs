use cw_diag::Diagnostics;
use cw_ir::Limits;
use cw_schema::Schema;
use cw_vm::{LogKind, Profile, RecordingHost, Value, Vm};

fn vm_with(src: &str, profile: Profile, host: RecordingHost) -> Vm<RecordingHost> {
    let schema = Schema::embedded();
    let mut diags = Diagnostics::new();
    let doc = cw_text::parse(src, 0, &schema, &Limits::default(), &mut diags);
    assert!(diags.is_empty(), "test source has warnings: {}", diags.len());
    Vm::new(&doc, &schema, profile, host)
}

fn vm(src: &str) -> Vm<RecordingHost> {
    vm_with(src, Profile::aurora(), RecordingHost::new())
}

fn run_loaded(src: &str) -> Vm<RecordingHost> {
    let mut v = vm(src);
    v.fire("LOADED", None);
    v.run_until_idle();
    v
}

fn near(actual: f64, expected: f64, tol: f64) {
    assert!((actual - expected).abs() <= tol, "expected {expected} +- {tol}, got {actual}");
}

#[test]
fn double_click_interleaves_at_wait() {
    let mut v = vm("CWIR_VERSION \"1.0\"\nEVENT PRESSED (btn)\n  LOG \"start\"\n  WAIT \"2\"\n  LOG \"end\"\nEND_EVENT\n");
    v.fire("PRESSED", Some("btn"));
    v.fire("PRESSED", Some("btn"));
    v.run_until_idle();
    assert_eq!(v.log_text(), ["start", "start", "end", "end"]);
    near(v.clock(), 2.022, 0.001);
}

#[test]
fn wait_latencies_match_measurements() {
    for (t, expected, tol) in [("0", 0.006, 0.0005), ("0.01", 0.032, 0.001), ("0.05", 0.072, 0.001), ("0.1", 0.122, 0.001)] {
        let src = format!(
            "CWIR_VERSION \"1.0\"\nEVENT LOADED\n  TIME_GET_TICK \"a\"\n  WAIT \"{t}\"\n  TIME_GET_TICK \"b\"\n  VAR_SET \"d\" \"{{b}}\"\n  VAR_DEC \"d\" \"{{a}}\"\nEND_EVENT\n"
        );
        let v = run_loaded(&src);
        near(v.global("d").to_num(), expected, tol);
    }
}

fn loop_src(with_label: bool) -> String {
    let label = if with_label { "    LOOK_SET_TEXT (lbl) \"{n}\"\n" } else { "" };
    format!(
        "CWIR_VERSION \"1.0\"\nEVENT LOADED\n  VAR_SET \"n\" \"0\"\n  TIME_GET_TICK \"a\"\n  REPEAT \"100000\"\n    VAR_INC \"n\" \"1\"\n{label}  END_REPEAT\n  TIME_GET_TICK \"b\"\n  VAR_SET \"d\" \"{{b}}\"\n  VAR_DEC \"d\" \"{{a}}\"\nEND_EVENT\n"
    )
}

#[test]
fn loop_throughput_matches_measurements() {
    let mut v = vm_with(&loop_src(false), Profile::aurora(), RecordingHost::new().with_object("lbl"));
    v.fire("LOADED", None);
    v.run_until_idle();
    near(v.global("d").to_num(), 1.317, 1.317 * 0.03);
    let mut v = vm_with(&loop_src(true), Profile::aurora(), RecordingHost::new().with_object("lbl"));
    v.fire("LOADED", None);
    v.run_until_idle();
    near(v.global("d").to_num(), 3.866, 3.866 * 0.03);
    assert_eq!(v.host.prop("lbl", "Text").display(), "100000");
    assert_eq!(v.throttle_level(), 0.2);
}

#[test]
fn ui_updates_while_a_long_loop_is_still_running() {
    let mut v = vm_with(&loop_src(true), Profile::aurora(), RecordingHost::new().with_object("lbl"));
    v.fire("LOADED", None);
    v.run_for(0.5);
    let shown = v.host.prop("lbl", "Text").to_num();
    assert!(shown > 1000.0 && shown < 100000.0, "{shown}");
}

#[test]
fn unlimited_profile_does_not_slice() {
    let mut v = vm_with(&loop_src(false), Profile::unlimited(), RecordingHost::new());
    v.fire("LOADED", None);
    v.run_until_idle();
    assert!(v.global("d").to_num() < 1.1);
}

#[test]
fn division_and_nan_behaviour() {
    let v = run_loaded(
        "CWIR_VERSION \"1.0\"\nEVENT LOADED\n  VAR_SET \"a\" \"0\"\n  VAR_DIV \"a\" \"0\"\n  VAR_SET \"b\" \"1\"\n  VAR_DIV \"b\" \"0\"\n  VAR_SET \"c\" \"-1\"\n  VAR_DIV \"c\" \"0\"\n  IF_EQ \"{a}\" \"{a}\"\n    LOG \"nan equals nan\"\n  END_IF\n  LOG \"{a} {b} {c}\"\nEND_EVENT\n",
    );
    assert_eq!(v.log_text(), ["nan equals nan", "nan inf -inf"]);
}

#[test]
fn float_and_coercion_behaviour() {
    let v = run_loaded(
        "CWIR_VERSION \"1.0\"\nEVENT LOADED\n  VAR_SET \"x\" \"0.1\"\n  VAR_INC \"x\" \"0.2\"\n  LOG \"{x}\"\n  VAR_SET \"y\" \"1,000\"\n  VAR_INC \"y\" \"1\"\n  LOG \"{y}\"\n  IF_LT \"10\" \"9\"\n    LOG \"wrong\"\n  END_IF\nEND_EVENT\n",
    );
    assert_eq!(v.log_text(), ["0.30000000000000004", "1"]);
}

#[test]
fn nil_prints_alone_but_vanishes_inside_text() {
    let v = run_loaded("CWIR_VERSION \"1.0\"\nEVENT LOADED\n  LOG \"{l!a}\"\n  LOG \"a: {l!a}\"\nEND_EVENT\n");
    assert_eq!(v.log_text(), ["nil", "a: "]);
}

fn order_src(keys: &[&str]) -> String {
    let mut s = String::from("CWIR_VERSION \"1.0\"\nEVENT LOADED\n  TABLE_CREATE \"t\"\n");
    for k in keys {
        s.push_str(&format!("  TABLE_SET \"{k}\" \"t\" \"1\"\n"));
    }
    s.push_str("  TABLE_ITER \"t\"\n    LOG \"{l!index}\"\n  END_ITER\nEND_EVENT\n");
    s
}

#[test]
fn table_iteration_follows_luau_order() {
    let v = run_loaded(&order_src(&["c", "a", "b"]));
    assert_eq!(v.log_text(), ["a", "c", "b"]);
    let v = run_loaded(&order_src(&["apple", "banana", "cherry", "date", "elder", "fig", "grape"]));
    assert_eq!(v.log_text().join(","), "apple,grape,fig,date,cherry,elder,banana");
    let v = run_loaded(&order_src(&["3", "1", "2"]));
    assert_eq!(v.log_text(), ["1", "2", "3"]);
}

#[test]
fn tables_are_shared_by_reference_across_calls() {
    let v = run_loaded(
        "CWIR_VERSION \"1.0\"\nEVENT FUNC_DEF \"fill\" [\"t\"]\n  TABLE_SET \"k\" \"l!t\" \"v\"\nEND_EVENT\nEVENT LOADED\n  TABLE_CREATE \"t\"\n  FUNC_RUN \"fill\" [\"{t}\"] \"\"\n  TABLE_GET \"k\" \"t\" \"out\"\n  LOG \"{out}\"\nEND_EVENT\n",
    );
    assert_eq!(v.log_text(), ["v"]);
}

#[test]
fn missing_objects_are_ignored_but_unset_object_variables_error() {
    let mut v = vm_with(
        "CWIR_VERSION \"1.0\"\nEVENT LOADED\n  LOOK_SET_TEXT (ghost) \"x\"\n  LOG \"after literal\"\n  FUNC_RUN_PROTECTED \"bad\" [] \"ok\" \"msg\"\n  LOG \"{ok} / {msg}\"\n  LOOK_SET_TEXT ({o!unset}) \"x\"\n  LOG \"never\"\nEND_EVENT\nEVENT FUNC_DEF \"bad\"\n  LOOK_SET_TEXT ({o!unset}) \"x\"\nEND_EVENT\n",
        Profile::aurora(),
        RecordingHost::new(),
    );
    v.fire("LOADED", None);
    v.run_until_idle();
    assert_eq!(v.log_text()[0], "after literal");
    assert_eq!(v.log_text()[1], "false / Script: Argument #2 missing or null");
    assert_eq!(v.log().last().unwrap().kind, LogKind::Error);
    assert!(!v.log_text().contains(&"never".to_string()));
}

#[test]
fn functions_return_values_and_background_calls_run_later() {
    let v = run_loaded(
        "CWIR_VERSION \"1.0\"\nEVENT FUNC_DEF \"double\" [\"n\"]\n  VAR_SET \"r\" \"{l!n}\"\n  VAR_MUL \"r\" \"2\"\n  RETURN \"{r}\"\nEND_EVENT\nEVENT FUNC_DEF \"slow\"\n  WAIT \"1\"\n  LOG \"bg done\"\nEND_EVENT\nEVENT LOADED\n  FUNC_RUN \"double\" [\"21\"] \"x\"\n  LOG \"{x}\"\n  FUNC_RUN_BG \"slow\" []\n  LOG \"main continues\"\nEND_EVENT\n",
    );
    assert_eq!(v.log_text(), ["42", "main continues", "bg done"]);
}

#[test]
fn break_and_nested_blocks() {
    let v = run_loaded(
        "CWIR_VERSION \"1.0\"\nEVENT LOADED\n  VAR_SET \"i\" \"0\"\n  REPEAT_FOREVER\n    VAR_INC \"i\" \"1\"\n    IF_EQ \"{i}\" \"3\"\n      BREAK\n    ELSE\n      LOG \"i={i}\"\n    END_IF\n  END_REPEAT\n  LOG \"out\"\nEND_EVENT\n",
    );
    assert_eq!(v.log_text(), ["i=1", "i=2", "out"]);
}

#[test]
fn runaway_loop_is_budgeted_not_hung() {
    let mut v = vm("CWIR_VERSION \"1.0\"\nEVENT LOADED\n  REPEAT_FOREVER\n    VAR_INC \"n\" \"1\"\n  END_REPEAT\nEND_EVENT\nEVENT PRESSED (b)\n  LOG \"clicked\"\nEND_EVENT\n");
    v.fire("LOADED", None);
    v.run_for(0.1);
    v.fire("PRESSED", Some("b"));
    v.run_for(0.05);
    assert_eq!(v.log_text(), ["clicked"]);
    assert!(v.global("n").to_num() > 1000.0);
}

#[test]
fn disabled_scripts_do_not_run_and_unmodeled_actions_are_reported() {
    let mut v = vm("CWIR_VERSION \"1.0\"\nSCRIPT\nSCRIPT_ENABLED \"false\"\nEVENT LOADED\n  LOG \"nope\"\nEND_EVENT\nEND_SCRIPT\nSCRIPT\nEVENT LOADED\n  AUDIO_STOP_ALL\n  LOG \"yes\"\nEND_EVENT\nEND_SCRIPT\n");
    v.fire("LOADED", None);
    v.run_until_idle();
    assert_eq!(v.log_text(), ["yes"]);
    assert_eq!(v.unmodeled(), ["AUDIO_STOP_ALL"]);
}

#[test]
fn value_enum_is_exposed() {
    assert!(matches!(Value::Nil, Value::Nil));
}

fn doc_of(src: &str) -> cw_ir::Document {
    let mut diags = Diagnostics::new();
    let doc = cw_text::parse(src, 0, &Schema::embedded(), &Limits::default(), &mut diags);
    assert!(diags.is_empty());
    doc
}

fn three_scripts() -> &'static str {
    "CWIR_VERSION \"1.0\"\nSCRIPT\nSCRIPT_ALIAS \"A\"\nEVENT LOADED\n  LOG \"A\"\nEND_EVENT\nEND_SCRIPT\nSCRIPT\nSCRIPT_ALIAS \"B\"\nEVENT LOADED\n  LOG \"B\"\nEND_EVENT\nEND_SCRIPT\nSCRIPT\nSCRIPT_ALIAS \"C\"\nEVENT LOADED\n  LOG \"C1\"\nEND_EVENT\nEVENT LOADED\n  LOG \"C2\"\nEND_EVENT\nEND_SCRIPT\n"
}

#[test]
fn startup_runs_loaded_handlers_in_traversal_order() {
    let mut v = vm(three_scripts());
    v.load();
    v.run_until_idle();
    assert_eq!(v.log_text(), ["A", "B", "C1", "C2"]);
}

#[test]
fn startup_handler_runs_until_it_yields_then_the_next_starts() {
    let mut v = vm("CWIR_VERSION \"1.0\"\nSCRIPT\nEVENT LOADED\n  LOG \"a1\"\n  WAIT \"0\"\n  LOG \"a2\"\nEND_EVENT\nEND_SCRIPT\nSCRIPT\nEVENT LOADED\n  LOG \"b\"\nEND_EVENT\nEND_SCRIPT\n");
    v.load();
    v.run_until_idle();
    assert_eq!(v.log_text(), ["a1", "b", "a2"]);
}

#[test]
fn functions_are_available_to_startup_handlers_even_when_defined_later() {
    let mut v = vm("CWIR_VERSION \"1.0\"\nSCRIPT\nEVENT LOADED\n  FUNC_RUN \"hello\" [] \"\"\nEND_EVENT\nEND_SCRIPT\nSCRIPT\nEVENT FUNC_DEF \"hello\"\n  LOG \"hi\"\nEND_EVENT\nEND_SCRIPT\n");
    v.load();
    v.run_until_idle();
    assert_eq!(v.log_text(), ["hi"]);
}

#[test]
fn handlers_registered_after_a_startup_handler_are_not_live_during_it() {
    let mut v = vm("CWIR_VERSION \"1.0\"\nEVENT LOADED\n  LOG \"loaded\"\nEND_EVENT\nEVENT PRESSED (b)\n  LOG \"pressed\"\nEND_EVENT\n");
    v.fire("PRESSED", Some("b"));
    v.run_until_idle();
    assert_eq!(v.log_text(), ["pressed"]);
    let mut v = vm("CWIR_VERSION \"1.0\"\nEVENT LOADED\n  LOG \"loaded\"\nEND_EVENT\nEVENT PRESSED (b)\n  LOG \"pressed\"\nEND_EVENT\n");
    v.load();
    v.fire("PRESSED", Some("b"));
    v.run_until_idle();
    assert_eq!(v.log_text(), ["loaded", "pressed"]);
}

#[test]
fn center_distance_order_is_available_and_listed_order_is_the_default() {
    let src = "CWIR_VERSION \"1.0\"\nEVENT LOADED\n  LOG \"far\"\nEND_EVENT\nEVENT LOADED\n  LOG \"near\"\nEND_EVENT\n";
    let mut doc = doc_of(src);
    doc.scripts[0].events[0].meta.x = Some("9000".into());
    doc.scripts[0].events[1].meta.x = Some("4996".into());
    let schema = Schema::embedded();
    let mut v = Vm::new(&doc, &schema, Profile::aurora(), RecordingHost::new());
    v.load();
    v.run_until_idle();
    assert_eq!(v.log_text(), ["far", "near"]);
    let mut profile = Profile::aurora();
    profile.event_order = cw_vm::EventOrder::CenterDistance;
    let mut v = Vm::new(&doc, &schema, profile, RecordingHost::new());
    v.load();
    v.run_until_idle();
    assert_eq!(v.log_text(), ["near", "far"]);
}

#[test]
fn an_unknown_action_id_drops_the_whole_event_but_not_its_neighbours() {
    let mut doc = doc_of("CWIR_VERSION \"1.0\"\nEVENT LOADED\n  LOG \"before\"\nEND_EVENT\nEVENT LOADED\n  LOG \"other event\"\nEND_EVENT\n");
    doc.scripts[0].events[0].body.push(cw_ir::Stmt::Raw(cw_ir::RawAction {
        id: "255".into(),
        json: serde_json::json!({"id": "255", "text": []}),
        span: cw_diag::Span::NONE,
    }));
    let mut v = Vm::new(&doc, &Schema::embedded(), Profile::aurora(), RecordingHost::new());
    assert_eq!(v.compile_errors().len(), 1);
    v.load();
    v.run_until_idle();
    assert_eq!(v.log_text(), ["other event"]);
}

#[test]
fn one_expensive_action_overruns_the_slice_and_yields_only_afterwards() {
    let src = "CWIR_VERSION \"1.0\"\nSCRIPT\nEVENT LOADED\n  LOG \"a1\"\n  LOG \"a2\"\nEND_EVENT\nEND_SCRIPT\nSCRIPT\nEVENT LOADED\n  LOG \"b1\"\nEND_EVENT\nEND_SCRIPT\n";
    let mut profile = Profile::aurora();
    profile.costs.per_op.insert("LOG".into(), 0.05);
    let mut v = vm_with(src, profile, RecordingHost::new());
    v.fire("LOADED", None);
    v.run_until_idle();
    assert_eq!(v.log_text(), ["a1", "b1", "a2"]);
    assert!(v.log()[0].time < 0.001);
    assert!(v.log()[1].time >= 0.05);
}

#[test]
fn table_paths_braces_and_text_forms() {
    let v = run_loaded(
        "CWIR_VERSION \"1.0\"\nEVENT LOADED\n  TABLE_CREATE \"inv\"\n  TABLE_CREATE \"sel\"\n  TABLE_SET \"id\" \"sel\" \"sword\"\n  TABLE_SET \"selected\" \"inv\" \"{sel}\"\n  LOG \"{inv.selected.id}\"\n  LOG \"{inv.nope.id}\"\n  LOG \"item: {inv.selected.id}!\"\n  LOG \"\\{inv\\}\"\n  LOG \"x {sel}\"\nEND_EVENT\n",
    );
    let t = v.log_text();
    assert_eq!(t[0], "sword");
    assert_eq!(t[1], "nil");
    assert_eq!(t[2], "item: sword!");
    assert_eq!(t[3], "{inv}");
    assert_eq!(t[4], "x <table>");
}

#[test]
fn standalone_reference_keeps_the_table_identity() {
    let v = run_loaded("CWIR_VERSION \"1.0\"\nEVENT LOADED\n  TABLE_CREATE \"t\"\n  LOG \"{t}\"\nEND_EVENT\n");
    assert!(v.log_text()[0].starts_with("table: 0x"));
}
