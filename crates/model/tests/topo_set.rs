//! Each `topoSetDict` (and OpenFOAM-8 `setSet` batch) the description's steps and splits read,
//! generated from what `workflow.import` reads of the case (`umcf_model::topo_set`), against the
//! case's own, read only: the examples' (both OpenFOAM versions) always, and the cases of
//! `UMCF_CASES` (`:`-separated case directories) when it is set.
//!
//! For every file the case has, the import reads all its zones (no note on it), the zones it
//! makes are the description's (`topo_set::differences`, in order), and the generated text reads
//! back to the same zones and is marked as generated. A case whose OpenFOAM version isn't told is
//! skipped; a case that doesn't open fails it, and so does a run that compares no file.

use umcf_model::description::Description;
use umcf_model::topo_set;

fn compare(dir: &str) -> usize {
    let case = match umcf_model::Case::open_with(&umcf_core::DirFs::new(dir), umcf_model::OpenOptions::default()) {
        Ok(c) => c,
        Err(e) => panic!("{dir}: doesn't open: {e}"),
    };
    let (desc, notes) = Description::import(&case);
    let Some(version) = desc.version.or(case.layout.version) else {
        eprintln!("{dir}: its OpenFOAM version isn't told: not compared");
        return 0;
    };
    for n in &notes {
        assert!(!n.contains("topoSetDict") && !n.contains("batch"), "{dir}: {n}");
    }
    let targets = topo_set::targets(&desc, version, None).unwrap_or_else(|e| panic!("{dir}: {e}"));
    let mut compared = 0;
    for t in &targets {
        let Some(own) = case.text(&t.path) else {
            assert_ne!(case.exists(&t.path), Some(true), "{dir}: {} is there but isn't read", t.path);
            continue;
        };
        let there = topo_set::read(t, &own).unwrap_or_else(|e| panic!("{dir}: {}: {e}", t.path));
        assert!(!t.zones.is_empty(), "{dir}: {}: no zones described", t.path);
        assert_eq!(topo_set::differences(&there, &t.zones), Vec::<String>::new(), "{dir}: {}", t.path);
        let text = topo_set::text(t);
        assert!(umcf_model::blocks::untouched(&text), "{dir}: {}", t.path);
        let back = topo_set::read(t, &text).unwrap_or_else(|e| panic!("{dir}: {}: generated: {e}", t.path));
        assert_eq!(back, *t.zones, "{dir}: {}", t.path);
        eprintln!(
            "{dir}: {}: {} zones as the case's ({})",
            t.path,
            t.zones.len(),
            if t.batch { "setSet batch" } else { "topoSetDict" }
        );
        compared += 1;
    }
    compared
}

#[test]
fn the_examples_topo_set_files_are_generated_from_their_descriptions() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut compared = 0;
    for version in ["of8", "of12"] {
        let mut dirs: Vec<_> = std::fs::read_dir(root.join(version)).unwrap().flatten().map(|e| e.path()).collect();
        dirs.sort();
        for d in dirs.iter().filter(|d| d.is_dir()) {
            compared += compare(&d.to_string_lossy());
        }
    }
    eprintln!("{compared} files compared");
    // Every example but the plain CFD ones makes zones: 3 solids each, and the trees.
    assert_eq!(compared, 20);
}

#[test]
fn the_cases_topo_set_files_are_generated_from_their_descriptions() {
    let Ok(cases) = std::env::var("UMCF_CASES") else {
        eprintln!(
            "SKIP the_cases_topo_set_files_are_generated_from_their_descriptions: set UMCF_CASES=<case>:<case>… to run it"
        );
        return;
    };
    let mut compared = 0;
    for dir in cases.split(':').filter(|d| !d.is_empty()) {
        compared += compare(dir);
    }
    eprintln!("{compared} files compared");
    assert!(compared > 0, "UMCF_CASES gives no case with a topoSetDict or setSet batch");
}
