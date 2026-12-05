use super::*;
use crate::RegionKind;
use crate::workflow::Radiation;

fn patch(name: &str, role: Option<Role>, partner: bool, view_factors: Option<Agglomeration>) -> PatchDesc {
    PatchDesc {
        name: name.into(),
        role,
        partner: partner.then(|| ("air".to_string(), name.to_string())),
        from: Vec::new(),
        kind: None,
        view_factors,
    }
}

fn description(patches: Vec<PatchDesc>) -> Description {
    Description {
        regions: vec![RegionDesc {
            name: "vegetation".into(),
            kind: RegionKind::Vegetation,
            mesh: None,
            steps: Vec::new(),
            patches,
            materials: Vec::new(),
            blocks: None,
            mesh_box: None,
            snappy: None,
            zones: Vec::new(),
        }],
        radiation: Some(Radiation {
            region: "vegetation".into(),
            lai_region: Some("air".into()),
            view_factors: true,
            solar_ray_tracing: true,
        }),
        ..Description::default()
    }
}

fn agg(faces: u64, feature_angle: f64) -> Agglomeration {
    Agglomeration { faces, feature_angle }
}

#[test]
fn a_patch_without_numbers_gets_its_roles_as_the_tutorial_has_them() {
    // The street canyon tutorial's vegetation region: every patch the twin of the air's.
    for (role, faces) in [
        (Some(Role::Inlet), 10),
        (Some(Role::Side), 10),
        (Some(Role::Top), 20),
        (Some(Role::Ground), 50),
        (Some(Role::Coupled), 1000),
        (Some(Role::Canopy), 10),
        (None, 50),
    ] {
        assert_eq!(of(&patch("p", role, true, None)), agg(faces, 10.0), "{role:?}");
    }
    assert_eq!(of(&patch("p", Some(Role::Top), true, Some(agg(7, 0.0)))), agg(7, 0.0));
}

#[test]
fn the_dictionary_is_where_each_version_reads_it_and_reads_back() {
    assert_eq!(path("vegetation", OfVersion::V8), "constant/vegetation/viewFactorsDict");
    assert_eq!(path("vegetation", OfVersion::V12), "system/vegetation/viewFactorsDict");
    let d = description(vec![
        patch("top", Some(Role::Top), true, None),
        patch("air_to_street", Some(Role::Coupled), true, Some(agg(3000, 12.5))),
    ]);
    let text = dict(&d, OfVersion::V12, [0.0, 0.0, 1.0]).unwrap();
    assert!(crate::blocks::untouched(&text), "{text}");
    assert!(text.contains("location    \"system/vegetation\";"), "{text}");
    assert!(text.contains("writeFacesAgglomeration true;") && text.contains("skyPosVector    (0 0 1);"), "{text}");
    let doc = Document::parse(&text).unwrap();
    assert_eq!(read(&doc, "top"), Some(agg(20, 10.0)));
    assert_eq!(read(&doc, "air_to_street"), Some(agg(3000, 12.5)));
    assert_eq!(read(&doc, "ground"), None);
    // Written in place over itself: the same text.
    let (_, entries) = entries(&d).unwrap();
    assert_eq!(edit(&text, &entries).unwrap(), text);
}

#[test]
fn a_region_that_cant_be_written_says_why() {
    let mut d = description(Vec::new());
    assert!(entries(&d).unwrap_err().contains("describes no patch"));
    d.regions[0].patches.push(patch("top", Some(Role::Top), false, Some(agg(0, 10.0))));
    assert!(entries(&d).unwrap_err().contains("nFacesInCoarsestLevel is a whole number"));
    d.regions[0].patches[0].view_factors = Some(agg(5, f64::NAN));
    assert!(entries(&d).unwrap_err().contains("featureAngle is a number of degrees"));
    // Any angle OpenFOAM reads is one.
    d.regions[0].patches[0].view_factors = Some(agg(5, 200.0));
    assert!(entries(&d).is_ok());
    d.radiation.as_mut().unwrap().region = "other".into();
    assert!(entries(&d).unwrap_err().contains("the radiation region other isn't in"));
    d.radiation = None;
    assert!(entries(&d).is_err());
}

#[test]
fn a_dictionary_of_the_cases_own_is_edited_in_place() {
    let old = "FoamFile { version 2.0; format ascii; class dictionary; object viewFactorsDict; }\n\
               // the user's\n\
               writeFacesAgglomeration false;\n\
               top\n{\n    nFacesInCoarsestLevel 20; // tuned\n    featureAngle 10;\n    mergeLevels 3;\n}\n";
    let entries = vec![("top".to_string(), agg(40, 10.0)), ("ground".to_string(), agg(50, 10.0))];
    let new = edit(old, &entries).unwrap();
    // Comments, other keys, a pattern's entry and the other values kept; the numbers set, a
    // patch without an entry given one.
    for kept in ["// the user's", "writeFacesAgglomeration false;", "// tuned", "mergeLevels 3;"] {
        assert!(new.contains(kept), "{kept}: {new}");
    }
    let doc = Document::parse(&new).unwrap();
    assert_eq!(read(&doc, "top"), Some(agg(40, 10.0)));
    assert_eq!(read(&doc, "ground"), Some(agg(50, 10.0)));
    // Without featureAngle it is 0 as OpenFOAM reads it: set when another is described.
    let bare = "top { nFacesInCoarsestLevel 20; }\n";
    assert_eq!(edit(bare, &[("top".to_string(), agg(20, 0.0))]).unwrap(), bare);
    assert!(edit(bare, &[("top".to_string(), agg(20, 10.0))]).unwrap().contains("featureAngle"));
    // What would be lost is refused: a macro for a number, an entry that isn't a dictionary.
    let e = edit("n 5;\ntop { nFacesInCoarsestLevel $n; }\n", &entries).unwrap_err();
    assert!(e.contains("top/nFacesInCoarsestLevel isn't a plain number"), "{e}");
    let e = edit("top $other;\n", &entries).unwrap_err();
    assert!(e.contains("its entry top isn't a dictionary"), "{e}");
    assert!(edit("top {", &entries).unwrap_err().contains("doesn't load"));
    // Numbers another entry may give, which one of the patch's own would override: refused, a
    // patch with an entry of its own still set.
    let pattern = "\"gr.*\" { nFacesInCoarsestLevel 500; }\ntop { nFacesInCoarsestLevel 20; featureAngle 10; }\n";
    let e = edit(pattern, &entries).unwrap_err();
    assert!(
        e.contains("patch ground has no entry of its own, and an entry by pattern (\"gr.*\") may give it one"),
        "{e}"
    );
    assert!(edit(pattern, &entries[..1]).unwrap().contains("nFacesInCoarsestLevel 40;"));
    let e = edit("#include \"agglomeration\"\ntop { nFacesInCoarsestLevel 20; }\n", &entries).unwrap_err();
    assert!(e.contains("`#include` at its top may give or change the patches' entries"), "{e}");
    // After the patches' own entries too: refused, for every patch.
    let e = edit(
        "top { nFacesInCoarsestLevel 20; }\nground { nFacesInCoarsestLevel 1; }\n#include \"agglomeration\"\n",
        &entries,
    )
    .unwrap_err();
    assert!(e.contains("`#include` at its top"), "{e}");
    // Twice: merged by OpenFOAM, refused.
    let e = edit("top { nFacesInCoarsestLevel 20; featureAngle 5; }\ntop { nFacesInCoarsestLevel 30; }\n", &entries)
        .unwrap_err();
    assert!(e.contains("patch top has two entries"), "{e}");
    // A macro in the entry: its numbers aren't read, even when the plain ones are the description's.
    let doc = Document::parse("defs { featureAngle 5; }\ntop { nFacesInCoarsestLevel 20; featureAngle 10; $defs; }\n")
        .unwrap();
    assert_eq!(read(&doc, "top"), None);
    // A pattern as a patch's entry ("roo.1" matches rooX1 too): not read, not set.
    let roof = vec![("roo.1".to_string(), agg(40, 10.0))];
    let dotted = "\"roo.1\" { nFacesInCoarsestLevel 20; featureAngle 10; }\n";
    assert_eq!(read(&Document::parse(dotted).unwrap(), "roo.1"), None);
    let e = edit(dotted, &roof).unwrap_err();
    assert!(e.contains("patch roo.1's entry is a pattern"), "{e}");
    assert!(
        edit("roo.1 { nFacesInCoarsestLevel 20; featureAngle 10; }\n", &roof)
            .unwrap()
            .contains("nFacesInCoarsestLevel 40;")
    );
    // A number twice in a patch's entry: not read, refused, even when the last is the description's.
    let twice = "top { nFacesInCoarsestLevel 40; featureAngle 5; featureAngle 10; }\nground { nFacesInCoarsestLevel 50; featureAngle 10; }\n";
    assert_eq!(read(&Document::parse(twice).unwrap(), "top"), None);
    let e = edit(twice, &[("top".to_string(), agg(40, 10.0))]).unwrap_err();
    assert!(e.contains("its entry top gives featureAngle twice"), "{e}");
    // Ordinary files: a stray `;`, a quoted plain name; a pattern after a patch's own entry.
    for ok in [
        "top { nFacesInCoarsestLevel 20; featureAngle 10; };\n",
        "\"top\" { nFacesInCoarsestLevel 20; featureAngle 10; }\n",
    ] {
        let new = edit(ok, &entries).unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert!(new.contains("nFacesInCoarsestLevel 40;"), "{new}");
    }
    let e = edit("top { nFacesInCoarsestLevel 20; }\n\"(top|ground)\" { nFacesInCoarsestLevel 9; }\n", &entries)
        .unwrap_err();
    assert!(e.contains("patch ground has no entry of its own"), "{e}");
    assert!(
        edit("top { nFacesInCoarsestLevel 20; }\n\"(top|ground)\" { nFacesInCoarsestLevel 9; }\n", &entries[..1])
            .unwrap()
            .contains("nFacesInCoarsestLevel 40;")
    );
    let e = edit("defs { featureAngle 10; }\ntop { $defs; nFacesInCoarsestLevel 20; }\n", &entries).unwrap_err();
    assert!(e.contains("its entry top holds `$defs`"), "{e}");
}

#[test]
fn the_description_reads_and_writes_a_patchs_view_factors() {
    let d = description(vec![
        patch("top", Some(Role::Top), false, Some(agg(25, 7.5))),
        patch("ground", Some(Role::Ground), false, None),
    ]);
    let text = d.write();
    // A dictionary ends at its `}`: no stray `;` after it.
    assert!(text.contains("{ role top; viewFactors { nFacesInCoarsestLevel 25; featureAngle 7.5; } }"), "{text}");
    assert_eq!(Document::parse(&text).unwrap().root.problems(), Vec::<String>::new());
    let (back, problems) = Description::read(&Document::parse(&text).unwrap());
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(back.regions[0].patches, d.regions[0].patches);
    // Wrong ones are problems, named; a featureAngle left out is 0.
    let read_with = |entry: &str| {
        let t = text.replace("viewFactors { nFacesInCoarsestLevel 25; featureAngle 7.5; }", entry);
        let (d, problems) = Description::read(&Document::parse(&t).unwrap());
        (
            d.regions[0].patches[0].view_factors,
            problems.iter().map(|p| format!("{}: {}", p.at, p.message)).collect::<Vec<_>>(),
        )
    };
    assert_eq!(read_with("viewFactors { nFacesInCoarsestLevel 25; }"), (Some(agg(25, 0.0)), Vec::new()));
    for bad in [
        "viewFactors 5;",
        "viewFactors { featureAngle 10; }",
        "viewFactors { nFacesInCoarsestLevel 2.5; }",
        "viewFactors { nFacesInCoarsestLevel 5; mergeLevels 2; }",
        "viewFactors { nFacesInCoarsestLevel 5; nFacesInCoarsestLevel 6; }",
        "viewFactors { nFacesInCoarsestLevel $n; }",
    ] {
        let (v, problems) = read_with(bad);
        assert_eq!(v, None, "{bad}");
        assert!(
            problems.iter().any(|p| p.contains("regions/vegetation/patches/top/viewFactors")),
            "{bad}: {problems:?}"
        );
    }
    let (v, problems) = read_with("viewFactors { nFacesInCoarsestLevel 0; }");
    assert_eq!(v, None);
    assert!(problems.iter().any(|p| p.contains("from 1 to")), "{problems:?}");
    // Not the radiation region's (radiation moved, or taken out): read and kept, no problem
    // (the case check says it isn't used).
    for rad in [Some("air"), None] {
        let mut other = d.clone();
        match rad {
            Some(r) => other.radiation.as_mut().unwrap().region = r.into(),
            None => other.radiation = None,
        }
        let (back, problems) = Description::read(&Document::parse(&other.write()).unwrap());
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(back.regions[0].patches[0].view_factors, Some(agg(25, 7.5)));
    }
}
