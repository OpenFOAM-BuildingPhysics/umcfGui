//! The `topoSetDict`s, and OpenFOAM-8's `setSet` batches, generated from `system/umcfWorkflow`:
//! the cell zones a region's steps make (its `zones`), as the reference cases make them
//! (docs/common-workflow.md, *What the known cases do*): a solid's material zones (`soil`,
//! `brick`) and the air's tree zone (`trees`). Each zone is two actions: a `cellSet` of the
//! cells whose centres are in a box (`boxToCell`) or of the cells inside a closed surface and
//! those it cuts (`surfaceToCell`, inside being the side away from the outside points), then the
//! `cellZoneSet` of that set (`setToCellZone`).
//!
//! ```c++
//! zones
//! {
//!     soil        { min ( -1000 -1000 -10 ); max ( 1000 1000 -0.1 ); }
//!     trees       { surface air_to_vegetation.stl; outside ( ( 10 10 50 ) ); }
//! }
//! ```
//!
//! Three files are read:
//!
//! - `system/<region>/topoSetDict`, by `topoSet -region <region>` (a step after the mesh,
//!   `steps ( topoSet … )`);
//! - in OpenFOAM-8, the batch file of `setSet -region <region> -batch <file>` (`steps ( setSet
//!   "system/street/setset.batch" … )`); OpenFOAM-12 has no `setSet`, so its scripts run
//!   `topoSet` and read the `topoSetDict`;
//! - the `topoSetDict` a split region's `topoSet -dict` reads (`mesh { from split; of air; zone
//!   trees; }`, `system/air/topoSetDict` unless it names another): the zones of the region it is
//!   split from, made on its copy, the zone taken out among them.
//!
//! A file the description's zones can't say (another action or source, other options, a macro or
//! directive) is never written over: [`read_dict`] and [`read_batch`] say what it holds that they
//! can't.

use std::collections::HashSet;
use std::fmt::Write as _;

use umcf_core::OfVersion;
use umcf_foam_dict::{Dict, Item, Node};

use crate::blocks::{node_number, number, stamped, stamped_hash};
use crate::description::{Description, RegionDesc, atom, unescaped};
use crate::workflow::{MeshBuild, RegionStep};

/// Where the surfaces a zone is cut by are, relative to the case.
pub const SURFACE_DIR: &str = "constant/triSurface";

/// Why a `topoSetDict` holding a header alone doesn't read: topoSet stops on it. Nothing else
/// is in it, so `workflow.dictionaries` with `replace` writes it ([`left`] doesn't leave it).
pub const NO_ACTIONS: &str = "no actions, which topoSet needs";

/// The most zones a region may describe, and the most outside points a zone may give.
pub const MAX_ZONES: usize = 1_000;

/// `surfaceToCell`'s options, as the reference cases give them: the cells inside the surface
/// and those it cuts, not those outside; no cells near it or by its curvature.
const SURFACE_OPTIONS: [(&str, &str); 5] = [
    ("includeCut", "true"),
    ("includeInside", "true"),
    ("includeOutside", "false"),
    ("nearDistance", "-1"),
    ("curvature", "-100"),
];

/// The cells a zone is made of.
#[derive(Debug, Clone, PartialEq)]
pub enum Cells {
    /// Those whose centres are in the box (`boxToCell`): on its sides too.
    Box { min: [f64; 3], max: [f64; 3] },
    /// Those inside the closed surface `constant/triSurface/<file>` and those it cuts
    /// (`surfaceToCell`); inside is the side away from the outside points.
    Surface { file: String, outside: Vec<[f64; 3]> },
}

/// A cell zone of a region: its name and cells.
#[derive(Debug, Clone, PartialEq)]
pub struct CellZone {
    pub name: String,
    pub cells: Cells,
}

/// Whether a surface's file can be named in a zone: a file of `constant/triSurface`
/// ([`crate::mesh_box::is_surface_file`]) that a dictionary and a batch line take as it is.
pub fn surface_ok(file: &str) -> bool {
    crate::mesh_box::is_surface_file(file) && crate::snappy::file_chars_ok(file)
}

fn finite(p: &[f64; 3]) -> bool {
    p.iter().all(|x| x.is_finite())
}

fn point_text(p: &[f64; 3]) -> String {
    format!("( {} {} {} )", number(p[0]), number(p[1]), number(p[2]))
}

/// A point as the dictionaries write it, without spaces inside the brackets: `(10 10 50)`.
fn tight(p: &[f64; 3]) -> String {
    format!("({} {} {})", number(p[0]), number(p[1]), number(p[2]))
}

impl CellZone {
    /// What is wrong with it: a name that isn't a plain word, a box that isn't (not finite, or
    /// its min above its max on an axis: no cell's centre would be in it), a surface that isn't
    /// a file of `constant/triSurface`, or one without outside points (or too many, or not
    /// finite). `None`: nothing.
    pub fn problem(&self) -> Option<String> {
        if !crate::description_edit::plain_name(&self.name) {
            return Some(
                "isn't a plain OpenFOAM name (letters, digits, _ . - :, not starting with a digit or -)".into(),
            );
        }
        match &self.cells {
            Cells::Box { min, max } => {
                if !finite(min) || !finite(max) {
                    Some("has a corner whose coordinates aren't finite numbers".into())
                } else if min.iter().zip(max).any(|(a, b)| a > b) {
                    Some("has its min above its max (in x, y or z): no cell's centre is in it".into())
                } else {
                    None
                }
            }
            Cells::Surface { file, outside } => {
                if !surface_ok(file) {
                    Some(format!(
                        "has a surface that isn't the name of a file of {SURFACE_DIR} (.stl, .stlb, .stl.gz or .stlb.gz, without spaces, quotes or ; {{ }} ( ) $ #)"
                    ))
                } else if outside.is_empty() {
                    Some("has no outside point: surfaceToCell needs one, on the side of the surface that isn't the zone's".into())
                } else if outside.len() > MAX_ZONES {
                    Some(format!("has more than {MAX_ZONES} outside points"))
                } else if !outside.iter().all(finite) {
                    Some("has an outside point whose coordinates aren't finite numbers".into())
                } else {
                    None
                }
            }
        }
    }

    /// Its entry in the description, without its name: `{ min ( … ); max ( … ); }`.
    pub fn body(&self) -> String {
        match &self.cells {
            Cells::Box { min, max } => format!("{{ min {}; max {}; }}", point_text(min), point_text(max)),
            Cells::Surface { file, outside } => {
                let points: Vec<String> = outside.iter().map(point_text).collect();
                format!("{{ surface {}; outside ( {} ); }}", crate::description::word(file), points.join(" "))
            }
        }
    }
}

/// A region's `zones` entry read from its dictionary, in order; what can't be read is a
/// problem at `at/<zone>`, and that zone is left out.
pub(crate) fn read_zones(body: &Dict, at: &str, problem: &mut impl FnMut(&str, String)) -> Vec<CellZone> {
    let mut out = Vec::new();
    crate::blocks::non_entries(body, at, problem);
    if body.entries().count() > MAX_ZONES {
        problem(at, format!("names more than {MAX_ZONES} zones: left out"));
        return out;
    }
    let mut names = HashSet::new();
    for e in body.entries() {
        let name = crate::description::entry_name(e);
        let here = format!("{at}/{name}");
        if !names.insert(name.clone()) {
            problem(&here, "is given twice: the later ones are left out".into());
            continue;
        }
        let Some(b) = e.dict() else {
            problem(
                &here,
                "is a dictionary: { min ( x y z ); max ( x y z ); } or { surface <file>; outside ( ( x y z ) ); }"
                    .into(),
            );
            continue;
        };
        if let Some(z) = read_zone(&name, b, &here, problem) {
            out.push(z);
        }
    }
    out
}

fn read_zone(name: &str, body: &Dict, at: &str, problem: &mut impl FnMut(&str, String)) -> Option<CellZone> {
    let mut min = None;
    let mut max = None;
    let mut surface = None;
    let mut outside = None;
    let mut ok = true;
    let mut seen = HashSet::new();
    crate::blocks::non_entries(body, at, problem);
    for e in body.entries() {
        let here = format!("{at}/{}", e.key());
        if crate::description::twice(&mut seen, e, &here, problem) {
            continue;
        }
        match e.key() {
            "min" | "max" => match crate::description::list(e).and_then(three) {
                Some(p) if e.key() == "min" => min = Some(p),
                Some(p) => max = Some(p),
                None => {
                    ok = false;
                    problem(&here, "is a point: ( x y z )".into());
                }
            },
            "surface" => match e.value.as_slice() {
                [n] if atom(n).is_some_and(|t| !t.starts_with(['$', '#'])) => {
                    surface = atom(n).map(unescaped);
                }
                _ => {
                    ok = false;
                    problem(&here, format!("is the name of a file of {SURFACE_DIR}"));
                }
            },
            "outside" => {
                // At most one point past the most a zone may give (CellZone::problem says so): no more is
                // collected.
                match crate::description::list(e)
                    .map(|items| items.iter().take(MAX_ZONES + 1).map(point).collect::<Option<Vec<_>>>())
                {
                    Some(Some(ps)) => outside = Some(ps),
                    _ => {
                        ok = false;
                        problem(&here, "is a list of points: ( ( x y z ) … )".into());
                    }
                }
            }
            _ => problem(&here, "isn't a key of a zone: min and max (a box), or surface and outside".into()),
        }
    }
    if !ok {
        return None;
    }
    let cells = match (min, max, surface, outside) {
        (Some(min), Some(max), None, None) => Cells::Box { min, max },
        (None, None, Some(file), Some(outside)) => Cells::Surface { file, outside },
        (None, None, Some(_), None) => {
            problem(at, "has no outside: the points on the side of the surface that isn't the zone's".into());
            return None;
        }
        (None, None, None, Some(_)) => {
            problem(at, "has no surface: the closed surface whose inside is the zone".into());
            return None;
        }
        (None, None, None, None) => {
            problem(at, "has neither a box (min and max) nor a surface (surface and outside)".into());
            return None;
        }
        (Some(_), Some(_), _, _) => {
            problem(at, "has both a box and a surface: give one".into());
            return None;
        }
        _ => {
            problem(at, "has one corner of its box: give min and max".into());
            return None;
        }
    };
    let z = CellZone { name: name.to_string(), cells };
    if let Some(p) = z.problem() {
        problem(at, p);
        return None;
    }
    Some(z)
}

fn three(items: &[Node]) -> Option<[f64; 3]> {
    match items {
        [a, b, c] => Some([node_number(a)?, node_number(b)?, node_number(c)?]),
        _ => None,
    }
}

fn point(n: &Node) -> Option<[f64; 3]> {
    match n {
        Node::List { items, .. } => three(items),
        _ => None,
    }
}

/// One `topoSetDict` (or batch) the description's steps read: where, the regions whose step
/// reads it, the region whose zones it makes, and those zones.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub path: String,
    pub regions: Vec<String>,
    /// The region whose `zones` it makes: the reader's own, or for a split the region it is
    /// split from.
    pub owner: String,
    /// Other regions whose zones it makes the same (splits from them sharing the file).
    pub owners: Vec<String>,
    /// Shared by a region's targets: a region's zones aren't copied for each file.
    pub zones: std::sync::Arc<Vec<CellZone>>,
    /// A `setSet` batch (OpenFOAM-8), not a dictionary.
    pub batch: bool,
}

/// Where `region`'s own `topoSetDict` is (the same in OpenFOAM-8 and -12).
pub fn dict_path(region: &str) -> String {
    format!("system/{region}/topoSetDict")
}

/// A path as a script gives it, relative to the case: without its leading `./`, inner `/./` and
/// doubled `/` (`./system//street/setset.batch` is `system/street/setset.batch`).
pub fn in_case(path: &str) -> String {
    let lead = if path.starts_with('/') { "/" } else { "" };
    format!("{lead}{}", path.split('/').filter(|p| !p.is_empty() && *p != ".").collect::<Vec<_>>().join("/"))
}

/// Why umcfGui doesn't read a file at `path` back, if it doesn't: one that isn't a path inside
/// the case (absolute, with `..` or a backslash), one that isn't directly in `system/` or a
/// region's `system/<region>/` (`regions`), where the case keeps the text of a file that isn't a
/// dictionary, and one whose name the case skips (starting with `.`,
/// ending with `~` or `.gz`).
pub fn unread(path: &str, regions: &[String]) -> Option<&'static str> {
    let parts: Vec<&str> = path.split('/').collect();
    if path.starts_with('/')
        || path.contains('\\')
        || path.contains(':')
        || parts.iter().any(|p| *p == ".." || p.is_empty())
    {
        return Some("it isn't a path inside the case");
    }
    let top = |d: &str| d == "system";
    let placed = match parts.as_slice() {
        [d, _] => top(d),
        [d, r, _] => top(d) && regions.iter().any(|x| x == r),
        _ => false,
    };
    let name = parts.last().copied().unwrap_or_default();
    if !placed {
        Some(
            "umcfGui reads these files directly in system/ and the case's regions' system/<region>/ only (a region the case doesn't list yet isn't read), so it couldn't read it back",
        )
    } else if name.starts_with('.') || name.ends_with('~') || name.ends_with(".gz") {
        Some("umcfGui skips a file whose name starts with . or ends with ~ or .gz, so it couldn't read it back")
    } else {
        None
    }
}

/// The paths of the other dictionaries the description's steps read (each changeDictionaryDict
/// and createPatchDict), from the steps alone: a zone file there would be read by two tools.
pub fn other_dictionaries(d: &Description) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for r in &d.regions {
        if crate::coupling::runs(r) {
            out.push(crate::coupling::dict_path(&r.name));
        }
        if crate::create_patch::runs(r) {
            out.push(crate::create_patch::dict_path(&r.name));
        }
    }
    if d.regions.iter().any(crate::create_patch::runs_root) {
        out.push(crate::create_patch::ROOT_PATH.to_string());
    }
    out
}

/// Every file the description's steps and splits read for zones, whether or not it is written
/// (a split's left out for a zone not described too): `(path, batch)`, each once. One on the
/// path of another dictionary ([`other_dictionaries`]) would be read by two tools.
pub fn zone_files(d: &Description, version: OfVersion) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = Vec::new();
    for r in &d.regions {
        let split = match &r.mesh {
            Some(MeshBuild::Split(sp)) if sp.zone.is_some() => Some((in_case(&sp.dict), false)),
            _ => None,
        };
        for f in step_files(r, version).into_iter().chain(split) {
            if !out.iter().any(|(p, _)| *p == f.0) {
                out.push(f);
            }
        }
    }
    out
}

/// The regions whose own steps read `file` (in `version`'s scripts): those an [`unsplit`] file
/// is left out for too.
pub fn readers(d: &Description, version: OfVersion, file: &str) -> Vec<String> {
    d.regions.iter().filter(|r| step_files(r, version).iter().any(|(p, _)| p == file)).map(|r| r.name.clone()).collect()
}

/// The splits by a zone the region split from doesn't describe (a description written before
/// it had zones, one whose zone was taken out, or a split's file the import couldn't read):
/// `(split region, region split from, file)`. [`targets`] leaves their files out, for that
/// region's steps too: written without the zone, the split would fail.
pub fn unsplit(d: &Description) -> Vec<(String, String, String)> {
    d.regions
        .iter()
        .filter_map(|r| match &r.mesh {
            Some(MeshBuild::Split(sp))
                if sp
                    .zone
                    .as_deref()
                    .is_some_and(|z| d.region(&sp.of).is_some_and(|of| !of.zones.iter().any(|x| x.name == z))) =>
            {
                Some((r.name.clone(), sp.of.clone(), in_case(&sp.dict)))
            }
            _ => None,
        })
        .collect()
}

/// The files `r`'s steps after the mesh read to make its zones, in `version`: its `topoSetDict`,
/// or OpenFOAM-8's batch file (`true`).
pub fn step_files(r: &RegionDesc, version: OfVersion) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = Vec::new();
    for s in &r.steps {
        let f = match s {
            RegionStep::Sets { setset_batch: Some(b) } if version == OfVersion::V8 => (in_case(b), true),
            RegionStep::Sets { .. } => (dict_path(&r.name), false),
            _ => continue,
        };
        if !out.contains(&f) {
            out.push(f);
        }
    }
    out
}

/// Whether `r`'s steps make cell zones (`topoSet`, or OpenFOAM-8's `setSet`).
pub fn runs(r: &RegionDesc) -> bool {
    r.steps.iter().any(|s| matches!(s, RegionStep::Sets { .. }))
}

/// The files the description's steps and splits read for their zones, for `version`; with
/// `only`, those that region reads or whose zones are its own. Refused (why): a split from a
/// region the description doesn't have, a split taking out a zone the region it is split from
/// doesn't describe, a zone that isn't right ([`CellZone::problem`]), two readers of one file
/// that would make other zones in it, or one reading it as a batch and the other as a
/// dictionary. With `only`, a problem of other regions alone doesn't refuse it.
pub fn targets(d: &Description, version: OfVersion, only: Option<&str>) -> Result<Vec<Target>, String> {
    let mut out: Vec<Target> = Vec::new();
    // Each problem with the regions it concerns, and the file it is of (if one): the regions
    // that end up reading that file, or whose zones it makes, are concerned too.
    let mut problems: Vec<(Vec<String>, String, Option<String>)> = Vec::new();
    let mut add = |t: Target, problems: &mut Vec<(Vec<String>, String, Option<String>)>| match out
        .iter_mut()
        .find(|x| x.path == t.path)
    {
        Some(x) if x.batch != t.batch || x.zones != t.zones => {
            let why = if x.batch != t.batch {
                format!(
                    "{} is read as a setSet batch and as a topoSetDict (regions {} and {})",
                    t.path,
                    x.regions.join(", "),
                    t.regions.join(", ")
                )
            } else if x.owner == t.owner && !x.regions.contains(&x.owner) && !t.regions.contains(&t.owner) {
                format!(
                    "{} is read by the splits of regions {} and {}, each by its own zone: splitMeshRegions would split both off for each: give each split a file of its own (mesh.split, dict)",
                    t.path,
                    x.regions.join(", "),
                    t.regions.join(", ")
                )
            } else if x.owner == t.owner {
                // A split's file (its zone only) that the region's own steps read with all its
                // zones: splitMeshRegions -cellZones would split off every zone it makes.
                let x: &Target = x;
                let (all, one) = if x.zones.len() > t.zones.len() { (x, &t) } else { (&t, x) };
                let others: Vec<&str> =
                    all.zones.iter().filter(|z| !one.zones.contains(z)).map(|z| z.name.as_str()).collect();
                format!(
                    "{} is read by the split of region {} and by region {}'s own steps, which make {} there too: splitMeshRegions would split {} off as well: give the split a topoSetDict of its own (mesh.split, dict)",
                    t.path,
                    one.regions.join(", "),
                    all.owner,
                    others.join(", "),
                    if others.len() == 1 { "it" } else { "them" }
                )
            } else {
                format!(
                    "{} is read for the zones of region {} and of region {}, which aren't the same: give each its own file",
                    t.path, x.owner, t.owner
                )
            };
            let mut who: Vec<String> = x.regions.iter().chain(&t.regions).cloned().collect();
            who.push(x.owner.clone());
            who.push(t.owner.clone());
            problems.push((who, why, Some(t.path.clone())));
        }
        Some(x) => {
            for r in t.regions {
                if !x.regions.contains(&r) {
                    x.regions.push(r);
                }
            }
            if t.owner != x.owner && !x.owners.contains(&t.owner) {
                x.owners.push(t.owner);
            }
        }
        None => out.push(t),
    };
    for r in &d.regions {
        let zones = std::sync::Arc::new(r.zones.clone());
        for (path, batch) in step_files(r, version) {
            add(
                Target {
                    path,
                    regions: vec![r.name.clone()],
                    owner: r.name.clone(),
                    owners: Vec::new(),
                    zones: std::sync::Arc::clone(&zones),
                    batch,
                },
                &mut problems,
            );
        }
        if let Some(MeshBuild::Split(sp)) = &r.mesh {
            let who = vec![r.name.clone(), sp.of.clone()];
            let Some(of) = d.region(&sp.of) else {
                problems.push((
                    who,
                    format!("region {} is split from region {}, which isn't in the description", r.name, sp.of),
                    None,
                ));
                continue;
            };
            // A split whose zone the region doesn't describe (none at all, taken out, or a file
            // the import couldn't read): its file is left out ([`unsplit`]), not written without
            // the zone; and a split whose zone isn't known gets none (its scripts can't be
            // written either).
            if sp.zone.as_deref().is_none_or(|z| !of.zones.iter().any(|x| x.name == z)) {
                continue;
            }
            add(
                Target {
                    path: in_case(&sp.dict),
                    regions: vec![r.name.clone()],
                    owner: of.name.clone(),
                    owners: Vec::new(),
                    // The split's zone only: splitMeshRegions -cellZones splits off every zone
                    // the file makes.
                    zones: std::sync::Arc::new(
                        of.zones.iter().filter(|z| sp.zone.as_deref() == Some(z.name.as_str())).cloned().collect(),
                    ),
                    batch: false,
                },
                &mut problems,
            );
        }
    }
    for t in &out {
        for z in t.zones.iter() {
            if let Some(p) = z.problem() {
                let mut who = t.regions.clone();
                who.push(t.owner.clone());
                who.extend(t.owners.iter().cloned());
                problems.push((who, format!("region {}, zone {}: {p}", t.owner, z.name), Some(t.path.clone())));
            }
        }
    }
    // A problem of a file concerns every region reading it or whose zones it makes, as the
    // targets ended up (a split merged in after the problem was found too).
    for (who, _, path) in &mut problems {
        let Some(t) = path.as_ref().and_then(|p| out.iter().find(|t| t.path == *p)) else { continue };
        for r in t.regions.iter().chain(std::iter::once(&t.owner)).chain(&t.owners) {
            if !who.contains(r) {
                who.push(r.clone());
            }
        }
    }
    // A split's file without its zone: not written for any region reading it, whose ever zones
    // it would make.
    let unsplit = unsplit(d);
    out.retain(|t| !unsplit.iter().any(|(_, _, f)| *f == t.path));
    let concerns = |who: &[String]| only.is_none_or(|n| who.iter().any(|w| w == n));
    if let Some((_, why, _)) = problems.into_iter().find(|(who, _, _)| concerns(who)) {
        return Err(why);
    }
    if let Some(n) = only {
        out.retain(|t| t.owner == n || t.owners.iter().any(|r| r == n) || t.regions.iter().any(|r| r == n));
    }
    Ok(out)
}

/// Why `workflow.dictionaries` leaves the case's file of `t` as it is, if it does: `own` is its
/// text (`None` where the case holds none), `there` whether something is at its path. Left: a
/// file umcfGui doesn't read back ([`unread`]: not written either), one that isn't read (too
/// large, not text, a directory), the case's own holding what the zones can't say, and the
/// case's own making zones the description doesn't describe (written over, they would be lost:
/// a description from before it had zones, or one that has some of them).
pub fn left(t: &Target, own: Option<&str>, there: bool, regions: &[String]) -> Option<String> {
    if let Some(why) = unread(&t.path, regions) {
        return Some(format!("{why}: left as it is (not written)"));
    }
    let Some(own) = own else {
        return there.then(|| "it isn't read (not UTF-8 text, too large, a directory, unreadable, or past what the case keeps of such files): left as it is".to_string());
    };
    if crate::blocks::untouched(own) {
        // umcfGui's own, but another file it writes (a blockMeshDict at a split's dict, say):
        // the two would write over each other.
        return read(t, own).is_err().then(|| {
            format!(
                "it is another file umcfGui writes: left as it is: give {} a file of its own",
                if t.batch { "setSet" } else { "topoSet" }
            )
        });
    }
    match read(t, own) {
        // A header and no actions (all [`read_dict`] reads but them): nothing written over is lost.
        Err(why) if why == NO_ACTIONS => None,
        Err(why) => Some(format!(
            "it holds what system/umcfWorkflow doesn't ({why}): left as it is, as written over it would be lost: describe the zones of region {} with workflow.zone, or mend the file by hand",
            t.owner
        )),
        Ok(there) => {
            let extra: Vec<CellZone> =
                there.into_iter().filter(|z| !t.zones.iter().any(|w| w.name == z.name)).collect();
            // A split's file only (the region's own steps don't read it): it must make the
            // split's zone alone.
            if !extra.is_empty() && !t.regions.contains(&t.owner) {
                return Some(format!(
                    "it makes {} besides the zone the split of region {} takes out, which splitMeshRegions would split off too: left as it is: take {} out of the file by hand, or give the split a file of its own (mesh.split, dict)",
                    names(&extra),
                    t.regions.join(", "),
                    if extra.len() == 1 { "it" } else { "them" },
                ));
            }
            (!extra.is_empty()).then(|| {
                format!(
                    "it makes {} the description of region {} doesn't describe: left as it is, as written over {} would be lost: workflow.zone describes {}, or workflow.import with replace reads them all; or take {} out of the file by hand",
                    names(&extra),
                    t.owner,
                    if extra.len() == 1 { "it" } else { "they" },
                    if extra.len() == 1 { "it" } else { "them" },
                    if extra.len() == 1 { "it" } else { "them" },
                )
            })
        }
    }
}

/// `zone a`, `zones a, b`, or `zones a, b, … (n)` past ten.
fn names(zones: &[CellZone]) -> String {
    let shown: Vec<&str> = zones.iter().take(10).map(|z| z.name.as_str()).collect();
    let more = if zones.len() > 10 { format!(", … ({})", zones.len()) } else { String::new() };
    format!("{} {}{more}", if zones.len() == 1 { "zone" } else { "zones" }, shown.join(", "))
}

/// The zones no file of [`targets`] makes, by region: a region whose steps (`topoSet`,
/// `setSet`) don't make them, but for the zone each split from it takes out.
pub fn unmade(d: &Description) -> Vec<(String, Vec<String>)> {
    let split_by: HashSet<(&str, &str)> = d
        .regions
        .iter()
        .filter_map(|r| match &r.mesh {
            Some(MeshBuild::Split(sp)) => sp.zone.as_deref().map(|z| (sp.of.as_str(), z)),
            _ => None,
        })
        .collect();
    d.regions
        .iter()
        .filter(|r| !runs(r))
        .filter_map(|r| {
            let zones: Vec<String> = r
                .zones
                .iter()
                .filter(|z| !split_by.contains(&(r.name.as_str(), z.name.as_str())))
                .map(|z| z.name.clone())
                .collect();
            (!zones.is_empty()).then(|| (r.name.clone(), zones))
        })
        .collect()
}

fn about(t: &Target) -> String {
    let whose = if t.regions.len() == 1 { "region" } else { "regions" };
    if t.regions.len() == 1 && t.regions.first() == Some(&t.owner) {
        format!("The cell zones of region {} in system/umcfWorkflow (zones).", t.owner)
    } else {
        format!(
            "The cell zones of region {} in system/umcfWorkflow (zones), for {whose} {}.",
            t.owner,
            t.regions.join(", ")
        )
    }
}

/// A `topoSetDict` making `t`'s zones, in order: a `cellSet` and its `cellZoneSet` each.
pub fn dict(t: &Target) -> String {
    let location = t.path.rsplit_once('/').map_or("system", |(dir, _)| dir);
    let mut s = format!(
        "FoamFile\n{{\n    version     2.0;\n    format      ascii;\n    class       dictionary;\n    location    \"{location}\";\n    object      topoSetDict;\n}}\n\nactions\n(\n"
    );
    for z in t.zones.iter() {
        let (source, info) = match &z.cells {
            Cells::Box { min, max } => {
                ("boxToCell", format!("            box             {}{};\n", tight(min), tight(max)))
            }
            Cells::Surface { file, outside } => {
                let points: Vec<String> = outside.iter().map(tight).collect();
                let mut info = format!(
                    "            file            \"{SURFACE_DIR}/{file}\";\n            outsidePoints   ({});\n",
                    points.join(" ")
                );
                for (k, v) in SURFACE_OPTIONS {
                    let _ = writeln!(info, "            {k:<15} {v};");
                }
                ("surfaceToCell", info)
            }
        };
        let _ = write!(
            s,
            "    {{\n        name    {n};\n        type    cellSet;\n        action  new;\n        source  {source};\n        sourceInfo\n        {{\n{info}        }}\n    }}\n    {{\n        name    {n};\n        type    cellZoneSet;\n        action  new;\n        source  setToCellZone;\n        sourceInfo\n        {{\n            set     {n};\n        }}\n    }}\n",
            n = z.name
        );
    }
    s.push_str(");\n\n// ************************************************************************* //\n");
    stamped(&about(t), &s)
}

/// An OpenFOAM-8 `setSet` batch making `t`'s zones, in order: a `cellSet` line and its
/// `cellZoneSet` line each (`setSet` reads what is before a `#` on a line).
pub fn batch(t: &Target) -> String {
    let mut s = String::new();
    for z in t.zones.iter() {
        match &z.cells {
            Cells::Box { min, max } => {
                let _ = writeln!(s, "cellSet {} new boxToCell {}{}", z.name, tight(min), tight(max));
            }
            Cells::Surface { file, outside } => {
                let points: Vec<String> = outside.iter().map(tight).collect();
                let options: Vec<&str> = SURFACE_OPTIONS.iter().map(|(_, v)| *v).collect();
                let _ = writeln!(
                    s,
                    "cellSet {} new surfaceToCell \"{SURFACE_DIR}/{file}\" ({}) {}",
                    z.name,
                    points.join(" "),
                    options.join(" ")
                );
            }
        }
        let _ = writeln!(s, "cellZoneSet {n} new setToCellZone {n}", n = z.name);
    }
    stamped_hash(&about(t), &s)
}

/// The text of `t`'s file: its batch or its dictionary.
pub fn text(t: &Target) -> String {
    if t.batch { batch(t) } else { dict(t) }
}

/// A word of a value: one atom, not a macro or a directive, as the name it stands for.
fn word_of(values: &[Node]) -> Option<String> {
    match values {
        [n] => atom(n).filter(|t| !t.starts_with(['$', '#'])).map(unescaped),
        _ => None,
    }
}

/// Whether `d` holds entries only, each key once.
fn plain(d: &Dict) -> bool {
    let mut keys = HashSet::new();
    d.items.iter().all(|i| matches!(i, Item::Entry(_))) && d.keys().all(|k| keys.insert(k))
}

/// The surface file a zone's `file` names, when it is one of `constant/triSurface` the
/// description can name.
fn surface_file(path: &str) -> Option<String> {
    let f = path.strip_prefix(SURFACE_DIR)?.strip_prefix('/')?;
    surface_ok(f).then(|| f.to_string())
}

/// The zones a `topoSetDict` (`root`, its top level) makes, when the description can say them
/// all: each a `cellSet` of a box or of a surface with the reference cases' options, then the
/// `cellZoneSet` of that set by the same name; else what it holds that the description can't
/// (another action, source or key, a macro or directive, a zone given twice).
pub fn read_dict(root: &Dict) -> Result<Vec<CellZone>, String> {
    if !plain(root) {
        return Err("a macro or directive, or a key given twice, at its top".into());
    }
    for e in root.entries() {
        match e.key() {
            "FoamFile" => {
                let Some(h) = e.dict() else { return Err("its FoamFile, which isn't a dictionary".into()) };
                if !plain(h) {
                    return Err("a macro or directive, or a key given twice, in its FoamFile".into());
                }
                for x in h.entries() {
                    if !matches!(x.key(), "version" | "format" | "class" | "location" | "object" | "note") {
                        return Err(format!("its FoamFile {}", crate::create_patch::cut(x.key())));
                    }
                    if word_of(&x.value).is_none() {
                        return Err(format!("its FoamFile {}, given by a macro or directive", x.key()));
                    }
                }
            }
            "actions" => {}
            k => return Err(format!("its {}", crate::create_patch::cut(k))),
        }
    }
    // topoSet stops without an actions list: an empty one (`actions ();`) makes none.
    let Some(actions) = root.get("actions") else { return Err(NO_ACTIONS.into()) };
    let Some(items) = crate::create_patch::listed(&actions.value) else {
        return Err("its actions, which aren't a list read whole".into());
    };
    let mut out: Vec<CellZone> = Vec::new();
    let mut it = items.iter();
    while let Some(first) = it.next() {
        let set = action(first)?;
        if set.kind != "cellSet" || set.action != "new" {
            return Err(format!("its {} action {} on {}", set.kind, set.action, crate::create_patch::cut(&set.name)));
        }
        let cells = match set.source.as_str() {
            "boxToCell" => box_info(set.info)?,
            "surfaceToCell" => surface_info(set.info)?,
            s => {
                return Err(format!(
                    "its cellSet {} of {}",
                    crate::create_patch::cut(&set.name),
                    crate::create_patch::cut(s)
                ));
            }
        };
        let Some(second) = it.next() else {
            return Err(format!("its cellSet {} made into no zone", crate::create_patch::cut(&set.name)));
        };
        let zone = action(second)?;
        let to_zone = zone.kind == "cellZoneSet"
            && zone.action == "new"
            && zone.source == "setToCellZone"
            && zone.name == set.name
            && plain(zone.info)
            && zone.info.entries().count() == 1
            && zone.info.get("set").and_then(|e| word_of(&e.value)).as_deref() == Some(set.name.as_str());
        if !to_zone {
            return Err(format!(
                "its cellSet {} followed by another action than the zone of that set",
                crate::create_patch::cut(&set.name)
            ));
        }
        push(&mut out, CellZone { name: set.name, cells })?;
    }
    Ok(out)
}

fn push(out: &mut Vec<CellZone>, z: CellZone) -> Result<(), String> {
    if out.iter().any(|x| x.name == z.name) {
        return Err(format!("its zone {} made twice", crate::create_patch::cut(&z.name)));
    }
    if out.len() >= MAX_ZONES {
        return Err(format!("more than {MAX_ZONES} zones"));
    }
    if let Some(p) = z.problem() {
        return Err(format!("its zone {}, which {p}", crate::create_patch::cut(&z.name)));
    }
    out.push(z);
    Ok(())
}

/// An action of a `topoSetDict`, as far as it is plain.
struct Action<'a> {
    name: String,
    kind: String,
    action: String,
    source: String,
    info: &'a Dict,
}

fn action(n: &Node) -> Result<Action<'_>, String> {
    let Node::Dict { body, .. } = n else { return Err("an action that isn't a dictionary".into()) };
    if !plain(body) {
        return Err("an action with a macro or directive, or a key given twice".into());
    }
    if let Some(k) = body.keys().find(|k| !matches!(*k, "name" | "type" | "action" | "source" | "sourceInfo")) {
        return Err(format!("an action's {}", crate::create_patch::cut(k)));
    }
    let get = |k: &str| body.get(k).and_then(|e| word_of(&e.value));
    let (Some(name), Some(kind), Some(act), Some(source)) = (get("name"), get("type"), get("action"), get("source"))
    else {
        return Err("an action without a plain name, type, action or source".into());
    };
    let Some(info) = body.get("sourceInfo").and_then(|e| e.dict()) else {
        return Err(format!("the action on {} without a sourceInfo dictionary", crate::create_patch::cut(&name)));
    };
    Ok(Action { name, kind, action: act, source, info })
}

fn box_info(info: &Dict) -> Result<Cells, String> {
    if !plain(info) || info.keys().any(|k| k != "box") {
        return Err("a boxToCell with other keys than one box".into());
    }
    match info.get("box").map(|e| e.value.as_slice()) {
        Some([a, b]) => match (point(a), point(b)) {
            (Some(min), Some(max)) => Ok(Cells::Box { min, max }),
            _ => Err("a box that isn't two points".into()),
        },
        _ => Err("a box that isn't two points".into()),
    }
}

fn surface_info(info: &Dict) -> Result<Cells, String> {
    if !plain(info) {
        return Err("a surfaceToCell with a macro or directive, or a key given twice".into());
    }
    let mut file = None;
    let mut outside = None;
    for e in info.entries() {
        match e.key() {
            "file" => file = word_of(&e.value).and_then(|p| surface_file(&p)),
            "outsidePoints" => {
                outside = crate::create_patch::listed(&e.value)
                    .and_then(|items| items.iter().take(MAX_ZONES + 1).map(point).collect());
            }
            k => match SURFACE_OPTIONS.iter().find(|(o, _)| *o == k) {
                Some((_, want)) if same_option(&e.value, want) => {}
                Some(_) => return Err(format!("a surfaceToCell's {k} other than the cases' ({})", options_text())),
                None => return Err(format!("a surfaceToCell's {}", crate::create_patch::cut(k))),
            },
        }
    }
    if SURFACE_OPTIONS.iter().any(|(k, _)| info.get(k).is_none()) {
        return Err(format!("a surfaceToCell without each of {}", options_text()));
    }
    match (file, outside) {
        (Some(file), Some(outside)) => Ok(Cells::Surface { file, outside }),
        (None, _) => Err(format!("a surfaceToCell's file that isn't one of {SURFACE_DIR}")),
        (_, None) => Err("a surfaceToCell's outsidePoints that aren't a list of points".into()),
    }
}

fn options_text() -> String {
    SURFACE_OPTIONS.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(", ")
}

/// Whether a value is the option `want` as OpenFOAM reads it: a switch, or a number.
fn same_option(values: &[Node], want: &str) -> bool {
    let Some(t) = word_of(values) else { return false };
    match umcf_foam_dict::switch(want) {
        Some(b) if want.parse::<f64>().is_err() => {
            !t.chars().next().is_some_and(|c| c.is_ascii_digit()) && umcf_foam_dict::switch(&t) == Some(b)
        }
        _ => t.parse::<f64>().ok() == want.parse::<f64>().ok(),
    }
}

/// The zones an OpenFOAM-8 `setSet` batch makes, when the description can say them all: lines
/// `cellSet <zone> new boxToCell (min)(max)` or `cellSet <zone> new surfaceToCell "<file>"
/// (<points>) true true false -1 -100`, each followed by `cellZoneSet <zone> new setToCellZone
/// <zone>` (what is after `#` on a line, and empty lines, are left out, as `setSet` reads it);
/// else what it holds that the description can't.
pub fn read_batch(text: &str) -> Result<Vec<CellZone>, String> {
    let mut lines = Vec::new();
    let mut quit = false;
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        // setSet stops at quit (a line whose first word it is): lines after it, which setSet
        // doesn't run, would be lost written over: the file holds what the zones can't say.
        if quit {
            return Err(format!("a line after quit, which setSet doesn't run: {}", crate::create_patch::cut(line)));
        }
        if line.split_whitespace().next() == Some("quit") {
            quit = true;
            continue;
        }
        if lines.len() > 2 * MAX_ZONES {
            return Err(format!("more than {MAX_ZONES} zones"));
        }
        // The line whole as one list: nothing after it (a `)` closing the list early would
        // leave the rest as other entries) and no comment (it would hide the list's end).
        let doc = umcf_foam_dict::Document::parse(&format!("l ( {line} );"))
            .ok()
            .filter(|d| d.root.items.len() == 1 && d.tail.trim().is_empty())
            .ok_or_else(|| format!("a line that doesn't read: {}", crate::create_patch::cut(line)))?;
        let items = doc.get(&["l"]).and_then(|e| crate::description::list(e)).map(<[Node]>::to_vec).unwrap_or_default();
        lines.push((line.to_string(), items));
    }
    let mut out = Vec::new();
    let mut it = lines.iter();
    while let Some((line, items)) = it.next() {
        let words: Vec<Option<String>> = items.iter().map(|n| atom(n).map(unescaped)).collect();
        let w = |i: usize| words.get(i).cloned().flatten();
        let (Some("cellSet"), Some(name), Some("new")) = (w(0).as_deref(), w(1), w(2).as_deref()) else {
            return Err(format!("the line {}", crate::create_patch::cut(line)));
        };
        let cells = match (w(3).as_deref(), items.get(4..).unwrap_or_default()) {
            (Some("boxToCell"), [a, b]) => match (point(a), point(b)) {
                (Some(min), Some(max)) => Cells::Box { min, max },
                _ => return Err(format!("the line {}", crate::create_patch::cut(line))),
            },
            (Some("surfaceToCell"), [f, pts, options @ ..]) if options.len() == SURFACE_OPTIONS.len() => {
                let file = atom(f).map(unescaped).and_then(|p| surface_file(&p));
                let outside: Option<Vec<[f64; 3]>> = match pts {
                    Node::List { items, .. } => items.iter().take(MAX_ZONES + 1).map(point).collect(),
                    _ => None,
                };
                let same = options
                    .iter()
                    .zip(SURFACE_OPTIONS)
                    .all(|(n, (_, want))| same_option(std::slice::from_ref(n), want));
                match (file, outside, same) {
                    (Some(file), Some(outside), true) => Cells::Surface { file, outside },
                    _ => return Err(format!("the line {}", crate::create_patch::cut(line))),
                }
            }
            _ => return Err(format!("the line {}", crate::create_patch::cut(line))),
        };
        let next = it.next().map(|(l, items)| (l, items.iter().map(|n| atom(n).map(unescaped)).collect::<Vec<_>>()));
        let made = next.as_ref().is_some_and(|(_, ws)| {
            ws.len() == 5
                && ws.first().cloned().flatten().as_deref() == Some("cellZoneSet")
                && ws.get(1).cloned().flatten().as_deref() == Some(name.as_str())
                && ws.get(2).cloned().flatten().as_deref() == Some("new")
                && ws.get(3).cloned().flatten().as_deref() == Some("setToCellZone")
                && ws.get(4).cloned().flatten().as_deref() == Some(name.as_str())
        });
        if !made {
            return Err(format!(
                "its cellSet {} not made into its zone on the next line",
                crate::create_patch::cut(&name)
            ));
        }
        push(&mut out, CellZone { name, cells })?;
    }
    Ok(out)
}

/// The zones of a file of `t`'s kind as the case has it (`text`): [`read_batch`] or
/// [`read_dict`].
pub fn read(t: &Target, text: &str) -> Result<Vec<CellZone>, String> {
    if t.batch {
        read_batch(text)
    } else {
        let doc = umcf_foam_dict::Document::parse(text)
            .map_err(|_| "a file that doesn't read as a dictionary".to_string())?;
        read_dict(&doc.root)
    }
}

/// How the zones a file makes (`there`) differ from those the description makes (`want`): a
/// zone missing or not described, made of other cells, or in another order (a cell in two zones
/// is the last one's; the order is kept). Empty: the same.
pub fn differences(there: &[CellZone], want: &[CellZone]) -> Vec<String> {
    let mut out = Vec::new();
    for w in want {
        match there.iter().find(|t| t.name == w.name) {
            None => out.push(format!("zone {} isn't made there", w.name)),
            Some(t) if t.cells != w.cells => out.push(format!("zone {} is made of other cells there", w.name)),
            Some(_) => {}
        }
    }
    for t in there {
        if !want.iter().any(|w| w.name == t.name) {
            out.push(format!(
                "zone {} is made there, which the description doesn't make",
                crate::create_patch::cut(&t.name)
            ));
        }
    }
    if out.is_empty() {
        let order: Vec<&str> = there.iter().map(|z| z.name.as_str()).collect();
        let wanted: Vec<&str> = want.iter().map(|z| z.name.as_str()).collect();
        if order != wanted {
            out.push("the zones are made in another order there".into());
        }
    }
    out
}

#[cfg(test)]
#[path = "topo_set_tests.rs"]
mod tests;
