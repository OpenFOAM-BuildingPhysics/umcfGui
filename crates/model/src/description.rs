//! The case's workflow description, `system/umcfWorkflow` (see `docs/common-workflow.md`): an
//! OpenFOAM-style dictionary that travels with the case. It names every region with its kind,
//! how its mesh is built and the steps after, the patches with their roles and partners, a
//! solid's materials, the cell zones its steps make, the radiation pre-processing and the solver.
//!
//! [`Description::import`] makes one from a case (its scripts, read into a
//! [`crate::workflow::Workflow`], and its meshes); [`Description::write`] gives the file's text;
//! [`Description::read`] reads a file back, naming each problem; [`Description::workflow`] is the
//! workflow the scripts are written from.
//!
//! ```c++
//! version     12;
//! regions
//! {
//!     air
//!     {
//!         kind        fluid;
//!         mesh        ( blockMesh "system/blockMeshDict.air" createPatch snappyHexMesh "system/snappyHexMeshDict.air" );
//!         steps       ( changeDictionary topoSet setFields ( ( "0/air.bckp/LAD" LAD ) ) );
//!         patches
//!         {
//!             west        { role inlet; }
//!             street      { role coupled; partner ( street street ); }
//!         }
//!     }
//!     street
//!     {
//!         kind        solid;
//!         mesh        blocks;
//!         …
//!         materials
//!         {
//!             soil        { model Soil; }
//!             brick       { model Hamstad5Brick; }
//!         }
//!         zones
//!         {
//!             soil        { min ( -1000 -1000 -10 ); max ( 1000 1000 -0.1 ); }
//!             brick       { min ( -1000 -1000 -0.1 ); max ( 1000 1000 10 ); }
//!         }
//!     }
//! }
//! radiation   { region vegetation; lai air; viewFactors yes; solarRayTracing yes; }
//! components  ( grass temperatureLimit );
//! solver      urbanMicroclimateFoam;
//! reconstruct yes;
//! ```

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use umcf_core::OfVersion;
use umcf_foam_dict::{Document, Entry, Node, unquote};

use crate::blocks::BlockGrid;
use crate::mesh_box::MeshBox;
use crate::snappy::Snappy;
use crate::workflow::{MeshBuild, Radiation, RegionMesh, RegionStep, RootStep, Split, Workflow};
use crate::{Case, Patch, RegionKind};

/// Where the description is.
pub const PATH: &str = "system/umcfWorkflow";

const BLOCK_DICT: &str = "system/blockMeshDict";
const SNAPPY_DICT: &str = "system/snappyHexMeshDict";

/// What a patch is for: its type, partner and boundary conditions follow from it (the coupling
/// rules of `docs/case-requirements.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Inlet,
    Outlet,
    /// A side of the domain the wind passes along (`slip`, `symmetry`), or a solid's side.
    Side,
    Top,
    Ground,
    /// Coupled to a patch of another region (`mappedWall`): a fluid's wall to a solid, or a
    /// vegetation region's wall mapped to its air twin (such a patch, or another wall of the air).
    Coupled,
    /// The vegetation region's patch facing the trees (`air_to_vegetation`).
    Canopy,
    /// A solid's inner side (the room).
    Interior,
    /// A solid's bottom (the ground's lower end).
    Bottom,
    /// The radiation region's open sides and top.
    Sky,
}

impl Role {
    pub const ALL: [Role; 10] = [
        Role::Inlet,
        Role::Outlet,
        Role::Side,
        Role::Top,
        Role::Ground,
        Role::Coupled,
        Role::Canopy,
        Role::Interior,
        Role::Bottom,
        Role::Sky,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Role::Inlet => "inlet",
            Role::Outlet => "outlet",
            Role::Side => "side",
            Role::Top => "top",
            Role::Ground => "ground",
            Role::Coupled => "coupled",
            Role::Canopy => "canopy",
            Role::Interior => "interior",
            Role::Bottom => "bottom",
            Role::Sky => "sky",
        }
    }

    pub fn parse(s: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.name() == s)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PatchDesc {
    pub name: String,
    /// `None`: not known (the import couldn't tell; listed in its notes).
    pub role: Option<Role>,
    /// The region and patch it is coupled to.
    pub partner: Option<(String, String)>,
    /// The patches `createPatch` makes it of (`constructFrom patches`), in its region's
    /// `createPatchDict`; a name that isn't a plain word is a pattern. Empty: not made by
    /// `createPatch`.
    pub from: Vec<String>,
    /// Its type (`type`) for `createPatch` to make it of, over the one its role gives: a
    /// plain wall without a partner (the canyons' `buildings`), or a patch without a role.
    pub kind: Option<String>,
    /// How `faceAgglomerate` coarsens it, a patch of the radiation region
    /// ([`crate::view_factors`]); `None`: by its role.
    pub view_factors: Option<crate::view_factors::Agglomeration>,
}

/// A solid's material: the cell zone of its name is built of it
/// (`solid/updatebuildingMaterials.H`), its coefficients in the region's `transportProperties`.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialDesc {
    pub name: String,
    /// Its `buildingMaterialModel` (`Hamstad5Brick`); `None`: not given.
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RegionDesc {
    pub name: String,
    /// Fluid, solid or vegetation (never [`RegionKind::Single`]).
    pub kind: RegionKind,
    /// How the mesh is built; `None` when the workflow doesn't build it.
    pub mesh: Option<MeshBuild>,
    /// The steps after the mesh.
    pub steps: Vec<RegionStep>,
    pub patches: Vec<PatchDesc>,
    /// A solid's materials, in the order of its `buildingMaterials`; none for other kinds.
    pub materials: Vec<MaterialDesc>,
    /// The grid of blocks its `blockMeshDict` is written from ([`crate::blocks`]); `None`: not
    /// described (the dictionary is the case's own).
    pub blocks: Option<BlockGrid>,
    /// The box around the case's surfaces its blocks were made from ([`crate::mesh_box`]);
    /// `None`: none (the blocks are given as they are, or there are none).
    pub mesh_box: Option<MeshBox>,
    /// The surfaces, boxes and inside point its `snappyHexMeshDict` is written from
    /// ([`crate::snappy`]); `None`: not described (the dictionary is the case's own).
    pub snappy: Option<Snappy>,
    /// The cell zones its steps (`topoSet`, OpenFOAM-8's `setSet`), or a split from it, make
    /// ([`crate::topo_set`]), in order.
    pub zones: Vec<crate::topo_set::CellZone>,
}

/// The components a case has that its regions don't tell (the air, the solids' heat and
/// moisture and the vegetation are its regions' kinds, the radiation is
/// [`Description::radiation`]). Each is switched on in the solver by a file or an entry of its
/// own (`umcf_schema::defaults`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Components {
    /// `grassProperties` in a fluid region, its `grassModel` not `none` nor `grass` off.
    pub grass: bool,
    /// A `limitTemperature` entry where the solver reads it ([`crate::settings::limit_file`]).
    pub temperature_limit: bool,
    /// The blending layer: `blending` in `controlDict`.
    pub blending: bool,
}

impl Components {
    /// The words of the description's `components` list, in its order, with whether each is
    /// on.
    pub fn words(&self) -> [(&'static str, bool); 3] {
        [("grass", self.grass), ("temperatureLimit", self.temperature_limit), ("blending", self.blending)]
    }

    /// Switches the component `word` names on; `false` when there is no such component.
    pub fn switch_on(&mut self, word: &str) -> bool {
        match word {
            "grass" => self.grass = true,
            "temperatureLimit" => self.temperature_limit = true,
            "blending" => self.blending = true,
            _ => return false,
        }
        true
    }
}

/// A case's `system/umcfWorkflow`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Description {
    /// The OpenFOAM version the scripts and dictionaries are for.
    pub version: Option<OfVersion>,
    /// In the order their meshes are built (regions without one last).
    pub regions: Vec<RegionDesc>,
    /// `surfaceFeatures` runs first.
    pub features: bool,
    pub radiation: Option<Radiation>,
    pub components: Components,
    /// The settings the case chose (`settings`); what isn't there is the default.
    pub settings: crate::settings::Settings,
    /// The solver run in parallel; `None`: the scripts run none.
    pub solver: Option<String>,
    pub reconstruct: bool,
}

/// One problem in a description file: where (`regions/air/mesh`) and what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub at: String,
    pub message: String,
}

impl Description {
    /// The description of `case` as its scripts and meshes have it, and notes on what the
    /// import couldn't tell (a patch without a known role, a region its scripts don't mesh, a
    /// step that doesn't fit).
    pub fn import(case: &Case) -> (Description, Vec<String>) {
        let wf = case.workflow();
        let mut notes = Vec::new();
        let mut order: Vec<&str> = wf.meshes.iter().map(|m| m.region.as_str()).collect();
        for r in &wf.regions {
            if !order.contains(&r.as_str()) {
                order.push(r);
            }
        }
        let air_roles = air_roles(case);
        let mut regions = Vec::new();
        for name in order {
            let Some(region) = case.region(name) else {
                notes.push(format!("region {name}: the scripts mesh it, but the case doesn't list it: left out"));
                continue;
            };
            if region.kind == RegionKind::Single {
                continue;
            }
            let mesh = wf.meshes.iter().find(|m| m.region == name);
            if mesh.is_none() {
                notes.push(format!("region {name}: the scripts don't build its mesh"));
            }
            let mut patches = Vec::new();
            for p in region.patches.iter().flatten() {
                if p.kind == "empty" {
                    continue;
                }
                let u = region
                    .field("U")
                    .and_then(|f| f.bcs.as_ref())
                    .and_then(|bcs| bcs.iter().find(|b| b.patch == p.name && !b.pattern))
                    .and_then(|b| b.kind.as_deref());
                let (role, partner) = infer(case, region.kind, p, u, &air_roles);
                if role.is_none() {
                    notes.push(format!("region {name}, patch {}: no role could be told ({})", p.name, p.kind));
                }
                patches.push(PatchDesc {
                    view_factors: None,
                    name: p.name.clone(),
                    role,
                    partner,
                    from: Vec::new(),
                    kind: None,
                });
            }
            let mut materials = Vec::new();
            if region.kind == RegionKind::Solid {
                match case_materials(case, name) {
                    Some((list, all)) => {
                        if !all {
                            notes.push(format!(
                                "region {name}: a material of its buildingMaterials isn't one plain entry with a plain name (a macro, a directive): left out"
                            ));
                        }
                        // Sets, not scans: the list may be very long.
                        let mut kept: HashSet<String> = HashSet::new();
                        let mut twice: HashSet<String> = HashSet::new();
                        for m in list {
                            if kept.contains(&m.name) {
                                // One note a name, however often it is listed again.
                                if !twice.contains(&m.name) {
                                    notes.push(format!(
                                        "region {name}, material {}: listed more than once: the first kept, the others (and their models) left out",
                                        m.name
                                    ));
                                    twice.insert(m.name);
                                }
                                continue;
                            }
                            kept.insert(m.name.clone());
                            if m.model.is_none() && m.model_given {
                                notes.push(format!(
                                    "region {name}, material {}: its buildingMaterialModel isn't a plain name (a macro, a directive): left out",
                                    m.name
                                ));
                            }
                            materials.push(MaterialDesc { name: m.name, model: m.model });
                        }
                    }
                    None => notes.push(format!("region {name}: no buildingMaterials list in {}", materials_file(name))),
                }
            }
            let blocks = mesh.and_then(|m| import_blocks(case, name, region.kind, &m.build, &patches, &mut notes));
            // The blocks its mesh starts from: its own, or those of the region whose background
            // it starts from (built, so read, before it), never its own then (its mesh doesn't
            // read them).
            let from = match mesh.and_then(|m| m.build.background()) {
                Some(of) => regions.iter().find(|x: &&RegionDesc| x.name == of).and_then(|x| x.blocks.as_ref()),
                None => blocks.as_ref(),
            };
            let snappy =
                mesh.and_then(|m| import_snappy(case, name, region.kind, &m.build, &patches, from, &mut notes));
            // A region without a mesh: its patches are those its blocks name, without a role.
            if region.patches.is_none()
                && let Some(g) = &blocks
            {
                for n in g.patch_names() {
                    if !patches.iter().any(|p| p.name == n) {
                        patches.push(PatchDesc {
                            view_factors: None,
                            name: n.to_string(),
                            role: None,
                            partner: None,
                            from: Vec::new(),
                            kind: None,
                        });
                    }
                }
            }
            if let Some(m) = mesh {
                import_created(case, name, region.kind, m, &mut patches, &mut notes);
            }
            regions.push(RegionDesc {
                name: name.to_string(),
                kind: region.kind,
                mesh: mesh.map(|m| m.build.clone()),
                steps: mesh.map(|m| m.steps.clone()).unwrap_or_default(),
                patches,
                materials,
                blocks,
                mesh_box: None,
                snappy,
                zones: Vec::new(),
            });
        }
        import_zones(case, &mut regions, &mut notes);
        // A blockMeshDict two regions' meshes read: written from one's blocks, it would change
        // the other's.
        let mut readers: std::collections::BTreeMap<String, Vec<&str>> = std::collections::BTreeMap::new();
        for r in &regions {
            if let Some(p) = r.mesh.as_ref().and_then(|m| crate::blocks::dict_path(&r.name, m)) {
                readers.entry(p).or_default().push(r.name.as_str());
            }
        }
        for (p, rs) in readers.iter().filter(|(_, rs)| rs.len() > 1) {
            notes.push(format!(
                "{p} is read by the meshes of regions {}: mesh.block writes it for none of them until each has its own",
                rs.join(", ")
            ));
        }
        // The same for a snappyHexMeshDict.
        let mut readers: std::collections::BTreeMap<String, Vec<&str>> = std::collections::BTreeMap::new();
        for r in &regions {
            if let Some(p) = r.mesh.as_ref().and_then(crate::snappy::dict_path) {
                readers.entry(p).or_default().push(r.name.as_str());
            }
        }
        for (p, rs) in readers.iter().filter(|(_, rs)| rs.len() > 1) {
            notes.push(format!(
                "{p} is read by the meshes of regions {}: mesh.snappy writes it for none of them until each has its own",
                rs.join(", ")
            ));
        }
        for u in &wf.unmatched {
            if !u.redundant {
                notes.push(format!("{} line {}: not in the description: {}", u.script, u.line, u.what));
            }
        }
        let (settings, settings_notes) = crate::settings::Settings::from_case(case);
        notes.extend(settings_notes);
        if let Some(rad) = &wf.radiation
            && let Some(r) = regions.iter_mut().find(|r| r.name == rad.region)
        {
            import_view_factors(case, r, &mut notes);
        }
        let d = Description {
            version: case.layout.version,
            components: case_components(case),
            settings,
            regions,
            features: wf.features,
            radiation: wf.radiation.clone(),
            solver: wf.solver.clone(),
            reconstruct: wf.reconstruct,
        };
        (d, notes)
    }

    /// The workflow the scripts are written from ([`Workflow::generate`]). The process counts
    /// and the files copied into `processor*/` come from the case, not the description.
    pub fn workflow(&self) -> Workflow {
        let mut wf = Workflow::default();
        wf.regions = self.regions.iter().map(|r| r.name.clone()).collect();
        wf.features = self.features;
        wf.meshes = self
            .regions
            .iter()
            .filter_map(|r| {
                let build = r.mesh.clone()?;
                Some(RegionMesh { region: r.name.clone(), build, steps: r.steps.clone() })
            })
            .collect();
        wf.radiation = self.radiation.clone();
        wf.solver = self.solver.clone();
        wf.reconstruct = self.reconstruct;
        wf
    }

    /// The scripts (`Allprepare`, `Allrun`, `Allclean`) written from the description for
    /// `version`, with what only the case can tell: the dictionaries in each described region's
    /// `constant/<region>/` that Allrun copies into `processor*/`. A name that isn't safe in a
    /// script is refused ([`Workflow::generate`]).
    pub fn scripts(
        &self,
        case: &Case,
        version: OfVersion,
    ) -> std::result::Result<Vec<(&'static str, String)>, crate::workflow::ScriptError> {
        let mut wf = self.workflow();
        wf.constant_files =
            case.workflow().constant_files.into_iter().filter(|(r, _)| self.region(r).is_some()).collect();
        wf.case_regions = case.regions.iter().map(|r| r.name.clone()).collect();
        wf.split_zones = self
            .regions
            .iter()
            .filter_map(|r| match &r.mesh {
                Some(MeshBuild::Split(sp)) => {
                    use crate::workflow::DictZones;
                    let dict = crate::topo_set::in_case(&sp.dict);
                    let zones = match case.dict(&dict) {
                        Some(doc) => crate::workflow::zones_told(doc).map_or(DictZones::Unclear, DictZones::Made),
                        None if case.exists(&dict) == Some(false) => DictZones::Missing,
                        // There, or not known not to be, but not read.
                        None => DictZones::Unclear,
                    };
                    Some((r.name.clone(), zones))
                }
                _ => None,
            })
            .collect();
        wf.split_generated = self
            .regions
            .iter()
            .filter(|r| match &r.mesh {
                Some(MeshBuild::Split(sp)) => case
                    .dict(&crate::topo_set::in_case(&sp.dict))
                    .is_some_and(|doc| crate::blocks::untouched(&doc.to_string())),
                _ => false,
            })
            .map(|r| r.name.clone())
            .collect();
        wf.generate(version)
    }

    pub fn region(&self, name: &str) -> Option<&RegionDesc> {
        self.regions.iter().find(|r| r.name == name)
    }

    /// The region whose blocks region `name`'s mesh starts from: itself, or the region whose
    /// background mesh it starts from ([`RootStep::Background`]), when that is in the description.
    pub fn background_region(&self, name: &str) -> Option<&RegionDesc> {
        let r = self.region(name)?;
        match r.mesh.as_ref().and_then(MeshBuild::background) {
            Some(of) => self.region(of),
            None => Some(r),
        }
    }

    /// The file's text.
    pub fn write(&self) -> String {
        let mut s = String::from(
            "/*--------------------------------*- C++ -*----------------------------------*\\\n\
             | umcfGui: the case's workflow (docs/common-workflow.md). Edit it with umcfGui's      |\n\
             | commands or by hand; the scripts and dictionaries are written from it.            |\n\
             \\*---------------------------------------------------------------------------*/\n\
             FoamFile\n{\n    format      ascii;\n    class       dictionary;\n    location    \"system\";\n    object      umcfWorkflow;\n}\n\n",
        );
        if let Some(v) = self.version {
            let _ = writeln!(s, "version     {};\n", number(v));
        }
        s.push_str("regions\n{\n");
        for r in &self.regions {
            let _ = writeln!(s, "    {}\n    {{", word(&r.name));
            let _ = writeln!(s, "        kind        {};", kind_name(r.kind));
            match &r.mesh {
                None => {}
                Some(MeshBuild::Block) => s.push_str("        mesh        blocks;\n"),
                Some(MeshBuild::Root(steps)) => {
                    let _ = writeln!(s, "        mesh        ( {} );", root_steps(steps));
                }
                Some(MeshBuild::Split(sp)) => {
                    let _ = write!(s, "        mesh        {{ from split; of {};", word(&sp.of));
                    if let Some(z) = &sp.zone {
                        let _ = write!(s, " zone {};", word(z));
                    }
                    if sp.dict != Split::default_dict(&sp.of) {
                        let _ = write!(s, " dict {};", quote(&sp.dict));
                    }
                    s.push_str(" }\n");
                }
            }
            if let Some(g) = &r.blocks {
                s.push_str(&g.entry("        "));
            }
            if let Some(b) = &r.mesh_box {
                s.push_str(&b.entry("        "));
            }
            if let Some(sn) = &r.snappy {
                s.push_str(&sn.entry("        "));
            }
            if !r.steps.is_empty() {
                let _ = writeln!(s, "        steps       ( {} );", region_steps(&r.steps));
            }
            if !r.patches.is_empty() {
                s.push_str("        patches\n        {\n");
                for p in &r.patches {
                    let mut body = String::new();
                    if let Some(role) = p.role {
                        let _ = write!(body, " role {};", role.name());
                    }
                    if let Some((region, patch)) = &p.partner {
                        let _ = write!(body, " partner ( {} {} );", word(region), word(patch));
                    }
                    if !p.from.is_empty() {
                        let _ = write!(body, " from ( {} );", p.from.join(" "));
                    }
                    if let Some(t) = &p.kind {
                        let _ = write!(body, " type {};", word(t));
                    }
                    if let Some(a) = &p.view_factors {
                        let _ = write!(body, " viewFactors {};", a.entry());
                    }
                    let _ = writeln!(s, "            {:<15} {{{body} }}", word(&p.name));
                }
                s.push_str("        }\n");
            }
            if !r.materials.is_empty() {
                s.push_str("        materials\n        {\n");
                for m in &r.materials {
                    let body = m.model.as_ref().map(|x| format!(" model {};", word(x))).unwrap_or_default();
                    let _ = writeln!(s, "            {:<15} {{{body} }}", word(&m.name));
                }
                s.push_str("        }\n");
            }
            if !r.zones.is_empty() {
                s.push_str("        zones\n        {\n");
                for z in &r.zones {
                    let _ = writeln!(s, "            {:<15} {}", word(&z.name), z.body());
                }
                s.push_str("        }\n");
            }
            s.push_str("    }\n");
        }
        s.push_str("}\n\n");
        s.push_str("features    ");
        s.push_str(yes(self.features));
        s.push_str(";\n");
        if let Some(rad) = &self.radiation {
            let _ = write!(s, "radiation   {{ region {};", word(&rad.region));
            if let Some(l) = &rad.lai_region {
                let _ = write!(s, " lai {};", word(l));
            }
            let _ = writeln!(
                s,
                " viewFactors {}; solarRayTracing {}; }}",
                yes(rad.view_factors),
                yes(rad.solar_ray_tracing)
            );
        }
        let on: Vec<&str> = self.components.words().into_iter().filter(|(_, on)| *on).map(|(w, _)| w).collect();
        if !on.is_empty() {
            let _ = writeln!(s, "components  ( {} );", on.join(" "));
        }
        let settings = self.settings.write();
        if !settings.is_empty() {
            s.push('\n');
            s.push_str(&settings);
        }
        match &self.solver {
            Some(app) => {
                let _ = writeln!(s, "solver      {};", word(app));
            }
            None => s.push_str("solver      none;\n"),
        }
        let _ = writeln!(s, "reconstruct {};", yes(self.reconstruct));
        s.push_str("\n// ************************************************************************* //\n");
        s
    }

    /// A description file read back. What can't be read is a [`Problem`] and left out; the rest
    /// is read.
    pub fn read(doc: &Document) -> (Description, Vec<Problem>) {
        let mut d = Description::default();
        let mut problems = Vec::new();
        let mut problem = |at: &str, message: String| problems.push(Problem { at: at.to_string(), message });
        // Sets, not lists: a file near the size limit has many names, each checked once.
        let mut seen: HashSet<&str> = HashSet::new();
        for e in doc.root.entries() {
            let key = e.key();
            if !seen.insert(key) && key != "FoamFile" {
                problem(key, "is given twice: the later ones are left out".into());
                continue;
            }
            match key {
                "FoamFile" => {}
                "version" => match single(e).as_deref() {
                    Some("8") => d.version = Some(OfVersion::V8),
                    Some("12") => d.version = Some(OfVersion::V12),
                    _ => problem(key, "is 8 or 12".into()),
                },
                // Written by `case.new` before there was one configuration: read, and left out.
                "profile" => {}
                "settings" => match e.dict() {
                    Some(body) => d.settings = crate::settings::Settings::read(body, &mut problem),
                    None => problem(key, "is a dictionary".into()),
                },
                "components" => match list(e) {
                    Some(items) => {
                        let mut seen = HashSet::new();
                        for n in items {
                            match atom(n).map(unescaped) {
                                Some(w) if !seen.insert(w.clone()) => {
                                    problem(&format!("components/{w}"), "is given twice".into())
                                }
                                Some(w) if d.components.switch_on(&w) => {}
                                Some(w) => problem(
                                    &format!("components/{w}"),
                                    "is not a component (grass, temperatureLimit, blending)".into(),
                                ),
                                None => problem(key, "is a list of words".into()),
                            }
                        }
                    }
                    None => problem(key, "is a list: ( grass temperatureLimit blending ), or some of them".into()),
                },
                "features" => match flag(e) {
                    Some(b) => d.features = b,
                    None => problem(key, "is yes or no".into()),
                },
                "reconstruct" => match flag(e) {
                    Some(b) => d.reconstruct = b,
                    None => problem(key, "is yes or no".into()),
                },
                "solver" => match single(e).as_deref() {
                    Some("none") => d.solver = None,
                    Some(app) => d.solver = Some(app.to_string()),
                    None => problem(key, "is the solver's name, or none".into()),
                },
                "radiation" => match e.dict() {
                    Some(body) => d.radiation = read_radiation(body, &mut problem),
                    None => problem(key, "is a dictionary".into()),
                },
                "regions" => match e.dict() {
                    Some(body) => {
                        let mut names: HashSet<String> = HashSet::new();
                        for r in body.entries() {
                            let rname = entry_name(r);
                            let at =
                                if rname.is_empty() { "regions/\"\"".to_string() } else { format!("regions/{rname}") };
                            if rname.is_empty() {
                                problem(&at, "is not a name".into());
                                continue;
                            }
                            if !names.insert(rname.clone()) {
                                problem(&at, "is given twice: the later ones are left out".into());
                                continue;
                            }
                            match r.dict() {
                                Some(rb) => {
                                    if let Some(region) = read_region(&rname, rb, &at, &mut problem) {
                                        d.regions.push(region);
                                    }
                                }
                                None => problem(&at, "is a dictionary".into()),
                            }
                        }
                    }
                    None => problem(key, "is a dictionary".into()),
                },
                _ => problem(key, "is not a key of the description".into()),
            }
        }
        if !doc.root.items.is_empty() && doc.get(&["regions"]).is_none() {
            problem("regions", "is missing".into());
        }
        (d, problems)
    }
}

/// The components the case's files switch on (see [`Components`]): a fluid region's
/// `grassProperties` (its model not `none`, `grass` not off), a `limitTemperature` entry in the
/// file a fluid's limit is read from ([`crate::settings::limit_file`]), `blending` on in
/// `controlDict`.
pub(crate) fn case_components(case: &Case) -> Components {
    let mut c = Components::default();
    let fluids = case.regions.iter().filter(|r| r.kind == RegionKind::Fluid);
    for r in fluids {
        // `grassModel none` is the solver's noGrass, and `grass off` switches any model off.
        let rel = format!("constant/{}/grassProperties", r.name);
        let doc = case.dict(&rel);
        let off = doc.and_then(|d| d.value(&["grassModel"])).as_deref() == Some("none")
            || doc.and_then(|d| d.value(&["grass"])).is_some_and(|w| umcf_foam_dict::switch(&w) == Some(false));
        // A file made in this session counts before it is saved.
        if (doc.is_some() || case.exists(&rel) == Some(true)) && !off {
            c.grass = true;
        }
        // Where the solver reads it from (`settings::limit_file`).
        c.temperature_limit |= !crate::settings::limit_entries(case, &r.name).is_empty();
    }
    // Read as the solver reads it (`lookupOrDefault<bool>`), not as the description's yes/no.
    c.blending = case
        .dict(crate::CONTROL_DICT)
        .and_then(|d| d.get(&["blending"]))
        .and_then(|e| e.words())
        .is_some_and(|w| matches!(w.as_slice(), [v] if umcf_foam_dict::switch(v) == Some(true)));
    c
}

fn number(v: OfVersion) -> u32 {
    match v {
        OfVersion::V8 => 8,
        OfVersion::V12 => 12,
    }
}

fn yes(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

fn kind_name(k: RegionKind) -> &'static str {
    match k {
        RegionKind::Fluid | RegionKind::Single => "fluid",
        RegionKind::Solid => "solid",
        RegionKind::Vegetation => "vegetation",
    }
}

/// A name as a dictionary word: quoted when it isn't a plain word.
pub(crate) fn word(s: &str) -> String {
    let plain = !s.is_empty()
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | ':'))
        && !s.starts_with(|c: char| c.is_ascii_digit() || c == '-');
    if plain { s.to_string() } else { quote(s) }
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

pub(crate) fn root_steps(steps: &[RootStep]) -> String {
    let mut out = Vec::new();
    for st in steps {
        match st {
            RootStep::BlockMesh(d) if d == BLOCK_DICT => out.push("blockMesh".to_string()),
            RootStep::BlockMesh(d) => out.push(format!("blockMesh {}", quote(d))),
            RootStep::CreatePatch => out.push("createPatch".to_string()),
            RootStep::SnappyHexMesh(d) if d == SNAPPY_DICT => out.push("snappyHexMesh".to_string()),
            RootStep::SnappyHexMesh(d) => out.push(format!("snappyHexMesh {}", quote(d))),
            // Quoted when it is a step's name, which the reader takes for a step.
            RootStep::Background(of) if STEP_WORDS.contains(&of.as_str()) => {
                out.push(format!("background {}", quote(of)))
            }
            RootStep::Background(of) => out.push(format!("background {}", word(of))),
        }
    }
    out.join(" ")
}

fn region_steps(steps: &[RegionStep]) -> String {
    let mut out = Vec::new();
    for st in steps {
        match st {
            RegionStep::CreatePatch => out.push("createPatch".to_string()),
            RegionStep::ChangeDictionary => out.push("changeDictionary".to_string()),
            RegionStep::Sets { setset_batch: None } => out.push("topoSet".to_string()),
            RegionStep::Sets { setset_batch: Some(b) } => out.push(format!("setSet {}", quote(b))),
            RegionStep::SetFields { restore } if restore.is_empty() => out.push("setFields".to_string()),
            RegionStep::SetFields { restore } => {
                let items: Vec<String> = restore.iter().map(|(b, f)| format!("( {} {} )", quote(b), word(f))).collect();
                out.push(format!("setFields ( {} )", items.join(" ")));
            }
        }
    }
    out.join(" ")
}

/// A word or a quoted string as the name it stands for: a quoted one without its quotes and
/// with the escapes [`quote`] writes undone (a backslash before a backslash or a quote).
pub(crate) fn unescaped(t: &str) -> String {
    match t.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        Some(inner) if t.len() >= 2 => {
            let mut out = String::with_capacity(inner.len());
            let mut chars = inner.chars().peekable();
            while let Some(c) = chars.next() {
                match (c, chars.peek()) {
                    ('\\', Some(&n)) if n == '\\' || n == '"' => {
                        out.push(n);
                        chars.next();
                    }
                    _ => out.push(c),
                }
            }
            out
        }
        _ => t.to_string(),
    }
}

/// Whether `e`'s key came before in its dictionary (a problem at `at`, and the entry is left out).
pub(crate) fn twice<'a>(
    seen: &mut HashSet<&'a str>,
    e: &'a Entry,
    at: &str,
    problem: &mut impl FnMut(&str, String),
) -> bool {
    if seen.insert(e.key()) {
        return false;
    }
    problem(at, "is given twice: the later ones are left out".into());
    true
}

/// An entry's key as the name it stands for.
pub(crate) fn entry_name(e: &Entry) -> String {
    unescaped(&e.key.text)
}

/// The one word of `e`'s value, as a name.
pub(crate) fn single(e: &Entry) -> Option<String> {
    match e.words()?.as_slice() {
        [w] => Some(unescaped(w)),
        _ => None,
    }
}

fn flag(e: &Entry) -> Option<bool> {
    match single(e)?.as_str() {
        "yes" | "true" | "on" => Some(true),
        "no" | "false" | "off" => Some(false),
        _ => None,
    }
}

pub(crate) fn atom(n: &Node) -> Option<&str> {
    match n {
        Node::Atom(t) => Some(t.text.as_str()),
        _ => None,
    }
}

/// A quoted string atom, as the text it stands for.
fn string(n: &Node) -> Option<String> {
    let t = atom(n)?;
    (t.starts_with('"') && t.ends_with('"') && t.len() >= 2).then(|| unescaped(t))
}

/// The items of `e`'s value when it is one list.
pub(crate) fn list(e: &Entry) -> Option<&[Node]> {
    match e.value.as_slice() {
        [Node::List { items, .. }] => Some(items),
        _ => None,
    }
}

fn read_radiation(body: &umcf_foam_dict::Dict, problem: &mut impl FnMut(&str, String)) -> Option<Radiation> {
    let mut region = None;
    let mut rad = Radiation { region: String::new(), lai_region: None, view_factors: true, solar_ray_tracing: true };
    let mut seen = HashSet::new();
    for e in body.entries() {
        let at = format!("radiation/{}", e.key());
        if twice(&mut seen, e, &at, problem) {
            continue;
        }
        match e.key() {
            "region" => match single(e) {
                Some(r) => region = Some(r),
                None => problem(&at, "is one region's name".into()),
            },
            "lai" => match single(e) {
                Some(r) => rad.lai_region = Some(r),
                None => problem(&at, "is one region's name".into()),
            },
            "viewFactors" => match flag(e) {
                Some(b) => rad.view_factors = b,
                None => problem(&at, "is yes or no".into()),
            },
            "solarRayTracing" => match flag(e) {
                Some(b) => rad.solar_ray_tracing = b,
                None => problem(&at, "is yes or no".into()),
            },
            _ => problem(&at, "is not a key of radiation".into()),
        }
    }
    match region {
        Some(r) => {
            rad.region = r;
            Some(rad)
        }
        None => {
            if body.get("region").is_none() {
                problem("radiation/region", "is missing: the region the radiation is computed on".into());
            }
            None
        }
    }
}

fn read_region(
    name: &str,
    body: &umcf_foam_dict::Dict,
    at: &str,
    problem: &mut impl FnMut(&str, String),
) -> Option<RegionDesc> {
    let mut r = RegionDesc {
        name: name.to_string(),
        kind: RegionKind::Fluid,
        mesh: None,
        steps: Vec::new(),
        patches: Vec::new(),
        materials: Vec::new(),
        blocks: None,
        mesh_box: None,
        snappy: None,
        zones: Vec::new(),
    };
    let mut kind = None;
    let mut materials_given = false;
    // One `patches` (or `kind`, …) per region: a second is a problem, not read.
    let mut seen = HashSet::new();
    for e in body.entries() {
        let here = format!("{at}/{}", e.key());
        if twice(&mut seen, e, &here, problem) {
            continue;
        }
        match e.key() {
            "kind" => match single(e).as_deref() {
                Some("fluid") => kind = Some(RegionKind::Fluid),
                Some("solid") => kind = Some(RegionKind::Solid),
                Some("vegetation") => kind = Some(RegionKind::Vegetation),
                _ => problem(&here, "is fluid, solid or vegetation".into()),
            },
            "mesh" => match (single(e).as_deref(), list(e)) {
                _ if e.dict().is_some() => {
                    if let Some(sp) = e.dict().and_then(|b| read_split(name, b, &here, problem)) {
                        r.mesh = Some(MeshBuild::Split(sp));
                    }
                }
                (Some("blocks"), _) => r.mesh = Some(MeshBuild::Block),
                (_, Some(items)) => match read_root(items) {
                    Ok(steps) => r.mesh = Some(MeshBuild::Root(steps)),
                    Err(m) => problem(&here, m),
                },
                _ => problem(&here, "is blocks, the steps that build it in constant/polyMesh: ( blockMesh [\"dict\"] | background <region>, createPatch, snappyHexMesh [\"dict\"] ), or { from split; of <region>; zone <cellZone>; [dict \"system/<region>/topoSetDict\";] }".into()),
            },
            "blocks" => match e.dict() {
                Some(b) => r.blocks = BlockGrid::read(b, &here, problem),
                None => problem(&here, "is a dictionary: { x ( … ); y ( … ); z ( … ); patches { … } }".into()),
            },
            "box" => match e.dict() {
                Some(b) => r.mesh_box = MeshBox::read(b, &here, problem),
                None => problem(&here, "is a dictionary: { surfaces ( … ); margin ( … ); cellSize …; }".into()),
            },
            "snappy" => match e.dict() {
                Some(b) => r.snappy = Snappy::read(b, &here, problem),
                None => problem(&here, "is a dictionary: { inside ( … ); surfaces { … }; }".into()),
            },
            "steps" => match list(e).map(read_steps) {
                Some(Ok(steps)) => r.steps = steps,
                Some(Err(m)) => problem(&here, m),
                None => problem(&here, "is a list: ( createPatch changeDictionary topoSet setSet \"batch\" setFields [( ( \"backup\" field ) )] )".into()),
            },
            "patches" => match e.dict() {
                Some(pb) => {
                    let mut names: HashSet<String> = HashSet::new();
                    for p in pb.entries() {
                        let pname = entry_name(p);
                        let pat = if pname.is_empty() { format!("{here}/\"\"") } else { format!("{here}/{pname}") };
                        if pname.is_empty() {
                            problem(&pat, "is not a name".into());
                            continue;
                        }
                        if !names.insert(pname.clone()) {
                            problem(&pat, "is given twice: the later ones are left out".into());
                            continue;
                        }
                        match p.dict() {
                            Some(b) => r.patches.push(read_patch(&pname, b, &pat, problem)),
                            None => problem(&pat, "is a dictionary: { role …; [partner ( region patch );] [from ( patch … );] [type …;] [viewFactors { … }] }".into()),
                        }
                    }
                }
                None => problem(&here, "is a dictionary".into()),
            },
            "materials" => match e.dict() {
                Some(mb) => {
                    materials_given = true;
                    let mut names: HashSet<String> = HashSet::new();
                    for m in mb.entries() {
                        let mname = entry_name(m);
                        let mat = if mname.is_empty() { format!("{here}/\"\"") } else { format!("{here}/{mname}") };
                        if mname.is_empty() {
                            problem(&mat, "is not a name".into());
                            continue;
                        }
                        if !names.insert(mname.clone()) {
                            problem(&mat, "is given twice: the later ones are left out".into());
                            continue;
                        }
                        match m.dict() {
                            Some(b) => r.materials.push(read_material(&mname, b, &mat, problem)),
                            None => problem(&mat, "is a dictionary: { [model <buildingMaterialModel>;] }".into()),
                        }
                    }
                }
                None => problem(&here, "is a dictionary".into()),
            },
            "zones" => match e.dict() {
                Some(zb) => r.zones = crate::topo_set::read_zones(zb, &here, problem),
                None => problem(&here, "is a dictionary of named zones: { soil { min ( … ); max ( … ); } }".into()),
            },
            _ => problem(&here, "is not a key of a region".into()),
        }
    }
    match kind {
        Some(k) => {
            r.kind = k;
            if k != RegionKind::Solid && materials_given {
                problem(&format!("{at}/materials"), "are a solid region's: left out".into());
                r.materials.clear();
            }
            Some(r)
        }
        None => {
            problem(&format!("{at}/kind"), "is missing: the region is left out".into());
            None
        }
    }
}

/// `{ from split; of air; zone trees; [dict "system/air/topoSetDict";] }`: a region split from
/// another's mesh by a cell zone.
fn read_split(
    name: &str,
    body: &umcf_foam_dict::Dict,
    at: &str,
    problem: &mut impl FnMut(&str, String),
) -> Option<Split> {
    let mut from = None;
    let mut of = None;
    let mut zone = None;
    let mut dict = None;
    let mut seen = HashSet::new();
    for e in body.entries() {
        let here = format!("{at}/{}", e.key());
        if twice(&mut seen, e, &here, problem) {
            continue;
        }
        match e.key() {
            "from" => match single(e) {
                Some(w) => from = Some(w),
                None => problem(&here, "is split".into()),
            },
            "of" => match single(e) {
                Some(w) if w == name => problem(&here, "is another region than this one".into()),
                Some(w) => of = Some(w),
                None => problem(&here, "is the region whose mesh is split, one name".into()),
            },
            "zone" => match single(e) {
                Some(w) if crate::workflow::part_name(&w) => problem(
                    &here,
                    format!("is not {w}: splitMeshRegions names the parts outside the zone so (region and a number)"),
                ),
                Some(w) => zone = Some(w),
                None => problem(&here, "is the cell zone taken out, one name".into()),
            },
            "dict" => match single(e) {
                Some(d) if d.starts_with('/') || d.split('/').any(|c| c == "..") || !d.contains('/') => {
                    problem(&here, "is a path in the case's directories, system/<region>/topoSetDict".into())
                }
                Some(d) => dict = Some(d),
                None => problem(&here, "is the topoSetDict that makes the zone, a path in the case".into()),
            },
            _ => problem(&here, "is not a key of a split: from, of, zone, dict".into()),
        }
    }
    match from.as_deref() {
        Some("split") => {}
        Some(other) => {
            problem(&format!("{at}/from"), format!("is split, not {other}: the mesh is left out"));
            return None;
        }
        None => {
            problem(&format!("{at}/from"), "is missing: { from split; of <region>; zone <cellZone>; }".into());
            return None;
        }
    }
    let Some(of) = of else {
        problem(&format!("{at}/of"), "is missing: the region whose mesh is split".into());
        return None;
    };
    if zone.is_none() {
        problem(&format!("{at}/zone"), "is missing: the cell zone taken out (no script splits it without)".into());
    }
    let dict = dict.unwrap_or_else(|| Split::default_dict(&of));
    Some(Split { of, zone, dict })
}

/// What a patch's `from` is, said when it isn't.
const FROM_IS: &str =
    "is ( patch … ): names, or quoted patterns OpenFOAM compiles, without quotes, backslashes, braces or spaces inside";

fn read_patch(name: &str, body: &umcf_foam_dict::Dict, at: &str, problem: &mut impl FnMut(&str, String)) -> PatchDesc {
    let mut p = PatchDesc {
        view_factors: None,
        name: name.to_string(),
        role: None,
        partner: None,
        from: Vec::new(),
        kind: None,
    };
    let mut seen = HashSet::new();
    for e in body.entries() {
        let here = format!("{at}/{}", e.key());
        if twice(&mut seen, e, &here, problem) {
            continue;
        }
        match e.key() {
            "role" => match single(e).as_deref().and_then(Role::parse) {
                Some(role) => p.role = Some(role),
                None => {
                    let names: Vec<&str> = Role::ALL.iter().map(|r| r.name()).collect();
                    problem(&here, format!("is one of {}", names.join(", ")));
                }
            },
            "partner" => match list(e) {
                Some([a, b]) => match (atom(a), atom(b)) {
                    (Some(a), Some(b)) => p.partner = Some((unescaped(a), unescaped(b))),
                    _ => problem(&here, "is ( region patch )".into()),
                },
                _ => problem(&here, "is ( region patch )".into()),
            },
            "type" => match single(e) {
                Some(t) if crate::description_edit::plain_name(&t) && !crate::blocks::needs_own_entries(&t) => {
                    p.kind = Some(t)
                }
                Some(t) if crate::description_edit::plain_name(&t) => problem(
                    &here,
                    format!(
                        "{t} needs entries of its own (neighbourPatch, …): give it with changeDictionary (role and partner)"
                    ),
                ),
                _ => problem(&here, "is a patch type (one plain word)".into()),
            },
            "from" => match list(e) {
                Some(items) if !items.is_empty() => {
                    let names: Option<Vec<String>> = items
                        .iter()
                        .map(|n| atom(n).filter(|t| crate::create_patch::source_ok(t)).map(str::to_string))
                        .collect();
                    match names {
                        Some(names) => p.from = names,
                        None => problem(&here, FROM_IS.into()),
                    }
                }
                _ => problem(&here, FROM_IS.into()),
            },
            "viewFactors" => match e.dict().map(read_agglomeration) {
                Some(Ok(a)) => p.view_factors = Some(a),
                Some(Err(why)) => problem(&here, why),
                None => problem(&here, VIEW_FACTORS_IS.into()),
            },
            _ => problem(&here, "is not a key of a patch".into()),
        }
    }
    if p.kind.is_some() && p.from.is_empty() {
        problem(&format!("{at}/type"), "is read only with from (the patches createPatch makes it of)".into());
        p.kind = None;
    }
    p
}

/// The radiation region's patches' numbers from its `viewFactorsDict` (where the case's
/// version reads it, else where either does): each patch with a plain entry of its own; one
/// without gets its role's, noted.
fn import_view_factors(case: &Case, r: &mut RegionDesc, notes: &mut Vec<String>) {
    let versions: &[OfVersion] = match case.layout.version {
        Some(v) => &[v][..],
        None => &OfVersion::ALL[..],
    };
    let Some((path, doc)) = versions.iter().find_map(|v| {
        let path = crate::view_factors::path(&r.name, *v);
        case.dict(&path).map(|doc| (path, doc))
    }) else {
        return;
    };
    let mut by_role = Vec::new();
    for p in &mut r.patches {
        match crate::view_factors::read(doc, &p.name) {
            Some(a) => p.view_factors = Some(a),
            None => by_role.push(p.name.clone()),
        }
    }
    if !by_role.is_empty() {
        notes.push(format!(
            "region {}: {path} has no plain entry of its own for {} {}: {} given by role",
            r.name,
            if by_role.len() == 1 { "patch" } else { "patches" },
            by_role.join(", "),
            if by_role.len() == 1 { "its numbers are" } else { "their numbers are" }
        ));
    }
}

const VIEW_FACTORS_IS: &str = "is { nFacesInCoarsestLevel <whole number>; [featureAngle <degrees>;] }";

/// A patch's `viewFactors`: `nFacesInCoarsestLevel`, and `featureAngle` (0 without it, as
/// OpenFOAM reads it).
pub(crate) fn read_agglomeration(body: &umcf_foam_dict::Dict) -> Result<crate::view_factors::Agglomeration, String> {
    let mut faces = None;
    let mut angle = None;
    for item in &body.items {
        let umcf_foam_dict::Item::Entry(e) = item else { return Err(VIEW_FACTORS_IS.into()) };
        let n = single(e);
        match e.key() {
            "nFacesInCoarsestLevel" if faces.is_none() => {
                faces = Some(n.and_then(|t| t.parse::<u64>().ok()).ok_or_else(|| VIEW_FACTORS_IS.to_string())?)
            }
            "featureAngle" if angle.is_none() => {
                angle = Some(n.and_then(|t| t.parse::<f64>().ok()).ok_or_else(|| VIEW_FACTORS_IS.to_string())?)
            }
            _ => return Err(VIEW_FACTORS_IS.into()),
        }
    }
    let a = crate::view_factors::Agglomeration {
        faces: faces.ok_or_else(|| VIEW_FACTORS_IS.to_string())?,
        feature_angle: angle.unwrap_or(0.0),
    };
    match a.problem() {
        Some(why) => Err(why),
        None => Ok(a),
    }
}

fn read_material(
    name: &str,
    body: &umcf_foam_dict::Dict,
    at: &str,
    problem: &mut impl FnMut(&str, String),
) -> MaterialDesc {
    let mut m = MaterialDesc { name: name.to_string(), model: None };
    let mut seen = HashSet::new();
    for e in body.entries() {
        let here = format!("{at}/{}", e.key());
        if twice(&mut seen, e, &here, problem) {
            continue;
        }
        match e.key() {
            "model" => match single(e) {
                Some(x) => m.model = Some(x),
                None => problem(&here, "is the material's buildingMaterialModel, one name".into()),
            },
            _ => problem(&here, "is not a key of a material".into()),
        }
    }
    m
}

/// The grid of blocks of region `name`'s `blockMeshDict` (the one its `mesh` reads), when it
/// is one; notes on what doesn't fit: a dictionary that isn't such a grid (left as it is), a
/// patch whose type there isn't the one its role gives.
fn import_blocks(
    case: &Case,
    name: &str,
    kind: RegionKind,
    build: &MeshBuild,
    patches: &[PatchDesc],
    notes: &mut Vec<String>,
) -> Option<BlockGrid> {
    let path = crate::blocks::dict_path(name, build)?;
    let Some(doc) = case.dict(&path) else {
        if case.exists(&path) == Some(true) {
            notes.push(format!("region {name}: {path} doesn't load as a dictionary: no blocks read from it"));
        }
        return None;
    };
    match crate::blocks::import(doc) {
        Ok(imp) => {
            let mut grid = imp.grid;
            // The types the roles wouldn't give, kept: the dictionary is written again with them.
            for (patch, t) in imp.types {
                let role = patches.iter().find(|p| p.name == patch).and_then(|p| p.role);
                // blockMesh's own patch is empty unless typed otherwise.
                let want =
                    if patch == crate::blocks::DEFAULT_FACES { "empty" } else { crate::blocks::patch_type(kind, role) };
                if unquote(&t) != want {
                    grid.types.push((patch, unquote(&t).to_string()));
                }
            }
            Some(grid)
        }
        Err(why) => {
            notes.push(format!(
                "region {name}: {path} is not a grid of blocks ({why}): left as it is, the description has no blocks for it"
            ));
            None
        }
    }
}

/// The snappy entry of region `name` read from the `snappyHexMeshDict` its mesh's
/// `snappyHexMesh` step reads (see [`crate::snappy_import`]); what it leaves out noted.
fn import_snappy(
    case: &Case,
    name: &str,
    kind: RegionKind,
    build: &MeshBuild,
    patches: &[PatchDesc],
    blocks: Option<&BlockGrid>,
    notes: &mut Vec<String>,
) -> Option<crate::snappy::Snappy> {
    let path = crate::snappy::dict_path(build)?;
    let Some(doc) = case.dict(&path) else {
        if case.exists(&path) == Some(true) {
            notes.push(format!("region {name}: {path} doesn't load as a dictionary: no snappy entry read from it"));
        }
        return None;
    };
    match crate::snappy_import::import(&doc.root, &path, case.layout.version) {
        Ok((mut sn, left)) => {
            notes.extend(left.into_iter().map(|n| format!("region {name}: {n}")));
            // The patches each cutting surface made: the one of its name, else a patch
            // <surface>_<solid> for each solid, going to the surface of the longest name it
            // starts with; their solids the entry then lists (not when the blocks name such a
            // patch too: the mesh is then the blocks', not yet cut). Their types against those
            // their roles give, noted once a surface. A surface not meshed yet has no patch: the
            // type its role gives is that of no role.
            let cutting: HashSet<&str> =
                sn.surfaces.iter().filter(|s| s.mode == crate::snappy::Mode::Cut).map(|s| s.name.as_str()).collect();
            // The blocks' patches with faces: one declared without faces is snappyHexMesh's to fill.
            let block_patches: HashSet<&str> = blocks
                .map(|g| {
                    let faceless = g.faceless();
                    g.patch_names().into_iter().filter(|n| !faceless.contains(n)).collect()
                })
                .unwrap_or_default();
            // Each patch's surface and solid: the longest cutting name it is or starts with, then _
            // (looked for only as far as the longest name goes).
            let longest = cutting.iter().map(|n| n.len()).max().unwrap_or(0);
            let mut made_by: HashMap<String, Vec<(&PatchDesc, Option<String>)>> = HashMap::new();
            for p in patches {
                let whole = cutting.contains(p.name.as_str()).then_some((p.name.as_str(), None));
                let owner = whole.or_else(|| {
                    p.name
                        .char_indices()
                        .rev()
                        .skip_while(|(i, _)| *i > longest)
                        .filter(|(_, c)| *c == '_')
                        .filter_map(|(i, _)| Some((p.name.get(..i)?, p.name.get(i.checked_add(1)?..)?)))
                        .find(|(surface, solid)| !solid.is_empty() && cutting.contains(surface))
                        .map(|(surface, solid)| (surface, Some(solid.to_string())))
                });
                if let Some((surface, solid)) = owner {
                    made_by.entry(surface.to_string()).or_default().push((p, solid));
                }
            }
            for s in sn.surfaces.iter_mut().filter(|s| s.mode == crate::snappy::Mode::Cut) {
                let mut made = made_by.remove(&s.name).unwrap_or_default();
                if made.iter().any(|(_, solid)| solid.is_none()) {
                    made.retain(|(_, solid)| solid.is_none());
                } else if !made.is_empty() {
                    let solids: Vec<String> = made.iter().filter_map(|(_, x)| x.clone()).collect();
                    if made.iter().any(|(p, _)| block_patches.contains(p.name.as_str())) {
                        made.clear();
                    } else if solids.len() > crate::snappy::MAX_ITEMS {
                        notes.push(format!(
                            "region {name}: surface {} made more than {} patches in the mesh: its solids aren't listed in the entry",
                            s.name,
                            crate::snappy::MAX_ITEMS
                        ));
                    } else if solids.len() > 1
                        && solids.iter().all(|x| crate::description_edit::plain_name(x))
                        && solids.iter().collect::<HashSet<_>>().len() == solids.len()
                    {
                        s.solids = solids;
                    }
                }
                let mut differ: Vec<&str> = Vec::new();
                let mut types: Vec<(String, String)> = Vec::new();
                let checks: Vec<(&str, Option<&str>, Option<Role>)> = if made.is_empty() {
                    vec![(s.name.as_str(), None, None)]
                } else {
                    made.iter().map(|(p, x)| (p.name.as_str(), x.as_deref(), p.role)).collect()
                };
                let types_there = crate::snappy_import::PatchTypes::read(&doc.root, &s.name);
                for (patch, solid, role) in checks {
                    let want = crate::blocks::patch_type(kind, role);
                    let have = types_there.of(solid);
                    if have != want {
                        differ.push(patch);
                        if types.len() < 3 && !types.iter().any(|t| t.0 == have && t.1 == want) {
                            types.push((have, want.to_string()));
                        }
                    }
                }
                if !differ.is_empty() {
                    let how: Vec<String> = types
                        .iter()
                        .take(3)
                        .map(|(have, want)| format!("a {have} there, but its role gives {want}"))
                        .collect();
                    notes.push(format!(
                        "region {name}: {path}: {} of surface {}: {}: the entry writes the role's",
                        if differ.len() == 1 {
                            format!("patch {}", differ[0])
                        } else {
                            format!("{} patches ({})", differ.len(), crate::blocks::list_some(&differ))
                        },
                        s.name,
                        how.join("; ")
                    ));
                }
            }
            notes.push(format!(
                "region {name}: the snappy entry read from {path}, which stays as it is (mesh.snappy with replace writes it from the entry, with umcfGui's other settings)"
            ));
            Some(sn)
        }
        Err((why, left)) => {
            notes.extend(left.into_iter().map(|n| format!("region {name}: {n}")));
            notes.push(format!("region {name}: {path} gives no snappy entry ({why}): left as it is"));
            None
        }
    }
}

/// The cell zones of `regions` from the files their steps read (`topoSet`'s `topoSetDict`,
/// OpenFOAM-8's `setSet` batch), and for a region whose steps make none, from the `topoSetDict`
/// a split from it reads ([`crate::topo_set`]). A file the description can't say whole is noted
/// and its region given no zones (`workflow.dictionaries` leaves it as it is); so are two files
/// of one region that make other zones (the first is kept).
fn import_zones(case: &Case, regions: &mut [RegionDesc], notes: &mut Vec<String>) {
    use crate::topo_set as ts;
    // A case without a version has its setSet batches read as OpenFOAM-8's: only it runs setSet.
    let version = case.layout.version.unwrap_or(OfVersion::V8);
    let read = |path: &str, batch: bool, notes: &mut Vec<String>, whose: &str| -> Option<Vec<ts::CellZone>> {
        let found = if batch {
            case.text(path).map(|t| ts::read_batch(&t))
        } else {
            case.dict(path).map(|d| ts::read_dict(&d.root))
        };
        match found {
            Some(Ok(z)) => Some(z),
            Some(Err(why)) if why == ts::NO_ACTIONS => {
                notes.push(format!(
                    "region {whose}: {path} has {why}: it makes no zones; describe them (workflow.zone, and mesh.split for a split's), and workflow.dictionaries with replace writes it"
                ));
                None
            }
            Some(Err(why)) => {
                notes.push(format!(
                    "region {whose}: {path} holds what the description can't ({why}): its zones aren't described, and workflow.dictionaries leaves the file as it is"
                ));
                None
            }
            None => {
                notes.push(format!("region {whose}: {path} isn't read (not there, not UTF-8 text, too large, or not in system/ or a region's system/<region>/): its zones aren't described"));
                None
            }
        }
    };
    for r in regions.iter_mut() {
        let mut got: Option<(String, Vec<ts::CellZone>)> = None;
        // A case ported to OpenFOAM-12 whose scripts still run setSet with a batch, and without
        // the topoSetDict topoSet reads: its zones from the batch (written then as the
        // topoSetDict).
        let batch_of = r.steps.iter().find_map(|s| match s {
            crate::workflow::RegionStep::Sets { setset_batch: Some(b) } => Some(ts::in_case(b)),
            _ => None,
        });
        let files: Vec<(String, bool)> = ts::step_files(r, version)
            .into_iter()
            .map(|(path, batch)| match &batch_of {
                Some(b) if !batch && case.dict(&path).is_none() && case.text(b).is_some() => {
                    let how = match case.exists(&path) {
                        Some(false) => "isn't there",
                        Some(true) => "doesn't load as a dictionary",
                        None => "isn't read",
                    };
                    notes.push(format!(
                        "region {}: {path}, which topoSet reads, {how}: the zones are read from {b}, the setSet batch its scripts give",
                        r.name
                    ));
                    (b.clone(), true)
                }
                _ => (path, batch),
            })
            .collect();
        for (path, batch) in files {
            let Some(z) = read(&path, batch, notes, &r.name) else { continue };
            match &got {
                None => got = Some((path, z)),
                Some((first, had)) if *had != z => notes.push(format!(
                    "region {}: {path} makes other zones than {first}: those of {first} are described",
                    r.name
                )),
                Some(_) => {}
            }
        }
        if let Some((_, z)) = got {
            r.zones = z;
        }
    }
    // A split's topoSetDict: the zones of the region it is split from, when that region's steps
    // make none of their own.
    let splits: Vec<(String, String, String)> = regions
        .iter()
        .filter_map(|r| match &r.mesh {
            Some(MeshBuild::Split(sp)) => Some((r.name.clone(), sp.of.clone(), ts::in_case(&sp.dict))),
            _ => None,
        })
        .collect();
    for (name, of, dict) in splits {
        let Some(owner) = regions.iter().position(|x| x.name == of) else { continue };
        let own = regions.get(owner).is_some_and(crate::topo_set::runs);
        let split_zone = regions.iter().find(|r| r.name == name).and_then(|r| match &r.mesh {
            Some(MeshBuild::Split(sp)) => sp.zone.clone(),
            _ => None,
        });
        if own {
            let mine = regions.get(owner).map(|x| ts::step_files(x, version)).unwrap_or_default();
            if mine.iter().any(|(p, _)| *p == dict) {
                continue;
            }
            // A file of the split's own: its zone is the region's too, made by that file only.
            let Some(z) = read(&dict, false, notes, &name) else { continue };
            let zone = split_zone.clone();
            if z.iter().any(|x| Some(&x.name) != zone.as_ref()) {
                notes.push(format!(
                    "region {name}: {dict}, which its split reads, makes other zones than the one it takes out: splitMeshRegions would split them off too; only that zone is described"
                ));
            }
            if let Some(x) = regions.get_mut(owner) {
                for found in z.into_iter().filter(|x| Some(&x.name) == zone.as_ref()) {
                    match x.zones.iter().find(|w| w.name == found.name) {
                        None if x.zones.len() >= crate::topo_set::MAX_ZONES => notes.push(format!(
                            "region {of}: zone {} of {dict} isn't described: a region describes at most {} zones",
                            found.name,
                            crate::topo_set::MAX_ZONES
                        )),
                        None => x.zones.push(found),
                        Some(w) if *w != found => notes.push(format!(
                            "region {name}: {dict}, which its split reads, makes zone {} of other cells than region {of}'s steps: those of {of}'s steps are described",
                            found.name
                        )),
                        Some(_) => {}
                    }
                }
            }
            continue;
        }
        // Each split's file makes its zone: the region's zones are theirs together, in order.
        if let Some(z) = read(&dict, false, notes, &name)
            && let Some(x) = regions.get_mut(owner)
        {
            let zone = split_zone.clone();
            if z.iter().any(|x| Some(&x.name) != zone.as_ref()) {
                notes.push(format!(
                    "region {name}: {dict}, which its split reads, makes other zones than the one it takes out: splitMeshRegions would split them off too"
                ));
            }
            // Past the most a region describes: counted, said once for the file.
            let mut past: Vec<String> = Vec::new();
            for zone in z {
                match x.zones.iter().find(|w| w.name == zone.name) {
                    None if x.zones.len() >= crate::topo_set::MAX_ZONES => past.push(zone.name),
                    None => x.zones.push(zone),
                    Some(w) if *w != zone => notes.push(format!(
                        "region {name}: {dict}, which its split reads, makes zone {} of other cells than another split's file: the first is described",
                        zone.name
                    )),
                    Some(_) => {}
                }
            }
            if let Some(first) = past.first() {
                notes.push(format!(
                    "region {of}: {} of {dict}'s zones ({first}{}) aren't described: a region describes at most {} zones",
                    past.len(),
                    if past.len() > 1 { ", …" } else { "" },
                    crate::topo_set::MAX_ZONES
                ));
            }
        }
    }
}

/// Where a solid region's materials are: its `transportProperties`.
pub fn materials_file(region: &str) -> String {
    format!("constant/{region}/transportProperties")
}

/// A material as a solid's `transportProperties` lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct CaseMaterial {
    pub name: String,
    /// Its `buildingMaterialModel`, when it is a plain name.
    pub model: Option<String>,
    /// Whether it has a `buildingMaterialModel` at all (a macro, say, when `model` is `None`).
    pub model_given: bool,
}

/// A solid region's materials as its `transportProperties` lists them (`buildingMaterials`),
/// in order (a name listed twice, twice), and whether every one was read: an entry that isn't a
/// dictionary, or a name given by a macro or a directive (`$m`, `#calc`), is left out. `None`
/// without the list.
pub fn case_materials(case: &Case, region: &str) -> Option<(Vec<CaseMaterial>, bool)> {
    let list = case.dict(&materials_file(region))?.get(&["buildingMaterials"])?;
    let [Node::List { items, .. }] = list.value.as_slice() else { return Some((Vec::new(), false)) };
    let plain = |v: &str| {
        let v = v.trim();
        (!v.is_empty() && !v.starts_with('$') && !v.starts_with('#')).then(|| unquote(v).to_string())
    };
    let mut out = Vec::new();
    let mut all = true;
    for item in items {
        let Node::Dict { body, .. } = item else {
            all = false;
            continue;
        };
        match body.get("name").and_then(Entry::value_text).and_then(|v| plain(&v)) {
            Some(name) => {
                let given = body.get("buildingMaterialModel");
                let model = given.and_then(Entry::value_text).and_then(|v| plain(&v));
                out.push(CaseMaterial { name, model, model_given: given.is_some() });
            }
            None => all = false,
        }
    }
    Some((out, all))
}

/// The names of the steps that build a mesh in `constant/polyMesh`.
const STEP_WORDS: [&str; 4] = ["background", "blockMesh", "createPatch", "snappyHexMesh"];

/// `blockMesh ["dict"] createPatch snappyHexMesh ["dict"]`, in any order, starting with
/// `blockMesh` or `background <region>` (then without `blockMesh`).
fn read_root(items: &[Node]) -> Result<Vec<RootStep>, String> {
    let mut out = Vec::new();
    let mut it = items.iter().peekable();
    while let Some(n) = it.next() {
        let dict = |it: &mut std::iter::Peekable<std::slice::Iter<'_, Node>>, default: &str| match it
            .peek()
            .and_then(|n| string(n))
        {
            Some(d) => {
                it.next();
                d
            }
            None => default.to_string(),
        };
        match atom(n) {
            Some("blockMesh") => out.push(RootStep::BlockMesh(dict(&mut it, BLOCK_DICT))),
            Some("snappyHexMesh") => out.push(RootStep::SnappyHexMesh(dict(&mut it, SNAPPY_DICT))),
            Some("createPatch") => out.push(RootStep::CreatePatch),
            Some("background") => {
                // The region as written: a word (not a step's name), or quoted.
                let of = it.next().and_then(|n| {
                    string(n).or_else(|| atom(n).filter(|a| !STEP_WORDS.contains(a)).map(str::to_string))
                });
                match of {
                    Some(of) if out.is_empty() => out.push(RootStep::Background(of)),
                    Some(_) => return Err("background comes first: the mesh the other steps change".into()),
                    None => {
                        return Err("background is followed by the region whose background mesh it starts from".into());
                    }
                }
            }
            _ => {
                return Err(format!(
                    "`{}` is not a step: background, blockMesh, createPatch or snappyHexMesh",
                    n.compact()
                ));
            }
        }
    }
    match out.first() {
        Some(RootStep::BlockMesh(_)) => {}
        Some(RootStep::Background(_)) => {
            if out.iter().any(|st| matches!(st, RootStep::BlockMesh(_))) {
                return Err("starts from another region's background: a blockMesh after it would replace it".into());
            }
        }
        _ => {
            return Err(
                "starts with blockMesh, which makes the mesh the other steps change, or with background <region>, which starts from the background mesh another region's blockMesh made".into(),
            );
        }
    }
    Ok(out)
}

/// `createPatch changeDictionary topoSet setSet "batch" setFields [( ( "backup" field ) … )]`.
fn read_steps(items: &[Node]) -> Result<Vec<RegionStep>, String> {
    let mut out = Vec::new();
    let mut it = items.iter().peekable();
    while let Some(n) = it.next() {
        match atom(n) {
            Some("createPatch") => out.push(RegionStep::CreatePatch),
            Some("changeDictionary") => out.push(RegionStep::ChangeDictionary),
            Some("topoSet") => out.push(RegionStep::Sets { setset_batch: None }),
            Some("setSet") => match it.next().and_then(string) {
                Some(b) => out.push(RegionStep::Sets { setset_batch: Some(b) }),
                None => return Err("setSet is followed by its batch file, quoted".into()),
            },
            Some("setFields") => {
                let mut restore = Vec::new();
                if let Some(Node::List { items: pairs, .. }) = it.peek() {
                    for pair in pairs.iter() {
                        let ok = match pair {
                            Node::List { items: two, .. } => match two.as_slice() {
                                [b, f] => string(b).zip(atom(f).map(unescaped)),
                                _ => None,
                            },
                            _ => None,
                        };
                        match ok {
                            Some(x) => restore.push(x),
                            None => {
                                return Err(format!(
                                    "setFields restores ( \"backup\" field ) pairs, not {}",
                                    pair.compact()
                                ));
                            }
                        }
                    }
                    it.next();
                }
                out.push(RegionStep::SetFields { restore });
            }
            _ => {
                return Err(format!(
                    "`{}` is not a step: createPatch, changeDictionary, topoSet, setSet or setFields",
                    n.compact()
                ));
            }
        }
    }
    Ok(out)
}

/// The roles of the air region's patches, by name, for the vegetation region's twins.
fn air_roles(case: &Case) -> Vec<(String, Role)> {
    let Some(air) = case.regions.iter().find(|r| r.kind == RegionKind::Fluid) else { return Vec::new() };
    let mut out = Vec::new();
    for p in air.patches.iter().flatten() {
        let u = air
            .field("U")
            .and_then(|f| f.bcs.as_ref())
            .and_then(|bcs| bcs.iter().find(|b| b.patch == p.name && !b.pattern))
            .and_then(|b| b.kind.as_deref());
        if let (Some(role), _) = infer(case, RegionKind::Fluid, p, u, &[]) {
            out.push((p.name.clone(), role));
        }
    }
    out
}

/// The patches the `createPatchDict` region `name`'s `createPatch` reads makes of others
/// (`constructFrom patches`): their `from`, a patch the list doesn't have added (its role not
/// told), and the type it is made of where the role wouldn't give it (`type`). The region's own dictionary when its steps run `createPatch`, else
/// `system/createPatchDict` when its mesh does. What can't be told (a face set, a macro) is noted.
fn import_created(
    case: &Case,
    name: &str,
    kind: RegionKind,
    mesh: &crate::workflow::RegionMesh,
    patches: &mut Vec<PatchDesc>,
    notes: &mut Vec<String>,
) {
    let own = mesh.steps.contains(&RegionStep::CreatePatch);
    let at_root = matches!(&mesh.build, MeshBuild::Root(s) if s.contains(&RootStep::CreatePatch));
    if own && at_root {
        notes.push(format!(
            "region {name}: createPatch runs both in its mesh and after it: only system/{name}/createPatchDict is read, and workflow.dictionaries writes neither while the region has patches to make, until one is taken out"
        ));
    }
    let path = match (own, at_root) {
        (true, _) => crate::create_patch::dict_path(name),
        (false, true) => crate::create_patch::ROOT_PATH.to_string(),
        (false, false) => return,
    };
    let Some(doc) = case.dict(&path) else {
        notes.push(format!("region {name}: createPatch runs, but {path} isn't there or doesn't load"));
        return;
    };
    let items = match doc.root.get("patches").and_then(|e| crate::create_patch::listed(&e.value)) {
        Some(items) => items,
        None => {
            notes.push(format!("region {name}: {path} has no plain patches list: what createPatch makes isn't told"));
            return;
        }
    };
    let one = |d: &umcf_foam_dict::Dict, k: &str| match d.get(k).map(|e| e.value.as_slice()) {
        Some([Node::Atom(t)]) => Some(t.text.clone()),
        _ => None,
    };
    // The patches by name, as items are many (a hostile file); a few notes, then a count.
    let mut at: HashMap<String, usize> = patches.iter().enumerate().map(|(i, p)| (p.name.clone(), i)).collect();
    // A name given twice is one patch of both items' sources, as createPatch makes it.
    let mut imported: HashMap<String, HashSet<String>> = HashMap::new();
    // The patches made, in the dictionary's order (createPatch's: the last to take a face has it).
    let mut order: Vec<String> = Vec::new();
    // For a name given again after another: the name of the item before.
    let mut last: Option<String> = None;
    let mut again: HashSet<String> = HashSet::new();
    let mut noted = 0usize;
    let mut note = |notes: &mut Vec<String>, m: String| {
        noted += 1;
        if noted <= MAX_CREATE_NOTES {
            notes.push(m);
        }
    };
    for n in items {
        let Node::Dict { body, .. } = n else {
            note(notes, format!("region {name}: an item of the patches of {path} isn't a dictionary: left out"));
            continue;
        };
        let plain = |t: &String| !t.starts_with(['$', '#']);
        let Some(patch) = one(body, "name").filter(plain).map(|t| unescaped(&t)) else {
            note(notes, format!("region {name}: a patch of {path} has no plain name: left out"));
            continue;
        };
        if crate::create_patch::keys_twice(body) {
            note(
                notes,
                format!(
                    "region {name}, patch {patch}: {path} gives a key of it twice, which OpenFOAM merges: left out"
                ),
            );
            continue;
        }
        // A patchInfo that isn't a dictionary (nor a macro's), and keys createPatch doesn't
        // read that the description can't hold.
        if let Some(e) = body.get("patchInfo")
            && e.dict().is_none()
            && !matches!(e.value.as_slice(), [Node::Atom(t)] if t.text.starts_with(['$', '#']))
        {
            note(
                notes,
                format!("region {name}, patch {patch}: {path} gives its patchInfo, which isn't a dictionary: left out"),
            );
            continue;
        }
        if let Some(k) = body
            .entries()
            .map(|e| e.key())
            .find(|k| !matches!(*k, "name" | "patchInfo" | "constructFrom" | "patches" | "set"))
        {
            note(
                notes,
                format!(
                    "region {name}, patch {patch}: {path} gives it {}, which the description doesn't hold: left out",
                    crate::create_patch::cut(k)
                ),
            );
            continue;
        }
        if !crate::create_patch::whole(body) {
            note(
                notes,
                format!("region {name}, patch {patch}: {path} gives part of it by a macro or directive: left out"),
            );
            continue;
        }
        match one(body, "constructFrom").map(|t| unescaped(&t)).as_deref() {
            Some("patches") => {}
            Some(c) => {
                note(
                    notes,
                    format!(
                        "region {name}, patch {patch}: {path} makes it of a {c}, which the description doesn't hold: left out"
                    ),
                );
                continue;
            }
            None => {
                note(notes, format!("region {name}, patch {patch}: {path} gives no plain constructFrom: left out"));
                continue;
            }
        }
        let from: Option<Vec<String>> =
            body.get("patches").and_then(|e| crate::create_patch::listed(&e.value)).and_then(|items| {
                items
                    .iter()
                    .map(|n| atom(n).filter(|t| crate::create_patch::source_ok(t)).map(str::to_string))
                    .collect()
            });
        let Some(from) = from.filter(|f| !f.is_empty()) else {
            note(
                notes,
                format!(
                    "region {name}, patch {patch}: the patches {path} makes it of aren't a plain list of names and quoted patterns OpenFOAM compiles (without quotes, backslashes, braces or spaces inside): left out"
                ),
            );
            continue;
        };
        // Its type, kept where the role wouldn't give it (none, or another); a patchInfo holding
        // more (a cyclic's or mapped patch's entries) isn't the description's.
        let info = body.get("patchInfo").and_then(Entry::dict);
        let given = info.and_then(|i| one(i, "type")).map(|t| unescaped(&t));
        let more = info.is_some_and(|i| {
            i.entries().any(|e| e.key() != "type")
                || i.items.iter().any(|x| !matches!(x, umcf_foam_dict::Item::Entry(_)))
        });
        if more
            || given
                .as_deref()
                .is_some_and(|t| !crate::description_edit::plain_name(t) || crate::blocks::needs_own_entries(t))
        {
            note(
                notes,
                format!(
                    "region {name}, patch {patch}: {path} gives its patchInfo more than a plain type the description holds (a mapped or cyclic type, its entries): left out"
                ),
            );
            continue;
        }
        let own = |role: Option<Role>| {
            given.clone().filter(|t| role.is_none_or(|r| crate::create_patch::role_type(kind, r) != t.as_str()))
        };
        // A name given again after another: its sources join the first item's place, which
        // changes where the faces it shares with those between go (the last to take a face has
        // it), and any two may take the same faces (a source both name, a pattern, a name that is
        // a patch group). A patch noted once (a later repeat comes after this one); in one pass.
        if let Some(q) = last.as_ref().filter(|q| imported.contains_key(&patch) && **q != patch)
            && again.insert(patch.clone())
        {
            note(
                notes,
                format!(
                    "region {name}, patch {patch}: {path} makes it again after {q}: the description makes it of both items' sources in the first one's place, which may give faces they share to {q} (any two may take the same faces: a source both name, a pattern, a patch group; workflow.dictionaries leaves the file as it is)"
                ),
            );
        }
        if last.as_ref() != Some(&patch) {
            last = Some(patch.clone());
        }
        if !imported.contains_key(&patch) {
            order.push(patch.clone());
        }
        match at.get(&patch).and_then(|i| patches.get_mut(*i)) {
            Some(p) if imported.contains_key(&patch) => {
                let seen = imported.entry(patch).or_default();
                for f in from {
                    if seen.insert(f.clone()) {
                        p.from.push(f);
                    }
                }
            }
            Some(p) => {
                let mut seen = HashSet::new();
                let from: Vec<String> = from.into_iter().filter(|f| seen.insert(f.clone())).collect();
                imported.insert(patch.clone(), seen);
                p.from = from;
                p.kind = own(p.role);
            }
            None => {
                let kind = own(None);
                note(
                    notes,
                    format!(
                        "region {name}, patch {patch}: made by createPatch, its role isn't told (the mesh doesn't have it)"
                    ),
                );
                at.insert(patch.clone(), patches.len());
                let mut seen = HashSet::new();
                let from: Vec<String> = from.into_iter().filter(|f| seen.insert(f.clone())).collect();
                imported.insert(patch.clone(), seen);
                patches.push(PatchDesc { view_factors: None, name: patch, role: None, partner: None, from, kind });
            }
        }
    }
    if noted > MAX_CREATE_NOTES {
        notes.push(format!("region {name}: {path}: and {} more notes like these", noted - MAX_CREATE_NOTES));
    }
    // The patches made take the places of those made, in the dictionary's order; the others
    // keep the mesh's.
    // (A name the mesh gives twice: the copy made of others only, the other left where it is.)
    // In one pass (many patches in a hostile file).
    let mut slotted: HashSet<String> = HashSet::new();
    let mut rest: Vec<Option<PatchDesc>> = Vec::with_capacity(patches.len());
    let mut made: HashMap<String, PatchDesc> = HashMap::new();
    for p in std::mem::take(patches) {
        if imported.contains_key(&p.name) && !p.from.is_empty() && slotted.insert(p.name.clone()) {
            rest.push(None);
            made.insert(p.name.clone(), p);
        } else {
            rest.push(Some(p));
        }
    }
    let mut placed: Vec<PatchDesc> = order.iter().filter_map(|n| made.remove(n)).collect();
    placed.extend(made.into_values());
    let mut placed = placed.into_iter();
    patches.extend(rest.into_iter().filter_map(|p| p.or_else(|| placed.next())));
    patches.extend(placed);
}

/// The most notes [`import_created`] gives for one dictionary before it counts the rest.
const MAX_CREATE_NOTES: usize = 20;

/// A patch's role and partner, as far as the mesh and the velocity condition (`u`) tell.
fn infer(
    case: &Case,
    kind: RegionKind,
    p: &Patch,
    u: Option<&str>,
    air_roles: &[(String, Role)],
) -> (Option<Role>, Option<(String, String)>) {
    let partner_region = p.param("neighbourRegion").or_else(|| p.param("sampleRegion")).map(|s| unquote(s).to_string());
    // The canopy maps to the neighbour's cells, not to a patch of it: OpenFOAM-12's
    // mappedInternal, OpenFOAM-8's mapped patches with `sampleMode nearestCell`.
    let to_cells = p.kind == "mappedInternal" || p.param("sampleMode").map(unquote) == Some("nearestCell");
    let partner_region = partner_region.filter(|_| !to_cells);
    let partner = partner_region.map(|r| {
        let patch = p.param("neighbourPatch").or_else(|| p.param("samplePatch")).map_or(p.name.as_str(), unquote);
        (r, patch.to_string())
    });
    let partner_kind = partner.as_ref().and_then(|(r, _)| case.region(r)).map(|r| r.kind);
    let name = p.name.to_ascii_lowercase();
    let role = match kind {
        RegionKind::Vegetation => {
            if to_cells || name == "air_to_vegetation" {
                Some(Role::Canopy)
            } else {
                match air_roles.iter().find(|(n, _)| *n == p.name).map(|(_, r)| *r) {
                    Some(Role::Inlet | Role::Outlet | Role::Side | Role::Top) => Some(Role::Sky),
                    Some(r @ (Role::Ground | Role::Coupled)) => Some(r),
                    // Mapped to its twin, whose role the air's patch doesn't tell (the tutorials'
                    // empty `buildings`, a side whose condition isn't read): a wall is coupled,
                    // an open side the sky.
                    _ if p.kind == "mappedWall" && partner.is_some() => Some(Role::Coupled),
                    _ if matches!(p.kind.as_str(), "mapped" | "mappedPatch") && partner.is_some() => Some(Role::Sky),
                    _ => None,
                }
            }
        }
        RegionKind::Solid => {
            if matches!(partner_kind, Some(RegionKind::Fluid | RegionKind::Vegetation)) {
                Some(Role::Coupled)
            } else if name == "interior" || name.ends_with("_interior") {
                Some(Role::Interior)
            } else if name == "bottom" {
                Some(Role::Bottom)
            } else if name == "sides" || name == "side" {
                Some(Role::Side)
            } else {
                None
            }
        }
        RegionKind::Fluid | RegionKind::Single => {
            if matches!(partner_kind, Some(RegionKind::Solid)) {
                Some(Role::Coupled)
            } else if name == "top" || name == "sky" {
                Some(Role::Top)
            } else if name == "ground" || name == "floor" || name == "terrain" {
                Some(Role::Ground)
            } else {
                match u {
                    Some(
                        "atmBoundaryLayerInletVelocity"
                        | "fixedValue"
                        | "uniformFixedValue"
                        | "timeVaryingMappedFixedValue"
                        | "flowRateInletVelocity"
                        | "surfaceNormalFixedValue"
                        | "turbulentInlet",
                    ) if p.kind != "wall" => Some(Role::Inlet),
                    Some(
                        "inletOutlet" | "zeroGradient" | "pressureInletOutletVelocity" | "outletInlet" | "advective",
                    ) => Some(Role::Outlet),
                    Some("slip" | "symmetry" | "symmetryPlane") => Some(Role::Side),
                    _ if matches!(p.kind.as_str(), "symmetry" | "symmetryPlane") => Some(Role::Side),
                    _ => None,
                }
            }
        }
    };
    (role, partner)
}

#[cfg(test)]
#[path = "description_tests.rs"]
pub(crate) mod tests;
