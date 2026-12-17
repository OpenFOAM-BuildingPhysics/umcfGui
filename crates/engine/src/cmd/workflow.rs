//! `workflow.*`: the case's workflow description, `system/umcfWorkflow`.

use serde_json::{Value, json};
use umcf_model::RegionKind;
use umcf_model::description::{self, Description, PATH};
use umcf_model::description_edit::{EditReport, PatchEdit};
use umcf_model::settings::Settings;
use umcf_model::workflow::{MeshBuild, RegionStep, RootStep};

use crate::params::Params;
use crate::{CommandSpec, Error, Outcome, Session, needs_case};

pub(super) const SHOW: CommandSpec = CommandSpec {
    id: "workflow.show",
    label: "Workflow description",
    menu: "Case/Workflow description",
    shortcut: None,
    params: "scripts: true to also return the scripts workflow.scripts would write from it (scripts, version; scriptsError when none can be: no system/umcfWorkflow of the case's own, a description with problems, no version, a name unsafe in a script, a region split by a cell zone that no script can split: its zone not known, a region named as the zone or the parts, its topoSetDict missing, making no such zone or others too, or whose zones can't be told, the region copied not built before it; a region meshed from another's background that the script can't keep: that region not built before it by steps of its own starting with blockMesh, or a region named as the directory it is kept in), without writing them. Returns the case's workflow description: system/umcfWorkflow as read (source \"file\", with the problems in it), or, when the case has none, as workflow.import would write it from the scripts and meshes (source \"scripts\", with what the import couldn't tell; \"unreadable\" when the file is there but isn't a dictionary, \"disk\" when it is on disk but not in the open case: written or undone since it was opened). Each region: kind (fluid, solid, vegetation), mesh (\"blocks\", the steps that build it in constant/polyMesh ({\"step\": \"blockMesh\" or \"snappyHexMesh\", \"dict\": its dictionary}, {\"step\": \"createPatch\"}, or first {\"step\": \"background\", \"of\": the region whose background mesh it starts from}), or for a region split from another region's mesh by a cell zone {\"from\": \"split\", \"of\": the region copied, \"zone\": the cell zone taken out or null, \"dict\": the topoSetDict that makes it}), blocks (its grid of blocks as mesh.block takes it, null when the description has none), box (the box its blocks are made from, as mesh.box takes it, or null), snappy (its surfaces, boxes and inside point as mesh.snappy takes them, or null), steps, patches with their role (inlet, outlet, side, top, ground, coupled, canopy, interior, bottom, sky), partner, from (the sources createPatch makes it of, as the description has them, a quoted one with its quotes; empty: not made by createPatch) and type (its own type, over the one its role gives; null: none, the role's), a solid's materials (name: its cell zone; model: its buildingMaterialModel), and zones: the cell zones its steps (topoSet, OpenFOAM-8's setSet) or a split from it make, in order, with the cells workflow.zone takes (its zone given as name: {name, min, max}: a box; {name, surface, outside}: a closed surface in constant/triSurface and the points outside it).",
    enabled: needs_case,
    run: show,
    journal: false,
    undoable: false,
    reads_only: true,
};

fn show(s: &mut Session, p: &Value) -> Result<Outcome, Error> {
    let p = Params::new(SHOW.id, p, &["scripts"])?;
    let with_scripts = p.bool("scripts")?.unwrap_or(false);
    let (case, fs) = s.case().zip(s.fs()).ok_or_else(|| Error::Failed("no case is open".to_string()))?;
    let elsewhere = if case.description().is_none() { on_disk(case, fs) } else { OnDisk::None };
    let (d, source, problems, notes) = match case.description() {
        Some((d, problems)) => (d, "file", problems, Vec::new()),
        None => {
            let (d, notes) = Description::import(case);
            let source = match elsewhere {
                OnDisk::None => "scripts",
                OnDisk::Unreadable => "unreadable",
                OnDisk::NotOpen => "disk",
            };
            (d, source, Vec::new(), notes)
        }
    };
    let message = match source {
        "file" => format!("{PATH}: {}, {}", count(d.regions.len(), "region"), count(problems.len(), "problem")),
        "unreadable" => format!(
            "{PATH} is there but doesn't load (not a dictionary, a directory, or over the case's dictionary size limit): as the scripts and meshes have it, {}",
            count(d.regions.len(), "region")
        ),
        "disk" => format!(
            "{PATH} is on disk but not in the open case (written or undone since the case was opened; edit.redo or opening the case again brings it in): as the scripts and meshes have it, {}",
            count(d.regions.len(), "region")
        ),
        _ => format!(
            "no {PATH}: as the scripts and meshes have it, {}, {}",
            count(d.regions.len(), "region"),
            count(notes.len(), "note")
        ),
    };
    let mut data = json!({
        "file": PATH,
        "source": source,
        "description": to_json(&d),
        "problems": problems.iter().map(|p| json!({ "at": p.at, "message": p.message })).collect::<Vec<_>>(),
        "notes": notes,
    });
    if with_scripts && let Some(o) = data.as_object_mut() {
        // The scripts workflow.scripts would write from this description; nothing is written.
        match d.version.or(case.layout.version) {
            // Not a description of the case's own: workflow.scripts writes none until there is.
            _ if source != "file" => {
                o.insert(
                    "scriptsError".into(),
                    json!(match source {
                        "unreadable" => format!("{PATH} is there but doesn't load: workflow.scripts writes none until it is mended"),
                        "disk" => format!("{PATH} is on disk but not in the open case: workflow.scripts writes none until edit.redo or opening the case again brings it in"),
                        _ => format!("the case has no {PATH}: workflow.scripts writes none until workflow.import writes one"),
                    }),
                );
            }
            _ if !problems.is_empty() => {
                o.insert(
                    "scriptsError".into(),
                    json!("the description has problems: workflow.scripts writes none from it until they are mended"),
                );
            }
            None => {
                o.insert(
                    "scriptsError".into(),
                    json!("no OpenFOAM version: the description names none, and the case's can't be told"),
                );
            }
            // What on disk keeps a split from being written, then the scripts.
            Some(v) => match super::mesh_split::conflicts(&d, fs) {
                Some(why) => {
                    o.insert("scriptsError".into(), json!(why));
                }
                None => match d.scripts(case, v) {
                    Ok(written) => {
                        o.insert("version".into(), json!(v.to_string()));
                        let texts: Vec<Value> = written.iter().map(|(n, t)| json!({ "file": n, "text": t })).collect();
                        o.insert("scripts".into(), Value::Array(texts));
                    }
                    Err(e) => {
                        o.insert("scriptsError".into(), json!(e.to_string()));
                    }
                },
            },
        }
    }
    Ok(Outcome::new(message, data))
}

pub(super) const IMPORT: CommandSpec = CommandSpec {
    id: "workflow.import",
    label: "Write workflow description",
    menu: "Case/Write workflow description",
    shortcut: None,
    params: "replace: true to write over the case's system/umcfWorkflow (its comments and hand edits are not kept). Writes the workflow description from the case: its scripts (Allprepare, Allrun) read into the workflow, the region kinds, each patch's role and partner as its mesh and velocity condition tell, each solid's materials as its constant/<region>/transportProperties lists them (buildingMaterials), and the components the case's files switch on (a fluid's grassProperties whose grassModel isn't none and grass isn't off, a limitTemperature entry in the file a fluid's limit is read from (OpenFOAM-12: system/fvConstraints, else system/fvOptions, else constant/fvOptions; OpenFOAM-8: constant/fvOptions, else system/fvOptions), blending on in controlDict), and the settings its files have (deltaT, endTime, writeInterval, the fluids' RAS model, the temperature limit's bounds, blendingCoeffs: a macro, or fluids that differ, noted and left out), each region's grid of blocks read from the blockMeshDict its mesh reads, when that is one (all its blocks one cell each of a grid of stations along x, y and z, each span's cells and grading the same in every block; a dictionary that isn't one, with curved edges, a block over several cells, a scale, an #include or a $macro, is left out with a note; each patch whose type there isn't the one its role (or no role: patch) gives kept in the blocks' types; a region without a mesh given the patches its blocks name, without a role; the dictionary isn't written: mesh.block writes it from the blocks), each region's snappy entry read from the snappyHexMeshDict its snappyHexMesh step reads (its STL surfaces that cut or refine by distance, with the solids of the <surface>_<solid> patches each made in the mesh, boxes refining the cells inside, feature levels, layers, the inside point, the expansion ratio and the first layer's thickness; the inside point as the case's version takes it (OpenFOAM-12: insidePoints of one point, insidePoint, locationInMesh; OpenFOAM-8: locationInMesh); what the entry can't hold noted and left out: other geometry, a surface or box it would refuse (the others kept), a scaled surface, a surface making a faceZone or cellZone (its refinement alone kept), layer sizes other than the entry's, an expansion below 1, a patch type other than its role's (each <surface>_<solid> patch against its own), patchInfo beyond its type (inGroups), singleRegionName false, an expansionRatio that isn't a number, a name given to more than one surface or box, layers given to a surface by a <surface>_<solid> patch's name, levels per solid, surfaces and layers named by a pattern, a patch's own layer settings, outside points, an #include or $macro not followed, macros; several inside points give no entry; the dictionary isn't written: mesh.snappy with replace writes it from the entry), and the material library from the solids' materials (each model's first material whose coefficients are numbers or dictionaries of them; a model whose materials differ noted once, a material with a macro or directive among its coefficients noted and left out). What it couldn't tell (a patch without a role, a region the scripts don't mesh, a step that doesn't fit, a material or its model given by a macro, a material listed more than once) is listed in notes. case.save writes it. A system/umcfWorkflow that is a symbolic link is not written over. Also reads, from the createPatchDict each region's createPatch reads (its own when its steps run createPatch, else system/createPatchDict when its mesh does), the patches made of others (constructFrom patches) into their from, as written (a quoted source a pattern), and their type where the role wouldn't give it; a name given twice is made of both items' sources (noted when it comes again after another patch: any two may take the same faces, through a shared source, a pattern or a patch group); the patches made keep the dictionary's order among the region's patches; an item made of a face set, part of which a macro or directive gives, with a patchInfo that isn't a plain type's dictionary, other keys, a key given twice, or sources with a quote, backslash, brace or space inside or a pattern that may not compile is noted and left out (20 notes a dictionary for each region reading it, then a count). And each region's cell zones (zones), from the file its steps read (its topoSetDict, or OpenFOAM-8's setSet batch, read as setSet reads it), or, for a region whose steps make none, from the topoSetDict a region split from it reads: each a cellSet of boxToCell or of surfaceToCell (with the options umcfGui writes) and its cellZoneSet; a file the zones can't say whole (another action, source or option, a zone made twice, a macro or directive) is noted, and its region gets none from it.",
    enabled: needs_case,
    run: import,
    journal: true,
    undoable: true,
    reads_only: false,
};

fn import(s: &mut Session, p: &Value) -> Result<Outcome, Error> {
    let p = Params::new(IMPORT.id, p, &["replace"])?;
    let replace = p.bool("replace")?.unwrap_or(false);
    let o = s.opened_mut()?;
    let elsewhere = if o.case.description().is_none() { on_disk(&o.case, o.fs.as_ref()) } else { OnDisk::None };
    let had = o.case.description().is_some();
    let (d, notes) = Description::import(&o.case);
    if d.regions.is_empty() {
        return Err(Error::Failed(format!("{}: the case has no regions to describe", IMPORT.id)));
    }
    o.case.put_description(o.fs.as_ref(), &d.write(), replace).map_err(|e| match e {
        umcf_model::Error::Exists(_) => {
            Error::Failed(format!("{PATH} is there already: pass \"replace\": true to write over it"))
        }
        umcf_model::Error::IsDict(_) => Error::Failed(format!(
            "{PATH} is a link to another of the case's dictionaries: it isn't written over"
        )),
        umcf_model::Error::IsLink(_) => {
            Error::Failed(format!("{PATH} is a symbolic link (to a field, another file or nothing): it isn't written over"))
        }
        umcf_model::Error::NotLoaded { .. } => match elsewhere {
            OnDisk::NotOpen => Error::Failed(format!(
                "{PATH} is on disk but not in the open case (written or undone since the case was opened): edit.redo or open the case again first"
            )),
            _ => Error::Failed(format!(
                "{PATH} is there but doesn't load (not a dictionary, a directory, or over the case's dictionary size limit): mend or remove it first (it isn't written over)"
            )),
        },
        e => e.into(),
    })?;
    // Written over, the old file's comments and what the case doesn't tell are gone.
    let over = if had {
        " (over the one there: its comments and hand edits are gone; edit.undo brings them back)"
    } else {
        ""
    };
    let message = format!(
        "{PATH}: written from the case{over}, {}, {}",
        count(d.regions.len(), "region"),
        count(notes.len(), "note")
    );
    Ok(Outcome::new(message, json!({ "file": PATH, "description": to_json(&d), "notes": notes })))
}

pub(super) const REGION: CommandSpec = CommandSpec {
    id: "workflow.region",
    label: "Describe a region",
    menu: "Case/Workflow/Describe a region",
    shortcut: None,
    params: "region: its name; kind: fluid, solid or vegetation (adds the region to system/umcfWorkflow, or gives it that kind; a solid with materials stays one), or remove: true (takes it out; what still names it, coupled patches, regions meshed from its background (<region>/mesh (background)) and the radiation, is listed). Edits the description only, entry by entry: its comments and layout stay. The case's own files follow once they are written from it. A name is one plain OpenFOAM word. workflow.import writes a description first when the case has none.",
    enabled: needs_case,
    run: region,
    journal: true,
    undoable: true,
    reads_only: false,
};

/// `workflow.region`: adds a region, gives it a kind, or takes it out.
fn region(s: &mut Session, p: &Value) -> Result<Outcome, Error> {
    let p = Params::new(REGION.id, p, &["region", "kind", "remove"])?;
    let region = p.required_str("region")?;
    let kind = p.str("kind")?;
    let remove = p.bool("remove")?.unwrap_or(false);
    let o = s.opened_mut()?;
    let (report, message) = match (kind, remove) {
        (Some(_), true) | (None, false) => {
            return Err(Error::Params(format!("{}: give kind (fluid, solid, vegetation) or remove: true", REGION.id)));
        }
        (None, true) => {
            let r = o.case.undescribe_region(region)?;
            let also = if r.dangling.is_empty() {
                String::new()
            } else {
                format!("; still naming it: {}", r.dangling.join(", "))
            };
            (r, format!("{PATH}: region {region} taken out{also}"))
        }
        (Some(k), false) => {
            let kind = match k {
                "fluid" => RegionKind::Fluid,
                "solid" => RegionKind::Solid,
                "vegetation" => RegionKind::Vegetation,
                _ => return Err(Error::Params(format!("{}: kind is fluid, solid or vegetation", REGION.id))),
            };
            let r = o.case.describe_region(region, kind)?;
            let done = if r.added { "added" } else { "now" };
            (r, format!("{PATH}: region {region} {done}, {k}"))
        }
    };
    edited(s, message, &report)
}

/// The most patches a patch is made of (from), as workflow.patch takes them.
const MAX_FROM: usize = 64;

pub(super) const PATCH: CommandSpec = CommandSpec {
    id: "workflow.patch",
    label: "Describe a patch",
    menu: "Case/Workflow/Describe a patch",
    shortcut: None,
    params: "region, patch: the region of system/umcfWorkflow and its patch (a patch the region doesn't list is added); role: inlet, outlet, side, top, ground, coupled, canopy, interior, bottom or sky (null takes it away); partner: {\"region\", \"patch\"} it is coupled to (null takes it away); from: the patches createPatch makes it of, a list of names and patterns as createPatch reads them (a name that isn't a plain word is quoted for it, a pattern: \"region1_to_.*\"; one given quoted stays so, \"\\\"region.1\\\"\" a regular expression; none with a quote, backslash, brace or space inside, nor a pattern that may not compile (an unclosed bracket or group, a bracket inside a bracket other than a POSIX class such as [:digit:], a repeat with nothing before it, a group starting (? other than a leading (?i), OpenFOAM's case ignored; at most 64; null takes them away), which workflow.dictionaries writes into the createPatchDict its mesh or steps read; type: the type createPatch makes it of, over the one its role gives (wall for a plain wall without a partner; read only with from, refused without; null takes it away; not a mapped type, which changeDictionary gives from the role and partner); viewFactors: {\"nFacesInCoarsestLevel\": a whole number from 1, \"featureAngle\": degrees (0 when left out)}, how faceAgglomerate coarsens a patch of the radiation region, which workflow.dictionaries writes into its viewFactorsDict (refused for another region's patch, and over one that holds what setting it would lose, another key, a key given twice, a macro or a directive; one laid out by hand keeps its comments; null takes the whole entry away; null takes it away, its role's then); name: a new name for the patch (refused while another patch of the region is made of it, from; the partners that named it follow, and the region's blocks: sides, single faces, patches without faces, types; refused while the region's blocks entry doesn't read whole, or when the blocks name a patch of the new name, or to or from defaultFaces while the region has blocks: the faces left to blockMesh). At least one of them. Edits the description only, entry by entry: its comments and layout stay. The case's own files (the mesh, fields, dictionaries) follow once they are written from it; patch.set renames a patch in the case.",
    enabled: needs_case,
    run: patch,
    journal: true,
    undoable: true,
    reads_only: false,
};

/// `workflow.patch`: a patch's role, partner and name.
fn patch(s: &mut Session, p: &Value) -> Result<Outcome, Error> {
    let p = Params::new(PATCH.id, p, &["region", "patch", "role", "partner", "from", "type", "name", "viewFactors"])?;
    let region = p.required_str("region")?;
    let patch = p.required_str("patch")?;
    let mut edit = PatchEdit::default();
    match p.value("role") {
        None => {}
        Some(Value::Null) => edit.role = Some(None),
        Some(Value::String(r)) => match description::Role::parse(r) {
            Some(role) => edit.role = Some(Some(role)),
            None => {
                let names: Vec<&str> = description::Role::ALL.iter().map(|r| r.name()).collect();
                return Err(Error::Params(format!("{}: role is one of {}, or null", PATCH.id, names.join(", "))));
            }
        },
        Some(_) => return Err(Error::Params(format!("{}: role is a name, or null", PATCH.id))),
    }
    match p.value("partner") {
        None => {}
        Some(Value::Null) => edit.partner = Some(None),
        Some(v) => {
            let field = |k: &str| v.get(k).and_then(Value::as_str);
            match (field("region"), field("patch"), v.as_object().map(serde_json::Map::len)) {
                (Some(r), Some(q), Some(2)) => edit.partner = Some(Some((r.to_string(), q.to_string()))),
                _ => {
                    return Err(Error::Params(format!(
                        "{}: partner is {{\"region\": …, \"patch\": …}}, or null",
                        PATCH.id
                    )));
                }
            }
        }
    }
    match p.value("from") {
        None => {}
        Some(Value::Null) => edit.from = Some(Vec::new()),
        Some(Value::Array(items)) if items.len() > MAX_FROM => {
            return Err(Error::Params(format!("{}: from names more than {MAX_FROM} patches", PATCH.id)));
        }
        Some(Value::Array(items)) if !items.is_empty() => {
            let names: Option<Vec<String>> = items.iter().map(|v| v.as_str().map(str::to_string)).collect();
            match names {
                Some(names) => edit.from = Some(names),
                None => return Err(Error::Params(format!("{}: from is a list of patch names, or null", PATCH.id))),
            }
        }
        Some(_) => return Err(Error::Params(format!("{}: from is a list of patch names, or null", PATCH.id))),
    }
    match p.value("type") {
        None => {}
        Some(Value::Null) => edit.kind = Some(None),
        Some(Value::String(t)) => edit.kind = Some(Some(t.clone())),
        Some(_) => return Err(Error::Params(format!("{}: type is a patch type, or null", PATCH.id))),
    }
    match p.value("viewFactors") {
        None => {}
        Some(Value::Null) => edit.view_factors = Some(None),
        Some(v) => {
            let is = || {
                Error::Params(format!(
                    "{}: viewFactors is {{\"nFacesInCoarsestLevel\": a whole number, \"featureAngle\": degrees (default 0)}}, or null",
                    PATCH.id
                ))
            };
            let obj = v.as_object().ok_or_else(is)?;
            if obj.keys().any(|k| k != "nFacesInCoarsestLevel" && k != "featureAngle") {
                return Err(is());
            }
            let faces = obj.get("nFacesInCoarsestLevel").and_then(Value::as_u64).ok_or_else(is)?;
            let feature_angle = match obj.get("featureAngle") {
                None => 0.0,
                Some(a) => a.as_f64().ok_or_else(is)?,
            };
            edit.view_factors = Some(Some(umcf_model::view_factors::Agglomeration { faces, feature_angle }));
        }
    }
    edit.rename = p.str("name")?.map(str::to_string);
    let o = s.opened_mut()?;
    let r = o.case.describe_patch(region, patch, &edit)?;
    let shown = edit.rename.as_deref().unwrap_or(patch);
    let mut message = format!("{PATH}: patch {shown} of region {region} {}", if r.added { "added" } else { "changed" });
    if let Some(to) = &edit.rename {
        message = format!("{PATH}: patch {patch} of region {region} is now {to}");
        if !r.followed.is_empty() {
            message.push_str(&format!("; partners that followed: {}", r.followed.join(", ")));
        }
    }
    edited(s, message, &r)
}

pub(super) const MATERIAL: CommandSpec = CommandSpec {
    id: "workflow.material",
    label: "Describe a material",
    menu: "Case/Workflow/Describe a material",
    shortcut: None,
    params: "region: a solid region of system/umcfWorkflow; material: its name, the cell zone built of it (added when the region doesn't list it); model: its buildingMaterialModel (null takes it away), or remove: true (takes the material out). Edits the description only, entry by entry: its comments and layout stay; the region's transportProperties follows once it is written from it.",
    enabled: needs_case,
    run: material,
    journal: true,
    undoable: true,
    reads_only: false,
};

/// `workflow.material`: a solid's material and its model, or taking it out.
fn material(s: &mut Session, p: &Value) -> Result<Outcome, Error> {
    let p = Params::new(MATERIAL.id, p, &["region", "material", "model", "remove"])?;
    let region = p.required_str("region")?;
    let material = p.required_str("material")?;
    let remove = p.bool("remove")?.unwrap_or(false);
    let model = match p.value("model") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(m)) => Some(Some(m.as_str())),
        Some(_) => return Err(Error::Params(format!("{}: model is a name, or null", MATERIAL.id))),
    };
    if remove && model.is_some() {
        return Err(Error::Params(format!("{}: give model or remove: true, not both", MATERIAL.id)));
    }
    let o = s.opened_mut()?;
    let (r, message) = if remove {
        (
            o.case.undescribe_material(region, material)?,
            format!("{PATH}: material {material} of region {region} taken out"),
        )
    } else {
        let r = o.case.describe_material(region, material, model)?;
        let done = if r.added { "added" } else { "changed" };
        (r, format!("{PATH}: material {material} of region {region} {done}"))
    };
    edited(s, message, &r)
}

pub(super) const ZONE: CommandSpec = CommandSpec {
    id: "workflow.zone",
    label: "Describe a cell zone",
    menu: "Case/Workflow/Describe a cell zone",
    shortcut: None,
    params: "region: a region of system/umcfWorkflow; zone: the cell zone's name (a plain OpenFOAM word; added last when the region doesn't list it: the zones are made in their order). Its cells, one of: min and max, the corners of a box ([x, y, z] each, min not above max on any axis): the cells whose centres are in it (boxToCell); or surface, a closed surface's file in constant/triSurface (buildings.stl; .stl, .stlb, .stl.gz or .stlb.gz, without spaces, quotes or ; { } ( ) $ #), and outside, the points on the side of it that isn't the zone's ([[x, y, z], …], at least one; one may be given as [x, y, z]): the cells inside it and those it cuts (surfaceToCell, includeCut true, includeInside true, includeOutside false, nearDistance -1, curvature -100). A zone described already keeps what isn't given of the same kind (a box's other corner, a surface's file or its outside points); a box and a surface together are refused, unless one of them is the zone as described, which the other then replaces; a key given null isn't given. Or remove: true, which takes the zone out (a region split from the region by it is listed). The zone's entry is written whole, on one line (a comment inside it isn't kept; one holding another key than min, max, surface and outside, a key twice, or a macro, directive or keyless value, is refused). A solid's material zones (its materials' names) and the air's tree zone are such zones. Edits the description only: the region's topoSetDict (or OpenFOAM-8 setSet batch) and the one a split from it reads follow once workflow.dictionaries writes them.",
    enabled: needs_case,
    run: zone,
    journal: true,
    undoable: true,
    reads_only: false,
};

/// A point given to `workflow.zone`: `[x, y, z]`.
fn zone_point(v: &Value, what: &str) -> Result<[f64; 3], Error> {
    let shape = || Error::Params(format!("{}: {what} is a point, [x, y, z]", ZONE.id));
    let a = v.as_array().filter(|a| a.len() == 3).ok_or_else(shape)?;
    let mut out = [0.0; 3];
    for (slot, x) in out.iter_mut().zip(a) {
        *slot = x.as_f64().ok_or_else(shape)?;
    }
    Ok(out)
}

/// The outside points given to `workflow.zone`: `[[x, y, z], …]`, or one as `[x, y, z]`.
fn zone_outside(v: &Value) -> Result<Vec<[f64; 3]>, Error> {
    use umcf_model::topo_set::MAX_ZONES;
    let items = v
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or_else(|| Error::Params(format!("{}: outside is a list of points, [[x, y, z], …]", ZONE.id)))?;
    if items.first().is_some_and(Value::is_number) {
        return Ok(vec![zone_point(v, "outside")?]);
    }
    if items.len() > MAX_ZONES {
        return Err(Error::Params(format!("{}: outside gives more than {MAX_ZONES} points", ZONE.id)));
    }
    items.iter().map(|x| zone_point(x, "each outside point")).collect()
}

/// `workflow.zone`: a region's cell zone, or taking it out.
fn zone(s: &mut Session, p: &Value) -> Result<Outcome, Error> {
    use umcf_model::topo_set::{CellZone, Cells};
    let p = Params::new(ZONE.id, p, &["region", "zone", "min", "max", "surface", "outside", "remove"])?;
    let region = p.required_str("region")?;
    let zone = p.required_str("zone")?;
    let remove = p.bool("remove")?.unwrap_or(false);
    // A cell's key given null (a client sending every key, the other kind's null): not given.
    let val = |k: &str| p.value(k).filter(|v| !v.is_null());
    let given: Vec<&str> = ["min", "max", "surface", "outside"].into_iter().filter(|k| val(k).is_some()).collect();
    let o = s.opened_mut()?;
    if remove {
        if !given.is_empty() {
            return Err(Error::Params(format!("{}: give the zone's cells or remove: true, not both", ZONE.id)));
        }
        let r = o.case.undescribe_zone(region, zone)?;
        let mut message = format!("{PATH}: zone {zone} of region {region} taken out");
        if !r.dangling.is_empty() {
            message.push_str(&format!("; split by it still: {}", r.dangling.join(", ")));
        }
        return edited(s, message, &r);
    }
    // What isn't given of a zone described already is kept: the box's other corner, the
    // surface's outside points or its file.
    let old = o.case.description().and_then(|(d, _)| {
        d.region(region).and_then(|r| r.zones.iter().find(|z| z.name == zone)).map(|z| z.cells.clone())
    });
    let mut boxed = val("min").is_some() || val("max").is_some();
    let mut surfaced = val("surface").is_some() || val("outside").is_some();
    // Both given, one of them the zone as described (a card filled from it, the other typed):
    // the other replaces it.
    if boxed && surfaced {
        let point_is = |k: &str, now: &[f64; 3]| val(k).is_none_or(|v| zone_point(v, k).ok().as_ref() == Some(now));
        match &old {
            Some(Cells::Box { min, max }) if point_is("min", min) && point_is("max", max) => boxed = false,
            Some(Cells::Surface { file, outside })
                if val("surface").is_none_or(|v| v.as_str() == Some(file.as_str()))
                    && val("outside").is_none_or(|v| zone_outside(v).ok().as_ref() == Some(outside)) =>
            {
                surfaced = false;
            }
            _ => {}
        }
    }
    let missing = || {
        Error::Params(format!(
            "{}: give the zone's cells: min and max (a box), or surface and outside (a closed surface); or remove: true",
            ZONE.id
        ))
    };
    let cells = match (boxed, surfaced) {
        (true, true) => {
            return Err(Error::Params(format!(
                "{}: give a box (min, max) or a surface (surface, outside), not both",
                ZONE.id
            )));
        }
        (true, false) => {
            let (old_min, old_max) = match &old {
                Some(Cells::Box { min, max }) => (Some(*min), Some(*max)),
                _ => (None, None),
            };
            let min = match val("min") {
                Some(v) => zone_point(v, "min")?,
                None => old_min.ok_or_else(missing)?,
            };
            let max = match val("max") {
                Some(v) => zone_point(v, "max")?,
                None => old_max.ok_or_else(missing)?,
            };
            Cells::Box { min, max }
        }
        (false, true) => {
            let (old_file, old_outside) = match &old {
                Some(Cells::Surface { file, outside }) => (Some(file.clone()), Some(outside.clone())),
                _ => (None, None),
            };
            let file = match val("surface").map(|_| p.str("surface")).transpose()?.flatten() {
                Some(f) => f.to_string(),
                None => old_file.ok_or_else(missing)?,
            };
            let outside = match val("outside") {
                Some(v) => zone_outside(v)?,
                None => old_outside.ok_or_else(|| {
                    Error::Params(format!(
                        "{}: give the points outside the surface too (outside: [x, y, z], or [[x, y, z], …])",
                        ZONE.id
                    ))
                })?,
            };
            Cells::Surface { file, outside }
        }
        (false, false) => return Err(missing()),
    };
    let r = o.case.describe_zone(region, &CellZone { name: zone.to_string(), cells })?;
    let done = if r.added { "added" } else { "changed" };
    edited(s, format!("{PATH}: zone {zone} of region {region} {done}"), &r)
}

pub(super) const SETTINGS: CommandSpec = CommandSpec {
    id: "workflow.settings",
    label: "Choose settings",
    menu: "Case/Workflow/Choose settings",
    shortcut: None,
    params: "Any of: deltaT, endTime, writeInterval (numbers above 0; endTime may be 0); turbulence: the RAS model of the simulationType RAS fluids, one of OpenFOAM's for the case's version (kEpsilon, realizableKE, kOmegaSST, …) or the solver's (porousrealizableKE), or the one the case's fluids have already (a model of its own library); any name when the case's version isn't known; temperatureLimit: [min, max] in kelvin; blending: {\"dampingThickness\": 60, \"alphaCoeffU\": 0.3, \"alphaCoeffT\": 0.3}; materials: the material library, {\"HamstadConcrete\": {\"rho\": 1950, \"cap\": 850, \"lambda1\": 1.3, \"lambda2\": 0}, …} (each a material model of the solver for the version, its coefficients numbers or objects of numbers, at least those the solver reads of every material: rho, cap, lambda1, lambda2), what new materials of each model start from (case.new, region.add; the case's materials keep theirs). numerics: the solver numerics per region kind, {\"fluid\": {\"SIMPLE\": {\"nNonOrthogonalCorrectors\": 1}, \"relaxationFactors\": {\"equations\": {\"(h|e)\": 0.3}}}, \"solid\": …, \"vegetation\": …}: entries of system/<region>/fvSolution under solvers, SIMPLE, PIMPLE, PISO and relaxationFactors (three levels at most; numbers or plain words; field names or patterns as keys, brackets balanced; an entry given twice in the description's block refused), written into every region of that kind and new ones, only where each is an entry of the file (never over a dictionary nor through a value; never a field's dictionary the file's solvers hasn't, which is added by hand, nor a dictionary the file hasn't next to a directive or macro where it would go; a field's entry right under solvers is a dictionary; what isn't written is noted; values come back as strings, as written); read from a case as what all regions of a kind share, left out from a case of another OpenFOAM version (give those wanted here: a turbulence model taken from it may need its fluids' relaxation); with from, those given go over its entry by entry. from: another case's directory (relative to the open case's), its settings read from its files, read only, those given here put over them; the models its solids have must be the solver's for the open case's version. The others stay as they are. Each goes into the case's files where the case has it (controlDict; each fluid's momentumTransport RAS model; the min and max of each fluid's limitTemperature entries, in their limitTemperatureCoeffs when they have one; controlDict's blendingCoeffs), nothing else in them changing, and into the settings block of system/umcfWorkflow when the case has one. A temperature limit or blending coefficients in a case without that component are kept in the description only, with a note. A setting given twice in the description's block is refused. writeInterval counts in the case's writeControl unit. case.save writes it all.",
    enabled: needs_case,
    run: settings,
    journal: true,
    undoable: true,
    reads_only: false,
};

/// The settings given as command parameters (`deltaT`, …, `temperatureLimit`, `blending`),
/// checked as the description's `settings` block is.
pub(super) fn settings_params(id: &str, p: &Value) -> Result<Settings, Error> {
    let bad = |m: String| Error::Params(format!("{id}: {m}"));
    let Some(map) = p.as_object() else {
        return Err(bad("the settings are an object: {\"deltaT\": 3600, …}".into()));
    };
    let text_of = |v: &Value| -> Option<String> {
        match v {
            Value::Number(n) => Some(n.to_string()),
            Value::String(s) if !s.contains(['{', '}', '(', ')', ';', '"', '/', '$', '#']) && !s.trim().is_empty() => {
                Some(s.trim().to_string())
            }
            _ => None,
        }
    };
    let mut body = String::new();
    for (k, v) in map {
        if k == "from" {
            return Err(bad("from is workflow.settings' own: another case's settings aren't taken here".into()));
        }
        let value = match (k.as_str(), v) {
            ("numerics", Value::Object(kinds)) => {
                // { "fluid": { "relaxationFactors": { "fields": { "p_rgh": 0.3 } } } }: nested
                // objects down to numbers or plain words; keys may be patterns ("(h|e)").
                fn nest(
                    o: &serde_json::Map<String, Value>,
                    at: &str,
                    depth: usize,
                    text_of: &dyn Fn(&Value) -> Option<String>,
                ) -> Result<String, String> {
                    if depth > 5 {
                        return Err(format!("{at} is nested too deep"));
                    }
                    let mut b = String::from("{");
                    for (k, v) in o {
                        let plain = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.');
                        if !umcf_model::settings::numerics_key(k) {
                            return Err(format!("{at}/{k} is not a field's name or pattern"));
                        }
                        let key = if k.bytes().all(plain) { k.clone() } else { format!("\"{k}\"") };
                        match v {
                            Value::Object(inner) => b.push_str(&format!(
                                " {key} {}",
                                nest(inner, &format!("{at}/{k}"), depth + 1, text_of)?
                            )),
                            v => {
                                let t = text_of(v).ok_or_else(|| format!("{at}/{k} is a number or a plain word"))?;
                                b.push_str(&format!(" {key} {t};"));
                            }
                        }
                    }
                    b.push_str(" }");
                    Ok(b)
                }
                nest(kinds, "numerics", 0, &text_of).map_err(bad)?
            }
            ("materials", Value::Object(models)) => {
                // { "Soil": { "rho": 1150, "VanGenuchtenCoeffs": { "n": 2 } } }
                let word = |w: &str| !w.is_empty() && w.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
                let mut b = String::from("{");
                for (model, coeffs) in models {
                    let Value::Object(coeffs) = coeffs else {
                        return Err(bad(format!("materials/{model} is an object of coefficients")));
                    };
                    if !word(model) {
                        return Err(bad(format!("materials/{model} is not a material model's name")));
                    }
                    b.push_str(&format!(" {model} {{"));
                    for (ck, cv) in coeffs {
                        if !word(ck) {
                            return Err(bad(format!("materials/{model}/{ck} is not a coefficient's name")));
                        }
                        match cv {
                            Value::Object(inner) => {
                                b.push_str(&format!(" {ck} {{"));
                                for (ik, iv) in inner {
                                    let t = text_of(iv).filter(|_| word(ik));
                                    let t = t.ok_or_else(|| bad(format!("materials/{model}/{ck}/{ik} is a number")))?;
                                    b.push_str(&format!(" {ik} {t};"));
                                }
                                b.push_str(" }");
                            }
                            v => {
                                let t = text_of(v).ok_or_else(|| bad(format!("materials/{model}/{ck} is a number")))?;
                                b.push_str(&format!(" {ck} {t};"));
                            }
                        }
                    }
                    b.push_str(" }");
                }
                b.push_str(" }");
                b
            }
            ("temperatureLimit", Value::Array(a)) => {
                let t: Option<Vec<String>> = a.iter().map(text_of).collect();
                format!("( {} )", t.ok_or_else(|| bad("temperatureLimit is [min, max]".into()))?.join(" "))
            }
            ("blending", Value::Object(o)) => {
                let mut b = String::from("{");
                for (ck, cv) in o {
                    let t = text_of(cv).filter(|_| ck.bytes().all(|c| c.is_ascii_alphanumeric()));
                    let t = t.ok_or_else(|| bad(format!("blending/{ck} is a number")))?;
                    b.push_str(&format!(" {ck} {t};"));
                }
                b.push_str(" }");
                b
            }
            (_, v) => text_of(v).ok_or_else(|| bad(format!("{k} is a number or a name")))?,
        };
        if !k.bytes().all(|c| c.is_ascii_alphanumeric()) {
            return Err(bad(format!("{k} is not a setting")));
        }
        let end = if value.starts_with('{') { "" } else { ";" };
        body.push_str(&format!("{k} {value}{end}\n"));
    }
    let doc = umcf_foam_dict::Document::parse(&body).map_err(|e| bad(e.to_string()))?;
    let mut problems = Vec::new();
    let s = Settings::read(&doc.root, &mut |at: &str, m: String| {
        problems.push(format!("{} {m}", at.trim_start_matches("settings/")))
    });
    if !problems.is_empty() {
        return Err(bad(problems.join("; ")));
    }
    Ok(s)
}

/// `workflow.settings`: settings chosen, into the files and the description.
fn settings(s: &mut Session, p: &Value) -> Result<Outcome, Error> {
    // `from` is read here, the rest as any settings are.
    let mut given = p.clone();
    if let Some(o) = given.as_object_mut() {
        o.remove("from");
    }
    let mut chosen = settings_params(SETTINGS.id, &given)?;
    // Another case's settings, read only: those given here come first.
    let mut from_notes = Vec::new();
    if let Some(from) = p.get("from") {
        let Some(dir) = from.as_str().filter(|d| !d.trim().is_empty()) else {
            return Err(Error::Params(format!("{}: from is the path of a case", SETTINGS.id)));
        };
        // A relative path is the open case's neighbour: `../other` from the case's directory.
        let dir = match s.location() {
            Some(here) if std::path::Path::new(dir).is_relative() => {
                std::path::Path::new(here).join(dir).to_string_lossy().into_owned()
            }
            _ => dir.to_string(),
        };
        let dir = dir.as_str();
        let fs = umcf_core::DirFs::new(dir);
        let options = umcf_model::OpenOptions { field_bytes: 0, ..umcf_model::OpenOptions::default() };
        let other = umcf_model::Case::open_with(&fs, options)
            .map_err(|e| Error::Failed(format!("{}: from {dir}: {e}", SETTINGS.id)))?;
        let (mut theirs, mut notes) = Settings::from_case(&other);
        // Numerics are what differs from the configuration of the other case's version: the
        // paths of one version's fvSolution needn't be the other's.
        let here = s.opened_mut()?.case.layout.version;
        if !theirs.numerics.is_empty() && other.layout.version != here {
            notes.push(format!(
                "its numerics are left out: its OpenFOAM version isn't the open case's ({}): give those wanted with numerics (a turbulence model taken from it may need its fluids' relaxation: in the user guide's five-step street canyon runs, the Hong Kong project's realizableKE runs on OpenFOAM-12 with its relaxation, 0.3 for U, (h|e), k and epsilon; 0.5 for w; not with the 0.5 of the examples and a new case)",
                here.map_or("not known", |v| v.label())
            ));
            theirs.numerics.clear();
        }
        if theirs.is_empty() {
            return Err(Error::Failed(format!(
                "{}: from {dir}: the case has none of the settings to take{}",
                SETTINGS.id,
                notes.iter().map(|n| format!("; {n}")).collect::<String>()
            )));
        }
        from_notes = notes.into_iter().map(|n| format!("{dir}: {n}")).collect();
        chosen = merged(theirs, chosen);
    }
    if chosen.is_empty() {
        return Err(Error::Params(format!(
            "{}: give a setting (deltaT, endTime, writeInterval, turbulence, temperatureLimit, blending, materials, numerics) or from (another case)",
            SETTINGS.id
        )));
    }
    let o = s.opened_mut()?;
    let c = o.case.choose_settings(&chosen)?;
    let mut names: Vec<&str> = chosen.entries().iter().map(|(k, _)| *k).collect();
    if !chosen.materials.is_empty() {
        names.push("materials");
    }
    if !chosen.numerics.is_empty() {
        names.push("numerics");
    }
    let mut message = format!("settings chosen: {}", names.join(", "));
    if !c.applied.changed.is_empty() {
        message.push_str(&format!("; written into {}", c.applied.changed.join(", ")));
    }
    if c.described {
        message.push_str(&format!("; in {PATH}"));
    }
    let notes: Vec<String> = from_notes.into_iter().chain(c.applied.notes.iter().cloned()).collect();
    for n in &notes {
        message.push_str(&format!("; {n}"));
    }
    Ok(Outcome::new(
        message,
        json!({ "settings": settings_json(&chosen), "changed": c.applied.changed, "described": c.described, "notes": notes }),
    ))
}

pub(super) const COMPONENT: CommandSpec = CommandSpec {
    id: "workflow.component",
    label: "Switch a component",
    menu: "Case/Workflow/Switch a component",
    shortcut: None,
    params: "component: grass, temperatureLimit or blending; on: true or false; patches (grass, on only): the patches of air the grass grows on, [\"ground\", …]. In the case's files as case.new writes them, and in the components of system/umcfWorkflow when the case has one. grass: constant/air/grassProperties (where case.new puts it), its model and patches (the file from the configuration when there is none, without the tutorial's patches, and what a file lacks of it filled in, a grass off switched back on; a note when it names no patch); off: grassModel none in every fluid's, its coefficients and patches kept; needs a fluid region named air and the radiation. temperatureLimit: a limitTemperature entry in the file each fluid's limit is read from (OpenFOAM-12: system/fvConstraints, else system/fvOptions, else constant/fvOptions; OpenFOAM-8: constant/fvOptions, else system/fvOptions; a new one in system/), with the description's bounds, else 273.15 to 373.15, in each fluid without one there; off: every one taken out of those files, the bounds kept in the description's settings when it has none, those not kept noted (one in a file the solver doesn't read left as it is, with a note). blending: blending in controlDict, true with blendingCoeffs (the description's, else the configuration's) when it has none; off: false, the coefficients kept; needs the gravity along z and the patches west, east, north and south in each fluid's mesh (the solver's blending layer finds them by name; a note when a fluid has no mesh yet). Refused, with nothing changed: a case whose version isn't known, a patch air doesn't have, a description that gives components twice, a link where a file would go. case.save writes it all.",
    enabled: needs_case,
    run: component,
    journal: true,
    undoable: true,
    reads_only: false,
};

/// `workflow.component`: a component switched on or off.
fn component(s: &mut Session, p: &Value) -> Result<Outcome, Error> {
    let p = Params::new(COMPONENT.id, p, &["component", "on", "patches"])?;
    let bad = |m: &str| Error::Params(format!("{}: {m}", COMPONENT.id));
    let word = p.required_str("component")?;
    let on = p.bool("on")?.ok_or_else(|| bad("on is true or false"))?;
    let patches: Option<Vec<String>> = match p.value("patches") {
        None => None,
        Some(Value::Array(a)) => Some(
            a.iter()
                .map(|x| x.as_str().map(str::to_string).ok_or_else(|| bad("patches is a list of names")))
                .collect::<Result<_, _>>()?,
        ),
        Some(_) => return Err(bad("patches is a list of names")),
    };
    let o = s.opened_mut()?;
    let r = o.case.switch_component(o.fs.as_ref(), word, on, patches.as_deref())?;
    let mut message = format!("{word} switched {}", if on { "on" } else { "off" });
    if !r.changed.is_empty() {
        message.push_str(&format!(": written into {}", r.changed.join(", ")));
    }
    for n in &r.notes {
        message.push_str(&format!("; {n}"));
    }
    Ok(Outcome::new(
        message,
        json!({ "component": word, "on": on, "changed": r.changed, "described": r.described, "notes": r.notes }),
    ))
}

/// `base` with what `over` chooses put over it (a material model of `over` replaces `base`'s;
/// numerics entry by entry).
fn merged(mut base: Settings, over: Settings) -> Settings {
    macro_rules! take {
        ($($f:ident),*) => { $( if over.$f.is_some() { base.$f = over.$f; } )* };
    }
    take!(delta_t, end_time, write_interval, turbulence, temperature_limit, blending);
    for (model, coeffs) in over.materials {
        match base.materials.iter_mut().find(|(m, _)| *m == model) {
            Some(slot) => slot.1 = coeffs,
            None => base.materials.push((model, coeffs)),
        }
    }
    umcf_model::settings::merge_numerics(&mut base.numerics, &over.numerics);
    base
}

/// The settings as JSON, as `workflow.settings` takes them.
pub fn settings_json(s: &Settings) -> Value {
    let mut m = serde_json::Map::new();
    for (k, v) in [
        ("deltaT", &s.delta_t),
        ("endTime", &s.end_time),
        ("writeInterval", &s.write_interval),
        ("turbulence", &s.turbulence),
    ] {
        if let Some(v) = v {
            m.insert(k.into(), json!(v));
        }
    }
    if let Some((a, b)) = &s.temperature_limit {
        m.insert("temperatureLimit".into(), json!([a, b]));
    }
    if let Some(c) = &s.blending {
        let o: serde_json::Map<String, Value> =
            umcf_model::settings::BLENDING_KEYS.iter().zip(c).map(|(k, v)| ((*k).to_string(), json!(v))).collect();
        m.insert("blending".into(), Value::Object(o));
    }
    if !s.materials.is_empty() {
        let mut models = serde_json::Map::new();
        for (model, coeffs) in &s.materials {
            let mut c = serde_json::Map::new();
            for (k, v) in coeffs {
                let value = match umcf_foam_dict::Document::parse(&format!(
                    "x {v}{}",
                    if v.starts_with('{') { "" } else { ";" }
                )) {
                    Ok(d) if v.starts_with('{') => Value::Object(
                        d.get(&["x"])
                            .and_then(|e| e.dict())
                            .map(|b| {
                                b.entries()
                                    .filter_map(|e| Some((e.key().to_string(), json!(e.value_text()?))))
                                    .collect()
                            })
                            .unwrap_or_default(),
                    ),
                    _ => json!(v),
                };
                c.insert(k.clone(), value);
            }
            models.insert(model.clone(), Value::Object(c));
        }
        m.insert("materials".into(), Value::Object(models));
    }
    if !s.numerics.is_empty() {
        let mut kinds = serde_json::Map::new();
        for (kind, leaves) in &s.numerics {
            fn put(node: &mut serde_json::Map<String, Value>, at: &[String], v: &str) {
                match at {
                    [] => {}
                    [last] => {
                        node.insert(last.clone(), json!(v));
                    }
                    [first, rest @ ..] => {
                        let next = node.entry(first.clone()).or_insert_with(|| Value::Object(serde_json::Map::new()));
                        if let Value::Object(o) = next {
                            put(o, rest, v);
                        }
                    }
                }
            }
            let mut root = serde_json::Map::new();
            for (at, v) in leaves {
                put(&mut root, at, v);
            }
            kinds.insert(kind.clone(), Value::Object(root));
        }
        m.insert("numerics".into(), Value::Object(kinds));
    }
    Value::Object(m)
}

pub(super) const SCRIPTS: CommandSpec = CommandSpec {
    id: "workflow.scripts",
    label: "Write the scripts",
    menu: "Case/Workflow/Write the scripts",
    shortcut: None,
    params: "replace: true to write over scripts that are there and differ (case.save keeps a backup of each; a script that is a symbolic link isn't written over). Writes Allprepare, Allrun and Allclean from system/umcfWorkflow, for its OpenFOAM version (the case's when it names none): every region's mesh and steps, the radiation pre-processing and the solver, as the description has them; the dictionaries Allrun copies into processor*/ are the case's. A description with problems is refused (workflow.show lists them), and so is a name that isn't safe in a script, a split or a background the script can't make (as workflow.show's scriptsError says). case.save writes them, executable; the case check reads them as written. workflow.show with scripts: true returns them without writing.",
    enabled: needs_case,
    run: scripts,
    journal: true,
    undoable: true,
    reads_only: false,
};

/// `workflow.scripts`: the scripts written from the description.
fn scripts(s: &mut Session, p: &Value) -> Result<Outcome, Error> {
    let p = Params::new(SCRIPTS.id, p, &["replace"])?;
    let replace = p.bool("replace")?.unwrap_or(false);
    let o = s.opened_mut()?;
    let Some((d, problems)) = o.case.description() else {
        return Err(Error::Failed(format!(
            "the case has no {PATH} (or it doesn't load): workflow.import writes one from the case first"
        )));
    };
    if let Some(first) = problems.first() {
        return Err(Error::Failed(format!(
            "{PATH} has {} ({}: {}): mend it first, as the scripts would leave out what can't be read (workflow.show lists them)",
            count(problems.len(), "problem"),
            first.at,
            first.message
        )));
    }
    let Some(version) = d.version.or(o.case.layout.version) else {
        return Err(Error::Failed(format!(
            "{PATH} names no OpenFOAM version, and the case's can't be told: set version 8 or 12"
        )));
    };
    if let Some(why) = super::mesh_split::conflicts(&d, o.fs.as_ref()) {
        return Err(Error::Failed(format!("{}: {why}: no script is written", SCRIPTS.id)));
    }
    let written =
        d.scripts(&o.case, version).map_err(|e| Error::Failed(format!("{}: {e}: no script is written", SCRIPTS.id)))?;
    let texts: Vec<Value> = written.iter().map(|(n, t)| json!({ "file": n, "text": t })).collect();
    // What is there now, put by a command or on disk.
    let mut changed = Vec::new();
    let mut differ = Vec::new();
    for (name, text) in &written {
        match o.case.file(o.fs.as_ref(), name)? {
            Some(old) if old.as_slice() == text.as_bytes() => {}
            Some(_) => {
                differ.push(*name);
                changed.push(*name);
            }
            None => changed.push(*name),
        }
    }
    if !differ.is_empty() && !replace {
        return Err(Error::Failed(format!(
            "{} {} there and {}: pass \"replace\": true to write over {} (case.save keeps a backup of each)",
            differ.join(", "),
            if differ.len() == 1 { "is" } else { "are" },
            if differ.len() == 1 { "differs" } else { "differ" },
            if differ.len() == 1 { "it" } else { "them" }
        )));
    }
    for (name, text) in &written {
        if changed.contains(name) {
            o.case.put_script(o.fs.as_ref(), name, text.clone().into_bytes()).map_err(|e| match e {
                umcf_model::Error::IsLink(_) => Error::Failed(format!(
                    "{name} is a symbolic link (to another file or nothing): it isn't written over"
                )),
                e => e.into(),
            })?;
        }
    }
    let message = if changed.is_empty() {
        format!("the scripts are as {PATH} has them already, for {version}: nothing to write")
    } else {
        format!("{}: written from {PATH}, for {version}", changed.join(", "))
    };
    Ok(Outcome::new(message, json!({ "version": version.to_string(), "changed": changed, "scripts": texts })))
}

pub(super) const DICTIONARIES: CommandSpec = CommandSpec {
    id: "workflow.dictionaries",
    label: "Write the dictionaries",
    menu: "Case/Workflow/Write the dictionaries",
    shortcut: None,
    params: "region: one region (default: every region). replace: true to write over a dictionary edited by hand or not written by umcfGui (case.save keeps a backup of each). Writes, from system/umcfWorkflow and for its OpenFOAM version (the case's when it names none), each region's system/<region>/changeDictionaryDict whose steps run changeDictionary: every patch with a partner, mappedWall to it when its role is a wall's (ground, coupled, interior, bottom) and mapped (mappedPatch in OpenFOAM-8) when it is an open side's (inlet, outlet, side, top, sky), with neighbourRegion and neighbourPatch (OpenFOAM-8: sampleMode nearestPatchFace, sampleRegion, samplePatch) and a uniform offset of (0 0 0); a fluid's and a solid's patches paired by method nearest (OpenFOAM-12), a vegetation patch and its twin without; the vegetation region's canopy mapped to the air's cells (mappedInternal, offsetMode normal, distance 0; OpenFOAM-8: mappedWall, sampleMode nearestCell), the air being the fluid region its other patches are coupled to, else the radiation's lai region, else the only fluid region. Patches without a partner are left as the mesh makes them. Generated, with a checksum: one written by umcfGui and unchanged since is written over without replace. Refused, writing none: a description with problems (workflow.show lists them), a patch with a partner but no role, a partner region the description doesn't have, a canopy with a partner or with no air to map to, a region, patch or partner name that isn't a plain OpenFOAM word (they are written unquoted), a region's name that can't be a directory on every system (., .., a colon, a dot at its end, a Windows device's name), a region named that the description doesn't have, a dictionary there that doesn't load (or a directory: mend or remove it), one that is a symbolic link or the same file as another dictionary, and, without replace, one there that differs and wasn't written by umcfGui. Also writes each createPatchDict the mesh or steps read: system/<region>/createPatchDict for a region whose steps run createPatch, system/createPatchDict for the regions meshed with createPatch in constant/polyMesh (one for them all: they must make the same patches); each patch made of others (from) as { name; patchInfo { type; } constructFrom patches; patches ( … ); }, the sources as the description has them (a quoted one a pattern), its type the patch's own (type), else wall for a wall's role (ground, coupled, interior, bottom), the canopy and every solid's patch, else patch; pointSync false for OpenFOAM-8. Refused, too: a patch made by createPatch with neither a role nor a type, or in a region whose mesh and steps run no createPatch, a region running createPatch both in and after its mesh with patches to make, and regions sharing system/createPatchDict that make other patches, or make them in another order (the order is the regions' patches', which is createPatch's: a face two patches take goes to the last, and any two may take the same faces, through a shared source, a pattern or a patch group). The case's own createPatchDict that holds what the description can't (a patch it doesn't make or gives twice, one made of a face set or of sources it can't hold, patchInfo entries besides the type or other keys of an item, a key given twice in an item or its patchInfo, a value from a macro or directive (in its FoamFile header too), a patches list that can't be read whole, another entry at its top or in its FoamFile header, OpenFOAM-8's pointSync not off) is left as it is even with replace, noted with what would be lost; the others are written. Also writes the files that make each region's cell zones (zones, workflow.zone): system/<region>/topoSetDict for a region whose steps run topoSet, in OpenFOAM-8 the batch file of a region whose steps run setSet (OpenFOAM-12 has no setSet: its scripts run topoSet), and the topoSetDict a split region's topoSet -dict reads (system/<of>/topoSetDict unless the split names another), with the split's zone only (splitMeshRegions -cellZones splits off every zone the file makes; one the region's own steps read while it has other zones is refused; a split whose zone isn't known gets none); each zone a cellSet (boxToCell of its box, or surfaceToCell of its surface in constant/triSurface with its outside points, includeCut true, includeInside true, includeOutside false, nearDistance -1, curvature -100) and its cellZoneSet (setToCellZone), in the zones' order; a batch as setSet lines, its header as # comments. Refused, too: a split from a region the description doesn't have, a zone that isn't right (as workflow.zone says), one file read for the zones of two regions that differ, or as a batch and a topoSetDict (with region, only a problem of a file that region's steps or split read, or that its zones or a split from it make); and, whatever region is asked for, a zone file of any region on the path of another dictionary a step reads (a batch named as a changeDictionaryDict). A file making just the zones described, in their order (the case's own, or umcfGui's with a comment added), counts as unchanged (not written over). A topoSetDict of a header alone (topoSet stops on it) is written with replace. Left as it is even with replace, noted: the case's own that holds what the zones can't say (another action, source or option, a cellSet not followed by its zone, a key given twice, a macro or directive, another entry at its top or in its FoamFile header, a line of a batch that isn't one of the two or holds more, a line after quit), the case's own making zones the region doesn't describe (workflow.zone describes them, or workflow.import with replace reads them all), and a file umcfGui doesn't read (too large, not text, a directory) or wouldn't read back (not directly in system/ or one of the case's regions' system/<region>/, a name starting with . or ending with ~ or .gz, or not inside the case: not written either; a leading ./ and doubled / are taken away); a split by a zone the region it is split from doesn't describe (none left, a description from before zones, a split's file the import couldn't read) is noted and its file left out, for every region reading it; a region with zones that no step or split makes is noted. Also writes the radiation region's viewFactorsDict (constant/<region>/ in OpenFOAM-8, system/<region>/ in OpenFOAM-12): an entry per patch of the region, its nFacesInCoarsestLevel and featureAngle the patch's viewFactors (workflow.patch), else its role's (coupled 1000; top 20; inlet, outlet, side, sky, canopy 10; ground, interior, bottom, none 50; featureAngle 10); a missing file, or one umcfGui wrote and nobody edited since, written whole (writeFacesAgglomeration true, writeViewFactorMatrix true, debug 1, dumpRays false, maxDynListLength 10000000, and skyPosVector straight up, against the g of the radiation region, else of a fluid region, else constant/g, (0 0 1) when none reads); the case's own edited in place, with or without replace (each patch's two numbers set, all else kept), and left as it is, noted, when that would lose something or override what OpenFOAM reads (a patch's entry that isn't a dictionary, a number given as a macro, a macro or directive in a patch's entry, a patch with two entries, a macro or directive at the top such as #include, a patch without an entry of its own where an entry by pattern may give it one); a radiation region not described or without patches yet, or whose patches' numbers can't be written, is noted and gets none. Also gives each described region's field files an entry for each described patch that has none (of its own or of a group it is in), edited in place, every other byte kept: the fields in 0.orig/<region> when that is there, else the start time's, and the <region>.bckp beside them; a file without boundaryField (a table) isn't touched. The entry is another patch's of the same role and kind of patch (a wall's, a plain patch's) in that file, copied after it, else, when the file has none, the role's for a wall or plain patch (for a fluid's U, p, p_rgh, T, w, k, epsilon, nut, alphat, gcr and a solid's Ts, pc, ws only: fluid side and top slip, except p, calculated on every role, the inlet's too; outlet inletOutlet for U, T, w, fixedValue for p_rgh and gcr, zeroGradient for k and epsilon, calculated for the rest; ground and coupled walls the wall functions, U fixedValue (0 0 0), p_rgh fixedFluxPressure, gcr fixedValue, T and w zeroGradient on the ground and the CFDHAM coupled conditions on a coupled wall; solid side, top and bottom zeroGradient, interior zeroGradient for pc and ws, coupled the CFDHAM coupled conditions for Ts and pc and zeroGradient for ws; values $internalField); a constraint type its own ({ type symmetryPlane; }), an empty patch none; a coupled condition (CFDHAM, but …TransferCoeffInterior; compressible::turbulentTemperatureCoupledBaffleMixed, …RadCoupledMixed, coupledTemperature; mapped, mappedFixedInternalValue, mappedFlowRate, mappedFlowRateVelocity, mappedVelocityFlux, movingMappedWallVelocity) only to a mapped patch or one with a partner in a region whose steps run changeDictionary, a wall function only to a wall; copied from the first patch of the role whose entry fits. A patch's type is its mesh's, else its description's, else its role's (a wall's role a wall, which an entry wall covers). Backups (.orig, ~, compressed or not), hidden files and a .gz beside a plain file of its name are passed over. Noted, given none: a patch without a role, one whose name isn't a plain word, one whose type pairs its faces (cyclic, processor), one whose entry would be a coupled condition while it is neither mapped nor has a partner in a region running changeDictionary, or a wall function while it isn't a wall, one whose role's entry, or each other patch's of its role that could be copied, takes $internalField while the field's internalField isn't uniform (a $macro taken as what it names at the top of the file, as not uniform when it names nothing there; one the file doesn't give, from an #include or a $macro at the top, as not uniform), one whose role has no such entry in that field (an inlet, qr and qs, a solid's interior Ts, the vegetation region's fields) with no other patch of its role to copy, one whose role's other patches hold their own data (timeVaryingMapped..., which reads constant/boundaryData/<patch>, the mesoscale models' data; a file named after the patch; data lists; an entry that isn't a dictionary, has no type of its own or is given twice); a file with an entry by pattern (any quoted key), #include or $macro in its boundaryField, or whose boundaryField comes from one (every patch without an entry there), and a file that can't be read or edited (too large, or once given its entries; the same file as one already given its entries; the others are given theirs; one too large to read is taken for a field only when compressed or naming boundaryField in its first 64 KiB); the notes say where to give an entry by hand (bc.set for the start time's fields, the file itself for 0.orig and .bckp). A start time whose fields aren't read yet is noted and not given entries (case.fields reads them); so is a case opened without its fields (reopen it with them). With region, that region's dictionaries and fields (and the shared createPatchDict when its mesh runs createPatch, and the topoSetDict a split from it, or the split it is, reads); a region whose mesh and steps run none of changeDictionary, createPatch, topoSet or setSet, that isn't split from another, from which no region is split, that isn't the radiation's and that describes no patch, is refused. The outcome lists what was written, written over by hand edits, edited in place, unchanged, and left as it is (the notes say why), the field files given entries (fields: file and patches), and notes a region with coupled patches whose steps don't run changeDictionary. case.save writes them; edit.undo takes them back before case.save; after it, saving again brings back the file a save wrote over, but a dictionary a save created stays on disk (case.save removes no file): delete it by hand. A run that writes nothing adds no step to the history and leaves what can be redone (the journal keeps it).",
    enabled: needs_case,
    run: dictionaries,
    journal: true,
    undoable: true,
    reads_only: false,
};

/// `workflow.dictionaries`: the dictionaries generated from the description.
fn dictionaries(s: &mut Session, p: &Value) -> Result<Outcome, Error> {
    use umcf_model::{coupling, create_patch, topo_set, view_factors};
    let p = Params::new(DICTIONARIES.id, p, &["region", "replace"])?;
    let replace = p.bool("replace")?.unwrap_or(false);
    let only = p.str("region")?.map(str::to_string);
    let o = s.opened_mut()?;
    let Some((d, problems)) = o.case.description() else {
        return Err(Error::Failed(format!(
            "the case has no {PATH} (or it doesn't load): workflow.import writes one from the case first"
        )));
    };
    if let Some(first) = problems.first() {
        return Err(Error::Failed(format!(
            "{PATH} has {} ({}: {}): mend it first, as the dictionaries would leave out what can't be read (workflow.show lists them)",
            count(problems.len(), "problem"),
            first.at,
            first.message
        )));
    }
    let Some(version) = d.version.or(o.case.layout.version) else {
        return Err(Error::Failed(format!(
            "{PATH} names no OpenFOAM version, and the case's can't be told: set version 8 or 12"
        )));
    };
    // The topoSetDicts and setSet batches: a region's own, and the one a split from a region
    // reads, written when the region or the split one is asked for.
    let zone_targets = topo_set::targets(&d, version, only.as_deref())
        .map_err(|e| Error::Failed(format!("{}: {e}: no dictionary is written", DICTIONARIES.id)))?;
    if let Some(name) = &only {
        match d.region(name) {
            None => return Err(Error::Failed(format!("region {name} isn't in {PATH}"))),
            Some(r)
                if !coupling::runs(r)
                    && !create_patch::runs(r)
                    && !create_patch::runs_root(r)
                    && !topo_set::runs(r)
                    && view_factors::region(&d) != Some(name.as_str())
                    && !matches!(r.mesh, Some(umcf_model::workflow::MeshBuild::Split(_)))
                    && r.patches.is_empty()
                    && !d.regions.iter().any(
                        |x| matches!(&x.mesh, Some(umcf_model::workflow::MeshBuild::Split(sp)) if sp.of == *name),
                    ) =>
            {
                return Err(Error::Failed(format!(
                    "the mesh and steps of region {name} in {PATH} run none of changeDictionary, createPatch, topoSet or setSet, nor is a region split from it or the radiation's, and it describes no patch whose fields would be given entries: it has no dictionary to write"
                )));
            }
            Some(_) => {}
        }
    }
    let mut notes = Vec::new();
    let mut texts = Vec::new();
    for r in d.regions.iter().filter(|r| only.as_ref().is_none_or(|n| *n == r.name)) {
        if !coupling::runs(r) {
            if r.patches.iter().any(|q| q.partner.is_some()) {
                notes.push(format!(
                    "region {} has coupled patches, but its steps don't run changeDictionary: its dictionary isn't written",
                    r.name
                ));
            }
            continue;
        }
        let text = coupling::dict(&d, &r.name, version)
            .map_err(|e| Error::Failed(format!("{}: {e}: no dictionary is written", DICTIONARIES.id)))?;
        texts.push((coupling::dict_path(&r.name), text, false));
    }
    // The createPatchDicts: a region's own, and the one of every region meshed with createPatch
    // in constant/polyMesh, written when one of them is asked for.
    let targets = create_patch::targets(&d, only.as_deref())
        .map_err(|e| Error::Failed(format!("{}: {e}: no dictionary is written", DICTIONARIES.id)))?;
    // The files left as they are (what they hold the description can't).
    let mut left: Vec<String> = Vec::new();
    for t in &targets {
        // The case's own holding what the description can't: never written over, even with
        // replace (it would be lost), but left as it is, noted (the others are written).
        if let Some(doc) = o.case.dict(&t.path)
            && !umcf_model::blocks::untouched(&doc.to_string())
        {
            let kept = create_patch::kept(&doc.root, &t.made, version);
            if !kept.is_empty() {
                notes.push(format!(
                    "{} holds what {PATH} doesn't ({}): left as it is, as written over it would be lost: give the patches their from (and type) with workflow.patch, or mend the file by hand",
                    t.path,
                    create_patch::summary(&kept)
                ));
                left.push(t.path.clone());
                continue;
            }
        }
        texts.push((t.path.clone(), create_patch::dict(t, version), false));
    }
    let case_regions: Vec<String> = o.case.regions.iter().map(|r| r.name.clone()).collect();
    // The case's own making just the zones described, in their order: as it is, not written over
    // (its layout, comments and number style kept).
    let mut as_described: Vec<String> = Vec::new();
    // There, as the case listed it; where the listing stopped (a large case), as the disk has it.
    let on_disk_now = |o: &crate::Opened, path: &str| match o.case.exists(path) {
        Some(x) => x,
        None => o.fs.is_file(path) || o.fs.is_dir(path) || o.fs.is_link(path),
    };
    for t in &zone_targets {
        if topo_set::unread(&t.path, &case_regions).is_none()
            && let Some(own) = o.case.text(&t.path)
            && topo_set::read(t, &own).is_ok_and(|z| z == *t.zones)
        {
            as_described.push(t.path.clone());
            continue;
        }
        if let Some(why) = topo_set::left(t, o.case.text(&t.path).as_deref(), on_disk_now(o, &t.path), &case_regions) {
            notes.push(format!("{}: {why}", t.path));
            left.push(t.path.clone());
            continue;
        }
        texts.push((t.path.clone(), topo_set::text(t), t.batch));
    }
    for (split, of, file) in topo_set::unsplit(&d) {
        let readers = topo_set::readers(&d, version, &file);
        if only.as_ref().is_some_and(|n| *n != split && *n != of && !readers.contains(n)) {
            continue;
        }
        let steps = if readers.is_empty() {
            String::new()
        } else {
            format!(", nor for the steps of region {} reading it too", readers.join(", "))
        };
        notes.push(format!(
            "region {split} is split from region {of} by a cell zone region {of} doesn't describe: {file} isn't written for the split{steps} (workflow.import reads the zones, or workflow.zone describes them)"
        ));
    }
    for (r, zones) in topo_set::unmade(&d).iter().filter(|(r, _)| only.as_ref().is_none_or(|n| n == r)) {
        notes.push(format!(
            "region {r}: {} {} made by no file: its steps run neither topoSet nor setSet, and no region is split from it by {}",
            if zones.len() == 1 { "zone" } else { "zones" },
            zones.join(", "),
            if zones.len() == 1 { "it" } else { "them" }
        ));
    }
    // The radiation region's viewFactorsDict: written whole when missing or as umcfGui wrote it,
    // else each patch's numbers set in place, all else kept.
    let mut edited: Vec<(String, String)> = Vec::new();
    let rad = view_factors::region(&d).filter(|rad| only.as_ref().is_none_or(|n| n == rad));
    // A radiation region not described, or without patches yet (not meshed): noted, not written.
    if let Some(rad) = rad
        && d.region(rad).is_none_or(|r| r.patches.is_empty())
    {
        notes.push(format!(
            "the radiation region {rad} {} in {PATH}: its viewFactorsDict isn't written (once its mesh is there, workflow.import reads its patches)",
            if d.region(rad).is_none() { "isn't described" } else { "describes no patch" }
        ));
    } else if let Some(rad) = rad {
        let path = view_factors::path(rad, version);
        let sky = view_factors::sky(&o.case, rad);
        // A file a step reads its zones from too: refused (each would be written over the other).
        if topo_set::zone_files(&d, version).iter().any(|(z, _)| *z == path) {
            return Err(Error::Failed(format!(
                "{path} is read as the radiation's viewFactorsDict and for cell zones: give the zones their own file in {PATH}: no dictionary is written"
            )));
        }
        // One that can't be written from the description (a patch's name or numbers): noted,
        // the others written.
        let written = view_factors::entries(&d).and_then(|(_, e)| view_factors::dict(&d, version, sky).map(|t| (e, t)));
        match (written, o.case.dict(&path).map(ToString::to_string)) {
            (Err(e), _) => {
                notes.push(format!("{path}: {e}: it isn't written"));
                left.push(path);
            }
            (Ok((entries, _)), Some(old)) if !umcf_model::blocks::untouched(&old) => {
                match view_factors::edit(&old, &entries) {
                    Ok(new) if new == old => as_described.push(path),
                    Ok(new) => edited.push((path, new)),
                    Err(why) => {
                        notes.push(format!("{path}: {why}: left as it is (mend it by hand)"));
                        left.push(path);
                    }
                }
            }
            (Ok((_, text)), _) => texts.push((path, text, false)),
        }
    }
    // A zone file on the path of another dictionary the description writes (a setSet batch named
    // as a changeDictionaryDict), of any region, asked for or not: refused. The other
    // dictionaries' paths are the steps' ([`topo_set::other_dictionaries`]).
    let generated = topo_set::other_dictionaries(&d);
    // Every zone file the steps and splits read, one left out for a zone not described too:
    // two tools would read one file, whether umcfGui writes it or reads it back or not.
    let zone_files = topo_set::zone_files(&d, version);
    for (path, batch) in &zone_files {
        if generated.contains(path) {
            return Err(Error::Failed(format!(
                "{path} is read as {} and as another dictionary of {PATH}: give each its own file: no dictionary is written",
                if *batch { "a setSet batch" } else { "a topoSetDict" }
            )));
        }
    }
    // Two zone files that are one file (through a linked directory or file), of any region: one
    // region's zones would be written over another's, or one reported unchanged that isn't:
    // refused.
    // The file a path is on disk; for one not there yet, its directory's (a linked one too), in
    // the case.
    let file_of = |path: &str| {
        o.fs.identity(path)
            .or_else(|| {
                path.rsplit_once('/')
                    .filter(|(dir, _)| !dir.is_empty())
                    .and_then(|(dir, name)| o.fs.identity(dir).map(|d| d.join(name)))
            })
            .unwrap_or_else(|| std::path::PathBuf::from(o.case.resolve(path)))
    };
    let mut files: Vec<(std::path::PathBuf, String)> = Vec::new();
    // Whether this run makes a file not there yet (a zone file or another dictionary): a link to
    // nothing of another region could then come to point at it.
    let makes_new = texts.iter().any(|(p, _, _)| !on_disk_now(o, p));
    for (path, _) in &zone_files {
        // A link to nothing in the case's own directories, one this run writes or keeps (asked
        // for), or any while this run makes a new file: which file it is isn't known (another
        // region's, once written): refused.
        let ours = zone_targets.iter().any(|t| t.path == *path);
        if (ours || makes_new)
            && topo_set::unread(path, &case_regions).is_none()
            && o.fs.is_link(path)
            && o.fs.identity(path).is_none()
        {
            return Err(Error::Failed(format!(
                "{path} is a symbolic link to a file not there: it may be another region's zone file once that is written: give it its own file, or name the file it points to, in {PATH}: no dictionary is written"
            )));
        }
        let file = file_of(path);
        if let Some(other) = files.iter().find(|(f, p)| *f == file && p != path).map(|(_, p)| p) {
            return Err(Error::Failed(format!(
                "{path} and {other} are one file (through a linked directory or file): give each its own file, or name it once, in {PATH}: no dictionary is written"
            )));
        }
        files.push((file, path.clone()));
    }
    // A zone file that is one file with another dictionary a step reads (a changeDictionaryDict):
    // refused as well.
    for path in &generated {
        let file = file_of(path);
        if let Some(other) = files.iter().find(|(f, p)| *f == file && p != path).map(|(_, p)| p) {
            return Err(Error::Failed(format!(
                "{other} and {path} are one file (through a linked directory or file), read as a zone file and as another dictionary: give each its own file, in {PATH}: no dictionary is written"
            )));
        }
    }
    // One path for two generated files (a setSet batch named as a changeDictionaryDict): refused.
    for (i, (path, _, batch)) in texts.iter().enumerate() {
        if let Some((_, _, other)) = texts.iter().skip(i + 1).find(|(p, _, _)| p == path) {
            let what = |b: bool| if b { "a setSet batch" } else { "a dictionary" };
            return Err(Error::Failed(format!(
                "{path} would be written as {} and as {}: give each its own file: no dictionary is written",
                what(*batch),
                what(*other)
            )));
        }
    }
    let limit = o.case.options().dict_bytes;
    // What is there now: the same, one umcfGui wrote (written over), or another (by hand).
    let mut written = Vec::new();
    let mut by_hand = Vec::new();
    let mut same = as_described;
    for (path, text, batch) in &texts {
        if text.len() as u64 > limit {
            return Err(Error::Failed(format!(
                "{path} would be {} bytes, more than the case reads as a dictionary ({limit}): no dictionary is written",
                text.len()
            )));
        }
        let there = if *batch { o.case.text(path) } else { o.case.dict(path).map(ToString::to_string) };
        match there {
            Some(old) => {
                if old == *text {
                    same.push(path.clone());
                } else if umcf_model::blocks::untouched(&old) {
                    written.push(path.clone());
                } else {
                    by_hand.push(path.clone());
                }
            }
            // A file there that doesn't load (or a directory): not written over, even with replace.
            None if on_disk_now(o, path) => {
                let what = if *batch {
                    "isn't read as a text file (too large, not UTF-8,"
                } else {
                    "doesn't load as a dictionary ("
                };
                return Err(Error::Failed(format!(
                    "{path} is there but {what} or a directory): mend or remove it first: no dictionary is written"
                )));
            }
            None => written.push(path.clone()),
        }
    }
    if !by_hand.is_empty() && !replace {
        return Err(Error::Failed(format!(
            "{} {} edited by hand or not written by umcfGui: pass \"replace\": true to write over {} (case.save keeps a backup of each): no dictionary is written",
            by_hand.join(", "),
            if by_hand.len() == 1 { "was" } else { "were" },
            if by_hand.len() == 1 { "it" } else { "them" }
        )));
    }
    for (path, text, batch) in &texts {
        if same.contains(path) {
            continue;
        }
        // A batch reads as a dictionary (lines of words and lists, `#` lines as comments), and
        // the case holds one there as such: put as one, unless the one on disk doesn't read so.
        let put = if *batch && o.case.dict(path).is_none() && (o.case.text(path).is_some() || on_disk_now(o, path)) {
            o.case.put_file(o.fs.as_ref(), path, text.clone().into_bytes())
        } else {
            o.case.put_dict(o.fs.as_ref(), path, text)
        };
        put.map_err(|e| match e {
            umcf_model::Error::IsLink(_) => Error::Failed(format!(
                "{path} is a symbolic link (to another file or nothing): it isn't written over: no dictionary is written"
            )),
            umcf_model::Error::IsDict(_) => Error::Failed(format!(
                "{path} is the same file as another of the case's dictionaries: it isn't written over: no dictionary is written"
            )),
            umcf_model::Error::SameFile { other, .. } => Error::Failed(format!(
                "{path} is the same file as {other} (through a linked directory or file), written already this session: name one file once in {PATH}: no dictionary is written"
            )),
            e => e.into(),
        })?;
    }
    for (path, text) in &edited {
        if text.len() as u64 > limit {
            return Err(Error::Failed(format!(
                "{path} would be {} bytes, more than the case reads as a dictionary ({limit}): no dictionary is written",
                text.len()
            )));
        }
    }
    for (path, text) in &edited {
        o.case.put_dict(o.fs.as_ref(), path, text).map_err(|e| match e {
            umcf_model::Error::IsLink(_) => Error::Failed(format!(
                "{path} is a symbolic link (to another file or nothing): it isn't written over: no dictionary is written"
            )),
            e => e.into(),
        })?;
    }
    let edited: Vec<String> = edited.into_iter().map(|(p, _)| p).collect();
    // The fields: each described region's field files (0.orig/<region> where it is there, else
    // the start time's, and <region>.bckp beside them) given an entry for each patch without one.
    let filled = fill_fields(o, &d, only.as_deref(), &mut notes);
    let filled_paths: Vec<String> = filled.iter().map(|(p, _)| p.clone()).collect();
    let changed: Vec<&String> = written.iter().chain(&by_hand).chain(&edited).chain(&filled_paths).collect();
    let nothing = texts.is_empty() && same.is_empty() && edited.is_empty() && filled.is_empty();
    let message = if nothing && left.is_empty() && !notes.is_empty() {
        "nothing to write (the notes say why)".to_string()
    } else if nothing && left.is_empty() {
        format!(
            "no region's mesh or steps in {PATH} run changeDictionary, createPatch, topoSet or setSet, nor does it run the radiation's, and no field lacks an entry for a described patch: nothing to write"
        )
    } else if nothing {
        "nothing written".to_string()
    } else if changed.is_empty() && !left.is_empty() {
        format!("the others are as {PATH} has them already, for {version}: nothing written")
    } else if changed.is_empty() {
        format!("the dictionaries are as {PATH} has them already, for {version}: nothing to write")
    } else {
        format!(
            "{}: written from {PATH}, for {version}",
            changed.iter().map(|x| x.as_str()).collect::<Vec<_>>().join(", ")
        )
    };
    let message = if left.is_empty() {
        message
    } else {
        format!(
            "{message}; {} left as {} (the notes say why)",
            count(left.len(), "file"),
            if left.len() == 1 { "it is" } else { "they are" }
        )
    };
    let outcome = Outcome::new(
        message,
        json!({ "version": version.to_string(), "written": written, "replaced": by_hand, "edited": edited, "unchanged": same, "left": left, "fields": filled.iter().map(|(p, ps)| json!({ "file": p, "patches": ps })).collect::<Vec<_>>(), "notes": notes }),
    );
    // Nothing written: no step in the history, and what can be redone stays.
    Ok(if changed.is_empty() { outcome.unchanged() } else { outcome })
}

/// `workflow.dictionaries`' fields: each described region's (with `only`, that one's) field
/// files given an entry for each described patch without one ([`umcf_model::Case::fill_fields`]),
/// in `0.orig/<region>` where it is there, else the start time's `<region>`, and the
/// `<region>.bckp` beside it. Returns the files given entries and the patches given one; what
/// is left (no entry to give, maybe given one elsewhere, a file not read) goes to `notes`.
fn fill_fields(
    o: &mut crate::Opened,
    d: &umcf_model::description::Description,
    only: Option<&str>,
    notes: &mut Vec<String>,
) -> Vec<(String, Vec<String>)> {
    use umcf_model::field_entries;
    let start = o.case.start.as_ref().map(|t| t.name.clone());
    let mut filled = Vec::new();
    for r in d.regions.iter().filter(|r| only.is_none_or(|n| n == r.name) && !r.patches.is_empty()) {
        let orig = format!("0.orig/{}", r.name);
        let base = if o.fs.is_dir(&orig) { Some("0.orig".to_string()) } else { start.clone() };
        let Some(base) = base else { continue };
        for dir in [format!("{base}/{}", r.name), format!("{base}/{}.bckp", r.name)] {
            if !o.fs.is_dir(&dir) {
                continue;
            }
            let report = match o.case.fill_fields(o.fs.as_ref(), &dir, r) {
                Ok(report) => report,
                Err(e) => {
                    notes.push(format!("{dir}: {e}: its fields aren't given entries"));
                    continue;
                }
            };
            for (path, patches) in report.unfilled {
                // By why.
                let mut whys: Vec<(field_entries::Why, Vec<String>)> = Vec::new();
                for (p, w) in patches {
                    match whys.iter_mut().find(|(x, _)| *x == w) {
                        Some((_, ps)) => ps.push(p),
                        None => whys.push((w, vec![p])),
                    }
                }
                // bc.set edits the start time's fields; another file is edited by hand.
                let how = if start.as_ref().is_some_and(|t| path.starts_with(&format!("{t}/{}/", r.name))) {
                    "by hand (bc.set)".to_string()
                } else {
                    format!("in {path} by hand")
                };
                for (w, ps) in whys {
                    notes.push(format!(
                        "{path}: {} {} {} no entry: {}: give {} one {how}",
                        if ps.len() == 1 { "patch" } else { "patches" },
                        ps.join(", "),
                        if ps.len() == 1 { "gets" } else { "get" },
                        field_entries::why(&w),
                        if ps.len() == 1 { "it" } else { "each" }
                    ));
                }
            }
            for (path, patches) in report.maybe {
                notes.push(format!(
                    "{path}: {} {} {} no entry of {} own, and its entries by pattern, #include or $macro may give {} one: left as it is",
                    if patches.len() == 1 { "patch" } else { "patches" },
                    patches.join(", "),
                    if patches.len() == 1 { "has" } else { "have" },
                    if patches.len() == 1 { "its" } else { "their" },
                    if patches.len() == 1 { "it" } else { "them" }
                ));
            }
            for (path, why) in report.unread {
                notes.push(format!("{path}: {why}: its entries aren't given"));
            }
            filled.extend(report.added);
        }
    }
    filled
}

/// The outcome of an edit: the message, and the description as it is now.
pub(crate) fn edited(s: &Session, message: String, r: &EditReport) -> Result<Outcome, Error> {
    let (d, problems) = s.case().and_then(umcf_model::Case::description).unwrap_or_default();
    // What the file has the reader can't read, the edit's or not: shown with it.
    let problems: Vec<Value> = problems.iter().map(|p| json!({ "at": p.at, "message": p.message })).collect();
    let message = if problems.is_empty() {
        message
    } else {
        format!("{message} ({} in the file)", count(problems.len(), "problem"))
    };
    Ok(Outcome::new(
        message,
        json!({ "file": PATH, "description": to_json(&d), "problems": problems, "followed": r.followed, "dangling": r.dangling }),
    ))
}

/// What is on disk at the description's path when the open case holds none.
enum OnDisk {
    None,
    /// Not a dictionary.
    Unreadable,
    /// A dictionary the open case doesn't hold (taken back by an undo after a save).
    NotOpen,
}

fn on_disk(case: &umcf_model::Case, fs: &dyn umcf_core::CaseFs) -> OnDisk {
    // A directory there isn't a dictionary either (a read of it finds no file).
    if fs.is_dir(PATH) {
        return OnDisk::Unreadable;
    }
    // Read as the open loaded its dictionaries: one too large for that limit didn't load either.
    match fs.read(PATH, case.options().dict_bytes) {
        Ok(Some(bytes)) => match umcf_foam_dict::Document::parse_bytes(&bytes) {
            Ok(_) => OnDisk::NotOpen,
            Err(_) => OnDisk::Unreadable,
        },
        Ok(None) => OnDisk::None,
        Err(_) => OnDisk::Unreadable,
    }
}

fn count(n: usize, what: &str) -> String {
    if n == 1 { format!("1 {what}") } else { format!("{n} {what}s") }
}

/// A cell zone as `workflow.show` gives it: `{name, min, max}` or `{name, surface, outside}`
/// (`workflow.zone` takes the same cells, the name as `zone`).
fn zone_json(z: &umcf_model::topo_set::CellZone) -> Value {
    use umcf_model::topo_set::Cells;
    match &z.cells {
        Cells::Box { min, max } => json!({ "name": z.name, "min": min, "max": max }),
        Cells::Surface { file, outside } => json!({ "name": z.name, "surface": file, "outside": outside }),
    }
}

/// The description as JSON, as `workflow.show` returns it.
pub(crate) fn to_json(d: &Description) -> Value {
    let regions: Vec<Value> = d
        .regions
        .iter()
        .map(|r| {
            let kind = match r.kind {
                RegionKind::Solid => "solid",
                RegionKind::Vegetation => "vegetation",
                RegionKind::Fluid | RegionKind::Single => "fluid",
            };
            let mesh = match &r.mesh {
                None => Value::Null,
                Some(MeshBuild::Block) => json!("blocks"),
                Some(MeshBuild::Root(steps)) => steps
                    .iter()
                    .map(|st| match st {
                        RootStep::BlockMesh(d) => json!({ "step": "blockMesh", "dict": d }),
                        RootStep::CreatePatch => json!({ "step": "createPatch" }),
                        RootStep::SnappyHexMesh(d) => json!({ "step": "snappyHexMesh", "dict": d }),
                        RootStep::Background(of) => json!({ "step": "background", "of": of }),
                    })
                    .collect(),
                Some(MeshBuild::Split(sp)) => json!({ "from": "split", "of": sp.of, "zone": sp.zone, "dict": sp.dict }),
            };
            let steps: Vec<Value> = r
                .steps
                .iter()
                .map(|st| match st {
                    RegionStep::CreatePatch => json!({ "step": "createPatch" }),
                    RegionStep::ChangeDictionary => json!({ "step": "changeDictionary" }),
                    RegionStep::Sets { setset_batch: None } => json!({ "step": "topoSet" }),
                    RegionStep::Sets { setset_batch: Some(b) } => json!({ "step": "setSet", "batch": b }),
                    RegionStep::SetFields { restore } => json!({
                        "step": "setFields",
                        "restore": restore.iter().map(|(b, f)| json!({ "backup": b, "field": f })).collect::<Vec<_>>(),
                    }),
                })
                .collect();
            let patches: Vec<Value> = r
                .patches
                .iter()
                .map(|p| {
                    json!({
                        "name": p.name,
                        "role": p.role.map(description::Role::name),
                        "partner": p.partner.as_ref().map(|(r, q)| json!({ "region": r, "patch": q })),
                        "from": p.from,
                        "type": p.kind,
                        "viewFactors": p.view_factors.map(|a| json!({ "nFacesInCoarsestLevel": a.faces, "featureAngle": a.feature_angle })),
                    })
                })
                .collect();
            let materials: Vec<Value> =
                r.materials.iter().map(|m| json!({ "name": m.name, "model": m.model })).collect();
            let blocks = r.blocks.as_ref().map_or(Value::Null, super::mesh_block::grid_json);
            let mesh_box = r.mesh_box.as_ref().map_or(Value::Null, super::mesh_box::box_json);
            let snappy = r.snappy.as_ref().map_or(Value::Null, super::mesh_snappy::snappy_json);
            let zones: Vec<Value> = r.zones.iter().map(zone_json).collect();
            json!({ "name": r.name, "kind": kind, "mesh": mesh, "blocks": blocks, "box": mesh_box, "snappy": snappy, "steps": steps, "patches": patches, "materials": materials, "zones": zones })
        })
        .collect();
    json!({
        "version": d.version.map(|v| v.label()),
        "components": d.components.words().into_iter().filter(|(_, on)| *on).map(|(w, _)| w).collect::<Vec<_>>(),
        "settings": settings_json(&d.settings),
        "regions": regions,
        "features": d.features,
        "radiation": d.radiation.as_ref().map(|r| json!({
            "region": r.region,
            "lai": r.lai_region,
            "viewFactors": r.view_factors,
            "solarRayTracing": r.solar_ray_tracing,
        })),
        "solver": d.solver,
        "reconstruct": d.reconstruct,
    })
}
