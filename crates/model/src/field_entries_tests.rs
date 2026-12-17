use super::*;
use crate::description::PatchDesc;
use umcf_foam_dict::Document;

fn patch(name: &str, role: Option<Role>) -> PatchDesc {
    PatchDesc { name: name.into(), role, partner: None, from: Vec::new(), kind: None, view_factors: None }
}

/// A coupled patch with the partner the workflow maps it to.
fn coupled(name: &str) -> PatchDesc {
    PatchDesc { partner: Some(("street".into(), name.into())), ..patch(name, Some(Role::Coupled)) }
}

fn region(kind: RegionKind, patches: Vec<PatchDesc>) -> RegionDesc {
    RegionDesc {
        name: "air".into(),
        kind,
        mesh: None,
        steps: vec![crate::workflow::RegionStep::ChangeDictionary],
        patches,
        materials: Vec::new(),
        blocks: None,
        mesh_box: None,
        snappy: None,
        zones: Vec::new(),
    }
}

fn field(entries: &str) -> Document {
    Document::parse(&format!("internalField uniform 0;\nboundaryField\n{{\n{entries}\n}}\n")).unwrap()
}

fn plan(kind: RegionKind, name: &str, patches: Vec<PatchDesc>, entries: &str) -> Missing {
    let doc = field(entries);
    missing(name, &region(kind, patches), &keys(&doc).unwrap(), &|_| None)
}

#[test]
fn a_patch_without_an_entry_takes_one_of_its_role_else_its_roles_template() {
    let patches = vec![
        patch("inlet", Some(Role::Inlet)),
        coupled("street"),
        coupled("roofs"),
        patch("side1", Some(Role::Side)),
        patch("outlet", Some(Role::Outlet)),
        patch("odd", None),
    ];
    let m = plan(
        RegionKind::Fluid,
        "T",
        patches,
        "inlet { type uniformFixedValue; uniformValue tableFile; uniformValueCoeffs { file \"$FOAM_CASE/0/air/Tambient\"; } }\n\
         street { type compressible::CFDHAMfluidTemperatureCoupledMixed; value uniform 300; }",
    );
    assert_eq!(
        m.add,
        [
            ("roofs".to_string(), Source::Patch("street".into())),
            ("side1".to_string(), Source::Role),
            ("outlet".to_string(), Source::Role),
            ("odd".to_string(), Source::None(Why::NoRole)),
        ]
    );
    assert!(m.maybe.is_empty());
    // An inlet's profile, the radiation's fields: no template.
    let m = plan(RegionKind::Fluid, "T", vec![patch("inlet", Some(Role::Inlet))], "");
    assert_eq!(m.add, [("inlet".to_string(), Source::None(Why::NoTemplate))]);
    let m = plan(RegionKind::Fluid, "qr", vec![patch("ground", Some(Role::Ground))], "");
    assert_eq!(m.add, [("ground".to_string(), Source::None(Why::NoTemplate))]);
    let m = plan(RegionKind::Vegetation, "T", vec![patch("top", Some(Role::Sky))], "");
    assert_eq!(m.add, [("top".to_string(), Source::None(Why::NoTemplate))]);
}

#[test]
fn a_patch_whose_role_reads_data_by_its_name_gets_none() {
    // Mesoscale data mapped onto the patch by its name: not copied, and no template behind it.
    let patches = vec![patch("west", Some(Role::Inlet)), patch("north", Some(Role::Inlet))];
    let m = plan(
        RegionKind::Fluid,
        "U",
        patches.clone(),
        "west { type timeVaryingMappedFixedValue; offset (0 0 0); setAverage off; }",
    );
    assert_eq!(m.add, [("north".to_string(), Source::None(Why::OwnData))]);
    let m = plan(
        RegionKind::Fluid,
        "U",
        vec![patch("top", Some(Role::Top)), patch("top2", Some(Role::Top))],
        "top { type timeVaryingMappedFixedValue; }",
    );
    assert_eq!(m.add, [("top2".to_string(), Source::None(Why::OwnData))]);
    // A file named after the patch, data lists: the same.
    let m = plan(
        RegionKind::Fluid,
        "T",
        patches.clone(),
        "west { type uniformFixedValue; uniformValue tableFile; uniformValueCoeffs { file \"$FOAM_CASE/constant/west.dat\"; } }",
    );
    assert_eq!(m.add, [("north".to_string(), Source::None(Why::OwnData))]);
    let mut doc = field("west { type fixedValue; value nonuniform List<scalar> 2(1 2); }");
    // As the field reader holds it: the lists in place of placeholders.
    let text = doc.to_string().replace("nonuniform List<scalar> 2(1 2)", umcf_foam_field::PLACEHOLDER);
    doc = Document::parse(&text).unwrap();
    let m = missing("T", &region(RegionKind::Fluid, patches.clone()), &keys(&doc).unwrap(), &|_| None);
    assert_eq!(m.add, [("north".to_string(), Source::None(Why::OwnData))]);
    // A word holding the name isn't the name.
    let m = plan(
        RegionKind::Fluid,
        "T",
        patches,
        "west { type inletOutlet; inletValue uniform 285; westerly 1; value uniform 285; }",
    );
    assert_eq!(m.add, [("north".to_string(), Source::Patch("west".into()))]);
}

#[test]
fn a_patch_with_a_groups_entry_has_one_and_patterns_or_includes_leave_it() {
    let patches = vec![coupled("street"), coupled("roofs")];
    let doc = field("wall { type zeroGradient; }");
    // In the mesh, street a wall, roofs a plain patch: street has the group's entry.
    let mesh = |p: &str| match p {
        "street" => Some(Meshed { kind: "wall".into(), groups: vec!["wall".into()] }),
        _ => Some(Meshed { kind: "patch".into(), groups: Vec::new() }),
    };
    let m = missing("T", &region(RegionKind::Fluid, patches.clone()), &keys(&doc).unwrap(), &mesh);
    assert_eq!(m.add, [("roofs".to_string(), Source::Role)]);
    // Not meshed yet: a coupled patch will be a wall, so the group's entry is its.
    let m = missing("T", &region(RegionKind::Fluid, patches.clone()), &keys(&doc).unwrap(), &|_| None);
    assert_eq!(m.add, []);
    let m = plan(RegionKind::Fluid, "T", patches.clone(), "\"(street|roofs)\" { type zeroGradient; }");
    assert_eq!((m.add, m.maybe), (Vec::new(), vec!["street".to_string(), "roofs".to_string()]));
    let m = plan(RegionKind::Fluid, "T", patches.clone(), "#include \"common\"\nstreet { type zeroGradient; }");
    assert_eq!((m.add, m.maybe), (Vec::new(), vec!["roofs".to_string()]));
    let m = plan(RegionKind::Fluid, "T", patches.clone(), "$common;\nstreet { type zeroGradient; }");
    assert_eq!(m.maybe, ["roofs"]);
    // boundaryField from elsewhere altogether.
    let doc = Document::parse("boundaryField $common;\n").unwrap();
    let file = super::keys(&doc).unwrap();
    assert!(file.indirect);
    assert_eq!(missing("T", &region(RegionKind::Fluid, patches), &file, &|_| None).maybe.len(), 2);
    // Not a field.
    assert_eq!(super::keys(&Document::parse("x 1;\n").unwrap()), None);
}

#[test]
fn the_templates_are_the_reference_cases_entries() {
    use RegionKind::{Fluid, Solid, Vegetation};
    assert_eq!(template(Fluid, "U", Role::Side), Some("{ type slip; }"));
    assert_eq!(template(Fluid, "p", Role::Top), Some("{ type calculated; value $internalField; }"));
    assert_eq!(template(Fluid, "p_rgh", Role::Ground), Some("{ type fixedFluxPressure; value $internalField; }"));
    assert_eq!(template(Fluid, "T", Role::Ground), Some("{ type zeroGradient; }"));
    assert!(template(Fluid, "T", Role::Coupled).unwrap().contains("CFDHAMfluidTemperatureCoupledMixed"));
    assert_eq!(template(Fluid, "U", Role::Inlet), None);
    assert_eq!(template(Fluid, "LAD", Role::Side), None);
    assert_eq!(template(Solid, "Ts", Role::Interior), None);
    assert_eq!(template(Solid, "pc", Role::Interior), Some("{ type zeroGradient; }"));
    assert!(template(Solid, "Ts", Role::Coupled).unwrap().contains("qrNbr qr;"));
    assert_eq!(template(Vegetation, "T", Role::Sky), None);
    // Every template reads as a dictionary.
    for kind in [Fluid, Solid] {
        for f in ["U", "p", "p_rgh", "T", "w", "k", "epsilon", "nut", "alphat", "gcr", "Ts", "pc", "ws"] {
            for role in [
                Role::Inlet,
                Role::Outlet,
                Role::Side,
                Role::Top,
                Role::Ground,
                Role::Coupled,
                Role::Interior,
                Role::Bottom,
            ] {
                if let Some(t) = template(kind, f, role) {
                    let d = Document::parse(&format!("x {t}\n")).unwrap();
                    assert!(d.root.problems().is_empty(), "{t}");
                    assert!(d.get(&["x", "type"]).is_some(), "{t}");
                }
            }
        }
    }
}

#[test]
fn a_patchs_type_decides_what_it_may_take() {
    let mut sym = patch("south", Some(Role::Side));
    sym.kind = Some("symmetryPlane".into());
    let patches = vec![patch("north", Some(Role::Side)), sym, patch("front", Some(Role::Side))];
    // A constraint type takes its own; a slip of a plain patch isn't copied to it.
    let m = plan(RegionKind::Fluid, "U", patches.clone(), "north { type slip; }");
    assert_eq!(
        m.add,
        [
            ("south".to_string(), Source::Constraint("symmetryPlane".into())),
            ("front".to_string(), Source::Patch("north".into()))
        ]
    );
    // An empty patch takes none; a cyclic one is named.
    let mesh = |p: &str| {
        Some(Meshed { kind: if p == "north" { "empty".into() } else { "cyclic".into() }, groups: Vec::new() })
    };
    let m = missing("U", &region(RegionKind::Fluid, patches), &keys(&field("")).unwrap(), &mesh);
    assert_eq!(m.add[0], ("south".to_string(), Source::None(Why::Paired("cyclic".into()))));
    assert_eq!(m.add.len(), 2);
    // A wall isn't given a plain patch's entry (nor the other way round): its role's instead.
    let mut wall_side = patch("wallside", Some(Role::Side));
    wall_side.kind = Some("wall".into());
    let m = plan(
        RegionKind::Fluid,
        "U",
        vec![patch("north", Some(Role::Side)), wall_side],
        "north { type fixedValue; value uniform (0 0 0); }",
    );
    assert_eq!(m.add, [("wallside".to_string(), Source::Role)]);
}

#[test]
fn a_nonuniform_field_or_a_name_that_isnt_plain_gets_none() {
    let doc = Document::parse("internalField nonuniform List<scalar> 2(1 2);\nboundaryField\n{\n}\n").unwrap();
    let file = keys(&doc).unwrap();
    assert!(file.nonuniform);
    let m = missing(
        "T",
        &region(RegionKind::Fluid, vec![patch("outlet", Some(Role::Outlet)), patch("side", Some(Role::Side))]),
        &file,
        &|_| None,
    );
    // The outlet's takes $internalField; the side's slip doesn't.
    assert_eq!(m.add, [("outlet".to_string(), Source::None(Why::Nonuniform)), ("side".to_string(), Source::Role)]);
    let m = plan(RegionKind::Fluid, "U", vec![patch("bad name", Some(Role::Side))], "");
    assert_eq!(m.add, [("bad name".to_string(), Source::None(Why::NotPlain))]);
    // A quoted type is read without its quotes.
    let m = plan(
        RegionKind::Fluid,
        "U",
        vec![patch("west", Some(Role::Inlet)), patch("north", Some(Role::Inlet))],
        "west { type \"timeVaryingMappedFixedValue\"; }",
    );
    assert_eq!(m.add, [("north".to_string(), Source::None(Why::OwnData))]);
}

#[test]
fn a_recycling_inlets_mapped_condition_isnt_copied_to_a_plain_inlet() {
    let mesh = |p: &str| match p {
        "west" => Some(Meshed { kind: "mappedPatch".into(), groups: Vec::new() }),
        _ => Some(Meshed { kind: "patch".into(), groups: Vec::new() }),
    };
    let patches = vec![patch("west", Some(Role::Inlet)), patch("east", Some(Role::Inlet))];
    let doc = field("west { type mapped; value uniform (1 0 0); }");
    let m = missing("U", &region(RegionKind::Fluid, patches), &keys(&doc).unwrap(), &mesh);
    assert_eq!(m.add, [("east".to_string(), Source::None(Why::NeedsMapped("mapped".into())))]);
    // One that may carry a map of its own is copied.
    for t in ["mappedValue", "mappedField"] {
        let patches = vec![patch("west", Some(Role::Inlet)), patch("east", Some(Role::Inlet))];
        let doc = field(&format!("west {{ type {t}; value uniform (1 0 0); }}"));
        let m = missing("U", &region(RegionKind::Fluid, patches), &keys(&doc).unwrap(), &mesh);
        assert_eq!(m.add, [("east".to_string(), Source::Patch("west".into()))], "{t}");
    }
    // The vegetation's leaf temperature, on a mappedInternal canopy patch, is copied.
    let mesh = |_: &str| Some(Meshed { kind: "mappedInternal".into(), groups: Vec::new() });
    let patches = vec![patch("canopy1", Some(Role::Canopy)), patch("canopy2", Some(Role::Canopy))];
    let doc = field("canopy1 { type mappedLeafTemperature; value uniform 300; }");
    let m = missing("T", &region(RegionKind::Vegetation, patches), &keys(&doc).unwrap(), &mesh);
    assert_eq!(m.add, [("canopy2".to_string(), Source::Patch("canopy1".into()))]);
}

#[test]
fn a_siblings_entry_taking_a_nonuniform_internal_field_isnt_copied() {
    let patches =
        || vec![patch("west", Some(Role::Side)), patch("yard", Some(Role::Side)), patch("north", Some(Role::Side))];
    let parse = |internal: &str, entries: &str| {
        Document::parse(&format!("internalField {internal};\nboundaryField\n{{\n{entries}\n}}\n")).unwrap()
    };
    let two = "nonuniform List<scalar> 2(1 2)";
    let west = "west { type fixedValue; value $internalField; }";
    // Passed over for a later one that doesn't take it; with none, noted.
    let doc = parse(two, &format!("{west}\nyard {{ type zeroGradient; }}"));
    let m = missing("T", &region(RegionKind::Fluid, patches()), &keys(&doc).unwrap(), &|_| None);
    assert_eq!(m.add, [("north".to_string(), Source::Patch("yard".into()))]);
    let doc = parse(two, west);
    let m = missing("T", &region(RegionKind::Fluid, patches()), &keys(&doc).unwrap(), &|_| None);
    assert_eq!(
        m.add,
        [("yard".to_string(), Source::None(Why::Nonuniform)), ("north".to_string(), Source::None(Why::Nonuniform))]
    );
    // A comment naming it doesn't count; a string does (the safe side).
    let doc = parse(two, "west { /* internalField isn't uniform */ type zeroGradient; // internalField\n }");
    let m = missing("T", &region(RegionKind::Fluid, patches()), &keys(&doc).unwrap(), &|_| None);
    assert_eq!(
        m.add,
        [("yard".to_string(), Source::Patch("west".into())), ("north".to_string(), Source::Patch("west".into()))]
    );
    assert_eq!(uncommented("a /* b */ c // d\ne \"/* f */\" g"), "a   c \ne \"/* f */\" g");
    assert_eq!(uncommented("a #{ /* // \" #} b /* c */"), "a #{ /* // \" #} b  ");
    // A comment marker in a verbatim block doesn't hide what follows it.
    let doc = parse(two, "west { type fixedValue; note #{ /* #}; value $internalField; }");
    let m = missing("T", &region(RegionKind::Fluid, patches()), &keys(&doc).unwrap(), &|_| None);
    assert_eq!(
        m.add,
        [("yard".to_string(), Source::None(Why::Nonuniform)), ("north".to_string(), Source::None(Why::Nonuniform))]
    );
    // An internalField only an include at the top could bring is taken as not uniform: no
    // `$internalField` template, a template without it still given.
    let doc = Document::parse("#include \"initialConditions\"\nboundaryField\n{\n}\n").unwrap();
    let file = keys(&doc).unwrap();
    assert!(file.nonuniform);
    let m = missing(
        "T",
        &region(RegionKind::Fluid, vec![patch("outlet", Some(Role::Outlet)), patch("side", Some(Role::Side))]),
        &file,
        &|_| None,
    );
    assert_eq!(m.add, [("outlet".to_string(), Source::None(Why::Nonuniform)), ("side".to_string(), Source::Role)]);
    // A uniform one is copied.
    let doc = parse("uniform 300", west);
    let m = missing("T", &region(RegionKind::Fluid, patches()), &keys(&doc).unwrap(), &|_| None);
    assert_eq!(
        m.add,
        [("yard".to_string(), Source::Patch("west".into())), ("north".to_string(), Source::Patch("west".into()))]
    );
}

#[test]
fn a_coupled_condition_needs_a_mapped_patch_and_a_wall_function_a_wall() {
    // Meshed as a plain wall, no partner: neither the role's coupled T nor a mappedWall's copy.
    let mesh = |p: &str| match p {
        "street" => Some(Meshed { kind: "mappedWall".into(), groups: vec!["wall".into()] }),
        _ => Some(Meshed { kind: "wall".into(), groups: vec!["wall".into()] }),
    };
    let patches = vec![patch("street", Some(Role::Coupled)), patch("roofs", Some(Role::Coupled))];
    let coupled_t = "compressible::CFDHAMfluidTemperatureCoupledMixed";
    let doc = field(&format!("street {{ type {coupled_t}; value uniform 300; }}"));
    let m = missing("T", &region(RegionKind::Fluid, patches.clone()), &keys(&doc).unwrap(), &mesh);
    assert_eq!(m.add, [("roofs".to_string(), Source::None(Why::NeedsMapped(coupled_t.into())))]);
    let m = missing("T", &region(RegionKind::Fluid, vec![patches[1].clone()]), &keys(&field("")).unwrap(), &mesh);
    assert_eq!(m.add, [("roofs".to_string(), Source::None(Why::NeedsMapped(coupled_t.into())))]);
    // Mapped, or with a partner: given.
    let m = missing("T", &region(RegionKind::Fluid, vec![coupled("roofs")]), &keys(&field("")).unwrap(), &mesh);
    assert_eq!(m.add, [("roofs".to_string(), Source::Role)]);
    // A ground meshed as a plain patch takes no wall function, the rest of its role's yes.
    let mesh = |_: &str| Some(Meshed { kind: "patch".into(), groups: Vec::new() });
    let ground = region(RegionKind::Fluid, vec![patch("ground", Some(Role::Ground))]);
    let m = missing("nut", &ground, &keys(&field("")).unwrap(), &mesh);
    assert_eq!(m.add, [("ground".to_string(), Source::None(Why::NotWall("nutkWallFunction".into())))]);
    let m = missing("U", &ground, &keys(&field("")).unwrap(), &mesh);
    assert_eq!(m.add, [("ground".to_string(), Source::Role)]);
    // A partner makes it mapped only where the region's steps run changeDictionary.
    let mut unmapped = region(RegionKind::Fluid, vec![coupled("roofs")]);
    unmapped.steps.clear();
    let m = missing("T", &unmapped, &keys(&field("")).unwrap(), &mesh);
    assert_eq!(m.add, [("roofs".to_string(), Source::None(Why::NeedsMapped(coupled_t.into())))]);
    // A sibling whose entry doesn't fit is passed over for a later one that does.
    let mesh = |p: &str| match p {
        "street" => Some(Meshed { kind: "mappedWall".into(), groups: vec!["wall".into()] }),
        _ => Some(Meshed { kind: "wall".into(), groups: vec!["wall".into()] }),
    };
    let patches = vec![
        patch("street", Some(Role::Coupled)),
        patch("yard", Some(Role::Coupled)),
        patch("roofs", Some(Role::Coupled)),
    ];
    let doc = field(&format!("street {{ type {coupled_t}; value uniform 300; }}\nyard {{ type zeroGradient; }}"));
    let m = missing("T", &region(RegionKind::Fluid, patches), &keys(&doc).unwrap(), &mesh);
    assert_eq!(m.add, [("roofs".to_string(), Source::Patch("yard".into()))]);
    // OpenFOAM-8's and -12's coupled temperatures need one too: not copied to a plain wall, copied
    // to a mapped one.
    for t in [
        "compressible::turbulentTemperatureCoupledBaffleMixed",
        "compressible::turbulentTemperatureRadCoupledMixed",
        "coupledTemperature",
        "mapped",
        "mappedFlowRate",
    ] {
        let patches = vec![patch("street", Some(Role::Coupled)), patch("roofs", Some(Role::Coupled))];
        let doc = field(&format!("street {{ type {t}; value uniform 300; }}"));
        let m = missing("T", &region(RegionKind::Fluid, patches), &keys(&doc).unwrap(), &mesh);
        assert_eq!(m.add, [("roofs".to_string(), Source::None(Why::NeedsMapped(t.into())))], "{t}");
        let mapped = |_: &str| Some(Meshed { kind: "mappedWall".into(), groups: vec!["wall".into()] });
        let patches = vec![patch("street", Some(Role::Coupled)), patch("roofs", Some(Role::Coupled))];
        let m = missing("T", &region(RegionKind::Fluid, patches), &keys(&doc).unwrap(), &mapped);
        assert_eq!(m.add, [("roofs".to_string(), Source::Patch("street".into()))], "{t}");
    }
}

#[test]
fn an_inlets_p_a_dotted_name_an_include_and_an_aliased_internal_field() {
    // p is calculated on an inlet too.
    let m = plan(RegionKind::Fluid, "p", vec![patch("west", Some(Role::Inlet))], "");
    assert_eq!(m.add, [("west".to_string(), Source::Role)]);
    // A dotted patch's own file isn't copied; another name that starts like it is.
    let patches = vec![patch("west.side", Some(Role::Inlet)), patch("north", Some(Role::Inlet))];
    let own = "west.side { type uniformFixedValue; uniformValueCoeffs { file \"constant/west.side.dat\"; } }";
    let m = plan(RegionKind::Fluid, "T", patches.clone(), own);
    assert_eq!(m.add, [("north".to_string(), Source::None(Why::OwnData))]);
    let other = "west.side { type uniformFixedValue; uniformValueCoeffs { file \"constant/west.sides.dat\"; } }";
    let m = plan(RegionKind::Fluid, "T", patches, other);
    assert_eq!(m.add, [("north".to_string(), Source::Patch("west.side".into()))]);
    // boundaryField from an #include: a field whose patches are left, named.
    let doc = Document::parse("internalField uniform 0;\n#include \"bcs\"\n").unwrap();
    assert!(keys(&doc).unwrap().indirect);
    assert_eq!(keys(&Document::parse("#include \"x\"\ntable 1;\n").unwrap()), None);
    // Both from an #include, the header naming a field class: left, named.
    let header = "FoamFile { version 2.0; format ascii; class volScalarField; object T; }\n#include \"all\"\n";
    assert!(keys(&Document::parse(header).unwrap()).unwrap().indirect);
    let quoted = header.replace("volScalarField", "\"volScalarField\"");
    assert!(keys(&Document::parse(&quoted).unwrap()).unwrap().indirect);
    let g = header.replace("volScalarField", "uniformDimensionedVectorField");
    assert_eq!(keys(&Document::parse(&g).unwrap()), None);
    // A name found at each part's start, overlaps too, and never inside a part.
    let text = |t: &str| Copy { kind: None, text: t.into() };
    assert!(!copyable(&text("file \"yx.x.x\";"), "x.x"));
    assert!(!copyable(&text("file x.x;"), "x.x"));
    assert!(copyable(&text("file yx.x;"), "x.x"));
    assert!(copyable(&text("file x.xy;"), "x.x"));
    assert!(!copyable(&text("file \"a:b.dat\";"), "a:b"));
    // A sibling given two entries (merged by OpenFOAM) isn't copied.
    let patches = vec![patch("west", Some(Role::Side)), patch("east", Some(Role::Side))];
    let m = plan(RegionKind::Fluid, "T", patches, "west { type zeroGradient; }\nwest { value uniform 1; }");
    assert_eq!(m.add, [("east".to_string(), Source::None(Why::OwnData))]);
    // Nor one whose type isn't its own (from a macro).
    let patches = vec![patch("west", Some(Role::Side)), patch("east", Some(Role::Side))];
    let m = plan(RegionKind::Fluid, "T", patches, "west { $sideDefaults; }");
    assert_eq!(m.add, [("east".to_string(), Source::None(Why::OwnData))]);
    let patches = vec![patch("west", Some(Role::Side)), patch("east", Some(Role::Side))];
    let m = plan(RegionKind::Fluid, "T", patches, "west { type $sideT; }");
    assert_eq!(m.add, [("east".to_string(), Source::None(Why::OwnData))]);
    // An aliased internalField: what it names; one not followed, as not uniform.
    let aliased = |internal: &str| {
        let doc = Document::parse(&format!("{internal}internalField $init;\nboundaryField\n{{\n}}\n")).unwrap();
        keys(&doc).unwrap().nonuniform
    };
    assert!(!aliased("init uniform 300;\n"));
    assert!(aliased("init nonuniform List<scalar> 2(1 2);\n"));
    assert!(aliased(""));
}
