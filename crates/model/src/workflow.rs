//! The case workflow: how a case is meshed, pre-processed, run and cleaned.
//!
//! urbanMicroclimateFoam cases follow one pattern, which their `Allprepare`, `Allrun` and
//! `Allclean` scripts spell out in shell:
//!
//! 1. **Prepare**, region by region: a fluid or vegetation region is built in `constant/polyMesh`
//!    from variant dictionaries (`system/blockMeshDict.air`, `system/snappyHexMeshDict.air`),
//!    then moved to `constant/<region>/polyMesh`; a solid region is built in place with
//!    `blockMesh -region`. Then per region: `createPatch`, `changeDictionary`, `topoSet`
//!    (`setSet` in OpenFOAM-8), and `setFields` from a backed-up field (the LAD).
//! 2. **Run**: decompose every region, the radiation pre-processing of the vegetation region
//!    (`faceAgglomerate`, `calcLAI`, `viewFactorsGen`, `solarRayTracingGen`), the solver, and
//!    reconstruct.
//! 3. **Clean**: `cleanCase`, the region meshes and the pre-processing outputs.
//!
//! [`Workflow::import`] reads a case's scripts into this pattern and lists what doesn't fit;
//! [`Workflow::generate`] writes the scripts back for an OpenFOAM version, with the choices the
//! version needs (where each utility reads its dictionary, `topoSet` or `setSet`).

use std::collections::BTreeMap;

use umcf_core::OfVersion;

use crate::script::{Np, Run, Script, StepKind};

/// A case's workflow.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Workflow {
    /// Every region, in the order the scripts decompose and reconstruct them.
    pub regions: Vec<String>,
    /// `surfaceFeatures` runs first (feature edges for snappyHexMesh).
    pub features: bool,
    /// The region meshes, in the order they are built.
    pub meshes: Vec<RegionMesh>,
    pub radiation: Option<Radiation>,
    /// The solver run in parallel (`urbanMicroclimateFoam`); `None` when the scripts run none.
    pub solver: Option<String>,
    pub reconstruct: bool,
    /// Script steps that don't fit the pattern, or are not needed.
    pub unmatched: Vec<Unmatched>,
    /// The process counts the scripts start (`mpirun -np 20`), with where.
    pub np: Vec<(String, usize, u32)>,
    /// The dictionaries directly in `constant/<region>/`, by region: Allrun copies them into
    /// `processor*/constant/<region>/` (see [`Workflow::generate`]). Filled by
    /// [`crate::Case::workflow`].
    pub constant_files: Vec<(String, Vec<String>)>,
    /// The case's regions, also those the workflow leaves out: no script removes their
    /// directories (a split's clean-up names its zone's). Filled by [`crate::Case::workflow`]
    /// and [`crate::description::Description::scripts`].
    pub case_regions: Vec<String>,
    /// The cell zones each split region's `topoSetDict` makes, where it was read: no split is
    /// written for one that makes others than the split's zone (`splitMeshRegions -cellZones`
    /// would split those off too, writing their meshes over `constant/<zone>`). Filled by
    /// [`crate::Case::workflow`] and [`crate::description::Description::scripts`].
    pub split_zones: Vec<(String, DictZones)>,
    /// The split regions whose file umcfGui wrote (unedited since): `workflow.dictionaries`
    /// writes it again from the zones, so what it says of the file's zones is advice for that.
    pub split_generated: Vec<String>,
    serial_agglomerate: Vec<Unmatched>,
    parallel_agglomerate: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RegionMesh {
    pub region: String,
    pub build: MeshBuild,
    pub steps: Vec<RegionStep>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MeshBuild {
    /// `blockMesh -region <r>` from `system/<r>/blockMeshDict`.
    Block,
    /// Built in `constant/polyMesh` by these steps, in order, and moved to
    /// `constant/<r>/polyMesh`.
    Root(Vec<RootStep>),
    /// Split from another region's mesh by a cell zone.
    Split(Split),
}

/// A region whose mesh is a copy of another region's, split by a cell zone: the copy's cells
/// outside the zone (the street canyon's vegetation is the air without the trees). The copy is
/// put in `constant/<r>/polyMesh`, `topoSet -region <r> -dict <dict>` makes the zone in it,
/// `splitMeshRegions -region <r> -cellZones -overwrite` splits it, and the part outside the
/// zone ([`SPLIT_REST`]) becomes the region's mesh.
#[derive(Debug, Clone, PartialEq)]
pub struct Split {
    /// The region whose mesh is copied; built before this one.
    pub of: String,
    /// The cell zone taken out; `None`: not known (an import that couldn't tell).
    pub zone: Option<String>,
    /// The `topoSetDict` that makes the zone, relative to the case (`system/air/topoSetDict`).
    pub dict: String,
}

impl Split {
    /// The `topoSetDict` a split of `of` reads unless it names another: `of`'s own.
    pub fn default_dict(of: &str) -> String {
        format!("system/{of}/topoSetDict")
    }
}

/// What a split region's `topoSetDict` makes, as far as the case tells.
#[derive(Debug, Clone, PartialEq)]
pub enum DictZones {
    /// The case doesn't have it: `topoSet` would stop the script after the region's mesh was
    /// replaced by the copy.
    Missing,
    /// There (or not known not to be) but which zones it makes can't be told: it doesn't read,
    /// or uses `#include` or a macro.
    Unclear,
    /// The cell zones it makes.
    Made(Vec<String>),
}

/// The name `splitMeshRegions -cellZones` gives the cells outside every zone when they are
/// one connected part: the split region's mesh. Its interface patch to the zone is
/// `region1_to_<zone>`.
pub const SPLIT_REST: &str = "region1";

/// Why [`Workflow::generate`] writes no scripts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptError {
    /// A name that isn't one path component, or a path that leaves the case, or either with a
    /// control character or a leading `-`.
    Unsafe(String),
    /// A region split from another ([`MeshBuild::Split`]) the script can't make: what its
    /// clean-up would take away is another region, or what it needs isn't known.
    Split { region: String, why: String },
    /// A region meshed from another's background mesh ([`RootStep::Background`]) the script
    /// can't make: why.
    Background { region: String, why: String },
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScriptError::Unsafe(w) => write!(
                f,
                "`{w}` isn't safe in a script: not a plain name or a path inside the case (a control character, a leading `-`, `/` or `..`)"
            ),
            ScriptError::Split { region, why } => write!(f, "region {region}, split by a cell zone: {why}"),
            ScriptError::Background { region, why } => {
                write!(f, "region {region}, meshed from another region's background: {why}")
            }
        }
    }
}

impl std::error::Error for ScriptError {}

/// A step building a mesh in `constant/polyMesh`.
#[derive(Debug, Clone, PartialEq)]
pub enum RootStep {
    /// `blockMesh` from this dictionary (copied to `system/blockMeshDict` when it is another).
    BlockMesh(String),
    /// `createPatch -overwrite` (`system/createPatchDict`).
    CreatePatch,
    /// `snappyHexMesh -overwrite` from this dictionary (copied to `system/snappyHexMeshDict`).
    SnappyHexMesh(String),
    /// The background mesh of this region (what its first step, `blockMesh`, made, kept in
    /// [`background_dir`]) copied into `constant/polyMesh`: the first step of a region meshed
    /// from another's background (the `windAroundBuildings` chain: one background `blockMesh`,
    /// `snappyHexMesh` for the air and again for the vegetation from it).
    Background(String),
}

/// The longest name of the directory a background is kept in (a file name's limit).
pub const KEPT_NAME_MAX: usize = 255;

/// The file that marks a kept background as Allprepare's (in its directory): one there without it
/// is the user's, which the scripts don't remove.
pub const KEPT_MARK: &str = ".umcfgui-kept";

/// Where the background mesh of region `of` is kept while the regions meshed from it are built:
/// `constant/polyMesh.background.<of>`, removed once the last of them is.
pub fn background_dir(of: &str) -> String {
    format!("constant/polyMesh.background.{of}")
}

impl MeshBuild {
    /// The region whose background mesh this one starts from ([`RootStep::Background`]).
    pub fn background(&self) -> Option<&str> {
        match self {
            MeshBuild::Root(steps) => match steps.first() {
                Some(RootStep::Background(of)) => Some(of),
                _ => None,
            },
            _ => None,
        }
    }
}

const BLOCK_DICT: &str = "system/blockMeshDict";
const SNAPPY_DICT: &str = "system/snappyHexMeshDict";

#[derive(Debug, Clone, PartialEq)]
pub enum RegionStep {
    CreatePatch,
    ChangeDictionary,
    /// Cell and face sets and zones: `topoSet` (`system/<r>/topoSetDict`), or in
    /// OpenFOAM-8 `setSet -batch` with this batch file.
    Sets {
        setset_batch: Option<String>,
    },
    /// `setFields`, after restoring each field from its backup: `(backup file, field name)`.
    SetFields {
        restore: Vec<(String, String)>,
    },
}

/// The radiation pre-processing.
#[derive(Debug, Clone, PartialEq)]
pub struct Radiation {
    /// The region `faceAgglomerate`, `viewFactorsGen` and `solarRayTracingGen` run on.
    pub region: String,
    /// The region `calcLAI` runs on (the fluid region with the LAD), if it runs.
    pub lai_region: Option<String>,
    pub view_factors: bool,
    pub solar_ray_tracing: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Unmatched {
    pub script: String,
    pub line: usize,
    pub what: String,
    /// It fits the pattern but is not needed (for example copying `constant/` files into
    /// `processor*/`, which OpenFOAM reads from the case).
    pub redundant: bool,
}

/// The files `faceAgglomerate`, `viewFactorsGen` and `solarRayTracingGen` write to
/// `constant/<radiation region>/` (serially; in `processor*/constant/` when run in parallel).
pub const RADIATION_OUTPUTS: &[&str] = &[
    "finalAgglom",
    "F",
    "globalFaceFaces",
    "constructMap",
    "constructMapDim",
    "subMap",
    "kcLAIboundary",
    "skyViewCoeff",
    "sunViewCoeff",
    "sunskyMap",
    "solarLoadFineFaces",
];

impl Workflow {
    /// Read `Allprepare` (or the script that builds meshes) and `Allrun` into the pattern.
    /// `regions` are the case's regions; `application` is `controlDict`'s.
    pub fn import(regions: &[String], application: Option<&str>, scripts: &[Script]) -> Workflow {
        let mut wf = Workflow { regions: regions.to_vec(), ..Workflow::default() };
        let solver = application.unwrap_or("urbanMicroclimateFoam");
        for s in scripts.iter().filter(|s| is_workflow_script(&s.path)) {
            wf.read(s, solver);
        }
        // A serial faceAgglomerate (Allprepare) is not needed when Allrun runs it in parallel:
        // the parallel run reads the agglomeration from processor*/.
        if wf.parallel_agglomerate {
            wf.unmatched.append(&mut wf.serial_agglomerate);
        }
        wf.unmatched.sort_by(|a, b| a.script.cmp(&b.script).then(a.line.cmp(&b.line)));
        wf
    }

    /// The zone a split's clean-up names among `paths` ([`split_zone`]), never a region's name.
    fn zone_hint(&self, paths: &[String], region: &str) -> Option<String> {
        let region_named = |z: &String| {
            self.regions.iter().chain(&self.case_regions).any(|r| r == z) || self.meshes.iter().any(|m| m.region == *z)
        };
        paths.iter().filter_map(|p| split_zone(p, region)).find(|z| !region_named(z))
    }

    /// The zone the split of `region` is known to take out.
    fn split_zone_of(&self, region: &str) -> Option<String> {
        self.meshes.iter().find(|m| m.region == region).and_then(|m| match &m.build {
            MeshBuild::Split(sp) => sp.zone.clone(),
            _ => None,
        })
    }

    fn mesh(&mut self, region: &str) -> Option<&mut RegionMesh> {
        self.meshes.iter_mut().find(|m| m.region == region)
    }

    fn read(&mut self, s: &Script, solver: &str) {
        // A mesh being built in constant/polyMesh, not yet moved to its region.
        let mut root: Option<Vec<RootStep>> = None;
        let mut copied_block: Option<String> = None;
        let mut copied_snappy: Option<String> = None;
        // Fields restored from a backup, waiting for the region's setFields.
        let mut restore: BTreeMap<String, Vec<(String, String, usize)>> = BTreeMap::new();
        // A copy of another region's mesh waiting for its split, and the region split last
        // (whose leftovers the script may then take away).
        let mut pending: Option<PendingSplit> = None;
        // The region split, and whether into a time directory (without `-overwrite`).
        let mut split: Option<DoneSplit> = None;
        // `mkdir constant/<r>`: part of a split when a copy of a mesh into it follows.
        let mut made: Vec<(usize, String, String)> = Vec::new();
        // A background mesh kept right after blockMesh (`cp -r constant/polyMesh <dir>`, or as
        // the generated scripts do: the directory cleaned up, made, marked, and the mesh's
        // contents copied in, `cp -r constant/polyMesh/. <dir>/`; see `Cleared`): its
        // directory and the lines that kept it, until the mesh being built is moved to its
        // region; then each kept one, with the region whose blockMesh made it and whether a
        // region was meshed from it. An `rm -rf` of a directory such a copy could go to, right
        // after blockMesh, waits for the keep (the scripts' own clean-up before it).
        let mut keeping: Option<(String, Vec<(usize, String)>)> = None;
        let mut kept: Vec<Kept> = Vec::new();
        // (With the directory made and marked for it, as the generated scripts do.)
        let mut cleared: Option<Cleared> = None;
        // Directories where a background could be kept (`constant/polyMesh.*`) that a mkdir made
        // and are still there: a copy into one nests in it.
        let mut made_now: Vec<String> = Vec::new();
        // The restore of a kept background the mesh being built starts from: its line, step and
        // directory, and the lines of the copy should it be removed before that mesh is moved to
        // its region (only then is the copy used).
        let mut restored: Option<(usize, String, String, Lines)> = None;
        // Whether constant/polyMesh is there, as far as the script tells: a restore into one
        // that is would put the copy inside it.
        let mut working: Option<bool> = None;
        // The pattern matches made so far (bounded: [`GLOB_CALLS`]).
        let glob_calls = std::cell::Cell::new(0usize);
        let miss = |wf: &mut Workflow, line: usize, what: String, redundant: bool| {
            wf.unmatched.push(Unmatched { script: s.path.clone(), line, what, redundant });
        };
        for st in &s.steps {
            let line = st.line;
            // A kept copy (or one being kept) taken away by a step the arms below don't read as
            // its removal (several paths, a pattern, a move): gone, and listed if no region was
            // meshed from it.
            let away: &[String] = match &st.kind {
                // (A removal of the one directory is read by its own arm below.)
                StepKind::Remove { paths }
                    if !(paths.len() == 1
                        && paths.first().is_some_and(|p| {
                            let p = p.trim_end_matches('/');
                            keeping.as_ref().is_some_and(|(d, _)| d == p) || kept.iter().any(|k| k.dir == p)
                        })) =>
                {
                    paths
                }
                StepKind::Move { from, .. } => from,
                _ => &[],
            };
            // The directory itself, one above it, or something inside it (the copy is no longer
            // whole).
            let hit = |d: &str| away.iter().any(|p| takes(p, d, true, true, &glob_calls));
            if let Some((_, lines)) = keeping.take_if(|(d, _)| hit(d)) {
                for (l, w) in lines {
                    miss(self, l, w, false);
                }
            }
            let restoring = matches!(root.as_deref().and_then(<[RootStep]>::first), Some(RootStep::Background(_)));
            let mut i = 0;
            while let Some(k) = kept.get(i) {
                if hit(&k.dir) {
                    let k = kept.remove(i);
                    match restored.as_mut() {
                        // Taken away after its restore: used once the restored mesh is moved.
                        Some((_, _, d, pending)) if !k.used && restoring && *d == k.dir => pending.extend(k.lines),
                        _ if !k.used => {
                            for (l, w) in k.lines {
                                miss(self, l, w, false);
                            }
                        }
                        _ => {}
                    }
                } else {
                    i += 1;
                }
            }
            match &st.kind {
                // Logs, the script's own directory changes and messages are not the workflow.
                StepKind::Write { path } if path.starts_with("log") => {}
                StepKind::MakeDir { paths } if paths.iter().all(|p| p.starts_with("log")) => {}
                StepKind::Move { from, .. } if from.iter().all(|p| p.starts_with("log")) => {}
                StepKind::Remove { paths }
                    if paths.iter().all(|p| p.starts_with("log") || p.starts_with("processor")) => {}
                // What the split leaves: the time directory it wrote (without `-overwrite`),
                // the parts, their copies of the region's `system/` dictionaries, its maps.
                StepKind::Remove { paths }
                    if split.as_ref().is_some_and(|d| {
                        let known = if d.taken { self.split_zone_of(&d.region) } else { d.split.zone.clone() };
                        let zone = known.or_else(|| self.zone_hint(paths, &d.region));
                        paths.iter().all(|p| split_leftover(p, &d.region, zone.as_deref(), d.timed))
                    }) =>
                {
                    if let Some(d) = split.as_mut() {
                        let zone = self.zone_hint(paths, &d.region);
                        // Before the part is put in, the split waiting for it holds the zone.
                        if !d.taken {
                            if d.split.zone.is_none() {
                                d.split.zone = zone;
                            }
                        } else if let (Some(z), Some(m)) = (zone, self.mesh(&d.region))
                            && let MeshBuild::Split(sp) = &mut m.build
                            && sp.zone.is_none()
                        {
                            sp.zone = Some(z);
                        }
                    }
                }
                // The mesh being built removed before it went to a region: it, a restore it
                // started from and a clean-up waiting for its keep go with it.
                StepKind::Remove { paths }
                    if root.is_some() && paths.iter().any(|p| p.trim_end_matches('/') == "constant/polyMesh") =>
                {
                    root = None;
                    let lost = restored.take().map(|(l, w, _, pending)| std::iter::once((l, w)).chain(pending));
                    let keep = keeping.take().map(|(_, lines)| lines);
                    for (l, w) in lost
                        .into_iter()
                        .flatten()
                        .chain(keep.into_iter().flatten())
                        .chain(cleared.take().map(|c| c.lines).into_iter().flatten())
                    {
                        miss(self, l, w, false);
                    }
                    miss(self, line, describe_step(&st.kind), false);
                }
                StepKind::Remove { paths } if paths.iter().all(|p| is_temporary(p) || p == "constant/polyMesh") => {}
                // A background mesh kept for the regions meshed from it, its copy put back, and
                // the copy removed (`rm -rf` before and after).
                StepKind::Copy { from, to }
                    if from.len() == 1
                        && from.first().is_some_and(|f| f.trim_end_matches('/') == "constant/polyMesh")
                        && keep_dir(to)
                        && matches!(root.as_deref(), Some([RootStep::BlockMesh(_)]))
                        && keeping.is_none()
                        // Into one still kept, or one the script made, cp -r would nest the
                        // copy in it, unless it is the scripts' own: made after its clean-up,
                        // marked, and the mesh's contents copied in (`constant/polyMesh/.`).
                        && !kept.iter().any(|k| k.dir == to.trim_end_matches('/'))
                        && {
                            let dir = to.trim_end_matches('/');
                            let contents = from.first().is_some_and(|f| f.ends_with('/'));
                            match cleared.as_ref().filter(|c| c.dir == dir) {
                                Some(c) if c.made => c.marked && contents,
                                _ => !made_now.iter().any(|m| m == dir),
                            }
                        } =>
                {
                    let dir = to.trim_end_matches('/').to_string();
                    // The clean-up before it, of the same directory, is part of it.
                    let mut lines = Vec::new();
                    if let Some(Cleared { dir: d, lines: before, .. }) = cleared.take() {
                        if d == dir {
                            lines.extend(before);
                        } else {
                            for (l, w) in before {
                                miss(self, l, w, false);
                            }
                        }
                    }
                    lines.push((line, describe_step(&st.kind)));
                    keeping = Some((dir, lines));
                }
                StepKind::Copy { from, to }
                    if to.trim_end_matches('/') == "constant/polyMesh"
                        && root.is_none()
                        && working != Some(true)
                        && from.len() == 1
                        && from.first().is_some_and(|f| kept.iter().any(|k| k.dir == f.trim_end_matches('/'))) =>
                {
                    if let Some(k) =
                        from.first().and_then(|f| kept.iter_mut().find(|k| k.dir == f.trim_end_matches('/')))
                    {
                        restored = Some((line, describe_step(&st.kind), k.dir.clone(), Vec::new()));
                        root = Some(vec![RootStep::Background(k.region.clone())]);
                    }
                }
                // The kept copy removed: after the regions meshed from it, part of the pattern;
                // a copy no region was meshed from, or one still being kept, isn't (a later
                // restore of it isn't read either).
                StepKind::Remove { paths }
                    if paths.len() == 1
                        && paths.first().is_some_and(|p| {
                            let p = p.trim_end_matches('/');
                            keeping.as_ref().is_some_and(|(d, _)| d == p) || kept.iter().any(|k| k.dir == p)
                        }) =>
                {
                    let p = paths.first().map(|p| p.trim_end_matches('/').to_string()).unwrap_or_default();
                    if let Some((_, lines)) = keeping.take_if(|(d, _)| *d == p) {
                        for (l, w) in lines {
                            miss(self, l, w, false);
                        }
                        miss(self, line, describe_step(&st.kind), false);
                    }
                    if let Some(i) = kept.iter().position(|k| k.dir == p) {
                        let k = kept.remove(i);
                        let restoring =
                            matches!(root.as_deref().and_then(<[RootStep]>::first), Some(RootStep::Background(_)));
                        match restored.as_mut() {
                            // Used once the mesh restored from it is moved to its region.
                            Some((_, _, d, pending)) if !k.used && restoring && *d == p => {
                                pending.extend(k.lines);
                                pending.push((line, describe_step(&st.kind)));
                            }
                            _ if !k.used => {
                                for (l, w) in k.lines {
                                    miss(self, l, w, false);
                                }
                                miss(self, line, describe_step(&st.kind), false);
                            }
                            _ => {}
                        }
                    }
                }
                StepKind::Remove { paths }
                    if paths.len() == 1
                        && cleared.is_none()
                        && keeping.is_none()
                        && paths.first().is_some_and(|p| keep_dir(p))
                        && matches!(root.as_deref(), Some([RootStep::BlockMesh(_)])) =>
                {
                    let p = paths.first().map(|p| p.trim_end_matches('/').to_string()).unwrap_or_default();
                    cleared = Some(Cleared {
                        dir: p,
                        lines: vec![(line, describe_step(&st.kind))],
                        made: false,
                        marked: false,
                    });
                }
                // The directory made again after its clean-up, and marked as the script's.
                StepKind::MakeDir { paths }
                    if paths.len() == 1
                        && paths.first().is_some_and(|p| {
                            cleared.as_ref().is_some_and(|c| c.dir == p.trim_end_matches('/') && !c.made)
                        }) =>
                {
                    if let Some(c) = cleared.as_mut() {
                        c.made = true;
                        c.lines.push((line, describe_step(&st.kind)));
                    }
                }
                StepKind::Write { path }
                    if cleared.as_ref().is_some_and(|c| c.made && *path == format!("{}/{KEPT_MARK}", c.dir)) =>
                {
                    if let Some(c) = cleared.as_mut() {
                        c.marked = true;
                        c.lines.push((line, describe_step(&st.kind)));
                    }
                }
                // The keep marked as the script's.
                StepKind::Write { path }
                    if keeping.as_ref().is_some_and(|(d, _)| *path == format!("{d}/{KEPT_MARK}")) =>
                {
                    if let Some((_, lines)) = keeping.as_mut() {
                        lines.push((line, describe_step(&st.kind)));
                    }
                }
                // The mark taken out of a restored copy.
                StepKind::Remove { paths }
                    if paths.len() == 1
                        && paths.first().is_some_and(|p| *p == format!("constant/polyMesh/{KEPT_MARK}"))
                        && matches!(root.as_deref().and_then(<[RootStep]>::first), Some(RootStep::Background(_))) => {}
                StepKind::Remove { paths }
                    if paths.iter().all(|p| {
                        p.strip_prefix("constant/")
                            .and_then(|r| r.strip_suffix("/polyMesh"))
                            .is_some_and(|r| !r.contains('/'))
                    }) => {}
                // A region's mesh copied from another's, to be split by a cell zone:
                // `cp -r constant/air/polyMesh constant/vegetation/polyMesh`.
                StepKind::Copy { from, to } if split_copy(from, to).is_some() => {
                    if let Some((of, region)) = split_copy(from, to) {
                        if let Some(p) = pending.take() {
                            p.unused(self, &s.path);
                        }
                        made.retain(|(_, _, r)| *r != region);
                        pending =
                            Some(PendingSplit { region, of, dict: None, lines: vec![(line, describe_step(&st.kind))] });
                    }
                }
                // The zone made in the copy: `topoSet -region vegetation -dict system/air/topoSetDict`.
                // The copy's own zones taken away first, as the generated script does.
                StepKind::Remove { paths }
                    if pending
                        .as_ref()
                        .is_some_and(|p| p.dict.is_none() && paths.iter().all(|x| copy_zones(x, &p.region))) =>
                {
                    if let Some(p) = pending.as_mut() {
                        p.lines.push((line, describe_step(&st.kind)));
                    }
                }
                StepKind::Run(r)
                    if r.app == "topoSet"
                        && !r.parallel
                        && pending.as_ref().is_some_and(|p| {
                            p.dict.is_none()
                                && r.region.as_deref() == Some(p.region.as_str())
                                && toposet_args(&r.args, &p.region)
                        }) =>
                {
                    if let Some(p) = pending.as_mut() {
                        p.dict = Some(match r.dict.as_deref() {
                            Some(d) => region_dict(d),
                            None => format!("system/{}/topoSetDict", p.region),
                        });
                        p.lines.push((line, describe(r)));
                    }
                }
                StepKind::Run(r) if r.app == "splitMeshRegions" => match (pending.take(), r.region.as_deref()) {
                    (Some(PendingSplit { region, of, dict: Some(dict), mut lines }), Some(reg))
                        if region == reg && !r.parallel && split_args(&r.args, reg) =>
                    {
                        if let Some(done) = split.take() {
                            done.end(self, &s.path);
                        }
                        // The region's mesh once the part outside the zone is put in.
                        lines.push((line, describe(r)));
                        split = Some(DoneSplit {
                            region: reg.to_string(),
                            split: Split { of, zone: None, dict },
                            timed: !r.args.iter().any(|a| a == "-overwrite"),
                            taken: false,
                            lines,
                        });
                    }
                    (p, _) => {
                        if let Some(p) = p {
                            p.unused(self, &s.path);
                        }
                        miss(self, line, describe(r), false);
                    }
                },
                // The split's part outside the zone put in place:
                // `cp -r 3600/region1/polyMesh constant/vegetation/`.
                StepKind::Copy { from, to } | StepKind::Move { from, to }
                    if split.as_ref().is_some_and(|d| split_take(from, to, &d.region, d.timed)) =>
                {
                    if let Some(d) = split.as_mut()
                        && !d.taken
                    {
                        d.taken = true;
                        let build = MeshBuild::Split(d.split.clone());
                        self.meshes.retain(|m| m.region != d.region);
                        self.meshes.push(RegionMesh { region: d.region.clone(), build, steps: Vec::new() });
                    }
                }
                // The region's directory for the copy: `mkdir -p constant/vegetation`, reported
                // unless a copy of a mesh into it follows.
                StepKind::MakeDir { paths }
                    if paths.len() == 1
                        && paths.iter().all(|p| {
                            p.trim_end_matches('/')
                                .strip_prefix("constant/")
                                .is_some_and(|r| !r.is_empty() && !r.contains(['/', '*', '?', '[']))
                        }) =>
                {
                    if let Some(r) = paths.first().and_then(|p| p.trim_end_matches('/').strip_prefix("constant/")) {
                        made.push((line, describe_step(&st.kind), r.to_string()));
                    }
                }
                StepKind::Copy { from, to } if from.len() == 1 && to == "system/blockMeshDict" => {
                    copied_block = from.first().cloned();
                }
                StepKind::Copy { from, to } if from.len() == 1 && to == "system/snappyHexMeshDict" => {
                    copied_snappy = from.first().cloned();
                }
                // OpenFOAM-12 faceAgglomerate reads system/viewFactorsDict: the scripts copy the
                // region's there. The generated script passes -dict instead.
                StepKind::Copy { from, to } if to == "system/viewFactorsDict" && from.len() == 1 => {
                    if from.iter().any(|f| f.starts_with("constant/")) {
                        miss(self, line, describe_step(&st.kind), false);
                    }
                }
                // Restoring a field before setFields: `cp 0/air.bckp/LAD 0/air/`.
                StepKind::Copy { from, to } if from.len() == 1 && backup_restore(from, to).is_some() => {
                    if let Some((region, backup, field)) = backup_restore(from, to) {
                        restore.entry(region).or_default().push((backup, field, line));
                    }
                }
                StepKind::Remove { paths }
                    if paths.iter().all(|p| p.starts_with("0/") && p.matches('/').count() == 2) => {}
                StepKind::Move { from, to }
                    if from.len() == 1 && from.first().is_some_and(|f| f == "constant/polyMesh") =>
                {
                    let region = to.trim_end_matches('/').trim_end_matches("/polyMesh");
                    let region = region.strip_prefix("constant/").unwrap_or(region);
                    // A restore whose mesh doesn't go to a region the way it reads: listed with it.
                    let restore_lines = |restored: &mut Option<(usize, String, String, Lines)>| {
                        restored
                            .take()
                            .map(|(l, w, _, pending)| std::iter::once((l, w)).chain(pending).collect::<Lines>())
                    };
                    let from = root.as_deref().and_then(<[RootStep]>::first).and_then(|st| match st {
                        RootStep::Background(of) => Some(of.clone()),
                        _ => None,
                    });
                    // A region another's background was kept from, or one meshed from it,
                    // built again: the mesh it reads is the earlier one.
                    let rebuilt = self.meshes.iter().any(|m| m.region == region)
                        && (kept.iter().any(|k| k.region == region)
                            || self.meshes.iter().any(|m| m.build.background() == Some(region)));
                    match root.take() {
                        // Meshed from its own background, or built again: listed.
                        Some(_) if from.as_deref() == Some(region) || rebuilt => {
                            let keep = keeping.take().map(|(_, lines)| lines);
                            let clean = cleared.take().map(|c| c.lines).into_iter().flatten();
                            for (l, w) in restore_lines(&mut restored)
                                .into_iter()
                                .flatten()
                                .chain(keep.into_iter().flatten())
                                .chain(clean)
                            {
                                miss(self, l, w, false);
                            }
                            miss(self, line, format!("mv constant/polyMesh {to}"), false);
                        }
                        Some(steps) if !region.contains('/') && !region.is_empty() => {
                            if let Some((dir, lines)) = keeping.take() {
                                kept.retain(|k| k.dir != dir);
                                kept.push(Kept { dir, region: region.to_string(), lines, used: false });
                            }
                            // A region meshed from a kept background: the copy used.
                            if matches!(steps.first(), Some(RootStep::Background(_)))
                                && let Some((_, _, dir, _)) = restored.take()
                                && let Some(k) = kept.iter_mut().find(|k| k.dir == dir)
                            {
                                k.used = true;
                            }
                            let build = MeshBuild::Root(steps);
                            self.meshes.retain(|m| m.region != region);
                            self.meshes.push(RegionMesh { region: region.to_string(), build, steps: Vec::new() });
                        }
                        _ => {
                            let keep = keeping.take().map(|(_, lines)| lines);
                            let clean = cleared.take().map(|c| c.lines).into_iter().flatten();
                            for (l, w) in restore_lines(&mut restored)
                                .into_iter()
                                .flatten()
                                .chain(keep.into_iter().flatten())
                                .chain(clean)
                            {
                                miss(self, l, w, false);
                            }
                            miss(self, line, format!("mv constant/polyMesh {to}"), false);
                        }
                    }
                }
                StepKind::Run(r) if st.unresolved && !is_radiation(&r.app) && r.app != solver => {
                    miss(self, line, describe(r), false);
                }
                StepKind::Run(r) => {
                    // A blockMesh replacing the mesh a background was kept from (or is about to
                    // be): the keep, or the clean-up before it, isn't of the mesh built.
                    // (blockMesh -region writes the region's own mesh, not constant/polyMesh.)
                    if r.app == "blockMesh" && r.region.is_none() {
                        for (l, w) in keeping.take().map(|(_, lines)| lines).into_iter().flatten() {
                            miss(self, l, w, false);
                        }
                        for (l, w) in cleared.take().map(|c| c.lines).into_iter().flatten() {
                            miss(self, l, w, false);
                        }
                    }
                    // A blockMesh replacing a restored background: the restore did nothing.
                    if r.app == "blockMesh"
                        && r.region.is_none()
                        && matches!(root.as_deref().and_then(<[RootStep]>::first), Some(RootStep::Background(_)))
                        && let Some((l, w, _, pending)) = restored.take()
                    {
                        miss(self, l, w, false);
                        for (l, w) in pending {
                            miss(self, l, w, false);
                        }
                    }
                    // A region whose background was kept, or that another region is meshed from,
                    // built again by blockMesh -region: the background read is the earlier mesh.
                    let source = r.region.as_deref().filter(|reg| {
                        r.app == "blockMesh"
                            && self.meshes.iter().any(|m| m.region == *reg)
                            && (kept.iter().any(|k| k.region == *reg)
                                || self.meshes.iter().any(|m| m.build.background() == Some(*reg)))
                    });
                    if source.is_some() {
                        miss(self, line, describe(r), false);
                    } else {
                        self.run(
                            r,
                            line,
                            &s.path,
                            solver,
                            &mut root,
                            &mut copied_block,
                            &mut copied_snappy,
                            &mut restore,
                        );
                    }
                }
                // Copying constant/ files into processor*/ (needed by solver builds before
                // 40f31d4): part of the pattern.
                StepKind::Copy { to, .. } if to.starts_with("processor") => {}
                StepKind::MakeDir { paths } if paths.iter().all(|p| p.starts_with("processor")) => {}
                StepKind::Clean { .. } | StepKind::Call { .. } => {}
                k => miss(self, line, describe_step(k), false),
            }
            // The directories mkdir made that a removal or a move takes away (or one above them).
            let gone_paths: &[String] = match &st.kind {
                StepKind::Remove { paths } => paths,
                StepKind::Move { from, .. } => from,
                _ => &[],
            };
            made_now.retain(|m| !gone_paths.iter().any(|p| takes(p, m, false, false, &glob_calls)));
            // Where a background could be kept that mkdir made, also as one above the path it
            // was given (`mkdir -p constant/polyMesh.bckp/spare`): only those are compared, so
            // only those are recorded, one name of at most [`GLOB_MAX`] bytes per path.
            if let StepKind::MakeDir { paths } = &st.kind {
                for p in paths {
                    let mut ps = parts(p);
                    if let (Some("constant"), Some(name)) = (ps.next(), ps.next())
                        && name.len() <= GLOB_MAX
                    {
                        let m = format!("constant/{name}");
                        if keep_dir(&m) && !made_now.contains(&m) && made_now.len() < MAX_MADE {
                            made_now.push(m);
                        }
                    }
                }
            }
            // What the step did to constant/polyMesh.
            let working_dir = |p: &String| p.trim_end_matches('/') == "constant/polyMesh";
            match &st.kind {
                StepKind::Remove { paths } if paths.iter().any(working_dir) => working = Some(false),
                StepKind::Move { from, .. } if from.iter().any(working_dir) => working = Some(false),
                StepKind::Copy { to, .. } | StepKind::Move { to, .. } if working_dir(to) => working = Some(true),
                StepKind::MakeDir { paths } if paths.iter().any(working_dir) => working = Some(true),
                StepKind::Run(r) if r.app == "blockMesh" && r.region.is_none() => working = Some(true),
                _ => {}
            }
        }
        if let Some(p) = pending {
            p.unused(self, &s.path);
        }
        // A background kept that no region was meshed from, or whose mesh never went to a
        // region; a clean-up with no keep after it.
        let unused =
            keeping.map(|(_, lines)| lines).into_iter().chain(kept.into_iter().filter(|k| !k.used).map(|k| k.lines));
        let unmoved = restored.map(|(l, w, _, pending)| std::iter::once((l, w)).chain(pending).collect::<Lines>());
        for (l, w) in
            unused.flatten().chain(unmoved.into_iter().flatten()).chain(cleared.map(|c| c.lines).into_iter().flatten())
        {
            miss(self, l, w, false);
        }
        if let Some(done) = split {
            done.end(self, &s.path);
        }
        for (line, what, _) in made {
            miss(self, line, what, false);
        }
        // Fields restored from a backup that no setFields of the region used.
        for (region, fields) in restore {
            for (backup, field, line) in fields {
                miss(
                    self,
                    line,
                    format!("cp {backup} 0/{region}/{field} (no setFields -region {region} after it)"),
                    false,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn run(
        &mut self,
        r: &Run,
        line: usize,
        script: &str,
        solver: &str,
        root: &mut Option<Vec<RootStep>>,
        copied_block: &mut Option<String>,
        copied_snappy: &mut Option<String>,
        restore: &mut BTreeMap<String, Vec<(String, String, usize)>>,
    ) {
        if let Some(Np::Count(n)) = r.np {
            self.np.push((script.to_string(), line, n));
        }
        let miss = |wf: &mut Workflow, what: String, redundant: bool| {
            wf.unmatched.push(Unmatched { script: script.to_string(), line, what, redundant });
        };
        match (r.app.as_str(), r.region.as_deref()) {
            ("surfaceFeatures", None) => self.features = true,
            // `-dict` names the dictionary as a copy to the default place would.
            ("blockMesh", None) => {
                let dict = r.dict.clone().or_else(|| copied_block.take()).unwrap_or_else(|| BLOCK_DICT.to_string());
                *root = Some(vec![RootStep::BlockMesh(dict)]);
            }
            ("createPatch", None) => match root {
                Some(steps) if r.dict.is_none() => steps.push(RootStep::CreatePatch),
                _ => miss(self, describe(r), false),
            },
            ("snappyHexMesh", None) => match root {
                Some(steps) => {
                    let dict =
                        r.dict.clone().or_else(|| copied_snappy.take()).unwrap_or_else(|| SNAPPY_DICT.to_string());
                    steps.push(RootStep::SnappyHexMesh(dict));
                }
                None => miss(self, describe(r), false),
            },
            // A region step with its own dictionary doesn't fit the pattern.
            (_, Some(_)) if r.dict.is_some() && !is_radiation(&r.app) => miss(self, describe(r), false),
            ("blockMesh", Some(reg)) => {
                self.meshes.retain(|m| m.region != reg);
                self.meshes.push(RegionMesh { region: reg.to_string(), build: MeshBuild::Block, steps: Vec::new() });
            }
            ("createPatch" | "changeDictionary" | "topoSet" | "setSet" | "setFields", Some(reg)) => {
                let step = match r.app.as_str() {
                    "createPatch" => RegionStep::CreatePatch,
                    "changeDictionary" => RegionStep::ChangeDictionary,
                    "topoSet" => RegionStep::Sets { setset_batch: None },
                    "setSet" => {
                        let batch = r.args.iter().position(|a| a == "-batch").and_then(|k| r.args.get(k + 1)).cloned();
                        RegionStep::Sets { setset_batch: batch }
                    }
                    _ => RegionStep::SetFields {
                        restore: restore.remove(reg).unwrap_or_default().into_iter().map(|(b, f, _)| (b, f)).collect(),
                    },
                };
                match self.mesh(reg) {
                    Some(m) => m.steps.push(step),
                    None => miss(self, describe(r), false),
                }
            }
            ("faceAgglomerate", Some(reg)) => {
                if !r.parallel {
                    self.serial_agglomerate.push(Unmatched {
                        script: script.to_string(),
                        line,
                        what: describe(r),
                        redundant: true,
                    });
                }
                self.radiation_mut(reg);
                if r.parallel {
                    self.parallel_agglomerate = true;
                }
            }
            ("viewFactorsGen", Some(reg)) => self.radiation_mut(reg).view_factors = true,
            ("solarRayTracingGen", Some(reg)) => self.radiation_mut(reg).solar_ray_tracing = true,
            ("calcLAI", Some(reg)) => {
                let lai = reg.to_string();
                match &mut self.radiation {
                    Some(rad) => rad.lai_region = Some(lai),
                    // calcLAI reads the region `vegetation` (hard-coded in the solver's calcLAI).
                    None => {
                        self.radiation_mut("vegetation").lai_region = Some(lai);
                    }
                }
            }
            ("decomposePar", _) | ("foamDictionary", _) => {}
            ("reconstructPar", _) => self.reconstruct = true,
            (app, None) if app == solver => self.solver = Some(app.to_string()),
            _ => miss(self, describe(r), false),
        }
    }

    fn radiation_mut(&mut self, region: &str) -> &mut Radiation {
        let rad = self.radiation.get_or_insert_with(|| Radiation {
            region: region.to_string(),
            lai_region: None,
            view_factors: false,
            solar_ray_tracing: false,
        });
        rad.region = region.to_string();
        rad
    }

    /// The scripts for `version`: `(file name, text)` for `Allprepare`, `Allrun` and `Allclean`.
    ///
    /// Names and paths come from the case's scripts and files, so they are untrusted: a name
    /// that isn't one path component, a path that leaves the case, or either with a control
    /// character or a leading `-` is refused (see `safe_name`, `safe_path`); the rest are
    /// quoted where the shell needs it.
    pub fn generate(&self, version: OfVersion) -> Result<Vec<(&'static str, String)>, ScriptError> {
        // A background is the first step, without a blockMesh after it (as the description reads it).
        for m in &self.meshes {
            if let MeshBuild::Root(steps) = &m.build {
                let later = steps.iter().skip(1).any(|st| matches!(st, RootStep::Background(_)));
                let replaced =
                    m.build.background().is_some() && steps.iter().any(|st| matches!(st, RootStep::BlockMesh(_)));
                if later || replaced {
                    return Err(ScriptError::Background {
                        region: m.region.clone(),
                        why: "background is its mesh's first step, without a blockMesh after it".into(),
                    });
                }
            }
        }
        let (names, paths) = self.words();
        if let Some(bad) =
            names.into_iter().find(|w| !safe_name(w)).or_else(|| paths.into_iter().find(|p| !safe_path(p)))
        {
            return Err(ScriptError::Unsafe(bad.to_string()));
        }
        for m in &self.meshes {
            if let MeshBuild::Split(sp) = &m.build
                && let Err(why) = self.split_ok(&m.region, sp)
            {
                return Err(ScriptError::Split { region: m.region.clone(), why });
            }
            if let Some(of) = m.build.background()
                && let Err(why) = self.background_ok(&m.region, of)
            {
                return Err(ScriptError::Background { region: m.region.clone(), why });
            }
        }
        Ok(vec![
            ("Allprepare", self.allprepare(version)),
            ("Allrun", self.allrun(version)),
            ("Allclean", self.allclean()),
        ])
    }

    /// What the scripts are written with: (names: regions, fields, files, the solver — single
    /// path components; paths: dictionaries and backups, relative to the case).
    fn words(&self) -> (Vec<&str>, Vec<&str>) {
        let mut names: Vec<&str> = self.regions.iter().map(String::as_str).collect();
        let mut paths = Vec::new();
        for m in &self.meshes {
            names.push(&m.region);
            match &m.build {
                MeshBuild::Root(steps) => {
                    for st in steps {
                        match st {
                            RootStep::BlockMesh(d) | RootStep::SnappyHexMesh(d) => paths.push(d.as_str()),
                            RootStep::Background(of) => names.push(of),
                            RootStep::CreatePatch => {}
                        }
                    }
                }
                MeshBuild::Split(sp) => {
                    names.push(&sp.of);
                    names.extend(sp.zone.as_deref());
                    paths.push(&sp.dict);
                }
                MeshBuild::Block => {}
            }
            for st in &m.steps {
                match st {
                    RegionStep::Sets { setset_batch: Some(b) } => paths.push(b),
                    RegionStep::SetFields { restore } => {
                        for (b, f) in restore {
                            paths.push(b);
                            names.push(f);
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(r) = &self.radiation {
            names.push(&r.region);
            names.extend(r.lai_region.as_deref());
        }
        names.extend(self.solver.as_deref());
        for (r, files) in &self.constant_files {
            names.push(r);
            names.extend(files.iter().map(String::as_str));
        }
        (names, paths)
    }

    /// Whether the script can split `region` as `sp` says: the zone known, and neither it nor
    /// [`SPLIT_REST`] a region of the case (the split's clean-up removes their directories), the
    /// copied region another one, built before it.
    fn split_ok(&self, region: &str, sp: &Split) -> Result<(), String> {
        let Some(zone) = sp.zone.as_deref() else {
            return Err("the cell zone it is split by isn't known: name it (mesh.split)".into());
        };
        if sp.of == region {
            return Err("it is split from its own mesh: name another region".into());
        }
        for (name, what) in [(zone, "the zone"), (SPLIT_REST, "the part outside the zone")] {
            if self.regions.iter().chain(&self.case_regions).any(|r| r == name)
                || self.meshes.iter().any(|m| m.region == name)
            {
                return Err(format!(
                    "{what} is named {name}, as a region of the case: the split's clean-up would remove that region's directories"
                ));
            }
        }
        if let Some(n) = self.regions.iter().chain(&self.case_regions).find(|r| part_name(r)) {
            return Err(format!(
                "the case has a region named {n}, as splitMeshRegions names the parts outside the zone: rename it"
            ));
        }
        match self.split_zones.iter().find(|(r, _)| r == region).map(|(_, z)| z) {
            Some(DictZones::Missing) => {
                return Err(match crate::topo_set::unread(&crate::topo_set::in_case(&sp.dict), &self.case_regions) {
                    Some(why) => format!(
                        "{} isn't there: the zone {zone} can't be made, and workflow.dictionaries doesn't write it there ({why}): give the split a file in system/ (mesh.split, dict)",
                        sp.dict
                    ),
                    None => format!(
                        "{} isn't there: the zone {zone} can't be made (workflow.zone describes it in region {}, workflow.dictionaries writes the file)",
                        sp.dict, sp.of
                    ),
                });
            }
            Some(DictZones::Unclear) => {
                return Err(format!(
                    "which cell zones {} makes can't be told (it doesn't read, or uses #include or a macro): splitMeshRegions would split off every one; write its actions out",
                    sp.dict
                ));
            }
            Some(DictZones::Made(made)) if !made.iter().any(|z| z == zone) => {
                return Err(if made.is_empty() {
                    format!(
                        "{} doesn't make the cell zone {zone}: splitMeshRegions would split nothing off; make {zone} there (workflow.zone describes it in region {}, workflow.dictionaries writes the file)",
                        sp.dict, sp.of
                    )
                } else {
                    // Other zones there: the case's own file workflow.dictionaries leaves as it
                    // is; umcfGui's it writes again.
                    if self.split_generated.iter().any(|r| r == region) {
                        format!(
                            "{} doesn't make the cell zone {zone} but others ({}): splitMeshRegions would split nothing off; workflow.dictionaries writes it again from the zones of region {} (workflow.zone describes {zone} there)",
                            sp.dict,
                            made.join(", "),
                            sp.of
                        )
                    } else {
                        format!(
                            "{} doesn't make the cell zone {zone} but others ({}), which workflow.dictionaries leaves as they are: make only {zone} there by hand, or give the split a file of its own (mesh.split, dict)",
                            sp.dict,
                            made.join(", ")
                        )
                    }
                });
            }
            _ => {}
        }
        if let Some((_, DictZones::Made(made))) = self.split_zones.iter().find(|(r, _)| r == region) {
            let others: Vec<&str> = made.iter().map(String::as_str).filter(|z| *z != zone).collect();
            if !others.is_empty() {
                return Err(format!(
                    "{} makes other cell zones too ({}): splitMeshRegions would split them off as well (their meshes written to constant/<zone>); make only {zone} there",
                    sp.dict,
                    others.join(", ")
                ));
            }
        }
        if part_name(zone) {
            return Err(format!("the zone is named {zone}, as splitMeshRegions names the parts outside it"));
        }
        let built_before = self.meshes.iter().take_while(|m| m.region != region).any(|m| m.region == sp.of);
        if !built_before {
            return Err(format!("{} isn't built before it: its mesh can't be copied", sp.of));
        }
        if !sp.dict.contains('/') {
            return Err(format!("{} is not in a directory of the case (system/…)", sp.dict));
        }
        Ok(())
    }

    /// Whether region `region` can start from the background mesh of `of`: another region,
    /// built before it by steps of its own that start with `blockMesh` (not from a background
    /// itself). `Ok` when it can; `Err` with why not.
    pub fn background_ok(&self, region: &str, of: &str) -> Result<(), String> {
        background_ok(self.meshes.iter().map(|m| (m.region.as_str(), &m.build)), region, of)?;
        // The kept copy's directory: not a region's, which the scripts would remove.
        let dir = background_dir(of);
        let name = dir.strip_prefix("constant/").unwrap_or(&dir);
        if self.regions.iter().chain(&self.case_regions).any(|r| r == name)
            || self.meshes.iter().any(|m| m.region == name)
        {
            return Err(format!(
                "the case has a region named {name}, where the background is kept: the scripts would remove that region's directory; rename it"
            ));
        }
        Ok(())
    }

    /// The regions whose background mesh a later region starts from.
    fn kept(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for of in self.meshes.iter().filter_map(|m| m.build.background()) {
            if !out.contains(&of) {
                out.push(of);
            }
        }
        out
    }

    fn allprepare(&self, version: OfVersion) -> String {
        let mut s = header("RunFunctions", "Builds the region meshes, sets and fields.");
        let kept = self.kept();
        if self.features {
            s.push_str("runApplication -o surfaceFeatures\n");
        }
        for m in &self.meshes {
            let r = q(&m.region);
            let rq = &r;
            s.push_str(&format!("\n# Region {}\n", m.region));
            match &m.build {
                MeshBuild::Block => s.push_str(&format!("runApplication -o -s {r} blockMesh -region {r}\n")),
                MeshBuild::Root(steps) => {
                    // Another dictionary than the default is passed with -dict: the case's own
                    // system/blockMeshDict is neither overwritten nor removed.
                    let dict =
                        |d: &str, default: &str| if d == default { String::new() } else { format!(" -dict {}", q(d)) };
                    for (i, st) in steps.iter().enumerate() {
                        match st {
                            RootStep::BlockMesh(d) => {
                                s.push_str(&format!("runApplication -o -s {rq} blockMesh{}\n", dict(d, BLOCK_DICT)));
                                // The background a later region starts from, kept as blockMesh made it.
                                // Marked as Allprepare's before the copy (one stopped part way is
                                // still its own); one there without the mark isn't removed.
                                if i == 0 && kept.contains(&m.region.as_str()) {
                                    let dir = background_dir(&m.region);
                                    let (k, mark) = (q(&dir), q(&format!("{dir}/{KEPT_MARK}")));
                                    s.push_str(&format!(
                                        "if [ -e {k} ] && [ ! -e {mark} ]\nthen\n    echo {} >&2\n    exit 1\nfi\n\
rm -rf {k}\nmkdir -p {k}\ntouch {mark}\ncp -r constant/polyMesh/. {k}/\n",
                                        q(&format!(
                                            "region {}: {dir} is there but has no {KEPT_MARK}, so Allprepare did not keep it: nothing is removed; move it away",
                                            m.region
                                        ))
                                    ));
                                }
                            }
                            RootStep::Background(of) => {
                                let k = q(&background_dir(of));
                                s.push_str(&format!(
                                    "rm -rf constant/polyMesh\ncp -r {k} constant/polyMesh\nrm -f constant/polyMesh/{KEPT_MARK}\n"
                                ));
                            }
                            RootStep::CreatePatch => {
                                s.push_str(&format!("runApplication -o -s {rq} createPatch -overwrite\n"))
                            }
                            RootStep::SnappyHexMesh(d) => s.push_str(&format!(
                                "runApplication -o -s {rq} snappyHexMesh -overwrite{}\n",
                                dict(d, SNAPPY_DICT)
                            )),
                        }
                    }
                    s.push_str(&format!(
                        "rm -rf constant/{rq}/polyMesh\nmv constant/polyMesh constant/{rq}/polyMesh\n"
                    ));
                    // A background no later region starts from any more: removed.
                    if let Some(of) = m.build.background()
                        && !self
                            .meshes
                            .iter()
                            .skip_while(|x| x.region != m.region)
                            .skip(1)
                            .any(|x| x.build.background() == Some(of))
                    {
                        s.push_str(&format!("rm -rf {}\n", q(&background_dir(of))));
                    }
                }
                MeshBuild::Split(sp) => s.push_str(&split_script(&m.region, sp, version)),
            }
            for st in &m.steps {
                match st {
                    RegionStep::CreatePatch => {
                        s.push_str(&format!("runApplication -o -s {r} createPatch -region {r} -overwrite\n"))
                    }
                    RegionStep::ChangeDictionary => {
                        s.push_str(&format!("runApplication -o -s {r} changeDictionary -region {r}\n"))
                    }
                    RegionStep::Sets { setset_batch: Some(b) } if version == OfVersion::V8 => {
                        s.push_str(&format!("runApplication -o -s {r} setSet -region {r} -batch {} -noVTK\n", q(b)));
                    }
                    RegionStep::Sets { .. } => s.push_str(&format!("runApplication -o -s {r} topoSet -region {r}\n")),
                    RegionStep::SetFields { restore } => {
                        for (backup, field) in restore {
                            let f = q(field);
                            s.push_str(&format!("rm -f 0/{r}/{f} 0/{r}/{f}.gz\ncp {} 0/{r}/{f}\n", q(backup)));
                        }
                        s.push_str(&format!("runApplication -o -s {r} setFields -region {r}\n"));
                    }
                }
            }
        }
        s
    }

    fn allrun(&self, version: OfVersion) -> String {
        let mut s = header(
            "RunFunctions",
            "Decomposes the regions, pre-processes the radiation and runs the solver in parallel.",
        );
        s.push_str("rm -rf processor*\n\n");
        // Region by region: -allRegions needs controlDict regionSolvers in OpenFOAM-12.
        let regions: Vec<String> = self.regions.iter().map(|r| q(r)).collect();
        let regions = regions.join(" ");
        s.push_str(&format!(
            "for r in {regions}\ndo\n    runApplication -o -s \"$r\" decomposePar -region \"$r\"\ndone\n"
        ));
        // Solver builds before 40f31d4 (June 2026) test for these dictionaries in
        // processor*/constant/<region>/ and run without the model when they're not there; later
        // builds read them from constant/. Copying them works with both.
        let copies: Vec<String> = self
            .constant_files
            .iter()
            .filter(|(_, files)| !files.is_empty())
            .map(|(r, files)| {
                let list: Vec<String> = files.iter().map(|f| format!("constant/{r}/{f}")).collect();
                let list: Vec<String> = list.iter().map(|f| q(f)).collect();
                format!("    cp {} \"$p\"/{}/\n", list.join(" "), q(&format!("constant/{r}")))
            })
            .collect();
        if !copies.is_empty() {
            s.push_str(&format!(
                "\n# Region dictionaries into each processor directory (urbanMicroclimateFoam before June 2026 reads them there)\nfor p in processor*\ndo\n{}done\n",
                copies.concat()
            ));
        }
        // runParallel takes the process count from system/decomposeParDict, and reads it even
        // when given -np. OpenFOAM-8 decomposes each region by its own
        // system/<r>/decomposeParDict, which a case may have instead: there mpirun is called
        // directly, with the count from the first region's.
        let v8 = version == OfVersion::V8;
        if let (true, Some(first)) = (v8, self.regions.first()) {
            s.push_str(&format!(
                "\nnProcs=$(foamDictionary -entry numberOfSubdomains -value {})\n",
                q(&format!("system/{first}/decomposeParDict"))
            ));
        }
        let par = |app: &str, region: Option<&str>, extra: &str| -> String {
            match (v8, region) {
                (true, Some(r)) => {
                    format!("mpirun -np \"$nProcs\" {app} -region {r}{extra} -parallel > log.{app}.{r} 2>&1\n")
                }
                (true, None) => format!("mpirun -np \"$nProcs\" {app}{extra} -parallel > log.{app} 2>&1\n"),
                (false, Some(r)) => format!("runParallel -o -s {r} {app} -region {r}{extra}\n"),
                (false, None) => format!("runParallel -o {app}{extra}\n"),
            }
        };
        if let Some(rad) = &self.radiation {
            let v = q(&rad.region);
            s.push('\n');
            // OpenFOAM-12 faceAgglomerate reads system/viewFactorsDict; viewFactorsGen and
            // solarRayTracingGen read system/<region>/. OpenFOAM-8 reads all from constant/<region>/.
            let dict = if v8 {
                String::new()
            } else {
                format!(" -dict {}", q(&format!("system/{}/viewFactorsDict", rad.region)))
            };
            s.push_str(&par("faceAgglomerate", Some(&v), &dict));
            if let Some(lai) = rad.lai_region.as_deref().map(q) {
                s.push_str(&par("calcLAI", Some(&lai), ""));
            }
            if rad.view_factors {
                s.push_str(&par("viewFactorsGen", Some(&v), ""));
            }
            if rad.solar_ray_tracing {
                s.push_str(&par("solarRayTracingGen", Some(&v), ""));
            }
        }
        if let Some(solver) = self.solver.as_deref().map(q) {
            s.push('\n');
            s.push_str(&par(&solver, None, ""));
        }
        if self.reconstruct {
            s.push_str(&format!(
                "\nfor r in {regions}\ndo\n    runApplication -o -s \"$r\" reconstructPar -region \"$r\"\ndone\n"
            ));
        }
        s
    }

    fn allclean(&self) -> String {
        let mut s = header("CleanFunctions", "Removes what Allprepare and Allrun made.");
        s.push_str("cleanCase\n");
        // The meshes Allprepare builds (OpenFOAM-8's cleanCase leaves region meshes); not the
        // meshes of regions it doesn't build.
        let built: Vec<String> = self.meshes.iter().map(|m| q(&m.region)).collect();
        if !built.is_empty() {
            s.push_str(&format!("\nfor r in {}\ndo\n    rm -rf \"constant/$r/polyMesh\"\ndone\n", built.join(" ")));
        }
        // The backgrounds kept, should Allprepare have stopped before removing them.
        // Only those Allprepare kept (marked).
        for of in self.kept() {
            let dir = background_dir(of);
            s.push_str(&format!("if [ -e {} ]\nthen\n    rm -rf {}\nfi\n", q(&format!("{dir}/{KEPT_MARK}")), q(&dir)));
        }
        if let Some(rad) = &self.radiation {
            let v = q(&format!("constant/{}", rad.region));
            s.push_str(&format!(
                "\n# Radiation pre-processing run serially\nfor f in {}\ndo\n    rm -f {v}/\"$f\" {v}/\"$f.gz\"\ndone\n",
                RADIATION_OUTPUTS.join(" ")
            ));
            if let Some(lai) = &rad.lai_region {
                let l = q(&format!("constant/{lai}"));
                s.push_str(&format!("rm -f {l}/divqrsw {l}/divqrsw.gz\n"));
            }
        }
        s
    }
}

/// The lines that split `region` from `sp.of`'s mesh: the copy
/// (without the zones it had), the zone made in it, the split, the part outside the zone moved
/// in, and only what the split made removed. With `-overwrite` the parts are written to
/// `constant/` in both versions, not to a time directory that depends on the time step;
/// `-noFields` writes none of the region's fields into them (it would read every field of
/// `0/<r>` on the copy). The split stops the script when the part outside the zone isn't
/// `region1` alone (a zone that takes no cells, or cuts the rest in two). OpenFOAM-8 reads a
/// `-dict` path given with `-region` below its first directory's region directory
/// (`system/air/topoSetDict` as `system/<r>/air/topoSetDict`), so the path goes up one there
/// (`system/../air/topoSetDict`); OpenFOAM-8 also writes each part's `fvSchemes` and
/// `fvSolution` into `system/<r>/<part>/`.
fn split_script(region: &str, sp: &Split, version: OfVersion) -> String {
    let r = &q(region);
    let of = q(&sp.of);
    let dict = match (version, sp.dict.split_once('/')) {
        (OfVersion::V8, Some((first, rest))) => format!("{first}/../{rest}"),
        _ => sp.dict.clone(),
    };
    let zone = q(sp.zone.as_deref().unwrap_or_default());
    let rest = SPLIT_REST;
    let mut s = format!("# the cells of {of} outside the cell zone {zone}\n");
    // Nothing is removed or written through a link (into another case, say): every directory
    // the split's lines write to or remove from is checked before the first of them.
    let raw_zone = sp.zone.as_deref().unwrap_or_default();
    let shown = split_dirs(region, raw_zone, version);
    let test: Vec<String> = split_dirs(r, &zone, version).iter().map(|l| format!("[ -L {l} ]")).collect();
    let message = format!(
        "region {region}: a directory the split writes to is a symbolic link ({}): nothing is removed through it",
        shown.join(", ")
    );
    s.push_str(&format!("if {}\nthen\n    echo {} >&2\n    exit 1\nfi\n", test.join(" || "), q(&message)));
    s.push_str(&format!(
        "rm -rf constant/{r}/polyMesh\nmkdir -p constant/{r}\ncp -r constant/{of}/polyMesh constant/{r}/polyMesh\n"
    ));
    s.push_str(&format!(
        "rm -rf constant/{r}/polyMesh/cellZones constant/{r}/polyMesh/cellZones.gz constant/{r}/polyMesh/sets\n"
    ));
    // What an earlier split left (no region is named so: see `split_ok`), so that the check
    // after this one sees only its parts.
    s.push_str(&format!("rm -rf {}\n", PARTS_LEFT));
    s.push_str(&format!("runApplication -o -s {r} topoSet -region {r} -dict {}\n", q(&dict)));
    s.push_str(&format!("runApplication -o -s {r} splitMeshRegions -region {r} -cellZones -overwrite -noFields\n"));
    // The message quoted whole: the names in it come from the case.
    let message = format!(
        "region {}: the split of {} by the cell zone {} left no single part outside it: the zone has no cells, or cuts the rest in pieces (log.splitMeshRegions.{})",
        region,
        sp.of,
        sp.zone.as_deref().unwrap_or_default(),
        region
    );
    s.push_str(&format!(
        "if [ ! -d constant/{rest}/polyMesh ] || [ -d constant/region2/polyMesh ]\nthen\n    echo {} >&2\n    exit 1\nfi\n",
        q(&message)
    ));
    s.push_str(&format!("rm -rf constant/{r}/polyMesh\nmv constant/{rest}/polyMesh constant/{r}/polyMesh\n"));
    s.push_str(&format!("rm -rf constant/{zone}/polyMesh\n"));
    let mut dirs = format!("constant/{rest} constant/{zone}");
    if version == OfVersion::V8 {
        let files: Vec<String> = [rest, zone.as_str()]
            .iter()
            .flat_map(|p| {
                ["fvSchemes", "fvSchemes.gz", "fvSolution", "fvSolution.gz"].map(|f| format!("system/{r}/{p}/{f}"))
            })
            .collect();
        s.push_str(&format!("rm -f {}\n", files.join(" ")));
        dirs.push_str(&format!(" system/{r}/{rest} system/{r}/{zone}"));
    }
    // Directories with anything else in them stay.
    s.push_str(&format!("rmdir {dirs} || true\n"));
    s.push_str(&format!(
        "rm -f constant/{r}/cellToRegion constant/{r}/cellToRegion.gz 0/{r}/cellToRegion 0/{r}/cellToRegion.gz\n"
    ));
    s
}

/// The meshes of the parts an earlier split left that the check after a split looks at
/// (`splitMeshRegions` names those outside every zone `region1`, `region2`, …), removed before
/// a split. Named, not a pattern: a pattern would also take a region's (`region1Solid`).
const PARTS_LEFT: &str = "constant/region1/polyMesh constant/region2/polyMesh";

/// Whether `name` is one `splitMeshRegions` may give a part outside every zone: `region` and a
/// number. No region of a case with a split may be named so.
pub fn part_name(name: &str) -> bool {
    name.strip_prefix("region").is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// The directories a split of `region` by `zone` writes to or removes from (as given: quoted
/// names for the script, raw ones for a message or a check): the region's own, the parts'
/// (`region1`, `region2`, the zone) in `constant/`, the region's start time (`0/<region>`,
/// whose `cellToRegion` map is removed), and in OpenFOAM-8 the parts' dictionaries in
/// `system/<region>/`. None may be a symbolic link.
pub fn split_dirs(region: &str, zone: &str, version: OfVersion) -> Vec<String> {
    let mut dirs = vec![
        format!("constant/{region}"),
        format!("constant/{SPLIT_REST}"),
        "constant/region2".to_string(),
        format!("constant/{zone}"),
        // The split's map is removed from it.
        format!("0/{region}"),
    ];
    if version == OfVersion::V8 {
        dirs.push(format!("system/{region}"));
        dirs.push(format!("system/{region}/{SPLIT_REST}"));
        dirs.push(format!("system/{region}/region2"));
        dirs.push(format!("system/{region}/{zone}"));
    }
    dirs
}

/// A copy of one region's mesh into another's, `cp -r constant/air/polyMesh
/// constant/vegetation/polyMesh` (or `constant/vegetation/`): (from, to).
fn split_copy(from: &[String], to: &str) -> Option<(String, String)> {
    let [f] = from else { return None };
    let of = f.trim_end_matches('/').strip_prefix("constant/")?.strip_suffix("/polyMesh")?;
    let t = to.trim_end_matches('/').strip_prefix("constant/")?;
    let region = match t.strip_suffix("/polyMesh") {
        Some(r) => r,
        None if to.ends_with('/') => t,
        None => return None,
    };
    let plain = |n: &str| !n.is_empty() && !n.contains('/') && !n.contains('*');
    // The split's part outside the zone put in is not a copy to split.
    (plain(of) && plain(region) && of != region && of != SPLIT_REST).then(|| (of.to_string(), region.to_string()))
}

/// A `-dict` path given with `-region`, as the file it names: OpenFOAM-8's way up from the
/// region's directory (`system/../air/topoSetDict`) as the path itself (`system/air/topoSetDict`).
fn region_dict(d: &str) -> String {
    match d.split_once("/../") {
        Some((first, rest)) if !first.contains('/') => format!("{first}/{rest}"),
        _ => d.to_string(),
    }
}

/// `splitMeshRegions`'s options a split by a cell zone has: `-region <r> -cellZones
/// [-overwrite] [-noFields]`.
fn split_args(args: &[String], region: &str) -> bool {
    args.iter().any(|a| a == "-cellZones")
        && args
            .iter()
            .all(|a| matches!(a.as_str(), "-region" | "-cellZones" | "-overwrite" | "-noFields") || a == region)
}

/// `topoSet`'s options on the copy: `-region <r> [-dict <path>]` (another option doesn't fit).
fn toposet_args(args: &[String], region: &str) -> bool {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-region" => {
                if it.next().map(String::as_str) != Some(region) {
                    return false;
                }
            }
            "-dict" => {
                if it.next().is_none() {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

/// The zones and sets of a copy of a mesh, taken away before its split:
/// `constant/vegetation/polyMesh/cellZones`, `…/sets`.
fn copy_zones(p: &str, region: &str) -> bool {
    p.trim_end_matches('/')
        .strip_prefix(&format!("constant/{region}/polyMesh/"))
        .is_some_and(|x| matches!(x, "cellZones" | "cellZones.gz" | "sets"))
        || p == "constant/region1/polyMesh"
        || p == "constant/region2/polyMesh"
}

/// A time directory's name (not the start time `0`): where `splitMeshRegions` without
/// `-overwrite` writes the parts.
fn is_time(s: &str) -> bool {
    !s.is_empty()
        && s.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '-' | '+'))
        && s.parse::<f64>().is_ok_and(|t| t > 0.0)
}

/// The split's part outside the zone put in as region `reg`'s mesh: `cp -r
/// 3600/region1/polyMesh constant/vegetation/`, `mv constant/region1/polyMesh
/// constant/vegetation/polyMesh`.
fn split_take(from: &[String], to: &str, reg: &str, timed: bool) -> bool {
    let [f] = from else { return false };
    let Some(dir) = f.trim_end_matches('/').strip_suffix(&format!("/{SPLIT_REST}/polyMesh")) else {
        return false;
    };
    let t = to.trim_end_matches('/');
    // Where this split wrote it: a time directory without `-overwrite`, `constant/` with it.
    let wrote_there = if timed { is_time(dir) } else { dir == "constant" };
    wrote_there && (t == format!("constant/{reg}") || t == format!("constant/{reg}/polyMesh"))
}

/// What a split of region `reg` by `zone` leaves that a script may take away: the parts
/// (`region1`, the zone, `region*`) in `constant/` and `0/`, or their meshes; their copies of
/// the region's `fvSchemes` and `fvSolution` in `system/<reg>/` (OpenFOAM-8); the region's
/// `cellToRegion` maps; and, after a split into a time directory (`timed`), a time directory.
fn split_leftover(p: &str, reg: &str, zone: Option<&str>, timed: bool) -> bool {
    let p = p.trim_end_matches('/');
    let part = |name: &str| name == SPLIT_REST || name == "region*" || Some(name) == zone;
    let under = |dir: &str, rest: &[&str]| {
        p.strip_prefix(dir).is_some_and(|x| {
            let (head, tail) = x.split_once('/').unwrap_or((x, ""));
            part(head) && (tail.is_empty() || rest.contains(&tail))
        })
    };
    let dicts = ["fvSchemes", "fvSchemes.gz", "fvSolution", "fvSolution.gz"];
    let map = |dir: &str| p.strip_prefix(&format!("{dir}/{reg}/")).is_some_and(|x| x.starts_with("cellToRegion"));
    under("constant/", &["polyMesh"])
        || under("0/", &[])
        || under(&format!("system/{reg}/"), &dicts)
        || map("constant")
        || map("0")
        || (timed && is_time(p))
}

/// The zone a split's clean-up names: `system/vegetation/trees` or `constant/trees/polyMesh`
/// (not `region1`, not the region split, not a pattern, not a dictionary's name).
fn split_zone(p: &str, reg: &str) -> Option<String> {
    let p = p.trim_end_matches('/');
    let z = match p.strip_prefix(&format!("system/{reg}/")) {
        Some(z) => z,
        None => p.strip_prefix("constant/")?.strip_suffix("/polyMesh").filter(|z| *z != reg)?,
    };
    let dictionary = z.ends_with("Dict")
        || z.contains('.')
        || matches!(z, "fvSchemes" | "fvSolution" | "fvConstraints" | "fvModels" | "fvOptions" | "controlDict");
    let plain = !z.is_empty() && !z.contains(['/', '*', '?', '[']) && !z.starts_with("region") && !dictionary;
    plain.then(|| z.to_string())
}

/// A split read, waiting for its part outside the zone to be put in as the region's mesh.
struct DoneSplit {
    region: String,
    split: Split,
    /// Into a time directory (without `-overwrite`).
    timed: bool,
    /// The part was put in place (`cp`/`mv` of `region1/polyMesh`).
    taken: bool,
    /// The copy, the `topoSet` and the split, with what they run.
    lines: Vec<(usize, String)>,
}

impl DoneSplit {
    /// At the next split or the script's end: a split whose part was never put in place
    /// built no mesh (the region keeps the one it had, its steps found it or were listed), and
    /// its lines are listed.
    fn end(self, wf: &mut Workflow, script: &str) {
        if self.taken {
            return;
        }
        let region = self.region;
        for (line, what) in self.lines {
            wf.unmatched.push(Unmatched {
                script: script.to_string(),
                line,
                what: format!("{what} (the part outside the zone is never put in constant/{region}/polyMesh)"),
                redundant: false,
            });
        }
    }
}

/// A copy of a region's mesh, and the `topoSet` on it, waiting for `splitMeshRegions`.
struct PendingSplit {
    region: String,
    of: String,
    dict: Option<String>,
    /// The script's lines so far, with what they run: reported when no split follows.
    lines: Vec<(usize, String)>,
}

impl PendingSplit {
    fn unused(self, wf: &mut Workflow, script: &str) {
        for (line, what) in self.lines {
            wf.unmatched.push(Unmatched { script: script.to_string(), line, what, redundant: false });
        }
    }
}

/// The cell zones a `topoSetDict` makes: the names of its `cellZoneSet` actions.
pub fn zones_made(doc: &umcf_foam_dict::Document) -> Vec<String> {
    zones_told(doc).unwrap_or_else(|| zones_seen(doc))
}

/// The cell zones a `topoSetDict` makes, when they can be told (its `cellZoneSet` actions in
/// order: `new` and `clear` make a zone, a `remove` takes it away): `None` when an action other
/// than those is on a zone not made yet (topoSet would stop: the copy has no zones), or when the file has a directive or macro, a key
/// given twice (at its top or in an action), a `cellZoneSet` action without one plain `action`,
/// or `actions` isn't a list of plain dictionaries whose `name` and `type`
/// are single words (an `#include`, a `$macro`: what OpenFOAM reads may make others).
pub fn zones_told(doc: &umcf_foam_dict::Document) -> Option<Vec<String>> {
    use umcf_foam_dict::{Item, Node};
    // Entries only, each key once (OpenFOAM takes the last of a key given twice, the reader the
    // first).
    let plain = |d: &umcf_foam_dict::Dict| {
        let mut keys = std::collections::HashSet::new();
        d.items.iter().all(|i| matches!(i, Item::Entry(_))) && d.keys().all(|k| keys.insert(k))
    };
    if !plain(&doc.root) {
        return None;
    }
    let Some(entry) = doc.get(&["actions"]) else { return Some(Vec::new()) };
    let [Node::List { items, .. }] = entry.value.as_slice() else { return None };
    let mut out: Vec<String> = Vec::new();
    for item in items {
        let Node::Dict { body, .. } = item else { return None };
        if !plain(body) {
            return None;
        }
        let word = |k: &str| match body.get(k).and_then(|e| e.words()).as_deref() {
            Some([w]) if !w.starts_with('$') && !w.starts_with('#') => Some(crate::description::unescaped(w)),
            _ => None,
        };
        let (Some(kind), Some(name)) = (word("type"), word("name")) else { return None };
        if kind == "cellZoneSet" {
            // In order: `new` and `clear` make the zone, `remove` takes it away; the others
            // (`add`, `subset`, `delete`, `invert`, …) read a zone there already, and topoSet
            // stops on one that isn't (the copy's zones are taken out first).
            let action = word("action")?;
            if !matches!(action.as_str(), "new" | "clear" | "remove") && !out.contains(&name) {
                return None;
            }
            apply(&mut out, name, &action);
        }
    }
    Some(out)
}

/// A `cellZoneSet` action on the zones made so far: `remove` takes `name` away, any other
/// leaves it made (`new`, `clear`, and those on a zone there: `add`, `subset`, …; the zone
/// is there, even empty).
fn apply(out: &mut Vec<String>, name: String, action: &str) {
    if action == "remove" {
        out.retain(|z| *z != name);
    } else if !out.contains(&name) {
        out.push(name);
    }
}

/// The cell zones a `topoSetDict` names in its plain `cellZoneSet` actions, what can be read.
fn zones_seen(doc: &umcf_foam_dict::Document) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let Some(entry) = doc.get(&["actions"]) else { return out };
    let [umcf_foam_dict::Node::List { items, .. }] = entry.value.as_slice() else { return out };
    for item in items {
        let umcf_foam_dict::Node::Dict { body, .. } = item else { continue };
        let word = |k: &str| match body.get(k).and_then(|e| e.words()).as_deref() {
            Some([w]) => Some(crate::description::unescaped(w)),
            _ => None,
        };
        if word("type").as_deref() == Some("cellZoneSet")
            && let Some(name) = word("name")
        {
            apply(&mut out, name, word("action").as_deref().unwrap_or("new"));
        }
    }
    out
}

/// A name the scripts may be written with: one path component (no `/`, not `.` or `..`), no
/// control character (a newline would end a comment or command and start another), no leading
/// `-` (an option even when quoted).
fn safe_name(s: &str) -> bool {
    !s.is_empty() && !s.contains('/') && s != "." && s != ".." && safe_word(s)
}

/// A path the scripts may be written with: relative, inside the case (no `..` component).
fn safe_path(p: &str) -> bool {
    !p.is_empty() && !p.starts_with('/') && !p.split('/').any(|c| c == "..") && safe_word(p)
}

fn safe_word(s: &str) -> bool {
    !s.chars().any(char::is_control) && !s.starts_with('-')
}

/// A word for the shell: as it is when it has only safe characters, else single-quoted.
fn q(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "_./+-:@%".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// Whether `region` can start from the background mesh of `of`, the regions' meshes in the order
/// they are built given: `of` another region, built before it by steps of its own that start
/// with `blockMesh`.
pub fn background_ok<'a>(
    meshes: impl IntoIterator<Item = (&'a str, &'a MeshBuild)>,
    region: &str,
    of: &str,
) -> Result<(), String> {
    if of == region {
        return Err("it starts from its own background: name another region".into());
    }
    // The directory it is kept in is one name, as long as a file system takes.
    let dir = background_dir(of);
    if dir.strip_prefix("constant/").unwrap_or(&dir).len() > KEPT_NAME_MAX {
        return Err(format!(
            "the directory it would be kept in, polyMesh.background.{of}, is longer than a file name may be ({KEPT_NAME_MAX} bytes): give region {of} a shorter name"
        ));
    }
    let mut before = None;
    for (r, b) in meshes {
        if r == region {
            break;
        }
        if r == of {
            before = Some(b);
        }
    }
    match before {
        None => Err(format!("{of} isn't built before it (or has no mesh): its background can't be kept for it")),
        Some(MeshBuild::Root(steps)) if matches!(steps.first(), Some(RootStep::BlockMesh(_))) => Ok(()),
        Some(MeshBuild::Root(_)) => {
            Err(format!("{of}'s mesh starts from a background too: name the region whose blockMesh made it"))
        }
        Some(_) => Err(format!(
            "{of}'s mesh isn't built in constant/polyMesh by steps starting with blockMesh: there is no background to keep"
        )),
    }
}

/// The longest shell pattern (or name) [`glob`] matches; a longer one is taken as matching. A
/// kept background's directory name is at most this long too.
const GLOB_MAX: usize = 255;

/// The longest path of a removal or move the reading matches against a kept copy (Linux's
/// `PATH_MAX`); a longer one answers [`takes`]'s doubt.
const PATH_MAX: usize = 4096;

/// The most pattern matches a script's reading makes; after them, [`takes`] answers its doubt
/// (a kept copy counts as gone, a made directory as still there): with [`GLOB_MAX`] and
/// [`PATH_MAX`] it bounds the work.
const GLOB_CALLS: usize = 10_000;

/// The parts of a script's path, as the shell finds it: without `.` and empty parts
/// (`./constant//polyMesh` is `constant/polyMesh`).
fn parts(p: &str) -> impl Iterator<Item = &str> {
    p.split('/').filter(|x| !x.is_empty() && *x != ".")
}

/// Whether removing or moving `path` (a script's, perhaps a pattern) takes away the directory
/// `dir` of the case: it is `dir` or one above it, each part as the shell matches it
/// (`*/polyMesh.bckp`, `constant`), or, with `inside`, something inside it (`dir/points`,
/// `dir/*`). Inside, the parts down to `dir` must be written out, as a pattern there
/// (`constant/*/polyMesh`) names the copy only through a file it may not hold. An absolute path
/// (or one starting with `..`) is outside the case. Where it can't tell (a `..` part further
/// in, a part over [`GLOB_MAX`] bytes, a path over [`PATH_MAX`] bytes, or past [`GLOB_CALLS`]
/// pattern matches) it answers `doubt`: what errs on the safe side for the caller.
fn takes(path: &str, dir: &str, inside: bool, doubt: bool, calls: &std::cell::Cell<usize>) -> bool {
    // Longer than a path the system takes (`rm` fails on it): bounds the work for each copy.
    if path.len() > PATH_MAX {
        return doubt;
    }
    let (p, d): (Vec<&str>, Vec<&str>) = (parts(path).collect(), parts(dir).collect());
    if path.starts_with('/') || p.first() == Some(&"..") {
        return false;
    }
    if p.contains(&"..") {
        return doubt;
    }
    if p.is_empty() || d.is_empty() {
        return false;
    }
    if p.len() > d.len() {
        return inside && p.iter().zip(&d).all(|(a, b)| a == b);
    }
    p.iter().zip(&d).all(|(pn, dn)| {
        pn == dn
            || pn.contains(['*', '?', '[']) && {
                calls.set(calls.get().saturating_add(1));
                if calls.get() > GLOB_CALLS || pn.len() > GLOB_MAX || dn.len() > GLOB_MAX {
                    doubt
                } else {
                    glob(pn, dn)
                }
            }
    })
}

/// Whether the shell pattern `pattern` (`*`, `?`, `[…]` with ranges and `!` or `^`) matches the
/// name `name`, as `sh` does in the C locale. A pattern or name longer than [`GLOB_MAX`] is
/// taken as matching, a guard only: [`takes`] answers its doubt before. Work: pattern × name.
fn glob(pattern: &str, name: &str) -> bool {
    if pattern.len() > GLOB_MAX || name.len() > GLOB_MAX {
        return true;
    }
    // The pattern as items: any run, any one, a class (negated, its ranges), a character.
    enum Item {
        Star,
        One,
        Class(bool, Vec<(char, char)>),
        Char(char),
    }
    let chars: Vec<char> = pattern.chars().collect();
    let mut items = Vec::new();
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        i += 1;
        match c {
            '*' => {
                if !matches!(items.last(), Some(Item::Star)) {
                    items.push(Item::Star);
                }
            }
            '?' => items.push(Item::One),
            '[' => {
                // `]` first is part of the class; without a closing `]`, `[` is itself.
                let mut j = i;
                let negated = matches!(chars.get(j), Some('!' | '^'));
                if negated {
                    j += 1;
                }
                let first = j;
                let mut ranges = Vec::new();
                let mut closed = false;
                // A POSIX class (`[:alpha:]`) isn't told: the class is taken as any character.
                let mut posix = false;
                while let Some(&x) = chars.get(j) {
                    if x == '[' && chars.get(j + 1) == Some(&':') {
                        posix = true;
                        match chars.iter().skip(j + 2).position(|c| *c == ']') {
                            Some(k) => j += k + 3,
                            None => break,
                        }
                        continue;
                    }
                    if x == ']' && j > first {
                        closed = true;
                        break;
                    }
                    match (chars.get(j + 1), chars.get(j + 2)) {
                        (Some('-'), Some(&hi)) if hi != ']' => {
                            ranges.push((x, hi));
                            j += 3;
                        }
                        _ => {
                            ranges.push((x, x));
                            j += 1;
                        }
                    }
                }
                if closed && posix {
                    items.push(Item::One);
                    i = j + 1;
                } else if closed {
                    items.push(Item::Class(negated, ranges));
                    i = j + 1;
                } else {
                    items.push(Item::Char('['));
                }
            }
            c => items.push(Item::Char(c)),
        }
    }
    // reach[k]: the first k items can match the name so far.
    let mut reach = vec![false; items.len() + 1];
    if let Some(r) = reach.first_mut() {
        *r = true;
    }
    let stars = |reach: &mut Vec<bool>| {
        for (k, item) in items.iter().enumerate() {
            if matches!(item, Item::Star)
                && reach.get(k).copied().unwrap_or(false)
                && let Some(r) = reach.get_mut(k + 1)
            {
                *r = true;
            }
        }
    };
    stars(&mut reach);
    for c in name.chars() {
        let mut next = vec![false; items.len() + 1];
        for (k, item) in items.iter().enumerate() {
            if !reach.get(k).copied().unwrap_or(false) {
                continue;
            }
            let (stay, step) = match item {
                Item::Star => (true, false),
                Item::One => (false, true),
                Item::Class(neg, ranges) => (false, ranges.iter().any(|(lo, hi)| *lo <= c && c <= *hi) != *neg),
                Item::Char(x) => (false, *x == c),
            };
            if stay && let Some(r) = next.get_mut(k) {
                *r = true;
            }
            if step && let Some(r) = next.get_mut(k + 1) {
                *r = true;
            }
        }
        stars(&mut next);
        if !next.contains(&true) {
            return false;
        }
        reach = next;
    }
    reach.last().copied().unwrap_or(false)
}

/// A clean-up of where a background is about to be kept (`rm -rf <dir>`), with the directory
/// made again after it and marked as the script's, as the generated scripts do.
struct Cleared {
    dir: String,
    lines: Lines,
    made: bool,
    marked: bool,
}

/// The most directories made by mkdir the reading follows (each a `constant/polyMesh.*` name
/// of at most [`GLOB_MAX`] bytes, whatever the depth of the path mkdir was given).
const MAX_MADE: usize = 10_000;

/// Script lines and their steps, as listed when they don't fit.
type Lines = Vec<(usize, String)>;

/// A background mesh the script kept: where, for which region, the lines and steps that kept it
/// (with the clean-up before it), and whether a region was meshed from it.
struct Kept {
    dir: String,
    region: String,
    lines: Lines,
    used: bool,
}

/// Whether `to` is where a background mesh could be kept: a directory `polyMesh.*` of
/// `constant/` (`constant/polyMesh.background.air`, the tutorials' `constant/polyMesh.bckp`).
fn keep_dir(to: &str) -> bool {
    to.trim_end_matches('/').strip_prefix("constant/").is_some_and(|d| {
        d.starts_with("polyMesh.") && d.len() <= KEPT_NAME_MAX.min(GLOB_MAX) && !d.contains(['/', '*', '?', '['])
    })
}

fn header(functions: &str, what: &str) -> String {
    let stop = if functions == "RunFunctions" { "set -e\n" } else { "" };
    format!(
        "#!/bin/sh\n# {what}\n# {}\ncd \"${{0%/*}}\" || exit 1\n. \"$WM_PROJECT_DIR/bin/tools/{functions}\"\n{stop}\n",
        crate::blocks::GENERATED
    )
}

/// The scripts that make up the workflow (not job wrappers or migration helpers).
pub fn is_workflow_script(path: &str) -> bool {
    matches!(path, "Allprepare" | "Allrun" | "Allrun.pre" | "Allmesh")
}

fn is_radiation(app: &str) -> bool {
    matches!(app, "faceAgglomerate" | "calcLAI" | "viewFactorsGen" | "solarRayTracingGen")
}

/// Dictionaries copied into place for one step and removed after.
fn is_temporary(p: &str) -> bool {
    matches!(p, "system/blockMeshDict" | "system/snappyHexMeshDict")
}

/// `cp 0/air.bckp/LAD 0/air/` or `cp 0/air.bckp/LAD 0/air/LAD`: (region, backup, field). Not
/// a whole directory (`cp -r 0.orig/air 0/air`): the destination must be a directory in `0/`
/// (`0/<r>/`) or name the same file there.
fn backup_restore(from: &[String], to: &str) -> Option<(String, String, String)> {
    let src = from.first()?;
    let (dir, field) = src.rsplit_once('/')?;
    let rest = to.trim_end_matches('/').strip_prefix("0/")?;
    let region = if to.ends_with('/') {
        rest
    } else {
        let (r, f) = rest.split_once('/')?;
        if f != field {
            return None;
        }
        r
    };
    let ok = !region.is_empty() && !region.contains('/') && !dir.starts_with("constant");
    ok.then(|| (region.to_string(), src.clone(), field.to_string()))
}

/// A step as the shell command it came from.
pub fn describe_step(k: &StepKind) -> String {
    match k {
        StepKind::Run(r) => describe(r),
        StepKind::Copy { from, to } => format!("cp {} {to}", from.join(" ")),
        StepKind::Move { from, to } => format!("mv {} {to}", from.join(" ")),
        StepKind::Remove { paths } => format!("rm {}", paths.join(" ")),
        StepKind::MakeDir { paths } => format!("mkdir {}", paths.join(" ")),
        StepKind::Write { path } => format!("> {path}"),
        StepKind::Clean { function } => function.clone(),
        StepKind::Call { script } => format!("./{script}"),
        StepKind::Other { command } => command.clone(),
    }
}

fn describe(r: &Run) -> String {
    let mut s = r.app.clone();
    for a in &r.args {
        s.push(' ');
        s.push_str(a);
    }
    s
}

#[cfg(test)]
#[path = "workflow_tests.rs"]
mod tests;
