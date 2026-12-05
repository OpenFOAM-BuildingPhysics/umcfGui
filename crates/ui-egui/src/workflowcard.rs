//! The workflow description's cards (`workflow.region`, `workflow.patch`, `workflow.material`,
//! `workflow.zone`, `workflow.component`, `mesh.split`, `mesh.snappy`): each frame, the names
//! their fields offer (the description's regions, a region's patches, materials and cell zones,
//! the material models of the solver, the air's patches), and what they describe filled in when
//! it is chosen (a region's kind, a patch's role, partner and the patches it is made of, a
//! material's model, a zone's box or surface, a region's snappy entry).

use umcf_model::RegionKind;
use umcf_model::description::Description;
use umcf_model::workflow::MeshBuild;

use crate::App;
use crate::forms::{FormState, Kind, PARTNER_PATCHES};
use serde_json::Value;

/// The cards this fills.
pub(crate) const CARDS: [&str; 11] = [
    "workflow.region",
    "workflow.patch",
    "workflow.material",
    "workflow.zone",
    "workflow.component",
    "material.set",
    "case.new",
    "region.add",
    "workflow.settings",
    "mesh.split",
    "mesh.snappy",
];

/// What a card is filled for: the region, and the patch or material, it describes.
pub(crate) fn fill_key(id: &str, f: &FormState) -> String {
    let v = |k: &str| f.values.get(k).cloned().unwrap_or_default();
    match id {
        "workflow.patch" => format!("{}/{}", v("region"), v("patch")),
        "workflow.material" | "material.set" => format!("{}/{}", v("region"), v("material")),
        "workflow.zone" => format!("{}/{}", v("region"), v("zone")),
        "workflow.component" => v("component"),
        // Nothing the case says fills them.
        "case.new" | "region.add" | "workflow.settings" => String::new(),
        _ => v("region"),
    }
}

fn kind_name(k: RegionKind) -> &'static str {
    match k {
        RegionKind::Fluid => "fluid",
        RegionKind::Solid => "solid",
        RegionKind::Vegetation => "vegetation",
        RegionKind::Single => "",
    }
}

/// The patches of region `r` of the description.
fn patches_of(d: &Description, r: &str) -> Vec<String> {
    d.region(r).map(|r| r.patches.iter().map(|p| p.name.clone()).collect()).unwrap_or_default()
}

/// What the description says of the patch or material the card names: its role and partner, or
/// its model, as the fields hold them (empty for one it doesn't give); `None` when the
/// description doesn't have it.
fn described(
    id: &str,
    case: Option<&umcf_model::Case>,
    d: Option<&Description>,
    region: &str,
    f: &FormState,
) -> Option<Vec<(&'static str, String)>> {
    let value = |k: &str| f.values.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
    // A material's coefficients, as its solid's transportProperties has them.
    if id == "material.set" {
        let m = case?.material_coefficients(region).into_iter().find(|m| m.name == value("material"))?;
        let rows: Vec<String> = m
            .coefficients
            .iter()
            .filter(|(k, v)| !k.contains('|') && !v.contains('|'))
            .map(|(k, v)| format!("{k}|{v}"))
            .collect();
        return Some(vec![("coefficients", rows.join("\n"))]);
    }
    let r = d?.region(region)?;
    match id {
        "workflow.region" => Some(vec![("kind", kind_name(r.kind).to_string())]),
        "workflow.patch" => {
            let p = r.patches.iter().find(|p| p.name == value("patch"))?;
            let role = p.role.map(|x| x.name().to_string()).unwrap_or_default();
            // A name with the parts' separator can't be shown as a partner's two parts.
            let partner = p
                .partner
                .as_ref()
                .filter(|(a, b)| !a.contains('|') && !b.contains('|'))
                .map(|(a, b)| format!("{a}|{b}"))
                .unwrap_or_default();
            // Sources with a space can't be shown apart by spaces: none shown.
            let from =
                if p.from.iter().any(|x| x.contains(char::is_whitespace)) { String::new() } else { p.from.join(" ") };
            Some(vec![
                ("role", role),
                ("partner", partner),
                ("from", from),
                ("type", p.kind.clone().unwrap_or_default()),
                (
                    "viewFactors",
                    p.view_factors
                        .map(|a| format!("{}|{}", a.faces, umcf_model::blocks::number(a.feature_angle)))
                        .unwrap_or_default(),
                ),
            ])
        }
        "workflow.material" => {
            let m = r.materials.iter().find(|m| m.name == value("material"))?;
            Some(vec![("model", m.model.clone().unwrap_or_default())])
        }
        "workflow.zone" => {
            use umcf_model::topo_set::Cells;
            let z = r.zones.iter().find(|z| z.name == value("zone"))?;
            let point = |p: &[f64; 3]| {
                p.iter().map(|x| crate::forms::number_text(&Value::from(*x))).collect::<Vec<_>>().join("|")
            };
            Some(match &z.cells {
                Cells::Box { min, max } => {
                    vec![
                        ("min", point(min)),
                        ("max", point(max)),
                        ("surface", String::new()),
                        ("outside", String::new()),
                    ]
                }
                // More than one outside point: the field holds one, so they are held as JSON
                // ([`held`]), not given here.
                Cells::Surface { file, outside } => {
                    let mut v = vec![("min", String::new()), ("max", String::new()), ("surface", file.clone())];
                    if let [one] = outside.as_slice() {
                        v.push(("outside", point(one)));
                    }
                    v
                }
            })
        }
        "mesh.snappy" => {
            // The region whose background mesh it starts from; empty: its own blockMesh's.
            let background = r.mesh.as_ref().and_then(MeshBuild::background).unwrap_or_default().to_string();
            // Without an entry, the background alone: the other fields are as for a region gone.
            let Some(sn) = r.snappy.as_ref() else { return Some(vec![("background", background)]) };
            let mut json = umcf_engine::snappy_json(sn);
            // The solids are the command's own record, not a field's.
            if let Some(m) = json.get_mut("surfaces").and_then(Value::as_object_mut) {
                for x in m.values_mut().filter_map(Value::as_object_mut) {
                    x.remove("solids");
                }
            }
            let text = crate::forms::number_text;
            let number = |k: &str| json.get(k).filter(|v| v.is_number()).map(text).unwrap_or_default();
            // Empty unless every coordinate is a number (one not finite is null in JSON).
            let inside = json
                .get("inside")
                .and_then(Value::as_array)
                .filter(|a| a.iter().all(Value::is_number))
                .map(|a| a.iter().map(text).collect::<Vec<_>>().join("|"))
                .unwrap_or_default();
            // A name the table can't hold: the table left empty, the entry kept as it is.
            let table = |k: &str, kind: Kind| {
                json.get(k).and_then(|v| crate::forms::grid_text(kind, v, "")).unwrap_or_default()
            };
            Some(vec![
                ("background", background),
                ("inside", inside),
                ("expansion", number("expansion")),
                ("firstLayer", number("firstLayer")),
                ("surfaces", table("surfaces", Kind::SnappySurfaces)),
                ("boxes", table("boxes", Kind::SnappyBoxes)),
            ])
        }
        "mesh.split" => match &r.mesh {
            // The copied region's own dictionary left empty: it follows *Split from*.
            Some(umcf_model::workflow::MeshBuild::Split(sp)) => Some(vec![
                ("of", sp.of.clone()),
                ("zone", sp.zone.clone().unwrap_or_default()),
                (
                    "dict",
                    if sp.dict == umcf_model::workflow::Split::default_dict(&sp.of) {
                        String::new()
                    } else {
                        sp.dict.clone()
                    },
                ),
            ]),
            _ => None,
        },
        _ => None,
    }
}

/// Whether field `k` holds the same in `value` as in `was`, as the form sends it: sources
/// (`from`) by their names however spaced, a partner (`region|patch`) and view factors (`faces|angle`) by their parts trimmed,
/// the others trimmed.
fn same(k: &str, value: &str, was: &str) -> bool {
    match k {
        "from" => value.split_whitespace().eq(was.split_whitespace()),
        "partner" | "viewFactors" => {
            let trimmed = |v: &str| crate::forms::parts(v, 2).iter().map(|p| p.trim().to_string()).collect::<Vec<_>>();
            trimmed(value) == trimmed(was)
        }
        _ => value.trim() == was.trim(),
    }
}

/// What a card's fields can't show of what is chosen, held in the form's JSON instead: a zone's
/// outside points when there is more than one. `chosen`: one was just chosen, whose points
/// replace what is held; else (the description changed) what was changed since is kept. One
/// without: what was held taken out, unless changed since.
fn held(id: &str, d: Option<&Description>, region: &str, f: &mut FormState, chosen: bool) {
    use umcf_model::topo_set::Cells;
    if id != "workflow.zone" {
        return;
    }
    let zone = f.values.get("zone").map(|v| v.trim().to_string()).unwrap_or_default();
    let described = d.and_then(|d| d.region(region)).and_then(|r| r.zones.iter().find(|z| z.name == zone));
    // A box chosen: no outside points go with it, whatever was held (it would be refused).
    if chosen && described.is_some_and(|z| matches!(z.cells, Cells::Box { .. })) {
        f.extra.remove("outside");
        f.filled_extra.remove("outside");
        return;
    }
    let points = described.and_then(|z| match &z.cells {
        Cells::Surface { outside, .. } if outside.len() > 1 => {
            Some(Value::Array(outside.iter().map(|p| Value::from(p.to_vec())).collect()))
        }
        _ => None,
    });
    match points {
        // Filled in, unless what was filled was changed since (Edit as JSON): kept as typed.
        Some(v) => {
            if chosen || f.extra.get("outside") == f.filled_extra.get("outside") {
                f.extra.insert("outside".into(), v.clone());
                f.filled_extra.insert("outside".into(), v);
                // The field (one point) would go over the list: emptied, chosen or not typed in.
                if chosen || f.values.get("outside") == f.initial.get("outside") {
                    f.values.insert("outside", String::new());
                    f.initial.insert("outside", String::new());
                }
            }
        }
        None => {
            if let Some(was) = f.filled_extra.remove("outside")
                && f.extra.get("outside") == Some(&was)
            {
                f.extra.remove("outside");
            }
        }
    }
}

/// A field `k` (not held as JSON) whose entry is gone (taken away, or another one chosen that
/// doesn't have it): emptied as filled; a table typed in keeps only its rows typed over or added,
/// to be sent as new. The caller resets `initial`.
fn undescribed(f: &mut FormState, k: &'static str) {
    let was = f.initial.get(k).cloned().unwrap_or_default();
    let value = f.values.get(k).cloned().unwrap_or_default();
    // Spacing alone isn't an edit (as when rebased).
    let unchanged = same(k, &value, &was);
    if unchanged {
        f.values.insert(k, String::new());
    } else if let Some(merged) = merge_table(k, &value, &was, "") {
        f.values.insert(k, merged);
    }
}

/// A table a card fills (by its field) typed in (`value`), filled from `was`, put over the case
/// as it is `now` ([`crate::forms::merge_rows`]); `None` for a field that isn't a table.
fn merge_table(k: &str, value: &str, was: &str, now: &str) -> Option<String> {
    use crate::forms::{merge_rows, merge_snappy_rows};
    match k {
        "coefficients" => Some(merge_rows(value, was, now, 2)),
        "surfaces" => Some(merge_snappy_rows(Kind::SnappySurfaces, value, was, now)),
        "boxes" => Some(merge_snappy_rows(Kind::SnappyBoxes, value, was, now)),
        _ => None,
    }
}

/// The fields a patch or material card fills from the description.
fn card_fields(id: &str) -> &'static [&'static str] {
    match id {
        "workflow.region" => &["kind"],
        "workflow.patch" => &["role", "partner", "from", "type", "viewFactors"],
        "workflow.material" => &["model"],
        "workflow.zone" => &["min", "max", "surface", "outside"],
        "material.set" => &["coefficients"],
        "mesh.split" => &["of", "zone", "dict"],
        // The background is filled when the region has no snappy entry too.
        "mesh.snappy" => &["background", "inside", "expansion", "firstLayer", "surfaces", "boxes"],
        _ => &[],
    }
}

/// The patches the air's grass grows on, as `constant/air/grassProperties` names them (its
/// model's coefficients, `grassPatches`); none without the file.
fn grass_patches(case: Option<&umcf_model::Case>) -> std::collections::BTreeSet<String> {
    let Some(doc) = case.and_then(|c| c.dict("constant/air/grassProperties")) else { return Default::default() };
    // As the command takes the model: the file's, else the first of the solver's whose
    // coefficients it has (for the case's version, or either when it isn't known).
    let cat = umcf_schema::catalog::catalog();
    let models: Vec<&str> = match case.and_then(|c| c.layout.version) {
        Some(v) => cat.choices("grassModel", v),
        None => umcf_core::OfVersion::ALL.iter().flat_map(|v| cat.choices("grassModel", *v)).collect(),
    };
    let model = match doc.value(&["grassModel"]) {
        Some(m) if m != "none" => Some(m),
        _ => doc.root.entries().find_map(|e| {
            e.key().strip_suffix("Coeffs").filter(|m| e.dict().is_some() && models.contains(m)).map(str::to_string)
        }),
    };
    let Some(model) = model else { return Default::default() };
    let list = [model.as_str(), "Coeffs"].concat();
    doc.get(&[list.as_str(), "grassPatches"])
        .and_then(|e| e.value_text())
        .map(|t| t.replace(['(', ')'], " ").split_whitespace().map(str::to_string).collect())
        .unwrap_or_default()
}

impl App {
    /// After a command, on a region, patch or material card typed in: the fields not typed in follow
    /// what the description says now, and what they were filled with moves to it, so OK
    /// doesn't put back the old (an undo, a command run elsewhere).
    pub(crate) fn workflow_rebase(&mut self) {
        let Some(id) = self.dialog.as_ref().map(|d| d.id) else { return };
        if id == "workflow.component" {
            // The grass's ticks not changed follow the case's file; what they were filled with
            // moves to it.
            let now = grass_patches(self.session.case());
            let Some(f) = self.dialog.as_mut().and_then(|d| d.form.as_mut()).filter(|f| !f.json) else { return };
            if f.values.get("component").map(|c| c.trim()) == Some("grass") {
                if f.lists.get("patches") == f.initial_lists.get("patches") {
                    f.lists.insert("patches", now.clone());
                }
                f.initial_lists.insert("patches", now);
            }
            return;
        }
        if !matches!(
            id,
            "workflow.region"
                | "workflow.patch"
                | "workflow.material"
                | "workflow.zone"
                | "material.set"
                | "mesh.split"
                | "mesh.snappy"
        ) {
            return;
        }
        let case = self.session.case();
        let description = case.and_then(|c| c.description()).map(|(d, _)| d);
        let Some(f) = self.dialog.as_mut().and_then(|d| d.form.as_mut()).filter(|f| !f.json) else { return };
        let region = f.values.get("region").map(|v| v.trim().to_string()).unwrap_or_default();
        held(id, description.as_ref(), &region, f, false);
        // Gone from the description (an undo of adding it): what the form holds is all new.
        let Some(now) = described(id, case, description.as_ref(), &region, f) else {
            // What was filled in from it and not changed since goes with it.
            for k in card_fields(id) {
                if !f.extra.contains_key(*k) {
                    undescribed(f, k);
                }
                f.initial.insert(k, String::new());
            }
            return;
        };
        // The fields it no longer says (a snappy entry taken out, its region's mesh kept): as for
        // a region gone.
        for k in card_fields(id) {
            if !now.iter().any(|(x, _)| x == k) {
                if !f.extra.contains_key(*k) {
                    undescribed(f, k);
                }
                f.initial.insert(k, String::new());
            }
        }
        for (k, v) in now {
            let was = f.initial.get(k).cloned().unwrap_or_default();
            let value = f.values.get(k).cloned().unwrap_or_default();
            // Spacing alone isn't an edit: sources however they are spaced, the others trimmed.
            let unchanged = same(k, &value, &was);
            if !f.extra.contains_key(k) && unchanged {
                f.values.insert(k, v.clone());
            } else if !f.extra.contains_key(k)
                && let Some(merged) = merge_table(k, &value, &was, &v)
            {
                // A table: the cells not typed in follow the case, row by row.
                f.values.insert(k, merged);
            }
            f.initial.insert(k, v);
        }
    }

    /// Each frame while a workflow card shows its form: what its fields offer, and the fields
    /// filled from the description when what they describe was chosen.
    pub(crate) fn workflow_card_frame(&mut self) {
        let Some(id) = self.dialog.as_ref().filter(|d| d.form.as_ref().is_some_and(|f| !f.json)).map(|d| d.id) else {
            return;
        };
        if !CARDS.contains(&id) {
            return;
        }
        let Some(spec) = crate::forms::spec(id) else { return };
        let case = self.session.case();
        let description = case.and_then(|c| c.description()).map(|(d, _)| d);
        let version = case.and_then(|c| c.layout.version);
        let Some(f) = self.dialog.as_mut().and_then(|d| d.form.as_mut()) else { return };
        let value = |f: &FormState, k: &str| f.values.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
        let mut options = std::collections::BTreeMap::new();
        if let Some(d) = &description {
            let regions: Vec<String> = d.regions.iter().map(|r| r.name.clone()).collect();
            let region = value(f, "region");
            match id {
                "workflow.region" => {
                    options.insert("region", regions);
                }
                "workflow.patch" => {
                    options.insert("patch", patches_of(d, &region));
                    let partner = f.values.get("partner").and_then(|p| p.split('|').next()).unwrap_or("").trim();
                    options.insert(PARTNER_PATCHES, patches_of(d, partner));
                    options.insert("type", vec!["wall".to_string(), "patch".to_string()]);
                    options.insert("partner", regions);
                }
                "mesh.split" => {
                    // Only the regions listed before it whose meshes the description builds
                    // (built first, so they can be copied), and the zones the dictionary makes
                    // (the one typed, else the copied region's).
                    let before: Vec<String> = d
                        .regions
                        .iter()
                        .take_while(|r| r.name != region)
                        .filter(|r| r.mesh.is_some())
                        .map(|r| r.name.clone())
                        .collect();
                    let of = value(f, "of");
                    let dict = match value(f, "dict") {
                        d if d.is_empty() => umcf_model::workflow::Split::default_dict(&of),
                        d => d,
                    };
                    let zones = case.and_then(|c| c.dict(&dict)).map(umcf_model::workflow::zones_made);
                    // None for the first region: the field's hint says why.
                    options.insert("of", before);
                    options.insert("zone", zones.unwrap_or_default());
                }
                "mesh.snappy" => {
                    // The regions listed before it built by steps of their own starting with
                    // blockMesh: those whose background mesh it can start from.
                    let before: Vec<String> = d
                        .regions
                        .iter()
                        .take_while(|r| r.name != region)
                        .filter(|r| {
                            matches!(&r.mesh, Some(MeshBuild::Root(steps)) if matches!(steps.first(), Some(umcf_model::workflow::RootStep::BlockMesh(_))))
                        })
                        .map(|r| r.name.clone())
                        .collect();
                    options.insert("background", before);
                }
                "workflow.zone" => {
                    let zones =
                        d.region(&region).map(|r| r.zones.iter().map(|z| z.name.clone()).collect()).unwrap_or_default();
                    options.insert("zone", zones);
                }
                "workflow.material" => {
                    let solids =
                        d.regions.iter().filter(|r| r.kind == RegionKind::Solid).map(|r| r.name.clone()).collect();
                    options.insert("region", solids);
                    let materials = d
                        .region(&region)
                        .map(|r| r.materials.iter().map(|m| m.name.clone()).collect())
                        .unwrap_or_default();
                    options.insert("material", materials);
                }
                _ => {}
            }
        }
        if id == "workflow.material" {
            let cat = umcf_schema::catalog::catalog();
            let mut models: Vec<String> = match version {
                Some(v) => cat.choices("buildingMaterialModel", v).into_iter().map(str::to_string).collect(),
                None => umcf_core::OfVersion::ALL
                    .iter()
                    .flat_map(|v| cat.choices("buildingMaterialModel", *v))
                    .map(str::to_string)
                    .collect(),
            };
            models.sort();
            models.dedup();
            options.insert("model", models);
        }
        match id {
            "material.set" => {
                // The case's solids, the chosen one's materials, and the coefficients the solver
                // reads of the chosen material's model.
                let region = value(f, "region");
                let solids = case
                    .map(|c| c.regions.iter().filter(|r| r.kind == RegionKind::Solid).map(|r| r.name.clone()).collect())
                    .unwrap_or_default();
                let materials = case.map(|c| c.material_coefficients(&region)).unwrap_or_default();
                let chosen = materials.iter().find(|m| m.name == value(f, "material"));
                let names =
                    umcf_model::material_edit::coefficient_names(version, chosen.and_then(|m| m.model.as_deref()));
                options.insert("coefficients", names.into_iter().map(str::to_string).collect());
                options.insert("material", materials.iter().map(|m| m.name.clone()).collect());
                options.insert("region", solids);
            }
            "case.new" => {
                // The radiation goes on a fluid or the vegetation of the table.
                let rows = f.values.get("regions").cloned().unwrap_or_default();
                let names = rows
                    .split('\n')
                    .filter_map(|r| {
                        let mut c = r.split('|').map(str::trim);
                        let (name, kind) = (c.next()?, c.next().unwrap_or(""));
                        (!name.is_empty() && matches!(kind, "fluid" | "vegetation")).then(|| name.to_string())
                    })
                    .collect();
                options.insert("radiation", names);
            }
            "region.add" => {
                let cat = umcf_schema::catalog::catalog();
                let mut models: Vec<String> = match version {
                    Some(v) => cat.choices("buildingMaterialModel", v).into_iter().map(str::to_string).collect(),
                    None => umcf_core::OfVersion::ALL
                        .iter()
                        .flat_map(|v| cat.choices("buildingMaterialModel", *v))
                        .map(str::to_string)
                        .collect(),
                };
                models.sort();
                models.dedup();
                options.insert("materials", models);
            }
            "workflow.settings" => {
                let mut models: Vec<String> = match version {
                    Some(v) => umcf_model::settings::ras_models(v).into_iter().map(str::to_string).collect(),
                    None => umcf_core::OfVersion::ALL
                        .iter()
                        .flat_map(|v| umcf_model::settings::ras_models(*v))
                        .map(str::to_string)
                        .collect(),
                };
                models.sort();
                models.dedup();
                options.insert("turbulence", models);
            }
            _ => {}
        }
        if id == "workflow.component" {
            // The air's patches: its mesh's, and those the description gives it.
            let mut names: Vec<String> = case
                .and_then(|c| c.regions.iter().find(|r| r.name == "air"))
                .and_then(|r| r.patches.as_ref())
                .map(|p| p.iter().map(|p| p.name.clone()).collect())
                .unwrap_or_default();
            for n in description.as_ref().map(|d| patches_of(d, "air")).unwrap_or_default() {
                if !names.contains(&n) {
                    names.push(n);
                }
            }
            options.insert("patches", names);
        }
        f.options = options;
        // Filled from the description when what the card describes was chosen (what was typed
        // for another goes): what is left as filled is what OK leaves out.
        let key = fill_key(id, f);
        if f.filled_for.as_deref() == Some(key.as_str()) {
            return;
        }
        f.filled_for = Some(key);
        let region = value(f, "region");
        match id {
            "workflow.component" => {
                // The grass's patches as the case has them (what OK replaces), ticked.
                let ticked: std::collections::BTreeSet<String> =
                    if value(f, "component") == "grass" { grass_patches(case) } else { Default::default() };
                f.lists.insert("patches", ticked.clone());
                f.initial_lists.insert("patches", ticked);
            }
            _ => {
                // What the description says of the region, patch or material: shown when it
                // has it; a name it doesn't have (a new one, or one being typed) keeps what was
                // typed, and loses what another's filled in.
                held(id, description.as_ref(), &region, f, true);
                let found = described(id, case, description.as_ref(), &region, f);
                for k in card_fields(id) {
                    match found.as_ref().and_then(|v| v.iter().find(|(x, _)| x == k)) {
                        Some((_, v)) => {
                            f.values.insert(k, v.clone());
                            f.extra.remove(*k);
                            f.initial.insert(k, v.clone());
                        }
                        None => {
                            if f.extra.contains_key(*k) {
                                // Held as JSON: emptied only as filled.
                                if f.values.get(k) == f.initial.get(k) {
                                    f.values.insert(k, String::new());
                                }
                            } else {
                                undescribed(f, k);
                            }
                            f.initial.insert(k, String::new());
                        }
                    }
                }
            }
        }
        // Parameters from *Edit as JSON* for what it now describes: laid over it.
        if let Some(v) = f.refill.take()
            && f.fill(spec, &v).is_err()
        {
            f.values = f.initial.clone();
        }
    }
}
