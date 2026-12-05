//! The radiation region's `viewFactorsDict`, from what `workflow.import` reads of the case
//! (`umcf_model::view_factors`), against the case's own, read only: the examples' (both
//! OpenFOAM versions) always, and the cases of `UMCF_CASES` (`:`-separated case directories)
//! when it is set.
//!
//! The import reads every patch's numbers from the case's file, so editing that file in place
//! from the description changes nothing; and the whole text generated reads back to the same
//! numbers and is marked as generated. A case whose OpenFOAM version isn't told, or without the
//! radiation pre-processing or the file, is skipped; a case that doesn't open fails it, and so
//! does a run that compares no file.

use umcf_foam_dict::Document;
use umcf_model::description::Description;
use umcf_model::view_factors;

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
    let Some(region) = view_factors::region(&desc) else { return 0 };
    let path = view_factors::path(region, version);
    let Some(own) = case.dict(&path).map(ToString::to_string) else {
        eprintln!("{dir}: no {path}: not compared");
        return 0;
    };
    // The patches by role (no entry of their own) are noted; the others are read.
    let by_role: Vec<&String> = notes.iter().filter(|n| n.contains("viewFactorsDict")).collect();
    let (_, entries) = view_factors::entries(&desc).unwrap_or_else(|e| panic!("{dir}: {e}"));
    let read = entries
        .iter()
        .filter(|(p, _)| desc.region(region).unwrap().patches.iter().any(|q| q.name == *p && q.view_factors.is_some()))
        .count();
    assert!(read > 0, "{dir}: {path}: no patch's numbers read ({by_role:?})");
    // Edited in place from the description: only the patches given by role change.
    let edited = view_factors::edit(&own, &entries).unwrap_or_else(|e| panic!("{dir}: {path}: {e}"));
    if by_role.is_empty() {
        assert_eq!(edited, own, "{dir}: {path}: changed though the import read it");
    }
    // The whole text reads back to the same numbers.
    let text =
        view_factors::dict(&desc, version, view_factors::sky(&case, region)).unwrap_or_else(|e| panic!("{dir}: {e}"));
    // The sky the case's own gives solarRayTracingGen, where it gives one, is the one from g.
    if let Some(own_sky) = Document::parse(&own).ok().and_then(|d| d.value(&["skyPosVector"])) {
        let want: Vec<f64> = view_factors::sky(&case, region).to_vec();
        let have: Vec<f64> =
            own_sky.trim_matches(|c| c == '(' || c == ')').split_whitespace().filter_map(|x| x.parse().ok()).collect();
        assert_eq!(have, want, "{dir}: {path}: skyPosVector");
    }
    assert!(umcf_model::blocks::untouched(&text), "{dir}: {path}");
    let doc = Document::parse(&text).unwrap_or_else(|e| panic!("{dir}: {path}: generated: {e}"));
    for (p, a) in &entries {
        assert_eq!(view_factors::read(&doc, p), Some(*a), "{dir}: {path}: {p}");
    }
    eprintln!(
        "{dir}: {path}: {} patches, {read} with their own numbers ({} by role)",
        entries.len(),
        entries.len() - read
    );
    1
}

#[test]
fn the_examples_view_factors_dicts_are_generated_from_their_descriptions() {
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
    assert!(compared > 0, "no example has a viewFactorsDict");
}

#[test]
fn the_cases_view_factors_dicts_are_generated_from_their_descriptions() {
    let Ok(cases) = std::env::var("UMCF_CASES") else {
        eprintln!(
            "SKIP the_cases_view_factors_dicts_are_generated_from_their_descriptions: set UMCF_CASES=<case>:<case>… to run it"
        );
        return;
    };
    let mut compared = 0;
    for dir in cases.split(':').filter(|d| !d.is_empty()) {
        compared += compare(dir);
    }
    eprintln!("{compared} files compared");
    assert!(compared > 0, "UMCF_CASES gives no case with a viewFactorsDict");
}
