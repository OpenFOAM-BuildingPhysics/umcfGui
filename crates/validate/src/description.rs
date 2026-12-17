//! The workflow description (`system/umcfWorkflow`) against the case: what can't be read in it,
//! and where it and the case disagree (regions, their kinds, patches, partners, a solid's
//! materials, the version).

use std::collections::{HashMap, HashSet};

use umcf_model::blocks::{self, DEFAULT_FACES, DictState, Side};
use umcf_model::description::{CaseMaterial, Description, PATH, RegionDesc, Role, case_materials, materials_file};
use umcf_model::snappy as sn;
use umcf_model::workflow::{MeshBuild, SPLIT_REST, part_name, zones_made, zones_told};
use umcf_model::{Case, RegionKind};

use crate::{Diagnostic, Level};

const CODE: &str = "workflow.description";
const BLOCKS: &str = "workflow.blocks";
const SPLIT: &str = "workflow.split";
const SNAPPY: &str = "workflow.snappy";
const CHANGE: &str = "workflow.change-dictionary";
const CREATE: &str = "workflow.create-patch";
const TOPO: &str = "workflow.topo-set";
const VIEW: &str = "workflow.view-factors";
const FIELDS: &str = "workflow.fields";

pub(crate) fn check(case: &Case, out: &mut Vec<Diagnostic>) {
    let Some((d, problems)) = case.description() else { return };
    for p in &problems {
        out.push(Diagnostic::new(Level::Warning, CODE, PATH, format!("{}: {}", p.at, p.message)));
    }
    if let (Some(dv), Some(cv)) = (d.version, case.layout.version)
        && dv != cv
    {
        out.push(Diagnostic::new(
            Level::Warning,
            CODE,
            PATH,
            format!("it is for {dv}, the case is {cv}: the scripts written from it are for {dv}"),
        ));
    }
    for r in &d.regions {
        let Some(cr) = case.region(&r.name) else {
            out.push(
                Diagnostic::new(Level::Warning, CODE, PATH, format!("region {} is not one of the case's", r.name))
                    .region(&r.name),
            );
            continue;
        };
        if cr.kind != r.kind && cr.kind != RegionKind::Single {
            out.push(
                Diagnostic::new(
                    Level::Warning,
                    CODE,
                    PATH,
                    format!("region {} is {}, the case has it {}", r.name, kind(r.kind), kind(cr.kind)),
                )
                .region(&r.name),
            );
        }
        // What needs no mesh: partners, coupling, roles.
        for p in &r.patches {
            if let Some((pr, pp)) = &p.partner {
                let there =
                    case.region(pr).map(|x| x.patches.as_ref().is_none_or(|ps| ps.iter().any(|q| q.name == *pp)));
                if there != Some(true) {
                    out.push(
                        Diagnostic::new(
                            Level::Warning,
                            CODE,
                            PATH,
                            format!("patch {} of region {}: its partner {pr}/{pp} is not in the case", p.name, r.name),
                        )
                        .region(&r.name)
                        .patch(&p.name),
                    );
                }
            }
            if p.role == Some(Role::Coupled) && p.partner.is_none() {
                out.push(
                    Diagnostic::new(
                        Level::Warning,
                        CODE,
                        PATH,
                        format!("patch {} of region {} is coupled to no partner", p.name, r.name),
                    )
                    .region(&r.name)
                    .patch(&p.name),
                );
            }
            if p.role.is_none() {
                out.push(
                    Diagnostic::new(
                        Level::Info,
                        CODE,
                        PATH,
                        format!("patch {} of region {} has no role", p.name, r.name),
                    )
                    .region(&r.name)
                    .patch(&p.name),
                );
            }
        }
        materials(case, r, out);
        blocks(case, r, out);
        mesh_box(case, r, out);
        split(case, &d, r, out);
        snappy(case, &d, r, out);
        background(case, &d, r, out);
        // Against a description that reads whole only: workflow.dictionaries refuses another.
        if problems.is_empty() {
            change_dictionary(case, &d, r, out);
        }
        // The patches against the mesh, where the region has one.
        let Some(mesh) = cr.patches.as_ref() else { continue };
        for p in &r.patches {
            if !mesh.iter().any(|m| m.name == p.name) {
                out.push(
                    Diagnostic::new(
                        Level::Warning,
                        CODE,
                        PATH,
                        format!("patch {} of region {} is not in its mesh", p.name, r.name),
                    )
                    .region(&r.name)
                    .patch(&p.name),
                );
            }
        }
        for m in mesh {
            if m.kind != "empty" && !m.kind.starts_with("processor") && !r.patches.iter().any(|p| p.name == m.name) {
                out.push(
                    Diagnostic::new(
                        Level::Info,
                        CODE,
                        PATH,
                        format!("patch {} of region {} is not in the description", m.name, r.name),
                    )
                    .region(&r.name)
                    .patch(&m.name),
                );
            }
        }
    }
    for cr in &case.regions {
        if cr.kind != RegionKind::Single && d.region(&cr.name).is_none() {
            out.push(
                Diagnostic::new(Level::Warning, CODE, PATH, format!("region {} is not in the description", cr.name))
                    .region(&cr.name),
            );
        }
    }
    features(case, &d, out);
    if problems.is_empty() {
        create_patch(case, &d, out);
        topo_set(case, &d, out);
        view_factors(case, &d, out);
        fields(case, &d, out);
    }
}

/// `workflow.fields`: the start time's field files of each described region against its
/// patches: those a file has no entry for (of their own or of a group), and what
/// `workflow.dictionaries` gives each ([`umcf_model::field_entries`]). A region with
/// `0.orig/<region>` is left out: `workflow.dictionaries` edits that, which isn't read here, and
/// the scripts copy it to the start time. So is a file whose entries by pattern, `#include` or
/// `$macro` may give a patch one (`bc.missing` says what it can of them).
fn fields(case: &Case, d: &Description, out: &mut Vec<Diagnostic>) {
    use umcf_model::field_entries::{self as fe, Source};
    if case.fields_pending {
        return;
    }
    for r in d.regions.iter().filter(|r| !r.patches.is_empty()) {
        if case.exists(&format!("0.orig/{}", r.name)) == Some(true) {
            continue;
        }
        let Some(cr) = case.region(&r.name) else { continue };
        let mesh = cr.patches.clone().unwrap_or_default();
        // Each meshed patch's type and groups, and every name an entry may have (described,
        // meshed, a group of either), worked out once for the region's fields.
        let by_name: std::collections::HashMap<&str, fe::Meshed> = mesh
            .iter()
            // A name given twice (a broken boundary): its first, as the other checks take it.
            .rev()
            .map(|m| {
                (m.name.as_str(), fe::Meshed { kind: m.kind.clone(), groups: umcf_model::patch_groups(&mesh, &m.name) })
            })
            .collect();
        let meshed = |p: &str| by_name.get(p).cloned();
        let mut known: HashSet<String> = r.patches.iter().map(|p| p.name.clone()).collect();
        for p in &r.patches {
            known.extend(fe::typed(r, p, &meshed).groups);
        }
        for (name, m) in &by_name {
            known.insert((*name).to_string());
            known.extend(m.groups.iter().cloned());
        }
        for f in &cr.fields {
            // A table or another file without boundaryField (not a field), an editor's backup
            // (`T~`) or one too large to edit: workflow.dictionaries passes them over.
            if f.too_big || f.name.ends_with('~') || f.path.ends_with("~.gz") {
                continue;
            }
            let Some(bcs) = f.bcs.as_ref().filter(|_| f.boundary_field || f.indirect) else { continue };
            let keys: Vec<fe::Key> = bcs
                .iter()
                .map(|b| fe::Key {
                    name: b.patch.clone(),
                    pattern: b.pattern,
                    // What the entry holds isn't kept here: only its type and data lists tell
                    // whether workflow.dictionaries may copy it (its notes name the others). One
                    // without a type (not a dictionary, or one from a macro) is taken as not.
                    copy: (!b.lists && b.kind.as_deref().is_some_and(|k| !k.starts_with('$')))
                        .then(|| fe::Copy { kind: b.kind.clone(), text: String::new() }),
                })
                .collect();
            // An internalField given by a `$macro` isn't followed here: taken as not uniform, as
            // workflow.dictionaries takes one it can't follow (it may give such a patch one). None
            // in the file (one an `#include` brings, else none at all): not uniform either.
            let nonuniform =
                f.internal_size.is_some() || f.internal.as_deref().is_none_or(|v| v.trim().starts_with('$'));
            let file = fe::File { keys, indirect: f.indirect, nonuniform };
            let m = fe::missing(&f.name, r, &file, &meshed);
            let keys = file.keys;
            // Entries of patches neither described nor meshed (nor a group): left, OpenFOAM
            // passes them over. Only told for a meshed region (without the mesh a key may be a
            // group's).
            let stale: Vec<&str> = if cr.patches.is_some() {
                keys.iter().filter(|k| !k.pattern && !known.contains(&k.name)).map(|k| k.name.as_str()).collect()
            } else {
                Vec::new()
            };
            if m.add.is_empty() && stale.is_empty() {
                continue;
            }
            let given: Vec<&str> =
                m.add.iter().filter(|(_, s)| !matches!(s, Source::None(_))).map(|(p, _)| p.as_str()).collect();
            let mut parts = Vec::new();
            if !given.is_empty() {
                parts.push(format!(
                    "{} {}: workflow.dictionaries gives {} one where it can (another patch's of the role and kind of patch copied, the role's when the file has none, a constraint type its own; its notes name those whose role's entries can't be copied)",
                    if given.len() == 1 { "patch" } else { "patches" },
                    given.join(", "),
                    if given.len() == 1 { "it" } else { "each" }
                ));
            }
            // The others, by why.
            let mut whys: Vec<(&fe::Why, Vec<&str>)> = Vec::new();
            for (p, s) in &m.add {
                if let Source::None(w) = s {
                    match whys.iter_mut().find(|(x, _)| *x == w) {
                        Some((_, ps)) => ps.push(p),
                        None => whys.push((w, vec![p.as_str()])),
                    }
                }
            }
            for (w, ps) in whys {
                parts.push(format!(
                    "{} {} ({}): give {} one by hand",
                    if ps.len() == 1 { "patch" } else { "patches" },
                    ps.join(", "),
                    fe::why(w),
                    if ps.len() == 1 { "it" } else { "each" }
                ));
            }
            let mut message =
                if parts.is_empty() { String::new() } else { format!("no entry for described {}", parts.join("; ")) };
            if !stale.is_empty() {
                if !message.is_empty() {
                    message.push_str("; ");
                }
                message.push_str(&format!(
                    "{} for {} {} neither described nor in the mesh (left: OpenFOAM passes {} over; workflow.import describes a patch, or take {} out by hand)",
                    if stale.len() == 1 { "an entry" } else { "entries" },
                    if stale.len() == 1 { "patch" } else { "patches" },
                    stale.join(", "),
                    if stale.len() == 1 { "it" } else { "them" },
                    if stale.len() == 1 { "it" } else { "them" }
                ));
            }
            out.push(Diagnostic::new(Level::Warning, FIELDS, &f.path, message).region(&r.name).field(&f.name));
        }
    }
}

/// `workflow.view-factors`: the radiation region's `viewFactorsDict` against what
/// `workflow.dictionaries` writes from its patches ([`umcf_model::view_factors`]): one that
/// can't be written (a name that isn't plain), one missing or that doesn't load, one umcfGui
/// wrote that isn't what it writes now, and the case's own whose patches' numbers aren't the
/// description's, or that can't be edited in place. A region not described, or without patches
/// yet, is left to `workflow.dictionaries`' note; without a version the dictionary isn't
/// compared. Only run when the description reads without problems (numbers out of range are
/// one, under `workflow.description`).
fn view_factors(case: &Case, d: &Description, out: &mut Vec<Diagnostic>) {
    use umcf_model::view_factors as vf;
    // Another region's patches with viewFactors (radiation moved or taken out): not read.
    for r in d.regions.iter().filter(|r| Some(r.name.as_str()) != vf::region(d)) {
        let given: Vec<&str> = r.patches.iter().filter(|p| p.view_factors.is_some()).map(|p| p.name.as_str()).collect();
        if !given.is_empty() {
            out.push(
                Diagnostic::new(
                    Level::Warning,
                    VIEW,
                    PATH,
                    format!(
                        "region {}: viewFactors of {} {} aren't read, as it isn't the radiation region{}: workflow.patch with viewFactors null takes them away",
                        r.name,
                        if given.len() == 1 { "patch" } else { "patches" },
                        given.join(", "),
                        vf::region(d).map_or_else(|| " (there is none)".to_string(), |x| format!(" ({x} is)"))
                    ),
                )
                .region(&r.name),
            );
        }
    }
    let Some(name) = vf::region(d) else { return };
    if d.region(name).is_none_or(|r| r.patches.is_empty()) {
        return;
    }
    let Some(version) = d.version.or(case.layout.version) else { return };
    let path = vf::path(name, version);
    let warn = |at: &str, m: String| Diagnostic::new(Level::Warning, VIEW, at, m).region(name);
    let (want, entries) = match (vf::dict(d, version, vf::sky(case, name)), vf::entries(d)) {
        (Ok(t), Ok((_, e))) => (t, e),
        (Err(e), _) | (_, Err(e)) => {
            out.push(warn(
                PATH,
                format!("region {name}: its viewFactorsDict can't be written from the description: {e}"),
            ));
            return;
        }
    };
    let message = match case.dict(&path) {
        None if case.exists(&path) == Some(true) => {
            "doesn't load as a dictionary (or is a directory): workflow.dictionaries can't write it until it is mended or removed".to_string()
        }
        None if case.exists(&path).is_none() => {
            "whether it is there isn't known (the case is too large to list, or its directory couldn't be listed): workflow.dictionaries writes it if it isn't there, and leaves one that doesn't load".to_string()
        }
        None => format!(
            "not there: faceAgglomerate stops without it {}; workflow.dictionaries writes it from the patches of region {name}",
            if matches!(version, umcf_core::OfVersion::V8) { "when the scripts don't give it another file (umcfGui's don't)" } else { "when the scripts give it this file (as umcfGui's do)" }
        ),
        Some(doc) => {
            let have = doc.to_string();
            if blocks::untouched(&have) {
                if have == want {
                    return;
                }
                format!(
                    "written by umcfGui otherwise than it writes region {name}'s now (other patches or numbers, another gravity, another OpenFOAM version, or an older umcfGui): workflow.dictionaries writes it again"
                )
            } else {
                match vf::edit(&have, &entries) {
                    Ok(new) if new == have => return,
                    Ok(_) => {
                        let off: Vec<&str> = entries
                            .iter()
                            .filter(|(p, a)| vf::read(doc, p) != Some(*a))
                            .map(|(p, _)| p.as_str())
                            .collect();
                        let shown: Vec<&str> = off.iter().take(MAX_SAID).copied().collect();
                        format!(
                            "the numbers of {} {}{} aren't those of the description (viewFactors, else the role's): workflow.dictionaries sets them in place",
                            if off.len() == 1 { "patch" } else { "patches" },
                            shown.join(", "),
                            if off.len() > shown.len() { ", …" } else { "" }
                        )
                    }
                    Err(why) => format!(
                        "workflow.dictionaries can't set the patches' numbers in it: {why}: mend it by hand"
                    ),
                }
            }
        }
    };
    out.push(warn(&path, message));
}

/// `workflow.topo-set`: each file that makes cell zones the description's steps and splits read
/// (`system/<region>/topoSetDict`, OpenFOAM-8's `setSet` batch, a split's `topoSet -dict`),
/// against what `workflow.dictionaries` writes from the regions' `zones`
/// ([`umcf_model::topo_set`]): one that can't be written, one missing or that doesn't read, one
/// umcfGui wrote that isn't what it writes now, and the case's own where it makes the zones
/// otherwise ([`umcf_model::topo_set::differences`]) or holds what the zones can't say; and a
/// region with zones that no file makes.
fn topo_set(case: &Case, d: &Description, out: &mut Vec<Diagnostic>) {
    use umcf_model::topo_set as ts;
    let Some(version) = d.version.or(case.layout.version) else { return };
    let targets = match ts::targets(d, version, None) {
        Ok(t) => t,
        Err(e) => {
            out.push(Diagnostic::new(
                Level::Warning,
                TOPO,
                PATH,
                format!("the topoSetDicts and setSet batches can't be written from the description: {e}"),
            ));
            return;
        }
    };
    for (r, zones) in ts::unmade(d) {
        out.push(
            Diagnostic::new(
                Level::Warning,
                TOPO,
                PATH,
                format!(
                    "region {r}: {} {} made by no file: its steps run neither topoSet nor setSet, and no region is split from it by {}",
            if zones.len() == 1 { "zone" } else { "zones" },
            zones.join(", "),
            if zones.len() == 1 { "it" } else { "them" }
                ),
            )
            .region(&r),
        );
    }
    let case_regions: Vec<String> = case.regions.iter().map(|r| r.name.clone()).collect();
    // A zone file on the path of another dictionary the description writes.
    let generated = ts::other_dictionaries(d);
    for (path, batch) in ts::zone_files(d, version).into_iter().filter(|(p, _)| generated.contains(p)) {
        out.push(Diagnostic::new(
            Level::Warning,
            TOPO,
            &path,
            format!(
                "{} reads it for cell zones, and another step reads it as its dictionary, which workflow.dictionaries writes: give each its own file (workflow.dictionaries refuses until then)",
                if batch { "setSet" } else { "topoSet" }
            ),
        ));
    }
    for (split, of, file) in ts::unsplit(d) {
        let readers = ts::readers(d, version, &file);
        let steps = if readers.is_empty() {
            String::new()
        } else {
            format!(", nor for the steps of region {} reading it too", readers.join(", "))
        };
        out.push(
            Diagnostic::new(
                Level::Warning,
                TOPO,
                &file,
                format!(
                    "region {split} is split from region {of} by a cell zone region {of} doesn't describe: workflow.dictionaries doesn't write this file for the split{steps} (workflow.import reads the zones, or workflow.zone describes them)"
                ),
            )
            .region(&split),
        );
    }
    for t in &targets {
        let regions = t.regions.join(", ");
        let whose = if t.regions.len() == 1 { "region" } else { "regions" };
        let tool = if t.batch { "setSet" } else { "topoSet" };
        let message = match (case.text(&t.path), ts::unread(&t.path, &case_regions)) {
            (_, Some(why)) => format!(
                "{tool} reads it, but {why}: workflow.dictionaries leaves it as it is (give {tool} a file such as system/{}/{})",
                t.owner,
                if t.batch { "setset.batch" } else { "topoSetDict" }
            ),
            (None, None) if case.exists(&t.path) == Some(true) => format!(
                "isn't read (too large, not text, a directory, unreadable, or past what the case keeps of such files), and {tool} reads it: workflow.dictionaries leaves it as it is"
            ),
            (None, None) if case.exists(&t.path).is_none() => format!(
                "not read, and whether it is there isn't known (the case has more files than umcfGui lists, or a directory couldn't be listed): {tool} reads it; workflow.dictionaries writes it if it isn't there, and leaves one that is"
            ),
            (None, None) => format!(
                "not there, and {tool} reads it for {whose} {regions}: workflow.dictionaries writes it from the zones of region {}",
                t.owner
            ),
            (Some(have), None) => {
                // Making just the zones described, in their order (umcfGui's with a comment
                // added, or the case's own): as described already, kept as it is.
                if have == ts::text(t) || ts::read(t, &have).is_ok_and(|z| z == *t.zones) {
                    continue;
                }
                let split_only = !t.regions.contains(&t.owner);
                let another = blocks::untouched(&have) && ts::read(t, &have).is_err();
                let split_extra = split_only
                    && !blocks::untouched(&have)
                    && ts::read(t, &have).is_ok_and(|z| z.iter().any(|z| !t.zones.contains(z)));
                if (another || split_extra)
                    && let Some(why) = ts::left(t, Some(&have), true, &case_regions)
                {
                    format!("{tool} reads it, and {why}")
                } else if blocks::untouched(&have) {
                    format!(
                        "written by umcfGui otherwise than it writes the zones of region {} now (other zones, or an older umcfGui): workflow.dictionaries writes it again",
                        t.owner
                    )
                } else {
                    match ts::read(t, &have) {
                        Err(why) if why == ts::NO_ACTIONS => format!(
                            "the case's own has {why}: workflow.dictionaries with replace writes it from the zones of region {}",
                            t.owner
                        ),
                        Err(why) => format!(
                            "the case's own holds what the description can't ({why}), which workflow.dictionaries leaves as it is: describe the zones of region {} with workflow.zone, or mend the file by hand",
                            t.owner
                        ),
                        Ok(there) if there.iter().any(|z| !t.zones.iter().any(|w| w.name == z.name)) => {
                            let extra: Vec<&str> = there
                                .iter()
                                .filter(|z| !t.zones.iter().any(|w| w.name == z.name))
                                .map(|z| z.name.as_str())
                                .collect();
                            format!(
                                "the case's own makes {} {}{}, which the description of region {} doesn't describe, so workflow.dictionaries leaves it as it is: workflow.zone describes {}, or workflow.import with replace reads them all",
                                if extra.len() == 1 { "the zone" } else { "the zones" },
                                extra.iter().take(10).copied().collect::<Vec<_>>().join(", "),
                                if extra.len() > 10 { format!(", … ({})", extra.len()) } else { String::new() },
                                t.owner,
                                if extra.len() == 1 { "it" } else { "them" }
                            )
                        }
                        Ok(there) => {
                            let diff = ts::differences(&there, &t.zones);
                            let Some(first) = diff.first() else { continue };
                            let more = match diff.len() {
                                1 => String::new(),
                                n => format!(", and {} more", n - 1),
                            };
                            format!(
                                "the case's own makes the zones otherwise than the description of region {} does ({first}{more}): workflow.dictionaries with replace writes it from the description (the one there is kept in the backup when the case is saved)",
                                t.owner
                            )
                        }
                    }
                }
            }
        };
        let mut diag = Diagnostic::new(Level::Warning, TOPO, &t.path, message);
        if let [only] = t.regions.as_slice() {
            diag = diag.region(only);
        }
        out.push(diag);
    }
}

/// `workflow.create-patch`: each `createPatchDict` the description's meshes and steps read
/// (`createPatch -region`'s own, and `system/createPatchDict` of the regions meshed with
/// `createPatch` in `constant/polyMesh`), against what `workflow.dictionaries` writes from the
/// patches' `from` and roles ([`umcf_model::create_patch`]): one that can't be written, one
/// missing or that doesn't load, one umcfGui wrote that isn't what it writes now, and the
/// case's own where it makes the patches otherwise, as [`umcf_model::create_patch::differences`]
/// says.
fn create_patch(case: &Case, d: &Description, out: &mut Vec<Diagnostic>) {
    use umcf_model::create_patch as cp;
    let Some(version) = d.version.or(case.layout.version) else { return };
    let targets = match cp::targets(d, None) {
        Ok(t) => t,
        Err(e) => {
            out.push(Diagnostic::new(
                Level::Warning,
                CREATE,
                PATH,
                format!("the createPatchDicts can't be written from the description: {e}"),
            ));
            return;
        }
    };
    for t in &targets {
        let regions = t.regions.join(", ");
        let whose = if t.regions.len() == 1 { "region" } else { "regions" };
        let message = match case.dict(&t.path) {
            None if case.exists(&t.path) == Some(true) => {
                "doesn't load as a dictionary (or is a directory): workflow.dictionaries can't write it until it is mended or removed".to_string()
            }
            None if case.exists(&t.path).is_none() => {
                "not loaded, and whether it is there isn't known (the case lists more files than are read): createPatch reads it".to_string()
            }
            None => format!("not there, and createPatch reads it: workflow.dictionaries writes it from the patches of {whose} {regions}"),
            Some(doc) => {
                let have = doc.to_string();
                if have == cp::dict(t, version) {
                    continue;
                }
                if blocks::untouched(&have) {
                    format!(
                        "written by umcfGui otherwise than it writes {whose} {regions}'s now (other patches made, roles, another OpenFOAM version, or an older umcfGui): workflow.dictionaries writes it again"
                    )
                } else {
                    let diff = cp::differences(&doc.root, &t.made, version);
                    let kept = cp::kept(&doc.root, &t.made, version);
                    let Some(first) = diff.first() else {
                        // The same patches, but more the description can't hold: said, as
                        // workflow.dictionaries leaves it as it is.
                        if !kept.is_empty() {
                            let mut diag = Diagnostic::new(
                                Level::Warning,
                                CREATE,
                                &t.path,
                                format!(
                                    "the case's own shows no difference from the patches the description of {whose} {regions} makes (what a macro or directive gives isn't compared), but holds what it can't ({}), which workflow.dictionaries leaves as it is: describe it (workflow.patch) or mend the file by hand",
                                    cp::summary(&kept)
                                ),
                            );
                            if let [only] = t.regions.as_slice() {
                                diag = diag.region(only);
                            }
                            out.push(diag);
                        }
                        continue;
                    };
                    let more = match diff.len() {
                        1 => String::new(),
                        n => format!(", and {} more", n - 1),
                    };
                    // What the description can't hold isn't written over: said how to keep it.
                    let fix = if kept.is_empty() {
                        "workflow.dictionaries with replace writes it from the description (the one there is kept in the backup when the case is saved)"
                    } else {
                        "it holds what the description can't, which workflow.dictionaries doesn't write over: give the patches their from (and type) with workflow.patch, or mend the file by hand"
                    };
                    format!(
                        "the case's own makes the patches otherwise than the description of {whose} {regions} does ({first}{more}): {fix}"
                    )
                }
            }
        };
        let mut diag = Diagnostic::new(Level::Warning, CREATE, &t.path, message);
        if let [only] = t.regions.as_slice() {
            diag = diag.region(only);
        }
        out.push(diag);
    }
}

/// Whether the `snappyHexMeshDict` `root` holds what the entry `sn` of region `r` does, read
/// as `workflow.import` reads it (the solids, which only the surfaces' files tell, aside), with
/// the cutting surfaces' patch types its roles give: `Some` with the number of its parts the
/// entry can't hold (lost when `mesh.snappy` writes it with `replace`) when it does.
fn holds(
    root: &umcf_foam_dict::Dict,
    path: &str,
    sn: &umcf_model::snappy::Snappy,
    r: &RegionDesc,
    version: Option<umcf_core::OfVersion>,
) -> Option<usize> {
    let (mut got, left) = umcf_model::snappy_import::import(root, path, version).ok()?;
    let mut want = sn.clone();
    for s in got.surfaces.iter_mut().chain(want.surfaces.iter_mut()) {
        s.solids.clear();
    }
    // The default expansion, given or not, is the same.
    for x in [&mut got, &mut want] {
        if x.expansion == Some(umcf_model::snappy::EXPANSION) {
            x.expansion = None;
        }
    }
    if got != want {
        return None;
    }
    // Each cutting surface's patch types, as snappyHexMesh gives them.
    if umcf_model::snappy_import::single_region_off(root) {
        return None;
    }
    let type_of = blocks::type_lookup(r);
    for s in sn.surfaces.iter().filter(|s| s.mode == umcf_model::snappy::Mode::Cut) {
        let there = umcf_model::snappy_import::PatchTypes::read(root, &s.name);
        for (i, patch) in s.patches().iter().enumerate() {
            let solid = s.solids.get(i).map(String::as_str);
            if there.of(solid) != type_of(patch) {
                return None;
            }
        }
    }
    // Each note is something the entry doesn't hold.
    Some(left.len())
}

/// `system/surfaceFeaturesDict` against the regions' snappy entries: it lists each surface
/// whose feature edges one asks for, as `mesh.snappy` writes it.
fn features(case: &Case, d: &Description, out: &mut Vec<Diagnostic>) {
    // What can't be told (a region's own dictionary reading .eMesh files of no surface it
    // names) isn't held against the dictionary: mesh.snappy leaves it as it is then.
    let needs = umcf_model::snappy_import::feature_needs(case, d);
    let files = needs.files;
    if files.is_empty() || !needs.unread.is_empty() {
        return;
    }
    let at = sn::FEATURES_DICT;
    let message = match case.dict(at) {
        None if case.exists(at) == Some(true) => {
            "doesn't load as a dictionary: surfaceFeatures can't make the .eMesh files the snappy entries (and the regions' own snappyHexMeshDicts) ask for"
                .to_string()
        }
        None => format!(
            "not there, but the snappy entries (or a region's own snappyHexMeshDict) ask for the features of {}: mesh.snappy writes it (with replace when a region's snappyHexMeshDict is the case's own)",
            files.join(", ")
        ),
        Some(doc) => {
            let have = doc.to_string();
            if have == sn::features_dict(&files) {
                return;
            }
            if blocks::untouched(&have) {
                "written by umcfGui from other snappy entries than now: mesh.snappy writes it again".to_string()
            } else {
                let listed = sn::features_listed(&doc.root);
                let missing: Vec<&str> =
                    files.iter().filter(|f| !listed.contains(f.as_str())).map(String::as_str).collect();
                if missing.is_empty() {
                    return;
                }
                format!(
                    "edited by hand or not written by umcfGui, and doesn't list {}, whose features the snappy entries (or a region's own snappyHexMeshDict) ask for: surfaceFeatures makes no .eMesh for them (mesh.snappy with replace writes it)",
                    blocks::list_some(&missing)
                )
            }
        }
    };
    out.push(Diagnostic::new(Level::Warning, SNAPPY, at, message));
}

fn kind(k: RegionKind) -> &'static str {
    match k {
        RegionKind::Fluid => "fluid",
        RegionKind::Solid => "solid",
        RegionKind::Vegetation => "vegetation",
        RegionKind::Single => "the only region",
    }
}

/// A solid's materials against its `transportProperties`: each named there with the same
/// model, and each of the case's in the description; a model the solver doesn't have.
fn materials(case: &Case, r: &RegionDesc, out: &mut Vec<Diagnostic>) {
    // Another kind in the case is said already; its files are not a solid's.
    let case_kind = case.region(&r.name).map(|c| c.kind);
    if r.kind != RegionKind::Solid || case_kind.is_some_and(|k| k != RegionKind::Solid && k != RegionKind::Single) {
        return;
    }
    let diag = |level, message: String| Diagnostic::new(level, CODE, PATH, message).region(&r.name);
    let file = materials_file(&r.name);
    let case_list = case_materials(case, &r.name);
    // Maps and sets, not scans: both files may name very many materials. The case's first
    // entry of a name is the one compared, as the solver meets it first.
    let mut first: HashMap<&str, &CaseMaterial> = HashMap::new();
    let mut pairs: HashSet<(&str, &str)> = HashSet::new();
    for c in case_list.iter().flat_map(|(l, _)| l) {
        first.entry(c.name.as_str()).or_insert(c);
        if let Some(model) = &c.model {
            pairs.insert((c.name.as_str(), model.as_str()));
        }
    }
    let described: HashSet<&str> = r.materials.iter().map(|m| m.name.as_str()).collect();
    // A model the solver doesn't have, for the case's version. One the case's file gives as
    // well is the case check's to judge (`model.unknown`), not said twice.
    let cat = umcf_schema::catalog::catalog();
    let family = cat.families.iter().find(|f| f.selector == Some("buildingMaterialModel")).map(|f| f.base);
    let libs = case.dict("system/controlDict").is_some_and(|d| d.get(&["libs"]).is_some());
    for m in &r.materials {
        let Some(model) = &m.model else { continue };
        let in_case = pairs.contains(&(m.name.as_str(), model.as_str()));
        let Some(family) = family.filter(|_| !in_case) else { continue };
        let known = match (cat.find(family, model), case.layout.version) {
            (Some(t), Some(v)) => t.in_version(v),
            (Some(_), None) => true,
            (None, _) => false,
        };
        if !known {
            let version = case.layout.version.map(|v| format!(" for {v}")).unwrap_or_default();
            let also = if libs { " (unless one of the libraries in controlDict's `libs` adds it)" } else { "" };
            out.push(diag(
                Level::Warning,
                format!(
                    "material {} of region {}: {family} `{model}` is not one the solver has{version}{also}",
                    m.name, r.name
                ),
            ));
        }
    }
    let Some((listed, all)) = &case_list else {
        if !r.materials.is_empty() {
            out.push(diag(Level::Warning, format!("region {}: its materials are not listed in {file}", r.name)));
        }
        return;
    };
    for m in &r.materials {
        match first.get(m.name.as_str()) {
            // A list not read whole may name it otherwise.
            None if *all => out.push(diag(
                Level::Warning,
                format!("material {} of region {} is not in the buildingMaterials of {file}", m.name, r.name),
            )),
            None => {}
            Some(c) => {
                if let (Some(a), Some(b)) = (&m.model, &c.model)
                    && a != b
                {
                    out.push(diag(
                        Level::Warning,
                        format!("material {} of region {} is {a}, {file} has it {b}", m.name, r.name),
                    ));
                }
            }
        }
    }
    // Once a name, however often the case lists it.
    let mut said: HashSet<&str> = HashSet::new();
    for c in listed {
        if !described.contains(c.name.as_str()) && said.insert(c.name.as_str()) {
            out.push(diag(
                Level::Info,
                format!("material {} of region {} ({file}) is not in the description", c.name, r.name),
            ));
        }
    }
}

/// Where a side of a grid of blocks is, seen from the gravity: around, on the ground, on top,
/// or around the missing blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Around,
    Ground,
    Top,
    Missing,
}

/// Whether a patch of `role` belongs at `place`: an inlet, outlet or side around, the top on
/// top, the ground (or a solid's bottom) on the ground or around the missing blocks, the sky
/// around or on top; a coupled patch or a solid's interior anywhere; the canopy nowhere (it is
/// no face of the blocks).
fn fits(place: Place, role: Role) -> bool {
    match role {
        Role::Inlet | Role::Outlet | Role::Side => place == Place::Around,
        Role::Top => place == Place::Top,
        Role::Ground | Role::Bottom => matches!(place, Place::Ground | Place::Missing),
        Role::Sky => matches!(place, Place::Around | Place::Top),
        Role::Coupled | Role::Interior => true,
        Role::Canopy => false,
    }
}

/// The most warnings of one kind said one by one for a region's blocks.
const MAX_SAID: usize = 20;

/// A region's box: one without blocks to make, problems of its own, surfaces the case doesn't
/// have.
fn mesh_box(case: &Case, r: &RegionDesc, out: &mut Vec<Diagnostic>) {
    let Some(b) = &r.mesh_box else { return };
    let name = &r.name;
    let warn = |m: String| Diagnostic::new(Level::Warning, BLOCKS, PATH, m).region(name);
    if r.blocks.is_none() {
        out.push(warn(format!(
            "region {name} has a box but no blocks: mesh.box makes them from it (with region {name})"
        )));
    }
    for (at, m) in b.problems() {
        out.push(warn(format!("region {name}, box/{at}: {m}")));
    }
    let put: HashSet<&str> = case.put_paths().collect();
    let gone: Vec<&str> = b
        .surfaces
        .iter()
        .map(String::as_str)
        .filter(|s| {
            let rel = format!("constant/triSurface/{s}");
            case.exists(&rel) == Some(false) && !put.contains(rel.as_str())
        })
        .collect();
    if !gone.is_empty() {
        out.push(warn(format!(
            "region {name}: the box is around surfaces the case doesn't have in constant/triSurface: {}",
            umcf_model::blocks::list_some(&gone)
        )));
    }
}

/// A region split from another by a cell zone: the other built before it, the zone named and
/// made by the dictionary, neither the zone nor the part outside it a region's name (the
/// scripts' clean-up removes their directories).
fn split(case: &Case, d: &Description, r: &RegionDesc, out: &mut Vec<Diagnostic>) {
    let Some(MeshBuild::Split(sp)) = &r.mesh else { return };
    let name = &r.name;
    let warn = |path: &str, m: String| Diagnostic::new(Level::Warning, SPLIT, path, m).region(name);
    let before = d.regions.iter().take_while(|x| x.name != *name).find(|x| x.name == sp.of);
    match before {
        Some(o) if o.mesh.is_some() => {}
        Some(_) => out.push(warn(
            PATH,
            format!("region {name} is split from {}, whose mesh the description doesn't build", sp.of),
        )),
        None if d.region(&sp.of).is_some() => out.push(warn(
            PATH,
            format!(
                "region {name} is split from {}, which comes after it: list {} first, its mesh is copied",
                sp.of, sp.of
            ),
        )),
        None => out.push(warn(
            PATH,
            format!("region {name} is split from {}, which is not a region of the description", sp.of),
        )),
    }
    let Some(zone) = sp.zone.as_deref() else {
        out.push(warn(
            PATH,
            format!("region {name}: the cell zone it is split by isn't named (mesh.split): no script splits it"),
        ));
        return;
    };
    for (n, what) in [(zone, "the zone"), (SPLIT_REST, "the part outside the zone")] {
        if d.region(n).is_some() || case.region(n).is_some() {
            out.push(warn(
                PATH,
                format!("region {name}: {what} is named {n}, as a region: the split's clean-up would remove that region's directories, so no script is written"),
            ));
        }
    }
    if let Some(n) = d
        .regions
        .iter()
        .map(|x| x.name.as_str())
        .chain(case.regions.iter().map(|x| x.name.as_str()))
        .find(|n| part_name(n))
    {
        out.push(warn(
            PATH,
            format!("region {name}: a region is named {n}, as splitMeshRegions names the parts outside the zone: no script splits it"),
        ));
    }
    match case.dict(&sp.dict) {
        Some(doc) => {
            if zones_told(doc).is_none() {
                out.push(warn(
                    &sp.dict,
                    format!("region {name}: which cell zones this topoSetDict makes can't be told (#include or a macro): no script splits it; write its actions out"),
                ));
            }
            let made = zones_made(doc);
            let others: Vec<&str> = made.iter().map(String::as_str).filter(|z| *z != zone).collect();
            if !others.is_empty() {
                out.push(warn(
                    &sp.dict,
                    format!("region {name} is split by the cell zone {zone}, but this topoSetDict makes others too ({}): splitMeshRegions would split them off as well, writing their meshes to constant/<zone>, so no script splits it", others.join(", ")),
                ));
            }
            if !made.iter().any(|z| z == zone) {
                let has = if made.is_empty() { "none".to_string() } else { made.join(", ") };
                out.push(warn(
                    &sp.dict,
                    format!("region {name} is split by the cell zone {zone}, which this topoSetDict doesn't make (its cellZoneSet actions: {has})"),
                ));
            }
        }
        None if case.exists(&sp.dict) == Some(true) => out.push(warn(
            &sp.dict,
            format!("region {name} is split by a zone this file makes, but it doesn't load as a dictionary"),
        )),
        None => out.push(warn(
            PATH,
            format!("region {name} is split by a zone {} makes, which the case doesn't have", sp.dict),
        )),
    }
}

/// A region's blocks: what is wrong with the grid, the patches it names against the region's,
/// and its `blockMeshDict` against it (stale, edited by hand, missing).
fn blocks(case: &Case, r: &RegionDesc, out: &mut Vec<Diagnostic>) {
    let Some(grid) = &r.blocks else { return };
    let name = &r.name;
    let warn = |path: &str, m: String| Diagnostic::new(Level::Warning, BLOCKS, path, m).region(name);
    if r.mesh.is_none() {
        out.push(warn(
            PATH,
            format!("region {name} has blocks but no mesh: give it mesh blocks; (or the steps that build it) for them to be meshed"),
        ));
    }
    let problems = grid.problems();
    for (at, m) in &problems {
        let at = if at.is_empty() { "blocks".to_string() } else { format!("blocks/{at}") };
        out.push(warn(PATH, format!("region {name}, {at}: {m}")));
    }
    // The patches it names: the region's, in a place their role fits.
    let (ground, top, by_g) = umcf_model::blocks::ground_and_top(case, name);
    let gravity = if by_g { "" } else { " (no g: z taken as up)" };
    let place = |side: Side| match side {
        Side::Missing => Place::Missing,
        s if s == ground => Place::Ground,
        s if s == top => Place::Top,
        _ => Place::Around,
    };
    // Each patch where it owns a face once the single faces have taken theirs: a side's patch
    // whose every face went to another isn't on that side.
    let all = grid.boundary();
    let mut pairs: HashSet<(Side, &str)> = HashSet::new();
    let named: Vec<(Side, &str)> =
        all.values().filter_map(|(c, n)| n.map(|n| (*c, n))).filter(|p| pairs.insert(*p)).collect();
    let described: HashMap<&str, Option<Role>> = r.patches.iter().map(|p| (p.name.as_str(), p.role)).collect();
    let unknown: Vec<&str> = grid.patch_names().into_iter().filter(|n| !described.contains_key(n)).collect();
    for n in unknown.iter().take(MAX_SAID) {
        out.push(
            warn(
                PATH,
                format!("region {name}, blocks: patch {n} is not one of the region's patches in the description"),
            )
            .patch(n),
        );
    }
    if unknown.len() > MAX_SAID {
        out.push(warn(
            PATH,
            format!(
                "region {name}, blocks: and {} more patches the description doesn't list",
                unknown.len() - MAX_SAID
            ),
        ));
    }
    let mut misfits: HashSet<(&str, Side)> = HashSet::new();
    let mut said = 0usize;
    for (side, n) in named {
        if n == DEFAULT_FACES || misfits.contains(&(n, side)) {
            continue;
        }
        let Some(Some(role)) = described.get(n).copied() else { continue };
        let at = place(side);
        if !fits(at, role) {
            misfits.insert((n, side));
            said += 1;
            if said > MAX_SAID {
                continue;
            }
            let where_ = match at {
                Place::Missing => "around the missing blocks".to_string(),
                Place::Ground if side != Side::Ground => {
                    format!("on the {} side, the ground (by the gravity)", side.name())
                }
                Place::Top if side != Side::Top => format!("on the {} side, the top (by the gravity)", side.name()),
                Place::Around if matches!(side, Side::Ground | Side::Top) => {
                    format!("on the {} side, a side (by the gravity)", side.name())
                }
                _ => format!("on the {} side", side.name()),
            };
            out.push(
                warn(
                    PATH,
                    format!(
                        "region {name}, blocks: patch {n} is {where_}, where its role ({}) doesn't fit{gravity}",
                        role.name()
                    ),
                )
                .patch(n),
            );
        }
    }
    if said > MAX_SAID {
        out.push(warn(
            PATH,
            format!("region {name}, blocks: and {} more patches where their role doesn't fit", said - MAX_SAID),
        ));
    }
    if !problems.is_empty() {
        return;
    }
    let Some((path, state)) = blocks::dict_state(case, r) else { return };
    let message = match state {
        DictState::Same => return,
        DictState::Missing => format!("not there: mesh.block writes it from the blocks of region {name}"),
        DictState::NotLoaded => format!(
            "doesn't load as a dictionary: mesh.block can't write it from the blocks of region {name} until it is mended or removed"
        ),
        DictState::Differs { untouched: true, why, types_only: true } => format!(
            "written by umcfGui from region {name}'s blocks as they are, but a patch's type changed since in the blocks' types or by its role ({why}): mesh.block writes it again, listing the type it changes (one from wall or a constraint type only when its types names the patch)"
        ),
        DictState::Differs { untouched: true, why, types_only: false } => format!(
            "written by umcfGui from other blocks than region {name}'s now ({why}): mesh.block writes it again, listing any patch type it changes"
        ),
        DictState::Differs { untouched: false, why, .. } => format!(
            "not what the blocks of region {name} make ({why}): edited by hand or not written by umcfGui; mesh.block with replace writes it from them, listing any patch type it changes and any patch it drops or adds, and refusing to change a wall or constraint type (symmetryPlane, empty, …) unless the call's types names the patch, or to drop such a patch unless dropPatches names it (the one there is kept in the backup when the case is saved)"
        ),
    };
    out.push(warn(&path, message));
}

/// A region meshed from another's background mesh: that region built before it by steps of its
/// own starting with `blockMesh` (else `workflow.scripts` refuses the scripts), and blocks of its
/// own, which its mesh doesn't read, named.
fn background(case: &Case, d: &Description, r: &RegionDesc, out: &mut Vec<Diagnostic>) {
    let Some(of) = r.mesh.as_ref().and_then(MeshBuild::background) else { return };
    let name = &r.name;
    let warn = |m: String| Diagnostic::new(Level::Warning, BLOCKS, PATH, m).region(name);
    let meshes = d.regions.iter().filter_map(|x| x.mesh.as_ref().map(|m| (x.name.as_str(), m)));
    if let Err(why) = umcf_model::workflow::background_ok(meshes, name, of) {
        out.push(warn(format!("region {name} starts from the background mesh of region {of}: {why}")));
    }
    // The directory it is kept in: not a region's, which the scripts would remove.
    let dir = umcf_model::workflow::background_dir(of);
    if let Some(kept) = dir.strip_prefix("constant/").filter(|k| d.region(k).is_some() || case.region(k).is_some()) {
        out.push(warn(format!(
            "region {name} starts from the background mesh of region {of}, kept in {dir}: the case has a region named {kept}, whose directory the scripts would remove; rename it"
        )));
    }
    if r.blocks.is_some() {
        out.push(warn(format!(
            "region {name} has blocks of its own, but its mesh starts from the background of region {of}: they aren't meshed (mesh.snappy with background null meshes them again)"
        )));
    }
    // The background's patches come into its mesh: listed as its patches, for their roles.
    let listed: HashSet<&str> = r.patches.iter().map(|p| p.name.as_str()).collect();
    let unlisted: Vec<&str> = d
        .region(of)
        .and_then(|x| x.blocks.as_ref())
        .map(|g| {
            let faceless = g.faceless();
            g.patch_names().into_iter().filter(|n| !faceless.contains(n) && !listed.contains(n)).collect()
        })
        .unwrap_or_default();
    if !unlisted.is_empty() {
        out.push(warn(format!(
            "region {name} starts from the background of region {of}, whose blocks' patches its mesh gets, but doesn't list {} among its patches (workflow.patch gives them their roles)",
            blocks::list_some(&unlisted)
        )));
    }
}

/// `workflow.change-dictionary`: the `changeDictionaryDict` of a region whose steps run
/// `changeDictionary`, against what `workflow.dictionaries` writes from the patches' roles and
/// partners ([`umcf_model::coupling`]): one that can't be written (a partner without a role, a
/// name that isn't a plain word or a region's that can't be a directory, ...), one missing or
/// that doesn't load, one umcfGui wrote that isn't what it writes now (other roles or
/// partners, another OpenFOAM version, or an older umcfGui), and the case's own where
/// it differs, or leaves out what would confirm it, as [`umcf_model::coupling::differences`]
/// says for the case's version (a type, the region or patch mapped to or one left out, a
/// sample mode or method the version hasn't, a patch the description doesn't map). The case's
/// own that maps them as the description does, its other settings its own, is fine.
fn change_dictionary(case: &Case, d: &Description, r: &RegionDesc, out: &mut Vec<Diagnostic>) {
    use umcf_model::coupling;
    if !coupling::runs(r) {
        return;
    }
    let name = &r.name;
    let path = coupling::dict_path(name);
    let warn = |at: &str, m: String| Diagnostic::new(Level::Warning, CHANGE, at, m).region(name);
    let Some(version) = d.version.or(case.layout.version) else { return };
    let (want, entries) = match (coupling::dict(d, name, version), coupling::entries(d, name, version)) {
        (Ok(t), Ok(e)) => (t, e),
        (Err(e), _) | (_, Err(e)) => {
            out.push(warn(
                PATH,
                format!("region {name}: its changeDictionaryDict can't be written from the description: {e}"),
            ));
            return;
        }
    };
    let message = match case.dict(&path) {
        None if case.exists(&path) == Some(true) => {
            "doesn't load as a dictionary (or is a directory): workflow.dictionaries can't write it until it is mended or removed".to_string()
        }
        None => format!("not there: workflow.dictionaries writes it from the patches of region {name}"),
        Some(doc) => {
            let have = doc.to_string();
            if have == want {
                return;
            }
            if blocks::untouched(&have) {
                format!(
                    "written by umcfGui otherwise than it writes region {name}'s now (other patch roles or partners, another OpenFOAM version, or an older umcfGui): workflow.dictionaries writes it again"
                )
            } else {
                let diff = coupling::differences(&doc.root, &entries, version);
                let Some(first) = diff.first() else { return };
                format!(
                    "the case's own doesn't map, or isn't known to map, the patches as the description of region {name} does ({first}{}): workflow.dictionaries with replace writes it from the description (the one there is kept in the backup when the case is saved)",
                    match diff.len() {
                        1 => String::new(),
                        n => format!(", and {} more", n - 1),
                    }
                )
            }
        }
    };
    out.push(warn(&path, message));
}

/// A region's `snappy` entry against the case: its own problems, a mesh that doesn't run
/// snappyHexMesh, surfaces the case doesn't have, patches the description doesn't list, feature
/// edges no step makes, and its `snappyHexMeshDict` where it isn't what the entry writes.
/// The surfaces themselves are read by `mesh.snappy`, which checks them before it writes.
fn snappy(case: &Case, d: &Description, r: &RegionDesc, out: &mut Vec<Diagnostic>) {
    use umcf_model::snappy::{Mode, dict_path};
    let Some(sn) = &r.snappy else { return };
    let name = &r.name;
    let warn = |path: &str, m: String| Diagnostic::new(Level::Warning, SNAPPY, path, m).region(name);
    let problems = sn.problems();
    for (at, m) in &problems {
        let at = if at.is_empty() { "snappy".to_string() } else { format!("snappy/{at}") };
        out.push(warn(PATH, format!("region {name}, {at}: {m}")));
    }
    if r.kind == RegionKind::Solid {
        out.push(warn(
            PATH,
            format!("region {name} is a solid: snappyHexMesh doesn't mesh solids here (blocks or extrusion)"),
        ));
    }
    let path = r.mesh.as_ref().and_then(dict_path);
    if path.is_none() {
        out.push(warn(
            PATH,
            format!(
                "region {name} has a snappy entry but its mesh doesn't run snappyHexMesh: mesh.snappy gives it the step"
            ),
        ));
    }
    let put: HashSet<&str> = case.put_paths().collect();
    let mut missing = 0usize;
    for x in &sn.surfaces {
        let rel = format!("constant/triSurface/{}", x.file);
        if case.exists(&rel) == Some(false) && !put.contains(rel.as_str()) {
            missing += 1;
            if missing <= MAX_SAID {
                out.push(warn(
                    &rel,
                    format!("region {name}, snappy: surface {} reads {rel}, which the case doesn't have", x.name),
                ));
            }
        }
    }
    if missing > MAX_SAID {
        out.push(warn(
            PATH,
            format!("region {name}, snappy: and {} more surfaces the case doesn't have", missing - MAX_SAID),
        ));
    }
    let described: HashSet<&str> = r.patches.iter().map(|p| p.name.as_str()).collect();
    let patches: Vec<String> = sn.surfaces.iter().filter(|x| x.mode == Mode::Cut).flat_map(|x| x.patches()).collect();
    let mut unknown: Vec<&str> = patches.iter().map(String::as_str).filter(|p| !described.contains(p)).collect();
    unknown.sort_unstable();
    unknown.dedup();
    // Each patch once, among the cutting surfaces' and the blocks': snappyHexMesh would put a
    // surface's faces into a block patch of the same name.
    // Not those the blocks declare without faces: left for snappyHexMesh to fill.
    // The blocks the mesh starts from: the region's, or those of the region whose background it
    // starts from.
    let block_patches: Vec<&str> = d
        .background_region(name)
        .and_then(|x| x.blocks.as_ref())
        .map(|g| {
            let faceless = g.faceless();
            g.patch_names().into_iter().filter(|n| !faceless.contains(n)).collect()
        })
        .unwrap_or_default();
    // The inside point against the blocks as they are now (mesh.snappy checked it against
    // those it saw): outside them or on their sides, or in a missing block.
    if let Some(g) = d.background_region(name).and_then(|x| x.blocks.as_ref()) {
        let q = sn.inside;
        let pt = format!("({} {} {})", blocks::number(q[0]), blocks::number(q[1]), blocks::number(q[2]));
        if !blocks::point_inside(g, q) {
            out.push(warn(
                PATH,
                format!("region {name}, snappy: the inside point {pt} is outside the blocks its mesh starts from, or on their sides: snappyHexMesh would find no cell there"),
            ));
        } else if let Some(b) = blocks::missing_at(g, q) {
            out.push(warn(
                PATH,
                format!(
                    "region {name}, snappy: the inside point {pt} is in the missing block ({} {} {}) of the blocks its mesh starts from: snappyHexMesh would find no cell there",
                    b[0], b[1], b[2]
                ),
            ));
        }
    }
    let mut seen: HashSet<&str> = block_patches.iter().copied().collect();
    for p in &patches {
        if !seen.insert(p.as_str()) {
            let whose = if !block_patches.contains(&p.as_str()) {
                "another surface's patch".to_string()
            } else if let Some(of) = r.mesh.as_ref().and_then(MeshBuild::background) {
                format!("a patch of the blocks of region {of}, whose background it starts from")
            } else {
                "a patch of its blocks".to_string()
            };
            out.push(warn(
                PATH,
                format!("region {name}, snappy: a cutting surface makes the patch {p}, which is {whose} too: snappyHexMesh would put both in one patch"),
            ));
        }
    }
    if !unknown.is_empty() {
        out.push(warn(
            PATH,
            format!(
                "region {name}, snappy: the patches of {} aren't patches of the region in the description: without a role they are of type patch (mesh.snappy's role, or workflow.patch, gives one)",
                blocks::list_some(&unknown)
            ),
        ));
    }
    if !d.features && sn.surfaces.iter().any(|x| x.features.is_some()) {
        out.push(warn(
            PATH,
            format!("region {name}, snappy: features are asked for, but the workflow's features is no: surfaceFeatures doesn't run, and snappyHexMesh stops without the .eMesh files"),
        ));
    }
    let Some(path) = path else { return };
    if !problems.is_empty() {
        return;
    }
    let location = path.rsplit_once('/').map_or("system", |(dir, _)| dir).to_string();
    let want = sn.dict(name, &location, &blocks::type_lookup(r));
    let message = match case.dict(&path) {
        None if case.exists(&path) == Some(true) => format!(
            "doesn't load as a dictionary: mesh.snappy can't write it from the snappy entry of region {name} until it is mended or removed"
        ),
        None => format!("not there: mesh.snappy writes it from the snappy entry of region {name}"),
        Some(doc) => {
            let have = doc.to_string();
            if have == want {
                return;
            }
            if blocks::untouched(&have) {
                format!(
                    "written by umcfGui from another snappy entry (or other patch roles) than region {name}'s now: mesh.snappy writes it again"
                )
            } else if let Some(left) = holds(&doc.root, &path, sn, r, d.version.or(case.layout.version)) {
                // The case's own, as workflow.import read the entry from it: not a disagreement.
                let lost = match left {
                    0 => String::new(),
                    n => format!(
                        ", losing what the entry can't hold of it ({n} notes in workflow.import: other geometry, levels per solid, layer sizes, …)"
                    ),
                };
                out.push(
                    Diagnostic::new(
                        Level::Info,
                        SNAPPY,
                        &path,
                        format!(
                            "the case's own (edited by hand or not written by umcfGui), holding what the snappy entry of region {name} does, its other settings its own: mesh.snappy with replace writes it from the entry{lost}"
                        ),
                    )
                    .region(name),
                );
                return;
            } else {
                format!(
                    "not what the snappy entry of region {name} writes: edited by hand or not written by umcfGui; mesh.snappy with replace writes it from the entry (the one there is kept in the backup when the case is saved)"
                )
            }
        }
    };
    out.push(warn(&path, message));
}
