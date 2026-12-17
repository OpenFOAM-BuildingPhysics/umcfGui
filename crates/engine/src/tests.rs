use serde_json::{Value, json};
use umcf_core::MemFs;

use super::*;

const HEADER: &str = "FoamFile\n{\n    version 2.0;\n    format ascii;\n    class dictionary;\n}\n";

fn control() -> String {
    format!(
        "{HEADER}// run controls\napplication urbanMicroclimateFoam;\nstartFrom startTime;\nstartTime 0;\nstopAt endTime;\nendTime 3600;\ndeltaT 60;\nwriteInterval 600;\nregions\n{{\n    fluid (air);\n}}\n"
    )
}

fn boundary() -> String {
    "FoamFile\n{\n    version 2.0;\n    format ascii;\n    class polyBoundaryMesh;\n}\n1\n(\n    inlet\n    {\n        type patch;\n        nFaces 1;\n        startFace 0;\n    }\n)\n".to_string()
}

fn fs() -> MemFs {
    let mut fs = MemFs::new();
    // The fields the solver reads in a fluid region, besides T.
    for f in ["U", "w", "gcr", "p_rgh", "p"] {
        let class = if f == "U" { "volVectorField" } else { "volScalarField" };
        fs.insert(
            &format!("0/air/{f}"),
            format!("FoamFile\n{{\n    version 2.0;\n    format ascii;\n    class {class};\n}}\ninternalField uniform 0;\nboundaryField\n{{\n    inlet {{ type zeroGradient; }}\n}}\n"),
        );
    }
    fs.insert("constant/air/g", "FoamFile\n{\n    version 2.0;\n    format ascii;\n    class uniformDimensionedVectorField;\n}\nvalue (0 0 -9.81);\n");
    fs.with("system/controlDict", control())
        .with("system/air/fvSolution", format!("{HEADER}PIMPLE\n{{\n    nOuterCorrectors 1;\n}}\n"))
        .with("constant/air/polyMesh/boundary", boundary())
        .with(
            "0/air/T",
            "FoamFile\n{\n    version 2.0;\n    format ascii;\n    class volScalarField;\n}\ndimensions [0 0 0 1 0 0 0];\ninternalField uniform 300;\nboundaryField\n{\n    inlet { type fixedValue; value uniform 300; }\n}\n",
        )
}

fn session() -> Session {
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(fs()), "mem", OpenOptions::default(), false).unwrap();
    s
}

fn text(s: &Session, rel: &str) -> String {
    String::from_utf8(s.fs().unwrap().read(rel, 1 << 20).unwrap().unwrap()).unwrap()
}

fn end_time(s: &Session) -> Option<String> {
    s.case().unwrap().dict(umcf_model::CONTROL_DICT).unwrap().value(&["endTime"])
}

#[test]
fn the_registry() {
    let mut ids: Vec<&str> = COMMANDS.iter().map(|c| c.id).collect();
    for id in &ids {
        let (family, verb) = id.split_once('.').unwrap();
        assert!(!family.is_empty() && !verb.is_empty() && !verb.contains('.'), "{id}");
        assert!(Session::command(id).is_some());
    }
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), COMMANDS.len(), "ids are unique");
    assert!(matches!(Session::new().execute("case.nope", &Value::Null), Err(Error::Unknown(_))));
}

/// Every command, with no parameters, with or without a case, returns: it never panics.
#[test]
fn every_command_survives_empty_parameters() {
    for spec in COMMANDS {
        for params in [Value::Null, json!({})] {
            for mut s in [Session::with_backup(".umcfgui/backup/test"), session()] {
                let r = s.execute(spec.id, &params);
                assert!(!matches!(r, Err(Error::Panicked { .. })), "{} {params}: {r:?}", spec.id);
            }
        }
        // Parameters that aren't an object are refused, not misread.
        let r = session().execute(spec.id, &json!([1, 2]));
        assert!(!matches!(r, Err(Error::Panicked { .. })), "{}: {r:?}", spec.id);
    }
}

#[test]
fn disabled_commands_say_why() {
    let mut s = Session::new();
    assert_eq!(s.enabled("case.check"), Err("no case is open".to_string()));
    let e = s.execute("case.check", &Value::Null).unwrap_err();
    assert_eq!(e.to_string(), "case.check can't run: no case is open");
    let s = session();
    assert_eq!(s.enabled("edit.undo"), Err("nothing to undo".to_string()));
    assert_eq!(s.enabled("case.check"), Ok(()));
}

#[test]
fn edits_undo_redo_and_the_journal() {
    let mut s = session();
    s.execute("control.set", &json!({"endTime": 7200, "writeInterval": 1200})).unwrap();
    assert_eq!(end_time(&s).as_deref(), Some("7200"));
    assert_eq!(s.case().unwrap().controls.end_time.as_deref(), Some("7200"), "the typed controls follow the edit");
    s.execute("dict.set", &json!({"file": "system/air/fvSolution", "path": "PIMPLE/nOuterCorrectors", "value": 3}))
        .unwrap();
    s.execute("edit.undo", &Value::Null).unwrap();
    assert_eq!(
        s.case().unwrap().dict("system/air/fvSolution").unwrap().value(&["PIMPLE", "nOuterCorrectors"]).as_deref(),
        Some("1")
    );
    s.execute("edit.undo", &Value::Null).unwrap();
    assert_eq!(end_time(&s).as_deref(), Some("3600"));
    assert!(s.case().unwrap().changed().is_empty(), "back to what is on disk");
    assert!(matches!(s.execute("edit.undo", &Value::Null), Err(Error::Disabled { .. })));
    s.execute("edit.redo", &Value::Null).unwrap();
    assert_eq!(end_time(&s).as_deref(), Some("7200"));
    // A new edit drops what could be redone.
    s.execute("dict.remove", &json!({"file": "system/controlDict", "path": ["writeInterval"]})).unwrap();
    assert!(!s.can_redo());

    let journal: Vec<&str> = s.journal().iter().map(|e| e["command"].as_str().unwrap()).collect();
    assert_eq!(journal, ["control.set", "dict.set", "edit.undo", "edit.undo", "edit.redo", "dict.remove"]);
    assert_eq!(s.journal()[0]["params"], json!({"endTime": 7200, "writeInterval": 1200}));

    // Replaying the journal on the same case gives the same model.
    let mut again = session();
    for e in s.journal() {
        again.execute(e["command"].as_str().unwrap(), &e["params"]).unwrap();
    }
    assert_eq!(
        again.case().unwrap().dict("system/controlDict").unwrap().to_string(),
        s.case().unwrap().dict("system/controlDict").unwrap().to_string()
    );
}

#[test]
fn a_failing_command_changes_nothing() {
    let mut s = session();
    // The first entry is fine, the second isn't: the first must not stay.
    let r = s.execute("control.set", &json!({"endTime": 9000, "bad key": 1}));
    assert!(matches!(r, Err(Error::Params(_))), "{r:?}");
    assert_eq!(end_time(&s).as_deref(), Some("3600"));
    assert!(!s.can_undo());
    assert!(s.journal().is_empty());
    for bad in [
        json!({"endTime": null}),
        json!({"endTime": {"a": 1}}),
        json!({"endTime": ""}),
        json!({"endTime;": 1}),
        json!({"a/b": 1}),
    ] {
        assert!(s.execute("control.set", &bad).is_err(), "{bad}");
    }
    assert!(s.execute("dict.set", &json!({"file": "system/nothere", "path": "a", "value": 1})).is_err());
    assert!(s.execute("dict.set", &json!({"file": "system/air/fvSolution", "path": "a//b", "value": 1})).is_err());
    assert!(s.execute("dict.set", &json!({"file": "system/air/fvSolution", "path": "a", "value": 1, "x": 1})).is_err());
    assert!(s.case().unwrap().changed().is_empty());
}

#[test]
fn values_cannot_break_out_of_their_entry() {
    let mut s = session();
    for v in ["1; deltaT 5", "1 }", "{ a 1; } extra 2"] {
        let r = s.execute("control.set", &json!({ "endTime": v }));
        assert!(r.is_err(), "{v}: {r:?}");
    }
    assert!(s.case().unwrap().changed().is_empty());
    // A list, a dictionary and a word are fine.
    s.execute("dict.set", &json!({"file": "system/air/fvSolution", "path": "g", "value": [0, 0, -9.81]})).unwrap();
    s.execute("dict.set", &json!({"file": "system/air/fvSolution", "path": "d", "value": "{ type fixedValue; }"}))
        .unwrap();
    let doc = s.case().unwrap().dict("system/air/fvSolution").unwrap();
    assert_eq!(doc.value(&["g"]).as_deref(), Some("(0 0 -9.81)"));
    assert_eq!(doc.value(&["d", "type"]).as_deref(), Some("fixedValue"));
}

#[test]
fn keys_cannot_break_the_file() {
    let mut s = session();
    for k in ["a)", "(", ")", "a(b", "#include", "#codeStream", "$endTime", "a[0]", "'a'", "a;b", "", "a b"] {
        let r = s.execute("control.set", &json!({ k: 1 }));
        assert!(matches!(r, Err(Error::Params(_))), "{k:?}: {r:?}");
        let r = s.execute("dict.set", &json!({"file": "system/controlDict", "path": ["regions", k], "value": 1}));
        assert!(matches!(r, Err(Error::Params(_))), "{k:?}: {r:?}");
    }
    assert!(s.case().unwrap().changed().is_empty());
    // OpenFOAM keys with brackets, commas and dots are fine.
    let file = "system/air/fvSolution";
    for k in ["div(phi,U)", "laplacian((rho*nuEff),U)", "p_rgh.*", "U|k", "(U|k|epsilon)", "(U|T)Final"] {
        s.execute("dict.set", &json!({"file": file, "path": ["solvers", k], "value": "PCG"})).unwrap();
        let text = s.case().unwrap().dict(file).unwrap().to_string();
        let back = umcf_foam_dict::Document::parse(&text).unwrap();
        assert_eq!(back.value(&["solvers", k]).as_deref(), Some("PCG"), "{k}: {text}");
    }
}

/// A pattern key already in the file is reached by its text without the quotes.
#[test]
fn pattern_keys_already_in_the_file() {
    let mut s = Session::with_backup(".umcfgui/backup/test");
    let fs = fs().with(
        "system/air/fvSolution",
        format!("{HEADER}solvers\n{{\n    \"(U|k)\"\n    {{\n        solver PBiCG;\n    }}\n}}\n"),
    );
    s.open(Box::new(fs), "mem", OpenOptions::default(), false).unwrap();
    let file = "system/air/fvSolution";
    s.execute("dict.set", &json!({"file": file, "path": ["solvers", "(U|k)", "solver"], "value": "smoothSolver"}))
        .unwrap();
    let text = s.case().unwrap().dict(file).unwrap().to_string();
    assert!(text.contains("\"(U|k)\"\n    {\n        solver smoothSolver;"), "{text}");
}

#[test]
fn the_message_shows_what_was_stored() {
    let mut s = session();
    let out = s.execute("control.set", &json!({"endTime": "7200 // two hours"})).unwrap();
    assert_eq!(out.message, "system/controlDict: endTime 7200");
}

#[test]
fn opening_in_memory_protects_unsaved_changes() {
    let mut s = session();
    s.execute("control.set", &json!({"endTime": 7200})).unwrap();
    assert!(matches!(s.open(Box::new(fs()), "other", OpenOptions::default(), false), Err(Error::Failed(_))));
    assert_eq!(s.location(), Some("mem"));
    s.open(Box::new(fs()), "other", OpenOptions::default(), true).unwrap();
    assert_eq!(s.location(), Some("other"));
    assert!(s.journal().is_empty(), "a new case starts a new journal");
}

/// A command that replaced the case and then failed keeps the new case, without the old
/// case's history (undoing would put the old model onto the new files).
#[test]
fn a_failure_after_replacing_the_case_drops_the_history() {
    fn reopen(s: &mut Session, _: &Value) -> Result<Outcome, Error> {
        s.open(Box::new(fs()), "other", OpenOptions::default(), true)?;
        Err(Error::Failed("after the open".to_string()))
    }
    let spec = CommandSpec {
        id: "test.reopen",
        label: "",
        menu: "",
        shortcut: None,
        params: "",
        enabled: needs_case,
        run: reopen,
        journal: true,
        undoable: false,
        reads_only: false,
    };
    let mut s = session();
    s.execute("control.set", &json!({"endTime": 7200})).unwrap();
    s.execute("case.save", &Value::Null).unwrap();
    assert!(s.run_spec(&spec, &Value::Null).is_err());
    assert_eq!(s.location(), Some("other"));
    assert!(!s.can_undo() && !s.can_redo());
    assert!(s.journal().iter().all(|e| e["command"] != "test.reopen"));
}

/// Opening the same location again and then failing: the history and the journal still
/// belong to the model that is open.
#[test]
fn a_failure_after_reopening_the_same_case() {
    fn reopen(s: &mut Session, _: &Value) -> Result<Outcome, Error> {
        s.open(Box::new(fs()), "mem", OpenOptions::default(), true)?;
        Err(Error::Failed("after the open".to_string()))
    }
    let spec = CommandSpec {
        id: "test.reopen",
        label: "",
        menu: "",
        shortcut: None,
        params: "",
        enabled: needs_case,
        run: reopen,
        journal: true,
        undoable: false,
        reads_only: false,
    };
    let mut s = session();
    s.execute("control.set", &json!({"endTime": 7200})).unwrap();
    assert!(s.run_spec(&spec, &Value::Null).is_err());
    assert_eq!(end_time(&s).as_deref(), Some("3600"), "the reopened case from disk");
    assert!(!s.can_undo() && s.journal().is_empty());
    assert!(s.case().unwrap().changed().is_empty(), "no unsaved edit missing from the journal");
}

#[test]
fn deep_lists_are_refused() {
    let mut v = json!(1);
    for _ in 0..100 {
        v = json!([v]);
    }
    let r = session().execute("control.set", &json!({ "x": v }));
    assert!(matches!(r, Err(Error::Params(_))), "{r:?}");
}

#[test]
fn save_writes_the_changes_and_keeps_a_backup() {
    let mut s = session();
    assert_eq!(s.execute("case.save", &Value::Null).unwrap().message, "nothing to save");
    s.execute("control.set", &json!({"endTime": 7200})).unwrap();
    let info = s.execute("case.info", &Value::Null).unwrap();
    assert_eq!(info.data["changed"], json!(["system/controlDict"]));
    let out = s.execute("case.save", &Value::Null).unwrap();
    assert_eq!(out.data["saved"], json!(["system/controlDict"]));
    let saved = text(&s, "system/controlDict");
    assert!(saved.contains("endTime 7200;") && saved.contains("// run controls"), "{saved}");
    assert_eq!(text(&s, ".umcfgui/backup/test/system/controlDict"), control());
    assert!(s.case().unwrap().changed().is_empty());
}

#[test]
fn check_reports_diagnostics() {
    let mut s = session();
    let clean = s.execute("case.check", &Value::Null).unwrap();
    assert_eq!(clean.data["errors"], json!(0), "{}", clean.data);
    s.execute("control.set", &json!({"endTime": -1})).unwrap();
    let out = s.execute("case.check", &Value::Null).unwrap();
    assert!(out.data["errors"].as_u64().unwrap() >= 1, "{}", out.data);
    let d = &out.data["diagnostics"][0];
    assert_eq!(d["level"], "error");
    assert_eq!(d["path"], "system/controlDict");
    assert!(out.message.starts_with("1 error"), "{}", out.message);
}

/// A command that panics leaves the case and the history as they were.
#[test]
fn a_panic_is_caught_and_the_case_restored() {
    fn boom(s: &mut Session, _: &Value) -> Result<Outcome, Error> {
        s.opened_mut()?.case.set("system/controlDict", &["endTime"], "1")?;
        s.undo.clear();
        let v: Vec<u8> = Vec::new();
        #[allow(clippy::indexing_slicing)]
        let x = v[1];
        Ok(Outcome::new(format!("{x}"), Value::Null))
    }
    let spec = CommandSpec {
        id: "test.boom",
        label: "",
        menu: "",
        shortcut: None,
        params: "",
        enabled: needs_case,
        run: boom,
        journal: true,
        undoable: true,
        reads_only: false,
    };
    let mut s = session();
    s.execute("control.set", &json!({"endTime": 7200})).unwrap();
    let r = s.run_spec(&spec, &Value::Null);
    match r {
        Err(Error::Panicked { id, message }) => {
            assert_eq!(id, "test.boom");
            assert!(message.contains("index out of bounds"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(end_time(&s).as_deref(), Some("7200"));
    assert!(s.can_undo(), "the history is back too");
    assert_eq!(s.journal().len(), 1);
    // The session still works.
    s.execute("edit.undo", &Value::Null).unwrap();
    assert_eq!(end_time(&s).as_deref(), Some("3600"));
}

#[test]
fn undo_keeps_a_bounded_history() {
    let mut s = session();
    for k in 0..UNDO_DEPTH + 20 {
        s.execute("control.set", &json!({ "endTime": k })).unwrap();
    }
    let mut steps = 0;
    while s.can_undo() {
        s.execute("edit.undo", &Value::Null).unwrap();
        steps += 1;
    }
    assert_eq!(steps, UNDO_DEPTH);
    assert_eq!(end_time(&s).as_deref(), Some("19"));
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("umcf-engine-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (rel, bytes) in [
        ("system/controlDict", control()),
        ("constant/air/polyMesh/boundary", boundary()),
        (
            "0/air/T",
            "FoamFile\n{\n    version 2.0;\n    format ascii;\n    class volScalarField;\n}\ninternalField uniform 300;\nboundaryField\n{\n    inlet { type zeroGradient; }\n}\n".to_string(),
        ),
    ] {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }
    dir
}

#[test]
fn opening_from_disk_protects_unsaved_changes() {
    let a = scratch("a");
    let b = scratch("b");
    let mut s = Session::with_backup(".umcfgui/backup/test");
    let out = s.execute("case.open", &json!({ "path": a.to_str().unwrap() })).unwrap();
    assert!(out.message.contains("1 regions"), "{}", out.message);
    assert_eq!(out.data["regions"][0]["name"], "air");
    s.execute("control.set", &json!({"endTime": 10})).unwrap();
    let r = s.execute("case.open", &json!({ "path": b.to_str().unwrap() }));
    assert!(matches!(&r, Err(Error::Failed(m)) if m.contains("unsaved")), "{r:?}");
    assert_eq!(s.location(), a.to_str(), "still the first case");
    assert_eq!(end_time(&s).as_deref(), Some("10"));
    assert!(s.execute("case.open", &json!({ "path": a.join("nothere").to_str().unwrap() })).is_err());
    s.execute("case.open", &json!({ "path": b.to_str().unwrap(), "discard": true, "fields": false })).unwrap();
    assert_eq!(s.location(), b.to_str());
    assert!(!s.can_undo(), "a new case starts a new history");
    let _ = std::fs::remove_dir_all(a);
    let _ = std::fs::remove_dir_all(b);
}

/// A unit-cube mesh: 8 points, 6 boundary faces of one cell, all in one patch `inlet`.
fn cube_mesh(fs: &mut MemFs, dir: &str) {
    let h = |class: &str| format!("FoamFile\n{{\n    version 2.0;\n    format ascii;\n    class {class};\n}}\n");
    fs.insert(
        &format!("{dir}/points"),
        format!(
            "{}8\n(\n(0 0 0)\n(1 0 0)\n(1 1 0)\n(0 1 0)\n(0 0 1)\n(1 0 1)\n(1 1 1)\n(0 1 1)\n)\n",
            h("vectorField")
        ),
    );
    fs.insert(
        &format!("{dir}/faces"),
        format!("{}6\n(\n4(0 3 2 1)\n4(4 5 6 7)\n4(0 1 5 4)\n4(3 7 6 2)\n4(0 4 7 3)\n4(1 2 6 5)\n)\n", h("faceList")),
    );
    fs.insert(&format!("{dir}/owner"), format!("{}6\n(\n0 0 0 0 0 0\n)\n", h("labelList")));
    fs.insert(&format!("{dir}/neighbour"), format!("{}0\n(\n)\n", h("labelList")));
    fs.insert(
        &format!("{dir}/boundary"),
        format!(
            "{}1\n(\n    inlet\n    {{\n        type patch;\n        nFaces 6;\n        startFace 0;\n    }}\n)\n",
            h("polyBoundaryMesh")
        ),
    );
}

/// A region whose mesh doesn't read is that region's error; the next region is still checked.
#[test]
fn mesh_check_goes_on_after_an_unreadable_region() {
    assert_eq!(Session::new().enabled("mesh.check"), Err("no case is open".to_string()));
    let mut fs = fs();
    fs.insert("system/controlDict", control().replace("    fluid (air);\n", "    fluid (air);\n    solid (wall);\n"));
    // air: only its boundary file and an owner header noting its size (unreadable); wall: a
    // whole cube.
    cube_mesh(&mut fs, "constant/wall/polyMesh");
    fs.insert(
        "constant/air/polyMesh/owner",
        "FoamFile\n{\n    version 2.0;\n    format ascii;\n    class labelList;\n    note \"nPoints:8 nCells:1 nFaces:6 nInternalFaces:0\";\n    object owner;\n}\n6\n(\n0 0 0 0 0 0\n)\n",
    );
    fs.insert(
        "0/wall/Ts",
        "FoamFile\n{\n    version 2.0;\n    format ascii;\n    class volScalarField;\n}\ninternalField uniform 300;\nboundaryField\n{\n    inlet { type zeroGradient; }\n}\n",
    );
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(fs), "mem", OpenOptions::default(), false).unwrap();
    let out = s.execute("mesh.check", &Value::Null).unwrap();
    // Every quality pass of the readable region counted; the files it expected to read named.
    let now = s.canceller().progress().get();
    assert!(now.total > 0 && now.done == now.total && now.expected > 0, "{now:?}");
    assert_eq!(out.data["errors"], json!(1), "{}", out.data);
    let regions = out.data["regions"].as_array().unwrap();
    assert_eq!(regions.len(), 2);
    assert_eq!(regions[0]["region"], "air");
    assert!(regions[0]["quality"].is_null());
    assert_eq!(regions[0]["diagnostics"][0]["code"], "mesh.unreadable");
    assert_eq!(regions[1]["region"], "wall");
    assert_eq!(regions[1]["quality"]["cells"], json!(1));
    assert!(regions[1]["diagnostics"].as_array().unwrap().is_empty());
    // One region by name; an unknown one is a parameter error.
    let one = s.execute("mesh.check", &json!({"region": "wall"})).unwrap();
    assert_eq!(one.data["errors"], json!(0));
    assert!(matches!(s.execute("mesh.check", &json!({"region": "nope"})), Err(Error::Params(_))));
}

/// A unit cube as STL: outward normals, or inside out.
fn cube_stl(format: umcf_geom::stl::Format, inward: bool) -> Vec<u8> {
    use umcf_geom::stl::{Stl, Triangle};
    let p = |i: usize| [(i & 1) as f32, ((i >> 1) & 1) as f32, ((i >> 2) & 1) as f32];
    let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let mut triangles = Vec::new();
    for q in quads {
        for t in [[q[0], q[1], q[2]], [q[0], q[2], q[3]]] {
            let mut t = Triangle { vertices: t.map(p), normal: [0.0; 3], solid: 0 };
            if inward {
                t.flip();
            }
            triangles.push(t);
        }
    }
    let solids = if format == umcf_geom::stl::Format::Ascii { vec!["box".to_string()] } else { Vec::new() };
    Stl { format, solids, triangles, notes: Vec::new(), openfoam: None, header_solid: false }.to_bytes()
}

fn codes(out: &Outcome) -> Vec<String> {
    out.data["diagnostics"].as_array().unwrap().iter().map(|d| d["code"].as_str().unwrap().to_string()).collect()
}

#[test]
fn geometry_import_check_repair_and_save() {
    use umcf_geom::stl::Format;
    let dir = std::env::temp_dir().join(format!("umcf-engine-{}-stl", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Binary, inside out, and with a header OpenFOAM takes for ASCII.
    let mut bytes = cube_stl(Format::Binary, true);
    bytes[..6].copy_from_slice(b"solid ");
    let source = dir.join("Box.stl");
    std::fs::write(&source, &bytes).unwrap();
    let source = source.to_str().unwrap();

    // Checked where it is, without a case.
    let out = Session::new().execute("geometry.check", &json!({ "path": source })).unwrap();
    assert_eq!(codes(&out), ["surface.openfoam", "surface.summary", "surface.inward"]);
    assert_eq!(out.data["errors"], 1);

    let mut s = session();
    let out = s.execute("geometry.import", &json!({ "path": source, "name": "box.stl" })).unwrap();
    assert!(out.message.starts_with("constant/triSurface/box.stl: imported from"), "{}", out.message);
    assert!(out.message.contains("written again"), "{}", out.message);
    assert_eq!(codes(&out), ["surface.summary", "surface.inward"], "written again, OpenFOAM reads it");
    assert_eq!(out.data["surface"]["inward"]["count"], 12);
    assert_eq!(s.case().unwrap().changed(), ["constant/triSurface/box.stl"]);
    let e = s.execute("geometry.import", &json!({ "path": source, "name": "box.stl" })).unwrap_err();
    assert!(e.to_string().contains("already there"), "{e}");

    // geometry.check sees the surface before it is saved.
    let out = s.execute("geometry.check", &Value::Null).unwrap();
    assert_eq!(out.data["surfaces"].as_array().unwrap().len(), 1);
    assert_eq!(out.message, "1 surface; 0 errors, 1 warning, 1 note");

    let out = s.execute("geometry.repair", &json!({ "file": "box.stl" })).unwrap();
    assert_eq!(
        out.message,
        "constant/triSurface/box.stl: 0 triangles removed (0 without area, 0 copies, 0 not finite); 12 triangles turned over (1 closed part turned outward); 0 errors, 0 warnings, 1 note"
    );
    let out = s.execute("geometry.repair", &json!({ "file": "box.stl" })).unwrap();
    assert!(out.message.contains("nothing to change"), "{}", out.message);

    // Undo goes back through the repairs to the import, and before it.
    s.execute("edit.undo", &Value::Null).unwrap();
    s.execute("edit.undo", &Value::Null).unwrap();
    assert_eq!(
        codes(&s.execute("geometry.check", &json!({ "file": "box.stl" })).unwrap()),
        ["surface.summary", "surface.inward"]
    );
    s.execute("edit.undo", &Value::Null).unwrap();
    assert!(s.case().unwrap().changed().is_empty());
    assert_eq!(s.execute("geometry.check", &Value::Null).unwrap().message, "no STL surface in constant/triSurface");
    s.execute("edit.redo", &Value::Null).unwrap();
    s.execute("edit.redo", &Value::Null).unwrap();

    let out = s.execute("geometry.scale", &json!({ "file": "box.stl", "factor": 1000 })).unwrap();
    assert_eq!(out.data["surface"]["bbox"]["max"], json!([1000.0, 1000.0, 1000.0]));
    assert!(s.execute("geometry.scale", &json!({ "file": "box.stl", "factor": -1 })).is_err());
    assert!(s.execute("geometry.scale", &json!({ "file": "box.stl" })).is_err());

    let saved = s.execute("case.save", &Value::Null).unwrap();
    assert_eq!(saved.data["saved"], json!(["constant/triSurface/box.stl"]));
    let on_disk = s.fs().unwrap().read("constant/triSurface/box.stl", 1 << 20).unwrap().unwrap();
    assert_eq!(on_disk.len(), 84 + 50 * 12, "still binary");
    assert!(s.case().unwrap().changed().is_empty());

    // Replacing a saved surface keeps a backup of it at the next save.
    let ascii = dir.join("box.stl.gz");
    std::fs::write(&ascii, cube_stl(Format::Ascii, false)).unwrap();
    let out = s
        .execute("geometry.import", &json!({ "path": ascii.to_str().unwrap(), "name": "box.stl", "replace": true }))
        .unwrap();
    assert_eq!(out.data["rewritten"], json!([]), "copied as it is");
    s.execute("case.save", &Value::Null).unwrap();
    assert_eq!(
        s.fs().unwrap().read(".umcfgui/backup/test/constant/triSurface/box.stl", 1 << 20).unwrap().unwrap(),
        on_disk
    );

    // A compressed name gets compressed bytes.
    let out = s.execute("geometry.import", &json!({ "path": ascii.to_str().unwrap() })).unwrap();
    assert_eq!(out.data["rewritten"], json!(["compressed"]));
    let gz = s.case().unwrap().file(s.fs().unwrap(), "constant/triSurface/box.stl.gz").unwrap().unwrap();
    assert!(gz.starts_with(&[0x1f, 0x8b]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn geometry_parameters_are_checked() {
    let mut s = session();
    for (id, p) in [
        ("geometry.check", json!({ "file": "../x.stl" })),
        ("geometry.check", json!({ "file": "x.obj" })),
        ("geometry.check", json!({ "file": ".x.stl" })),
        ("geometry.check", json!({ "file": "../x.STL" })),
        ("geometry.check", json!({ "file": "a/b.STL" })),
        ("geometry.check", json!({ "file": "..\\x.STL" })),
        ("geometry.repair", json!({ "file": "x.STL" })),
        ("geometry.check", json!({ "file": "a.stl", "path": "/tmp/a.stl" })),
        ("geometry.repair", json!({ "file": "a.stl", "weld": 0 })),
        ("geometry.repair", json!({ "file": "a.stl", "weld": "1" })),
        ("geometry.import", json!({ "path": "/tmp/a.stl", "scale": -2 })),
        ("geometry.import", json!({ "path": "/" })),
    ] {
        assert!(matches!(s.execute(id, &p), Err(Error::Params(_))), "{id} {p}");
    }
    for (id, p) in [
        ("geometry.check", json!({ "file": "none.stl" })),
        ("geometry.repair", json!({ "file": "none.stl" })),
        ("geometry.import", json!({ "path": "/nonexistent/a.stl" })),
    ] {
        assert!(matches!(s.execute(id, &p), Err(Error::Failed(_))), "{id} {p}");
    }
    assert!(Session::new().execute("geometry.check", &Value::Null).is_err(), "no case and no path");
}

#[test]
fn geometry_names_follow_openfoams_extensions() {
    use umcf_geom::stl::Format;
    let dir = std::env::temp_dir().join(format!("umcf-engine-{}-ext", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let windows = dir.join("Building.STL");
    std::fs::write(&windows, cube_stl(Format::Ascii, false)).unwrap();
    let mut s = session();
    // `.STL` comes in as `.stl`, which OpenFOAM knows.
    let out = s.execute("geometry.import", &json!({ "path": windows.to_str().unwrap() })).unwrap();
    assert_eq!(out.data["file"], "constant/triSurface/Building.stl");
    assert!(matches!(
        s.execute("geometry.import", &json!({ "path": windows.to_str().unwrap(), "name": "b.STL" })),
        Err(Error::Params(_))
    ));
    // An ASCII file as `.stlb` is written binary: OpenFOAM reads `.stlb` as binary.
    let out = s.execute("geometry.import", &json!({ "path": windows.to_str().unwrap(), "name": "b.stlb" })).unwrap();
    assert!(out.message.contains("written again"), "{}", out.message);
    let b = s.case().unwrap().file(s.fs().unwrap(), "constant/triSurface/b.stlb").unwrap().unwrap();
    assert_eq!(b.len(), 84 + 50 * 12);
    // Scaling past what STL holds is refused.
    let e = s.execute("geometry.scale", &json!({ "file": "b.stlb", "factor": 1e39 })).unwrap_err();
    assert!(matches!(e, Error::Params(_)), "{e}");
    let _ = std::fs::remove_dir_all(&dir);

    // A `.STL` already in the case is reported.
    let mut fs = fs();
    fs.insert("constant/triSurface/Old.STL", cube_stl(Format::Ascii, false));
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(fs), "mem", OpenOptions::default(), false).unwrap();
    let out = s.execute("geometry.check", &Value::Null).unwrap();
    assert_eq!(codes(&out), ["surface.extension", "surface.summary"]);
    assert_eq!(codes(&s.execute("geometry.check", &json!({ "file": "Old.STL" })).unwrap())[0], "surface.extension");
}

/// A case whose air region is a unit cube: patches ground (bottom), sky (top), walls; and an
/// ASCII STL box in constant/triSurface.
fn scene_session() -> Session {
    let mut fs = fs();
    cube_mesh(&mut fs, "constant/air/polyMesh");
    let h = "FoamFile\n{\n    version 2.0;\n    format ascii;\n    class polyBoundaryMesh;\n}\n";
    let patch = |n: &str, count: u32, start: u32| {
        format!("    {n}\n    {{\n        type wall;\n        nFaces {count};\n        startFace {start};\n    }}\n")
    };
    fs.insert(
        "constant/air/polyMesh/boundary",
        format!("{h}3\n(\n{}{}{})\n", patch("ground", 1, 0), patch("sky", 1, 1), patch("walls", 4, 2)),
    );
    fs.insert("constant/triSurface/box.stl", cube_stl(umcf_geom::stl::Format::Ascii, false));
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(fs), "mem", OpenOptions::default(), false).unwrap();
    s
}

fn base64_decode(s: &str) -> Vec<u8> {
    let abc = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let v: Vec<u32> = s.bytes().filter(|b| *b != b'=').map(|b| abc.find(b as char).unwrap() as u32).collect();
    let mut out = Vec::new();
    for c in v.chunks(4) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, x)| n | (x << (18 - 6 * i)));
        out.extend_from_slice(&n.to_be_bytes()[1..c.len()]);
    }
    out
}

#[test]
fn scene_snapshots_draw_the_mesh_or_the_surfaces() {
    assert_eq!(Session::new().enabled("scene.snapshot"), Err("no case is open".to_string()));
    let mut s = scene_session();
    let out = s.execute("scene.snapshot", &json!({ "width": 64, "height": 48, "view": "top" })).unwrap();
    assert_eq!(out.message, "64 × 48 of mesh air (12 triangles)");
    let png = base64_decode(out.data["png"].as_str().unwrap());
    assert_eq!(png.len(), out.data["bytes"].as_u64().unwrap() as usize);
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(
        out.data["objects"],
        json!([{ "region": "air", "triangles": 12, "classes": ["ground", "sky", "walls"] }])
    );
    assert_eq!(out.data["camera"]["elevation"], json!(90.0));
    // Only the surfaces, or both.
    let out = s.execute("scene.snapshot", &json!({ "surfaces": ["box.stl"], "width": 8, "height": 8 })).unwrap();
    assert_eq!(out.data["objects"][0]["surface"], "constant/triSurface/box.stl");
    assert_eq!(out.data["objects"][0]["classes"], json!(["box"]));
    let out = s
        .execute("scene.snapshot", &json!({ "regions": ["air"], "surfaces": ["box.stl"], "width": 8, "height": 8 }))
        .unwrap();
    assert_eq!(out.data["objects"].as_array().unwrap().len(), 2);
    // Bad parameters.
    for (p, says) in [
        (json!({ "view": "Top" }), "no view `Top`"),
        (json!({ "width": 0 }), "from 1 to 8192"),
        (json!({ "width": 1.5 }), "whole number"),
        (json!({ "width": 8192, "height": 4096 }), "more than 16777216 pixels"),
        (json!({ "regions": ["water"] }), "no region `water`"),
        (json!({ "regions": "air" }), "a list of names"),
        (json!({ "surfaces": ["../x.stl"] }), "not a surface of the case"),
        (json!({ "surfaces": ["none.stl"] }), "there is no surface"),
        (json!({ "elevation": 91 }), "-90 to 90"),
        (json!({ "zoom": 0 }), "positive"),
        (json!({ "colour_by": "field" }), "patch or object"),
        (json!({ "colour": "patch" }), "colour"),
    ] {
        let e = s.execute("scene.snapshot", &p).unwrap_err().to_string();
        assert!(e.contains(says), "{p}: {e}");
    }
    // Snapshots are not edits.
    assert!(s.journal().is_empty());
}

#[test]
fn a_cut_shows_the_cells_a_plane_crosses() {
    let mut s = scene_session();
    let cut = |x: f64| json!([{ "region": "air", "point": [x, 0.5, 0.5], "normal": [1, 0, 0] }]);
    let out = s.execute("scene.snapshot", &json!({ "width": 32, "height": 32, "cuts": cut(0.5) })).unwrap();
    // The region's boundary and its cut: the one cell, its six faces.
    assert_eq!(
        out.data["objects"],
        json!([
            { "region": "air", "triangles": 12, "classes": ["ground", "sky", "walls"] },
            { "cut": "air", "triangles": 12, "classes": ["cells"] },
        ])
    );
    // Only the cut; moved; past the mesh: none of the cell.
    let out = s.execute("scene.snapshot", &json!({ "regions": [], "cuts": cut(0.25), "width": 8, "height": 8 }));
    let out = out.unwrap();
    assert_eq!(out.data["objects"], json!([{ "cut": "air", "triangles": 12, "classes": ["cells"] }]));
    // The region's whole mesh, kept: its box.
    let b = s.whole_bounds("air").unwrap();
    assert_eq!((b.min.x, b.max.x), (0.0, 1.0));
    assert!(s.whole_bounds("nowhere").is_none());
    let out =
        s.execute("scene.snapshot", &json!({ "regions": [], "cuts": cut(5.0), "width": 8, "height": 8 })).unwrap();
    assert_eq!(out.data["objects"][0]["triangles"], 0);
    // Its own display entry; a region's entry doesn't reach it.
    let display = json!([{ "region": "air", "mode": "hidden" }, { "cut": "air", "mode": "wireframe", "opacity": 0.5 }]);
    s.execute("scene.snapshot", &json!({ "cuts": cut(0.5), "display": display, "width": 8, "height": 8 })).unwrap();
    // A pick goes through the cut to the patch behind it.
    let pick = json!({ "cuts": cut(0.5), "ray": { "origin": [0.5, 0.5, -3], "direction": [0, 0, 1] } });
    let out = s.execute("select.pick", &pick).unwrap();
    assert_eq!(out.data["picked"]["patch"], "ground");
    // Refused.
    for (cuts, says) in [
        (json!({ "region": "air" }), "is a list"),
        (json!([{ "region": "air", "point": [0, 0, 0] }]), "`normal` is [x, y, z]"),
        (json!([{ "region": "air", "point": [0, 0], "normal": [1, 0, 0] }]), "`point` is three numbers"),
        (json!([{ "region": "air", "point": [0, 0, 0], "normal": [0, 0, 0] }]), "zero length"),
        (json!([{ "region": "air", "point": [0, 0, 0], "normal": [1, 0, 0], "at": 1 }]), "unknown `at`"),
        (json!([{ "region": "water", "point": [0, 0, 0], "normal": [1, 0, 0] }]), "no mesh to cut"),
        (
            json!([{ "region": "air", "point": [0, 0, 0], "normal": [1, 0, 0] }, { "region": "air", "point": [0, 0, 0], "normal": [0, 1, 0] }]),
            "cut twice",
        ),
    ] {
        let e = s.execute("scene.snapshot", &json!({ "cuts": cuts })).unwrap_err().to_string();
        assert!(e.contains(says), "{cuts}: {e}");
    }
    let e = s.execute("scene.snapshot", &json!({ "display": [{ "cut": "air", "patch": "sky", "mode": "hidden" }] }));
    assert!(e.is_err());
}

#[test]
fn a_cut_shows_the_layers_at_a_patch() {
    let mut s = scene_session();
    let layers = |p: Value| json!({ "regions": [], "cuts": [p], "width": 8, "height": 8 });
    // The one cell at the ground; its column ends at the sky.
    let out = s.execute("scene.snapshot", &layers(json!({ "region": "air", "patch": "ground" }))).unwrap();
    assert_eq!(out.data["objects"], json!([{ "cut": "air", "triangles": 12, "classes": ["layer 1: 1 cell"] }]));
    let out = s.execute("scene.snapshot", &layers(json!({ "region": "air", "patch": "walls", "layers": 2 }))).unwrap();
    assert_eq!(out.data["objects"][0]["classes"], json!(["layer 1: 1 cell"]));
    // A patch renamed and not saved: its layers by the new name, not the old one.
    s.execute("patch.set", &json!({ "name": "floor", "patches": [{ "region": "air", "patch": "ground" }] })).unwrap();
    let out = s.execute("scene.snapshot", &layers(json!({ "region": "air", "patch": "floor" }))).unwrap();
    assert_eq!(out.data["objects"][0]["classes"], json!(["layer 1: 1 cell"]));
    let e = s.execute("scene.snapshot", &layers(json!({ "region": "air", "patch": "ground" }))).unwrap_err();
    assert!(
        e.to_string().contains("patch `ground` isn't in the mesh of region air as the case names its patches"),
        "{e}"
    );
    // What the build is planned to take is of the patch it draws: `floor` is `ground` on disk.
    let mesh = umcf_foam_mesh::PolyMesh::read(
        s.fs().unwrap(),
        &umcf_foam_mesh::mesh_dir("air"),
        &umcf_foam_mesh::Limits::default(),
    )
    .unwrap();
    let case = s.case().unwrap();
    let on_disk = crate::cmd::scene::patch_on_disk(case, "air", &mesh, "floor");
    assert_eq!(on_disk.as_deref(), Some("ground"));
    assert_eq!(crate::cmd::scene::patch_on_disk(case, "air", &mesh, "ground"), None);
    let none = crate::cmd::scene::layers_need(&mesh, None, 5);
    assert!(crate::cmd::scene::layers_need(&mesh, on_disk.as_deref(), 5) > none);
    // Refused.
    for (cut, says) in [
        (json!({ "region": "air", "patch": "roof" }), "patch `roof` isn't in the mesh of region air"),
        (json!({ "region": "air", "patch": "ground", "layers": 0 }), "from 1 to 50"),
        (json!({ "region": "air", "patch": "ground", "layers": 51 }), "from 1 to 50"),
        (json!({ "region": "air", "patch": "ground", "layers": 2.5 }), "from 1 to 50"),
        (json!({ "region": "air", "layers": 2 }), "`patch` names a patch"),
        (json!({ "region": "air", "patch": "ground", "found": true }), "without a point, normal or `found`"),
        (json!({ "region": "air", "patch": "ground", "point": [0, 0, 0] }), "without a point"),
    ] {
        let e = s.execute("scene.snapshot", &layers(cut.clone())).unwrap_err().to_string();
        assert!(e.contains(says), "{cut}: {e}");
    }
}

#[test]
fn a_cut_shows_the_cells_near_a_surface() {
    let mut s = scene_session();
    let near = |p: Value| json!({ "regions": [], "cuts": [p], "width": 8, "height": 8 });
    // The box on the one cell: its six faces, one size.
    let out =
        s.execute("scene.snapshot", &near(json!({ "region": "air", "surface": "box.stl", "distance": 0.1 }))).unwrap();
    assert_eq!(
        out.data["objects"],
        json!([{ "cut": "air", "triangles": 12, "classes": ["cells about 1 m across: 1"] }])
    );
    // Refused.
    for (cut, says) in [
        (
            json!({ "region": "air", "surface": "none.stl", "distance": 1 }),
            "there is no surface constant/triSurface/none.stl",
        ),
        (json!({ "region": "air", "surface": "../box.stl", "distance": 1 }), "not a surface of the case"),
        (json!({ "region": "air", "surface": "box.stl" }), "`distance` is a positive number"),
        (json!({ "region": "air", "surface": "box.stl", "distance": 0 }), "`distance` is a positive number"),
        (json!({ "region": "air", "distance": 1 }), "`surface` names an STL file"),
        (json!({ "region": "air", "surface": "box.stl", "distance": 1, "patch": "ground" }), "without a point"),
    ] {
        let e = s.execute("scene.snapshot", &near(cut.clone())).unwrap_err().to_string();
        assert!(e.contains(says), "{cut}: {e}");
    }
}

/// A case on `MemFs` that counts the reads of one file.
struct Counting {
    fs: MemFs,
    file: &'static str,
    reads: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl umcf_core::CaseFs for Counting {
    fn read(&self, rel: &str, limit: u64) -> Result<Option<Vec<u8>>, umcf_core::FsError> {
        if rel == self.file {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        self.fs.read(rel, limit)
    }
    fn is_file(&self, rel: &str) -> bool {
        self.fs.is_file(rel)
    }
    fn is_dir(&self, rel: &str) -> bool {
        self.fs.is_dir(rel)
    }
    fn list(&self, rel: &str) -> Result<Vec<String>, umcf_core::FsError> {
        self.fs.list(rel)
    }
}

impl umcf_core::CaseWrite for Counting {
    fn write(&mut self, rel: &str, bytes: &[u8]) -> Result<(), umcf_core::FsError> {
        self.fs.write(rel, bytes)
    }
}

#[test]
fn a_region_s_whole_mesh_is_read_once_for_its_cuts() {
    let mut fs = fs();
    cube_mesh(&mut fs, "constant/air/polyMesh");
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counting = Counting { fs, file: "constant/air/polyMesh/neighbour", reads: std::sync::Arc::clone(&reads) };
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(counting), "mem", OpenOptions::default(), false).unwrap();
    let at = |x: f64| json!({ "width": 8, "height": 8, "cuts": [{ "region": "air", "point": [x, 0.5, 0.5], "normal": [1, 0, 0] }] });
    let before = reads.load(std::sync::atomic::Ordering::Relaxed);
    // There and back, the region alone, then on: one read.
    for x in [0.5, 0.25, 0.5, 0.75] {
        s.execute("scene.snapshot", &at(x)).unwrap();
    }
    s.execute("scene.snapshot", &json!({ "width": 8, "height": 8 })).unwrap();
    s.execute("scene.snapshot", &at(0.6)).unwrap();
    assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed) - before, 1);
    // The layers at a patch shown, then put aside; a patch renamed: the mesh kept aside is the
    // same mesh (a patch list put says what the layers were drawn at, not what the mesh is).
    let layers = json!({ "width": 8, "height": 8, "cuts": [{ "region": "air", "patch": "inlet", "layers": 2 }] });
    s.execute("scene.snapshot", &layers).unwrap();
    s.execute("scene.snapshot", &json!({ "width": 8, "height": 8 })).unwrap();
    s.execute("patch.set", &json!({ "name": "west", "patches": [{ "region": "air", "patch": "inlet" }] })).unwrap();
    s.execute("scene.snapshot", &json!({ "width": 8, "height": 8 })).unwrap();
    s.execute("scene.snapshot", &at(0.4)).unwrap();
    assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed) - before, 1);
    // A rectangle selects through the cut.
    let rect = json!({ "view": "top", "width": 50, "height": 50, "rect": [0, 0, 50, 50], "cuts": at(0.5)["cuts"] });
    let out = s.execute("select.rect", &rect).unwrap();
    assert_eq!(out.data["in"], 1, "{}", out.data);
}

/// The whole meshes held are listed for the status bar: cut, kept aside, handed over by a
/// check; none once the budget leaves no room or the meshes are read again.
#[test]
fn the_whole_meshes_held_are_listed_with_what_they_take() {
    let mut fs = fs();
    cube_mesh(&mut fs, "constant/air/polyMesh");
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(fs), "mem", OpenOptions::default(), false).unwrap();
    assert!(s.whole_meshes().is_empty());
    let plain = json!({ "width": 8, "height": 8 });
    // The boundary alone reads no whole mesh.
    s.execute("scene.snapshot", &plain).unwrap();
    assert!(s.whole_meshes().is_empty());
    let cut = json!({ "width": 8, "height": 8, "cuts": [{ "region": "air", "point": [0.5, 0.5, 0.5], "normal": [1, 0, 0] }] });
    s.execute("scene.snapshot", &cut).unwrap();
    let held = s.whole_meshes();
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!((held[0].region.as_str(), held[0].cut), ("air", true));
    assert!(held[0].bytes > 0);
    // The cut turned off: kept aside, the same mesh.
    s.execute("scene.snapshot", &plain).unwrap();
    let aside = s.whole_meshes();
    assert_eq!(aside.len(), 1, "{aside:?}");
    assert!(!aside[0].cut);
    assert_eq!(aside[0].bytes, held[0].bytes);
    // A check hands over the mesh it read: still one entry for the region, before and after a
    // scene takes it.
    s.execute("mesh.check", &json!({ "region": "air" })).unwrap();
    assert_eq!(s.whole_meshes().len(), 1, "{:?}", s.whole_meshes());
    s.execute("scene.snapshot", &plain).unwrap();
    assert_eq!(s.whole_meshes().len(), 1, "{:?}", s.whole_meshes());
    // Checked again with no room for hidden objects: the scene that takes the mesh drops it.
    s.execute("mesh.check", &json!({ "region": "air" })).unwrap();
    s.set_budget(crate::Budget { read: 1 << 30, spare: 0 });
    s.execute("scene.snapshot", &plain).unwrap();
    assert!(s.whole_meshes().is_empty(), "{:?}", s.whole_meshes());
    // Cut again (held while cut, whatever the budget), then the meshes read again: none.
    s.execute("scene.snapshot", &cut).unwrap();
    assert_eq!(s.whole_meshes().len(), 1);
    s.execute("scene.snapshot", &json!({ "width": 8, "height": 8, "reload": true })).unwrap();
    assert!(s.whole_meshes().is_empty(), "{:?}", s.whole_meshes());
}

/// What `mesh.check` found is shown as the region's cut, from the mesh it read.
#[test]
fn what_a_check_found_is_shown_without_reading_the_mesh_again() {
    let mut fs = fs();
    cube_mesh(&mut fs, "constant/air/polyMesh");
    // checkMesh's sets: a face (2) and the cell, and a set of points (not drawn).
    let set = |class: &str, labels: &str| {
        format!("FoamFile\n{{\n    version 2.0;\n    format ascii;\n    class {class};\n}}\n{labels}\n")
    };
    fs.insert("constant/air/polyMesh/sets/skewFaces", set("faceSet", "1\n(\n2\n)"));
    fs.insert("constant/air/polyMesh/sets/concaveCells", set("cellSet", "1\n(\n0\n)"));
    fs.insert("constant/air/polyMesh/sets/nearPoints", set("pointSet", "1\n(\n3\n)"));
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counting = Counting { fs, file: "constant/air/polyMesh/neighbour", reads: std::sync::Arc::clone(&reads) };
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(counting), "mem", OpenOptions::default(), false).unwrap();
    let found = json!({ "width": 8, "height": 8, "cuts": [{ "region": "air", "found": true }] });
    // Before a check: nothing to show.
    let e = s.execute("scene.snapshot", &found).unwrap_err().to_string();
    assert!(e.contains("no check of region `air` to show: run mesh.check on it"), "{e}");
    assert!(s.found("air").is_none());
    s.execute("mesh.check", &json!({ "region": "air" })).unwrap();
    let after_check = reads.load(std::sync::atomic::Ordering::Relaxed);
    let f = s.found("air").unwrap();
    let names: Vec<&str> = f.classes.iter().map(|c| c.name.as_str()).collect();
    // The sets of faces and cells (not points); the cube itself is fine.
    assert_eq!(names, ["checkMesh: concave cells", "checkMesh: faces with skewness above 4"]);
    // Its box is known before it is shown.
    assert_eq!(s.whole_bounds("air").unwrap().max.x, 1.0);
    let out = s.execute("scene.snapshot", &found).unwrap();
    // The cell by its six faces, the face: two triangles.
    assert_eq!(
        out.data["objects"][1],
        json!({ "cut": "air", "triangles": 14, "classes": ["checkMesh: concave cells", "checkMesh: faces with skewness above 4"] })
    );
    assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed), after_check, "the mesh isn't read again");
    // A plane and back: the mesh still kept.
    let plane = json!({ "width": 8, "height": 8, "cuts": [{ "region": "air", "point": [0.5, 0.5, 0.5], "normal": [1, 0, 0] }] });
    s.execute("scene.snapshot", &plane).unwrap();
    s.execute("scene.snapshot", &found).unwrap();
    assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed), after_check);
    // Refused: `found` not true, or with a plane.
    for cut in
        [json!({ "region": "air", "found": false }), json!({ "region": "air", "found": true, "point": [0, 0, 0] })]
    {
        let e = s.execute("scene.snapshot", &json!({ "cuts": [cut] })).unwrap_err().to_string();
        assert!(e.contains("`found` is true"), "{e}");
    }
    // A reload that fails leaves what was found; one that works drops it.
    let mut bad = found.clone();
    bad["reload"] = json!(true);
    bad["view"] = json!("sideways");
    assert!(s.execute("scene.snapshot", &bad).is_err());
    assert!(s.found("air").is_some());
    // Refused after the scene is built (the view is checked then): what was found is left
    // too, but not the mesh the check handed over: the reload read the files again.
    s.execute("mesh.check", &json!({ "region": "air" })).unwrap();
    let e = s.execute("scene.snapshot", &json!({ "reload": true, "view": "sideways" })).unwrap_err().to_string();
    assert!(e.contains("no view `sideways`"), "{e}");
    assert!(s.found("air").is_some());
    let n = reads.load(std::sync::atomic::Ordering::Relaxed);
    s.execute("scene.snapshot", &found).unwrap();
    assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed), n + 1, "read again, not the mesh handed before");
    s.execute("scene.snapshot", &json!({ "width": 8, "height": 8, "reload": true })).unwrap();
    assert!(s.found("air").is_none());
    let e = s.execute("scene.snapshot", &found).unwrap_err().to_string();
    assert!(e.contains("run mesh.check on it"), "{e}");
    let mut again = found.clone();
    again["reload"] = json!(true);
    let e = s.execute("scene.snapshot", &again).unwrap_err().to_string();
    assert!(e.contains("a reload drops what was found"), "{e}");
    // A plane's cut keeps the whole mesh. A check with no room to hand its mesh over: the mesh
    // kept from before isn't used either (the files may have changed), it is read again.
    s.execute("scene.snapshot", &plane).unwrap();
    assert!(s.whole_bounds("air").is_some());
    let read = s.budget().read;
    s.set_budget(crate::Budget { read, spare: 0 });
    s.execute("mesh.check", &json!({ "region": "air" })).unwrap();
    assert!(s.whole_bounds("air").is_none());
    let n = reads.load(std::sync::atomic::Ordering::Relaxed);
    s.execute("scene.snapshot", &found).unwrap();
    assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed), n + 1, "read again, not the mesh from before");
    // With room, a check of the region being cut hands its mesh over in the room the old one
    // takes: shown without a read.
    s.execute("scene.snapshot", &plane).unwrap();
    let whole = 1 << 20;
    s.set_budget(crate::Budget { read, spare: whole });
    s.execute("mesh.check", &json!({ "region": "air" })).unwrap();
    let n = reads.load(std::sync::atomic::Ordering::Relaxed);
    s.execute("scene.snapshot", &found).unwrap();
    assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed), n);
}

/// A case on `MemFs` the test can change while the session has it (OpenFOAM rewriting a mesh).
struct Shared(std::sync::Arc<std::sync::Mutex<MemFs>>);

impl umcf_core::CaseFs for Shared {
    fn read(&self, rel: &str, limit: u64) -> Result<Option<Vec<u8>>, umcf_core::FsError> {
        self.0.lock().unwrap().read(rel, limit)
    }
    fn is_file(&self, rel: &str) -> bool {
        self.0.lock().unwrap().is_file(rel)
    }
    fn is_dir(&self, rel: &str) -> bool {
        self.0.lock().unwrap().is_dir(rel)
    }
    fn list(&self, rel: &str) -> Result<Vec<String>, umcf_core::FsError> {
        self.0.lock().unwrap().list(rel)
    }
}

impl umcf_core::CaseWrite for Shared {
    fn write(&mut self, rel: &str, bytes: &[u8]) -> Result<(), umcf_core::FsError> {
        self.0.lock().unwrap().write(rel, bytes)
    }
}

/// What a check found is not drawn on a mesh rewritten since, read again from disk.
#[test]
fn what_a_check_found_is_not_drawn_on_another_mesh() {
    let mut fs = fs();
    cube_mesh(&mut fs, "constant/air/polyMesh");
    let set = "FoamFile\n{\n    version 2.0;\n    format ascii;\n    class faceSet;\n}\n1\n(\n2\n)\n";
    fs.insert("constant/air/polyMesh/sets/skewFaces", set);
    let shared = std::sync::Arc::new(std::sync::Mutex::new(fs));
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(Shared(std::sync::Arc::clone(&shared))), "mem", OpenOptions::default(), false).unwrap();
    // No room to hand the mesh over: it is read again when shown.
    let read = s.budget().read;
    s.set_budget(crate::Budget { read, spare: 0 });
    s.execute("mesh.check", &json!({ "region": "air" })).unwrap();
    // Rewritten meanwhile: a point more.
    let h = "FoamFile\n{\n    version 2.0;\n    format ascii;\n    class vectorField;\n}\n";
    let points =
        format!("{h}9\n(\n(0 0 0)\n(1 0 0)\n(1 1 0)\n(0 1 0)\n(0 0 1)\n(1 0 1)\n(1 1 1)\n(0 1 1)\n(5 5 5)\n)\n");
    shared.lock().unwrap().insert("constant/air/polyMesh/points", points);
    let found = json!({ "width": 8, "height": 8, "cuts": [{ "region": "air", "found": true }] });
    let e = s.execute("scene.snapshot", &found).unwrap_err().to_string();
    assert!(e.contains("changed since mesh.check found what it shows: check it again"), "{e}");
    // Checked again: shown.
    s.execute("mesh.check", &json!({ "region": "air" })).unwrap();
    s.execute("scene.snapshot", &found).unwrap();
}

#[test]
fn picking_selects_patches_and_lists_what_is_behind() {
    let mut s = scene_session();
    let top = json!({ "view": "top", "width": 100, "height": 100, "pixel": [50, 50] });
    let out = s.execute("select.pick", &top).unwrap();
    assert_eq!(out.data["picked"], json!({ "region": "air", "patch": "sky" }));
    let hits: Vec<&str> = out.data["hits"].as_array().unwrap().iter().map(|h| h["patch"].as_str().unwrap()).collect();
    assert_eq!(hits, ["sky", "ground"]);
    assert_eq!(out.data["hits"][0]["face"], 1);
    assert_eq!(out.message, "patch sky of region air (2 under the cursor); 1 selected");
    assert_eq!(s.selection(), [Sel::Patch { region: "air".into(), patch: "sky".into() }]);

    // "Select other": the one behind, added.
    let mut behind = top.clone();
    behind["depth"] = json!(1);
    behind["mode"] = json!("add");
    s.execute("select.pick", &behind).unwrap();
    assert_eq!(s.selection().len(), 2);
    // Toggling takes it out again; a ray in world coordinates works as a pixel does.
    let ray = json!({ "ray": { "origin": [0.5, 0.5, -3], "direction": [0, 0, 1] }, "mode": "toggle" });
    let out = s.execute("select.pick", &ray).unwrap();
    assert_eq!(out.data["picked"]["patch"], "ground");
    assert_eq!(s.selection(), [Sel::Patch { region: "air".into(), patch: "sky".into() }]);

    // The snapshot draws the selection.
    let out = s.execute("scene.snapshot", &json!({ "width": 16, "height": 16 })).unwrap();
    assert!(out.message.ends_with(", 1 selected"), "{}", out.message);

    // Nothing under the cursor: replace clears, add keeps, none only lists.
    let mut miss = top.clone();
    miss["pixel"] = json!([0, 0]);
    miss["mode"] = json!("add");
    s.execute("select.pick", &miss).unwrap();
    assert_eq!(s.selection().len(), 1);
    let mut look = top.clone();
    look["mode"] = json!("none");
    look["depth"] = json!(5);
    let out = s.execute("select.pick", &look).unwrap();
    assert_eq!(out.message, "only 2 under the cursor; 1 selected");
    // A depth past what is under the cursor changes nothing, even with replace.
    let mut past = top.clone();
    past["depth"] = json!(2);
    let out = s.execute("select.pick", &past).unwrap();
    assert_eq!(out.data["picked"], Value::Null);
    assert_eq!(s.selection().len(), 1);
    miss["mode"] = json!("replace");
    let out = s.execute("select.pick", &miss).unwrap();
    assert_eq!(out.message, "nothing under the cursor; 0 selected");
    assert!(s.selection().is_empty());

    for (p, says) in [
        (json!({}), "give `pixel` or `ray`"),
        (json!({ "pixel": [1, 2], "ray": { "origin": [0, 0, 0], "direction": [0, 0, 1] } }), "one of them"),
        (json!({ "pixel": [1] }), "two finite numbers"),
        (json!({ "ray": { "origin": [0, 0, 0], "direction": [0, 0, 0] } }), "not zero"),
        (json!({ "ray": { "origin": [0, 0], "direction": [0, 0, 1] } }), "three finite numbers"),
        (json!({ "ray": { "origin": [0, 0, 0], "direction": [0, 0, 1], "up": 1 } }), "`ray` is"),
        (json!({ "pixel": [1, 2], "mode": "remove" }), "`mode` is replace, add, toggle, none"),
        (json!({ "pixel": [1, 2], "depth": -1 }), "`depth`"),
    ] {
        let e = s.execute("select.pick", &p).unwrap_err().to_string();
        assert!(e.contains(says), "{p}: {e}");
    }
    // Picks are in the journal: they are what later commands act on.
    assert_eq!(s.journal().iter().filter(|j| j["command"] == "select.pick").count(), 7);
}

#[test]
fn selections_are_checked_and_reset_by_opening_a_case() {
    let mut s = scene_session();
    let out = s
        .execute(
            "select.set",
            &json!({ "items": [{ "region": "air", "patch": "walls" }, { "surface": "box.stl", "solid": "box" }] }),
        )
        .unwrap();
    assert_eq!(out.message, "2 items selected");
    assert_eq!(out.data["selection"][1], json!({ "surface": "constant/triSurface/box.stl", "solid": "box" }));
    s.execute("select.set", &json!({ "items": [{ "region": "air", "patch": "walls" }], "mode": "remove" })).unwrap();
    assert_eq!(s.selection(), [Sel::Solid { file: "constant/triSurface/box.stl".into(), solid: "box".into() }]);
    for (items, says) in [
        (json!([{ "region": "air", "patch": "roof" }]), "no patch `roof`"),
        (json!([{ "region": "x", "patch": "walls" }]), "no region `x`"),
        (json!([{ "surface": "box.stl", "solid": "lid" }]), "no region `lid`"),
        (json!([{ "surface": "none.stl", "solid": "box" }]), "there is no surface"),
        (json!([{ "region": "air", "patch": "walls", "extra": 1 }]), "an item is"),
        (json!(["walls"]), "each item is an object"),
    ] {
        let e = s.execute("select.set", &json!({ "items": items })).unwrap_err().to_string();
        assert!(e.contains(says), "{items}: {e}");
    }
    // The same surface named many times is read once; duplicates are selected once.
    let many: Vec<Value> = (0..500).map(|_| json!({ "surface": "box.stl", "solid": "box" })).collect();
    let out = s.execute("select.set", &json!({ "items": many, "mode": "add" })).unwrap();
    assert_eq!(out.message, "1 item selected");
    // A failed select.set leaves the selection as it was.
    assert_eq!(s.selection().len(), 1);
    s.execute("select.clear", &Value::Null).unwrap();
    assert!(s.selection().is_empty());
    s.execute("select.set", &json!({ "items": [{ "region": "air", "patch": "sky" }] })).unwrap();
    s.open(Box::new(fs()), "mem2", OpenOptions::default(), false).unwrap();
    assert!(s.selection().is_empty());
}

/// The scene follows the surfaces commands change, without reading the disk again.
#[test]
fn the_scene_follows_surface_edits() {
    let mut s = scene_session();
    let p = json!({ "surfaces": ["box.stl"], "width": 8, "height": 8 });
    let d0 = s.execute("scene.snapshot", &p).unwrap().data["camera"]["distance"].as_f64().unwrap();
    s.execute("geometry.scale", &json!({ "file": "box.stl", "factor": 3 })).unwrap();
    let d1 = s.execute("scene.snapshot", &p).unwrap().data["camera"]["distance"].as_f64().unwrap();
    assert!((d1 / d0 - 3.0).abs() < 1e-9, "{d0} {d1}");
    s.execute("edit.undo", &Value::Null).unwrap();
    let d2 = s.execute("scene.snapshot", &p).unwrap().data["camera"]["distance"].as_f64().unwrap();
    assert!((d2 - d0).abs() < 1e-9);
}

/// The undo history names each edit; undo and redo move it between the two lists.
#[test]
fn the_history_names_the_edits() {
    let mut s = session();
    assert_eq!(s.history(), (Vec::new(), Vec::new()));
    s.execute("control.set", &json!({ "endTime": 7200 })).unwrap();
    s.execute("dict.set", &json!({ "file": "system/air/fvSolution", "path": "PIMPLE/nOuterCorrectors", "value": 2 }))
        .unwrap();
    // Commands that don't change the case are not in it.
    s.execute("case.check", &Value::Null).unwrap();
    let names = |l: Vec<&Edit>| l.iter().map(|e| (e.command, e.detail.clone())).collect::<Vec<_>>();
    let (done, undone) = s.history();
    assert_eq!(
        names(done),
        [
            ("control.set", "endTime 7200".to_string()),
            ("dict.set", "fvSolution, nOuterCorrectors, value 2".to_string())
        ]
    );
    assert!(undone.is_empty());
    s.execute("edit.undo", &Value::Null).unwrap();
    s.execute("edit.undo", &Value::Null).unwrap();
    let (done, undone) = s.history();
    assert!(done.is_empty());
    // Next to redo first.
    assert_eq!(undone.iter().map(|e| e.label).collect::<Vec<_>>(), ["Set run controls", "Set dictionary entry"]);
    s.execute("edit.redo", &Value::Null).unwrap();
    assert_eq!(s.history().0.len(), 1);
}

fn bc_of(s: &Session, field: &str, patch: &str) -> Option<(Option<String>, Option<String>)> {
    let f = s.case()?.region("air")?.field(field)?;
    f.bcs.as_ref()?.iter().find(|b| b.patch == patch).map(|b| (b.kind.clone(), b.value.clone()))
}

#[test]
fn boundary_conditions_on_the_selected_patches() {
    let mut s = session();
    // Nothing selected: nothing to set.
    let e = s.execute("bc.set", &json!({"field": "T", "type": "zeroGradient"})).unwrap_err().to_string();
    assert!(e.contains("no patches"), "{e}");
    s.execute("select.set", &json!({"items": [{"region": "air", "patch": "inlet"}]})).unwrap();
    let o = s
        .execute(
            "bc.set",
            &json!({"field": "T", "type": "inletOutlet", "value": 290, "entries": {"inletValue": "uniform 290"}}),
        )
        .unwrap();
    assert_eq!(o.message, "T: inletOutlet on inlet");
    assert_eq!(o.data["files"], json!(["0/air/T"]));
    assert_eq!(bc_of(&s, "T", "inlet"), Some((Some("inletOutlet".into()), Some("uniform 290".into()))));
    assert_eq!(s.case().unwrap().changed(), ["0/air/T"]);
    // A vector as a list of numbers; patches given explicitly.
    s.execute("bc.set", &json!({"field": "U", "type": "fixedValue", "value": [2, 0, 0], "patches": [{"region": "air", "patch": "inlet"}]}))
        .unwrap();
    assert_eq!(bc_of(&s, "U", "inlet"), Some((Some("fixedValue".into()), Some("uniform (2 0 0)".into()))));
    // Undo puts the file back as it was.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(bc_of(&s, "T", "inlet"), Some((Some("fixedValue".into()), Some("uniform 300".into()))));
    assert!(s.case().unwrap().changed().is_empty());
    // Saved, only the entry changed.
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("case.save", &json!({})).unwrap();
    let t = text(&s, "0/air/T");
    assert!(t.starts_with("FoamFile\n{\n    version 2.0;\n    format ascii;\n    class volScalarField;\n}\ndimensions [0 0 0 1 0 0 0];\ninternalField uniform 300;\nboundaryField\n{\n    inlet"), "{t}");
    assert!(
        t.ends_with("    inlet\n    {\n        type            inletOutlet;\n        inletValue      uniform 290;\n        value           uniform 290;\n    }\n}\n"),
        "{t}"
    );
}

#[test]
fn boundary_conditions_refuse_what_would_break_the_file() {
    let mut s = session();
    let p = json!([{"region": "air", "patch": "inlet"}]);
    for bad in [
        json!({"field": "T", "type": "fixed Value", "patches": p}),
        json!({"field": "T", "type": "a;b", "patches": p}),
        json!({"field": "T", "type": "fixedValue", "value": "uniform 1; type zeroGradient", "patches": p}),
        json!({"field": "T", "type": "fixedValue", "value": "{ x 1; }; y", "patches": p}),
        json!({"field": "T", "type": "fixedValue", "value": "uniform 1 // note", "patches": p}),
        json!({"field": "T", "type": "__umcfListA0", "patches": p}),
        json!({"field": "U", "type": "fixedValue", "value": 300, "patches": p}),
        json!({"field": "T", "type": "fixedValue", "value": [2, 0, 0], "patches": p}),
        json!({"field": "U", "type": "inletOutlet", "entries": {"inletValue": "uniform (1 0)"}, "patches": p}),
        json!({"field": "T", "type": "fixedValue", "entries": {"type": "x"}, "patches": p}),
        json!({"field": "T", "type": "fixedValue", "patches": [{"region": "air", "patch": "nowhere"}]}),
        json!({"field": "T", "type": "fixedValue", "patches": [{"region": "street", "patch": "inlet"}]}),
        json!({"field": "nothere", "type": "fixedValue", "patches": p}),
    ] {
        assert!(s.execute("bc.set", &bad).is_err(), "{bad}");
    }
    let e = s
        .execute("bc.set", &json!({"field": "U", "type": "fixedValue", "value": 300, "patches": p}))
        .unwrap_err()
        .to_string();
    assert!(e.contains("has 1 component; U is a volVectorField (3)"), "{e}");
    assert!(s.case().unwrap().changed().is_empty());
    assert!(!s.can_undo());
}

#[test]
fn boundary_condition_types_offered() {
    let s = session();
    let scalar = s.bc_types("volScalarField");
    assert!(scalar.contains(&"fixedValue") && scalar.contains(&"fixedFluxPressure") && !scalar.contains(&"noSlip"));
    assert!(scalar.contains(&"compressible::CFDHAMfluidTemperatureCoupledMixed"), "{scalar:?}");
    let vector = s.bc_types("volVectorField");
    assert!(vector.contains(&"noSlip") && !vector.contains(&"compressible::CFDHAMfluidTemperatureCoupledMixed"));
}

#[test]
fn undoing_a_saved_condition_is_a_change_to_save() {
    let mut s = session();
    let original = text(&s, "0/air/T");
    let p = json!([{"region": "air", "patch": "inlet"}]);
    s.execute("bc.set", &json!({"field": "T", "type": "zeroGradient", "patches": p})).unwrap();
    s.execute("case.save", &json!({})).unwrap();
    assert_ne!(text(&s, "0/air/T"), original);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.case().unwrap().changed(), ["0/air/T"]);
    assert_eq!(bc_of(&s, "T", "inlet"), Some((Some("fixedValue".into()), Some("uniform 300".into()))));
    s.execute("case.save", &json!({})).unwrap();
    assert_eq!(text(&s, "0/air/T"), original);
    assert!(s.case().unwrap().changed().is_empty());
}

#[test]
fn defaults_go_into_new_entries_only() {
    // inlet keeps its fixedValue (uniform 300); outlet gets a new fixedValue entry.
    let fs = fs().with(
        "constant/air/polyMesh/boundary",
        "FoamFile\n{\n    version 2.0;\n    format ascii;\n    class polyBoundaryMesh;\n}\n2\n(\n    inlet { type patch; nFaces 1; startFace 0; }\n    outlet { type patch; nFaces 1; startFace 1; }\n)\n",
    );
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(fs), "mem", OpenOptions::default(), false).unwrap();
    let p = json!([{"region": "air", "patch": "inlet"}, {"region": "air", "patch": "outlet"}]);
    s.execute(
        "bc.set",
        &json!({"field": "T", "type": "fixedValue", "defaults": {"value": "uniform 280"}, "entries": {"note": "\"set\""}, "patches": p}),
    )
    .unwrap();
    assert_eq!(bc_of(&s, "T", "inlet"), Some((Some("fixedValue".into()), Some("uniform 300".into()))));
    assert_eq!(bc_of(&s, "T", "outlet"), Some((Some("fixedValue".into()), Some("uniform 280".into()))));
    // A key given as an entry wins over the same default in a new entry.
    s.execute(
        "bc.set",
        &json!({"field": "T", "type": "zeroGradient", "patches": [{"region": "air", "patch": "outlet"}]}),
    )
    .unwrap();
    s.execute(
        "bc.set",
        &json!({"field": "T", "type": "fixedValue", "entries": {"value": "uniform 310"}, "defaults": {"value": "uniform 280"}, "patches": [{"region": "air", "patch": "outlet"}]}),
    )
    .unwrap();
    assert_eq!(bc_of(&s, "T", "outlet"), Some((Some("fixedValue".into()), Some("uniform 310".into()))));
    // So many keys are refused.
    let many: serde_json::Map<String, Value> = (0..65).map(|k| (format!("k{k}"), json!("1"))).collect();
    let e = s
        .execute("bc.set", &json!({"field": "T", "type": "fixedValue", "defaults": many, "patches": p}))
        .unwrap_err()
        .to_string();
    assert!(e.contains("more than 64"), "{e}");
    // Defaults are checked like values.
    let bad = json!({"field": "U", "type": "fixedValue", "defaults": {"value": "uniform 1"}, "patches": p});
    assert!(s.execute("bc.set", &bad).is_err());
}

#[test]
fn patches_are_set_renamed_and_undone() {
    let mut s = session();
    s.execute("select.set", &json!({"items": [{"region": "air", "patch": "inlet"}]})).unwrap();
    let o = s.execute("patch.set", &json!({"type": "wall", "groups": ["wall", "ground"]})).unwrap();
    assert_eq!(o.message, "air/inlet: type wall; groups (wall ground)");
    let inlet = |s: &Session, name: &str| {
        s.case().unwrap().region("air").unwrap().patches.as_ref().unwrap().iter().find(|p| p.name == name).cloned()
    };
    let p = inlet(&s, "inlet").unwrap();
    assert_eq!((p.kind.as_str(), p.groups.len()), ("wall", 2));
    // Renamed: the fields follow, and it stays selected.
    let o = s.execute("patch.set", &json!({"name": "west"})).unwrap();
    assert!(o.data["renamed_in"].as_array().unwrap().iter().any(|f| f == "0/air/T"), "{}", o.data);
    assert!(inlet(&s, "west").is_some() && inlet(&s, "inlet").is_none());
    assert_eq!(bc_of(&s, "T", "west"), Some((Some("fixedValue".into()), Some("uniform 300".into()))));
    assert_eq!(s.selection(), [Sel::Patch { region: "air".into(), patch: "west".into() }]);
    // Undone: the old name everywhere, and the selection has nothing stale.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(inlet(&s, "inlet").is_some());
    assert!(s.selection().is_empty());
    // Refused.
    let p = json!([{"region": "air", "patch": "inlet"}]);
    for bad in [
        json!({"patches": p}),
        json!({"type": "a b", "patches": p}),
        json!({"name": "x;y", "patches": p}),
        json!({"groups": "wall", "patches": p}),
        json!({"entries": {"nFaces": 3}, "patches": p}),
        json!({"type": "wall", "patches": [{"region": "air", "patch": "nowhere"}]}),
        json!({"type": "wall"}),
    ] {
        assert!(s.execute("patch.set", &bad).is_err(), "{bad}");
    }
}

#[test]
fn a_rename_follows_into_0_orig_and_view_factors_and_says_where_else_the_name_is() {
    let field = |entries: &str| {
        format!(
            "FoamFile\n{{\n    version 2.0;\n    format ascii;\n    class volScalarField;\n}}\ninternalField uniform 0;\nboundaryField\n{{\n{entries}}}\n"
        )
    };
    let mut fs = fs();
    fs.insert("0.orig/air/T", field("    inlet { type fixedValue; value uniform 290; } // the west side\n"));
    fs.insert("0.orig/air/p", field("    \"(inlet|outlet)\" { type zeroGradient; }\n"));
    fs.insert("0.orig/air/notes.txt", "not a dictionary: inlet");
    fs.insert(
        "system/air/viewFactorsDict",
        format!("{HEADER}inlet\n{{\n    nFacesInCoarsestLevel 15;\n}}\ninletSide 1;\n"),
    );
    fs.insert(
        "system/air/createPatchDict",
        format!("{HEADER}patches\n(\n    {{ name roof; constructFrom patches; patches (inlet); }}\n);\n"),
    );
    fs.insert("3600/air/T", field("    inlet { type fixedValue; value uniform 291; }\n"));
    fs.insert("7200/air/T", field("    inlet { type fixedValue; value uniform 292; }\n"));
    fs.insert("constant/air/boundaryData/inlet/points", "((0 0 0))\n");
    // In 0.orig the new name is taken already: that file is left as it is, and said so.
    fs.insert("0.orig/air/U", field("    inlet { type zeroGradient; }\n    west { type slip; }\n"));
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(fs), "mem", OpenOptions::default(), false).unwrap();
    let o = s.execute("patch.set", &json!({"name": "west", "patches": [{"region": "air", "patch": "inlet"}]})).unwrap();
    let renamed: Vec<&str> = o.data["renamed_in"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(renamed.contains(&"0.orig/air/T") && renamed.contains(&"system/air/viewFactorsDict"), "{renamed:?}");
    let put = |s: &Session, f: &str| String::from_utf8(s.case().unwrap().put_bytes(f).unwrap().to_vec()).unwrap();
    // Only the entry's name changes, comment and all.
    assert!(put(&s, "0.orig/air/T").contains("    west { type fixedValue; value uniform 290; } // the west side\n"));
    let vf = s.case().unwrap().dict("system/air/viewFactorsDict").unwrap().to_string();
    assert!(vf.contains("west\n{\n    nFacesInCoarsestLevel 15;") && vf.contains("inletSide 1;"), "{vf}");
    // The pattern in 0.orig, the createPatchDict and the results are only named.
    assert!(s.case().unwrap().put_bytes("0.orig/air/p").is_none());
    let codes: Vec<(String, String, String)> = o.data["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["code"].as_str().unwrap().to_string(),
                d["path"].as_str().unwrap().to_string(),
                d["message"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    let has = |code: &str, path: &str| codes.iter().find(|(c, p, _)| c == code && p == path).map(|(_, _, m)| m.clone());
    assert_eq!(
        has("patch.mention", "system/air/createPatchDict").as_deref(),
        Some("line 9 names `inlet`: rename it there if that is the patch")
    );
    assert!(has("patch.mention", "0.orig/air/p").is_some(), "{codes:?}");
    assert!(has("patch.mention", "0.orig/air/notes.txt").is_some(), "{codes:?}");
    assert!(has("patch.mention", "system/air/viewFactorsDict").is_none(), "{codes:?}");
    assert_eq!(
        has("patch.unrenamed", "0.orig/air/U").as_deref(),
        Some("not changed, as it has an entry `west` already: rename the patch `inlet` there by hand if it names it")
    );
    assert!(s.case().unwrap().put_bytes("0.orig/air/U").is_none());
    let times = has("patch.times", "").unwrap();
    assert!(
        times.contains("time directories 3600, 7200 aren't read here and may still name the patch `inlet`"),
        "{times}"
    );
    // The data mapped onto the patch by its name.
    assert!(
        has("patch.mention", "constant/air/boundaryData/inlet").unwrap().contains("this directory is named `inlet`"),
        "{codes:?}"
    );
    assert!(!codes.iter().any(|(c, _, _)| c == "patch.orig" || c == "patch.elsewhere"));
    // The results are not touched.
    assert!(s.case().unwrap().put_bytes("3600/air/T").is_none());
    // Undone: 0.orig and the view factors as they were.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.case().unwrap().put_bytes("0.orig/air/T").is_none());
    let vf = s.case().unwrap().dict("system/air/viewFactorsDict").unwrap().to_string();
    assert!(vf.contains("inlet\n{") && !vf.contains("west"), "{vf}");
}

#[test]
fn a_rename_follows_into_the_results_when_asked_and_saved() {
    let field = |entries: &str| {
        format!(
            "FoamFile\n{{\n    version 2.0;\n    format ascii;\n    class volScalarField;\n}}\ninternalField uniform 0;\nboundaryField\n{{\n{entries}}}\n"
        )
    };
    let mut fs = fs();
    fs.insert("3600/air/T", field("    inlet { type fixedValue; value uniform 291; }\n"));
    fs.insert("constant/air/boundaryData/inlet/points", "((0 0 0))\n");
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(fs), "mem", OpenOptions::default(), false).unwrap();
    let p = json!([{"region": "air", "patch": "inlet"}]);
    // Only with a new name.
    assert!(s.execute("patch.set", &json!({"type": "wall", "results": true, "patches": p})).is_err());
    let o = s.execute("patch.set", &json!({"name": "west", "results": true, "patches": p})).unwrap();
    let codes: Vec<(&str, &str)> = o.data["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["code"].as_str().unwrap(), d["message"].as_str().unwrap()))
        .collect();
    // What the save will rename, not what is left with the old name.
    let what = codes.iter().find(|(c, _)| *c == "patch.results").map(|(_, m)| *m).unwrap();
    assert!(what.contains("1 file") && what.contains("constant/air/boundaryData/inlet, renamed west"), "{what}");
    assert!(!codes.iter().any(|(c, m)| *c == "patch.times" || m.contains("this directory is named")), "{codes:?}");
    let read = |s: &Session, f: &str| s.fs().unwrap().read(f, 1 << 20).unwrap().map(|b| String::from_utf8(b).unwrap());
    assert!(read(&s, "3600/air/T").unwrap().contains("inlet {"));
    let o = s.execute("case.save", &json!({})).unwrap();
    assert!(
        o.message
            .contains("the patch names followed into the results: 1 file rewritten, constant/air/boundaryData/west"),
        "{}",
        o.message
    );
    assert!(read(&s, "3600/air/T").unwrap().contains("    west { type fixedValue; value uniform 291; }"));
    assert!(s.fs().unwrap().is_dir("constant/air/boundaryData/west"));
    // Undone and saved: back in the results too.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.case().unwrap().changed().iter().any(|c| c == "results: air/west renamed inlet"));
    s.execute("case.save", &json!({})).unwrap();
    assert!(read(&s, "3600/air/T").unwrap().contains("    inlet { type"));
    assert!(s.fs().unwrap().is_dir("constant/air/boundaryData/inlet"));
}

#[test]
fn a_rename_follows_into_the_results_of_a_case_on_disk() {
    let dir = scratch("results");
    let t = std::fs::read_to_string(dir.join("0/air/T")).unwrap();
    for (rel, text) in [("3600/air/T", t.as_str()), ("constant/air/boundaryData/inlet/points", "((0 0 0))\n")] {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.execute("case.open", &json!({"path": dir.to_str().unwrap()})).unwrap();
    s.execute("patch.set", &json!({"name": "west", "results": true, "patches": [{"region": "air", "patch": "inlet"}]}))
        .unwrap();
    let o = s.execute("case.save", &json!({})).unwrap();
    assert!(o.message.contains("1 file rewritten, constant/air/boundaryData/west"), "{}", o.message);
    assert!(std::fs::read_to_string(dir.join("3600/air/T")).unwrap().contains("    west { type zeroGradient; }"));
    assert!(dir.join("constant/air/boundaryData/west/points").is_file());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn patch_entries_are_written_as_given() {
    let mut s = session();
    s.execute(
        "patch.set",
        &json!({"type": "mappedWall", "entries": {"neighbourRegion": "air", "offset": [0, 0, 1], "distance": 0.5}, "patches": [{"region": "air", "patch": "inlet"}]}),
    )
    .unwrap();
    let p = s.case().unwrap().region("air").unwrap().patches.as_ref().unwrap().first().cloned().unwrap();
    assert!(p.params.contains(&("offset".into(), "(0 0 1)".into())), "{:?}", p.params);
    assert!(p.params.contains(&("distance".into(), "0.5".into())), "{:?}", p.params);
}

#[test]
fn new_patches_are_prepared_from_a_box_a_surface_or_labels() {
    use umcf_geom::stl::Format;
    let mut fs = fs();
    cube_mesh(&mut fs, "constant/air/polyMesh");
    fs.insert("constant/triSurface/box.stl", cube_stl(Format::Ascii, false));
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(fs), "mem", OpenOptions::default(), false).unwrap();
    s.execute("select.set", &json!({"items": [{"region": "air", "patch": "inlet"}]})).unwrap();
    // The top of the cube, by a box: the region and the patch are the selection's.
    let o =
        s.execute("patch.create", &json!({"name": "roof", "box": {"min": [-1, -1, 0.9], "max": [2, 2, 2]}})).unwrap();
    assert_eq!(o.message, "air/roof: 1 faces prepared for createPatch");
    assert_eq!(o.data["from"], json!([{"patch": "inlet", "faces": 1}]));
    assert_eq!(o.data["set"], "constant/air/polyMesh/sets/roof");
    assert_eq!(o.data["fields"].as_array().unwrap().len(), 6, "{}", o.data);
    assert_eq!(codes(&o), ["patch.run"]);
    let run = o.data["diagnostics"][0]["message"].as_str().unwrap();
    assert!(run.contains("createPatch -region air -dict system/air/createPatchDict.umcf -overwrite"), "{run}");
    assert!(s.case().unwrap().put_bytes("constant/air/polyMesh/sets/roof").is_some());
    assert_eq!(bc_of(&s, "T", "roof"), Some((Some("fixedValue".into()), Some("uniform 300".into()))));
    let set =
        String::from_utf8(s.case().unwrap().put_bytes("constant/air/polyMesh/sets/roof").unwrap().to_vec()).unwrap();
    assert!(set.ends_with("\n1\n(\n1\n)\n"), "{set}");
    // Face labels.
    let o = s.execute("patch.create", &json!({"name": "floor", "faces": [0], "region": "air"})).unwrap();
    assert_eq!(o.data["faces"], json!(1));
    // A surface: every face of the cube is on it, two of them prepared already.
    let skin = json!({"name": "skin", "surface": {"file": "box.stl", "solid": "box", "distance": 0.01}});
    let e = s.execute("patch.create", &skin).unwrap_err().to_string();
    assert!(e.contains("prepared in system/air/createPatchDict.umcf already"), "{e}");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.case().unwrap().dict("system/air/createPatchDict.umcf").is_none());
    assert!(s.case().unwrap().put_bytes("constant/air/polyMesh/sets/roof").is_none());
    // On its own it takes them all, so `inlet` goes.
    let o = s.execute("patch.create", &skin).unwrap();
    assert_eq!(o.data["faces"], json!(6));
    assert!(codes(&o).contains(&"patch.emptied".to_string()), "{:?}", codes(&o));
    s.execute("edit.undo", &json!({})).unwrap();
    // A patch named twice in `from` gives its faces once.
    let o = s
        .execute(
            "patch.create",
            &json!({"name": "top", "box": {"min": [-1, -1, 0.9], "max": [2, 2, 2]}, "from": ["inlet", "inlet"]}),
        )
        .unwrap();
    assert_eq!(o.data["from"], json!([{"patch": "inlet", "faces": 1}]));
    s.execute("edit.undo", &json!({})).unwrap();
    // Refused.
    for bad in [
        json!({"faces": [0]}),
        json!({"name": "x"}),
        json!({"name": "x", "faces": [0], "box": {"min": [0, 0, 0], "max": [1, 1, 1]}}),
        json!({"name": "x", "faces": [-1]}),
        json!({"name": "x", "faces": [99]}),
        json!({"name": "x", "faces": [0], "from": ["inlet"]}),
        json!({"name": "x", "box": {"min": [1, 1, 1], "max": [0, 0, 0]}}),
        json!({"name": "x", "box": {"min": [0, 0, 0]}}),
        json!({"name": "x", "box": {"min": [5, 5, 5], "max": [6, 6, 6]}}),
        json!({"name": "x", "box": {"min": [0, 0, 0], "max": [1, 1, 1]}, "from": ["nowhere"]}),
        json!({"name": "x", "box": {"min": [0, 0, 0], "max": [1, 1, 1]}, "from": vec!["inlet"; 100]}),
        json!({"name": "x", "surface": {"file": "box.stl"}}),
        json!({"name": "x", "surface": {"file": "box.stl", "solid": "lid", "distance": 1}}),
        json!({"name": "x", "surface": {"file": "nowhere.stl", "distance": 1}}),
        json!({"name": "inlet", "faces": [0]}),
        json!({"name": "1", "faces": [0]}),
    ] {
        assert!(s.execute("patch.create", &bad).is_err(), "{bad}");
    }
    assert!(s.case().unwrap().changed().is_empty());
}

#[test]
fn faces_are_picked_selected_and_made_a_patch() {
    let mut s = scene_session();
    let top = json!({ "view": "top", "width": 100, "height": 100, "pixel": [50, 50], "faces": true });
    let out = s.execute("select.pick", &top).unwrap();
    assert_eq!(out.data["picked"], json!({ "region": "air", "face": 1 }));
    assert_eq!(
        out.data["hits"][0],
        json!({ "region": "air", "face": 1, "patch": "sky", "distance": out.data["hits"][0]["distance"], "point": out.data["hits"][0]["point"] })
    );
    assert_eq!(out.data["hits"][1]["face"], 0);
    assert_eq!(out.message, "face 1 of region air (2 under the cursor); 1 selected");
    // The one behind, added; select.set takes faces by label too.
    let mut behind = top.clone();
    behind["depth"] = json!(1);
    behind["mode"] = json!("add");
    s.execute("select.pick", &behind).unwrap();
    s.execute("select.set", &json!({ "items": [{ "region": "air", "face": 2 }], "mode": "add" })).unwrap();
    assert_eq!(s.selection().len(), 3);
    for bad in [
        json!({ "region": "air", "face": 99 }),
        json!({ "region": "air", "face": -1 }),
        json!({ "region": "air", "face": 1.5 }),
        json!({ "region": "air", "face": 4_294_967_296u64 }),
        json!({ "region": "nowhere", "face": 0 }),
    ] {
        assert!(s.execute("select.set", &json!({ "items": [bad] })).is_err(), "{bad}");
    }
    // The snapshot draws them.
    let out = s.execute("scene.snapshot", &json!({ "width": 16, "height": 16 })).unwrap();
    assert!(out.message.ends_with(", 3 selected"), "{}", out.message);
    // Taken out again, by toggle and remove.
    s.execute("select.set", &json!({ "items": [{ "region": "air", "face": 2 }], "mode": "remove" })).unwrap();
    assert_eq!(s.selection().len(), 2);
    let mut toggle = top.clone();
    toggle["mode"] = json!("toggle");
    s.execute("select.pick", &toggle).unwrap();
    assert_eq!(s.selection(), [Sel::Face { region: "air".into(), face: 0 }]);
    s.execute("select.pick", &toggle).unwrap();
    s.execute("select.set", &json!({ "items": [{ "region": "air", "face": 2 }], "mode": "add" })).unwrap();
    assert_eq!(s.selection().len(), 3);
    // `none` only lists.
    let mut look = top.clone();
    look["mode"] = json!("none");
    s.execute("select.pick", &look).unwrap();
    assert_eq!(s.selection().len(), 3);
    // A surface in front is passed over: the mesh face behind is picked.
    let mut through = look.clone();
    through["surfaces"] = json!(["box.stl"]);
    through["regions"] = json!(["air"]);
    let out = s.execute("select.pick", &through).unwrap();
    let hits = out.data["hits"].as_array().unwrap();
    assert!(
        !hits.is_empty() && hits.iter().all(|h| h.get("face").is_some() && h.get("triangle").is_none()),
        "{}",
        out.data
    );
    // patch.create takes the selected faces, and their region.
    let o = s.execute("patch.create", &json!({ "name": "picked" })).unwrap();
    assert_eq!(o.data["faces"], json!(3));
    assert_eq!(o.data["region"], "air");
    let from: Vec<&str> = o.data["from"].as_array().unwrap().iter().map(|f| f["patch"].as_str().unwrap()).collect();
    assert_eq!(from, ["ground", "sky", "walls"]);
    // They are in the patch now: out of the selection.
    assert!(s.selection().is_empty());
    s.execute("select.set", &json!({ "items": [{ "region": "air", "face": 3 }] })).unwrap();
    assert!(s.execute("patch.create", &json!({ "name": "again", "from": ["sky"] })).is_err());
    s.execute("edit.undo", &json!({})).unwrap();
    // Given as labels, selected faces in the patch leave the selection too.
    s.execute("select.set", &json!({ "items": [{ "region": "air", "face": 3 }] })).unwrap();
    s.execute("patch.create", &json!({ "name": "given", "region": "air", "faces": [3] })).unwrap();
    assert!(s.selection().is_empty());
    s.execute("edit.undo", &json!({})).unwrap();
    // A mesh read again drops the faces picked on it.
    let mut reload = look.clone();
    reload["reload"] = json!(true);
    s.execute("select.pick", &reload).unwrap();
    assert!(s.selection().is_empty());
    // Nothing picked and no faces given: says so.
    s.execute("select.clear", &json!({})).unwrap();
    let e = s.execute("patch.create", &json!({ "name": "x", "region": "air" })).unwrap_err().to_string();
    assert!(e.contains("select faces"), "{e}");
}

#[test]
fn a_brush_selects_the_faces_seen_under_its_stroke() {
    let mut s = scene_session();
    // From above, a dab in the middle: the sky's face (faces by default); through it, the ground
    // under it too.
    let mut dab = json!({ "view": "top", "width": 100, "height": 100, "stroke": [[50, 50]], "radius": 3 });
    let out = s.execute("select.brush", &dab).unwrap();
    assert_eq!(out.data["items"], json!([{ "region": "air", "face": 1 }]));
    assert_eq!(out.message, "1 face in the stroke; 1 selected");
    dab["through"] = json!(true);
    dab["mode"] = json!("add");
    s.execute("select.brush", &dab).unwrap();
    assert_eq!(s.selection().len(), 2);
    // Patches, not faces; a stroke over the background only, with replace, clears.
    let patches = json!({ "view": "top", "width": 100, "height": 100, "stroke": [[50, 50], [60, 60]], "faces": false });
    let out = s.execute("select.brush", &patches).unwrap();
    assert_eq!(out.data["items"], json!([{ "region": "air", "patch": "sky" }]));
    let off = json!({ "view": "top", "width": 100, "height": 100, "stroke": [[1, 1], [1, 3]], "radius": 1 });
    assert_eq!(s.execute("select.brush", &off).unwrap().data["in"], 0);
    assert!(s.selection().is_empty());
    for (p, says) in [
        (json!({}), "`stroke`"),
        (json!({ "stroke": [] }), "1 to 4096 points"),
        (json!({ "stroke": [[0, 0, 0]] }), "1 to 4096 points"),
        (json!({ "stroke": [[0, "a"]] }), "1 to 4096 points"),
        (json!({ "stroke": vec![[0, 0]; 4097] }), "1 to 4096 points"),
        (json!({ "stroke": [[0, 0]], "radius": -1 }), "`radius` is a number of pixels"),
        (json!({ "stroke": [[0, 0]], "radius": 1e9 }), "`radius` is a number of pixels"),
        (json!({ "stroke": [[0, 0]], "radius": "big" }), "`radius` is a number"),
        (json!({ "stroke": [[0, 0]], "rect": [0, 0, 1, 1] }), "rect"),
    ] {
        let e = s.execute("select.brush", &p).unwrap_err().to_string();
        assert!(e.contains(says), "{p}: {e}");
    }
}

#[test]
fn a_rectangle_selects_what_is_seen_in_it_or_everything_through_it() {
    let mut s = scene_session();
    let all = json!({ "view": "top", "width": 100, "height": 100, "rect": [0, 0, 100, 100] });
    // Seen from above: the sky; the walls and the ground are under it.
    let out = s.execute("select.rect", &all).unwrap();
    let patches: Vec<&str> =
        out.data["items"].as_array().unwrap().iter().map(|i| i["patch"].as_str().unwrap()).collect();
    assert_eq!(patches, ["sky"]);
    assert_eq!(out.message, "1 item in the rectangle; 1 selected");
    // Through it: all three.
    let mut through = all.clone();
    through["through"] = json!(true);
    through["mode"] = json!("add");
    let out = s.execute("select.rect", &through).unwrap();
    assert_eq!(out.data["in"], 3);
    assert_eq!(s.selection().len(), 3);
    // Faces: the sky's in the middle, both faces under it through it; added, then taken off.
    let mut mid = json!({ "view": "top", "width": 100, "height": 100, "rect": [45, 45, 55, 55], "faces": true });
    s.execute("select.clear", &json!({})).unwrap();
    s.execute("select.rect", &mid).unwrap();
    assert_eq!(s.selection(), [Sel::Face { region: "air".into(), face: 1 }]);
    mid["through"] = json!(true);
    mid["mode"] = json!("add");
    let out = s.execute("select.rect", &mid).unwrap();
    assert_eq!(out.data["items"], json!([{ "region": "air", "face": 0 }, { "region": "air", "face": 1 }]));
    assert_eq!(s.selection().len(), 2);
    mid["through"] = json!(false);
    mid["mode"] = json!("remove");
    let out = s.execute("select.rect", &mid).unwrap();
    assert_eq!(out.message, "1 face in the rectangle, 1 taken off; 1 selected");
    assert_eq!(s.selection(), [Sel::Face { region: "air".into(), face: 0 }]);
    // `none` only counts; an empty rectangle with replace clears.
    mid["mode"] = json!("none");
    assert_eq!(s.execute("select.rect", &mid).unwrap().data["in"], 1);
    assert_eq!(s.selection().len(), 1);
    let empty = json!({ "view": "top", "width": 100, "height": 100, "rect": [0, 0, 3, 3] });
    assert_eq!(s.execute("select.rect", &empty).unwrap().data["in"], 0);
    assert!(s.selection().is_empty());
    // A surface has regions to give, and no faces.
    let surface =
        json!({ "view": "top", "width": 100, "height": 100, "rect": [45, 45, 55, 55], "surfaces": ["box.stl"] });
    let out = s.execute("select.rect", &surface).unwrap();
    assert_eq!(out.data["items"], json!([{ "surface": "constant/triSurface/box.stl", "solid": "box" }]));
    let mut faces = surface.clone();
    faces["faces"] = json!(true);
    assert_eq!(s.execute("select.rect", &faces).unwrap().data["in"], 0);
    // Picking faces, a surface in front doesn't hide the mesh (as a click passes over it): the
    // box made twice the size covers the cube from above.
    s.execute("geometry.scale", &json!({ "file": "box.stl", "factor": 2 })).unwrap();
    faces["regions"] = json!(["air"]);
    faces.as_object_mut().unwrap().remove("view");
    faces["camera"] = json!({ "target": [0.5, 0.5, 0.5], "distance": 10, "azimuth": 0, "elevation": 90 });
    let mut patches = faces.clone();
    patches["faces"] = json!(false);
    let out = s.execute("select.rect", &patches).unwrap();
    assert_eq!(out.data["items"], json!([{ "surface": "constant/triSurface/box.stl", "solid": "box" }]));
    let out = s.execute("select.rect", &faces).unwrap();
    assert_eq!(out.data["items"], json!([{ "region": "air", "face": 1 }]));
    s.execute("edit.undo", &json!({})).unwrap();

    // The camera as scene.snapshot returns it places the view exactly.
    let shot = s.execute("scene.snapshot", &json!({ "view": "top", "width": 100, "height": 100, "zoom": 3 })).unwrap();
    let cam = shot.data["camera"].clone();
    let mut given = json!({ "camera": cam, "width": 100, "height": 100, "rect": [0, 0, 100, 100], "faces": true });
    // Zoomed in on the sky, nothing else is seen.
    assert_eq!(s.execute("select.rect", &given).unwrap().data["items"], json!([{ "region": "air", "face": 1 }]));
    given["camera"].as_object_mut().unwrap().remove("fov");
    assert!(s.execute("select.rect", &given).is_ok());
    let pick = json!({ "camera": shot.data["camera"], "width": 100, "height": 100, "pixel": [50, 50] });
    assert_eq!(s.execute("select.pick", &pick).unwrap().data["picked"]["patch"], "sky");
    for (p, says) in [
        (json!({}), "`rect`"),
        (json!({ "rect": [0, 0, 1] }), "four finite numbers"),
        (json!({ "rect": [0, 0, 1, "a"] }), "four finite numbers"),
        (json!({ "rect": [0, 0, 1, 1], "mode": "toggle" }), "`mode` is replace, add, remove, none"),
        (json!({ "rect": [0, 0, 1, 1], "camera": cam, "view": "top" }), "`view` is not given with it"),
        (json!({ "rect": [0, 0, 1, 1], "camera": { "target": [0, 0, 0] } }), "`camera` is"),
        (
            json!({ "rect": [0, 0, 1, 1], "camera": { "target": [0, 0, 0], "distance": 0, "azimuth": 0, "elevation": 0 } }),
            "`camera` is",
        ),
        (
            json!({ "rect": [0, 0, 1, 1], "camera": { "target": [0, 0, 0], "distance": 1, "azimuth": 0, "elevation": 95 } }),
            "`camera` is",
        ),
        (
            json!({ "rect": [0, 0, 1, 1], "camera": { "target": [0, 0], "distance": 1, "azimuth": 0, "elevation": 0 } }),
            "camera.target",
        ),
        (
            json!({ "rect": [0, 0, 1, 1], "camera": { "target": [0, 0, 0], "distance": 1, "azimuth": 0, "elevation": 0, "up": 1 } }),
            "`camera` is",
        ),
    ] {
        let e = s.execute("select.rect", &p).unwrap_err().to_string();
        assert!(e.contains(says), "{p}: {e}");
    }
}

#[test]
fn layers_are_shown_as_surfaces_wireframes_points_or_hidden() {
    let mut s = scene_session();
    let top = json!({ "view": "top", "width": 100, "height": 100, "pixel": [50, 50] });
    // The sky hidden: a click picks the ground under it, and nothing lists the sky.
    let mut p = top.clone();
    p["display"] = json!([{ "region": "air", "patch": "sky", "mode": "hidden" }]);
    let out = s.execute("select.pick", &p).unwrap();
    assert_eq!(out.data["picked"]["patch"], "ground");
    assert_eq!(out.data["hits"].as_array().unwrap().len(), 1);
    // A wireframe or a transparent sky is still picked, nearest first.
    for d in [json!({ "mode": "wireframe" }), json!({ "opacity": 0.3 }), json!({ "mode": "points", "opacity": 0 })] {
        let mut e = json!({ "region": "air", "patch": "sky" });
        e.as_object_mut().unwrap().extend(d.as_object().unwrap().clone());
        p["display"] = json!([e]);
        assert_eq!(s.execute("select.pick", &p).unwrap().data["picked"]["patch"], "sky", "{e}");
    }
    // Later entries win, field by field: the region hidden, then its ground shown again.
    p["display"] = json!([
        { "region": "air", "mode": "hidden", "opacity": 0.5 },
        { "region": "air", "patch": "ground", "mode": "surface" }
    ]);
    let out = s.execute("select.pick", &p).unwrap();
    assert_eq!(out.data["picked"]["patch"], "ground");
    // A rectangle sees through what isn't an opaque surface, and never what is hidden.
    let rect = |d: Value| json!({ "view": "top", "width": 100, "height": 100, "rect": [45, 45, 55, 55], "mode": "none", "display": d });
    let items = |s: &mut Session, d: Value| -> Vec<String> {
        let out = s.execute("select.rect", &rect(d)).unwrap();
        out.data["items"].as_array().unwrap().iter().map(|i| i["patch"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(items(&mut s, json!([])), ["sky"]);
    assert_eq!(items(&mut s, json!([{ "region": "air", "patch": "sky", "mode": "wireframe" }])), ["ground", "sky"]);
    assert_eq!(items(&mut s, json!([{ "region": "air", "patch": "sky", "mode": "hidden" }])), ["ground"]);
    // The snapshot draws them so: the sky hidden shows the ground in the middle.
    let shot = |s: &mut Session, d: Value| {
        let out =
            s.execute("scene.snapshot", &json!({ "view": "top", "width": 40, "height": 40, "display": d })).unwrap();
        out.data["png"].as_str().unwrap().to_string()
    };
    let plain = shot(&mut s, json!([]));
    let hidden = shot(&mut s, json!([{ "region": "air", "patch": "sky", "mode": "hidden" }]));
    let wire = shot(&mut s, json!([{ "region": "air", "mode": "wireframe" }]));
    assert!(plain != hidden && plain != wire && hidden != wire);
    // A surface and its region.
    let both =
        json!([{ "surface": "box.stl", "mode": "points" }, { "surface": "box.stl", "solid": "box", "opacity": 0.5 }]);
    let out = s
        .execute("scene.snapshot", &json!({ "surfaces": ["box.stl"], "width": 8, "height": 8, "display": both }))
        .unwrap();
    assert!(out.data["png"].is_string());
    // What doesn't exist, or isn't one, is refused.
    for (d, says) in [
        (json!({ "region": "water", "mode": "hidden" }), "no region `water`"),
        (json!({ "region": "air", "patch": "roof", "mode": "hidden" }), "no patch `roof`"),
        (json!({ "region": "air", "group": "buildings", "mode": "hidden" }), "no patch in group `buildings`"),
        (json!({ "surface": "none.stl", "mode": "hidden" }), "there is no surface"),
        (json!({ "surface": "box.stl", "solid": "lid", "mode": "hidden" }), "has no region `lid`"),
        (json!({ "region": "air", "mode": "solid" }), "a `display` entry is"),
        (json!({ "region": "air", "opacity": 2 }), "a `display` entry is"),
        (json!({ "region": "air" }), "a `display` entry is"),
        (json!({ "region": "air", "surface": "box.stl", "mode": "hidden" }), "a `display` entry is"),
        (json!({ "region": "air", "colour": "red", "mode": "hidden" }), "a `display` entry is"),
    ] {
        let e = s.execute("scene.snapshot", &json!({ "display": [d] })).unwrap_err().to_string();
        assert!(e.contains(says), "{d}: {e}");
    }
    let e = s.execute("scene.snapshot", &json!({ "display": { "region": "air" } })).unwrap_err().to_string();
    assert!(e.contains("`display` is a list"), "{e}");
}

#[test]
fn a_patch_group_is_shown_as_one_layer() {
    let mut fs = fs();
    cube_mesh(&mut fs, "constant/air/polyMesh");
    let h = "FoamFile\n{\n    version 2.0;\n    format ascii;\n    class polyBoundaryMesh;\n}\n";
    let patch = |n: &str, g: &str, count: u32, start: u32| {
        format!(
            "    {n}\n    {{\n        type wall;\n        inGroups List<word> 1({g});\n        nFaces {count};\n        startFace {start};\n    }}\n"
        )
    };
    fs.insert(
        "constant/air/polyMesh/boundary",
        format!(
            "{h}3\n(\n{}{}{})\n",
            patch("ground", "floor", 1, 0),
            patch("sky", "lid", 1, 1),
            patch("walls", "lid", 4, 2)
        ),
    );
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(fs), "mem", OpenOptions::default(), false).unwrap();
    let p = json!({ "view": "top", "width": 100, "height": 100, "pixel": [50, 50], "display": [{ "region": "air", "group": "lid", "mode": "hidden" }] });
    assert_eq!(s.execute("select.pick", &p).unwrap().data["picked"]["patch"], "ground");
}

#[test]
fn picked_faces_make_a_patch_of_one_region() {
    let mut fs = fs();
    fs.insert("system/controlDict", control().replace("    fluid (air);\n", "    fluid (air);\n    solid (wall);\n"));
    cube_mesh(&mut fs, "constant/air/polyMesh");
    cube_mesh(&mut fs, "constant/wall/polyMesh");
    // The wall's one patch is `empty`: faces picked off it are pointed out.
    let b =
        String::from_utf8(umcf_core::CaseFs::read(&fs, "constant/wall/polyMesh/boundary", 1 << 20).unwrap().unwrap())
            .unwrap();
    fs.insert("constant/wall/polyMesh/boundary", b.replace("type patch;", "type empty;"));
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(fs), "mem", OpenOptions::default(), false).unwrap();
    s.execute("select.set", &json!({ "items": [{ "region": "air", "face": 0 }, { "region": "wall", "face": 1 }] }))
        .unwrap();
    let e = s.execute("patch.create", &json!({ "name": "x" })).unwrap_err().to_string();
    assert!(e.contains("one region"), "{e}");
    let e = s.execute("patch.create", &json!({ "name": "x", "region": "air" })).unwrap_err().to_string();
    assert!(e.contains("1 of the picked faces are in other regions"), "{e}");
    s.execute("select.set", &json!({ "items": [{ "region": "wall", "face": 1 }] })).unwrap();
    let e = s.execute("patch.create", &json!({ "name": "x", "region": "air" })).unwrap_err().to_string();
    assert!(e.contains("none of the picked faces is in region `air`"), "{e}");
    let o = s.execute("patch.create", &json!({ "name": "x" })).unwrap();
    assert_eq!(o.data["region"], "wall");
    assert!(codes(&o).contains(&"patch.constraint".to_string()), "{:?}", codes(&o));
}

#[test]
fn geometry_trees_from_a_table_a_file_or_a_list() {
    let table = "x\ty\tz\tCD\tCH\n260\t260\t2.5\t5.5\t5.5\n330\t330\t2.5\t5.5\t5.5\n";
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(fs().with("constant/triSurface/trees.txt", table)), "mem", OpenOptions::default(), false).unwrap();
    let out = s.execute("geometry.trees", &json!({ "table": "constant/triSurface/trees.txt" })).unwrap();
    assert!(out.message.starts_with("constant/triSurface/trees.stl: 2 trees as crowns (trees)"), "{}", out.message);
    // Closed, outward and without empty triangles: only the summary.
    assert_eq!(codes(&out), ["surface.summary"]);
    assert_eq!(out.data["surface"]["triangles"], 88);
    assert_eq!(s.case().unwrap().changed(), ["constant/triSurface/trees.stl"]);
    let e = s.execute("geometry.trees", &json!({ "table": "constant/triSurface/trees.txt" })).unwrap_err();
    assert!(e.to_string().contains("already there"), "{e}");
    // Undone, it is gone.
    s.execute("edit.undo", &Value::Null).unwrap();
    assert!(s.case().unwrap().changed().is_empty());

    // A list, its own name and region.
    let out = s
        .execute(
            "geometry.trees",
            &json!({ "trees": [{ "x": 1, "y": 2, "z": 0, "diameter": 4, "height": 6 }], "table": null, "name": "oaks.stl", "solid": "oaks" }),
        )
        .unwrap();
    assert_eq!(out.data["surface"]["triangles"], 44);
    assert_eq!(out.data["solid"], "oaks");

    // A file outside the case.
    let dir = std::env::temp_dir().join(format!("umcf-engine-{}-trees", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("trees.txt");
    std::fs::write(&path, table).unwrap();
    let out = s.execute("geometry.trees", &json!({ "path": path.to_str().unwrap(), "name": "more.stl" })).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(out.data["trees"], 2);
    // Binary: no region name, and none claimed.
    let out = s
        .execute(
            "geometry.trees",
            &json!({ "trees": [{ "x": 1, "y": 2, "z": 0, "diameter": 4, "height": 6 }], "name": "bin.stlb" }),
        )
        .unwrap();
    assert_eq!(out.data["solid"], Value::Null);
    assert!(out.message.contains("binary: no region name"), "{}", out.message);

    for (p, says) in [
        (json!({}), "one way"),
        (json!({ "table": "a", "trees": [] }), "one way"),
        (json!({ "trees": [] }), "no trees"),
        (json!({ "trees": [{ "x": 1, "y": 2, "z": 0, "diameter": 0, "height": 6 }] }), "positive"),
        (json!({ "trees": [{ "x": 1e39, "y": 2, "z": 0, "diameter": 4, "height": 6 }] }), "beyond"),
        (
            json!({ "trees": [{ "x": 1, "y": 2, "z": 0, "diameter": 4, "height": 6 }], "name": "b.stlb", "solid": "oaks" }),
            "no region names",
        ),
        (
            json!({ "trees": [{ "x": 1, "y": 2, "z": 0, "diameter": 4, "height": 6 }], "solid": "Bäume" }),
            "printable ASCII only",
        ),
        (
            json!({ "trees": [{ "x": 1, "y": 2, "z": 0, "diameter": 4, "height": 6 }], "solid": "ä".repeat(100_000) }),
            "at most 255 characters",
        ),
        (json!({ "trees": [{ "x": 1, "y": 2, "diameter": 4, "height": 6 }] }), "`z` is a number"),
        (json!({ "table": "constant/triSurface/none.txt" }), "no such file"),
        (
            json!({ "trees": [{ "x": 1, "y": 2, "z": 0, "diameter": 4, "height": 6 }], "name": "../x.stl" }),
            "not a surface",
        ),
    ] {
        let e = s.execute("geometry.trees", &p).unwrap_err();
        assert!(e.to_string().contains(says), "{p}: {e}");
    }
}

#[test]
fn workflow_show_and_import() {
    let mut s = session();
    // No description yet: as the case's scripts and meshes have it.
    let out = s.execute("workflow.show", &Value::Null).unwrap();
    assert_eq!(out.data["source"], "scripts");
    assert!(out.message.starts_with("no system/umcfWorkflow: as the scripts and meshes have it"), "{}", out.message);
    let regions = out.data["description"]["regions"].as_array().unwrap().clone();
    assert!(regions.iter().any(|r| r["name"] == "air" && r["kind"] == "fluid"), "{regions:?}");

    let out = s.execute("workflow.import", &Value::Null).unwrap();
    assert!(out.message.starts_with("system/umcfWorkflow: written from the case"), "{}", out.message);
    assert_eq!(s.case().unwrap().changed(), ["system/umcfWorkflow"]);
    let out = s.execute("workflow.show", &Value::Null).unwrap();
    assert_eq!(out.data["source"], "file");
    assert_eq!(out.data["problems"], json!([]));
    assert_eq!(out.data["description"]["regions"].as_array().unwrap().len(), regions.len());

    let e = s.execute("workflow.import", &Value::Null).unwrap_err();
    assert!(e.to_string().contains("pass \"replace\": true"), "{e}");
    let out = s.execute("workflow.import", &json!({ "replace": true })).unwrap();
    assert!(out.message.contains("over the one there: its comments and hand edits are gone"), "{}", out.message);
    // Undone twice, the case has none again.
    s.execute("edit.undo", &Value::Null).unwrap();
    s.execute("edit.undo", &Value::Null).unwrap();
    assert!(s.case().unwrap().changed().is_empty());
    assert_eq!(s.execute("workflow.show", &Value::Null).unwrap().data["source"], "scripts");

    s.execute("workflow.import", &Value::Null).unwrap();
    s.execute("case.save", &Value::Null).unwrap();
    assert!(text(&s, "system/umcfWorkflow").contains("object      umcfWorkflow;"));
    assert!(s.execute("workflow.import", &json!({ "replace": "yes" })).is_err());
}

/// The three edit commands through the session: each change, its history and journal, saving, and the refusals.
#[test]
fn the_description_is_edited_entry_by_entry() {
    let mut s = session();
    // Without a description: refused, saying how to get one.
    let e = s.execute("workflow.region", &json!({ "region": "roofs", "kind": "solid" })).unwrap_err();
    assert!(e.to_string().contains("workflow.import"), "{e}");
    s.execute("workflow.import", &Value::Null).unwrap();
    let region = |s: &mut Session, name: &str| -> Value {
        let out = s.execute("workflow.show", &Value::Null).unwrap();
        assert_eq!(out.data["problems"], json!([]));
        out.data["description"]["regions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == name)
            .cloned()
            .unwrap_or(Value::Null)
    };
    // A region, a material, a patch with a role and a partner, then renamed.
    let out = s.execute("workflow.region", &json!({ "region": "roofs", "kind": "solid" })).unwrap();
    assert_eq!(out.message, "system/umcfWorkflow: region roofs added, solid");
    assert_eq!(region(&mut s, "roofs")["kind"], "solid");
    s.execute("workflow.material", &json!({ "region": "roofs", "material": "tiles", "model": "Hamstad5Brick" }))
        .unwrap();
    assert_eq!(region(&mut s, "roofs")["materials"], json!([{ "name": "tiles", "model": "Hamstad5Brick" }]));
    let out = s
        .execute(
            "workflow.patch",
            &json!({ "region": "roofs", "patch": "top", "role": "coupled", "partner": { "region": "air", "patch": "roofs" } }),
        )
        .unwrap();
    assert_eq!(out.message, "system/umcfWorkflow: patch top of region roofs added");
    let out = s.execute("workflow.patch", &json!({ "region": "roofs", "patch": "top", "name": "outside" })).unwrap();
    assert_eq!(out.message, "system/umcfWorkflow: patch top of region roofs is now outside");
    assert_eq!(
        region(&mut s, "roofs")["patches"],
        json!([{ "name": "outside", "role": "coupled", "partner": { "region": "air", "patch": "roofs" }, "from": [], "type": null, "viewFactors": null }])
    );
    s.execute("workflow.patch", &json!({ "region": "roofs", "patch": "outside", "role": null, "partner": null }))
        .unwrap();
    assert_eq!(
        region(&mut s, "roofs")["patches"],
        json!([{ "name": "outside", "role": null, "partner": null, "from": [], "type": null, "viewFactors": null }])
    );
    s.execute("workflow.material", &json!({ "region": "roofs", "material": "tiles", "remove": true })).unwrap();
    assert_eq!(region(&mut s, "roofs")["materials"], json!([]));
    // Each is one edit in the history and the journal.
    s.execute("edit.undo", &Value::Null).unwrap();
    assert_eq!(region(&mut s, "roofs")["materials"].as_array().map(Vec::len), Some(1));
    let out = s.execute("workflow.region", &json!({ "region": "roofs", "remove": true })).unwrap();
    assert!(out.message.starts_with("system/umcfWorkflow: region roofs taken out"), "{}", out.message);
    assert_eq!(region(&mut s, "roofs"), Value::Null);
    let journaled: Vec<&str> =
        s.journal().iter().filter_map(|j| j["command"].as_str()).filter(|c| c.starts_with("workflow.")).collect();
    assert!(journaled.contains(&"workflow.patch") && journaled.contains(&"workflow.material"), "{journaled:?}");
    // Saved, the file reads back the same.
    s.execute("case.save", &Value::Null).unwrap();
    assert!(!text(&s, "system/umcfWorkflow").contains("roofs"));
    // Wrong parameters: refused, nothing changed.
    let before = text(&s, "system/umcfWorkflow");
    for (id, p, says) in [
        ("workflow.region", json!({ "region": "x" }), "give kind"),
        ("workflow.region", json!({ "region": "x", "kind": "solid", "remove": true }), "give kind"),
        ("workflow.region", json!({ "region": "x", "kind": "rock" }), "fluid, solid or vegetation"),
        ("workflow.region", json!({ "region": "a b", "kind": "solid" }), "not a plain OpenFOAM name"),
        ("workflow.patch", json!({ "region": "air", "patch": "west" }), "nothing to change"),
        ("workflow.patch", json!({ "region": "air", "patch": "west", "role": "door" }), "role is one of"),
        ("workflow.patch", json!({ "region": "air", "patch": "west", "partner": "street" }), "partner is"),
        ("workflow.material", json!({ "region": "air", "material": "brick" }), "not a solid"),
        ("workflow.material", json!({ "region": "street", "material": "brick", "model": 3 }), "model is a name"),
    ] {
        let e = s.execute(id, &p).unwrap_err();
        assert!(e.to_string().contains(says), "{id} {p}: {e}");
    }
    assert_eq!(text(&s, "system/umcfWorkflow"), before);
    assert!(s.case().unwrap().changed().is_empty());
}

/// The scripts written from the description: refused without one or with problems in it,
/// previewed, written new, refused over different ones without `replace`, saved, undone.
#[test]
fn the_scripts_are_written_from_the_description() {
    let mut s = session();
    let e = s.execute("workflow.scripts", &Value::Null).unwrap_err();
    assert!(e.to_string().contains("workflow.import"), "{e}");
    // Nor previewed from the import a show makes up.
    let out = s.execute("workflow.show", &json!({ "scripts": true })).unwrap();
    assert!(
        out.data["scripts"].is_null()
            && out.data["scriptsError"].as_str().is_some_and(|m| m.contains("workflow.import"))
    );
    s.execute("workflow.import", &Value::Null).unwrap();
    // Shown with the description, they change nothing and leave no step in the history.
    let undo = s.can_undo();
    let out = s.execute("workflow.show", &json!({ "scripts": true })).unwrap();
    let names: Vec<&str> = out.data["scripts"].as_array().unwrap().iter().filter_map(|x| x["file"].as_str()).collect();
    assert_eq!(names, ["Allprepare", "Allrun", "Allclean"]);
    assert_eq!(s.case().unwrap().put_paths().count(), 0);
    assert_eq!(s.can_undo(), undo);
    assert!(s.execute("workflow.scripts", &json!({ "preview": true })).is_err(), "no preview here");
    // None there yet: written.
    let out = s.execute("workflow.scripts", &Value::Null).unwrap();
    assert!(
        out.message.starts_with("Allprepare, Allrun, Allclean: written from system/umcfWorkflow"),
        "{}",
        out.message
    );
    let allrun = out.data["scripts"][1]["text"].as_str().unwrap().to_string();
    assert!(allrun.starts_with("#!"), "{allrun}");
    // As written: nothing to do.
    let out = s.execute("workflow.scripts", &Value::Null).unwrap();
    assert!(out.message.contains("nothing to write"), "{}", out.message);
    s.execute("case.save", &Value::Null).unwrap();
    assert_eq!(text(&s, "Allrun"), allrun);
    // The case reads the scripts as written: its workflow is theirs.
    assert!(s.case().unwrap().scripts.iter().any(|x| x.path == "Allrun" && !x.steps.is_empty()));
    // The description changes: the scripts there differ, and are written over only on request.
    s.execute("workflow.region", &json!({ "region": "roofs", "kind": "solid" })).unwrap();
    let e = s.execute("workflow.scripts", &Value::Null).unwrap_err();
    assert!(e.to_string().contains("pass \"replace\": true"), "{e}");
    let out = s.execute("workflow.scripts", &json!({ "replace": true })).unwrap();
    assert!(!out.data["changed"].as_array().unwrap().is_empty());
    assert!(out.data["scripts"][1]["text"].as_str().unwrap().contains("roofs"));
    s.execute("edit.undo", &Value::Null).unwrap();
    assert!(s.execute("workflow.show", &json!({ "scripts": true })).unwrap().data["scripts"].is_array());
    // A description with a problem: refused.
    s.execute("dict.set", &json!({ "file": "system/umcfWorkflow", "path": ["colour"], "value": "blue" })).unwrap();
    let e = s.execute("workflow.scripts", &json!({ "replace": true })).unwrap_err();
    assert!(e.to_string().contains("1 problem (colour: is not a key of the description)"), "{e}");
    let out = s.execute("workflow.show", &json!({ "scripts": true })).unwrap();
    assert!(out.data["scripts"].is_null() && out.data["scriptsError"].as_str().is_some_and(|m| m.contains("problems")));
}

#[test]
fn workflow_show_says_a_directory_there_is_unreadable() {
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(fs().with("system/umcfWorkflow/x", "a")), "mem", OpenOptions::default(), false).unwrap();
    let out = s.execute("workflow.show", &Value::Null).unwrap();
    assert_eq!(out.data["source"], "unreadable");
    let e = s.execute("workflow.import", &json!({ "replace": true })).unwrap_err();
    assert!(e.to_string().contains("doesn't load"), "{e}");
}

#[test]
fn workflow_show_says_when_the_file_is_there_but_unreadable() {
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(fs().with("system/umcfWorkflow", "not { a dictionary")), "mem", OpenOptions::default(), false)
        .unwrap();
    let out = s.execute("workflow.show", &Value::Null).unwrap();
    assert_eq!(out.data["source"], "unreadable");
    assert!(out.message.contains("doesn't load (not a dictionary"), "{}", out.message);
    for p in [Value::Null, json!({ "replace": true })] {
        let e = s.execute("workflow.import", &p).unwrap_err();
        assert!(e.to_string().contains("mend or remove it first"), "{e}");
    }
}

#[test]
fn workflow_show_after_an_undo_past_a_save() {
    let mut s = session();
    s.execute("workflow.import", &Value::Null).unwrap();
    s.execute("case.save", &Value::Null).unwrap();
    s.execute("edit.undo", &Value::Null).unwrap();
    // The saved file is still on disk, a good dictionary the open case doesn't hold.
    let out = s.execute("workflow.show", &Value::Null).unwrap();
    assert_eq!(out.data["source"], "disk");
    assert!(out.message.contains("written or undone since the case was opened"), "{}", out.message);
    let e = s.execute("workflow.import", &json!({ "replace": true })).unwrap_err();
    assert!(e.to_string().contains("edit.redo or open the case again first"), "{e}");
}

#[test]
fn workflow_show_counts_a_description_over_the_dictionary_limit_as_unreadable() {
    // A good description, too large for the limit the case was opened with: it didn't load,
    // and a reread with a larger limit mustn't call it a file the open case could hold.
    let big = format!(
        "FoamFile\n{{\n    version 2.0;\n    format ascii;\n    class dictionary;\n    object umcfWorkflow;\n}}\n// {}\nregions {{ }}\n",
        "x".repeat(4096)
    );
    let mut s = Session::with_backup(".umcfgui/backup/test");
    let options = OpenOptions { dict_bytes: 2048, ..OpenOptions::default() };
    s.open(Box::new(fs().with("system/umcfWorkflow", big)), "mem", options, false).unwrap();
    let out = s.execute("workflow.show", &Value::Null).unwrap();
    assert_eq!(out.data["source"], "unreadable");
}

/// A case's files, counting how often each mesh's `points` and each surface is read.
struct CountingFs {
    inner: MemFs,
    reads: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, usize>>>,
}

impl umcf_core::CaseFs for CountingFs {
    fn size(&self, rel: &str) -> Option<u64> {
        self.inner.size(rel)
    }
    fn read(&self, rel: &str, limit: u64) -> Result<Option<Vec<u8>>, umcf_core::FsError> {
        if rel.ends_with("/points") || rel.ends_with(".stl") {
            *self.reads.lock().unwrap().entry(rel.to_string()).or_default() += 1;
        }
        self.inner.read(rel, limit)
    }
    fn is_file(&self, rel: &str) -> bool {
        self.inner.is_file(rel)
    }
    fn is_dir(&self, rel: &str) -> bool {
        self.inner.is_dir(rel)
    }
    fn list(&self, rel: &str) -> Result<Vec<String>, umcf_core::FsError> {
        self.inner.list(rel)
    }
}

impl umcf_core::CaseWrite for CountingFs {
    fn write(&mut self, rel: &str, bytes: &[u8]) -> Result<(), umcf_core::FsError> {
        self.inner.write(rel, bytes)
    }
}

/// Two regions, air and ground, each a unit cube, ground one metre lower.
fn two_region_fs() -> MemFs {
    let mut fs = fs();
    fs.insert("system/controlDict", control().replace("fluid (air);", "fluid (air);\n    solid (ground);"));
    cube_mesh(&mut fs, "constant/air/polyMesh");
    cube_mesh(&mut fs, "constant/ground/polyMesh");
    let ground = umcf_core::CaseFs::read(&fs, "constant/ground/polyMesh/points", 1 << 20).unwrap().unwrap();
    let lowered = String::from_utf8(ground).unwrap().replace(" 0)\n", " -1)\n").replace(" 1)\n", " 0)\n");
    fs.insert("constant/ground/polyMesh/points", lowered);
    fs
}

/// A session of `fs`, and the reads of each mesh's points.
type Reads = std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, usize>>>;

fn counting_session(fs: MemFs) -> (Session, Reads) {
    let reads: Reads = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(CountingFs { inner: fs, reads: reads.clone() }), "mem", OpenOptions::default(), false).unwrap();
    (s, reads)
}

fn two_region_session() -> (Session, Reads) {
    counting_session(two_region_fs())
}

/// Building the scene counts a step for each object read and each built, and expects the bytes
/// of the files it reads.
#[test]
fn the_scene_counts_its_progress() {
    let (mut s, _) = two_region_session();
    s.scene(&json!({})).unwrap();
    let now = s.canceller().progress().get();
    assert_eq!((now.done, now.total), (4, 4), "{now:?}");
    assert!(now.expected > 0, "{now:?}");
}

/// Showing fewer regions and then all again reads no mesh twice; `reload` reads them again.
#[test]
fn the_scene_reads_each_mesh_once() {
    let (mut s, reads) = two_region_session();
    let count = |r: &str| reads.lock().unwrap().get(&format!("constant/{r}/polyMesh/points")).copied().unwrap_or(0);
    let snap = |s: &mut Session, p: Value| s.execute("scene.snapshot", &p).unwrap().data["camera"].clone();
    let all = snap(&mut s, json!({ "width": 8, "height": 8 }));
    assert_eq!((count("air"), count("ground")), (1, 1));
    snap(&mut s, json!({ "regions": ["ground"], "width": 8, "height": 8 }));
    snap(&mut s, json!({ "regions": ["air"], "width": 8, "height": 8 }));
    // The same scene as the first time: the same objects at the same origin.
    assert_eq!(snap(&mut s, json!({ "width": 8, "height": 8 })), all);
    assert_eq!((count("air"), count("ground")), (1, 1));
    snap(&mut s, json!({ "regions": ["air"], "reload": true, "width": 8, "height": 8 }));
    assert_eq!((count("air"), count("ground")), (2, 1));
    // After a reload the other region is read again too when it is shown (its objects went).
    snap(&mut s, json!({ "width": 8, "height": 8 }));
    assert_eq!((count("air"), count("ground")), (2, 2));
}

/// Hidden objects are kept within the budget for them, the ones shown least recently dropped
/// first: a region dropped is read again when it is shown, one kept is not.
#[test]
fn hidden_regions_are_kept_within_the_budget() {
    let mut fs = two_region_fs();
    fs.insert("system/controlDict", control().replace("fluid (air);", "fluid (air);\n    solid (ground roofs);"));
    cube_mesh(&mut fs, "constant/roofs/polyMesh");
    let (mut s, reads) = counting_session(fs);
    let count = |r: &str| reads.lock().unwrap().get(&format!("constant/{r}/polyMesh/points")).copied().unwrap_or(0);
    let one = s.scene(&json!({ "regions": ["air"] })).unwrap().objects[0].bytes();
    assert!(one > 0);
    // Room for one hidden region.
    s.set_budget(Budget { read: u64::MAX, spare: one });
    s.scene(&json!({})).unwrap();
    assert_eq!((count("air"), count("ground"), count("roofs")), (1, 1, 1));
    // Ground, then roofs, are hidden: roofs, hidden last, is kept.
    s.scene(&json!({ "regions": ["air"] })).unwrap();
    s.scene(&json!({})).unwrap();
    assert_eq!((count("air"), count("ground"), count("roofs")), (1, 2, 1));
    // Roofs is hidden first, then ground: ground, hidden more recently, is kept, roofs goes.
    s.scene(&json!({ "regions": ["air", "ground"] })).unwrap();
    s.scene(&json!({ "regions": ["air"] })).unwrap();
    s.scene(&json!({})).unwrap();
    assert_eq!((count("air"), count("ground"), count("roofs")), (1, 2, 2));
    // No room: every hidden region goes.
    s.set_budget(Budget { read: u64::MAX, spare: 0 });
    s.scene(&json!({ "regions": ["air"] })).unwrap();
    s.scene(&json!({})).unwrap();
    assert_eq!((count("air"), count("ground"), count("roofs")), (1, 3, 3));
}

/// A read budget smaller than any read (the regions read one at a time: see the scheduler's
/// own tests) draws the same scene.
#[test]
fn a_small_read_budget_draws_the_same_scene() {
    let (mut s, _) = two_region_session();
    let all = s.execute("scene.snapshot", &json!({ "width": 8, "height": 8 })).unwrap().data["camera"].clone();
    let (mut t, _) = two_region_session();
    t.set_budget(Budget { read: 1, spare: 0 });
    let one = t.execute("scene.snapshot", &json!({ "width": 8, "height": 8 })).unwrap().data["camera"].clone();
    assert_eq!(one, all);
}

/// A patch renamed by a command is shown by its new name, also for a region shown before.
#[test]
fn a_spare_region_follows_a_renamed_patch() {
    let (mut s, _) = two_region_session();
    let names = |s: &mut Session, r: &str| -> Vec<String> {
        let scene = s.scene(&json!({ "regions": [r] })).unwrap();
        scene.objects.iter().flat_map(|o| o.classes.clone()).collect()
    };
    assert_eq!(names(&mut s, "air"), ["inlet"]);
    assert_eq!(names(&mut s, "ground"), ["inlet"]);
    s.execute("select.set", &json!({ "items": [{ "region": "air", "patch": "inlet" }] })).unwrap();
    s.execute("patch.set", &json!({ "name": "sides" })).unwrap();
    assert_eq!(names(&mut s, "air"), ["sides"]);
    assert_eq!(names(&mut s, "ground"), ["inlet"]);
}

/// A region in projected coordinates shown after one near the world's origin: the scene
/// moves its origin to what it shows, so the far mesh's points stay precise in single precision,
/// and the region kept from before moves with it.
#[test]
fn a_far_region_gets_an_origin_of_its_own() {
    let mut fs = two_region_fs();
    // Ground at (2 600 000, 1 200 000), as LV95 coordinates put it.
    let h = "FoamFile\n{\n    version 2.0;\n    format ascii;\n    class vectorField;\n}\n";
    let corners: String = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0), (0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)]
        .iter()
        .map(|(x, y, z)| format!("({} {} {z})\n", 2_600_000 + x, 1_200_000 + y))
        .collect();
    fs.insert("constant/ground/polyMesh/points", format!("{h}8\n(\n{corners})\n"));
    let (mut s, _) = counting_session(fs);
    assert!(s.scene(&json!({ "regions": ["air"] })).unwrap().origin.length() < 10.0);
    let scene = s.scene(&json!({ "regions": ["ground"] })).unwrap();
    assert!((scene.origin - umcf_geom::Vec3::new(2.6e6, 1.2e6, 0.0)).length() < 10.0, "{:?}", scene.origin);
    // Exact: the points are within a metre of the origin.
    let b = scene.bbox().unwrap();
    assert_eq!((b.min.x, b.max.x, b.min.y, b.max.y), (2.6e6, 2_600_001.0, 1.2e6, 1_200_001.0));
    // Both: air is where it was.
    let scene = s.scene(&json!({ "regions": ["air", "ground"] })).unwrap();
    let air = scene.objects.iter().find(|o| o.label() == "mesh air").unwrap().bbox(scene.origin).unwrap();
    assert!(air.min.x.abs() < 0.5 && (air.max.x - 1.0).abs() < 0.5, "{air:?}");
}

/// Shown, hidden while the origin is far away, and shown again: a region's points are as exact
/// as the first time. It is read again, never moved away and back in single precision.
#[test]
fn a_region_back_from_far_away_is_exact() {
    let mut fs = two_region_fs();
    let h = "FoamFile\n{\n    version 2.0;\n    format ascii;\n    class vectorField;\n}\n";
    let corners: String = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0), (0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)]
        .iter()
        .map(|(x, y, z)| format!("({} {} {z})\n", 2_600_000 + x, 1_200_000 + y))
        .collect();
    fs.insert("constant/ground/polyMesh/points", format!("{h}8\n(\n{corners})\n"));
    // Air's points a fraction of a millimetre from whole numbers: lost at 2.6e6 m in f32.
    let fine = umcf_core::CaseFs::read(&fs, "constant/air/polyMesh/points", 1 << 20).unwrap().unwrap();
    fs.insert("constant/air/polyMesh/points", String::from_utf8(fine).unwrap().replace("(1 ", "(1.0003 "));
    let (mut s, reads) = counting_session(fs);
    let air_points = |s: &mut Session| s.scene(&json!({ "regions": ["air"] })).unwrap().objects[0].points.clone();
    let first = air_points(&mut s);
    // Relative to the origin (the box's middle): 1.0003 is 0.50015 from it.
    assert!(first.iter().any(|p| p[0] == 0.50015_f32), "{first:?}");
    s.scene(&json!({ "regions": ["ground"] })).unwrap();
    assert_eq!(air_points(&mut s), first);
    assert_eq!(reads.lock().unwrap().get("constant/air/polyMesh/points"), Some(&2));
}

/// Undo and redo of a rename in a region that is hidden in between show the right names.
#[test]
fn undo_and_redo_reach_hidden_regions() {
    let (mut s, _) = two_region_session();
    let names = |s: &mut Session, r: &str| -> Vec<String> {
        s.scene(&json!({ "regions": [r] })).unwrap().objects.iter().flat_map(|o| o.classes.clone()).collect()
    };
    assert_eq!(names(&mut s, "air"), ["inlet"]);
    s.execute("select.set", &json!({ "items": [{ "region": "air", "patch": "inlet" }] })).unwrap();
    s.execute("patch.set", &json!({ "name": "sides" })).unwrap();
    assert_eq!(names(&mut s, "air"), ["sides"]);
    assert_eq!(names(&mut s, "ground"), ["inlet"]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(names(&mut s, "ground"), ["inlet"]);
    assert_eq!(names(&mut s, "air"), ["inlet"]);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(names(&mut s, "ground"), ["inlet"]);
    assert_eq!(names(&mut s, "air"), ["sides"]);
}

/// A surface shown, hidden and shown again is read once; a surface a command changed since is
/// read again from what the command put, not from disk.
#[test]
fn the_scene_reads_each_surface_once() {
    let mut fs = two_region_fs();
    fs.insert("constant/triSurface/box.stl", cube_stl(umcf_geom::stl::Format::Ascii, false));
    let (mut s, reads) = counting_session(fs);
    let count = || reads.lock().unwrap().get("constant/triSurface/box.stl").copied().unwrap_or(0);
    let surface = json!({ "surfaces": ["box.stl"] });
    s.scene(&surface).unwrap();
    s.scene(&json!({ "regions": ["air"] })).unwrap();
    let triangles = s.scene(&surface).unwrap().triangles();
    assert_eq!(count(), 1);
    // Scaled by a command: the scene shows the new surface (put, not yet saved).
    s.execute("geometry.scale", &json!({ "file": "box.stl", "factor": 2 })).unwrap();
    let scene = s.scene(&surface).unwrap();
    assert_eq!(scene.triangles(), triangles);
    let b = scene.bbox().unwrap();
    assert!((b.max.x - b.min.x - 2.0).abs() < 1e-6, "{b:?}");
}

/// A session can move to another thread (a job), and its cancel flag stops what it reads.
#[test]
fn a_cancelled_command_leaves_the_case_as_it_was() {
    fn send<T: Send>() {}
    send::<Session>();
    let mut s = Session::with_backup(".umcfgui/backup/test");
    let cancel = s.canceller();
    s.open(
        Box::new(umcf_core::Cancellable::new(two_region_fs(), cancel.clone())),
        "mem",
        OpenOptions::default(),
        false,
    )
    .unwrap();
    // The scene, cancelled before it is read: an error that says so, nothing cached.
    cancel.cancel();
    let e = s.scene(&json!({ "regions": ["air"] })).unwrap_err();
    assert!(matches!(e, Error::Cancelled { ref id } if id == "scene"), "{e}");
    // A command: cancelled, and the case is as it was.
    let before = s.case().cloned();
    let e = s.execute("scene.snapshot", &json!({ "regions": ["air"] })).unwrap_err();
    assert!(matches!(e, Error::Cancelled { .. }), "{e}");
    assert!(e.to_string().contains("as it was"), "{e}");
    assert_eq!(s.case().map(|c| c.regions.len()), before.map(|c| c.regions.len()));
    // Reset, it reads again.
    cancel.reset();
    assert!(s.scene(&json!({ "regions": ["air"] })).is_ok());
}

/// `case.open` cancelled keeps the case that was open.
#[test]
fn a_cancelled_open_keeps_the_open_case() {
    // A case of each OpenFOAM version.
    for example in [
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/of12/streetCanyon_CFD"),
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/of8/streetCanyon_CFD"),
    ] {
        let mut s = Session::with_backup(".umcfgui/backup/test");
        s.open(Box::new(two_region_fs()), "mem", OpenOptions::default(), false).unwrap();
        s.canceller().cancel();
        let e = s.execute("case.open", &json!({ "path": example })).unwrap_err();
        assert!(matches!(e, Error::Cancelled { ref id } if id == "case.open"), "{example}: {e}");
        assert_eq!(s.location(), Some("mem"));
        // Not cancelled, it opens.
        s.canceller().reset();
        s.execute("case.open", &json!({ "path": example })).unwrap();
        assert_eq!(s.location(), Some(example));
    }
}

/// A case that sets the cancel flag when one file is read, as a click on *Cancel* would while
/// a command reads.
struct Trip {
    inner: MemFs,
    at: &'static str,
    cancel: umcf_core::Cancel,
}

impl umcf_core::CaseFs for Trip {
    fn read(&self, rel: &str, limit: u64) -> Result<Option<Vec<u8>>, umcf_core::FsError> {
        if rel == self.at {
            self.cancel.cancel();
        }
        self.inner.read(rel, limit)
    }
    fn is_file(&self, rel: &str) -> bool {
        self.inner.is_file(rel)
    }
    fn is_dir(&self, rel: &str) -> bool {
        self.inner.is_dir(rel)
    }
    fn list(&self, rel: &str) -> Result<Vec<String>, umcf_core::FsError> {
        self.inner.list(rel)
    }
}

impl umcf_core::CaseWrite for Trip {
    fn write(&mut self, rel: &str, bytes: &[u8]) -> Result<(), umcf_core::FsError> {
        self.inner.write(rel, bytes)
    }
}

/// Cancelled in the middle of reading, where the reads that fail would only be notes: still
/// cancelled, and the session as it was.
#[test]
fn a_command_cancelled_while_it_reads_is_cancelled() {
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(two_region_fs()), "first", OpenOptions::default(), false).unwrap();
    let cancel = s.canceller();
    // Opening another case: the one open stays.
    let trip = Trip { inner: two_region_fs(), at: "constant/air/polyMesh/boundary", cancel: cancel.clone() };
    let e =
        s.open(Box::new(umcf_core::Cancellable::new(trip, cancel.clone())), "second", OpenOptions::default(), false);
    assert!(matches!(e, Err(Error::Cancelled { .. })), "{e:?}");
    assert_eq!(s.location(), Some("first"));
    // A check whose unreadable meshes would be diagnostics.
    cancel.reset();
    let trip = Trip { inner: two_region_fs(), at: "constant/air/polyMesh/points", cancel: cancel.clone() };
    s.open(Box::new(umcf_core::Cancellable::new(trip, cancel.clone())), "third", OpenOptions::default(), false)
        .unwrap();
    let e = s.execute("mesh.check", &json!({})).unwrap_err();
    assert!(matches!(e, Error::Cancelled { ref id } if id == "mesh.check"), "{e}");
    assert_eq!(s.location(), Some("third"));
    // A snapshot whose mesh read was cancelled leaves no scene: the next one reads it again.
    cancel.reset();
    let reads = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
    let counted = CountingFs { inner: two_region_fs(), reads: reads.clone() };
    let mut s = Session::with_backup(".umcfgui/backup/test");
    let cancel = s.canceller();
    s.open(Box::new(umcf_core::Cancellable::new(counted, cancel.clone())), "fourth", OpenOptions::default(), false)
        .unwrap();
    assert!(s.scene(&json!({ "regions": ["air"] })).is_ok());
    cancel.cancel();
    let r = s.execute("scene.snapshot", &json!({ "regions": ["air"] }));
    assert!(matches!(r, Err(Error::Cancelled { .. })), "{r:?}");
    cancel.reset();
    let before = reads.lock().unwrap().values().sum::<usize>();
    assert!(s.scene(&json!({ "regions": ["air"] })).is_ok());
    assert!(reads.lock().unwrap().values().sum::<usize>() > before, "the scene was kept");
}

/// A command that only reads writes nothing to the journal or the undo history.
#[test]
fn commands_that_only_read_change_nothing() {
    for c in COMMANDS {
        if c.reads_only {
            assert!(!c.journal && !c.undoable, "{} reads only but is journaled or undoable", c.id);
        }
    }
    assert!(COMMANDS.iter().filter(|c| c.reads_only).count() >= 5);
}

/// A case whose `points` stream sets the cancel flag after its first read, as a click on
/// *Cancel* would partway through a big file; whole-file reads of `points` are counted.
struct MidStream {
    inner: MemFs,
    cancel: umcf_core::Cancel,
    whole: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

struct Tripping {
    inner: std::io::Cursor<Vec<u8>>,
    cancel: umcf_core::Cancel,
}

impl std::io::Read for Tripping {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.cancel.cancel();
        Ok(n)
    }
}

impl umcf_core::CaseFs for MidStream {
    fn read(&self, rel: &str, limit: u64) -> Result<Option<Vec<u8>>, umcf_core::FsError> {
        if rel.ends_with("/points") {
            self.whole.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        self.inner.read(rel, limit)
    }
    fn reader(&self, rel: &str, limit: u64) -> Result<Option<Box<dyn std::io::Read + Send>>, umcf_core::FsError> {
        let cancel = self.cancel.clone();
        Ok(self.inner.read(rel, limit)?.map(|b| {
            if rel.ends_with("/points") {
                Box::new(Tripping { inner: std::io::Cursor::new(b), cancel }) as Box<dyn std::io::Read + Send>
            } else {
                Box::new(std::io::Cursor::new(b)) as Box<dyn std::io::Read + Send>
            }
        }))
    }
    fn is_file(&self, rel: &str) -> bool {
        self.inner.is_file(rel)
    }
    fn is_dir(&self, rel: &str) -> bool {
        self.inner.is_dir(rel)
    }
    fn list(&self, rel: &str) -> Result<Vec<String>, umcf_core::FsError> {
        self.inner.list(rel)
    }
}

impl umcf_core::CaseWrite for MidStream {
    fn write(&mut self, rel: &str, bytes: &[u8]) -> Result<(), umcf_core::FsError> {
        self.inner.write(rel, bytes)
    }
}

/// Cancelled partway through a streamed `points` file of several megabytes: the scene is
/// cancelled, and the file is not read again whole.
#[test]
fn a_cancel_stops_a_streamed_file_partway() {
    let mut fs = two_region_fs();
    // The cube's eight points, then 300 000 more nothing uses: some 7 MB of text.
    let mut points = String::from("FoamFile\n{\n    format ascii;\n    class vectorField;\n}\n300008\n(\n");
    points.push_str("(0 0 0)\n(1 0 0)\n(1 1 0)\n(0 1 0)\n(0 0 1)\n(1 0 1)\n(1 1 1)\n(0 1 1)\n");
    for i in 0..300_000 {
        points.push_str(&format!("({i}.5 0.25 0.125)\n"));
    }
    points.push_str(")\n");
    fs.insert("constant/air/polyMesh/points", points);
    let mut s = Session::with_backup(".umcfgui/backup/test");
    let cancel = s.canceller();
    let whole = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fs = MidStream { inner: fs, cancel: cancel.clone(), whole: whole.clone() };
    s.open(Box::new(umcf_core::Cancellable::new(fs, cancel.clone())), "mem", OpenOptions::default(), false).unwrap();
    whole.store(0, std::sync::atomic::Ordering::SeqCst);
    let e = s.scene(&json!({ "regions": ["air"] })).unwrap_err();
    assert!(matches!(e, Error::Cancelled { .. }), "{e}");
    assert_eq!(whole.load(std::sync::atomic::Ordering::SeqCst), 0, "read again whole");
}

#[test]
fn fields_opened_later_are_read_by_case_fields_with_progress() {
    // A case of each OpenFOAM version.
    for example in [
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/of12/streetCanyon_CFD"),
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/of8/streetCanyon_CFD"),
    ] {
        let mut s = Session::with_backup(".umcfgui/backup/test");
        s.execute("case.open", &json!({ "path": example, "fields": "later" })).unwrap();
        assert!(s.case().unwrap().fields_pending, "{example}");
        // Cancelled: the case is as it was, its fields still to read.
        s.canceller().cancel();
        let e = s.execute("case.fields", &json!({})).unwrap_err();
        assert!(matches!(e, Error::Cancelled { .. }), "{example}: {e}");
        assert!(s.case().unwrap().fields_pending);
        s.canceller().reset();
        // Read, each file counted.
        let o = s.execute("case.fields", &json!({})).unwrap();
        assert_eq!(o.data["read"], json!(true));
        let umcf_core::ProgressNow { done, total, bytes, .. } = s.canceller().progress().get();
        assert!(total > 0 && done == total && bytes > 0, "{example}: {done}/{total}, {bytes} bytes");
        let mut whole = Session::with_backup(".umcfgui/backup/test");
        whole.execute("case.open", &json!({ "path": example })).unwrap();
        assert_eq!(s.case().unwrap().regions, whole.case().unwrap().regions, "{example}");
        // Again: nothing to do.
        assert_eq!(s.execute("case.fields", &json!({})).unwrap().data["read"], json!(false));
        // An edit made before they were read, undone: they stay read.
        let mut s = Session::with_backup(".umcfgui/backup/test");
        s.execute("case.open", &json!({ "path": example, "fields": "later" })).unwrap();
        s.execute("control.set", &json!({ "endTime": 7200 })).unwrap();
        s.execute("case.fields", &json!({})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(!s.case().unwrap().fields_pending, "{example}");
        assert_eq!(s.case().unwrap().regions, whole.case().unwrap().regions, "{example}");
    }
}

#[test]
fn a_stand_in_shows_the_session_and_reads_nothing() {
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(two_region_fs()), "mem", OpenOptions::default(), false).unwrap();
    s.execute("control.set", &json!({ "endTime": 7200 })).unwrap();
    s.scene(&json!({ "regions": ["air"] })).unwrap();
    let copy = s.stand_in(true);
    assert_eq!(copy.location(), Some("mem"));
    assert_eq!(copy.case().map(|c| c.controls.end_time.clone()), s.case().map(|c| c.controls.end_time.clone()));
    assert_eq!(copy.history().0.len(), 1);
    // Its scene is the session's, shared: drawn from without reading.
    let shared = |a: &Session, b: &Session| match (&a.scene, &b.scene) {
        (Some(x), Some(y)) => std::sync::Arc::ptr_eq(x, y),
        _ => false,
    };
    assert!(shared(&copy, &s));
    let mut copy = copy;
    assert!(copy.scene(&json!({ "regions": ["air"] })).is_ok(), "from the cache");
    // What needs a file fails, and changes nothing of the session's.
    assert!(copy.scene(&json!({ "regions": ["air"], "reload": true })).is_err());
    assert!(s.stand_in(false).scene.is_none());
    // The session builds on, its scene not copied while the copy is gone.
    drop(copy);
    s.scene(&json!({ "regions": ["air", "ground"] })).unwrap();
}

#[test]
fn patch_edits_wait_for_the_fields() {
    // Renaming or adding a patch changes the field files with the mesh: not while they are
    // listed only (a case opened with fields "later").
    let mut s = Session::with_backup(".umcfgui/backup/test");
    let options = OpenOptions { defer_fields: true, ..OpenOptions::default() };
    s.open(Box::new(two_region_fs()), "mem", options, false).unwrap();
    let first = s.case().unwrap().region("air").unwrap().patches.as_ref().unwrap()[0].name.clone();
    let rename = json!({ "patches": [{ "region": "air", "patch": first }], "name": "renamed" });
    let e = s.execute("patch.set", &rename).unwrap_err().to_string();
    assert!(e.contains("aren't read yet"), "{e}");
    let e = s.execute("patch.create", &json!({ "name": "x", "region": "air", "faces": [3] })).unwrap_err().to_string();
    assert!(e.contains("aren't read yet"), "{e}");
    s.execute("case.fields", &json!({})).unwrap();
    s.execute("patch.set", &rename).unwrap();
}

fn canyon_params(path: &std::path::Path, version: u32) -> Value {
    json!({
        "path": path.to_str().unwrap(),
        "version": version,
        "regions": [
            {"name": "air", "kind": "fluid"},
            {"name": "street", "kind": "solid", "materials": [{"name": "soil", "model": "Soil"}]},
            {"name": "vegetation", "kind": "vegetation"},
        ],
        "radiation": "vegetation",
        "grass": ["air_to_street"],
        "temperatureLimit": true,
    })
}

#[test]
fn case_new_writes_a_case_and_opens_it() {
    for version in [8, 12] {
        let dir = std::env::temp_dir().join(format!("umcf-engine-{}-new-{version}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Session::with_backup(".umcfgui/backup/test");
        let out = s.execute("case.new", &canyon_params(&dir, version)).unwrap();
        assert!(
            out.message.starts_with(&format!("made {}: OpenFOAM-{version}, 3 regions;", dir.display())),
            "{}",
            out.message
        );
        let written = out.data["written"].as_array().unwrap();
        assert!(written.iter().all(|w| dir.join(w.as_str().unwrap()).is_file()));
        assert!(
            dir.join("system/air/fvSchemes").is_file() && dir.join("constant/street/transportProperties").is_file()
        );
        assert_eq!(s.location(), dir.to_str());
        let case = s.case().unwrap();
        assert_eq!(case.regions.len(), 3);
        assert!(case.changed().is_empty());
        let show = s.execute("workflow.show", &Value::Null).unwrap();
        assert!(show.data["description"].get("profile").is_none());
        assert_eq!(show.data["description"]["components"], json!(["grass", "temperatureLimit"]));
        // What the check finds is what case.new leaves to later steps: the tables the radiation
        // reads, the meshes, the start time's fields.
        let check = s.execute("case.check", &Value::Null).unwrap();
        for d in check.data["diagnostics"].as_array().unwrap() {
            let code = d["code"].as_str().unwrap();
            assert!(
                ["case.table", "region.no-mesh", "case.note", "fv.limit-pressure"].contains(&code),
                "{version}: {d}"
            );
        }
        // Not empty now: a second one is refused, and nothing is written.
        let e = s.execute("case.new", &canyon_params(&dir, version)).unwrap_err();
        assert!(e.to_string().contains("is not empty"), "{e}");
        // Nothing is left of the staging.
        let stray: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".umcfgui-new-"))
            .collect();
        assert!(stray.is_empty(), "{stray:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn case_new_refuses_before_it_writes() {
    let dir = std::env::temp_dir().join(format!("umcf-engine-{}-new-refused", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::with_backup(".umcfgui/backup/test");
    let with = |k: &str, v: Value| {
        let mut p = canyon_params(&dir, 12);
        p[k] = v;
        p
    };
    // An empty directory is fine: the case takes its place.
    std::fs::create_dir_all(&dir).unwrap();
    let mut p = canyon_params(&dir, 12);
    p["regions"] = json!([{"name": "air", "kind": "fluid"}]);
    p["radiation"] = Value::Null;
    p.as_object_mut().unwrap().remove("radiation");
    p.as_object_mut().unwrap().remove("grass");
    s.execute("case.new", &p).unwrap();
    assert!(dir.join("system/controlDict").is_file());
    std::fs::remove_dir_all(&dir).unwrap();
    s = Session::with_backup(".umcfgui/backup/test");
    for (params, want) in [
        (with("version", json!(10)), "version is 8 or 12"),
        (with("profile", json!("hk")), "unknown parameter `profile`"),
        (with("regions", json!([{"name": "air", "kind": "gas"}])), "kind is fluid, solid or vegetation"),
        (with("regions", json!([{"name": "street", "kind": "solid"}])), "needs a fluid region"),
        (
            {
                let mut p = with("radiation", json!("street"));
                p["regions"] = json!([{"name": "air", "kind": "fluid"}, {"name": "street", "kind": "solid"}]);
                p
            },
            "a solid has no radiation",
        ),
        (with("up", json!("w")), "up is x, y or z"),
        (with("grass", json!("lawn")), "grass is true, or a list"),
        (with("colour", json!("red")), "colour"),
        (with("path", json!(" ")), "path is the directory"),
    ] {
        let e = s.execute("case.new", &params).unwrap_err().to_string();
        assert!(e.contains(want), "{e} (wanted {want})");
        assert!(!dir.exists(), "{want}: something was written");
    }
    // An open case with unsaved changes stays, unless given up.
    let a = scratch("new-open");
    s.execute("case.open", &json!({ "path": a.to_str().unwrap() })).unwrap();
    s.execute("control.set", &json!({ "endTime": 9 })).unwrap();
    let e = s.execute("case.new", &canyon_params(&dir, 8)).unwrap_err().to_string();
    assert!(e.contains("unsaved changes"), "{e}");
    assert!(!dir.exists());
    assert_eq!(s.location(), a.to_str());
    let mut p = canyon_params(&dir, 8);
    p["discard"] = json!(true);
    let out = s.execute("case.new", &p).unwrap();
    assert!(out.message.starts_with("made "), "{}", out.message);
    assert_eq!(s.location(), dir.to_str());
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&a);
}

#[test]
fn case_new_leaves_things_as_they_were_when_it_fails() {
    let base = std::env::temp_dir().join(format!("umcf-engine-{}-new-fail", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let mut s = Session::with_backup(".umcfgui/backup/test");
    let params = |path: &std::path::Path| json!({ "path": path.to_str().unwrap(), "version": 12, "regions": [{"name": "air", "kind": "fluid"}] });
    // `..` is refused.
    let e = s.execute("case.new", &params(&base.join("a/../b"))).unwrap_err().to_string();
    assert!(e.contains("without `..`"), "{e}");
    assert!(!base.join("a").exists() && !base.join("b").exists());
    // A parent made on the way goes again when the case's own directory can't be made.
    let long = base.join("q").join("n".repeat(300));
    let e = s.execute("case.new", &params(&long)).unwrap_err().to_string();
    assert!(e.contains("nothing was made"), "{e}");
    assert!(!base.join("q").exists());
    // `.` components are no directories of their own.
    s.execute("case.new", &params(&base.join("c/d/."))).unwrap();
    assert!(base.join("c/d/system/controlDict").is_file());
    s = Session::with_backup(".umcfgui/backup/test");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // The directories made on the way are taken away again: here the case's own can't be
        // made inside a directory that can't be written.
        let locked = base.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        let writable = std::fs::File::create(locked.join("probe")).is_ok();
        if !writable {
            let e = s.execute("case.new", &params(&locked.join("x/y"))).unwrap_err().to_string();
            assert!(e.contains("nothing was made"), "{e}");
            assert_eq!(std::fs::read_dir(&locked).unwrap().count(), 0);
            // An empty directory of the user's stays, with its mode, whatever happens: one that
            // can't be written into is left as it was.
            let mine = base.join("mine");
            std::fs::create_dir(&mine).unwrap();
            std::fs::set_permissions(&mine, std::fs::Permissions::from_mode(0o555)).unwrap();
            let e = s.execute("case.new", &params(&mine)).unwrap_err().to_string();
            assert!(e.contains("nothing was made"), "{e}");
            assert_eq!(std::fs::read_dir(&mine).unwrap().count(), 0);
            assert_eq!(std::fs::metadata(&mine).unwrap().permissions().mode() & 0o777, 0o555);
            std::fs::set_permissions(&mine, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A user's directory made beforehand keeps its mode once the case is in it.
        let kept = base.join("kept");
        std::fs::create_dir(&kept).unwrap();
        std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(0o750)).unwrap();
        s.execute("case.new", &params(&kept)).unwrap();
        assert_eq!(std::fs::metadata(&kept).unwrap().permissions().mode() & 0o777, 0o750);
        assert!(kept.join("system/controlDict").is_file());
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn region_add_lists_the_region_and_is_undone_whole() {
    let dir = std::env::temp_dir().join(format!("umcf-engine-{}-region-add", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.execute(
        "case.new",
        &json!({ "path": dir.to_str().unwrap(), "version": 12, "regions": [{"name": "air", "kind": "fluid"}] }),
    )
    .unwrap();
    let out = s
        .execute(
            "region.add",
            &json!({ "region": "street", "kind": "solid", "materials": [{"name": "soil", "model": "Soil"}] }),
        )
        .unwrap();
    assert!(
        out.message.starts_with("region street added, solid: listed in system/controlDict, 4 files written, described"),
        "{}",
        out.message
    );
    assert_eq!(s.case().unwrap().regions.len(), 2);
    let show = s.execute("workflow.show", &Value::Null).unwrap();
    assert_eq!(show.data["description"]["regions"][1]["materials"], json!([{ "name": "soil", "model": "Soil" }]));
    // One step in the history: undone, the case is as it was.
    s.execute("edit.undo", &Value::Null).unwrap();
    assert_eq!(s.case().unwrap().regions.len(), 1);
    assert!(s.case().unwrap().changed().is_empty(), "{:?}", s.case().unwrap().changed());
    s.execute("edit.redo", &Value::Null).unwrap();
    s.execute("case.save", &Value::Null).unwrap();
    assert!(dir.join("constant/street/transportProperties").is_file());
    s.execute("case.open", &json!({ "path": dir.to_str().unwrap() })).unwrap();
    assert_eq!(s.case().unwrap().layout.regions.solid, ["street"]);
    // Refused: nothing changes.
    let e = s.execute("region.add", &json!({ "region": "street", "kind": "solid" })).unwrap_err().to_string();
    assert!(e.contains("there already"), "{e}");
    let e = s.execute("region.add", &json!({ "region": "x", "kind": "rock" })).unwrap_err().to_string();
    assert!(e.contains("kind is fluid, solid or vegetation"), "{e}");
    assert!(s.case().unwrap().changed().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn region_add_to_an_example_without_a_description() {
    let ex = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/of8/streetCanyon_CFDHAM");
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.execute("case.open", &json!({ "path": ex, "fields": false })).unwrap();
    let out = s.execute("region.add", &json!({ "region": "roofs", "kind": "solid" })).unwrap();
    assert!(out.message.contains("listed in constant/regionProperties"), "{}", out.message);
    assert_eq!(out.data["described"], json!(false));
    let rp = s.case().unwrap().dict("constant/regionProperties").unwrap().to_string();
    assert!(rp.contains("solid   (street windward leeward roofs)"), "{rp}");
    // Only in memory: the example isn't written.
}

#[test]
fn workflow_settings_go_into_the_files_and_the_description_and_are_undone_whole() {
    for version in [8, 12] {
        let dir = std::env::temp_dir().join(format!("umcf-engine-{}-settings-{version}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Session::with_backup(".umcfgui/backup/test");
        let mut p = canyon_params(&dir, version);
        p["settings"] = json!({ "deltaT": 1800, "turbulence": "realizableKE" });
        s.execute("case.new", &p).unwrap();
        let show = s.execute("workflow.show", &Value::Null).unwrap();
        assert_eq!(show.data["description"]["settings"], json!({ "deltaT": "1800", "turbulence": "realizableKE" }));
        let case = s.case().unwrap();
        assert_eq!(case.dict("system/controlDict").unwrap().value(&["deltaT"]).as_deref(), Some("1800"));
        let out =
            s.execute("workflow.settings", &json!({ "endTime": 86400, "temperatureLimit": [283.15, 370.15] })).unwrap();
        assert!(out.message.starts_with("settings chosen: endTime, temperatureLimit; written into"), "{}", out.message);
        assert_eq!(out.data["described"], json!(true));
        let case = s.case().unwrap();
        assert_eq!(case.dict("system/controlDict").unwrap().value(&["endTime"]).as_deref(), Some("86400"));
        let (d, problems) = case.description().unwrap();
        assert!(problems.is_empty());
        assert_eq!(d.settings.temperature_limit, Some(("283.15".into(), "370.15".into())));
        assert_eq!(d.settings.delta_t.as_deref(), Some("1800"));
        s.execute("edit.undo", &Value::Null).unwrap();
        let case = s.case().unwrap();
        assert_eq!(case.dict("system/controlDict").unwrap().value(&["endTime"]).as_deref(), Some("7200"));
        assert!(case.description().unwrap().0.settings.temperature_limit.is_none());
        for (params, want) in [
            (json!({}), "give a setting"),
            (json!({ "deltaT": -1 }), "deltaT is a number above 0"),
            (json!({ "deltaT": "$dt" }), "deltaT is a number or a name"),
            (json!({ "temperatureLimit": [370, 280] }), "temperatureLimit is ( min max )"),
            (json!({ "blending": { "dampingThickness": 60 } }), "blending gives dampingThickness"),
            (json!({ "colour": "red" }), "colour is not a setting"),
            (json!({ "turbulence": "k e" }), "turbulence is the name of a RAS model"),
        ] {
            let e = s.execute("workflow.settings", &params).unwrap_err().to_string();
            assert!(e.contains(want), "{params}: {e}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn workflow_settings_take_another_case_s_settings_and_material_library() {
    let a = std::env::temp_dir().join(format!("umcf-engine-{}-settings-from-a", std::process::id()));
    let b = std::env::temp_dir().join(format!("umcf-engine-{}-settings-from-b", std::process::id()));
    let _ = std::fs::remove_dir_all(&a);
    let _ = std::fs::remove_dir_all(&b);
    let mut s = Session::with_backup(".umcfgui/backup/test");
    let concrete = json!({ "HamstadConcrete": { "rho": 1950, "cap": 850, "lambda1": 1.3, "lambda2": 0 } });
    // case.new takes no `from`: refused, not left out.
    let e = s
        .execute("case.new", &json!({ "path": b.to_str().unwrap(), "version": 8, "regions": [{"name": "air", "kind": "fluid"}], "settings": { "from": "x" } }))
        .unwrap_err()
        .to_string();
    assert!(e.contains("from is workflow.settings' own"), "{e}");
    s.execute(
        "case.new",
        &json!({
            "path": a.to_str().unwrap(), "version": 8,
            "regions": [{"name": "air", "kind": "fluid"}, {"name": "ground", "kind": "solid", "materials": [{"name": "pavement", "model": "HamstadConcrete"}]}],
            "settings": { "turbulence": "realizableKE", "materials": concrete },
        }),
    )
    .unwrap();
    s.execute(
        "case.new",
        &json!({ "path": b.to_str().unwrap(), "version": 8, "regions": [{"name": "air", "kind": "fluid"}] }),
    )
    .unwrap();
    // Read only: the other case is as it was, byte for byte.
    let snapshot = |dir: &std::path::Path| {
        let mut all = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() { stack.push(p) } else { all.push((p.clone(), std::fs::read(&p).unwrap())) }
            }
        }
        all.sort();
        all
    };
    let before = snapshot(&a);
    // Relative to the open case's directory.
    let relative = format!("../{}", a.file_name().unwrap().to_str().unwrap());
    let out = s.execute("workflow.settings", &json!({ "from": relative, "endTime": 600 })).unwrap();
    assert_eq!(snapshot(&a), before);
    // `from` alone: the other case's settings, nothing else given.
    let only = s.execute("workflow.settings", &json!({ "from": relative })).unwrap();
    assert_eq!(only.data["settings"]["turbulence"], json!("realizableKE"), "{}", only.data);
    assert!(out.message.contains("materials"), "{}", out.message);
    assert!(out.message.contains("the material library is kept in system/umcfWorkflow"), "{}", out.message);
    let chosen = &out.data["settings"];
    assert_eq!(chosen["turbulence"], json!("realizableKE"), "{chosen}");
    assert_eq!(chosen["endTime"], json!("600"));
    assert_eq!(chosen["materials"]["HamstadConcrete"]["rho"], json!("1950"), "{chosen}");
    let added = s
        .execute(
            "region.add",
            &json!({ "region": "roofs", "kind": "solid", "materials": [{"name": "slab", "model": "HamstadConcrete"}] }),
        )
        .unwrap();
    assert!(!added.message.contains("coefficients"), "{}", added.message);
    let tp = s.case().unwrap().dict("constant/roofs/transportProperties").unwrap().to_string();
    assert!(tp.contains("rho     1950;"), "{tp}");
    // What the call gives itself goes over the other case's: the whole entry of that model.
    let own = json!({ "HamstadConcrete": { "rho": 2100, "cap": 900, "lambda1": 1.6, "lambda2": 0 } });
    let out = s.execute("workflow.settings", &json!({ "from": relative, "materials": own })).unwrap();
    let chosen = &out.data["settings"];
    assert_eq!(chosen["materials"]["HamstadConcrete"]["rho"], json!("2100"), "{chosen}");
    assert_eq!(chosen["materials"]["HamstadConcrete"]["lambda1"], json!("1.6"), "{chosen}");
    assert_eq!(chosen["materials"]["HamstadConcrete"]["cap"], json!("900"), "{chosen}");
    let d = s.case().unwrap().description().unwrap().0;
    let rho = d
        .settings
        .materials
        .iter()
        .find(|(m, _)| m == "HamstadConcrete")
        .and_then(|(_, c)| c.iter().find(|(k, _)| k == "rho"));
    assert_eq!(rho.map(|(_, v)| v.as_str()), Some("2100"), "{:?}", d.settings.materials);
    for (params, want) in [
        (json!({ "from": "" }), "from is the path of a case"),
        (json!({ "materials": { "HamstadConcrete": { "rho": 1950 } } }), "materials/HamstadConcrete has no cap"),
        (json!({ "materials": { "Soil": 3 } }), "materials/Soil is an object of coefficients"),
        (json!({ "materials": { "Soil": { "rho": "$r" } } }), "materials/Soil/rho is a number"),
        (json!({ "materials": { "Marble": { "rho": 1 } } }), "materials/Marble is not a material model"),
    ] {
        let e = s.execute("workflow.settings", &params).unwrap_err().to_string();
        assert!(e.contains(want), "{params}: {e}");
    }
    let _ = std::fs::remove_dir_all(&a);
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn workflow_settings_choose_the_solver_numerics_of_a_region_kind() {
    let dir = std::env::temp_dir().join(format!("umcf-engine-{}-numerics", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::with_backup(".umcfgui/backup/test");
    // Two cases to take numerics from: one of the same version, one of OpenFOAM-8.
    let other = |v: u8| std::env::temp_dir().join(format!("umcf-engine-{}-numerics-of{v}", std::process::id()));
    for v in [8, 12] {
        let _ = std::fs::remove_dir_all(other(v));
        let numerics = json!({ "fluid": { "SIMPLE": { "nNonOrthogonalCorrectors": 3 }, "relaxationFactors": { "fields": { "p_rgh": 0.2 } } } });
        s.execute(
            "case.new",
            &json!({ "path": other(v).to_str().unwrap(), "version": v, "regions": [{"name": "air", "kind": "fluid"}], "settings": { "numerics": numerics } }),
        )
        .unwrap();
    }
    s.execute(
        "case.new",
        &json!({ "path": dir.to_str().unwrap(), "version": 12, "regions": [{"name": "air", "kind": "fluid"}] }),
    )
    .unwrap();
    // Those given go over the other case's, entry by entry.
    let from = other(12).to_str().unwrap().to_string();
    let out = s
        .execute(
            "workflow.settings",
            &json!({ "from": from, "numerics": { "fluid": { "SIMPLE": { "nNonOrthogonalCorrectors": 5 } } } }),
        )
        .unwrap();
    assert!(out.message.contains("numerics"), "{}", out.message);
    let fluid = &out.data["settings"]["numerics"]["fluid"];
    assert_eq!(fluid["SIMPLE"]["nNonOrthogonalCorrectors"], json!("5"), "{fluid}");
    assert_eq!(fluid["relaxationFactors"]["fields"]["p_rgh"], json!("0.2"), "{fluid}");
    // Another version's: left out, with a note.
    let out = s.execute("workflow.settings", &json!({ "from": other(8).to_str().unwrap(), "endTime": 100 })).unwrap();
    assert!(out.message.contains("its numerics are left out"), "{}", out.message);
    assert!(out.data["settings"].get("numerics").is_none(), "{}", out.data);
    let numerics = json!({ "fluid": { "SIMPLE": { "nNonOrthogonalCorrectors": 2 }, "relaxationFactors": { "equations": { "(h|e)": 0.4 } } } });
    let out = s.execute("workflow.settings", &json!({ "numerics": numerics })).unwrap();
    assert!(out.message.starts_with("settings chosen: numerics"), "{}", out.message);
    assert_eq!(
        out.data["settings"]["numerics"]["fluid"]["relaxationFactors"]["equations"]["(h|e)"],
        json!("0.4"),
        "{}",
        out.data
    );
    let sol = s.case().unwrap().dict("system/air/fvSolution").unwrap();
    assert_eq!(sol.value(&["SIMPLE", "nNonOrthogonalCorrectors"]).as_deref(), Some("2"));
    assert_eq!(sol.value(&["relaxationFactors", "equations", "(h|e)"]).as_deref(), Some("0.4"));
    let show = s.execute("workflow.show", &Value::Null).unwrap();
    assert_eq!(
        show.data["description"]["settings"]["numerics"]["fluid"]["SIMPLE"]["nNonOrthogonalCorrectors"],
        json!("2")
    );
    for (params, want) in [
        (json!({ "numerics": { "fluid": { "SIMPLE": { "a b": 1 } } } }), "is not a field's name or pattern"),
        (json!({ "numerics": { "gas": { "SIMPLE": { "x": 1 } } } }), "numerics/gas is not a region kind"),
        (json!({ "numerics": { "fluid": { "fvSchemes": { "x": 1 } } } }), "numerics/fluid/fvSchemes is not one of"),
        (json!({ "numerics": { "fluid": { "SIMPLE": { "x": "$y" } } } }), "is a number or a plain word"),
        // Unbalanced brackets: written unquoted, the file wouldn't read.
        (
            json!({ "numerics": { "fluid": { "relaxationFactors": { "equations": { "a)": 0.3 } } } } }),
            "equations/a) is not a field's name or pattern",
        ),
    ] {
        let e = s.execute("workflow.settings", &params).unwrap_err().to_string();
        assert!(e.contains(want), "{params}: {e}");
    }
    let _ = std::fs::remove_dir_all(&dir);
    for v in [8, 12] {
        let _ = std::fs::remove_dir_all(other(v));
    }
}

#[test]
fn workflow_component_switches_a_component_in_the_files_and_the_description() {
    let dir = std::env::temp_dir().join(format!("umcf-engine-{}-component", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.execute(
        "case.new",
        &json!({ "path": dir.to_str().unwrap(), "version": 12, "regions": [{"name": "air", "kind": "fluid"}], "radiation": "air" }),
    )
    .unwrap();
    let out = s.execute("workflow.component", &json!({ "component": "temperatureLimit", "on": true })).unwrap();
    assert!(
        out.message.starts_with("temperatureLimit switched on: written into system/air/fvConstraints"),
        "{}",
        out.message
    );
    assert_eq!(out.data["described"], json!(true));
    let show = s.execute("workflow.show", &Value::Null).unwrap();
    assert_eq!(show.data["description"]["components"], json!(["temperatureLimit"]), "{}", show.data);
    s.execute("edit.undo", &Value::Null).unwrap();
    let fvc = s.case().unwrap().dict("system/air/fvConstraints").unwrap().to_string();
    assert!(!fvc.contains("limitTemperature"), "{fvc}");
    let out =
        s.execute("workflow.component", &json!({ "component": "grass", "on": true, "patches": ["ground"] })).unwrap();
    assert!(out.message.contains("constant/air/grassProperties"), "{}", out.message);
    let out = s.execute("workflow.component", &json!({ "component": "grass", "on": false })).unwrap();
    assert!(out.message.contains("grassModel none"), "{}", out.message);
    for (params, want) in [
        (json!({ "component": "grass" }), "on is true or false"),
        (json!({ "component": "grass", "on": true, "patches": "ground" }), "patches is a list of names"),
        (json!({ "component": "trees", "on": true }), "trees is not a component"),
        (json!({ "component": "blending", "on": false, "patches": ["a"] }), "patches are the grass's"),
    ] {
        let e = s.execute("workflow.component", &params).unwrap_err().to_string();
        assert!(e.contains(want), "{params}: {e}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn material_set_changes_one_material_s_coefficients() {
    let dir = std::env::temp_dir().join(format!("umcf-engine-{}-material", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.execute(
        "case.new",
        &json!({
            "path": dir.to_str().unwrap(), "version": 12,
            "regions": [{"name": "air", "kind": "fluid"}, {"name": "street", "kind": "solid", "materials": [{"name": "brick", "model": "Hamstad5Brick"}]}],
        }),
    )
    .unwrap();
    let out = s
        .execute(
            "material.set",
            &json!({ "region": "street", "material": "brick", "coefficients": { "rho": 1700, "wcap": 2 } }),
        )
        .unwrap();
    assert!(
        out.message.starts_with(
            "material brick of region street: coefficients changed in constant/street/transportProperties; wcap: not a coefficient the solver's catalog lists for Hamstad5Brick"
        ),
        "{}",
        out.message
    );
    assert_eq!(out.data["model"], json!("Hamstad5Brick"));
    let tp = s.case().unwrap().dict("constant/street/transportProperties").unwrap().to_string();
    assert!(tp.contains("1700") && tp.contains("wcap"), "{tp}");
    s.execute("edit.undo", &Value::Null).unwrap();
    let tp = s.case().unwrap().dict("constant/street/transportProperties").unwrap().to_string();
    assert!(!tp.contains("1700"), "{tp}");
    for (params, want) in [
        (json!({ "region": "street", "material": "brick" }), "coefficients is an object"),
        (
            json!({ "region": "street", "material": "brick", "coefficients": { "rho": "x" } }),
            "rho is a number, or null",
        ),
        (
            json!({ "region": "street", "material": "brick", "coefficients": { "V": { "n": 2 } } }),
            "V is a number, or null",
        ),
        (
            json!({ "region": "street", "material": "brick", "coefficients": { "cap": null } }),
            "cap: the solver reads it",
        ),
        (json!({ "region": "street", "material": "glass", "coefficients": { "rho": 1 } }), "lists no material glass"),
    ] {
        let e = s.execute("material.set", &params).unwrap_err().to_string();
        assert!(e.contains(want), "{params}: {e}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_layers_build_is_planned_by_the_triangles_its_cells_have() {
    // One octagonal prism: 8 quadrilateral sides and two octagons, 28 triangles.
    let h = |class: &str| format!("FoamFile\n{{\n    version 2.0;\n    format ascii;\n    class {class};\n}}\n");
    let mut points = String::new();
    for z in [0.0, 1.0] {
        for k in 0..8 {
            let a = std::f64::consts::FRAC_PI_4 * f64::from(k);
            points += &format!("({} {} {z})\n", a.cos(), a.sin());
        }
    }
    let mut faces: Vec<String> =
        (0..8).map(|k| format!("4({} {} {} {})", k, (k + 1) % 8, (k + 1) % 8 + 8, k + 8)).collect();
    faces.push(format!("8({})", (0..8).rev().map(|k: u32| k.to_string()).collect::<Vec<_>>().join(" ")));
    faces.push(format!("8({})", (8..16).map(|k: u32| k.to_string()).collect::<Vec<_>>().join(" ")));
    let fs = MemFs::new()
        .with("m/points", format!("{}16\n(\n{points})\n", h("vectorField")))
        .with("m/faces", format!("{}10\n(\n{}\n)\n", h("faceList"), faces.join("\n")))
        .with("m/owner", format!("{}10\n(\n0 0 0 0 0 0 0 0 0 0\n)\n", h("labelList")))
        .with("m/neighbour", format!("{}0\n(\n)\n", h("labelList")))
        .with(
            "m/boundary",
            format!(
                "{}1\n(\n    walls\n    {{\n        type wall;\n        nFaces 10;\n        startFace 0;\n    }}\n)\n",
                h("polyBoundaryMesh")
            ),
        );
    let mesh = umcf_foam_mesh::PolyMesh::read(&fs, "m", &umcf_foam_mesh::Limits::default()).unwrap();
    // The cell (5 bytes), its 10 faces in its list (8 each), its 28 triangles (21 each), its 16
    // points (16 each): not six faces of two triangles.
    let need = crate::cmd::scene::layers_need(&mesh, Some("walls"), 3);
    assert_eq!(need, 5 + 10 * 8 + 28 * 21 + 16 * 16);
    // No patch: nothing drawn.
    assert_eq!(crate::cmd::scene::layers_need(&mesh, None, 3), 5 + 10 * 8 + 16 * 16);
}

/// An example case, read into memory (the files under `examples/`).
fn example(rel: &str) -> MemFs {
    fn walk(fs: &mut MemFs, root: &std::path::Path, dir: &std::path::Path) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(fs, root, &p);
            } else {
                let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                fs.insert(&rel, std::fs::read(&p).unwrap());
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples").join(rel);
    let mut fs = MemFs::new();
    walk(&mut fs, &root, &root);
    fs
}

#[test]
fn a_regions_blocks_write_its_blockmeshdict() {
    for version in ["of12", "of8"] {
        let mut s = Session::with_backup(".umcfgui/backup/test");
        s.open(Box::new(example(&format!("{version}/streetCanyon_CFDHAM"))), "mem", OpenOptions::default(), false)
            .unwrap();
        let blocks_of =
            |s: &Session, r: &str| s.case().unwrap().description().unwrap().0.region(r).and_then(|r| r.blocks.clone());
        let dict = "system/air/blockMeshDict";
        let original = s.case().unwrap().dict(dict).unwrap().to_string();
        // The import reads the blocks of every region's dictionary, and writes nothing else.
        let out = s.execute("workflow.import", &Value::Null).unwrap();
        assert!(!out.data["description"]["regions"][0]["blocks"].is_null(), "{version}: {}", out.data);
        assert_eq!(s.case().unwrap().changed(), ["system/umcfWorkflow"], "{version}");
        for r in ["air", "street", "windward", "leeward"] {
            assert!(blocks_of(&s, r).is_some(), "{version}: {r}");
        }
        // Without a mesh, the description's patches are those the blocks name.
        let check = s.execute("case.check", &Value::Null).unwrap();
        let unlisted: Vec<&Value> = check.data["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["code"] == "workflow.blocks" && d["message"].as_str().unwrap_or("").contains("not one of"))
            .collect();
        assert!(unlisted.is_empty(), "{version}: {unlisted:?}");
        // The dictionary there is the case's own: not written over without replace.
        let e = s.execute("mesh.block", &json!({"region": "air"})).unwrap_err().to_string();
        assert!(e.contains("replace"), "{e}");
        assert_eq!(s.case().unwrap().dict(dict).unwrap().to_string(), original);
        let out = s.execute("mesh.block", &json!({"region": "air", "replace": true})).unwrap();
        assert_eq!(out.data["replaced"], json!(true), "{}", out.message);
        assert_eq!(out.data["described"], json!(false));
        let written = s.case().unwrap().dict(dict).unwrap().to_string();
        assert!(umcf_model::blocks::untouched(&written), "{written}");
        // The examples carry no mesh, so no patch has a role: each keeps its type.
        assert!(written.contains("    ground\n    {\n        type wall;"), "{written}");
        // A change of the blocks: written again without replace (umcfGui wrote the one there).
        let z = if version == "of12" { "z" } else { "y" };
        let out = s
            .execute("mesh.block", &json!({"region": "air", z: [0, [3, 1], 10, [6, 0.00739296596393882], 60]}))
            .unwrap();
        assert_eq!((out.data["written"].clone(), out.data["replaced"].clone()), (json!(true), json!(false)));
        let desc = s.case().unwrap().dict(umcf_model::description::PATH).unwrap().to_string();
        assert!(desc.contains(&format!("{z}       ( 0 (3 1) 10 (6 0.00739296596393882) 60 );")), "{desc}");
        let now = s.case().unwrap().dict(dict).unwrap().to_string();
        assert!(now.contains(" 0.00739296596393882"), "{now}");
        assert_eq!(out.data["blocks"][z], json!([0, [3, 1], 10, [6, 0.00739296596393882], 60]));
        // Again: nothing to write.
        let again = s.execute("mesh.block", &json!({"region": "air"})).unwrap();
        assert_eq!(again.data["written"], json!(false), "{}", again.message);
        // No check says the dictionary is stale.
        let check = s.execute("case.check", &Value::Null).unwrap();
        let stale: Vec<&Value> = check.data["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["code"] == "workflow.blocks" && d["path"] == dict)
            .collect();
        assert!(stale.is_empty(), "{stale:?}");
        // Undone (the call that changed nothing, then the change): the blocks and the
        // dictionary go back together.
        s.execute("edit.undo", &Value::Null).unwrap();
        s.execute("edit.undo", &Value::Null).unwrap();
        assert_eq!(s.case().unwrap().dict(dict).unwrap().to_string(), written);
        // Saved: the case's own dictionary is kept in the backup.
        s.execute("case.save", &Value::Null).unwrap();
        assert_eq!(text(&s, &format!(".umcfgui/backup/test/{dict}")), original);
        assert_eq!(text(&s, dict), written);
        // Refused, nothing changed: problems, a region without blocks given no axes, an
        // unknown side.
        let before = s.case().unwrap().dict(umcf_model::description::PATH).unwrap().to_string();
        let e = s.execute("mesh.block", &json!({"region": "air", "missing": [[9, 9, 9]]})).unwrap_err().to_string();
        assert!(e.contains("missing: (9 9 9) is outside the grid"), "{e}");
        s.execute("mesh.block", &json!({"region": "street", "remove": true})).unwrap();
        assert!(blocks_of(&s, "street").is_none());
        let e = s.execute("mesh.block", &json!({"region": "street", "x": [0, [1, 1], 1]})).unwrap_err().to_string();
        assert!(e.contains("give x, y and z"), "{e}");
        let e = s.execute("mesh.block", &json!({"region": "air", "patches": {"up": "top"}})).unwrap_err().to_string();
        assert!(e.contains("patches/up is not a side"), "{e}");
        s.execute("edit.undo", &Value::Null).unwrap();
        assert_eq!(s.case().unwrap().dict(umcf_model::description::PATH).unwrap().to_string(), before);
    }
}

/// The OpenFOAM-8 street canyon as if meshed: its air's `boundary` the patches of its
/// `blockMeshDict` with their types (`slip` sides and top, or `symmetryPlane` ones), so that
/// the import gives the patches roles.
fn meshed_canyon(constraint: &str) -> MemFs {
    let mut fs = example("of8/streetCanyon_CFDHAM");
    let dict = "system/air/blockMeshDict";
    let text = String::from_utf8(fs.read(dict, 1 << 20).unwrap().unwrap())
        .unwrap()
        .replace("type slip;", &format!("type {constraint};"));
    fs.insert(dict, text.clone());
    let imp = umcf_model::blocks::import(&umcf_foam_dict::Document::parse(&text).unwrap()).unwrap();
    let mut b = format!(
        "FoamFile\n{{\n    version 2.0;\n    format ascii;\n    class polyBoundaryMesh;\n}}\n{}\n(\n",
        imp.types.len()
    );
    for (k, (n, t)) in imp.types.iter().enumerate() {
        b.push_str(&format!("    {n}\n    {{\n        type {t};\n        nFaces 1;\n        startFace {k};\n    }}\n"));
    }
    b.push_str(")\n");
    fs.insert("constant/air/polyMesh/boundary", b);
    fs
}

fn type_in(text: &str, patch: &str) -> String {
    let doc = umcf_foam_dict::Document::parse(text).unwrap();
    umcf_model::blocks::listed_types(&doc).get(patch).cloned().unwrap_or_default()
}

#[test]
fn patch_types_survive_the_blocks_and_change_only_when_said() {
    let dict = "system/air/blockMeshDict";
    for constraint in ["slip", "symmetryPlane"] {
        let mut s = Session::with_backup(".umcfgui/backup/test");
        s.open(Box::new(meshed_canyon(constraint)), "mem", OpenOptions::default(), false).unwrap();
        s.execute("workflow.import", &Value::Null).unwrap();
        let (d, _) = s.case().unwrap().description().unwrap();
        let air = d.region("air").unwrap();
        // The roles are there (side, top), and the types the roles wouldn't give are kept.
        let role = |p: &str| air.patches.iter().find(|x| x.name == p).and_then(|x| x.role);
        assert_eq!(role("side1"), Some(umcf_model::description::Role::Side), "{:?}", air.patches);
        assert_eq!(role("top"), Some(umcf_model::description::Role::Top));
        let g = air.blocks.as_ref().unwrap();
        for p in ["top", "side1", "side2"] {
            assert_eq!(g.given_type(p), Some(constraint), "{constraint}: {:?}", g.types);
        }
        assert!(
            s.case()
                .unwrap()
                .dict(umcf_model::description::PATH)
                .unwrap()
                .to_string()
                .contains(&format!("side1 {constraint};"))
        );
        // Written again: every type as it was.
        let original = s.case().unwrap().dict(dict).unwrap().clone();
        let out = s.execute("mesh.block", &json!({"region": "air", "replace": true})).unwrap();
        assert_eq!(out.data["typesChanged"], json!([]), "{}", out.message);
        let written = s.case().unwrap().dict(dict).unwrap().to_string();
        for (p, t) in umcf_model::blocks::listed_types(&original) {
            assert_eq!(type_in(&written, &p), t, "{constraint}: {p}");
        }
        // A role set later changes a type only with the outcome saying so.
        s.execute("workflow.patch", &json!({"region": "air", "patch": "inlet", "role": "ground"})).unwrap();
        let out = s.execute("mesh.block", &json!({"region": "air"})).unwrap();
        assert_eq!(
            out.data["typesChanged"],
            json!([{"patch": "inlet", "from": "patch", "to": "wall"}]),
            "{}",
            out.message
        );
        assert!(out.message.contains("inlet patch → wall"), "{}", out.message);
        // A wall changes only when the call's types gives the patch its new type.
        s.execute("workflow.patch", &json!({"region": "air", "patch": "ground", "role": "side"})).unwrap();
        let e = s.execute("mesh.block", &json!({"region": "air"})).unwrap_err().to_string();
        assert!(e.contains("ground (wall → patch)"), "{e}");
        let out = s.execute("mesh.block", &json!({"region": "air", "types": {"ground": "patch"}})).unwrap();
        assert_eq!(out.data["typesChanged"], json!([{"patch": "ground", "from": "wall", "to": "patch"}]));
        // The maps merge: the other given types stay.
        let g = s.case().unwrap().description().unwrap().0.region("air").unwrap().blocks.clone().unwrap();
        assert_eq!((g.given_type("ground"), g.given_type("side1")), (Some("patch"), Some(constraint)));
        // The given types taken away (null): a constraint type isn't changed to the role's.
        let r =
            s.execute("mesh.block", &json!({"region": "air", "types": {"top": null, "side1": null, "side2": null}}));
        if constraint == "symmetryPlane" {
            let e = r.unwrap_err().to_string();
            assert!(e.contains("side1 (symmetryPlane → patch)") && e.contains("types"), "{e}");
            assert_eq!(type_in(&s.case().unwrap().dict(dict).unwrap().to_string(), "side1"), "symmetryPlane");
            // Given in types, one changes, and is said; the others stay.
            let out = s.execute("mesh.block", &json!({"region": "air", "types": {"side2": "patch"}})).unwrap();
            assert_eq!(out.data["typesChanged"], json!([{"patch": "side2", "from": "symmetryPlane", "to": "patch"}]));
        } else {
            // slip is neither wall nor a constraint: the role's patch, said.
            let out = r.unwrap();
            let changed = out.data["typesChanged"].as_array().unwrap();
            assert!(changed.contains(&json!({"patch": "side1", "from": "slip", "to": "patch"})), "{changed:?}");
        }
    }
}

#[test]
fn a_wall_patch_the_blocks_drop_is_dropped_only_when_named() {
    let dict = "system/air/blockMeshDict";
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(meshed_canyon("slip")), "mem", OpenOptions::default(), false).unwrap();
    s.execute("workflow.import", &Value::Null).unwrap();
    // The canyon's floor given back to the ground: air_to_street (a wall) would go.
    let call =
        json!({"region": "air", "replace": true, "faces": {"air_to_street": null}, "types": {"air_to_street": null}});
    let e = s.execute("mesh.block", &call).unwrap_err().to_string();
    assert!(e.contains("air_to_street (wall)") && e.contains("dropPatches"), "{e}");
    assert!(s.case().unwrap().dict(dict).unwrap().to_string().contains("air_to_street"));
    let mut call = call;
    call["dropPatches"] = json!(["air_to_street"]);
    let out = s.execute("mesh.block", &call).unwrap();
    assert_eq!(out.data["patchesRemoved"], json!(["air_to_street"]), "{}", out.message);
    assert_eq!(out.data["patchesAdded"], json!([]));
    assert!(out.message.contains("drops: air_to_street (wall)"), "{}", out.message);
    assert!(!s.case().unwrap().dict(dict).unwrap().to_string().contains("air_to_street"));
}

#[test]
// Native only: timed with the clock.
#[allow(clippy::disallowed_methods)]
fn the_grid_s_size_is_bounded_before_anything_is_written() {
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(example("of12/streetCanyon_CFDHAM")), "mem", OpenOptions::default(), false).unwrap();
    s.execute("workflow.import", &Value::Null).unwrap();
    // Too many sections, too many stations: refused as parameters.
    let sections: Vec<Value> = (0..2000).map(|_| json!([1, 1, 1])).collect();
    let e = s.execute("mesh.block", &json!({"region": "air", "x": [0, [1, sections], 1]})).unwrap_err().to_string();
    assert!(e.contains("sections at most"), "{e}");
    let mut x = vec![json!(0)];
    for i in 1..=20_001 {
        x.push(json!([1, 1]));
        x.push(json!(i));
    }
    let e = s.execute("mesh.block", &json!({"region": "air", "x": x})).unwrap_err().to_string();
    assert!(e.contains("stations at most"), "{e}");
    // As many stations as the description reads: past the parameters' check.
    let mut x = vec![json!(0)];
    for i in 1..umcf_model::blocks::MAX_STATIONS {
        x.push(json!([1, 1]));
        x.push(json!(i));
    }
    let e = s.execute("mesh.block", &json!({"region": "air", "x": x})).unwrap_err().to_string();
    assert!(!e.contains("stations at most"), "{e}");
    // Within each cap, but a dictionary too large to write.
    let sections: Vec<Value> = (0..1000).map(|_| json!([1, 1, 1.5])).collect();
    let mut x = vec![json!(0)];
    for i in 1..=50 {
        x.push(json!([1, sections]));
        x.push(json!(i));
    }
    let axis = |n: i32| -> Value {
        let mut a = vec![json!(0)];
        for i in 1..=n {
            a.push(json!([1, 1]));
            a.push(json!(i));
        }
        Value::Array(a)
    };
    let start = std::time::Instant::now();
    let e = s
        .execute("mesh.block", &json!({"region": "air", "x": x, "y": axis(20), "z": axis(20)}))
        .unwrap_err()
        .to_string();
    assert!(e.contains("read back"), "{e}");
    assert!(start.elapsed().as_secs() < 10);
}

/// The OpenFOAM-12 example with its street's `blockMeshDict` one box of `rest` (and what
/// `boundary` adds), then described.
fn street_box(boundary: &str) -> Session {
    let mut fs = example("of12/streetCanyon_CFDHAM");
    fs.insert(
        "system/street/blockMeshDict",
        format!(
            "FoamFile {{ version 2.0; format ascii; class dictionary; object blockMeshDict; }}\nvertices ( (0 0 0) (1 0 0) (1 1 0) (0 1 0) (0 0 1) (1 0 1) (1 1 1) (0 1 1) );\nblocks ( hex (0 1 2 3 4 5 6 7) (2 2 2) simpleGrading (1 1 1) );\n{boundary}\n"
        ),
    );
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(fs), "mem", OpenOptions::default(), false).unwrap();
    s.execute("workflow.import", &Value::Null).unwrap();
    s
}

fn all_rest(extra: Value) -> Value {
    let mut call = json!({
        "region": "street", "replace": true,
        "x": [0, [2, 1], 1], "y": [0, [2, 1], 1], "z": [0, [2, 1], 1],
        "patches": {"west": "rest", "east": "rest", "south": "rest", "north": "rest", "ground": "rest", "top": "rest"},
        "faces": {}, "noFaces": [], "missing": [],
    });
    if let (Some(c), Some(e)) = (call.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            c.insert(k.clone(), v.clone());
        }
    }
    call
}

#[test]
fn nothing_of_the_dictionary_there_is_lost_unsaid() {
    let dict = "system/street/blockMeshDict";
    let rest = "( (0 4 7 3) (1 2 6 5) (0 1 5 4) (3 7 6 2) (4 5 6 7) )";
    // The older `patches` syntax: its wall is seen, and not dropped unsaid.
    let mut s = street_box(&format!("patches ( wall ground ( (0 3 2 1) ) patch rest {rest} );"));
    let e = s.execute("mesh.block", &all_rest(json!({}))).unwrap_err().to_string();
    assert!(e.contains("ground (wall)") && e.contains("dropPatches"), "{e}");
    // A patch renamed in the description reads as one dropped and one added: said.
    let mut s2 = street_box(&format!("patches ( wall ground ( (0 3 2 1) ) patch other {rest} );"));
    let e = s2.execute("mesh.block", &all_rest(json!({}))).unwrap_err().to_string();
    assert!(e.contains("the blocks name rest instead"), "{e}");
    let out = s.execute("mesh.block", &all_rest(json!({"dropPatches": ["ground"]}))).unwrap();
    assert_eq!(out.data["patchesRemoved"], json!(["ground"]), "{}", out.message);
    assert!(!s.case().unwrap().dict(dict).unwrap().to_string().contains("ground"));

    // A defaultPatch of its own: a wall, not dropped unsaid.
    let mut s = street_box(&format!(
        "boundary ( rest {{ type patch; faces {rest}; }} );\ndefaultPatch {{ name floor; type wall; }}"
    ));
    // Read as the blocks' patch floor on the ground, a wall; written again, it stays one.
    let g = s.case().unwrap().description().unwrap().0.region("street").unwrap().blocks.clone().unwrap();
    assert_eq!((g.side(umcf_model::blocks::Side::Ground), g.given_type("floor")), (Some("floor"), Some("wall")));
    let out = s.execute("mesh.block", &json!({"region": "street", "replace": true})).unwrap();
    assert_eq!((out.data["patchesRemoved"].clone(), out.data["typesChanged"].clone()), (json!([]), json!([])));
    assert!(s.case().unwrap().dict(dict).unwrap().to_string().contains("    floor\n    {\n        type wall;"));
    let e = s.execute("mesh.block", &all_rest(json!({"types": {"floor": null}}))).unwrap_err().to_string();
    assert!(e.contains("floor (wall)"), "{e}");

    // A defaultPatch typed patch (a snappyHexMesh background): kept a patch, through types.
    let mut s =
        street_box(&format!("boundary ( rest {{ type patch; faces {rest}; }} );\ndefaultPatch {{ type patch; }}"));
    let g = s.case().unwrap().description().unwrap().0.region("street").unwrap().blocks.clone().unwrap();
    assert_eq!(g.given_type("defaultFaces"), Some("patch"), "{:?}", g.types);
    let out = s.execute("mesh.block", &json!({"region": "street", "replace": true})).unwrap();
    assert_eq!(out.data["typesChanged"], json!([]), "{}", out.message);
    let text = s.case().unwrap().dict(dict).unwrap().to_string();
    assert!(text.contains("defaultPatch\n{\n    name defaultFaces;\n    type patch;\n}"), "{text}");
    // And without a type: empty, as OpenFOAM-8 takes it, said.
    let mut s = street_box(&format!(
        "boundary ( rest {{ type patch; faces {rest}; }} );\ndefaultPatch {{ name defaultFaces; }}"
    ));
    let out = s.execute("mesh.block", &json!({"region": "street", "replace": true})).unwrap();
    assert!(out.message.contains("defaultPatch has no type"), "{}", out.message);

    // Cell zones, curved edges, a scale: lost only when said.
    let mut s = street_box(&format!(
        "boundary ( rest {{ type patch; faces {rest}; }} ground {{ type wall; faces ( (0 3 2 1) ); }} );\nedges ( arc 0 1 (0.5 -0.1 0) );"
    ));
    s.case().unwrap();
    let call = all_rest(json!({"faces": {"ground": [[0, 0, 0, "ground"]]}, "types": {"ground": "wall"}}));
    let e = s.execute("mesh.block", &call).unwrap_err().to_string();
    assert!(e.contains("curved edges") && e.contains("dropSettings"), "{e}");
    let mut call = call;
    call["dropSettings"] = json!(true);
    let out = s.execute("mesh.block", &call).unwrap();
    assert_eq!(out.data["settingsLost"], json!(["curved edges (edges)"]), "{}", out.message);

    // Patches that can't all be read: written over only when said.
    let mut s = street_box("#include \"boundaryOfMine\"");
    let e = s.execute("mesh.block", &all_rest(json!({}))).unwrap_err().to_string();
    assert!(e.contains("can't all be read") && e.contains("unreadPatches"), "{e}");
    let out = s.execute("mesh.block", &all_rest(json!({"unreadPatches": true}))).unwrap();
    assert!(out.data["unreadPatches"].as_str().unwrap().contains("#include"), "{}", out.data);
    let mut s = street_box(&format!(
        "boundary ( rest {{ type $kind; faces {rest}; }} ground {{ type wall; faces ( (0 3 2 1) ); }} );"
    ));
    let e = s.execute("mesh.block", &all_rest(json!({"dropPatches": ["ground"]}))).unwrap_err().to_string();
    assert!(e.contains("patch rest has no plain type"), "{e}");

    // Entries the blocks don't hold: lost only when said.
    let mut s = street_box(&format!(
        "boundary ( rest {{ type patch; inGroups (outside); faces {rest}; }} ground {{ type wall; faces ( (0 3 2 1) ); }} );"
    ));
    let call = all_rest(json!({"faces": {"ground": [[0, 0, 0, "ground"]]}, "types": {"ground": "wall"}}));
    let e = s.execute("mesh.block", &call).unwrap_err().to_string();
    assert!(e.contains("rest (inGroups)") && e.contains("dropEntries"), "{e}");
    let mut call = call;
    call["dropEntries"] = json!(["rest"]);
    let out = s.execute("mesh.block", &call).unwrap();
    assert_eq!(out.data["entriesLost"], json!({"rest": ["inGroups"]}), "{}", out.message);

    // A cyclic or mapped type needs entries the blocks don't hold: refused.
    let e = s.execute("mesh.block", &json!({"region": "street", "types": {"rest": "cyclic"}})).unwrap_err().to_string();
    assert!(e.contains("cyclic needs entries of its own"), "{e}");
}

#[test]
// Native only: timed with the clock.
#[allow(clippy::disallowed_methods)]
fn a_blocks_entry_that_doesnt_read_isnt_written_over_and_many_keys_are_quick() {
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(example("of12/streetCanyon_CFDHAM")), "mem", OpenOptions::default(), false).unwrap();
    s.execute("workflow.import", &Value::Null).unwrap();
    let path = umcf_model::description::PATH;
    // The air's x made unreadable by hand: its other keys would be taken for absent.
    s.execute("dict.set", &json!({"file": path, "path": "regions/air/blocks/x", "value": "( 0 (5 one) 50 (3 1) 60 (3 1) 70 (3 1) 80 (6 1) 230 )"}))
        .unwrap();
    let before = s.case().unwrap().dict(path).unwrap().to_string();
    let e = s.execute("mesh.block", &json!({"region": "air", "x": [0, [5, 1], 230]})).unwrap_err().to_string();
    assert!(e.contains("don't read") && e.contains("regions/air/blocks/x"), "{e}");
    assert_eq!(s.case().unwrap().dict(path).unwrap().to_string(), before);
    // Taking them out is still allowed.
    s.execute("mesh.block", &json!({"region": "air", "remove": true})).unwrap();

    // A map of many keys: merged in one pass, or refused past the cap.
    let types: serde_json::Map<String, Value> = (0..10_000).map(|i| (format!("n{i}"), json!(null))).collect();
    let start = std::time::Instant::now();
    let e = s.execute("mesh.block", &json!({"region": "street", "types": types})).map(|o| o.message);
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    let _ = e;
    let many: serde_json::Map<String, Value> = (0..10_001).map(|i| (format!("n{i}"), json!("wall"))).collect();
    let e = s.execute("mesh.block", &json!({"region": "street", "types": many})).unwrap_err().to_string();
    assert!(e.contains("at most"), "{e}");
}

#[test]
fn a_dictionary_larger_than_the_case_reads_isnt_written() {
    // Just over the example's own dictionary, as checked out (CRLF on Windows: a byte more a
    // line), so that it is read and imported.
    let own = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/of12/streetCanyon_CFDHAM/system/air/blockMeshDict");
    let limit = std::fs::metadata(own).unwrap().len() + 200;
    let options = OpenOptions { dict_bytes: limit, ..OpenOptions::default() };
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(example("of12/streetCanyon_CFDHAM")), "mem", options, false).unwrap();
    s.execute("workflow.import", &Value::Null).unwrap();
    // More stations east of the canyon: a longer dictionary than the case reads.
    let mut x = vec![
        json!(0),
        json!([5, 1]),
        json!(50),
        json!([3, 1]),
        json!(60),
        json!([3, 1]),
        json!(70),
        json!([3, 1]),
        json!(80),
    ];
    for i in 1..=40 {
        x.push(json!([1, 1]));
        x.push(json!(80 + 10 * i));
    }
    let e = s.execute("mesh.block", &json!({"region": "air", "replace": true, "x": x})).unwrap_err().to_string();
    assert!(e.contains(&format!("more than the case reads as a dictionary ({limit})")), "{e}");
}

#[test]
fn a_dictionary_two_regions_read_isnt_written_for_one() {
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(example("of12/streetCanyon_CFDHAM")), "mem", OpenOptions::default(), false).unwrap();
    s.execute("workflow.import", &Value::Null).unwrap();
    let path = umcf_model::description::PATH;
    s.execute(
        "dict.set",
        &json!({"file": path, "path": "regions/street/mesh", "value": "( blockMesh \"system/air/blockMeshDict\" )"}),
    )
    .unwrap();
    let e = s.execute("mesh.block", &json!({"region": "air", "replace": true})).unwrap_err().to_string();
    assert!(e.contains("read by the mesh of region street too"), "{e}");
}

#[test]
fn long_parameter_lists_are_counted_before_they_are_read() {
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(example("of12/streetCanyon_CFDHAM")), "mem", OpenOptions::default(), false).unwrap();
    s.execute("workflow.import", &Value::Null).unwrap();
    let names: Vec<Value> = (0..10_001).map(|i| json!(format!("n{i}"))).collect();
    let e = s.execute("mesh.block", &json!({"region": "air", "noFaces": names})).unwrap_err().to_string();
    assert!(e.contains("noFaces has 10001 names, 10000 at most"), "{e}");
    let e = s
        .execute("mesh.block", &json!({"region": "air", "replace": true, "dropPatches": names}))
        .unwrap_err()
        .to_string();
    assert!(e.contains("dropPatches has 10001 names"), "{e}");
    let missing: Vec<Value> = (0..40_001).map(|_| json!(1)).collect();
    let e = s.execute("mesh.block", &json!({"region": "air", "missing": missing})).unwrap_err().to_string();
    assert!(e.contains("missing lists 40001 blocks, 40000 at most"), "{e}");
    let faces: Vec<Value> = (0..120_001).map(|_| json!(1)).collect();
    let e = s.execute("mesh.block", &json!({"region": "air", "faces": {"a": faces}})).unwrap_err().to_string();
    assert!(e.contains("faces lists more than 120000 faces"), "{e}");
}

#[test]
fn a_box_around_the_surfaces_makes_a_regions_blocks() {
    for version in [8, 12] {
        let dir = std::env::temp_dir().join(format!("umcf-engine-{}-box-{version}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Session::with_backup(".umcfgui/backup/test");
        s.execute("case.new", &canyon_params(&dir, version)).unwrap();
        // The description's text, its runs of spaces one.
        let desc = |s: &Session| {
            let t = s.case().unwrap().dict(umcf_model::description::PATH).unwrap().to_string();
            t.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
        };
        let region = |s: &Session| s.case().unwrap().description().unwrap().0.region("air").cloned().unwrap();
        // No surface yet.
        let e = s.execute("mesh.box", &json!({"region": "air", "margin": 10, "cellSize": 2})).unwrap_err();
        assert!(e.to_string().contains("no STL surface"), "{e}");
        s.execute("geometry.trees", &json!({"trees": [{"x": 10, "y": 20, "z": 0, "diameter": 4, "height": 6}]}))
            .unwrap();
        let e = s.execute("mesh.box", &json!({"region": "air"})).unwrap_err().to_string();
        assert!(e.contains("give margin"), "{e}");
        let e = s.execute("mesh.box", &json!({"region": "air", "margin": 10})).unwrap_err().to_string();
        assert!(e.contains("give cellSize or cells"), "{e}");
        let e = s
            .execute("mesh.box", &json!({"region": "air", "margin": 10, "cellSize": 2, "types": {"ground": "cyclic"}}))
            .unwrap_err()
            .to_string();
        assert!(e.starts_with("mesh.box: ") && !e.contains("mesh.block:"), "{e}");
        let e = s.execute("mesh.box", &json!({"region": "air", "margin": -1, "cellSize": 2})).unwrap_err().to_string();
        assert!(e.contains("isn't a distance of 0 or more"), "{e}");
        let e = s.execute("mesh.box", &json!({"region": "air", "margin": 10, "cellSize": 1e-6})).unwrap_err();
        assert!(e.to_string().contains("1000000000 cells"), "{e}");
        let e = s
            .execute("mesh.box", &json!({"region": "air", "margin": 10, "cellSize": 2, "surfaces": ["gone.stl"]}))
            .unwrap_err();
        assert!(e.to_string().contains("there is no surface constant/triSurface/gone.stl"), "{e}");
        assert!(region(&s).blocks.is_none() && region(&s).mesh.is_none());
        // The box: the crown's bounds, 10 m around but not below the ground, cubes of 2 m.
        let out = s.execute("mesh.box", &json!({"region": "air", "margin": 10, "cellSize": 2})).unwrap();
        let min = out.data["bounds"]["min"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect::<Vec<_>>();
        let max = out.data["bounds"]["max"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect::<Vec<_>>();
        assert_eq!(min[2], 0.0, "{}", out.data["bounds"]);
        let r = region(&s);
        assert_eq!(r.mesh, Some(umcf_model::workflow::MeshBuild::Block));
        let g = r.blocks.unwrap();
        for a in 0..3 {
            let (lo, hi) = (g.axes[a].stations[0], g.axes[a].stations[1]);
            let below = if a == 2 { 0.0 } else { 10.0 };
            assert_eq!(lo, min[a] - below, "{a}");
            assert!(hi >= max[a] + 10.0 && hi < max[a] + 12.0, "{a}: {hi}");
            assert_eq!(f64::from(g.axes[a].spans[0].cells) * 2.0, hi - lo, "{a}");
        }
        assert_eq!(g.sides.len(), 6);
        let text = desc(&s);
        assert!(text.contains("mesh blocks;"), "{text}");
        assert!(text.contains("surfaces ( trees.stl );"), "{text}");
        assert!(text.contains("margin ( 10 10 10 10 0 10 );"), "{text}");
        assert!(text.contains("cellSize 2;"), "{text}");
        let dict = "system/air/blockMeshDict";
        let written = s.case().unwrap().dict(dict).unwrap().to_string();
        assert!(umcf_model::blocks::untouched(&written), "{written}");
        assert!(out.message.contains("had no mesh: given mesh blocks;"), "{}", out.message);
        // The default patches of the fluid have their roles: the ground is a wall.
        assert!(out.message.contains("given their roles in system/umcfWorkflow: inlet, outlet, side, ground, top"));
        assert!(written.contains("    ground\n    {\n        type wall;"), "{written}");
        assert!(written.contains("    side\n    {\n        type patch;"), "{written}");
        let show = s.execute("workflow.show", &Value::Null).unwrap();
        assert_eq!(show.data["description"]["regions"][0]["box"]["margin"]["ground"], json!(0.0));
        assert_eq!(show.data["description"]["regions"][0]["box"]["cellSize"], json!(2.0));
        // No check finds fault with the box.
        let check = s.execute("case.check", &Value::Null).unwrap();
        let boxed: Vec<&Value> = check.data["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["code"] == "workflow.blocks" && d["message"].as_str().unwrap_or("").contains("box"))
            .collect();
        assert!(boxed.is_empty(), "{boxed:?}");
        // Counts instead of a size: the box as the margins make it, cellSize gone.
        let out = s.execute("mesh.box", &json!({"region": "air", "cells": [6, 6, 4]})).unwrap();
        assert_eq!(out.data["boxChanged"], json!(true));
        let text = desc(&s);
        assert!(text.contains("cells ( 6 6 4 );") && !text.contains("cellSize"), "{text}");
        let g = region(&s).blocks.unwrap();
        assert_eq!(g.axes[0].stations, [min[0] - 10.0, max[0] + 10.0]);
        // Again, nothing changes.
        let again = s.execute("mesh.box", &json!({"region": "air"})).unwrap();
        assert_eq!((again.data["written"].clone(), again.data["boxChanged"].clone()), (json!(false), json!(false)));
        // A patch changed with the box's own stations: the box stays.
        let x = out.data["blocks"]["x"].clone();
        let kept = s.execute("mesh.block", &json!({"region": "air", "x": x, "patches": {"top": "sky"}})).unwrap();
        assert!(!kept.message.contains("box of region air taken out"), "{}", kept.message);
        assert!(region(&s).mesh_box.is_some());
        s.execute("edit.undo", &Value::Null).unwrap();
        // Blocks edited by hand under the box: not made again from it without reshape.
        s.execute(
            "dict.set",
            &json!({"file": "system/umcfWorkflow", "path": "regions/air/blocks/z", "value": "( 0 (2 1) 4 (2 2) 20 )"}),
        )
        .unwrap();
        let e = s.execute("mesh.box", &json!({"region": "air"})).unwrap_err().to_string();
        assert!(
            e.starts_with("mesh.box: ") && e.contains("edited since its box made them") && e.contains("reshape"),
            "{e}"
        );
        s.execute("edit.undo", &Value::Null).unwrap();
        // Also an edit that keeps a box's shape: other stations, one span each.
        s.execute(
            "dict.set",
            &json!({"file": "system/umcfWorkflow", "path": "regions/air/blocks/z", "value": "( 0 (3 1) 30 )"}),
        )
        .unwrap();
        let e = s.execute("mesh.box", &json!({"region": "air"})).unwrap_err().to_string();
        assert!(e.contains("edited since its box made them") && e.contains("reshape"), "{e}");
        s.execute("edit.undo", &Value::Null).unwrap();
        // The box entry edited by hand isn't an edit of the blocks: made again from it.
        s.execute(
            "dict.set",
            &json!({"file": "system/umcfWorkflow", "path": "regions/air/box/margin", "value": "( 4 4 4 4 0 4 )"}),
        )
        .unwrap();
        let out = s.execute("mesh.box", &json!({"region": "air"})).unwrap();
        assert_eq!(region(&s).blocks.unwrap().axes[0].stations, [min[0] - 4.0, max[0] + 4.0]);
        assert!(!out.message.contains("in the undo history"), "{}", out.message);
        s.execute("edit.undo", &Value::Null).unwrap();
        s.execute("edit.undo", &Value::Null).unwrap();
        // A grid given by hand isn't the box's any more.
        let out = s.execute("mesh.block", &json!({"region": "air", "x": [0, [3, 1], 30]})).unwrap();
        assert!(out.message.contains("the box of region air taken out"), "{}", out.message);
        assert!(region(&s).mesh_box.is_none());
        // Then the box replaces it only when asked.
        let e = s.execute("mesh.box", &json!({"region": "air", "margin": 10, "cellSize": 2})).unwrap_err();
        assert!(e.to_string().contains("reshape"), "{e}");
        s.execute("edit.undo", &Value::Null).unwrap();
        assert!(region(&s).mesh_box.is_some());
        // Taken out: the blocks stay.
        s.execute("mesh.box", &json!({"region": "air", "remove": true})).unwrap();
        assert!(region(&s).mesh_box.is_none() && region(&s).blocks.is_some());
        let e = s.execute("mesh.box", &json!({"region": "air", "remove": true})).unwrap_err();
        assert!(e.to_string().contains("has no box"), "{e}");
        // Its blocks aren't the box's once it is out: added again only with reshape, said why.
        let e = s.execute("mesh.box", &json!({"region": "air", "margin": 5, "cellSize": 1})).unwrap_err();
        assert!(e.to_string().starts_with("mesh.box: ") && e.to_string().contains("taken out with remove"), "{e}");
        let out =
            s.execute("mesh.box", &json!({"region": "air", "margin": 5, "cellSize": 1, "reshape": true})).unwrap();
        assert!(out.message.contains("in the undo history"), "{}", out.message);
        // Saved: the description and the dictionary on disk.
        s.execute("case.save", &Value::Null).unwrap();
        let on_disk = std::fs::read_to_string(dir.join(dict)).unwrap();
        assert!(umcf_model::blocks::untouched(&on_disk));
        assert!(std::fs::read_to_string(dir.join("system/umcfWorkflow")).unwrap().contains("cellSize        1;"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_box_stands_on_the_ground_the_gravity_points_to() {
    // OpenFOAM-8 with y up, as the street canyon tutorials have it.
    let dir = std::env::temp_dir().join(format!("umcf-engine-{}-box-y", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::with_backup(".umcfgui/backup/test");
    let mut p = canyon_params(&dir, 8);
    p["up"] = json!("y");
    s.execute("case.new", &p).unwrap();
    s.execute("geometry.trees", &json!({"trees": [{"x": 10, "y": 20, "z": 0, "diameter": 4, "height": 6}]})).unwrap();
    // The wind from the east: the inlet and outlet swapped, still given their roles.
    let call = json!({"region": "air", "margin": 10, "cellSize": 2, "patches": {"west": "outlet", "east": "inlet"}});
    let out = s.execute("mesh.box", &call).unwrap();
    assert_eq!(out.data["ground"], json!("south"));
    assert!(!out.message.contains("no g read"), "{}", out.message);
    let min = out.data["bounds"]["min"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect::<Vec<_>>();
    let g = s.case().unwrap().description().unwrap().0.region("air").unwrap().blocks.clone().unwrap();
    // The ground is south (y min), without a margin; z has one on both sides.
    assert_eq!(g.axes[1].stations[0], min[1]);
    assert_eq!(g.axes[2].stations[0], min[2] - 10.0);
    assert_eq!(out.data["box"]["margin"]["south"], json!(0.0));
    assert_eq!(out.data["box"]["margin"]["ground"], json!(10.0));
    let sides: Vec<(String, String)> = g.sides.iter().map(|(s, n)| (s.name().to_string(), n.clone())).collect();
    let want = [
        ("west", "outlet"),
        ("east", "inlet"),
        ("south", "ground"),
        ("north", "top"),
        ("ground", "side"),
        ("top", "side"),
    ];
    assert_eq!(sides, want.map(|(a, b)| (a.to_string(), b.to_string())));
    // The case check finds no role out of place.
    let check = s.execute("case.check", &Value::Null).unwrap();
    let misplaced: Vec<&Value> =
        check.data["diagnostics"].as_array().unwrap().iter().filter(|d| d["code"] == "workflow.blocks").collect();
    assert!(misplaced.is_empty(), "{misplaced:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reshaping_a_grid_with_missing_blocks_drops_their_patch() {
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(example("of12/streetCanyon_CFDHAM")), "mem", OpenOptions::default(), false).unwrap();
    s.execute("workflow.import", &Value::Null).unwrap();
    s.execute("geometry.trees", &json!({"trees": [{"x": 10, "y": 20, "z": 0, "diameter": 4, "height": 6}]})).unwrap();
    let before = s.case().unwrap().description().unwrap().0.region("air").unwrap().blocks.clone().unwrap();
    assert!(!before.missing.is_empty() && !before.faces.is_empty());
    let call = json!({"region": "air", "margin": 10, "cellSize": 2, "reshape": true, "replace": true});
    // The dictionary's walls around the buildings are dropped only when named.
    let e = s.execute("mesh.box", &call).unwrap_err().to_string();
    assert!(e.starts_with("mesh.box: ") && e.contains("dropPatches"), "{e}");
    let mut names: Vec<String> = before.faces.iter().map(|(n, _)| n.clone()).collect();
    names.extend(before.sides.iter().filter(|(s, _)| *s == umcf_model::blocks::Side::Missing).map(|(_, n)| n.clone()));
    let mut call = call;
    call["dropPatches"] = json!(names);
    let out = s.execute("mesh.box", &call).unwrap();
    let g = s.case().unwrap().description().unwrap().0.region("air").unwrap().blocks.clone().unwrap();
    assert!(g.missing.is_empty() && g.faces.is_empty(), "{g:?}");
    assert!(!g.sides.iter().any(|(s, _)| *s == umcf_model::blocks::Side::Missing), "{g:?}");
    assert!(out.message.contains("in the undo history"), "{}", out.message);
}

/// The street canyon's vegetation: read from its scripts as split from the air by the trees,
/// set and taken out by `mesh.split`, checked by the case check, and written into Allprepare.
#[test]
fn a_region_split_from_the_air_by_the_trees() {
    for version in ["of12", "of8"] {
        let mut s = Session::with_backup(".umcfgui/backup/test");
        s.open(Box::new(example(&format!("{version}/streetCanyon_CFDHAM_veg"))), "mem", OpenOptions::default(), false)
            .unwrap();
        let out = s.execute("workflow.import", &Value::Null).unwrap();
        let veg = |out: &Outcome| {
            out.data["description"]["regions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["name"] == "vegetation")
                .unwrap()
                .clone()
        };
        assert_eq!(
            veg(&out)["mesh"],
            json!({ "from": "split", "of": "air", "zone": "trees", "dict": "system/air/topoSetDict" }),
            "{version}"
        );
        let notes = out.data["notes"].to_string();
        assert!(!notes.contains("splitMeshRegions") && !notes.contains("region1"), "{version}: {notes}");
        let split_codes = |s: &mut Session| {
            let out = s.execute("case.check", &Value::Null).unwrap();
            let all: Vec<Value> = out.data["diagnostics"].as_array().unwrap().clone();
            all.into_iter()
                .filter(|d| d["code"] == "workflow.split")
                .map(|d| d["message"].as_str().unwrap().to_string())
                .collect::<Vec<String>>()
        };
        assert_eq!(split_codes(&mut s), Vec::<String>::new(), "{version}");
        // The scripts split it.
        let out = s.execute("workflow.scripts", &json!({ "replace": true })).unwrap();
        let prepare = out.data["scripts"][0]["text"].as_str().unwrap().to_string();
        assert!(prepare.contains("splitMeshRegions -region vegetation -cellZones -overwrite"), "{prepare}");
        let dict = if version == "of8" { "system/../air/topoSetDict" } else { "system/air/topoSetDict" };
        assert!(prepare.contains(&format!("topoSet -region vegetation -dict {dict}\n")), "{prepare}");

        // A zone the dictionary doesn't make: said by the command and the check.
        let out = s.execute("mesh.split", &json!({ "region": "vegetation", "of": "air", "zone": "bushes" })).unwrap();
        assert!(out.message.contains("doesn't make the cell zone bushes"), "{}", out.message);
        assert_eq!(out.data["zones"], json!(["trees"]));
        let said = split_codes(&mut s);
        assert!(said.iter().any(|m| m.contains("doesn't make") && m.contains("trees")), "{said:?}");
        // A dictionary the case doesn't have.
        let out = s
            .execute("mesh.split", &json!({ "region": "vegetation", "of": "air", "zone": "trees", "dict": "system/vegetation/topoSetDict" }))
            .unwrap();
        assert!(out.message.contains("the case has no system/vegetation/topoSetDict"), "{}", out.message);
        assert_eq!(out.data["zones"], Value::Null);
        assert_eq!(veg(&out)["mesh"]["dict"], "system/vegetation/topoSetDict");
        // A zone named as a region: its directories would be removed. Refused, nothing changed.
        let before = s.case().unwrap().dict("system/umcfWorkflow").unwrap().to_string();
        for (params, says) in [
            (json!({ "region": "vegetation", "of": "air", "zone": "street" }), "named street, as a region"),
            (json!({ "region": "vegetation", "of": "air", "zone": "region1" }), "region1"),
            // The region itself, and a directory the case has (the tutorial's field backups).
            (json!({ "region": "vegetation", "of": "air", "zone": "vegetation" }), "named vegetation, as a region"),
            (json!({ "region": "vegetation", "of": "air", "zone": "air.bckp" }), "the case has 0/air.bckp"),
            (json!({ "region": "vegetation", "of": "vegetation", "zone": "trees" }), "its own mesh"),
            (json!({ "region": "vegetation", "of": "air" }), "zone"),
            (json!({ "region": "vegetation", "remove": true, "zone": "trees" }), "takes no"),
            (json!({ "region": "nope", "of": "air", "zone": "trees" }), "not in"),
            // The air has blocks.
            (json!({ "region": "air", "of": "street", "zone": "trees" }), "blocks"),
        ] {
            let e = s.execute("mesh.split", &params).unwrap_err().to_string();
            assert!(e.contains(says), "{params}: {e}");
            assert_eq!(s.case().unwrap().dict("system/umcfWorkflow").unwrap().to_string(), before);
        }
        // A region named as the parts outside the zone are: refused, and the check says so.
        s.execute("workflow.region", &json!({ "region": "region2", "kind": "fluid" })).unwrap();
        let e = s
            .execute("mesh.split", &json!({ "region": "vegetation", "of": "air", "zone": "trees" }))
            .unwrap_err()
            .to_string();
        assert!(e.contains("region named region2"), "{e}");
        let said = split_codes(&mut s);
        assert!(said.iter().any(|m| m.contains("a region is named region2")), "{said:?}");
        s.execute("edit.undo", &Value::Null).unwrap();
        // Split from a region listed after it, or from one that isn't described: the check says so.
        s.execute("workflow.region", &json!({ "region": "canopy", "kind": "vegetation" })).unwrap();
        s.execute("mesh.split", &json!({ "region": "vegetation", "of": "canopy", "zone": "trees" })).unwrap();
        let said = split_codes(&mut s);
        assert!(said.iter().any(|m| m.contains("which comes after it")), "{said:?}");
        s.execute("mesh.split", &json!({ "region": "vegetation", "of": "ghost", "zone": "trees" })).unwrap();
        let said = split_codes(&mut s);
        assert!(said.iter().any(|m| m.contains("not a region of the description")), "{said:?}");
        s.execute("edit.undo", &Value::Null).unwrap();
        s.execute("edit.undo", &Value::Null).unwrap();
        s.execute("edit.undo", &Value::Null).unwrap();
        // Taken out, and put back by undo.
        let out = s.execute("mesh.split", &json!({ "region": "vegetation", "remove": true })).unwrap();
        assert_eq!(veg(&out)["mesh"], Value::Null);
        assert!(s.execute("mesh.split", &json!({ "region": "vegetation", "remove": true })).is_err());
        s.execute("edit.undo", &Value::Null).unwrap();
        let d = s.case().unwrap().description().unwrap().0;
        assert!(matches!(d.region("vegetation").unwrap().mesh, Some(umcf_model::workflow::MeshBuild::Split(_))));
    }
}

/// A split's zone and dictionary against each other: a zone the clean-up names that the
/// dictionary doesn't make gives way to the one it makes, and a dictionary that makes other
/// zones too is refused by the scripts and named by the command and the check.
#[test]
fn a_splits_dictionary_makes_its_zone_alone() {
    let mut fs = example("of12/streetCanyon_CFDHAM_veg");
    let prepare = String::from_utf8(fs.read("Allprepare", 1 << 20).unwrap().unwrap()).unwrap();
    let prepare =
        prepare.replace("rm -rf system/vegetation/trees system/vegetation/region*", "rm -rf system/vegetation/oldSets");
    fs.insert("Allprepare", prepare.into_bytes());
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.open(Box::new(fs), "mem", OpenOptions::default(), false).unwrap();
    s.execute("workflow.import", &Value::Null).unwrap();
    let d = s.case().unwrap().description().unwrap().0;
    let Some(umcf_model::workflow::MeshBuild::Split(sp)) = &d.region("vegetation").unwrap().mesh else { panic!() };
    assert_eq!(sp.zone.as_deref(), Some("trees"));
    // The street's dictionary makes soil and brick.
    let out = s
        .execute(
            "mesh.split",
            &json!({ "region": "vegetation", "of": "air", "zone": "soil", "dict": "system/street/topoSetDict" }),
        )
        .unwrap();
    assert!(out.message.contains("makes other cell zones too (brick)"), "{}", out.message);
    let e = s.execute("workflow.scripts", &json!({ "replace": true })).unwrap_err().to_string();
    assert!(e.contains("other cell zones too (brick)"), "{e}");
    // A dictionary the case doesn't have: no script either (it would replace the mesh first).
    s.execute(
        "mesh.split",
        &json!({ "region": "vegetation", "of": "air", "zone": "trees", "dict": "system/vegetation/topoSetDict" }),
    )
    .unwrap();
    let e = s.execute("workflow.scripts", &json!({ "replace": true })).unwrap_err().to_string();
    assert!(e.contains("system/vegetation/topoSetDict isn't there"), "{e}");
    s.execute("edit.undo", &Value::Null).unwrap();
    let out = s.execute("case.check", &Value::Null).unwrap();
    let said = out.data["diagnostics"].to_string();
    assert!(said.contains("makes others too (brick)"), "{said}");
}

/// What on disk keeps the scripts from splitting: a directory of the zone's name that isn't a
/// region's, and a later time with a mesh of the region (topoSet and splitMeshRegions may read
/// it instead of the copy).
#[test]
fn a_split_isnt_written_over_what_the_case_has() {
    for (extra, says) in [
        ("constant/trees/polyMesh/faces", "the case has constant/trees"),
        ("3600/vegetation/polyMesh/faces", "the case has 3600/vegetation/polyMesh"),
    ] {
        let mut fs = example("of12/streetCanyon_CFDHAM_veg");
        fs.insert(extra, b"x".to_vec());
        let mut s = Session::with_backup(".umcfgui/backup/test");
        s.open(Box::new(fs), "mem", OpenOptions::default(), false).unwrap();
        s.execute("workflow.import", &Value::Null).unwrap();
        let e = s.execute("workflow.scripts", &json!({ "replace": true })).unwrap_err().to_string();
        assert!(e.contains(says), "{extra}: {e}");
        let out = s.execute("workflow.show", &json!({ "scripts": true })).unwrap();
        assert!(out.data["scriptsError"].as_str().unwrap().contains(says), "{extra}: {}", out.data["scriptsError"]);
    }
}

/// A box from `lo` to `hi` as an STL file, its normals outward; `open`: its top left out;
/// `solids`: an ASCII file whose bottom is a solid of its own (`base`, the rest `walls`).
fn block_stl(lo: [f32; 3], hi: [f32; 3], open: bool, solids: bool) -> Vec<u8> {
    use umcf_geom::stl::{Format, Stl, Triangle};
    let p = |i: usize| {
        let c = |a: usize| if (i >> a) & 1 == 1 { hi[a] } else { lo[a] };
        [c(0), c(1), c(2)]
    };
    // Bottom, top, then the sides.
    let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let mut triangles = Vec::new();
    for (k, q) in quads.into_iter().enumerate() {
        if open && k == 1 {
            continue;
        }
        for t in [[q[0], q[1], q[2]], [q[0], q[2], q[3]]] {
            let solid = if solids && k == 0 { 1 } else { 0 };
            triangles.push(Triangle { vertices: t.map(p), normal: [0.0; 3], solid });
        }
    }
    let (format, names) = if solids {
        (Format::Ascii, vec!["walls".to_string(), "base".to_string()])
    } else {
        (Format::Binary, Vec::new())
    };
    Stl { format, solids: names, triangles, notes: Vec::new(), openfoam: None, header_solid: false }.to_bytes()
}

#[test]
fn a_region_meshed_from_its_surfaces_by_snappy() {
    for version in [8, 12] {
        let dir = std::env::temp_dir().join(format!("umcf-engine-{}-snappy-{version}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Session::with_backup(".umcfgui/backup/test");
        s.execute("case.new", &canyon_params(&dir, version)).unwrap();
        let src = dir.with_extension("stl-sources");
        let _ = std::fs::remove_dir_all(&src);
        std::fs::create_dir_all(&src).unwrap();
        let import = |s: &mut Session, name: &str, bytes: Vec<u8>| {
            let path = src.join(name);
            std::fs::write(&path, bytes).unwrap();
            s.execute("geometry.import", &json!({ "path": path.to_str().unwrap(), "name": name, "replace": true }))
                .unwrap();
        };
        import(&mut s, "buildings.stl", block_stl([10.0, 10.0, 0.0], [20.0, 20.0, 15.0], false, false));
        import(&mut s, "trees.stl", block_stl([30.0, 10.0, 0.0], [34.0, 14.0, 6.0], true, false));
        s.execute("mesh.box", &json!({"region": "air", "margin": 20, "cellSize": 2})).unwrap();
        let desc = |s: &Session| {
            let t = s.case().unwrap().dict(umcf_model::description::PATH).unwrap().to_string();
            t.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
        };
        let region = |s: &Session| s.case().unwrap().description().unwrap().0.region("air").cloned().unwrap();
        let err = |s: &mut Session, p: Value| s.execute("mesh.snappy", &p).unwrap_err().to_string();
        let snappy_says = |s: &mut Session| -> Vec<String> {
            let check = s.execute("case.check", &Value::Null).unwrap();
            check.data["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|d| d["code"] == "workflow.snappy")
                .map(|d| d["message"].as_str().unwrap().to_string())
                .collect()
        };

        let buildings = json!({"mode": "cut", "level": [2, 3], "layers": 2, "role": "coupled"});

        let e = err(&mut s, json!({"region": "air", "surfaces": {"buildings": buildings}}));
        assert!(e.contains("give inside"), "{e}");
        let e = err(&mut s, json!({"region": "street", "inside": [1, 1, 1], "surfaces": {"buildings": buildings}}));
        assert!(e.contains("is a solid"), "{e}");
        let e =
            err(&mut s, json!({"region": "air", "inside": [0, 0, 5], "surfaces": {"buildings": {"level": [1, 2]}}}));
        assert!(e.contains("give its mode"), "{e}");
        let e = err(&mut s, json!({"region": "air", "inside": [0, 0, 5], "surfaces": {"buildings": {"mode": "cut"}}}));
        assert!(e.contains("cuts the mesh but has no level"), "{e}");
        let e = err(&mut s, json!({"region": "air", "inside": [15, 15, 5], "surfaces": {"buildings": buildings}}));
        assert!(e.contains("is inside surface buildings"), "{e}");
        let e = err(
            &mut s,
            json!({"region": "air", "inside": [0, 0, 5], "surfaces": {"trees": {"mode": "refine", "distance": 5}}}),
        );
        assert!(e.contains("surfaces.trees.distance isn't of its kind"), "{e}");
        let e = err(&mut s, json!({"region": "air", "inside": [0, 0, 500], "surfaces": {"buildings": buildings}}));
        assert!(e.contains("outside the region's blocks"), "{e}");
        let e = err(
            &mut s,
            json!({"region": "air", "inside": [0, 0, 5], "surfaces": {"gone": {"mode": "cut", "level": [1, 1]}}}),
        );
        assert!(e.contains("there is no surface constant/triSurface/gone.stl"), "{e}");
        let e = err(
            &mut s,
            json!({"region": "air", "inside": [0, 0, 5], "surfaces": {"ground": {"file": "buildings.stl", "mode": "cut", "level": [1, 1]}}}),
        );
        assert!(e.contains("makes the patch ground, which is a patch of the region's blocks"), "{e}");
        assert!(region(&s).snappy.is_none(), "nothing is changed by a refused call");

        let out = s
            .execute(
                "mesh.snappy",
                &json!({
                    "region": "air",
                    "inside": [0, 0, 5],
                    "surfaces": {
                        "buildings": buildings,
                        "trees": {"mode": "refine", "distance": [[1, 3], [3, 2]]},
                    },
                    "boxes": {"street": {"min": [0, 0, 0], "max": [40, 30, 4], "level": 1}},
                }),
            )
            .unwrap();
        let path = "system/snappyHexMeshDict.air";
        assert_eq!(out.data["file"], path);
        assert_eq!(out.data["written"], true);
        assert_eq!(out.data["meshChanged"], true);
        assert_eq!(out.data["surfaces"][0]["closed"], true);
        assert_eq!(out.data["surfaces"][1]["closed"], false);
        assert!(
            out.data["notes"]
                .as_array()
                .unwrap()
                .iter()
                .all(|n| !n.as_str().unwrap().contains("isn't one closed surface")),
            "a refining surface needn't be closed: {}",
            out.data["notes"]
        );
        let r = region(&s);
        assert_eq!(
            r.mesh,
            Some(umcf_model::workflow::MeshBuild::Root(vec![
                umcf_model::workflow::RootStep::BlockMesh("system/air/blockMeshDict".into()),
                umcf_model::workflow::RootStep::SnappyHexMesh(path.into()),
            ]))
        );
        assert!(
            r.patches.iter().any(|q| q.name == "buildings" && q.role == Some(umcf_model::description::Role::Coupled))
        );
        let text = desc(&s);
        assert!(text.contains("buildings { mode cut; level ( 2 3 ); layers 2; }"), "{text}");
        assert!(text.contains("trees { mode refine; distance ( ( 1 3 ) ( 3 2 ) ); }"), "{text}");
        let dict = s.case().unwrap().dict(path).unwrap().to_string();
        assert!(umcf_model::blocks::untouched(&dict), "{dict}");
        assert!(dict.contains("patchInfo { type wall; }"), "{dict}");
        assert!(dict.contains("locationInMesh ( 0 0 5 );"), "{dict}");
        // OpenFOAM-8's snappyHexMesh reads the root schemes: given ones, OpenFOAM-12's not.
        for f in ["system/fvSchemes", "system/fvSolution"] {
            assert_eq!(s.case().unwrap().dict(f).is_some(), version == 8, "{f}");
        }
        if version == 8 {
            assert!(out.message.contains("system/fvSchemes written"), "{}", out.message);
        }
        let show = s.execute("workflow.show", &Value::Null).unwrap();
        assert_eq!(show.data["description"]["regions"][0]["snappy"]["surfaces"]["trees"]["mode"], "refine");
        // The scripts run blockMesh and snappyHexMesh from the two dictionaries.
        let scripts = s.execute("workflow.show", &json!({"scripts": true})).unwrap();
        let all = scripts.data.to_string();
        assert!(all.contains("blockMesh -dict system/air/blockMeshDict"), "{all}");
        assert!(all.contains("snappyHexMesh -overwrite -dict system/snappyHexMeshDict.air"), "{all}");

        assert_eq!(snappy_says(&mut s), Vec::<String>::new());
        // Again with nothing new: nothing to write.
        let again = s.execute("mesh.snappy", &json!({"region": "air"})).unwrap();
        assert_eq!(again.data["written"], false, "{}", again.message);
        // An open surface that cuts is noted; a key given null is taken away.
        let out = s
            .execute(
                "mesh.snappy",
                &json!({"region": "air", "surfaces": {"trees": {"mode": "cut", "level": [1, 2], "distance": null}, "buildings": {"layers": null}}}),
            )
            .unwrap();
        assert!(
            out.message.contains("surface trees (constant/triSurface/trees.stl) isn't one closed surface"),
            "{}",
            out.message
        );
        assert!(desc(&s).contains("buildings { mode cut; level ( 2 3 ); }"), "{}", desc(&s));
        // A hand edit is kept unless replace.
        // The default expansion given: the same dictionary.
        s.execute("mesh.snappy", &json!({"region": "air", "expansion": 1.2})).unwrap();
        s.execute("dict.set", &json!({"file": path, "path": "snapControls/nSmoothPatch", "value": 5})).unwrap();
        let said = snappy_says(&mut s);
        assert!(said.iter().any(|m| m.contains("holding what the snappy entry of region air does")), "{said:?}");
        // Another patch type than the role's disagrees with it.
        s.execute(
            "dict.set",
            &json!({"file": path, "path": "castellatedMeshControls/refinementSurfaces/buildings/patchInfo/type", "value": "patch"}),
        )
        .unwrap();
        let said = snappy_says(&mut s);
        assert!(said.iter().any(|m| m.contains("not what the snappy entry of region air writes")), "{said:?}");
        s.execute(
            "dict.set",
            &json!({"file": path, "path": "castellatedMeshControls/refinementSurfaces/buildings/patchInfo/type", "value": "wall"}),
        )
        .unwrap();
        let said = snappy_says(&mut s);
        assert!(said.iter().any(|m| m.contains("holding what the snappy entry of region air does")), "{said:?}");
        // singleRegionName off (as OpenFOAM's switch reads it) names the patches otherwise.
        s.execute("dict.set", &json!({"file": path, "path": "singleRegionName", "value": "n"})).unwrap();
        let said = snappy_says(&mut s);
        assert!(said.iter().any(|m| m.contains("not what the snappy entry of region air writes")), "{said:?}");
        s.execute("dict.set", &json!({"file": path, "path": "singleRegionName", "value": "y"})).unwrap();
        let said = snappy_says(&mut s);
        assert!(said.iter().any(|m| m.contains("holding what the snappy entry of region air does")), "{said:?}");
        // An edit to what the entry holds disagrees with it.
        s.execute(
            "dict.set",
            &json!({"file": path, "path": "castellatedMeshControls/locationInMesh", "value": [2, 2, 5]}),
        )
        .unwrap();
        let said = snappy_says(&mut s);
        assert!(said.iter().any(|m| m.contains("not what the snappy entry of region air writes")), "{said:?}");
        let e = err(&mut s, json!({"region": "air", "inside": [1, 1, 5]}));
        assert!(e.contains("edited by hand"), "{e}");
        let out = s.execute("mesh.snappy", &json!({"region": "air", "inside": [1, 1, 5], "replace": true})).unwrap();
        assert_eq!(out.data["replaced"], true);
        // A surface of two solids makes a patch of each.
        import(&mut s, "towers.stl", block_stl([50.0, 10.0, 0.0], [55.0, 15.0, 10.0], false, true));
        let out = s
            .execute("mesh.snappy", &json!({"region": "air", "surfaces": {"towers": {"mode": "cut", "level": [1, 1]}}}))
            .unwrap();
        assert_eq!(out.data["surfaces"][2]["patches"], json!(["towers_walls", "towers_base"]));
        assert!(desc(&s).contains("towers { mode cut; level ( 1 1 ); solids ( walls base ); }"), "{}", desc(&s));
        // A role goes to each of its patches; layers to each.
        s.execute("mesh.snappy", &json!({"region": "air", "surfaces": {"towers": {"layers": 1, "role": "coupled"}}}))
            .unwrap();
        let r = region(&s);
        for p in ["towers_walls", "towers_base"] {
            assert!(
                r.patches.iter().any(|q| q.name == p && q.role == Some(umcf_model::description::Role::Coupled)),
                "{p}"
            );
        }
        assert!(!r.patches.iter().any(|q| q.name == "towers"));
        let dict = s.case().unwrap().dict(path).unwrap().to_string();
        assert!(dict.contains("towers_base { nSurfaceLayers 1; }"), "{dict}");
        // Switched to refining: its level and layers go with it.
        s.execute(
            "mesh.snappy",
            &json!({"region": "air", "surfaces": {"towers": {"mode": "refine", "distance": [[1, 1]]}}}),
        )
        .unwrap();
        assert!(desc(&s).contains("towers { mode refine; distance ( ( 1 1 ) ); }"), "{}", desc(&s));
        let show = s.execute("workflow.show", &Value::Null).unwrap();
        assert_eq!(show.data["description"]["regions"][0]["snappy"]["surfaces"]["towers"]["solids"], json!([]));
        // Cutting again, then the file of one solid: the geometry command says the entry reads it,
        // and its patch takes the role the solids' patches had.
        s.execute("mesh.snappy", &json!({"region": "air", "surfaces": {"towers": {"mode": "cut", "level": [1, 1]}}}))
            .unwrap();
        let path_src = src.join("towers.stl");
        std::fs::write(&path_src, block_stl([50.0, 10.0, 0.0], [55.0, 15.0, 10.0], false, false)).unwrap();
        let out = s
            .execute(
                "geometry.import",
                &json!({ "path": path_src.to_str().unwrap(), "name": "towers.stl", "replace": true }),
            )
            .unwrap();
        assert!(out.message.contains("the snappy entry of region air reads it"), "{}", out.message);
        let out = s.execute("mesh.snappy", &json!({"region": "air"})).unwrap();
        assert!(out.message.contains("given the role their surface's patches had: towers coupled"), "{}", out.message);
        assert!(desc(&s).contains("towers { mode cut; level ( 1 1 ); distance ( ( 1 1 ) ); }"), "{}", desc(&s));
        // A surface whose patch is coupled to a partner: the solids' new patches get no role,
        // and are listed.
        let huts = src.join("huts.stl");
        let put_huts = |s: &mut Session, solids: bool| {
            std::fs::write(&huts, block_stl([60.0, 10.0, 0.0], [64.0, 14.0, 4.0], false, solids)).unwrap();
            s.execute(
                "geometry.import",
                &json!({ "path": huts.to_str().unwrap(), "name": "huts.stl", "replace": true }),
            )
            .unwrap();
        };
        put_huts(&mut s, false);
        s.execute(
            "mesh.snappy",
            &json!({"region": "air", "surfaces": {"huts": {"mode": "cut", "level": [1, 1], "role": "coupled"}}}),
        )
        .unwrap();
        s.execute(
            "workflow.patch",
            &json!({"region": "air", "patch": "huts", "partner": {"region": "street", "patch": "huts"}}),
        )
        .unwrap();
        put_huts(&mut s, true);
        let out = s.execute("mesh.snappy", &json!({"region": "air"})).unwrap();
        assert!(
            out.message.contains(
                "patches without a role: huts_walls, huts_base (its earlier patches are coupled with a partner"
            ),
            "{}",
            out.message
        );
        let r = region(&s);
        assert!(r.patches.iter().all(|q| !q.name.starts_with("huts_")), "no role given");
        s.execute("mesh.snappy", &json!({"region": "air", "surfaces": {"huts": null}})).unwrap();
        // A block patch declared without faces is one snappyHexMesh fills: no clash.
        s.execute("mesh.block", &json!({"region": "air", "noFaces": ["trees"]})).unwrap();
        s.execute("mesh.snappy", &json!({"region": "air"})).unwrap();
        assert!(snappy_says(&mut s).iter().all(|m| !m.contains("makes the patch trees")));
        // A surface whose patch is a block patch's name: the case check says so too.
        s.execute(
            "dict.set",
            &json!({"file": umcf_model::description::PATH, "path": "regions/air/snappy/surfaces/ground", "value": "{ file towers.stl; mode cut; level ( 1 1 ); }"}),
        )
        .unwrap();
        let said = snappy_says(&mut s);
        assert!(
            said.iter().any(|m| m.contains("makes the patch ground, which is a patch of its blocks too")),
            "{said:?}"
        );
        // Taken out, the dictionary stays.
        s.execute("mesh.snappy", &json!({"region": "air", "remove": true})).unwrap();
        assert!(region(&s).snappy.is_none());
        assert!(s.case().unwrap().dict(path).is_some());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&src);
    }
}

#[test]
fn surfaces_with_features_are_listed_in_the_surface_features_dict() {
    for version in [8, 12] {
        let dir = std::env::temp_dir().join(format!("umcf-engine-{}-features-{version}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Session::with_backup(".umcfgui/backup/test");
        s.execute("case.new", &canyon_params(&dir, version)).unwrap();
        let src = dir.with_extension("stl-sources");
        let _ = std::fs::remove_dir_all(&src);
        std::fs::create_dir_all(&src).unwrap();
        for (name, lo, hi) in [
            ("buildings.stl", [10.0, 10.0, 0.0], [20.0, 20.0, 15.0]),
            ("tower.stl", [30.0, 10.0, 0.0], [34.0, 14.0, 20.0]),
        ] {
            let path = src.join(name);
            std::fs::write(&path, block_stl(lo, hi, false, false)).unwrap();
            s.execute("geometry.import", &json!({ "path": path.to_str().unwrap(), "name": name, "replace": true }))
                .unwrap();
        }
        s.execute("mesh.box", &json!({"region": "air", "margin": 20, "cellSize": 2})).unwrap();
        let at = umcf_model::snappy::FEATURES_DICT;
        let dict = |s: &Session| s.case().unwrap().dict(at).map(|d| d.to_string());
        let features_on = |s: &Session| s.case().unwrap().description().unwrap().0.features;
        let says = |s: &mut Session| -> Vec<String> {
            let check = s.execute("case.check", &Value::Null).unwrap();
            check.data["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|d| d["code"] == "workflow.snappy" && d["path"] == at)
                .map(|d| d["message"].as_str().unwrap().to_string())
                .collect()
        };
        assert!(!features_on(&s));

        // A link where the dictionary goes: refused, and nothing of the call kept.
        #[cfg(unix)]
        {
            let link = dir.join("system/surfaceFeaturesDict");
            std::os::unix::fs::symlink(dir.join("system/controlDict"), &link).unwrap();
            let desc_before = s.case().unwrap().description().map(|(d, _)| d.write());
            let e = s
                .execute(
                    "mesh.snappy",
                    &json!({"region": "air", "inside": [0, 0, 5], "surfaces": {"buildings": {"mode": "cut", "level": [1, 2], "features": 1}}}),
                )
                .unwrap_err()
                .to_string();
            assert!(e.contains("is a symbolic link"), "{e}");
            assert_eq!(s.case().unwrap().description().map(|(d, _)| d.write()), desc_before);
            assert!(s.case().unwrap().dict("system/snappyHexMeshDict.air").is_none());
            std::fs::remove_file(&link).unwrap();
        }
        // Without features, no dictionary.
        let out = s
            .execute(
                "mesh.snappy",
                &json!({"region": "air", "inside": [0, 0, 5], "surfaces": {"buildings": {"mode": "cut", "level": [1, 2]}}}),
            )
            .unwrap();
        assert_eq!(out.data["featuresWritten"], false);
        assert!(dict(&s).is_none());
        // With them: listed, and surfaceFeatures run first.
        let out = s
            .execute(
                "mesh.snappy",
                &json!({"region": "air", "surfaces": {"buildings": {"features": 3}, "tower": {"mode": "cut", "level": [1, 1], "features": 2}}}),
            )
            .unwrap();
        assert_eq!(out.data["featuresWritten"], true, "{}", out.message);
        assert!(out.message.contains("features yes in system/umcfWorkflow"), "{}", out.message);
        let text = dict(&s).unwrap();
        assert!(umcf_model::blocks::untouched(&text), "{text}");
        assert!(text.contains("surfaces\n(\n    \"buildings.stl\"\n    \"tower.stl\"\n);"), "{text}");
        assert!(features_on(&s));
        let scripts = s.execute("workflow.show", &json!({"scripts": true})).unwrap().data.to_string();
        assert!(scripts.contains("runApplication -o surfaceFeatures"), "{scripts}");
        let snappy = s.case().unwrap().dict("system/snappyHexMeshDict.air").unwrap().to_string();
        assert!(snappy.contains("{ file \"tower.eMesh\"; level 2; }"), "{snappy}");
        assert_eq!(says(&mut s), Vec::<String>::new());
        // Again: nothing new.
        let out = s.execute("mesh.snappy", &json!({"region": "air"})).unwrap();
        assert_eq!(out.data["featuresWritten"], false);
        // One fewer: the dictionary follows.
        s.execute("mesh.snappy", &json!({"region": "air", "surfaces": {"tower": {"features": null}}})).unwrap();
        assert!(!dict(&s).unwrap().contains("tower.stl"));
        // Edited by hand: kept, and what it doesn't list noted, until replace.
        s.execute("dict.set", &json!({"file": at, "path": "includedAngle", "value": 120})).unwrap();
        assert_eq!(says(&mut s), Vec::<String>::new(), "it lists what is asked for");
        let out = s.execute("mesh.snappy", &json!({"region": "air", "surfaces": {"tower": {"features": 1}}})).unwrap();
        assert_eq!(out.data["featuresWritten"], false);
        assert!(out.message.contains("doesn't list tower.stl"), "{}", out.message);
        let said = says(&mut s);
        assert!(said.iter().any(|m| m.contains("doesn't list tower.stl")), "{said:?}");
        let out = s.execute("mesh.snappy", &json!({"region": "air", "replace": true})).unwrap();
        assert_eq!(out.data["featuresWritten"], true);
        assert_eq!(says(&mut s), Vec::<String>::new());
        // A stale one umcfGui wrote is found by the check.
        s.execute(
            "dict.set",
            &json!({"file": "system/umcfWorkflow", "path": "regions/air/snappy/surfaces/tower/file", "value": "buildings.stl"}),
        )
        .unwrap();
        let said = says(&mut s);
        assert!(said.iter().any(|m| m.contains("mesh.snappy writes it again")), "{said:?}");
        // The entry taken out: its snappyHexMeshDict stays, and so do the surfaces it asks
        // features of.
        let before = dict(&s).unwrap();
        let out = s.execute("mesh.snappy", &json!({"region": "air", "remove": true})).unwrap();
        assert!(!out.message.contains(&format!("{at} written")), "{}", out.message);
        let text = dict(&s).unwrap();
        assert_eq!(text, before);
        assert!(text.contains("\"buildings.stl\"") && text.contains("\"tower.stl\""), "{text}");
        assert_eq!(says(&mut s), Vec::<String>::new());
        // Another region's call: the kept dictionary's features stay listed, also when no entry
        // could hold that dictionary (two inside points).
        s.execute(
            "dict.set",
            &json!({"file": "system/snappyHexMeshDict.air", "path": "castellatedMeshControls/insidePoints", "value": [[0, 0, 5], [1, 1, 5]]}),
        )
        .unwrap();
        s.execute(
            "mesh.snappy",
            &json!({"region": "vegetation", "inside": [0, 0, 5], "surfaces": {"buildings": {"mode": "refine", "distance": [[1, 1]]}}}),
        )
        .unwrap();
        let text = dict(&s).unwrap();
        assert!(text.contains("\"buildings.stl\"") && text.contains("\"tower.stl\""), "{text}");
        s.execute("edit.undo", &Value::Null).unwrap();
        s.execute("edit.undo", &Value::Null).unwrap();
        // edit.undo takes the last call back whole.
        s.execute("edit.undo", &Value::Null).unwrap();
        assert!(dict(&s).unwrap().contains("tower.stl"));
        // One of the case's own that lists every surface is kept, also with replace.
        s.execute("dict.set", &json!({"file": at, "path": "includedAngle", "value": 175})).unwrap();
        let out = s.execute("mesh.snappy", &json!({"region": "air", "replace": true})).unwrap();
        assert_eq!(out.data["featuresWritten"], false, "{}", out.message);
        assert!(dict(&s).unwrap().contains("includedAngle   175") || dict(&s).unwrap().contains("includedAngle 175"));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&src);
    }
}

/// The vegetation meshed from the air's background mesh (the windAroundBuildings chain): its
/// steps, the checks against the air's blocks, the scripts, and back to a blockMesh of its own.
#[test]
fn a_region_meshed_from_another_regions_background() {
    use umcf_model::workflow::{MeshBuild, RootStep};
    for version in [8, 12] {
        let dir = std::env::temp_dir().join(format!("umcf-engine-{}-background-{version}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Session::with_backup(".umcfgui/backup/test");
        s.execute("case.new", &canyon_params(&dir, version)).unwrap();
        let src = dir.with_extension("stl-sources");
        let _ = std::fs::remove_dir_all(&src);
        std::fs::create_dir_all(&src).unwrap();
        for (name, bytes) in [
            ("buildings.stl", block_stl([10.0, 10.0, 0.0], [20.0, 20.0, 15.0], false, false)),
            ("trees.stl", block_stl([30.0, 10.0, 1.0], [34.0, 14.0, 6.0], false, false)),
        ] {
            let path = src.join(name);
            std::fs::write(&path, bytes).unwrap();
            s.execute("geometry.import", &json!({ "path": path.to_str().unwrap(), "name": name, "replace": true }))
                .unwrap();
        }
        s.execute("mesh.box", &json!({"region": "air", "margin": 20, "cellSize": 2})).unwrap();
        let cut = |level: u32| json!({"mode": "cut", "level": [level, level]});
        s.execute("mesh.snappy", &json!({"region": "air", "inside": [0, 0, 5], "surfaces": {"buildings": cut(2)}}))
            .unwrap();
        let err = |s: &mut Session, p: Value| s.execute("mesh.snappy", &p).unwrap_err().to_string();
        let mesh = |s: &Session, r: &str| s.case().unwrap().description().unwrap().0.region(r).unwrap().mesh.clone();
        let veg = |extra: Value| {
            let mut p = json!({"region": "vegetation", "inside": [0, 0, 5], "surfaces": {"trees": cut(3)}});
            if let (Some(m), Value::Object(x)) = (p.as_object_mut(), extra) {
                m.extend(x);
            }
            p
        };
        // Not a region built before it by steps of its own starting with blockMesh.
        let e = err(&mut s, veg(json!({"background": "street"})));
        assert!(
            e.contains("can't start from the background of street: street isn't built before it (or has no mesh)"),
            "{e}"
        );
        let e = err(&mut s, veg(json!({"background": "roof"})));
        assert!(e.contains("roof isn't a region of system/umcfWorkflow"), "{e}");
        let e = err(&mut s, veg(json!({"background": "x".repeat(300)})));
        assert!(e.contains("background is the name of a region"), "{e}");
        let e = err(&mut s, veg(json!({"background": "vegetation"})));
        assert!(e.contains("its own background"), "{e}");
        // An empty name: its own blockMesh, as null (the vegetation has no blocks).
        s.execute("mesh.snappy", &veg(json!({"background": " "}))).unwrap();
        assert_eq!(
            mesh(&s, "vegetation"),
            Some(MeshBuild::Root(vec![
                RootStep::BlockMesh("system/vegetation/blockMeshDict".into()),
                RootStep::SnappyHexMesh("system/snappyHexMeshDict.vegetation".into())
            ]))
        );
        s.execute("edit.undo", &Value::Null).unwrap();
        assert_eq!(mesh(&s, "vegetation"), None);
        // A region named as the directory the background is kept in.
        s.execute("workflow.region", &json!({"region": "polyMesh.background.air", "kind": "fluid"})).unwrap();
        let e = err(&mut s, veg(json!({"background": "air"})));
        assert!(e.contains("a region named polyMesh.background.air, where it is kept"), "{e}");
        s.execute("edit.undo", &Value::Null).unwrap();
        let e = err(&mut s, veg(json!({"background": 3})));
        assert!(e.contains("background is the name of a region, or null"), "{e}");
        let e = err(&mut s, json!({"region": "air", "background": "vegetation"}));
        assert!(e.contains("vegetation isn't built before it"), "{e}");
        // The vegetation has no blocks: the air's are those checked.
        let e = err(&mut s, veg(json!({"background": "air", "inside": [0, 0, 500]})));
        assert!(e.contains("outside the blocks of region air, whose background it starts from"), "{e}");
        assert_eq!(mesh(&s, "vegetation"), None, "nothing is changed by a refused call");

        let out = s.execute("mesh.snappy", &veg(json!({"background": "air"}))).unwrap();
        assert!(
            out.data["notes"]
                .to_string()
                .contains("( background air snappyHexMesh system/snappyHexMeshDict.vegetation )"),
            "{}",
            out.data["notes"]
        );
        assert!(!out.data["notes"].to_string().contains("has no blocks"), "{}", out.data["notes"]);
        assert_eq!(
            mesh(&s, "vegetation"),
            Some(MeshBuild::Root(vec![
                RootStep::Background("air".into()),
                RootStep::SnappyHexMesh("system/snappyHexMeshDict.vegetation".into())
            ]))
        );
        let show = s.execute("workflow.show", &json!({"scripts": true})).unwrap();
        assert_eq!(show.data["description"]["regions"][2]["mesh"][0], json!({"step": "background", "of": "air"}));
        let prep = show.data["scripts"].to_string();
        assert!(prep.contains("cp -r constant/polyMesh/. constant/polyMesh.background.air/"), "{prep}");
        assert!(prep.contains("cp -r constant/polyMesh.background.air constant/polyMesh"), "{prep}");
        // The air's block patches come into the vegetation's mesh: noted, and checked until
        // the vegetation lists them.
        assert!(out.data["notes"].to_string().contains("aren't patches of region vegetation"), "{}", out.data["notes"]);
        let check = s.execute("case.check", &Value::Null).unwrap();
        let said = check.data["diagnostics"].to_string();
        assert!(said.contains("whose blocks' patches its mesh gets"), "{said}");
        for p in ["inlet", "outlet", "side", "ground", "top"] {
            s.execute("workflow.patch", &json!({"region": "vegetation", "patch": p, "role": p})).unwrap();
        }
        let check = s.execute("case.check", &Value::Null).unwrap();
        let said = check.data["diagnostics"].to_string();
        assert!(!said.contains("background"), "{said}");
        assert!(!said.contains("inside point"), "{said}");
        // The air's blocks changed so the vegetation's inside point is outside them: the case
        // check says so (mesh.snappy checked it against the blocks it saw).
        s.execute("mesh.block", &json!({"region": "air", "x": [2, [4, 1], 50]})).unwrap();
        let check = s.execute("case.check", &Value::Null).unwrap();
        let said = check.data["diagnostics"].to_string();
        assert!(
            said.contains(
                "region vegetation, snappy: the inside point (0 0 5) is outside the blocks its mesh starts from"
            ),
            "{said}"
        );
        s.execute("edit.undo", &Value::Null).unwrap();
        // The air can't be split while the vegetation starts from its background; the
        // vegetation's blocks are the air's; the air taken out names what started from it.
        let e =
            s.execute("mesh.split", &json!({"region": "air", "of": "street", "zone": "z"})).unwrap_err().to_string();
        assert!(e.contains("region vegetation starts from the background mesh of region air"), "{e}");
        let e = s
            .execute(
                "mesh.block",
                &json!({"region": "vegetation", "x": [0, [2, 1], 4], "y": [0, [2, 1], 4], "z": [0, [2, 1], 4]}),
            )
            .unwrap_err()
            .to_string();
        assert!(e.contains("is meshed from the background mesh of region air"), "{e}");
        let out = s.execute("workflow.region", &json!({"region": "air", "remove": true})).unwrap();
        assert!(out.message.contains("vegetation/mesh (background)"), "{}", out.message);
        s.execute("edit.undo", &Value::Null).unwrap();
        // Called again without background, it keeps starting from the air's.
        s.execute("mesh.snappy", &json!({"region": "vegetation", "inside": [0, 0, 6]})).unwrap();
        assert_eq!(mesh(&s, "vegetation").and_then(|m| m.background().map(str::to_string)).as_deref(), Some("air"));
        // The air's background stays its own blockMesh's while the vegetation starts from it,
        // and is checked when the steps no longer give it.
        let mut edited = s.case().unwrap().dict(umcf_model::description::PATH).unwrap().to_string();
        edited = edited.replace("( background air snappyHexMesh", "( background street snappyHexMesh");
        let at = dir.join(umcf_model::description::PATH);
        s.execute("case.save", &Value::Null).unwrap();
        std::fs::write(&at, &edited).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap() })).unwrap();
        let check = s.execute("case.check", &Value::Null).unwrap();
        let said = check.data["diagnostics"].to_string();
        assert!(said.contains("region vegetation starts from the background mesh of region street"), "{said}");
        let e = s.execute("workflow.scripts", &json!({"replace": true})).unwrap_err().to_string();
        assert!(e.contains("region vegetation, meshed from another region's background"), "{e}");
        // Steps with a later blockMesh (written by hand): a background over them is refused.
        let hand = edited.replace(
            "( background street snappyHexMesh",
            "( blockMesh blockMesh \"system/x/blockMeshDict\" snappyHexMesh",
        );
        std::fs::write(&at, &hand).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap() })).unwrap();
        let e = err(&mut s, json!({"region": "vegetation", "background": "air"}));
        assert!(e.contains("runs blockMesh after its first step"), "{e}");
        std::fs::write(&at, &edited).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap() })).unwrap();
        // null: its own blockMesh again.
        s.execute("mesh.snappy", &json!({"region": "vegetation", "background": Value::Null})).unwrap();
        assert_eq!(
            mesh(&s, "vegetation"),
            Some(MeshBuild::Root(vec![
                RootStep::BlockMesh("system/vegetation/blockMeshDict".into()),
                RootStep::SnappyHexMesh("system/snappyHexMeshDict.vegetation".into())
            ]))
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&src);
    }
}

#[test]
fn the_radiation_regions_view_factors_dict_is_edited_in_place() {
    use umcf_model::description::{PatchDesc, Role};
    for version in [8, 12] {
        let dir = std::env::temp_dir().join(format!("umcf-engine-{}-view-factors-{version}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Session::with_backup(".umcfgui/backup/test");
        s.execute("case.new", &canyon_params(&dir, version)).unwrap();
        let (mut d, _) = s.case().unwrap().description().unwrap();
        let patch = |name: &str, role: Role| PatchDesc {
            name: name.into(),
            role: Some(role),
            partner: Some(("air".into(), name.into())),
            from: Vec::new(),
            kind: None,
            view_factors: None,
        };
        d.regions.iter_mut().find(|r| r.name == "vegetation").unwrap().patches =
            vec![patch("top", Role::Sky), patch("ground", Role::Ground)];
        d.regions.iter_mut().find(|r| r.name == "air").unwrap().patches = vec![patch("top", Role::Top)];
        std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
        // The case's own, with what the description doesn't say.
        let vf = if version == 8 { "constant/vegetation/viewFactorsDict" } else { "system/vegetation/viewFactorsDict" };
        let own = "FoamFile { version 2.0; format ascii; class dictionary; object viewFactorsDict; }\n\
                   writeFacesAgglomeration false; // ours\n\
                   top\n{\n    nFacesInCoarsestLevel 99;\n    featureAngle 10;\n}\n";
        std::fs::write(dir.join(vf), own).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let text = |s: &Session| s.case().unwrap().dict(vf).unwrap().to_string();
        let said = |s: &mut Session| -> Vec<String> {
            let check = s.execute("case.check", &Value::Null).unwrap();
            check.data["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|d| d["code"] == "workflow.view-factors")
                .map(|d| format!("{}: {}", d["path"].as_str().unwrap_or(""), d["message"].as_str().unwrap_or("")))
                .collect()
        };
        assert_eq!(
            said(&mut s),
            [format!(
                "{vf}: the numbers of patches top, ground aren't those of the description (viewFactors, else the role's): workflow.dictionaries sets them in place"
            )]
        );
        // Edited in place, without replace: the numbers set, the rest kept.
        let out = s.execute("workflow.dictionaries", &json!({"region": "vegetation"})).unwrap();
        assert_eq!(out.data["edited"], json!([vf]), "{}", out.data);
        let now = text(&s);
        assert!(now.contains("writeFacesAgglomeration false; // ours"), "{now}");
        assert!(now.contains("nFacesInCoarsestLevel 10;") && !now.contains("99"), "{now}");
        assert!(now.contains("ground") && now.contains("nFacesInCoarsestLevel 50;"), "{now}");
        assert_eq!(said(&mut s), Vec::<String>::new());
        // Again: unchanged.
        let out = s.execute("workflow.dictionaries", &json!({"region": "vegetation"})).unwrap();
        assert_eq!(out.data["unchanged"], json!([vf]), "{}", out.data);
        // A patch's own numbers, through workflow.patch: written, shown in the description.
        let out = s
            .execute(
                "workflow.patch",
                &json!({"region": "vegetation", "patch": "top", "viewFactors": {"nFacesInCoarsestLevel": 300, "featureAngle": 12.5}}),
            )
            .unwrap();
        let top =
            &out.data["description"]["regions"].as_array().unwrap().iter().find(|r| r["name"] == "vegetation").unwrap()
                ["patches"][0];
        assert_eq!(top["viewFactors"], json!({"nFacesInCoarsestLevel": 300, "featureAngle": 12.5}), "{top}");
        // Set again: one entry, no stray `;` left behind or piled up in the description.
        for _ in 0..2 {
            s.execute(
                "workflow.patch",
                &json!({"region": "vegetation", "patch": "top", "viewFactors": {"nFacesInCoarsestLevel": 300, "featureAngle": 12.5}}),
            )
            .unwrap();
        }
        let desc = s.case().unwrap().dict("system/umcfWorkflow").unwrap();
        assert_eq!(desc.root.problems(), Vec::<String>::new());
        assert!(desc.to_string().contains("viewFactors { nFacesInCoarsestLevel 300; featureAngle 12.5; } }"), "{desc}");
        s.execute("workflow.dictionaries", &json!({})).unwrap();
        assert!(
            text(&s).contains("nFacesInCoarsestLevel 300;") && text(&s).contains("featureAngle 12.5;"),
            "{}",
            text(&s)
        );
        // Refused: another region's patch, numbers out of range, a wrong shape.
        for (params, says) in [
            (
                json!({"region": "air", "patch": "top", "viewFactors": {"nFacesInCoarsestLevel": 3}}),
                "viewFactors is read only for the patches of the radiation region (vegetation in system/umcfWorkflow)",
            ),
            (
                json!({"region": "vegetation", "patch": "top", "viewFactors": {"nFacesInCoarsestLevel": 0}}),
                "nFacesInCoarsestLevel is a whole number from 1",
            ),
            (
                json!({"region": "vegetation", "patch": "top", "viewFactors": {"nFacesInCoarsestLevel": 3, "mergeLevels": 2}}),
                "viewFactors is {\"nFacesInCoarsestLevel\"",
            ),
        ] {
            let e = s.execute("workflow.patch", &params).unwrap_err().to_string();
            assert!(e.contains(says), "{e}");
        }
        // Taken away: by its role again.
        s.execute("workflow.patch", &json!({"region": "vegetation", "patch": "top", "viewFactors": null})).unwrap();
        s.execute("workflow.dictionaries", &json!({})).unwrap();
        assert!(text(&s).contains("nFacesInCoarsestLevel 10;"), "{}", text(&s));
        // A macro for a number: left as it is, noted, the rest written.
        std::fs::write(dir.join(vf), own.replace("99", "$n")).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let out = s.execute("workflow.dictionaries", &json!({"region": "vegetation"})).unwrap();
        assert_eq!(out.data["left"], json!([vf]), "{}", out.data);
        assert!(
            out.data["notes"].to_string().contains("top/nFacesInCoarsestLevel isn't a plain number"),
            "{}",
            out.data
        );
        assert_eq!(
            said(&mut s),
            [format!(
                "{vf}: workflow.dictionaries can't set the patches' numbers in it: its top/nFacesInCoarsestLevel isn't a plain number: mend it by hand"
            )]
        );
        // One umcfGui wrote, unchanged since: written whole again (missing: written).
        std::fs::remove_file(dir.join(vf)).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let how = if version == 8 {
            "when the scripts don't give it another file (umcfGui's don't)"
        } else {
            "when the scripts give it this file (as umcfGui's do)"
        };
        assert_eq!(
            said(&mut s)[0],
            format!(
                "{vf}: not there: faceAgglomerate stops without it {how}; workflow.dictionaries writes it from the patches of region vegetation"
            )
        );
        let out = s.execute("workflow.dictionaries", &json!({"region": "vegetation"})).unwrap();
        assert_eq!(out.data["written"], json!([vf]), "{}", out.data);
        assert!(umcf_model::blocks::untouched(&text(&s)));
        assert_eq!(said(&mut s), Vec::<String>::new());
        // A patch's numbers changed since: umcfGui's written again, said so before.
        s.execute(
            "workflow.patch",
            &json!({"region": "vegetation", "patch": "ground", "viewFactors": {"nFacesInCoarsestLevel": 60}}),
        )
        .unwrap();
        assert!(said(&mut s)[0].contains("written by umcfGui otherwise than it writes region vegetation's now"));
        let out = s.execute("workflow.dictionaries", &json!({"region": "vegetation"})).unwrap();
        assert_eq!(out.data["written"], json!([vf]), "{}", out.data);
        assert!(text(&s).contains("nFacesInCoarsestLevel 60;\n    featureAngle    0;"), "{}", text(&s));
        assert!(text(&s).contains("skyPosVector    (0 0 1);"), "{}", text(&s));
        // The sky against the case's gravity: y up.
        let g = "FoamFile { version 2.0; format ascii; class uniformDimensionedVectorField; object g; }\n\
                 dimensions [0 1 -2 0 0 0 0];\nvalue (0 -9.81 0);\n";
        for r in ["air", "vegetation"] {
            std::fs::write(dir.join(format!("constant/{r}/g")), g).unwrap();
        }
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let out = s.execute("workflow.dictionaries", &json!({"region": "vegetation"})).unwrap();
        assert_eq!(out.data["written"], json!([vf]), "{}", out.data);
        assert!(text(&s).contains("skyPosVector    (0 1 0);"), "{}", text(&s));
        // A pattern that may give a patch its numbers: left, noted.
        std::fs::write(dir.join(vf), "FoamFile { version 2.0; format ascii; class dictionary; object viewFactorsDict; }\n\"gr.*\" { nFacesInCoarsestLevel 500; }\n").unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let out = s.execute("workflow.dictionaries", &json!({"region": "vegetation"})).unwrap();
        assert_eq!(out.data["left"], json!([vf]), "{}", out.data);
        assert!(out.data["notes"].to_string().contains("an entry by pattern"), "{}", out.data);
        assert!(said(&mut s)[0].contains("an entry by pattern"));
        // Radiation taken out: the patches' viewFactors aren't read, said so; nothing refused.
        let (mut d, _) = s.case().unwrap().description().unwrap();
        let rad = d.radiation.take();
        d.regions.iter_mut().find(|r| r.name == "vegetation").unwrap().patches[1].view_factors =
            Some(umcf_model::view_factors::Agglomeration { faces: 60, feature_angle: 0.0 });
        std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        assert_eq!(
            said(&mut s),
            [
                "system/umcfWorkflow: region vegetation: viewFactors of patch ground aren't read, as it isn't the radiation region (there is none): workflow.patch with viewFactors null takes them away"
            ]
        );
        s.execute("workflow.dictionaries", &Value::Null).unwrap();
        // A patch's viewFactors laid out by hand: its numbers set in it, its comment kept.
        d.radiation = rad;
        let text = d.write();
        let line = text.lines().find(|l| l.trim_start().starts_with("top") && l.contains("role sky")).unwrap();
        let hand = "top\n{\n    role sky;\n    partner ( air top );\n    viewFactors\n    {\n        // tuned\n        nFacesInCoarsestLevel 70;\n    }\n}";
        std::fs::write(dir.join("system/umcfWorkflow"), text.replace(line, hand)).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        s.execute(
            "workflow.patch",
            &json!({"region": "vegetation", "patch": "top", "viewFactors": {"nFacesInCoarsestLevel": 80, "featureAngle": 5}}),
        )
        .unwrap();
        let w = s.case().unwrap().dict("system/umcfWorkflow").unwrap().to_string();
        assert!(
            w.contains("// tuned") && w.contains("nFacesInCoarsestLevel 80;") && w.contains("featureAngle 5;"),
            "{w}"
        );
        // One that doesn't read (another key): refused, left as it is.
        let w = w.replace("// tuned", "mergeLevels 2;");
        std::fs::write(dir.join("system/umcfWorkflow"), &w).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let e = s
            .execute(
                "workflow.patch",
                &json!({"region": "vegetation", "patch": "top", "viewFactors": {"nFacesInCoarsestLevel": 90, "featureAngle": 5}}),
            )
            .unwrap_err()
            .to_string();
        assert!(e.contains("its viewFactors in system/umcfWorkflow holds another key (mergeLevels)"), "{e}");
        assert_eq!(s.case().unwrap().dict("system/umcfWorkflow").unwrap().to_string(), w);
        // A number out of range there: set over (nothing else lost).
        std::fs::write(
            dir.join("system/umcfWorkflow"),
            w.replace("mergeLevels 2;", "").replace("nFacesInCoarsestLevel 80;", "nFacesInCoarsestLevel 0;"),
        )
        .unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        s.execute(
            "workflow.patch",
            &json!({"region": "vegetation", "patch": "top", "viewFactors": {"nFacesInCoarsestLevel": 90, "featureAngle": 5}}),
        )
        .unwrap();
        let (d, problems) = s.case().unwrap().description().unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        let top = d.region("vegetation").unwrap().patches.iter().find(|p| p.name == "top").unwrap();
        assert_eq!(top.view_factors, Some(umcf_model::view_factors::Agglomeration { faces: 90, feature_angle: 5.0 }));
        // A number twice in it: refused, kept.
        let twice = s.case().unwrap().dict("system/umcfWorkflow").unwrap().to_string().replacen(
            "featureAngle 5;",
            "featureAngle 5; featureAngle 6;",
            1,
        );
        std::fs::write(dir.join("system/umcfWorkflow"), &twice).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let e = s
            .execute(
                "workflow.patch",
                &json!({"region": "vegetation", "patch": "top", "viewFactors": {"nFacesInCoarsestLevel": 95}}),
            )
            .unwrap_err()
            .to_string();
        assert!(e.contains("holds featureAngle given twice"), "{e}");
        assert_eq!(s.case().unwrap().dict("system/umcfWorkflow").unwrap().to_string(), twice);
        let w = twice.replacen("featureAngle 5; featureAngle 6;", "featureAngle 5;", 1);
        std::fs::write(dir.join("system/umcfWorkflow"), &w).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        // A macro for it: refused, kept.
        let w = s.case().unwrap().dict("system/umcfWorkflow").unwrap().to_string();
        let a = w.find("viewFactors\n").unwrap();
        let b = a + w[a..].find('}').unwrap() + 1;
        let w = format!("{}viewFactors $vf;{}", &w[..a], &w[b..]);
        std::fs::write(dir.join("system/umcfWorkflow"), &w).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let e = s
            .execute(
                "workflow.patch",
                &json!({"region": "vegetation", "patch": "top", "viewFactors": {"nFacesInCoarsestLevel": 90}}),
            )
            .unwrap_err()
            .to_string();
        assert!(e.contains("holds `$vf`"), "{e}");
        assert_eq!(s.case().unwrap().dict("system/umcfWorkflow").unwrap().to_string(), w);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn each_regions_change_dictionary_is_written_from_its_patches_roles_and_partners() {
    use umcf_model::description::{PatchDesc, Role};
    use umcf_model::workflow::RegionStep;
    for version in [8, 12] {
        let dir = std::env::temp_dir().join(format!("umcf-engine-{}-dictionaries-{version}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Session::with_backup(".umcfgui/backup/test");
        s.execute("case.new", &canyon_params(&dir, version)).unwrap();
        // Nothing to write while no region's steps run changeDictionary, and the radiation
        // region has no patches yet: noted.
        let out = s.execute("workflow.dictionaries", &json!({})).unwrap();
        assert!(out.message.starts_with("nothing to write"), "{}", out.message);
        assert!(
            out.data["notes"][0]
                .as_str()
                .unwrap()
                .starts_with("the radiation region vegetation describes no patch in system/umcfWorkflow"),
            "{}",
            out.data
        );
        // The canyon's coupling, as workflow.import reads it from a case.
        let (mut d, _) = s.case().unwrap().description().unwrap();
        let patch = |name: &str, role: Role, partner: Option<(&str, &str)>| PatchDesc {
            view_factors: None,
            name: name.into(),
            role: Some(role),
            partner: partner.map(|(r, p)| (r.into(), p.into())),
            from: Vec::new(),
            kind: None,
        };
        for r in &mut d.regions {
            r.steps = vec![RegionStep::ChangeDictionary];
            r.patches = match r.name.as_str() {
                "air" => vec![
                    patch("inlet", Role::Inlet, None),
                    patch("air_to_street", Role::Coupled, Some(("street", "street_to_air"))),
                ],
                "street" => vec![
                    patch("street_to_air", Role::Coupled, Some(("air", "air_to_street"))),
                    patch("bottom", Role::Bottom, None),
                ],
                _ => vec![
                    patch("inlet", Role::Sky, Some(("air", "inlet"))),
                    patch("ground", Role::Ground, Some(("air", "ground"))),
                    patch("air_to_street", Role::Coupled, Some(("air", "air_to_street"))),
                    patch("air_to_vegetation", Role::Canopy, None),
                ],
            };
        }
        std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap() })).unwrap();
        let out = s.execute("workflow.dictionaries", &json!({})).unwrap();
        assert_eq!(out.data["written"].as_array().unwrap().len(), 4, "{}", out.data);
        // The radiation region's viewFactorsDict, where the version's faceAgglomerate reads it,
        // each patch by its role.
        let vf = if version == 8 { "constant/vegetation/viewFactorsDict" } else { "system/vegetation/viewFactorsDict" };
        assert_eq!(out.data["written"][3], json!(vf), "{}", out.data);
        let vf = s.case().unwrap().dict(vf).unwrap().to_string();
        for (patch, faces) in [("ground", 50), ("air_to_street", 1000), ("air_to_vegetation", 10)] {
            assert!(
                vf.contains(&format!("{patch}\n{{\n    nFacesInCoarsestLevel {faces};\n    featureAngle    10;\n}}")),
                "{vf}"
            );
        }
        assert!(vf.contains("skyPosVector    (0 0 1);") && umcf_model::blocks::untouched(&vf), "{vf}");
        let text = |s: &Session, r: &str| {
            s.case().unwrap().dict(&format!("system/{r}/changeDictionaryDict")).unwrap().to_string()
        };
        let said = |s: &mut Session| -> Vec<String> {
            let check = s.execute("case.check", &Value::Null).unwrap();
            check.data["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|d| d["code"] == "workflow.change-dictionary")
                .map(|d| format!("{}: {}", d["path"].as_str().unwrap_or(""), d["message"].as_str().unwrap_or("")))
                .collect()
        };
        assert_eq!(said(&mut s), Vec::<String>::new());
        let (air, street, veg) = (text(&s, "air"), text(&s, "street"), text(&s, "vegetation"));
        assert!(umcf_model::blocks::untouched(&air), "{air}");
        // Only the patches with a partner, and the canopy.
        assert!(!air.contains("inlet") && !street.contains("bottom"), "{air}{street}");
        if version == 12 {
            assert!(air.contains("type            mappedWall;\n        method          nearest;\n        neighbourRegion street;\n        neighbourPatch  street_to_air;"), "{air}");
            assert!(street.contains("neighbourRegion air;\n        neighbourPatch  air_to_street;"), "{street}");
            // The vegetation twins: no method; the sky side open, the canopy the air's cells.
            assert!(!veg.contains("method"), "{veg}");
            assert!(veg.contains("inlet\n    {\n        type            mapped;\n"), "{veg}");
            assert!(veg.contains("ground\n    {\n        type            mappedWall;\n"), "{veg}");
            assert!(veg.contains("type            mappedInternal;\n        neighbourRegion air;\n        offsetMode      normal;\n        distance        0;"), "{veg}");
        } else {
            assert!(air.contains("type            mappedWall;\n        sampleMode      nearestPatchFace;\n        sampleRegion    street;\n        samplePatch     street_to_air;"), "{air}");
            assert!(veg.contains("inlet\n    {\n        type            mappedPatch;\n"), "{veg}");
            assert!(
                veg.contains(
                    "type            mappedWall;\n        sampleMode      nearestCell;\n        sampleRegion    air;"
                ),
                "{veg}"
            );
        }
        // Again: nothing to write.
        let out = s.execute("workflow.dictionaries", &json!({})).unwrap();
        assert_eq!(out.data["unchanged"].as_array().unwrap().len(), 4, "{}", out.data);
        // A partner changed: one umcfGui wrote is written over without replace.
        s.execute(
            "workflow.patch",
            &json!({"region": "street", "patch": "street_to_air", "partner": {"region": "air", "patch": "ground"}}),
        )
        .unwrap();
        let stale = said(&mut s);
        assert!(
            stale.len() == 1
                && stale[0].contains(
                    "system/street/changeDictionaryDict: written by umcfGui otherwise than it writes region street's now"
                ),
            "{stale:?}"
        );
        let out = s.execute("workflow.dictionaries", &json!({"region": "street"})).unwrap();
        assert_eq!(out.data["written"], json!(["system/street/changeDictionaryDict"]), "{}", out.data);
        assert!(!text(&s, "street").contains("air_to_street") && text(&s, "street").contains("ground"));
        s.execute("case.save", &json!({})).unwrap();
        // One edited by hand: refused without replace, nothing written; written over with it.
        let hand = dir.join("system/air/changeDictionaryDict");
        std::fs::write(&hand, "FoamFile { class dictionary; object changeDictionaryDict; }\nboundary { }\n").unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap() })).unwrap();
        s.execute("workflow.patch", &json!({"region": "street", "patch": "street_to_air", "partner": {"region": "air", "patch": "air_to_street"}}))
            .unwrap();
        let hand_said = said(&mut s);
        assert!(
            hand_said.iter().any(|m| m.contains(
                "system/air/changeDictionaryDict: the case's own doesn't map, or isn't known to map, the patches as the description of region air does (patch air_to_street isn't there)"
            )),
            "{hand_said:?}"
        );
        // One that leaves out the region air_to_street maps to: the mesh's is kept, unconfirmed.
        let key = if version == 8 { "sampleRegion" } else { "neighbourRegion" };
        let unsaid: String =
            air.lines().filter(|l| !l.trim_start().starts_with(key)).map(|l| format!("{l}\n")).collect();
        assert_ne!(unsaid, air, "{air}");
        std::fs::write(&hand, &unsaid).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        s.execute("workflow.patch", &json!({"region": "street", "patch": "street_to_air", "partner": {"region": "air", "patch": "air_to_street"}}))
            .unwrap();
        let unsaid_said = said(&mut s);
        assert!(
            unsaid_said.iter().any(|m| m.starts_with(
                "system/air/changeDictionaryDict: the case's own doesn't map, or isn't known to map, the patches as the description of region air does (patch air_to_street: the region it maps to isn't given there, so the mesh's is kept, which can't be confirmed (the description makes it street))"
            )),
            "{unsaid_said:?}"
        );
        // OpenFOAM-12 given the older key alone: it reads the newer first, which the mesh's
        // patch may keep, so the older one's isn't confirmed.
        if version == 12 {
            std::fs::write(&hand, air.replacen("neighbourRegion", "sampleRegion   ", 1)).unwrap();
            s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
            s.execute("workflow.patch", &json!({"region": "street", "patch": "street_to_air", "partner": {"region": "air", "patch": "air_to_street"}}))
                .unwrap();
            let older = said(&mut s);
            assert!(
                older.iter().any(|m| m.contains(
                    "(patch air_to_street: the region it maps to is given there as sampleRegion street only, which OpenFOAM-12 reads after neighbourRegion"
                )),
                "{older:?}"
            );
        }
        std::fs::write(&hand, "FoamFile { class dictionary; object changeDictionaryDict; }\nboundary { }\n").unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        s.execute("workflow.patch", &json!({"region": "street", "patch": "street_to_air", "partner": {"region": "air", "patch": "air_to_street"}}))
            .unwrap();
        let e = s.execute("workflow.dictionaries", &json!({})).unwrap_err().to_string();
        assert!(e.contains("system/air/changeDictionaryDict was edited by hand or not written by umcfGui"), "{e}");
        assert!(text(&s, "street").contains("ground"), "nothing written");
        let out = s.execute("workflow.dictionaries", &json!({"replace": true})).unwrap();
        assert_eq!(out.data["replaced"], json!(["system/air/changeDictionaryDict"]), "{}", out.data);
        assert!(text(&s, "air").contains("street_to_air"));
        // Undone: the hand edit is back.
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(text(&s, "air").contains("boundary { }"), "{}", text(&s, "air"));
        // Refused: a region that isn't there or doesn't run changeDictionary, a partner without
        // a role, a canopy with a partner.
        let e = s.execute("workflow.dictionaries", &json!({"region": "roof"})).unwrap_err().to_string();
        assert!(e.contains("region roof isn't in system/umcfWorkflow"), "{e}");
        s.execute("workflow.patch", &json!({"region": "street", "patch": "street_to_air", "role": null})).unwrap();
        let e = s.execute("workflow.dictionaries", &json!({"replace": true})).unwrap_err().to_string();
        assert!(
            e.contains("patch street_to_air of region street is coupled to air/air_to_street but has no role"),
            "{e}"
        );
        assert!(
            said(&mut s).iter().any(|m| m.contains("its changeDictionaryDict can't be written from the description"))
        );
        s.execute("workflow.patch", &json!({"region": "street", "patch": "street_to_air", "role": "coupled"})).unwrap();
        s.execute("workflow.patch", &json!({"region": "vegetation", "patch": "air_to_vegetation", "partner": {"region": "air", "patch": "inlet"}}))
            .unwrap();
        let e = s.execute("workflow.dictionaries", &json!({"replace": true})).unwrap_err().to_string();
        assert!(e.contains("is the canopy and coupled to air/inlet"), "{e}");
        s.execute("workflow.patch", &json!({"region": "vegetation", "patch": "air_to_vegetation", "partner": null}))
            .unwrap();
        // A name that isn't a plain word (a quoted one in the description) isn't written: it
        // would change the dictionary's syntax.
        s.execute("case.save", &json!({})).unwrap();
        let (mut odd, _) = s.case().unwrap().description().unwrap();
        for r in &mut odd.regions {
            for p in &mut r.patches {
                if p.name == "street_to_air" {
                    p.name = "street_to_air { type wall; }".into();
                }
                if let Some((_, with)) = &mut p.partner
                    && with == "street_to_air"
                {
                    *with = "street_to_air { type wall; }".into();
                }
            }
        }
        let before = std::fs::read_to_string(dir.join("system/umcfWorkflow")).unwrap();
        std::fs::write(dir.join("system/umcfWorkflow"), odd.write()).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap() })).unwrap();
        let e = s.execute("workflow.dictionaries", &json!({"replace": true})).unwrap_err().to_string();
        assert!(e.contains("`street_to_air { type wall; }` isn't a plain OpenFOAM word"), "{e}");
        assert!(
            said(&mut s)
                .iter()
                .any(|m| m.contains("can't be written from the description")
                    && m.contains("isn't a plain OpenFOAM word")),
            "{:?}",
            said(&mut s)
        );
        std::fs::write(dir.join("system/umcfWorkflow"), before).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap() })).unwrap();
        // One that doesn't load isn't written over, even with replace: nothing is written.
        s.execute("case.save", &json!({})).unwrap();
        std::fs::write(dir.join("system/street/changeDictionaryDict"), "boundary {").unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap() })).unwrap();
        let e = s.execute("workflow.dictionaries", &json!({"replace": true})).unwrap_err().to_string();
        assert!(e.contains("system/street/changeDictionaryDict is there but doesn't load as a dictionary"), "{e}");
        assert!(said(&mut s).iter().any(|m| m.contains("system/street/changeDictionaryDict: doesn't load")));
        std::fs::remove_file(dir.join("system/street/changeDictionaryDict")).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap() })).unwrap();
        assert!(said(&mut s).iter().any(|m| m.contains("system/street/changeDictionaryDict: not there")));
        // A region whose steps don't run changeDictionary: refused when named, noted otherwise.
        let (mut d, _) = s.case().unwrap().description().unwrap();
        if let Some(r) = d.regions.iter_mut().find(|r| r.name == "street") {
            r.steps.clear();
        }
        std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap() })).unwrap();
        // It describes patches, whose fields may be given entries: not refused, its
        // changeDictionaryDict noted.
        let out = s.execute("workflow.dictionaries", &json!({"region": "street"})).unwrap();
        assert_eq!(
            out.data["notes"],
            json!([
                "region street has coupled patches, but its steps don't run changeDictionary: its dictionary isn't written"
            ]),
            "{}",
            out.data
        );
        let out = s.execute("workflow.dictionaries", &json!({"replace": true})).unwrap();
        assert!(
            out.data["notes"][0]
                .as_str()
                .unwrap()
                .contains("region street has coupled patches, but its steps don't run changeDictionary"),
            "{}",
            out.data
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn each_create_patch_dict_is_written_from_the_patches_made_of_others() {
    use umcf_model::workflow::RegionStep;
    for version in [8, 12] {
        let dir = std::env::temp_dir().join(format!("umcf-engine-{}-create-patch-{version}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Session::with_backup(".umcfgui/backup/test");
        s.execute("case.new", &canyon_params(&dir, version)).unwrap();
        // The air's buildings made of blockMesh's defaultFaces after its mesh, the street's sides
        // too; the other regions run no createPatch.
        let (mut d, _) = s.case().unwrap().description().unwrap();
        for r in &mut d.regions {
            r.steps = match r.name.as_str() {
                "air" | "street" => vec![RegionStep::CreatePatch],
                _ => Vec::new(),
            };
        }
        std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let out = s
            .execute(
                "workflow.patch",
                &json!({"region": "air", "patch": "buildings", "role": "coupled", "from": ["defaultFaces"]}),
            )
            .unwrap();
        assert_eq!(out.message, "system/umcfWorkflow: patch buildings of region air added");
        let air =
            out.data["description"]["regions"].as_array().unwrap().iter().find(|r| r["name"] == "air").unwrap().clone();
        let buildings = air["patches"].as_array().unwrap().iter().find(|p| p["name"] == "buildings").unwrap().clone();
        assert_eq!(buildings["from"], json!(["defaultFaces"]));
        s.execute(
            "workflow.patch",
            &json!({"region": "street", "patch": "sides", "role": "side", "from": ["defaultFaces", "region1_to_.*"]}),
        )
        .unwrap();
        let desc = s.case().unwrap().dict("system/umcfWorkflow").unwrap().to_string();
        assert!(desc.contains("sides           { role side; from ( defaultFaces \"region1_to_.*\" ); }"), "{desc}");
        // A type of its own, over the role's; a mapped one refused.
        s.execute("workflow.patch", &json!({"region": "street", "patch": "sides", "type": "symmetryPlane"})).unwrap();
        let e = s
            .execute("workflow.patch", &json!({"region": "street", "patch": "sides", "type": "mappedWall"}))
            .unwrap_err();
        assert!(e.to_string().contains("type mappedWall needs entries of its own"), "{e}");
        let out = s.execute("workflow.patch", &json!({"region": "street", "patch": "sides", "type": null})).unwrap();
        let street = out.data["description"]["regions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == "street")
            .unwrap()
            .clone();
        let sides = street["patches"].as_array().unwrap().iter().find(|p| p["name"] == "sides").unwrap().clone();
        assert_eq!(sides["type"], Value::Null);
        // A type only with from.
        let e = s.execute("workflow.patch", &json!({"region": "air", "patch": "inlet", "type": "wall"})).unwrap_err();
        assert!(e.to_string().contains("a type is read only for a patch createPatch makes (from)"), "{e}");
        s.execute("workflow.patch", &json!({"region": "street", "patch": "sides", "type": "wall"})).unwrap();
        let e = s.execute("workflow.patch", &json!({"region": "street", "patch": "sides", "from": null})).unwrap_err();
        assert!(e.to_string().contains("give from too, or take the type away (null)"), "{e}");
        s.execute("workflow.patch", &json!({"region": "street", "patch": "sides", "type": null})).unwrap();
        // Refused: a source with a quote, an empty list.
        let e =
            s.execute("workflow.patch", &json!({"region": "street", "patch": "sides", "from": ["a\"b"]})).unwrap_err();
        assert!(e.to_string().contains("is neither a plain OpenFOAM name nor a pattern"), "{e}");
        let e = s.execute("workflow.patch", &json!({"region": "street", "patch": "sides", "from": []})).unwrap_err();
        assert!(e.to_string().contains("from is a list of patch names, or null"), "{e}");
        let said = |s: &mut Session| -> Vec<String> {
            let check = s.execute("case.check", &Value::Null).unwrap();
            check.data["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|d| d["code"] == "workflow.create-patch")
                .map(|d| format!("{}: {}", d["path"].as_str().unwrap_or(""), d["message"].as_str().unwrap_or("")))
                .collect()
        };
        assert_eq!(
            said(&mut s),
            [
                "system/air/createPatchDict: not there, and createPatch reads it: workflow.dictionaries writes it from the patches of region air",
                "system/street/createPatchDict: not there, and createPatch reads it: workflow.dictionaries writes it from the patches of region street",
            ]
        );
        let out = s.execute("workflow.dictionaries", &json!({})).unwrap();
        assert_eq!(
            out.data["written"],
            json!(["system/air/createPatchDict", "system/street/createPatchDict"]),
            "{}",
            out.data
        );
        assert_eq!(said(&mut s), Vec::<String>::new());
        let air = s.case().unwrap().dict("system/air/createPatchDict").unwrap().to_string();
        assert!(umcf_model::blocks::untouched(&air), "{air}");
        assert!(
            air.contains("name            buildings;") && air.contains("patches         ( defaultFaces );"),
            "{air}"
        );
        assert_eq!(air.contains("pointSync false;"), version == 8, "{air}");
        let street = s.case().unwrap().dict("system/street/createPatchDict").unwrap().to_string();
        assert!(
            street.contains("type            wall;") && street.contains("( defaultFaces \"region1_to_.*\" )"),
            "{street}"
        );
        // One region only: its dictionary.
        let out = s.execute("workflow.dictionaries", &json!({"region": "street"})).unwrap();
        assert_eq!(out.data["unchanged"], json!(["system/street/createPatchDict"]), "{}", out.data);
        // Edited by hand: said, kept without replace, written with it.
        s.execute("case.save", &json!({})).unwrap();
        let hand = dir.join("system/air/createPatchDict");
        std::fs::write(
            &hand,
            "FoamFile { class dictionary; object createPatchDict; }\npointSync false;\npatches ( { name buildings; patchInfo { type wall; } constructFrom patches; patches ( other ); } );\n",
        )
        .unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let hand_said = said(&mut s);
        assert_eq!(hand_said.len(), 1, "{hand_said:?}");
        assert!(
            hand_said[0].starts_with(
                "system/air/createPatchDict: the case's own makes the patches otherwise than the description of region air does (patch buildings is made of ( other ) there, the description makes it of ( defaultFaces ))"
            ),
            "{hand_said:?}"
        );
        let e = s.execute("workflow.dictionaries", &json!({})).unwrap_err().to_string();
        assert!(e.contains("system/air/createPatchDict was edited by hand"), "{e}");
        let out = s.execute("workflow.dictionaries", &json!({"replace": true})).unwrap();
        assert_eq!(out.data["replaced"], json!(["system/air/createPatchDict"]), "{}", out.data);
        assert_eq!(said(&mut s), Vec::<String>::new());
        // One making what the description doesn't hold: never written over, even with replace.
        s.execute("case.save", &json!({})).unwrap();
        std::fs::write(
            &hand,
            "FoamFile { class dictionary; object createPatchDict; }\npointSync false;\npatches ( { name buildings; patchInfo { type wall; } constructFrom patches; patches ( defaultFaces ); } { name cyc; patchInfo { type cyclic; neighbourPatch cyc2; } constructFrom patches; patches ( a ); } );\n",
        )
        .unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let before = std::fs::read_to_string(&hand).unwrap();
        let out = s.execute("workflow.dictionaries", &json!({"replace": true})).unwrap();
        assert!(out.message.contains("1 file left as it is"), "{}", out.message);
        // Left as it is isn't the same as described already.
        assert!(!out.message.starts_with("the dictionaries are as"), "{}", out.message);
        assert_eq!(out.data["left"], json!(["system/air/createPatchDict"]), "{}", out.data);
        // Nothing written: no step in the history, what can be redone stays.
        s.execute("workflow.patch", &json!({"region": "air", "patch": "extra", "role": "side"})).unwrap();
        s.execute("edit.undo", &Value::Null).unwrap();
        let undo = s.history().0.len();
        let journal = s.journal().len();
        let again = s.execute("workflow.dictionaries", &json!({"region": "air", "replace": true})).unwrap();
        assert!(again.unchanged, "{}", again.message);
        assert!(s.can_redo());
        assert_eq!(s.history().0.len(), undo);
        // Kept in the journal: replayed on another case, it may write there.
        assert_eq!(s.journal().len(), journal + 1);
        let many: Vec<String> = (0..65).map(|i| format!("p{i}")).collect();
        let e = s
            .execute("workflow.patch", &json!({"region": "air", "patch": "buildings", "from": many}))
            .unwrap_err()
            .to_string();
        assert!(e.contains("from names more than 64 patches"), "{e}");
        assert!(
            out.data["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().contains(
                "system/air/createPatchDict holds what system/umcfWorkflow doesn't (patch cyc): left as it is"
            )),
            "{}",
            out.data
        );
        s.execute("case.save", &json!({})).unwrap();
        assert_eq!(std::fs::read_to_string(&hand).unwrap(), before);
        let kept_said = said(&mut s);
        assert!(
            kept_said[0].contains(
                "(patch cyc is made there, the description doesn't make it (from)): it holds what the description can't"
            ),
            "{kept_said:?}"
        );
        let fresh = umcf_model::create_patch::dict(
            &umcf_model::create_patch::targets(&s.case().unwrap().description().unwrap().0, Some("air")).unwrap()[0],
            if version == 8 { umcf_core::OfVersion::V8 } else { umcf_core::OfVersion::V12 },
        );
        // The same patches, but more the description can't hold: said, though nothing differs.
        std::fs::write(&hand, format!("{fresh}\nwriteCyclicMatch true;\n")).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let more = said(&mut s);
        assert!(
            more.len() == 1 && more[0].contains("shows no difference from the patches the description of region air makes (what a macro or directive gives isn't compared), but holds what it can't (its writeCyclicMatch)"),
            "{more:?}"
        );
        std::fs::write(&hand, fresh).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        assert_eq!(said(&mut s), Vec::<String>::new());
        // Taken away: written over (umcfGui's own) with nothing to make.
        s.execute("workflow.patch", &json!({"region": "air", "patch": "buildings", "from": null})).unwrap();
        assert!(said(&mut s)[0].starts_with("system/air/createPatchDict: written by umcfGui otherwise"));
        let out = s.execute("workflow.dictionaries", &json!({})).unwrap();
        assert_eq!(out.data["written"], json!(["system/air/createPatchDict"]), "{}", out.data);
        assert!(s.case().unwrap().dict("system/air/createPatchDict").unwrap().to_string().contains("patches\n(\n);"));
        // A patch made of others in a region that runs no createPatch: refused, said.
        s.execute(
            "workflow.patch",
            &json!({"region": "vegetation", "patch": "air_to_vegetation", "role": "canopy", "from": ["x"]}),
        )
        .unwrap();
        let e = s.execute("workflow.dictionaries", &json!({})).unwrap_err().to_string();
        assert!(e.contains("patch air_to_vegetation of region vegetation is made by createPatch (from), but the region's mesh and steps don't run createPatch"), "{e}");
        assert!(
            said(&mut s)[0]
                .starts_with("system/umcfWorkflow: the createPatchDicts can't be written from the description")
        );
        // The radiation region has its viewFactorsDict to write: asked for, the same refusal.
        let e = s.execute("workflow.dictionaries", &json!({"region": "vegetation"})).unwrap_err().to_string();
        assert!(e.contains("patch air_to_vegetation of region vegetation is made by createPatch (from)"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// `workflow.zone` and the files that make the zones: a region's topoSetDict, OpenFOAM-8's setSet
/// batch, said by the case check while missing or otherwise, written by `workflow.dictionaries`
/// (a case's own edited by hand only with replace, one holding what the zones can't say never).
#[test]
fn each_topo_set_file_is_written_from_the_zones() {
    use umcf_model::workflow::RegionStep;
    for version in [8, 12] {
        let dir = std::env::temp_dir().join(format!("umcf-engine-{}-topo-set-{version}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Session::with_backup(".umcfgui/backup/test");
        s.execute("case.new", &canyon_params(&dir, version)).unwrap();
        // The air runs topoSet, the street setSet with its batch (OpenFOAM-12: topoSet).
        let (mut d, _) = s.case().unwrap().description().unwrap();
        for r in &mut d.regions {
            r.steps = match r.name.as_str() {
                "air" => vec![RegionStep::Sets { setset_batch: None }],
                "street" => vec![RegionStep::Sets { setset_batch: Some("system/street/setset.batch".into()) }],
                _ => Vec::new(),
            };
        }
        std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let out = s
            .execute(
                "workflow.zone",
                &json!({"region": "street", "zone": "soil", "min": [-1000, -1000, -10], "max": [1000, 1000, -0.1]}),
            )
            .unwrap();
        assert_eq!(out.message, "system/umcfWorkflow: zone soil of region street added");
        let street = out.data["description"]["regions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == "street")
            .unwrap()
            .clone();
        assert_eq!(
            street["zones"],
            json!([{"name": "soil", "min": [-1000.0, -1000.0, -10.0], "max": [1000.0, 1000.0, -0.1]}])
        );
        s.execute(
            "workflow.zone",
            &json!({"region": "street", "zone": "brick", "min": [-1000, -1000, -0.1], "max": [1000, 1000, 10]}),
        )
        .unwrap();
        // One outside point given as it is.
        let out = s
            .execute(
                "workflow.zone",
                &json!({"region": "air", "zone": "trees", "surface": "trees.stl", "outside": [10, 10, 50]}),
            )
            .unwrap();
        assert_eq!(out.message, "system/umcfWorkflow: zone trees of region air added");
        let desc = s.case().unwrap().dict("system/umcfWorkflow").unwrap().to_string();
        assert!(desc.contains("{ surface trees.stl; outside ( ( 10 10 50 ) ); }"), "{desc}");
        // Changed in place: the order stays.
        let out = s
            .execute(
                "workflow.zone",
                &json!({"region": "street", "zone": "soil", "min": [-1000, -1000, -12], "max": [1000, 1000, -0.1]}),
            )
            .unwrap();
        assert_eq!(out.message, "system/umcfWorkflow: zone soil of region street changed");
        let names: Vec<String> = s
            .case()
            .unwrap()
            .description()
            .unwrap()
            .0
            .region("street")
            .unwrap()
            .zones
            .iter()
            .map(|z| z.name.clone())
            .collect();
        assert_eq!(names, ["soil", "brick"]);
        // What isn't given is kept: one corner changed.
        s.execute("workflow.zone", &json!({"region": "street", "zone": "brick", "max": [1000, 1000, 12]})).unwrap();
        let zones = |s: &Session, r: &str| s.case().unwrap().description().unwrap().0.region(r).unwrap().zones.clone();
        assert_eq!(
            zones(&s, "street")[1].cells,
            umcf_model::topo_set::Cells::Box { min: [-1000.0, -1000.0, -0.1], max: [1000.0, 1000.0, 12.0] }
        );
        // The card sends the box as filled (whole numbers as typed) with the surface typed: the
        // surface replaces it; and back, the outside point as filled.
        s.execute(
            "workflow.zone",
            &json!({"region": "street", "zone": "brick", "min": [-1000, -1000, -0.1], "max": [1000, 1000, 12], "surface": "b.stl", "outside": [0, 0, 50]}),
        )
        .unwrap();
        assert_eq!(
            zones(&s, "street")[1].cells,
            umcf_model::topo_set::Cells::Surface { file: "b.stl".into(), outside: vec![[0.0, 0.0, 50.0]] }
        );
        s.execute(
            "workflow.zone",
            &json!({"region": "street", "zone": "brick", "min": [-1000, -1000, -0.1], "max": [1000, 1000, 10], "surface": "b.stl", "outside": [0, 0, 50]}),
        )
        .unwrap();
        assert_eq!(
            zones(&s, "street")[1].cells,
            umcf_model::topo_set::Cells::Box { min: [-1000.0, -1000.0, -0.1], max: [1000.0, 1000.0, 10.0] }
        );
        // Refused: no cells, both kinds, cells and remove, a min above its max, a surface elsewhere.
        for (p, what) in [
            (json!({"region": "street", "zone": "x"}), "give the zone's cells"),
            (
                json!({"region": "street", "zone": "x", "min": [0, 0, 0], "max": [1, 1, 1], "surface": "a.stl", "outside": [0, 0, 5]}),
                "a box (min, max) or a surface (surface, outside), not both",
            ),
            // A box zone given a surface without its outside points.
            (
                json!({"region": "street", "zone": "soil", "surface": "a.stl"}),
                "give the points outside the surface too",
            ),
            // A corner alone of a zone that isn't there yet.
            (json!({"region": "street", "zone": "x", "max": [1, 1, 1]}), "give the zone's cells"),
            // Both, and the box isn't the zone's as described.
            (
                json!({"region": "street", "zone": "soil", "min": [0, 0, 0], "max": [1, 1, 1], "surface": "a.stl", "outside": [0, 0, 5]}),
                "not both",
            ),
            (json!({"region": "street", "zone": "soil", "remove": true, "min": [0, 0, 0]}), "not both"),
            (json!({"region": "street", "zone": "x", "min": [0, 0, 1], "max": [1, 1, 0]}), "min above its max"),
            (
                json!({"region": "street", "zone": "x", "surface": "sub/a.stl", "outside": [0, 0, 5]}),
                "isn't the name of a file of constant/triSurface",
            ),
            (json!({"region": "street", "zone": "x", "min": [0, 0], "max": [1, 1, 1]}), "min is a point"),
            (
                json!({"region": "street", "zone": "1x", "min": [0, 0, 0], "max": [1, 1, 1]}),
                "not a plain OpenFOAM name",
            ),
            (json!({"region": "nowhere", "zone": "x", "min": [0, 0, 0], "max": [1, 1, 1]}), "region nowhere is not in"),
        ] {
            let e = s.execute("workflow.zone", &p).unwrap_err().to_string();
            assert!(e.contains(what), "{p}: {e}");
        }
        let said = |s: &mut Session| -> Vec<String> {
            let check = s.execute("case.check", &Value::Null).unwrap();
            check.data["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|d| d["code"] == "workflow.topo-set")
                .map(|d| format!("{}: {}", d["path"].as_str().unwrap_or(""), d["message"].as_str().unwrap_or("")))
                .collect()
        };
        let street_file = if version == 8 { "system/street/setset.batch" } else { "system/street/topoSetDict" };
        let tool = if version == 8 { "setSet" } else { "topoSet" };
        assert_eq!(
            said(&mut s),
            [
                "system/air/topoSetDict: not there, and topoSet reads it for region air: workflow.dictionaries writes it from the zones of region air".to_string(),
                format!("{street_file}: not there, and {tool} reads it for region street: workflow.dictionaries writes it from the zones of region street"),
            ]
        );
        let out = s.execute("workflow.dictionaries", &json!({})).unwrap();
        let written: Vec<&str> = out.data["written"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(written.contains(&"system/air/topoSetDict") && written.contains(&street_file), "{}", out.data);
        assert_eq!(said(&mut s), Vec::<String>::new());
        s.execute("case.save", &json!({})).unwrap();
        let text = std::fs::read_to_string(dir.join(street_file)).unwrap();
        assert!(umcf_model::blocks::untouched(&text), "{text}");
        if version == 8 {
            assert!(text.contains("cellSet soil new boxToCell (-1000 -1000 -12)(1000 1000 -0.1)\ncellZoneSet soil new setToCellZone soil\n"), "{text}");
        } else {
            assert!(
                text.contains("source  boxToCell;")
                    && text.contains("box             (-1000 -1000 -12)(1000 1000 -0.1);"),
                "{text}"
            );
        }
        // Again: nothing to write.
        let again = s.execute("workflow.dictionaries", &json!({"region": "street"})).unwrap();
        assert!(again.unchanged, "{}", again.message);
        // The case's own making just the zones described (here: umcfGui's without its stamp, a
        // comment added): as it is, not written over, nothing said.
        let hand = dir.join(street_file);
        let mark = if version == 8 { "# checksum" } else { "// checksum" };
        let theirs = format!("{}\n", text.replace(mark, if version == 8 { "# mine" } else { "// mine" }));
        std::fs::write(&hand, &theirs).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        assert_eq!(said(&mut s), Vec::<String>::new());
        let out = s.execute("workflow.dictionaries", &json!({"region": "street"})).unwrap();
        assert!(out.data["unchanged"].to_string().contains(street_file), "{}", out.data);
        s.execute("case.save", &json!({})).unwrap();
        assert_eq!(std::fs::read_to_string(&hand).unwrap(), theirs);
        // Edited by hand: said, kept without replace, written with it.
        let own = if version == 8 {
            "cellSet soil new boxToCell (0 0 0)(1 1 1)\ncellZoneSet soil new setToCellZone soil\n".to_string()
        } else {
            "actions ( { name soil; type cellSet; action new; source boxToCell; sourceInfo { box (0 0 0)(1 1 1); } } { name soil; type cellZoneSet; action new; source setToCellZone; sourceInfo { set soil; } } );\n".to_string()
        };
        std::fs::write(&hand, &own).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let hand_said = said(&mut s);
        assert_eq!(hand_said.len(), 1, "{hand_said:?}");
        assert!(
            hand_said[0].contains("the case's own makes the zones otherwise than the description of region street does (zone soil is made of other cells there, and 1 more)"),
            "{hand_said:?}"
        );
        let e = s.execute("workflow.dictionaries", &json!({})).unwrap_err().to_string();
        assert!(e.contains(&format!("{street_file} was edited by hand")), "{e}");
        let out = s.execute("workflow.dictionaries", &json!({"replace": true})).unwrap();
        assert_eq!(out.data["replaced"], json!([street_file]), "{}", out.data);
        s.execute("case.save", &json!({})).unwrap();
        // One holding what the zones can't say: never written over, even with replace.
        let odd = if version == 8 {
            own.replace("boxToCell (0 0 0)(1 1 1)", "cylinderToCell (0 0 0)(0 0 1) 1")
        } else {
            own.replace(
                "source boxToCell; sourceInfo { box (0 0 0)(1 1 1); }",
                "source cylinderToCell; sourceInfo { p1 (0 0 0); p2 (0 0 1); radius 1; }",
            )
        };
        std::fs::write(&hand, &odd).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let out = s.execute("workflow.dictionaries", &json!({"replace": true})).unwrap();
        assert_eq!(out.data["left"], json!([street_file]), "{}", out.data);
        assert!(out.message.contains("1 file left as it is"), "{}", out.message);
        s.execute("case.save", &json!({})).unwrap();
        assert_eq!(std::fs::read_to_string(&hand).unwrap(), odd);
        let kept = said(&mut s);
        assert!(kept[0].contains("the case's own holds what the description can't"), "{kept:?}");
        // Taken out; the region keeps the other.
        let out = s.execute("workflow.zone", &json!({"region": "street", "zone": "soil", "remove": true})).unwrap();
        assert_eq!(out.message, "system/umcfWorkflow: zone soil of region street taken out");
        let e = s.execute("workflow.zone", &json!({"region": "street", "zone": "soil", "remove": true})).unwrap_err();
        assert!(e.to_string().contains("region street has no zone soil"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A description without zones (one written before it had them) and the case's own files that
/// make them: never emptied, even with replace; a batch umcfGui doesn't read is left as it is;
/// a split by a zone that isn't described refuses its own regions only.
#[test]
fn the_zones_files_of_a_description_without_zones_are_left() {
    use umcf_model::workflow::{MeshBuild, RegionStep, Split};
    for version in [8, 12] {
        let dir = std::env::temp_dir().join(format!("umcf-engine-{}-topo-set-old-{version}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Session::with_backup(".umcfgui/backup/test");
        s.execute("case.new", &canyon_params(&dir, version)).unwrap();
        let (mut d, _) = s.case().unwrap().description().unwrap();
        let batch = "street.batch";
        for r in &mut d.regions {
            r.steps = match r.name.as_str() {
                "air" => vec![RegionStep::Sets { setset_batch: None }],
                "street" if version == 8 => vec![RegionStep::Sets { setset_batch: Some(batch.into()) }],
                "street" => vec![RegionStep::Sets { setset_batch: None }],
                _ => Vec::new(),
            };
            if r.name == "vegetation" {
                r.mesh = Some(MeshBuild::Split(Split {
                    of: "air".into(),
                    zone: Some("trees".into()),
                    dict: "system/air/topoSetDict".into(),
                }));
            }
        }
        std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
        let own = "FoamFile { class dictionary; object topoSetDict; }\nactions ( { name soil; type cellSet; action new; source boxToCell; sourceInfo { box (0 0 0)(1 1 1); } } { name soil; type cellZoneSet; action new; source setToCellZone; sourceInfo { set soil; } } );\n";
        std::fs::write(dir.join("system/air/topoSetDict"), own).unwrap();
        if version == 8 {
            std::fs::write(dir.join(batch), "cellSet soil new boxToCell (0 0 0)(1 1 1)\n").unwrap();
        }
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        // The split by trees of air, which describes no zones: its file left out, noted, the rest
        // written (air's own, making soil, left as it is).
        let out = s.execute("workflow.dictionaries", &json!({"replace": true})).unwrap();
        assert!(
            out.data["notes"]
                .to_string()
                .contains("region vegetation is split from region air by a cell zone region air doesn't describe: system/air/topoSetDict isn't written for the split, nor for the steps of region air reading it too"),
            "{}",
            out.data
        );
        // Air describing another zone, not the trees: the same, nothing refused.
        s.execute("workflow.zone", &json!({"region": "air", "zone": "other", "min": [0, 0, 0], "max": [1, 1, 1]}))
            .unwrap();
        let out = s.execute("workflow.dictionaries", &json!({"replace": true})).unwrap();
        assert!(!out.data["written"].to_string().contains("system/air/topoSetDict"), "{}", out.data);
        let out = s.execute("workflow.dictionaries", &json!({"region": "street", "replace": true})).unwrap();
        if version == 8 {
            // Outside system/ and constant/: not read back, so left as it is, the rest written.
            assert_eq!(out.data["left"], json!([batch]), "{}", out.data);
            assert!(
                out.data["notes"].to_string().contains("so it couldn't read it back: left as it is (not written)"),
                "{}",
                out.data
            );
        }
        // No split: air's own, making a zone the description doesn't describe (air describes
        // another), is left.
        let (mut d, _) = s.case().unwrap().description().unwrap();
        if let Some(r) = d.regions.iter_mut().find(|r| r.name == "vegetation") {
            r.mesh = None;
        }
        s.execute("case.save", &json!({})).unwrap();
        std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let out = s.execute("workflow.dictionaries", &json!({"replace": true})).unwrap();
        let left: Vec<&str> = out.data["left"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(left.contains(&"system/air/topoSetDict"), "{}", out.data);
        assert!(
            out.data["notes"].to_string().contains("it makes zone soil the description of region air doesn't describe"),
            "{}",
            out.data
        );
        s.execute("case.save", &json!({})).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("system/air/topoSetDict")).unwrap(), own);
        let check = s.execute("case.check", &Value::Null).unwrap();
        let said: Vec<String> = check.data["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["code"] == "workflow.topo-set")
            .map(|d| d["message"].as_str().unwrap_or("").to_string())
            .collect();
        assert!(
            said.iter().any(|m| m
                .contains("the case's own makes the zone soil, which the description of region air doesn't describe")),
            "{said:?}"
        );
        assert!(!said.iter().any(|m| m.contains("workflow.dictionaries with replace")), "{said:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A split's zone taken out of the region it is split from, the region's last: the file the
/// split reads isn't written without it (the split would fail), for the region's own step too.
#[test]
fn a_split_s_file_isnt_emptied_when_its_zone_goes() {
    // The split's dict as a script may give it: the same file.
    for (i, dict) in ["system/air/topoSetDict", "./system//air/topoSetDict"].into_iter().enumerate() {
        a_split_s_file_with(i, dict);
    }
}

fn a_split_s_file_with(i: usize, dict: &str) {
    use umcf_model::workflow::{MeshBuild, RegionStep, Split};
    let dir = std::env::temp_dir().join(format!("umcf-engine-{}-topo-set-split-{i}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.execute("case.new", &canyon_params(&dir, 12)).unwrap();
    let (mut d, _) = s.case().unwrap().description().unwrap();
    for r in &mut d.regions {
        r.steps = if r.name == "air" { vec![RegionStep::Sets { setset_batch: None }] } else { Vec::new() };
        if r.name == "vegetation" {
            r.mesh = Some(MeshBuild::Split(Split { of: "air".into(), zone: Some("trees".into()), dict: dict.into() }));
        }
    }
    std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
    s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
    s.execute("workflow.zone", &json!({"region": "air", "zone": "trees", "min": [0, 0, 0], "max": [1, 1, 1]})).unwrap();
    let out = s.execute("workflow.dictionaries", &json!({"region": "air"})).unwrap();
    assert_eq!(out.data["written"], json!(["system/air/topoSetDict"]), "{}", out.data);
    s.execute("case.save", &json!({})).unwrap();
    let made = std::fs::read_to_string(dir.join("system/air/topoSetDict")).unwrap();
    s.execute("workflow.zone", &json!({"region": "air", "zone": "trees", "remove": true})).unwrap();
    let out = s.execute("workflow.dictionaries", &json!({"region": "air"})).unwrap();
    assert!(!out.data["written"].to_string().contains("topoSetDict"), "{}", out.data);
    assert!(
        out.data["notes"].to_string().contains("system/air/topoSetDict isn't written for the split"),
        "{}",
        out.data
    );
    s.execute("case.save", &json!({})).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("system/air/topoSetDict")).unwrap(), made);
    // A setSet batch named as another generated file: refused, nothing written.
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn zone_files_that_are_one_file_through_a_link_are_refused() {
    // Review: two regions naming one file through a linked directory: one's zones were written
    // over the other's, or one reported unchanged that wasn't.
    use umcf_model::topo_set::{CellZone, Cells};
    use umcf_model::workflow::RegionStep;
    let dir = std::env::temp_dir().join(format!("umcf-engine-{}-zone-link", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.execute("case.new", &canyon_params(&dir, 8)).unwrap();
    std::os::unix::fs::symlink("air", dir.join("system/linked")).unwrap();
    let (mut d, _) = s.case().unwrap().description().unwrap();
    for r in &mut d.regions {
        let (batch, max) = match r.name.as_str() {
            "air" => ("system/air/zones.batch", 1.0),
            "street" => ("system/linked/zones.batch", 2.0),
            _ => continue,
        };
        r.steps = vec![RegionStep::Sets { setset_batch: Some(batch.into()) }];
        r.zones = vec![CellZone { name: "z".into(), cells: Cells::Box { min: [0.0; 3], max: [max; 3] } }];
    }
    std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
    s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
    for params in [json!({}), json!({"region": "street"})] {
        let e = s.execute("workflow.dictionaries", &params).unwrap_err().to_string();
        assert!(e.contains("are one file (through a linked directory or file)"), "{e}");
    }
    assert!(!dir.join("system/air/zones.batch").exists());
    // A file link to a file not there yet (air's, once written): refused too.
    let (mut d, _) = s.case().unwrap().description().unwrap();
    for r in &mut d.regions {
        if r.name == "street" {
            r.steps = vec![RegionStep::Sets { setset_batch: Some("system/street/zones.batch".into()) }];
        }
    }
    std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
    std::os::unix::fs::symlink("../air/zones.batch", dir.join("system/street/zones.batch")).unwrap();
    s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
    // Asked for all regions, or only for air, whose new batch the link would come to point at.
    for params in [json!({}), json!({"region": "air"})] {
        let e = s.execute("workflow.dictionaries", &params).unwrap_err().to_string();
        assert!(e.contains("system/street/zones.batch is a symbolic link to a file not there"), "{e}");
        assert!(!dir.join("system/air/zones.batch").exists());
    }
    // Or one pointing at a dictionary air's changeDictionary step would make, asked for air.
    std::fs::remove_file(dir.join("system/street/zones.batch")).unwrap();
    let _ = std::fs::remove_file(dir.join("system/air/changeDictionaryDict"));
    std::os::unix::fs::symlink("../air/changeDictionaryDict", dir.join("system/street/zones.batch")).unwrap();
    let (mut d, _) = s.case().unwrap().description().unwrap();
    for r in &mut d.regions {
        r.steps = match r.name.as_str() {
            "air" => vec![RegionStep::ChangeDictionary],
            "street" => vec![RegionStep::Sets { setset_batch: Some("system/street/zones.batch".into()) }],
            _ => continue,
        };
    }
    std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
    s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
    let e = s.execute("workflow.dictionaries", &json!({"region": "air"})).unwrap_err().to_string();
    assert!(e.contains("system/street/zones.batch is a symbolic link to a file not there"), "{e}");
    assert!(!dir.join("system/air/changeDictionaryDict").exists());
    // A zone file that is, through the linked directory, another dictionary a step reads.
    std::fs::remove_file(dir.join("system/street/zones.batch")).unwrap();
    let (mut d, _) = s.case().unwrap().description().unwrap();
    for r in &mut d.regions {
        r.steps = match r.name.as_str() {
            "air" => vec![RegionStep::ChangeDictionary],
            "street" => vec![RegionStep::Sets { setset_batch: Some("system/linked/changeDictionaryDict".into()) }],
            _ => continue,
        };
    }
    std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
    s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
    for params in [json!({}), json!({"region": "street"})] {
        let e = s.execute("workflow.dictionaries", &params).unwrap_err().to_string();
        assert!(
            e.contains("system/linked/changeDictionaryDict and system/air/changeDictionaryDict are one file"),
            "{e}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_batch_named_as_another_dictionary_is_refused() {
    use umcf_model::workflow::RegionStep;
    let dir = std::env::temp_dir().join(format!("umcf-engine-{}-topo-set-clash", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.execute("case.new", &canyon_params(&dir, 8)).unwrap();
    let (mut d, _) = s.case().unwrap().description().unwrap();
    for r in &mut d.regions {
        r.steps = if r.name == "street" {
            vec![
                RegionStep::ChangeDictionary,
                RegionStep::Sets { setset_batch: Some("system/street/changeDictionaryDict".into()) },
            ]
        } else {
            Vec::new()
        };
    }
    std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
    s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
    let e = s.execute("workflow.dictionaries", &json!({})).unwrap_err().to_string();
    assert!(
        e.contains("system/street/changeDictionaryDict is read as a setSet batch and as another dictionary"),
        "{e}"
    );
    // Another region's dictionary, that region not asked for: refused too.
    let (mut d, _) = s.case().unwrap().description().unwrap();
    for r in &mut d.regions {
        r.steps = match r.name.as_str() {
            "air" => vec![RegionStep::ChangeDictionary],
            "street" => vec![RegionStep::Sets { setset_batch: Some("system/air/changeDictionaryDict".into()) }],
            _ => Vec::new(),
        };
    }
    std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
    s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
    let e = s.execute("workflow.dictionaries", &json!({"region": "street"})).unwrap_err().to_string();
    assert!(e.contains("system/air/changeDictionaryDict is read as a setSet batch"), "{e}");
    // Asked for the region whose dictionary it is, not the one whose batch it is: refused too.
    let e = s.execute("workflow.dictionaries", &json!({"region": "air"})).unwrap_err().to_string();
    assert!(e.contains("system/air/changeDictionaryDict is read as a setSet batch"), "{e}");
    // Air's createPatchDict, air having a createPatch problem of its own: the path is the
    // steps', refused still when street is asked for.
    let (mut d, _) = s.case().unwrap().description().unwrap();
    for r in &mut d.regions {
        r.steps = match r.name.as_str() {
            "air" => vec![RegionStep::CreatePatch],
            "street" => vec![RegionStep::Sets { setset_batch: Some("system/air/createPatchDict".into()) }],
            _ => Vec::new(),
        };
    }
    std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
    s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
    s.execute("workflow.zone", &json!({"region": "street", "zone": "soil", "min": [0, 0, 0], "max": [1, 1, 1]}))
        .unwrap();
    s.execute("workflow.patch", &json!({"region": "air", "patch": "newp", "from": ["foo"]})).unwrap();
    let e = s.execute("workflow.dictionaries", &json!({"region": "street"})).unwrap_err().to_string();
    assert!(e.contains("system/air/createPatchDict is read as a setSet batch"), "{e}");
    // In a region the case doesn't list yet (not read back): refused all the same.
    let (mut d, _) = s.case().unwrap().description().unwrap();
    for r in &mut d.regions {
        r.steps = match r.name.as_str() {
            "street" => vec![
                RegionStep::ChangeDictionary,
                RegionStep::Sets { setset_batch: Some("system/other/changeDictionaryDict".into()) },
            ],
            _ => Vec::new(),
        };
    }
    // Air's patch made by createPatch taken out (air runs none now).
    if let Some(air) = d.regions.iter_mut().find(|r| r.name == "air") {
        air.patches.retain(|p| p.from.is_empty());
    }
    let mut other = d.regions.iter().find(|r| r.name == "street").unwrap().clone();
    other.name = "other".into();
    other.steps = vec![RegionStep::ChangeDictionary];
    d.regions.push(other);
    std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
    s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
    let e = s.execute("workflow.dictionaries", &json!({})).unwrap_err().to_string();
    assert!(e.contains("system/other/changeDictionaryDict is read as a setSet batch"), "{e}");
    // A split's file left out (its zone not described) on a changeDictionaryDict's path: refused
    // too, with replace (the generated dictionary would go over the case's file).
    let (mut d, _) = s.case().unwrap().description().unwrap();
    d.regions.retain(|r| r.name != "other");
    for r in &mut d.regions {
        r.steps = if r.name == "air" { vec![RegionStep::ChangeDictionary] } else { Vec::new() };
        if r.name == "vegetation" {
            r.mesh = Some(umcf_model::workflow::MeshBuild::Split(umcf_model::workflow::Split {
                of: "air".into(),
                zone: Some("trees".into()),
                dict: "system/air/changeDictionaryDict".into(),
            }));
        }
    }
    std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
    s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
    let e = s.execute("workflow.dictionaries", &json!({"replace": true})).unwrap_err().to_string();
    assert!(e.contains("system/air/changeDictionaryDict is read as a topoSetDict"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_region_describes_at_most_the_most_zones() {
    use umcf_model::topo_set::{CellZone, Cells, MAX_ZONES};
    let dir = std::env::temp_dir().join(format!("umcf-engine-{}-zone-limit", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.execute("case.new", &canyon_params(&dir, 12)).unwrap();
    let (mut d, _) = s.case().unwrap().description().unwrap();
    let street = d.regions.iter_mut().find(|r| r.name == "street").unwrap();
    street.zones = (0..MAX_ZONES)
        .map(|i| CellZone { name: format!("z{i}"), cells: Cells::Box { min: [0.0; 3], max: [1.0; 3] } })
        .collect();
    std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
    s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
    // A new one past the most: refused; one there changed: fine.
    let e = s
        .execute("workflow.zone", &json!({"region": "street", "zone": "more", "min": [0, 0, 0], "max": [1, 1, 1]}))
        .unwrap_err()
        .to_string();
    assert!(e.contains(&format!("describes {MAX_ZONES} zones, the most it may")), "{e}");
    s.execute("workflow.zone", &json!({"region": "street", "zone": "z0", "max": [2, 2, 2]})).unwrap();
    let (d, _) = s.case().unwrap().description().unwrap();
    assert_eq!(d.region("street").unwrap().zones.len(), MAX_ZONES);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_zone_file_is_written_whatever_another_region_s_create_patch_problem() {
    // Review finding: a createPatch problem of air refused a request for street's zones.
    use umcf_model::workflow::RegionStep;
    let dir = std::env::temp_dir().join(format!("umcf-engine-{}-topo-set-scoped", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.execute("case.new", &canyon_params(&dir, 12)).unwrap();
    let (mut d, _) = s.case().unwrap().description().unwrap();
    for r in &mut d.regions {
        r.steps = if r.name == "street" { vec![RegionStep::Sets { setset_batch: None }] } else { Vec::new() };
    }
    std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
    s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
    s.execute("workflow.zone", &json!({"region": "street", "zone": "soil", "min": [0, 0, 0], "max": [1, 1, 1]}))
        .unwrap();
    // Air's patch made by createPatch, which air's steps don't run: air's problem.
    s.execute("workflow.patch", &json!({"region": "air", "patch": "west", "from": ["foo"]})).unwrap();
    assert!(s.execute("workflow.dictionaries", &json!({})).is_err());
    let out = s.execute("workflow.dictionaries", &json!({"region": "street"})).unwrap();
    assert!(out.data["written"].to_string().contains("system/street/topoSetDict"), "{}", out.data);
    // A topoSetDict of a header alone (topoSet stops on it): not left, written with replace.
    s.execute("case.save", &json!({})).unwrap();
    std::fs::write(
        dir.join("system/street/topoSetDict"),
        "FoamFile { class dictionary; object topoSetDict; }\n// actions ( );\n",
    )
    .unwrap();
    s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
    let out = s.execute("workflow.dictionaries", &json!({"region": "street", "replace": true})).unwrap();
    assert_eq!(out.data["left"], json!([]), "{}", out.data);
    assert_eq!(out.data["replaced"], json!(["system/street/topoSetDict"]), "{}", out.data);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_zone_holding_another_key_isnt_edited_over_it() {
    // Review: the zone's entry is written whole, so a key it doesn't hold was lost.
    use umcf_model::topo_set::{CellZone, Cells};
    let dir = std::env::temp_dir().join(format!("umcf-engine-{}-zone-key", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.execute("case.new", &canyon_params(&dir, 12)).unwrap();
    let (mut d, _) = s.case().unwrap().description().unwrap();
    d.regions.iter_mut().find(|r| r.name == "street").unwrap().zones =
        vec![CellZone { name: "soil".into(), cells: Cells::Box { min: [0.0; 3], max: [1.0; 3] } }];
    let text = d.write();
    let with = text.replacen("max (", "note keep; max (", 1);
    assert_ne!(with, text);
    std::fs::write(dir.join("system/umcfWorkflow"), &with).unwrap();
    s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
    let e = s
        .execute("workflow.zone", &json!({"region": "street", "zone": "soil", "max": [2, 2, 2]}))
        .unwrap_err()
        .to_string();
    assert!(e.contains("zone soil of region street holds `note`, which the edit would lose"), "{e}");
    // A macro inside it: the same.
    std::fs::write(dir.join("system/umcfWorkflow"), text.replacen("max (", "$keep; max (", 1)).unwrap();
    s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
    let e = s
        .execute("workflow.zone", &json!({"region": "street", "zone": "soil", "max": [2, 2, 2]}))
        .unwrap_err()
        .to_string();
    assert!(e.contains("holds `$keep`, which the edit would lose"), "{e}");
    // A macro in a kept key's value, and a key given twice: the same, though both are given.
    let at = text.find("min (").unwrap();
    let end = at + text[at..].find(';').unwrap();
    for (with, lost) in [
        (format!("{}min $lower{}", &text[..at], &text[end..]), "holds `min $lower`"),
        (text.replacen("max (", "min (5 5 5); max (", 1), "holds a second `min`"),
    ] {
        std::fs::write(dir.join("system/umcfWorkflow"), with).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let e = s
            .execute("workflow.zone", &json!({"region": "street", "zone": "soil", "min": [0, 0, 0], "max": [2, 2, 2]}))
            .unwrap_err()
            .to_string();
        assert!(e.contains(lost) && e.contains("which the edit would lose"), "{e}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_field_linked_under_another_name_gets_its_entries_once() {
    use umcf_model::description::{PatchDesc, Role};
    let dir = std::env::temp_dir().join(format!("umcf-engine-{}-fill-linked", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::with_backup(".umcfgui/backup/test");
    s.execute("case.new", &canyon_params(&dir, 12)).unwrap();
    let (mut d, _) = s.case().unwrap().description().unwrap();
    let patch = |name: &str| PatchDesc {
        name: name.into(),
        role: Some(Role::Side),
        partner: None,
        from: Vec::new(),
        kind: None,
        view_factors: None,
    };
    d.regions.iter_mut().find(|r| r.name == "air").unwrap().patches = vec![patch("side1"), patch("side2")];
    std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
    let t = "FoamFile { version 2.0; format ascii; class volScalarField; object T; }\n\
             dimensions [0 0 0 1 0 0 0];\ninternalField uniform 290;\nboundaryField\n{\n    side1 { type zeroGradient; }\n}\n";
    std::fs::create_dir_all(dir.join("0/air")).unwrap();
    std::fs::write(dir.join("0/air/T"), t).unwrap();
    // The same file under another name in the same directory.
    std::os::unix::fs::symlink("T", dir.join("0/air/Tlink")).unwrap();
    s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
    let out = s.execute("workflow.dictionaries", &json!({})).unwrap();
    assert_eq!(out.data["fields"], json!([{ "file": "0/air/T", "patches": ["side2"] }]), "{}", out.data);
    let notes: Vec<&str> = out.data["notes"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(notes.iter().any(|n| n.contains("0/air/Tlink") && n.contains("the same file as 0/air/T")), "{notes:?}");
    s.execute("case.save", &json!({})).unwrap();
    let now = std::fs::read_to_string(dir.join("0/air/T")).unwrap();
    assert_eq!(now.matches("side2").count(), 1, "{now}");
    assert!(std::fs::symlink_metadata(dir.join("0/air/Tlink")).unwrap().file_type().is_symlink());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_fields_get_an_entry_for_each_described_patch_by_its_role() {
    use umcf_model::description::{PatchDesc, Role};
    for version in [8, 12] {
        let dir = std::env::temp_dir().join(format!("umcf-engine-{}-fill-fields-{version}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Session::with_backup(".umcfgui/backup/test");
        s.execute("case.new", &canyon_params(&dir, version)).unwrap();
        let (mut d, _) = s.case().unwrap().description().unwrap();
        let patch = |name: &str, role: Option<Role>| PatchDesc {
            name: name.into(),
            role,
            partner: None,
            from: Vec::new(),
            kind: None,
            view_factors: None,
        };
        d.regions.iter_mut().find(|r| r.name == "air").unwrap().patches = vec![
            patch("west", Some(Role::Inlet)),
            patch("north", Some(Role::Inlet)),
            patch("outlet", Some(Role::Outlet)),
            patch("side1", Some(Role::Side)),
            // Coupled to the street (their coupled conditions need the mapped patch that makes).
            PatchDesc {
                partner: Some(("street".into(), "street_to_air".into())),
                ..patch("roofs", Some(Role::Coupled))
            },
            PatchDesc {
                partner: Some(("street".into(), "street_to_air".into())),
                ..patch("walls", Some(Role::Coupled))
            },
            patch("odd", None),
        ];
        d.regions.iter_mut().find(|r| r.name == "street").unwrap().patches = vec![
            PatchDesc { partner: Some(("air".into(), "roofs".into())), ..patch("street_to_air", Some(Role::Coupled)) },
            patch("sides", Some(Role::Side)),
        ];
        // The partners make the patches mapped through each region's changeDictionary step.
        for r in d.regions.iter_mut().filter(|r| r.name == "air" || r.name == "street") {
            if !r.steps.contains(&umcf_model::workflow::RegionStep::ChangeDictionary) {
                r.steps.push(umcf_model::workflow::RegionStep::ChangeDictionary);
            }
        }
        std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
        let header = |class: &str, object: &str| {
            format!("FoamFile {{ version 2.0; format ascii; class {class}; object {object}; }}\n")
        };
        let t = format!(
            "{}dimensions [0 0 0 1 0 0 0];\ninternalField uniform 290;\nboundaryField\n{{\n    // the inflow\n    west\n    {{\n        type            uniformFixedValue;\n        uniformValue    tableFile;\n        uniformValueCoeffs {{ file \"$FOAM_CASE/0/air/Tambient\"; }}\n        value           uniform 285;\n    }}\n    roofs\n    {{\n        type            compressible::CFDHAMfluidTemperatureCoupledMixed;\n        value           uniform 300;\n    }} // the roofs\n}}\n",
            header("volScalarField", "T")
        );
        let u = format!(
            "{}dimensions [0 1 -1 0 0 0 0];\ninternalField uniform (1 0 0);\nboundaryField\n{{\n    west {{ type timeVaryingMappedFixedValue; offset (0 0 0); setAverage off; }}\n}}\n",
            header("volVectorField", "U")
        );
        let ts = format!(
            "{}dimensions [0 0 0 1 0 0 0];\ninternalField uniform 300;\nboundaryField\n{{\n}}\n",
            header("volScalarField", "Ts")
        );
        let table = "(\n    (0 285)\n    (3600 286)\n)\n";
        std::fs::create_dir_all(dir.join("0/air")).unwrap();
        std::fs::create_dir_all(dir.join("0/street")).unwrap();
        std::fs::write(dir.join("0/air/T"), &t).unwrap();
        std::fs::write(dir.join("0/air/U"), &u).unwrap();
        std::fs::write(dir.join("0/air/Tambient"), table).unwrap();
        std::fs::write(dir.join("0/street/Ts"), &ts).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let said = |s: &mut Session| -> Vec<String> {
            let check = s.execute("case.check", &Value::Null).unwrap();
            check.data["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|d| d["code"] == "workflow.fields")
                .map(|d| format!("{}: {}", d["path"].as_str().unwrap_or(""), d["message"].as_str().unwrap_or("")))
                .collect()
        };
        let before = said(&mut s);
        assert_eq!(before.len(), 3, "{before:?}");
        assert!(
            before.iter().any(|m| m == "0/street/Ts: no entry for described patches street_to_air, sides: workflow.dictionaries gives each one where it can (another patch's of the role and kind of patch copied, the role's when the file has none, a constraint type its own; its notes name those whose role's entries can't be copied)"),
            "{before:?}"
        );
        let out = s.execute("workflow.dictionaries", &json!({})).unwrap();
        let fields = &out.data["fields"];
        assert_eq!(
            fields,
            &json!([
                { "file": "0/air/T", "patches": ["north", "outlet", "side1", "walls"] },
                { "file": "0/air/U", "patches": ["outlet", "side1", "roofs", "walls"] },
                { "file": "0/street/Ts", "patches": ["street_to_air", "sides"] },
            ]),
            "{}",
            out.data
        );
        let notes: Vec<&str> = out.data["notes"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        // north: the other inlet's U reads data by its own name (mesoscale); its T the case's
        // table, copied.
        assert!(
            notes.iter().any(|n| n.starts_with(
                "0/air/U: patch north gets no entry: the other patches of its role have entries that can't be copied to it (data of their own"
            )),
            "{notes:?}"
        );
        assert!(!notes.iter().any(|n| n.starts_with("0/air/T: patch north")), "{notes:?}");
        assert!(notes.iter().any(|n| n.starts_with("0/air/T: patch odd gets no entry: it has no role")), "{notes:?}");
        assert!(!notes.iter().any(|n| n.contains("Tambient")), "{notes:?}");
        // What is left: the patches nothing could be given.
        let after = said(&mut s);
        assert_eq!(after.len(), 2, "{after:?}");
        assert!(
            after.iter().all(|m| m.contains("give it one by hand") && !m.contains("workflow.dictionaries gives")),
            "{after:?}"
        );
        s.execute("case.save", &json!({})).unwrap();
        let now = std::fs::read_to_string(dir.join("0/air/T")).unwrap();
        // Kept as it was, the copy after its source, the template last.
        let north = "    north\n    {\n        type            uniformFixedValue;\n        uniformValue    tableFile;\n        uniformValueCoeffs { file \"$FOAM_CASE/0/air/Tambient\"; }\n        value           uniform 285;\n    }\n";
        assert!(now.replacen(north, "", 1).starts_with(&t[..t.find("} // the roofs").unwrap()]), "{now}");
        assert!(now.contains(&format!("        value           uniform 285;\n    }}\n{north}    roofs\n")), "{now}");
        assert!(
            now.contains("    } // the roofs\n    walls\n    {\n        type            compressible::CFDHAMfluidTemperatureCoupledMixed;\n        value           uniform 300;\n    }"),
            "{now}"
        );
        assert!(now.contains("outlet") && now.contains("    outlet\n    {\n        type            inletOutlet;\n        inletValue      $internalField;\n        value           $internalField;\n    }"), "{now}");
        let doc = umcf_foam_dict::Document::parse(&now).unwrap();
        assert_eq!(doc.root.problems(), Vec::<String>::new());
        assert_eq!(std::fs::read_to_string(dir.join("0/air/Tambient")).unwrap(), table);
        let ts_now = std::fs::read_to_string(dir.join("0/street/Ts")).unwrap();
        assert!(
            ts_now.contains("qrNbr           qr;")
                && ts_now.contains("    sides\n    {\n        type            zeroGradient;\n    }"),
            "{ts_now}"
        );
        // Again: nothing to add.
        let out = s.execute("workflow.dictionaries", &json!({})).unwrap();
        assert_eq!(out.data["fields"], json!([]), "{}", out.data);
        // 0.orig there: its fields given entries, the start time's left (the scripts copy it).
        std::fs::create_dir_all(dir.join("0.orig/air")).unwrap();
        std::fs::write(dir.join("0.orig/air/T"), &t).unwrap();
        let before_u = std::fs::read_to_string(dir.join("0/air/U")).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let out = s.execute("workflow.dictionaries", &json!({"region": "air"})).unwrap();
        assert_eq!(
            out.data["fields"],
            json!([{ "file": "0.orig/air/T", "patches": ["north", "outlet", "side1", "walls"] }]),
            "{}",
            out.data
        );
        let notes: Vec<&str> = out.data["notes"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(notes.contains(&"0.orig/air/T: patch odd gets no entry: it has no role (workflow.patch gives it one): give it one in 0.orig/air/T by hand"), "{notes:?}");
        s.execute("case.save", &json!({})).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("0/air/U")).unwrap(), before_u);
        // Entries by pattern may cover them: left as it is, noted.
        std::fs::write(dir.join("0.orig/air/T"), t.replace("    roofs\n", "    \"(roofs|walls)\"\n")).unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let out = s.execute("workflow.dictionaries", &json!({"region": "air"})).unwrap();
        assert_eq!(out.data["fields"], json!([]), "{}", out.data);
        let notes: Vec<&str> = out.data["notes"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(
            notes.iter().any(|n| n.starts_with(
                "0.orig/air/T: patches north, outlet, side1, roofs, walls, odd have no entry of their own"
            )),
            "{notes:?}"
        );
        // Meshed, without 0.orig: an entry of a patch neither described nor in the mesh is named;
        // one of a group isn't.
        std::fs::remove_dir_all(dir.join("0.orig")).unwrap();
        let names = ["west", "north", "outlet", "side1", "roofs", "walls", "odd"];
        let mut boundary = format!("{}{}\n(\n", header("polyBoundaryMesh", "boundary"), names.len());
        // No wall in the mesh yet: the entry wall is the group of newground, a ground not meshed.
        d.regions.iter_mut().find(|r| r.name == "air").unwrap().patches.push(patch("newground", Some(Role::Ground)));
        std::fs::write(dir.join("system/umcfWorkflow"), d.write()).unwrap();
        for (i, n) in names.iter().enumerate() {
            let kind = "patch";
            boundary.push_str(&format!("    {n} {{ type {kind}; nFaces 1; startFace {i}; }}\n"));
        }
        boundary.push_str(")\n");
        std::fs::create_dir_all(dir.join("constant/air/polyMesh")).unwrap();
        std::fs::write(dir.join("constant/air/polyMesh/boundary"), boundary).unwrap();
        let u_now = std::fs::read_to_string(dir.join("0/air/U")).unwrap();
        let at = u_now.rfind('}').unwrap();
        std::fs::write(
            dir.join("0/air/U"),
            format!("{}    gone {{ type slip; }}\n    wall {{ type slip; }}\n{}", &u_now[..at], &u_now[at..]),
        )
        .unwrap();
        s.execute("case.open", &json!({ "path": dir.to_str().unwrap(), "discard": true })).unwrap();
        let now = said(&mut s);
        let u = now.iter().find(|m| m.starts_with("0/air/U: ")).unwrap_or_else(|| panic!("{now:?}"));
        assert!(
            u.ends_with("; an entry for patch gone neither described nor in the mesh (left: OpenFOAM passes it over; workflow.import describes a patch, or take it out by hand)"),
            "{u}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
