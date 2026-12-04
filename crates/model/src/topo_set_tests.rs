use super::*;
use crate::RegionKind;
use crate::workflow::Split;

fn region(
    name: &str,
    kind: RegionKind,
    mesh: Option<MeshBuild>,
    steps: Vec<RegionStep>,
    zones: Vec<CellZone>,
) -> RegionDesc {
    RegionDesc {
        name: name.into(),
        kind,
        mesh,
        steps,
        patches: Vec::new(),
        materials: Vec::new(),
        blocks: None,
        mesh_box: None,
        snappy: None,
        zones,
    }
}

fn boxed(name: &str, min: [f64; 3], max: [f64; 3]) -> CellZone {
    CellZone { name: name.into(), cells: Cells::Box { min, max } }
}

fn trees() -> CellZone {
    CellZone {
        name: "trees".into(),
        cells: Cells::Surface { file: "air_to_vegetation.stl".into(), outside: vec![[10.0, 10.0, 50.0]] },
    }
}

fn topo() -> RegionStep {
    RegionStep::Sets { setset_batch: None }
}

fn batch_step(b: &str) -> RegionStep {
    RegionStep::Sets { setset_batch: Some(b.into()) }
}

/// The street canyon with vegetation: the air makes the trees (and so does the vegetation's
/// split, from the air's file), the street its soil and brick by a batch in OpenFOAM-8.
fn canyon() -> Description {
    let split = Split { of: "air".into(), zone: Some("trees".into()), dict: Split::default_dict("air") };
    Description {
        regions: vec![
            region("air", RegionKind::Fluid, Some(MeshBuild::Block), vec![topo()], vec![trees()]),
            region("vegetation", RegionKind::Vegetation, Some(MeshBuild::Split(split)), vec![], vec![]),
            region(
                "street",
                RegionKind::Solid,
                Some(MeshBuild::Block),
                vec![batch_step("system/street/setset.batch")],
                vec![
                    boxed("soil", [-1000.0, -1000.0, -10.0], [1000.0, 1000.0, -0.1]),
                    boxed("brick", [-1000.0, -1000.0, -0.1], [1000.0, 1000.0, 10.0]),
                ],
            ),
        ],
        ..Description::default()
    }
}

#[test]
fn the_files_follow_the_steps_splits_and_version() {
    let d = canyon();
    let t8 = targets(&d, OfVersion::V8, None).unwrap();
    let paths: Vec<(&str, bool, &[String])> =
        t8.iter().map(|t| (t.path.as_str(), t.batch, t.regions.as_slice())).collect();
    assert_eq!(
        paths,
        [
            ("system/air/topoSetDict", false, &["air".to_string(), "vegetation".to_string()][..]),
            ("system/street/setset.batch", true, &["street".to_string()][..]),
        ]
    );
    // OpenFOAM-12 has no setSet: the street's topoSetDict.
    let t12 = targets(&d, OfVersion::V12, None).unwrap();
    assert_eq!(t12.get(1).map(|t| (t.path.as_str(), t.batch)), Some(("system/street/topoSetDict", false)));
    // One region: its own, and those its zones go into (a split from it), or that it reads.
    let only: Vec<String> =
        targets(&d, OfVersion::V8, Some("vegetation")).unwrap().into_iter().map(|t| t.path).collect();
    assert_eq!(only, ["system/air/topoSetDict"]);
    let only: Vec<String> = targets(&d, OfVersion::V8, Some("street")).unwrap().into_iter().map(|t| t.path).collect();
    assert_eq!(only, ["system/street/setset.batch"]);
    assert!(unmade(&d).is_empty());
}

#[test]
fn what_cant_be_written_is_refused() {
    // A split by a zone the region it is split from doesn't describe (it makes another): the
    // file it reads left out, air's own steps reading it too, and said.
    let mut d = canyon();
    d.regions[0].zones = vec![boxed("other", [0.0; 3], [1.0; 3])];
    let paths: Vec<String> = targets(&d, OfVersion::V12, None).unwrap().into_iter().map(|t| t.path).collect();
    assert!(!paths.contains(&"system/air/topoSetDict".to_string()), "{paths:?}");
    assert_eq!(unsplit(&d).len(), 1);
    // Air making another zone in the file its split reads: splitMeshRegions would split it off
    // too: refused. The split given a file of its own: that file makes its zone only.
    let mut d = canyon();
    d.regions[0].zones.push(boxed("hedge", [0.0; 3], [1.0; 3]));
    let e = targets(&d, OfVersion::V12, None).unwrap_err();
    assert!(
        e.contains("system/air/topoSetDict is read by the split of region vegetation and by region air's own steps, which make hedge there too"),
        "{e}"
    );
    if let Some(MeshBuild::Split(sp)) = &mut d.regions[1].mesh {
        sp.dict = "system/vegetation/topoSetDict".into();
    }
    let t = targets(&d, OfVersion::V12, None).unwrap();
    let veg = t.iter().find(|t| t.path == "system/vegetation/topoSetDict").unwrap();
    assert_eq!(veg.zones.iter().map(|z| z.name.as_str()).collect::<Vec<_>>(), ["trees"]);
    // Air's own steps make all its zones (its setFields may need the trees).
    let air = t.iter().find(|t| t.path == "system/air/topoSetDict").unwrap();
    assert_eq!(air.zones.iter().map(|z| z.name.as_str()).collect::<Vec<_>>(), ["trees", "hedge"]);
    // A split whose zone isn't known: no file for it.
    let mut d = canyon();
    d.regions[0].steps.clear();
    if let Some(MeshBuild::Split(sp)) = &mut d.regions[1].mesh {
        sp.zone = None;
    }
    assert!(targets(&d, OfVersion::V12, None).unwrap().iter().all(|t| t.path != "system/air/topoSetDict"));
    let mut d = canyon();
    d.regions[0].zones = vec![boxed("other", [0.0; 3], [1.0; 3])];
    // From a region that describes none: the file the split reads left out, for every region
    // reading it (written without the zone, the split would fail), and said.
    d.regions[0].zones.clear();
    let paths: Vec<String> = targets(&d, OfVersion::V12, None).unwrap().into_iter().map(|t| t.path).collect();
    assert!(!paths.contains(&"system/air/topoSetDict".to_string()), "{paths:?}");
    assert_eq!(unsplit(&d), [("vegetation".to_string(), "air".to_string(), "system/air/topoSetDict".to_string())]);
    // A split from a region the description doesn't have.
    let mut d = canyon();
    d.regions.remove(0);
    assert!(targets(&d, OfVersion::V12, None).unwrap_err().contains("which isn't in the description"));
    // One file for two regions' zones that differ, and one read both ways.
    let mut d = canyon();
    d.regions[2].steps = vec![batch_step("system/air/topoSetDict")];
    let e = targets(&d, OfVersion::V8, None).unwrap_err();
    assert!(e.contains("read as a setSet batch and as a topoSetDict"), "{e}");
    // In OpenFOAM-12 the street's step runs topoSet on its own topoSetDict: no clash.
    assert!(targets(&d, OfVersion::V12, None).is_ok());
    let mut d = canyon();
    d.regions[1].mesh = Some(MeshBuild::Split(Split {
        of: "air".into(),
        zone: Some("trees".into()),
        dict: "system/street/topoSetDict".into(),
    }));
    let e = targets(&d, OfVersion::V12, None).unwrap_err();
    assert!(e.contains("for the zones of region air and of region street, which aren't the same"), "{e}");
    // A zone that isn't right.
    let mut d = canyon();
    d.regions[2].zones[0] = boxed("soil", [0.0, 0.0, 1.0], [1.0, 1.0, 0.0]);
    assert!(
        targets(&d, OfVersion::V8, None).unwrap_err().contains("region street, zone soil: has its min above its max")
    );
    // Zones no file makes: said.
    let mut d = canyon();
    d.regions[2].steps.clear();
    assert_eq!(unmade(&d), [("street".to_string(), vec!["soil".to_string(), "brick".to_string()])]);
    // A region without steps, split by one of its zones: the others are made by no file.
    let mut d = canyon();
    d.regions[0].steps.clear();
    d.regions[0].zones.push(boxed("other", [0.0; 3], [1.0; 3]));
    assert_eq!(unmade(&d), [("air".to_string(), vec!["other".to_string()])]);
}

#[test]
fn the_files_read_back_as_written() {
    let d = canyon();
    for v in OfVersion::ALL {
        for t in targets(&d, v, None).unwrap() {
            let text = text(&t);
            assert!(crate::blocks::untouched(&text), "{}", t.path);
            assert_eq!(read(&t, &text).unwrap(), *t.zones, "{}", t.path);
            // A batch reads as a dictionary too, as the case holds it.
            assert!(umcf_foam_dict::Document::parse(&text).is_ok_and(|doc| doc.to_string() == text), "{}", t.path);
        }
    }
    let t = targets(&d, OfVersion::V8, None).unwrap();
    let b = text(&t[1]);
    assert!(b.starts_with("# Written by umcfGui"), "{b}");
    assert!(
        b.contains(
            "cellSet soil new boxToCell (-1000 -1000 -10)(1000 1000 -0.1)\ncellZoneSet soil new setToCellZone soil\n"
        ),
        "{b}"
    );
    // A change after the stamp is seen.
    assert!(!crate::blocks::untouched(&b.replace("-0.1", "-0.2")));
    let dict = text(&t[0]);
    assert!(
        dict.contains(
            "file            \"constant/triSurface/air_to_vegetation.stl\";\n            outsidePoints   ((10 10 50));"
        ),
        "{dict}"
    );
}

#[test]
fn the_cases_files_are_read_strictly() {
    let pair = |set: &str, zone: &str| format!("actions ( {set} {zone} );");
    let set = "{ name soil; type cellSet; action new; source boxToCell; sourceInfo { box (0 0 0)(1 1 1); } }";
    let zone = "{ name soil; type cellZoneSet; action new; source setToCellZone; sourceInfo { set soil; } }";
    let read_text = |t: &str| read_dict(&umcf_foam_dict::Document::parse(t).unwrap().root);
    assert_eq!(read_text(&pair(set, zone)).unwrap(), [boxed("soil", [0.0; 3], [1.0; 3])]);
    // An empty list makes none; a header is read; no actions at all is what topoSet stops on.
    let header = "FoamFile { version 2.0; format ascii; class dictionary; object topoSetDict; }";
    assert_eq!(read_text(&format!("{header} actions ();")).unwrap(), []);
    assert!(read_text(header).unwrap_err().contains("no actions"));
    for (text, why) in [
        (
            pair(set, "{ name soil; type cellZoneSet; action new; source setToCellZone; sourceInfo { set other; } }"),
            "followed by another action",
        ),
        (pair(&set.replace("boxToCell", "cylinderToCell"), zone), "of cylinderToCell"),
        (pair(&set.replace("action new", "action add"), zone), "action add"),
        (pair(&set.replace("box (0 0 0)(1 1 1);", "box (0 0 0)(1 1 1); extra 1;"), zone), "other keys than one box"),
        (pair(set, &format!("{zone} {set} {zone}")), "made twice"),
        (format!("actions ( {set} );"), "made into no zone"),
        (pair(set, zone).replace("actions", "#include \"x\"\nactions"), "macro or directive"),
        (pair(set, zone) + " other 1;", "its other"),
        (pair(&set.replace("soil;", "$z;"), zone), "plain name"),
        ("actions $list;".to_string(), "aren't a list"),
    ] {
        let e = read_text(&text).unwrap_err();
        assert!(e.contains(why), "{text}: {e}");
    }
    // A surface: the cases' options only, its file in constant/triSurface.
    let surface = |info: &str| {
        format!(
            "actions ( {{ name trees; type cellSet; action new; source surfaceToCell; sourceInfo {{ {info} }} }} {{ name trees; type cellZoneSet; action new; source setToCellZone; sourceInfo {{ set trees; }} }} );"
        )
    };
    let options = "outsidePoints ((10 10 50)); includeCut true; includeInside yes; includeOutside off; nearDistance -1; curvature -100;";
    assert_eq!(
        read_text(&surface(&format!("file \"constant/triSurface/air_to_vegetation.stl\"; {options}"))).unwrap(),
        [trees()]
    );
    for (info, why) in [
        (format!("file \"elsewhere/a.stl\"; {options}"), "file that isn't one of constant/triSurface"),
        (
            format!("file \"constant/triSurface/a.stl\"; {}", options.replace("includeCut true", "includeCut false")),
            "includeCut other than",
        ),
        (
            format!("file \"constant/triSurface/a.stl\"; {}", options.replace(" nearDistance -1;", "")),
            "without each of",
        ),
        (
            format!("file \"constant/triSurface/a.stl\"; {} useSurfaceOrientation true;", options),
            "useSurfaceOrientation",
        ),
        (
            format!("file \"constant/triSurface/a.stl\"; {}", options.replace("((10 10 50))", "(10 10 50)")),
            "outsidePoints",
        ),
    ] {
        let e = read_text(&surface(&info)).unwrap_err();
        assert!(e.contains(why), "{info}: {e}");
    }
    // A batch: its lines, what is after # left out.
    let b = "# made by hand\ncellSet soil new boxToCell (0 0 0)(1 1 1) # the soil\n\ncellZoneSet soil new setToCellZone soil\n";
    assert_eq!(read_batch(b).unwrap(), [boxed("soil", [0.0; 3], [1.0; 3])]);
    let s = "cellSet trees new surfaceToCell \"constant/triSurface/air_to_vegetation.stl\" ((10 10 50)) true true false -1 -100\ncellZoneSet trees new setToCellZone trees\n";
    assert_eq!(read_batch(s).unwrap(), [trees()]);
    // setSet stops at quit (its first word); a line after it, which setSet doesn't run, is what
    // the zones can't say.
    assert_eq!(read_batch(&format!("{b}quit now\n# end\n")).unwrap(), [boxed("soil", [0.0; 3], [1.0; 3])]);
    assert!(read_batch(&format!("{b}quit\nnot read\n")).unwrap_err().contains("a line after quit"));
    for (text, why) in [
        ("cellSet soil new boxToCell (0 0 0)(1 1 1)\n", "not made into its zone"),
        (
            "cellSet soil new boxToCell (0 0 0)(1 1 1)\ncellZoneSet soil new setToCellZone other\n",
            "not made into its zone",
        ),
        ("faceSet f new patchToFace walls\n", "the line faceSet"),
        ("cellSet soil add boxToCell (0 0 0)(1 1 1)\n", "the line cellSet soil add"),
        (
            "cellSet trees new surfaceToCell \"constant/triSurface/a.stl\" ((10 10 50)) true true true -1 -100\n",
            "the line",
        ),
        ("exit\n", "the line exit"),
        // A `)` closing the list early, a comment hiding its end: not read as one line.
        ("cellSet z new boxToCell (0 0 0)(1 1 1) ); junk ( 5\ncellZoneSet z new setToCellZone z\n", "doesn't read"),
        ("cellSet z new boxToCell (0 0 0)(1 1 1) // note\ncellZoneSet z new setToCellZone z\n", "doesn't read"),
    ] {
        let e = read_batch(text).unwrap_err();
        assert!(e.contains(why), "{text}: {e}");
    }
    // A hostile file stops at the cap.
    let many: String = (0..3000)
        .map(|i| format!("cellSet z{i} new boxToCell (0 0 0)(1 1 1)\ncellZoneSet z{i} new setToCellZone z{i}\n"))
        .collect();
    assert!(read_batch(&many).unwrap_err().contains("more than"));
}

#[test]
fn the_differences_are_named() {
    let a = boxed("soil", [0.0; 3], [1.0; 3]);
    let b = boxed("brick", [0.0; 3], [2.0; 3]);
    assert!(differences(&[a.clone(), b.clone()], &[a.clone(), b.clone()]).is_empty());
    assert_eq!(
        differences(&[b.clone(), a.clone()], &[a.clone(), b.clone()]),
        ["the zones are made in another order there"]
    );
    assert_eq!(differences(std::slice::from_ref(&a), &[a.clone(), b.clone()]), ["zone brick isn't made there"]);
    assert_eq!(
        differences(&[a.clone(), b.clone()], std::slice::from_ref(&a)),
        ["zone brick is made there, which the description doesn't make"]
    );
    let c = boxed("soil", [0.0; 3], [3.0; 3]);
    assert_eq!(differences(&[c], &[a]), ["zone soil is made of other cells there"]);
}

#[test]
fn a_zone_is_checked() {
    assert!(boxed("soil", [0.0; 3], [0.0; 3]).problem().is_none());
    assert!(boxed("1soil", [0.0; 3], [1.0; 3]).problem().unwrap().contains("plain OpenFOAM name"));
    assert!(boxed("soil", [f64::NAN, 0.0, 0.0], [1.0; 3]).problem().unwrap().contains("finite"));
    let s = |file: &str, outside: Vec<[f64; 3]>| CellZone {
        name: "t".into(),
        cells: Cells::Surface { file: file.into(), outside },
    };
    assert!(s("a b.stl", vec![[0.0; 3]]).problem().unwrap().contains("isn't the name of a file"));
    assert!(s("sub/a.stl", vec![[0.0; 3]]).problem().is_some());
    assert!(s("a.stl", vec![]).problem().unwrap().contains("no outside point"));
    assert!(s("a.stl", vec![[0.0; 3]]).problem().is_none());
}

#[test]
fn a_path_is_read_inside_the_case() {
    assert_eq!(in_case("./system/street/setset.batch"), "system/street/setset.batch");
    assert_eq!(in_case("system/./street/setset.batch"), "system/street/setset.batch");
    assert_eq!(in_case("./system//street/setset.batch"), "system/street/setset.batch");
    let regions = ["air".to_string(), "street".to_string()];
    assert_eq!(unread("system/street/setset.batch", &regions), None);
    assert_eq!(unread("system/x.batch", &regions), None);
    assert!(unread("constant/x.batch", &regions).unwrap().contains("couldn't read it back"));
    // Where the case isn't read: the root, a directory that isn't a region's, deeper.
    for there in ["setset.batch", "system/batches/street.batch", "system/air/sets/topoSetDict"] {
        assert!(unread(there, &regions).unwrap().contains("couldn't read it back"), "{there}");
    }
    // Names the case skips.
    for skipped in ["system/street/.batch", "system/street/setset.batch~", "system/street/setset.batch.gz"] {
        assert!(unread(skipped, &regions).unwrap().contains("skips"), "{skipped}");
    }
    for odd in ["/abs/setset.batch", "../x/setset.batch", "system/../../x", "C:\\x", "system\\x", "system//x"] {
        assert!(unread(odd, &regions).unwrap().contains("isn't a path inside the case"), "{odd}");
    }
}

#[test]
fn what_is_left_says_why() {
    let regions = ["air".to_string(), "vegetation".to_string()];
    // A split's own file (air's steps don't read it), the case's, making another zone too.
    let mut d = canyon();
    d.regions[0].steps.clear();
    if let Some(MeshBuild::Split(sp)) = &mut d.regions[1].mesh {
        sp.dict = "system/vegetation/topoSetDict".into();
    }
    let t = targets(&d, OfVersion::V12, None).unwrap();
    let split = t.iter().find(|t| t.path == "system/vegetation/topoSetDict").unwrap();
    let own = dict(&Target { zones: vec![trees(), boxed("other", [0.0; 3], [1.0; 3])].into(), ..split.clone() })
        .replace("// checksum", "// edited");
    let why = left(split, Some(&own), true, &regions).unwrap();
    assert!(
        why.contains("makes zone other besides the zone the split of region vegetation takes out, which splitMeshRegions would split off too"),
        "{why}"
    );
    // Another file umcfGui writes at its path: left, not written over.
    let block = crate::blocks::stamped("The blocks of region air.", "vertices ( );\n");
    let why = left(split, Some(&block), true, &regions).unwrap();
    assert!(why.contains("it is another file umcfGui writes"), "{why}");
    // Its own, generated: written over.
    assert_eq!(left(split, Some(&dict(split)), true, &regions), None);
    // Two splits by their own zones from one file.
    let mut d = canyon();
    d.regions[0].steps.clear();
    d.regions[0].zones.push(boxed("bushes", [0.0; 3], [1.0; 3]));
    let mut second = d.regions[1].clone();
    second.name = "vegetation2".into();
    if let Some(MeshBuild::Split(sp)) = &mut second.mesh {
        sp.zone = Some("bushes".into());
    }
    d.regions.push(second);
    let e = targets(&d, OfVersion::V12, None).unwrap_err();
    assert!(e.contains("is read by the splits of regions vegetation and vegetation2, each by its own zone"), "{e}");
}

#[test]
fn a_file_shared_by_splits_of_several_regions_concerns_each() {
    // Review finding: a and b sharing a file with the same zone, c with another zone: asked for
    // b, the file was written with a's zone (c's split then took a's cells).
    let split = |of: &str| {
        Some(MeshBuild::Split(Split {
            of: of.into(),
            zone: Some("z".into()),
            dict: "system/shared/topoSetDict".into(),
        }))
    };
    let same = boxed("z", [0.0; 3], [1.0; 3]);
    let d = Description {
        regions: vec![
            region("a", RegionKind::Fluid, Some(MeshBuild::Block), vec![], vec![same.clone()]),
            region("b", RegionKind::Fluid, Some(MeshBuild::Block), vec![], vec![same]),
            region("c", RegionKind::Fluid, Some(MeshBuild::Block), vec![], vec![boxed("z", [0.0; 3], [2.0; 3])]),
            // s2 merging into the file after s3's conflict was found.
            region("s1", RegionKind::Vegetation, split("a"), vec![], vec![]),
            region("s3", RegionKind::Vegetation, split("c"), vec![], vec![]),
            region("s2", RegionKind::Vegetation, split("b"), vec![], vec![]),
        ],
        ..Description::default()
    };
    assert!(targets(&d, OfVersion::V12, None).unwrap_err().contains("aren't the same"));
    for r in ["a", "b", "c", "s1", "s2", "s3"] {
        assert!(targets(&d, OfVersion::V12, Some(r)).is_err(), "{r}");
    }
    // A problem of a file b neither reads nor has its zones made in (a's own): not b's.
    let mut d = d;
    d.regions.retain(|r| r.name != "c" && r.name != "s3");
    d.regions[0].steps = vec![topo()];
    d.regions[0].zones.push(boxed("bad", [1.0; 3], [0.0; 3]));
    assert!(targets(&d, OfVersion::V12, Some("a")).unwrap_err().contains("zone bad"));
    assert!(targets(&d, OfVersion::V12, Some("b")).is_ok());
}

#[test]
fn a_shared_file_with_an_undescribed_split_zone_is_left_for_every_owner() {
    // Review: splits from a and b share a file, b not describing the zone: left out for both
    // (written with a's zone alone, b's split would take nothing off), and said.
    let split = |of: &str| {
        Some(MeshBuild::Split(Split {
            of: of.into(),
            zone: Some("z".into()),
            dict: "system/shared/topoSetDict".into(),
        }))
    };
    let d = Description {
        regions: vec![
            region("a", RegionKind::Fluid, Some(MeshBuild::Block), vec![], vec![boxed("z", [0.0; 3], [1.0; 3])]),
            region("b", RegionKind::Fluid, Some(MeshBuild::Block), vec![], vec![boxed("other", [0.0; 3], [1.0; 3])]),
            region("s1", RegionKind::Vegetation, split("a"), vec![], vec![]),
            region("s2", RegionKind::Vegetation, split("b"), vec![], vec![]),
        ],
        ..Description::default()
    };
    for only in [None, Some("a"), Some("s1"), Some("b")] {
        let t = targets(&d, OfVersion::V12, only).unwrap();
        assert!(t.iter().all(|t| t.path != "system/shared/topoSetDict"), "{only:?}");
    }
    assert_eq!(unsplit(&d), [("s2".to_string(), "b".to_string(), "system/shared/topoSetDict".to_string())]);
}
