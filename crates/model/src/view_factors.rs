//! The radiation region's `viewFactorsDict`, from the description (gaps row 4): an entry per
//! patch of the region (`docs/common-workflow.md`), with how `faceAgglomerate` coarsens it
//! before `viewFactorsGen` (`pairPatchAgglomeration`: `nFacesInCoarsestLevel`, `featureAngle`).
//!
//! A patch's numbers are its `viewFactors` in `system/umcfWorkflow`, or else its role's (those
//! of the street canyon tutorial). `faceAgglomerate` reads `constant/<region>/` in
//! OpenFOAM-8 and the file its `-dict` names in OpenFOAM-12, which the scripts give as
//! `system/<region>/viewFactorsDict`, where `viewFactorsGen` and `solarRayTracingGen` read it.
//!
//! A missing file, or one umcfGui wrote and nobody edited since, is written whole; one there
//! otherwise is edited in place, each described patch's two numbers set, all else kept
//! (comments, other keys, entries by pattern).

use std::fmt::Write as _;

use umcf_core::OfVersion;
use umcf_foam_dict::Document;

use crate::description::{Description, PatchDesc, RegionDesc, Role};

/// How `faceAgglomerate` coarsens a patch (`pairPatchAgglomeration`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Agglomeration {
    /// `nFacesInCoarsestLevel`: at least 1.
    pub faces: u64,
    /// `featureAngle`, in degrees (OpenFOAM's default is 0).
    pub feature_angle: f64,
}

/// The most `nFacesInCoarsestLevel` is read as (OpenFOAM's `label`, 32 bits by default).
pub const MAX_FACES: u64 = i32::MAX as u64;

impl Agglomeration {
    /// What's wrong with it, if anything.
    pub fn problem(&self) -> Option<String> {
        if self.faces == 0 || self.faces > MAX_FACES {
            return Some(format!("nFacesInCoarsestLevel is a whole number from 1 to {MAX_FACES}"));
        }
        if !self.feature_angle.is_finite() {
            return Some("featureAngle is a number of degrees".into());
        }
        None
    }

    /// As the description and the dictionary write it: `{ nFacesInCoarsestLevel 1000; featureAngle 10; }`.
    pub fn entry(&self) -> String {
        format!(
            "{{ nFacesInCoarsestLevel {}; featureAngle {}; }}",
            self.faces,
            crate::blocks::number(self.feature_angle)
        )
    }
}

/// A patch's numbers by its role, as the street canyon tutorial has them: a wall coupled to a
/// solid (coupled) 1000, the top 20, the open sides and the canopy 10, the ground, other walls
/// and a patch without a role 50.
pub fn default_for(p: &PatchDesc) -> Agglomeration {
    let faces = match p.role {
        Some(Role::Coupled) => 1000,
        Some(Role::Top) => 20,
        Some(Role::Inlet | Role::Outlet | Role::Side | Role::Sky | Role::Canopy) => 10,
        Some(Role::Ground | Role::Interior | Role::Bottom) | None => 50,
    };
    Agglomeration { faces, feature_angle: 10.0 }
}

/// A patch's numbers: its own, else its role's.
pub fn of(p: &PatchDesc) -> Agglomeration {
    p.view_factors.unwrap_or_else(|| default_for(p))
}

/// Where the region's `viewFactorsDict` is for `version`.
pub fn path(region: &str, version: OfVersion) -> String {
    match version {
        OfVersion::V8 => format!("constant/{region}/viewFactorsDict"),
        OfVersion::V12 => format!("system/{region}/viewFactorsDict"),
    }
}

/// The radiation region, when the description runs the radiation pre-processing (so
/// `faceAgglomerate`, which reads the dictionary).
pub fn region(d: &Description) -> Option<&str> {
    d.radiation.as_ref().map(|r| r.region.as_str())
}

/// Each patch's name and numbers, in the description's order.
pub type Entries = Vec<(String, Agglomeration)>;

/// The region's patches with their numbers; an error says why there are none to write (the
/// region isn't described, or describes no patch).
pub fn entries(d: &Description) -> Result<(&RegionDesc, Entries), String> {
    let Some(name) = region(d) else {
        return Err("the description runs no radiation pre-processing".into());
    };
    let Some(r) = d.region(name) else {
        return Err(format!("the radiation region {name} isn't in the description's regions"));
    };
    if r.patches.is_empty() {
        return Err(format!("the radiation region {name} describes no patch"));
    }
    let mut out = Vec::new();
    for p in &r.patches {
        if !crate::description_edit::plain_name(&p.name) {
            return Err(format!("patch {:?} of region {name} isn't a plain name", p.name));
        }
        let a = of(p);
        if let Some(why) = a.problem() {
            return Err(format!("patch {} of region {name}: {why}", p.name));
        }
        out.push((p.name.clone(), a));
    }
    Ok((r, out))
}

/// Straight up, against gravity: `solarRayTracingGen`'s `skyPosVector`. From the `g` of the
/// radiation region, else of a fluid region, else of the case (`constant/<region>/g`,
/// `constant/g`); `(0 0 1)` when none reads.
pub fn sky(case: &crate::Case, region: &str) -> [f64; 3] {
    let mut paths = vec![format!("constant/{region}/g")];
    paths.extend(
        case.regions.iter().filter(|r| r.kind == crate::RegionKind::Fluid).map(|r| format!("constant/{}/g", r.name)),
    );
    paths.push("constant/g".to_string());
    for p in &paths {
        let Some(v) = case.dict(p).and_then(|d| d.value(&["value"])) else { continue };
        let parts: Vec<f64> = v
            .trim()
            .trim_start_matches('(')
            .trim_end_matches(')')
            .split_whitespace()
            .filter_map(|x| x.parse().ok())
            .collect();
        if let [x, y, z] = parts[..] {
            let n = (x * x + y * y + z * z).sqrt();
            if n.is_finite() && n > 0.0 {
                return [-x / n, -y / n, -z / n];
            }
        }
    }
    [0.0, 0.0, 1.0]
}

/// The whole dictionary for `version`: the tutorial's settings, the sky (`sky`), and an entry
/// per patch.
pub fn dict(d: &Description, version: OfVersion, sky: [f64; 3]) -> Result<String, String> {
    let (r, entries) = entries(d)?;
    let location = path(&r.name, version).rsplit_once('/').map_or_else(String::new, |(dir, _)| dir.to_string());
    let mut s = format!(
        "FoamFile\n{{\n    version     2.0;\n    format      ascii;\n    class       dictionary;\n    location    \"{location}\";\n    object      viewFactorsDict;\n}}\n\n"
    );
    // As the tutorial: the agglomeration and the view factors written to look at, the sky
    // straight up (solarRayTracingGen reads skyPosVector), room for the rays of a large mesh.
    s.push_str(
        "writeFacesAgglomeration true;\nwriteViewFactorMatrix true;\ndebug           1;\ndumpRays        false;\nmaxDynListLength 10000000;\n",
    );
    let _ = writeln!(
        s,
        "skyPosVector    ({} {} {});\n",
        crate::blocks::number(sky[0]),
        crate::blocks::number(sky[1]),
        crate::blocks::number(sky[2])
    );
    for (name, a) in &entries {
        let _ = write!(
            s,
            "{name}\n{{\n    nFacesInCoarsestLevel {};\n    featureAngle    {};\n}}\n\n",
            a.faces,
            crate::blocks::number(a.feature_angle)
        );
    }
    s.push_str("// ************************************************************************* //\n");
    Ok(crate::blocks::stamped(
        &format!(
            "How faceAgglomerate coarsens each patch of region {} in system/umcfWorkflow (viewFactors, else by role; docs/common-workflow.md).",
            r.name
        ),
        &s,
    ))
}

/// Whether a dictionary's items hold a macro or directive (`$defaults;`, `#include`), which may
/// give or take entries: its name.
fn macro_in(items: &[umcf_foam_dict::Item]) -> Option<String> {
    items.iter().find_map(|i| match i {
        umcf_foam_dict::Item::Directive { name, .. } | umcf_foam_dict::Item::Macro { name, .. } => {
            Some(name.text.clone())
        }
        _ => None,
    })
}

/// Whether an entry's key is a pattern that may match other patches too: quoted, and not a plain
/// name without a dot (`"roof.1"` matches `roofX1`; `"top"` only `top`). A stray `;` is no key.
fn is_pattern(e: &umcf_foam_dict::Entry) -> bool {
    !e.key.text.is_empty()
        && e.key.text.starts_with('"')
        && !(crate::description_edit::plain_name(e.key()) && !e.key().contains('.'))
}

/// A number given twice in a patch's entry (OpenFOAM takes the later): its key.
fn twice(body: &umcf_foam_dict::Dict) -> Option<&'static str> {
    ["nFacesInCoarsestLevel", "featureAngle"].into_iter().find(|k| {
        body.items.iter().filter(|i| matches!(i, umcf_foam_dict::Item::Entry(e) if e.key() == *k)).count() > 1
    })
}

/// A patch's numbers as a `viewFactorsDict` has them in an entry of its own: `None` when it
/// has none, or one that isn't plain (not a dictionary, a number that isn't one, a macro or
/// directive in it, which may give others).
pub fn read(doc: &Document, patch: &str) -> Option<Agglomeration> {
    let e = doc.get(&[patch])?;
    let body = e.dict()?;
    if is_pattern(e) || macro_in(&body.items).is_some() || twice(body).is_some() {
        return None;
    }
    let faces = body.get("nFacesInCoarsestLevel")?.value_text()?.trim().parse::<u64>().ok()?;
    let feature_angle = match body.get("featureAngle") {
        Some(e) => e.value_text()?.trim().parse::<f64>().ok()?,
        None => 0.0,
    };
    let a = Agglomeration { faces, feature_angle };
    a.problem().is_none().then_some(a)
}

/// The text of `old` with each patch's numbers set in place, all else kept; an error says why
/// it can't be: a dictionary that doesn't load, a macro or directive at its top, a patch with two
/// entries, an entry that isn't a dictionary or holds a macro, directive or number that isn't
/// plain, a patch without an entry of its own where an entry by pattern may give it one. The same
/// text when nothing changes.
pub fn edit(old: &str, entries: &[(String, Agglomeration)]) -> Result<String, String> {
    let mut doc = Document::parse(old).map_err(|e| format!("it doesn't load as a dictionary ({e})"))?;
    // A macro or directive at the top (#include, #remove, $defaults) may give, change or take
    // any patch's entry, before or after the one there: refused.
    if let Some(n) = macro_in(&doc.root.items) {
        return Err(format!("`{n}` at its top may give or change the patches' entries"));
    }
    // An entry by pattern ("air_to_.*") may give a patch without one of its own its numbers,
    // which one of its own would override.
    let other_source = doc.root.items.iter().find_map(|item| match item {
        umcf_foam_dict::Item::Entry(e) if is_pattern(e) => Some(format!("an entry by pattern ({})", e.key.text)),
        _ => None,
    });
    // How many entries each key has, counted once.
    let mut count: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for item in &doc.root.items {
        if let umcf_foam_dict::Item::Entry(e) = item {
            *count.entry(e.key().to_string()).or_default() += 1;
        }
    }
    for (name, a) in entries {
        // Twice: OpenFOAM merges two dictionaries (or takes the later one), read and set would
        // see the last only.
        if count.get(name.as_str()).is_some_and(|n| *n > 1) {
            return Err(format!("patch {name} has two entries, which OpenFOAM merges"));
        }
        // Its entry by a pattern ("roof.1", which matches roofX1 too): set, it would change
        // the others'.
        if doc.get(&[name.as_str()]).is_some_and(is_pattern) {
            return Err(format!("patch {name}'s entry is a pattern, which may give other patches theirs"));
        }
        if doc.get(&[name.as_str()]).is_none()
            && let Some(what) = &other_source
        {
            return Err(format!(
                "patch {name} has no entry of its own, and {what} may give it one, which one of its own would override"
            ));
        }
        if read(&doc, name) == Some(*a) {
            continue;
        }
        if let Some(e) = doc.get(&[name.as_str()]) {
            let Some(body) = e.dict() else {
                return Err(format!("its entry {name} isn't a dictionary"));
            };
            // A macro or directive inside it may give the numbers, which those set would override.
            if let Some(n) = macro_in(&body.items) {
                return Err(format!("its entry {name} holds `{n}`"));
            }
            if let Some(k) = twice(body) {
                return Err(format!("its entry {name} gives {k} twice"));
            }
            // A value that isn't a plain number (a macro) would be lost: refused.
            for key in ["nFacesInCoarsestLevel", "featureAngle"] {
                if let Some(v) = body.get(key)
                    && v.value_text().is_none_or(|t| t.trim().parse::<f64>().is_err())
                {
                    return Err(format!("its {name}/{key} isn't a plain number"));
                }
            }
        }
        for (key, value) in
            [("nFacesInCoarsestLevel", a.faces.to_string()), ("featureAngle", crate::blocks::number(a.feature_angle))]
        {
            doc.set(&[name.as_str(), key], &value).map_err(|e| format!("its entry {name} can't be set ({e})"))?;
        }
    }
    Ok(doc.to_string())
}

#[cfg(test)]
#[path = "view_factors_tests.rs"]
mod tests;
