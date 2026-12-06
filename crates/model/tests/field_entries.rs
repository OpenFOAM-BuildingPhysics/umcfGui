//! What a patch without an entry in a field would get (`umcf_model::field_entries`), against what
//! the case's own fields give it, read only: the cases of `UMCF_CASES` (`:`-separated case
//! directories) when it is set. The examples carry no mesh, so their import tells no roles.
//!
//! For each start-time field and each described patch with an entry of its own, the entry is
//! taken away (in the keys only) and the one it would get is compared with it. A copy from
//! another patch of its role must have the same type. A template only counts how often it differs:
//! a case may choose otherwise, as the 3×3 cases' top does with a fixed temperature where the
//! template slips. A case that doesn't open fails it, and so does a run that compares no entry.

use umcf_core::CaseFs;
use umcf_model::description::Description;
use umcf_model::field_entries::{self as fe, Source};

fn compare(dir: &str) -> usize {
    let fs = umcf_core::DirFs::new(dir);
    let case = match umcf_model::Case::open_with(&fs, umcf_model::OpenOptions::default()) {
        Ok(c) => c,
        Err(e) => panic!("{dir}: doesn't open: {e}"),
    };
    assert!(!case.fields_pending, "{dir}: its fields aren't read");
    let (desc, _) = Description::import(&case);
    let (mut copied, mut by_role, mut differ) = (0, 0, Vec::new());
    for r in desc.regions.iter().filter(|r| !r.patches.is_empty()) {
        let Some(cr) = case.region(&r.name) else { continue };
        let mesh = cr.patches.clone().unwrap_or_default();
        let meshed = |p: &str| {
            mesh.iter()
                .find(|m| m.name == p)
                .map(|m| fe::Meshed { kind: m.kind.clone(), groups: umcf_model::patch_groups(&mesh, p) })
        };
        for f in cr.fields.iter().filter(|f| f.boundary_field && !f.indirect && !f.too_big) {
            let Some(bcs) = &f.bcs else { continue };
            // The file as workflow.dictionaries reads it, every entry's text with it (read only).
            let bytes = match fs.read(&f.path, 1 << 30) {
                Ok(Some(b)) => b,
                other => panic!("{dir}: {}: doesn't read: {other:?}", f.path),
            };
            let mut file = None;
            let limits = umcf_foam_field::Limits { max_bytes: 1 << 30, ..Default::default() };
            // One the command can't edit it only notes: passed over here too.
            if let Err(e) = umcf_foam_field::rewrite(&bytes, &limits, |doc| {
                file = fe::keys(doc);
                Ok(())
            }) {
                eprintln!("{dir}: {}: not compared, it can't be edited ({e})", f.path);
                continue;
            }
            let Some(file) = file else { continue };
            let (keys, nonuniform) = (file.keys.clone(), file.nonuniform);
            // Complete as it is: nothing to add.
            let m = fe::missing(&f.name, r, &file, &meshed);
            let lacking: Vec<&(String, Source)> =
                m.add.iter().filter(|(p, _)| mesh.iter().any(|q| q.name == *p)).collect();
            assert!(lacking.is_empty(), "{dir}: {}: {lacking:?} have no entry", f.path);
            for p in r.patches.iter().filter(|p| p.role.is_some()) {
                let Some(own) = bcs.iter().rfind(|b| !b.pattern && b.patch == p.name) else { continue };
                let without: Vec<fe::Key> = keys.iter().filter(|k| k.pattern || k.name != p.name).cloned().collect();
                let m = fe::missing(&f.name, r, &fe::File { keys: without, indirect: false, nonuniform }, &meshed);
                let Some((_, source)) = m.add.iter().find(|(q, _)| *q == p.name) else { continue };
                match source {
                    Source::Patch(q) => {
                        let theirs = bcs.iter().rfind(|b| !b.pattern && b.patch == *q).and_then(|b| b.kind.clone());
                        assert_eq!(theirs, own.kind, "{dir}: {}: {} would be given {q}'s entry", f.path, p.name);
                        copied += 1;
                    }
                    Source::Role => {
                        let t = fe::template(r.kind, &f.name, p.role.unwrap()).unwrap();
                        let kind = t.split("type ").nth(1).and_then(|x| x.split(';').next()).map(str::to_string);
                        if kind != own.kind {
                            differ.push(format!("{}/{}: {:?} for {:?}", f.path, p.name, kind, own.kind));
                        }
                        by_role += 1;
                    }
                    Source::Constraint(kind) => {
                        assert_eq!(own.kind.as_deref(), Some(kind.as_str()), "{dir}: {}: {}", f.path, p.name);
                    }
                    Source::None(_) => {}
                }
            }
        }
    }
    eprintln!(
        "{dir}: {copied} entries copied of their type, {by_role} by role ({} of another type: {differ:?})",
        differ.len()
    );
    copied + by_role
}

#[test]
fn a_patch_without_an_entry_would_get_one_of_its_type() {
    let Ok(cases) = std::env::var("UMCF_CASES") else {
        eprintln!("SKIP a_patch_without_an_entry_would_get_one_of_its_type: set UMCF_CASES=<case>:<case>… to run it");
        return;
    };
    let mut compared = 0;
    for dir in cases.split(':').filter(|d| !d.is_empty()) {
        compared += compare(dir);
    }
    eprintln!("{compared} entries compared");
    assert!(compared > 0, "UMCF_CASES gives no case with fields to compare");
}
