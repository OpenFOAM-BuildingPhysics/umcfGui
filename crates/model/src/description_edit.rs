//! Edits to the case's workflow description (`system/umcfWorkflow`), entry by entry: each
//! changes only the entries it names (`foam-dict`'s set, remove and rename), so the file's
//! comments, order and layout stay. They change the description only; the scripts and
//! dictionaries follow once they are written from it (gaps rows 4–8).

use umcf_foam_dict::{Document, Node, unquote};

use crate::description::{PATH, Role};
use crate::workflow::MeshBuild;
use crate::{Case, Error, RegionKind, Result};

/// A change to a patch of the description; `None` leaves that part as it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PatchEdit {
    /// `Some(None)` takes the role away.
    pub role: Option<Option<Role>>,
    /// The region and patch it is coupled to; `Some(None)` takes the partner away.
    pub partner: Option<Option<(String, String)>>,
    /// A new name; the partners that name the patch follow it.
    pub rename: Option<String>,
    /// The patches `createPatch` makes it of (names, or patterns); `Some(vec![])` takes them
    /// away.
    pub from: Option<Vec<String>>,
    /// Its type, over the one its role gives; `Some(None)` takes it away.
    pub kind: Option<Option<String>>,
    /// How `faceAgglomerate` coarsens it, a patch of the radiation region; `Some(None)` takes
    /// it away (its role's then).
    pub view_factors: Option<Option<crate::view_factors::Agglomeration>>,
}

/// What an edit did, besides the change itself.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EditReport {
    /// Whether the entry it changed is new.
    pub added: bool,
    /// Other patches whose partner was changed with it (`region/patch`).
    pub followed: Vec<String>,
    /// Patches whose partner now names what isn't in the description.
    pub dangling: Vec<String>,
}

/// A name as a description entry takes it from a command: one OpenFOAM word that needs no
/// quotes (`air`, `air_to_street`, `wall-1`), so that it is found and written the same way.
pub fn plain_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | ':'))
        && !s.starts_with(|c: char| c.is_ascii_digit() || c == '-')
}

/// The word for `k` in the description (`Single` never gets there: it is refused first).
fn kind_name(k: RegionKind) -> &'static str {
    match k {
        RegionKind::Solid => "solid",
        RegionKind::Vegetation => "vegetation",
        RegionKind::Fluid | RegionKind::Single => "fluid",
    }
}

/// An edit refused, with why.
fn refuse(message: String) -> Error {
    Error::Describe(message)
}

/// `s` as a name the edit takes, or why not (`what` names it in the message).
fn name(what: &str, s: &str) -> Result<()> {
    if plain_name(s) {
        Ok(())
    } else {
        Err(refuse(format!(
            "{what} `{s}` is not a plain OpenFOAM name (letters, digits, _ . - :, not starting with a digit or -)"
        )))
    }
}

/// How many entries `path` names: each key on it must be there once at most, as the reader
/// takes the first and an edit the last of keys given twice.
fn once(doc: &Document, path: &[&str]) -> Result<bool> {
    let mut dict = &doc.root;
    for (i, key) in path.iter().enumerate() {
        let n = dict.keys().filter(|k| k == key).count();
        if n > 1 {
            return Err(refuse(format!(
                "{PATH}: `{}` is given {n} times: mend the file by hand first",
                path.get(..=i).map(|p| p.join("/")).unwrap_or_default()
            )));
        }
        let Some(e) = dict.get(key) else { return Ok(false) };
        if i + 1 < path.len() {
            match e.dict() {
                Some(d) => dict = d,
                None => {
                    let at = path.get(..=i).map(|p| p.join("/")).unwrap_or_default();
                    return Err(refuse(format!("{PATH}: `{at}` is not a dictionary")));
                }
            }
        }
    }
    Ok(true)
}

/// Every patch's partner as the file has it (region, patch, partner region, partner patch),
/// whatever else the reader makes of the region or patch (a region whose kind it can't read is
/// one it leaves out): the partners a rename follows, or a region taken out leaves.
fn partners(doc: &Document) -> Vec<(String, String, String, String)> {
    let mut out = Vec::new();
    let Some(regions) = doc.get(&["regions"]).and_then(|e| e.dict()) else { return out };
    for r in regions.entries() {
        let Some(patches) = r.dict().and_then(|b| b.get("patches")).and_then(|e| e.dict()) else { continue };
        for p in patches.entries() {
            let Some(partner) = p.dict().and_then(|b| b.get("partner")) else { continue };
            let [Node::List { items, .. }] = partner.value.as_slice() else { continue };
            if let [Node::Atom(a), Node::Atom(b)] = items.as_slice() {
                out.push((
                    r.key().to_string(),
                    p.key().to_string(),
                    unquote(&a.text).to_string(),
                    unquote(&b.text).to_string(),
                ));
            }
        }
    }
    out
}

/// An entry of the dictionary at `path` that ends without `;` (`{ role inlet }`, which OpenFOAM
/// reads): a key set after it would be read as part of its value, so the edit is refused.
fn unended(doc: &Document, path: &[&str]) -> Result<()> {
    let Some(body) = doc.get(path).and_then(|e| e.dict()) else { return Ok(()) };
    for e in body.entries() {
        if e.end.is_none() && e.dict().is_none() {
            return Err(refuse(format!(
                "{PATH}: `{}/{}` has no `;` at its end: mend the file by hand first",
                path.join("/"),
                e.key()
            )));
        }
    }
    Ok(())
}

/// What a patch's `viewFactors` entry holds that setting its numbers would lose: a macro or
/// directive given for it or in it, a key other than its two, a value that isn't one plain word.
fn view_factors_other(e: &umcf_foam_dict::Entry) -> Option<String> {
    let Some(body) = e.dict() else {
        let text = e.value_text().unwrap_or_default();
        let t = text.trim();
        return (t.starts_with('$') || t.starts_with('#')).then(|| format!("`{t}`"));
    };
    for item in &body.items {
        let umcf_foam_dict::Item::Entry(x) = item else {
            return Some(format!("`{}`", item.to_string().trim()));
        };
        if !["nFacesInCoarsestLevel", "featureAngle"].contains(&x.key()) {
            return Some(format!("another key ({})", x.key()));
        }
        // Twice: one set, the other left, which the description doesn't read.
        if body.items.iter().filter(|i| matches!(i, umcf_foam_dict::Item::Entry(y) if y.key() == x.key())).count() > 1 {
            return Some(format!("{} given twice", x.key()));
        }
        let v = x.value_text().unwrap_or_default();
        let v = v.trim();
        if v.is_empty() || v.starts_with('$') || v.starts_with('#') || v.contains(char::is_whitespace) {
            return Some(format!("{} given as `{v}`", x.key()));
        }
    }
    None
}

/// The entry at `path` written again on one line with `changes` (`key`, its new value or
/// `None` to take it out), as the description writes a patch or a material: `{ role inlet; }`.
/// What else it holds is kept as it is written (a value the reader can't read, a quoted name, a
/// key it doesn't know); a new key goes last. `None` when it can't be: the entry isn't one line
/// of entries without comments (a macro, a directive, a dictionary laid out by hand), or isn't a
/// dictionary; then it is edited key by key.
fn one_line(doc: &Document, path: &[&str], changes: &[(&str, Option<String>)]) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut done: Vec<&str> = Vec::new();
    if let Some(e) = doc.get(path) {
        let body = e.dict()?;
        let text: String = e.value.iter().map(ToString::to_string).collect();
        if text.trim_start().contains(['\n', '\r']) || text.contains("//") || text.contains("/*") {
            return None;
        }
        for item in &body.items {
            let umcf_foam_dict::Item::Entry(entry) = item else { return None };
            match changes.iter().find(|(k, _)| *k == entry.key()) {
                Some((k, v)) => {
                    if let Some(v) = v {
                        parts.push(part(k, v));
                    }
                    done.push(k);
                }
                None => parts.push(item.to_string().trim().to_string()),
            }
        }
    }
    for (k, v) in changes {
        if let (false, Some(v)) = (done.contains(k), v) {
            parts.push(part(k, v));
        }
    }
    Some(if parts.is_empty() { "{ }".to_string() } else { format!("{{ {} }}", parts.join(" ")) })
}

/// `key value;`, or `key { … }` for a dictionary, which ends at its `}` (a `;` after it would
/// be a stray one of its own).
fn part(k: &str, v: &str) -> String {
    if v.starts_with('{') { format!("{k} {v}") } else { format!("{k} {v};") }
}

impl Case {
    /// The description as the edits find it: loaded as a dictionary of the case's own, not a
    /// link to another.
    fn editable(&self) -> Result<&Document> {
        if self.resolve(PATH) != PATH || self.aliases().any(|(_, p)| p == PATH) {
            return Err(Error::IsDict(PATH.to_string()));
        }
        self.dict(PATH).ok_or_else(|| {
            refuse(format!(
                "the case has no {PATH} (or it doesn't load): workflow.import writes one from the case first"
            ))
        })
    }

    /// The kind of `region` in the description, `None` when it isn't there.
    fn described_kind(&self, region: &str) -> Option<RegionKind> {
        self.description().and_then(|(d, _)| d.region(region).map(|r| r.kind))
    }

    /// Adds `region` of `kind` to the description, or gives it that kind. A solid with materials
    /// stays a solid (the materials would be left out).
    pub fn describe_region(&mut self, region: &str, kind: RegionKind) -> Result<EditReport> {
        name("region", region)?;
        if kind == RegionKind::Single {
            return Err(refuse("a region is fluid, solid or vegetation".into()));
        }
        let doc = self.editable()?;
        let there = once(doc, &["regions", region])?;
        if there {
            once(doc, &["regions", region, "kind"])?;
            once(doc, &["regions", region, "materials"])?;
            // Materials as the reader may find them: any item, or a value that isn't a dictionary.
            let materials = doc
                .get(&["regions", region, "materials"])
                .is_some_and(|e| e.dict().is_none_or(|m| !m.items.is_empty()));
            if kind != RegionKind::Solid && materials {
                return Err(refuse(format!(
                    "region {region} has materials: remove them first (only a solid has materials)"
                )));
            }
        }
        // An empty `materials { }` goes with the solid it was for: another kind may have none.
        if there && kind != RegionKind::Solid {
            self.remove(PATH, &["regions", region, "materials"])?;
        }
        self.set(PATH, &["regions", region, "kind"], kind_name(kind))?;
        Ok(EditReport { added: !there, ..EditReport::default() })
    }

    /// Takes `region` out of the description. The patches that were coupled to it are listed.
    pub fn undescribe_region(&mut self, region: &str) -> Result<EditReport> {
        name("region", region)?;
        let doc = self.editable()?;
        if !once(doc, &["regions", region])? {
            return Err(refuse(format!("region {region} is not in {PATH}")));
        }
        self.remove(PATH, &["regions", region])?;
        let mut dangling = Vec::new();
        for (r, p, pr, _) in partners(self.editable()?) {
            if pr == region {
                dangling.push(format!("{r}/{p}"));
            }
        }
        // Regions meshed from its background.
        if let Some((d, _)) = self.description() {
            for r in d.regions.iter().filter(|r| r.mesh.as_ref().and_then(MeshBuild::background) == Some(region)) {
                dangling.push(format!("{}/mesh (background)", r.name));
            }
        }
        if let Some(rad) = self.description().and_then(|(d, _)| d.radiation) {
            if rad.region == region {
                dangling.push("radiation".to_string());
            }
            if rad.lai_region.as_deref() == Some(region) {
                dangling.push("radiation lai".to_string());
            }
        }
        Ok(EditReport { dangling, ..EditReport::default() })
    }

    /// Changes a patch of `region` in the description: its role, its partner, its name. A
    /// patch the region doesn't list is added (not when it is to be renamed). A new name is
    /// followed by the partners that named the old one.
    pub fn describe_patch(&mut self, region: &str, patch: &str, edit: &PatchEdit) -> Result<EditReport> {
        name("region", region)?;
        name("patch", patch)?;
        if let Some(Some((r, p))) = &edit.partner {
            name("partner region", r)?;
            name("partner patch", p)?;
        }
        if let Some(to) = &edit.rename {
            name("new name", to)?;
        }
        let from: Option<Vec<String>> =
            edit.from.as_ref().map(|f| f.iter().map(|s| crate::create_patch::source_token(s)).collect());
        for f in from.iter().flatten() {
            if !crate::create_patch::source_ok(f) {
                return Err(refuse(format!(
                    "from `{f}` is neither a plain OpenFOAM name nor a pattern OpenFOAM compiles, without quotes, backslashes, braces or spaces inside"
                )));
            }
        }
        if let Some(Some(t)) = &edit.kind {
            name("type", t)?;
            if crate::blocks::needs_own_entries(t) {
                return Err(refuse(format!(
                    "type {t} needs entries of its own (neighbourPatch, …): changeDictionary gives it from the role and partner"
                )));
            }
        }
        if edit == &PatchEdit::default() {
            return Err(refuse(
                "nothing to change: give a role, a partner, the patches it is made of, a type, view factors or a new name".into(),
            ));
        }
        // A type is read only with from: neither left without the other.
        // (Not told while the description doesn't read: the edit then sees what is there.)
        if (edit.from.is_some() || edit.kind.is_some())
            && let Some((d, _)) = self.description()
        {
            let now = d.region(region).and_then(|r| r.patches.iter().find(|p| p.name == patch).cloned());
            let from =
                edit.from.as_ref().map_or_else(|| now.as_ref().is_some_and(|p| !p.from.is_empty()), |f| !f.is_empty());
            let kind =
                edit.kind.as_ref().map_or_else(|| now.as_ref().is_some_and(|p| p.kind.is_some()), Option::is_some);
            if kind && !from {
                return Err(refuse(format!(
                    "patch {patch} of region {region}: a type is read only for a patch createPatch makes (from): give from too, or take the type away (null)"
                )));
            }
        }
        if let Some(Some(a)) = &edit.view_factors
            && let Some(why) = a.problem()
        {
            return Err(refuse(format!("patch {patch} of region {region}: {why}")));
        }
        let doc = self.editable()?;
        if !once(doc, &["regions", region])? {
            return Err(refuse(format!("region {region} is not in {PATH}: describe it first")));
        }
        // Read for the radiation region's patches only.
        if matches!(edit.view_factors, Some(Some(_))) {
            once(doc, &["radiation", "region"])?;
            let rad = doc.value(&["radiation", "region"]).map(|v| unquote(&v).to_string());
            if rad.as_deref() != Some(region) {
                return Err(refuse(format!(
                    "patch {patch} of region {region}: viewFactors is read only for the patches of the radiation region ({})",
                    rad.map_or_else(|| format!("{PATH} runs none"), |r| format!("{r} in {PATH}"))
                )));
            }
        }
        let there = once(doc, &["regions", region, "patches", patch])?;
        let base = ["regions", region, "patches", patch];
        if there {
            once(doc, &[&base[..], &["viewFactors"]].concat())?;
            // One there holding what setting it would lose (another key, a macro, a directive):
            // refused, left as it is. A number out of range is set over.
            if let Some(Some(_)) = edit.view_factors
                && let Some(what) = doc.get(&[&base[..], &["viewFactors"]].concat()).and_then(view_factors_other)
            {
                return Err(refuse(format!(
                    "patch {patch} of region {region}: its viewFactors in {PATH} holds {what}, which setting it would lose: mend it by hand"
                )));
            }
            once(doc, &[&base[..], &["role"]].concat())?;
            once(doc, &[&base[..], &["partner"]].concat())?;
            once(doc, &[&base[..], &["from"]].concat())?;
            once(doc, &[&base[..], &["type"]].concat())?;
            unended(doc, &base)?;
        } else if edit.rename.is_some() {
            return Err(refuse(format!("patch {patch} of region {region} is not in {PATH}: nothing to rename")));
        }
        let mut followed = Vec::new();
        // The partners that name the patch, found before the rename (its own too, when it is
        // coupled to itself), each checked before anything changes.
        let mut naming: Vec<(String, String)> = Vec::new();
        if let Some(to) = &edit.rename {
            if to == patch {
                return Err(refuse(format!("patch {patch} of region {region} has that name already")));
            }
            if once(doc, &["regions", region, "patches", to])? {
                return Err(refuse(format!("region {region} has a patch {to} already")));
            }
            // Its blocks follow the rename: only from blocks that read whole.
            if doc.get(&["regions", region, "blocks"]).is_some() {
                self.blocks_read(region)?;
                // `defaultFaces` in the blocks is the faces left to blockMesh: a patch renamed to
                // it would join them, one renamed from it would take them all.
                if to == crate::blocks::DEFAULT_FACES || patch == crate::blocks::DEFAULT_FACES {
                    return Err(refuse(format!(
                        "region {region} has blocks, where {} is the faces left to blockMesh: renaming {patch} to {to} would join or split them; change the blocks with mesh.block",
                        crate::blocks::DEFAULT_FACES
                    )));
                }
            }
            // Nor one its blocks name: the two would become one.
            if let Some(g) = self.description().and_then(|(d, _)| d.region(region).and_then(|r| r.blocks.clone()))
                && (g.patch_names().contains(&to.as_str()) || g.given_type(to).is_some())
            {
                return Err(refuse(format!(
                    "region {region}'s blocks name a patch {to} already: renaming {patch} to it would make the two one"
                )));
            }
            // Nor one another patch is made of (by name): its from would name what isn't there.
            if let Some(by) = self.description().and_then(|(d, _)| {
                d.region(region)?
                    .patches
                    .iter()
                    .find(|q| {
                        // The patch renamed is made of what this call gives it, where it gives it.
                        let from = match &from {
                            Some(given) if q.name == patch => given,
                            _ => &q.from,
                        };
                        from.iter().any(|f| crate::create_patch::normal(f) == patch)
                    })
                    .map(|q| q.name.clone())
            }) {
                return Err(refuse(format!(
                    "patch {by} of region {region} is made of {patch} (from): renaming {patch} would leave it made of what isn't there; change its from first"
                )));
            }
            for (r, p, pr, pp) in partners(doc) {
                // Its own partner, when this call sets it, is the one given.
                let own = r == region && p == patch;
                if pr == region && pp == patch && !(own && edit.partner.is_some()) {
                    naming.push((r, p));
                }
            }
            for (r, p) in &naming {
                once(doc, &["regions", r, "patches", p, "partner"])?;
            }
        }
        let changes: Vec<(&str, Option<String>)> = [
            edit.role.map(|r| ("role", r.map(|r| r.name().to_string()))),
            edit.partner.as_ref().map(|p| ("partner", p.as_ref().map(|(r, q)| format!("( {r} {q} )")))),
            from.as_ref().map(|f| ("from", (!f.is_empty()).then(|| format!("( {} )", f.join(" "))))),
            edit.kind.as_ref().map(|t| ("type", t.clone())),
            edit.view_factors.map(|a| ("viewFactors", a.map(|a| a.entry()))),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !changes.is_empty() {
            match one_line(self.editable()?, &base, &changes) {
                // As the description writes a patch, on its line: `west { role inlet; }`.
                Some(value) => self.set_inline(PATH, &base, &value)?,
                // Laid out by hand: each key set where it is, the rest as it was.
                None => {
                    for (k, v) in &changes {
                        let path = [&base[..], &[*k]].concat();
                        // A patch's view factors there as a dictionary of its two numbers (and
                        // comments): the numbers set in it, its comments kept (one holding more
                        // is refused above).
                        if let (true, Some(Some(a))) = (*k == "viewFactors", edit.view_factors)
                            && self
                                .editable()?
                                .get(&path)
                                .is_some_and(|e| e.dict().is_some() && view_factors_other(e).is_none())
                        {
                            for (key, value) in [
                                ("nFacesInCoarsestLevel", a.faces.to_string()),
                                ("featureAngle", crate::blocks::number(a.feature_angle)),
                            ] {
                                self.set(PATH, &[&path[..], &[key]].concat(), &value)?;
                            }
                            continue;
                        }
                        match v {
                            Some(v) => self.set(PATH, &path, v)?,
                            None => {
                                self.remove(PATH, &path)?;
                            }
                        }
                    }
                }
            }
        }
        // The region's blocks that name the patch, renamed with it.
        let blocks = edit.rename.as_ref().and_then(|to| {
            let mut g = self.description()?.0.region(region)?.blocks.clone()?;
            g.rename_patch(patch, to).then_some(g)
        });
        if let Some(to) = &edit.rename {
            self.rename_described(&base, to)?;
            if let Some(g) = &blocks {
                self.describe_blocks(region, g)?;
            }
            for (r, p) in naming {
                // Its own partner is under its new name now.
                let p = if r == region && p == patch { to.clone() } else { p };
                self.set(PATH, &["regions", &r, "patches", &p, "partner"], &format!("( {region} {to} )"))?;
                followed.push(format!("{r}/{p}"));
            }
        }
        Ok(EditReport { added: !there, followed, ..EditReport::default() })
    }

    /// Adds a material to a solid `region` of the description, or gives it `model`
    /// (`Some(None)` takes the model away).
    pub fn describe_material(
        &mut self,
        region: &str,
        material: &str,
        model: Option<Option<&str>>,
    ) -> Result<EditReport> {
        name("region", region)?;
        name("material", material)?;
        if let Some(Some(m)) = model {
            name("model", m)?;
        }
        let doc = self.editable()?;
        if !once(doc, &["regions", region])? {
            return Err(refuse(format!("region {region} is not in {PATH}: describe it first")));
        }
        if self.described_kind(region) != Some(RegionKind::Solid) {
            return Err(refuse(format!("region {region} is not a solid: only a solid has materials")));
        }
        let doc = self.editable()?;
        let base = ["regions", region, "materials", material];
        let there = once(doc, &base)?;
        if there {
            once(doc, &[&base[..], &["model"]].concat())?;
            unended(doc, &base)?;
        }
        let changes: Vec<(&str, Option<String>)> =
            model.map(|m| ("model", m.map(str::to_string))).into_iter().collect();
        if !there || !changes.is_empty() {
            match one_line(self.editable()?, &base, &changes) {
                Some(value) => self.set_inline(PATH, &base, &value)?,
                None => {
                    for (k, v) in &changes {
                        let path = [&base[..], &[*k]].concat();
                        match v {
                            Some(v) => self.set(PATH, &path, v)?,
                            None => {
                                self.remove(PATH, &path)?;
                            }
                        }
                    }
                }
            }
        }
        Ok(EditReport { added: !there, ..EditReport::default() })
    }

    /// Takes a material out of a solid `region` of the description.
    pub fn undescribe_material(&mut self, region: &str, material: &str) -> Result<EditReport> {
        name("region", region)?;
        name("material", material)?;
        let doc = self.editable()?;
        if !once(doc, &["regions", region, "materials", material])? {
            return Err(refuse(format!("region {region} has no material {material} in {PATH}")));
        }
        self.remove(PATH, &["regions", region, "materials", material])?;
        Ok(EditReport::default())
    }

    /// Gives `region` of the description the cell zone `zone` (its entry in `zones`, written
    /// whole), a new one going last: the order is the one the zones are made in. Refused for a
    /// zone that isn't right ([`crate::topo_set::CellZone::problem`]).
    pub fn describe_zone(&mut self, region: &str, zone: &crate::topo_set::CellZone) -> Result<EditReport> {
        name("region", region)?;
        name("zone", &zone.name)?;
        if let Some(p) = zone.problem() {
            return Err(refuse(format!("zone {} {p}", zone.name)));
        }
        let doc = self.editable()?;
        if !once(doc, &["regions", region])? {
            return Err(refuse(format!("region {region} is not in {PATH}: describe it first")));
        }
        if once(doc, &["regions", region, "zones"])?
            && doc.get(&["regions", region, "zones"]).is_some_and(|e| e.dict().is_none())
        {
            return Err(refuse(format!(
                "{PATH}: `regions/{region}/zones` is not a dictionary: mend the file by hand first"
            )));
        }
        let there = once(doc, &["regions", region, "zones", &zone.name])?;
        // The entry is written whole: what it holds besides min, max, surface and outside (another
        // key, a macro, a directive, a value without a key) would be lost: refused, named.
        if let Some(e) = doc.get(&["regions", region, "zones", &zone.name]) {
            let mut other: Vec<String> = Vec::new();
            match e.dict() {
                Some(old) => {
                    let mut seen: Vec<&str> = Vec::new();
                    for item in &old.items {
                        match item {
                            // A kept key's value with a macro or directive in it, or a key given
                            // twice: lost too.
                            umcf_foam_dict::Item::Entry(x)
                                if ["min", "max", "surface", "outside"].contains(&x.key()) =>
                            {
                                if let Some(n) = x.value.iter().map(Node::compact).find(|t| t.contains(['$', '#'])) {
                                    // A long value (an outside list) shortened.
                                    let n = match n.char_indices().nth(60) {
                                        Some((at, _)) => format!("{} …", &n[..at]),
                                        None => n,
                                    };
                                    other.push(format!("`{} {n}`", x.key()));
                                } else if seen.contains(&x.key()) {
                                    other.push(format!("a second `{}`", x.key()));
                                }
                                seen.push(x.key());
                            }
                            umcf_foam_dict::Item::Entry(x) => other.push(format!("`{}`", x.key())),
                            umcf_foam_dict::Item::Directive { name, .. } | umcf_foam_dict::Item::Macro { name, .. } => {
                                other.push(format!("`{}`", name.text))
                            }
                            umcf_foam_dict::Item::Value(_) => other.push("a value without a key".into()),
                        }
                    }
                }
                // Not a dictionary: a macro or directive standing for one is lost too.
                None => {
                    if let Some(n) = e.value.iter().map(Node::compact).find(|t| t.contains(['$', '#'])) {
                        other.push(format!("`{n}`"));
                    }
                }
            }
            if !other.is_empty() {
                let last = other.pop().unwrap_or_default();
                let what = if other.is_empty() { last } else { format!("{} and {last}", other.join(", ")) };
                return Err(refuse(format!(
                    "zone {} of region {region} holds {what}, which the edit would lose: mend it in {PATH} by hand",
                    zone.name
                )));
            }
        }
        // A new one past the most a region describes: refused (the description wouldn't read).
        let count = doc.get(&["regions", region, "zones"]).and_then(|e| e.dict()).map_or(0, |z| z.entries().count());
        if !there && count >= crate::topo_set::MAX_ZONES {
            return Err(refuse(format!(
                "region {region} describes {count} zones, the most it may: take one out first (workflow.zone with remove)"
            )));
        }
        self.set_inline(PATH, &["regions", region, "zones", &zone.name], &zone.body())?;
        Ok(EditReport { added: !there, ..EditReport::default() })
    }

    /// Takes the cell zone `zone` out of `region` of the description. A region split from it
    /// by that zone is listed (its split then takes out a zone nothing makes).
    pub fn undescribe_zone(&mut self, region: &str, zone: &str) -> Result<EditReport> {
        name("region", region)?;
        name("zone", zone)?;
        let doc = self.editable()?;
        if !once(doc, &["regions", region, "zones", zone])? {
            return Err(refuse(format!("region {region} has no zone {zone} in {PATH}")));
        }
        self.remove(PATH, &["regions", region, "zones", zone])?;
        // An empty `zones { }` goes with its last zone.
        if self
            .editable()?
            .get(&["regions", region, "zones"])
            .and_then(|e| e.dict())
            .is_some_and(|d| d.items.is_empty())
        {
            self.remove(PATH, &["regions", region, "zones"])?;
        }
        let mut dangling = Vec::new();
        if let Some((d, _)) = self.description() {
            for r in &d.regions {
                if let Some(MeshBuild::Split(sp)) = &r.mesh
                    && sp.of == region
                    && sp.zone.as_deref() == Some(zone)
                {
                    dangling.push(format!("{}/mesh (split by zone {zone})", r.name));
                }
            }
        }
        Ok(EditReport { dangling, ..EditReport::default() })
    }

    /// Gives `region` of the description the grid of blocks `grid` (its `blocks` entry). Each key
    /// of the entry is set on its own, and only when it changes, so the comments and layout of
    /// the others stay; a key the grid leaves out (no missing blocks, say) is taken out. The
    /// grid isn't checked here ([`crate::blocks::BlockGrid::problems`]), only its names.
    pub fn describe_blocks(&mut self, region: &str, grid: &crate::blocks::BlockGrid) -> Result<EditReport> {
        name("region", region)?;
        for n in grid.patch_names() {
            name("patch", n)?;
        }
        let doc = self.editable()?;
        if !once(doc, &["regions", region])? {
            return Err(refuse(format!("region {region} is not in {PATH}: describe it first")));
        }
        // A blocks entry that doesn't read: what isn't read would be taken for absent, and lost.
        self.blocks_read(region)?;
        let base = ["regions", region, "blocks"];
        let there = once(doc, &base)?;
        let mut current = None;
        if there {
            if doc.get(&base).is_some_and(|e| e.dict().is_none()) {
                return Err(refuse(format!(
                    "{PATH}: `regions/{region}/blocks` is not a dictionary: mend it by hand first"
                )));
            }
            for (k, _) in grid.parts() {
                once(doc, &[&base[..], &[k]].concat())?;
            }
            unended(doc, &base)?;
            current = self.description().and_then(|(d, _)| d.region(region).and_then(|r| r.blocks.clone()));
        }
        let old: Vec<(&str, Option<String>)> = current.as_ref().map(|g| g.parts()).unwrap_or_default();
        for (k, v) in grid.parts() {
            // As it is: left alone, its comments with it.
            if current.is_some() && old.iter().any(|(ok, ov)| *ok == k && *ov == v) {
                continue;
            }
            let path = [&base[..], &[k]].concat();
            match v {
                Some(v) => self.set_inline(PATH, &path, &v)?,
                None => {
                    self.remove(PATH, &path)?;
                }
            }
        }
        Ok(EditReport { added: !there, ..EditReport::default() })
    }

    /// Refused, naming the first read problem, while `region`'s `blocks` entry in the description
    /// doesn't read whole: an edit from what was read would lose what wasn't.
    pub fn blocks_read(&self, region: &str) -> Result<()> {
        let here = format!("regions/{region}/blocks");
        let Some((_, problems)) = self.description() else { return Ok(()) };
        match problems.iter().find(|p| p.at == here || p.at.starts_with(&format!("{here}/"))) {
            Some(p) => Err(refuse(format!(
                "the blocks of region {region} in {PATH} don't read ({}: {}): mend them by hand first",
                p.at, p.message
            ))),
            None => Ok(()),
        }
    }

    /// Takes the `blocks` entry out of `region` of the description (its `blockMeshDict` stays
    /// as it is, the case's own again).
    pub fn undescribe_blocks(&mut self, region: &str) -> Result<EditReport> {
        name("region", region)?;
        let doc = self.editable()?;
        if !once(doc, &["regions", region, "blocks"])? {
            return Err(refuse(format!("region {region} has no blocks in {PATH}")));
        }
        self.remove(PATH, &["regions", region, "blocks"])?;
        Ok(EditReport::default())
    }

    /// Sets `region`'s `box` entry of the description to `b`, key by key: those that don't
    /// change are left as they are, their comments with them.
    pub fn describe_box(&mut self, region: &str, b: &crate::mesh_box::MeshBox) -> Result<EditReport> {
        name("region", region)?;
        let doc = self.editable()?;
        if !once(doc, &["regions", region])? {
            return Err(refuse(format!("region {region} is not in {PATH}: describe it first")));
        }
        self.box_read(region)?;
        let base = ["regions", region, "box"];
        let there = once(doc, &base)?;
        let mut current = None;
        if there {
            if doc.get(&base).is_some_and(|e| e.dict().is_none()) {
                return Err(refuse(format!(
                    "{PATH}: `regions/{region}/box` is not a dictionary: mend it by hand first"
                )));
            }
            for (k, _) in b.parts() {
                once(doc, &[&base[..], &[k]].concat())?;
            }
            unended(doc, &base)?;
            current = self.description().and_then(|(d, _)| d.region(region).and_then(|r| r.mesh_box.clone()));
        }
        let old: Vec<(&str, Option<String>)> = current.as_ref().map(|g| g.parts()).unwrap_or_default();
        for (k, v) in b.parts() {
            if current.is_some() && old.iter().any(|(ok, ov)| *ok == k && *ov == v) {
                continue;
            }
            let path = [&base[..], &[k]].concat();
            match v {
                Some(v) => self.set_inline(PATH, &path, &v)?,
                None => {
                    self.remove(PATH, &path)?;
                }
            }
        }
        Ok(EditReport { added: !there, ..EditReport::default() })
    }

    /// Gives `region`, which has no `mesh` entry, `mesh blocks;`: meshed by blockMesh from its
    /// own dictionary. Refused when it has one (read or not).
    pub fn describe_block_mesh(&mut self, region: &str) -> Result<EditReport> {
        name("region", region)?;
        let doc = self.editable()?;
        if !once(doc, &["regions", region])? {
            return Err(refuse(format!("region {region} is not in {PATH}: describe it first")));
        }
        if doc.get(&["regions", region, "mesh"]).is_some() {
            return Err(refuse(format!("region {region} has a mesh entry in {PATH} already")));
        }
        self.set_inline(PATH, &["regions", region, "mesh"], "blocks")?;
        Ok(EditReport { added: true, ..EditReport::default() })
    }

    /// Refused, naming the first read problem, while `region`'s `box` entry in the description
    /// doesn't read whole.
    pub fn box_read(&self, region: &str) -> Result<()> {
        let here = format!("regions/{region}/box");
        let Some((_, problems)) = self.description() else { return Ok(()) };
        match problems.iter().find(|p| p.at == here || p.at.starts_with(&format!("{here}/"))) {
            Some(p) => Err(refuse(format!(
                "the box of region {region} in {PATH} doesn't read ({}: {}): mend it by hand first",
                p.at, p.message
            ))),
            None => Ok(()),
        }
    }

    /// Takes the `box` entry out of `region` of the description (its blocks stay); whether
    /// there was one.
    pub fn undescribe_box(&mut self, region: &str) -> Result<bool> {
        name("region", region)?;
        let doc = self.editable()?;
        if !once(doc, &["regions", region, "box"])? {
            return Ok(false);
        }
        self.remove(PATH, &["regions", region, "box"])?;
        Ok(true)
    }

    /// Sets `region`'s `snappy` entry of the description to `sn`, key by key: those that don't
    /// change are left as they are, their comments with them.
    pub fn describe_snappy(&mut self, region: &str, sn: &crate::snappy::Snappy) -> Result<EditReport> {
        name("region", region)?;
        let doc = self.editable()?;
        if !once(doc, &["regions", region])? {
            return Err(refuse(format!("region {region} is not in {PATH}: describe it first")));
        }
        self.snappy_read(region)?;
        let base = ["regions", region, "snappy"];
        let there = once(doc, &base)?;
        let mut current = None;
        if there {
            if doc.get(&base).is_some_and(|e| e.dict().is_none()) {
                return Err(refuse(format!(
                    "{PATH}: `regions/{region}/snappy` is not a dictionary: mend it by hand first"
                )));
            }
            for (k, _) in sn.parts() {
                once(doc, &[&base[..], &[k]].concat())?;
            }
            unended(doc, &base)?;
            current = self.description().and_then(|(d, _)| d.region(region).and_then(|r| r.snappy.clone()));
        }
        let old: Vec<(&str, Option<String>)> = current.as_ref().map(|g| g.parts()).unwrap_or_default();
        for (k, v) in sn.parts() {
            if current.is_some() && old.iter().any(|(ok, ov)| *ok == k && *ov == v) {
                continue;
            }
            let path = [&base[..], &[k]].concat();
            // Surfaces and boxes that are there already: each changed alone, the others (their
            // comments and layout with them) left as they are.
            let had_items = current.as_ref().map(|c| c.items(k)).unwrap_or_default();
            // (also an empty one: a comment by hand inside it stays.)
            let in_place = matches!(k, "surfaces" | "boxes")
                && v.is_some()
                && current.is_some()
                && self.editable()?.get(&path).is_some_and(|e| e.dict().is_some());
            if in_place {
                let now = sn.items(k);
                for (n, _) in &now {
                    once(self.editable()?, &[&path[..], &[n.as_str()]].concat())?;
                }
                for (n, t) in &now {
                    if had_items.iter().any(|(hn, ht)| hn == n && ht == t) {
                        continue;
                    }
                    self.set_inline(PATH, &[&path[..], &[n.as_str()]].concat(), t)?;
                }
                for (n, _) in had_items.iter().filter(|(hn, _)| !now.iter().any(|(nn, _)| nn == hn)) {
                    self.remove(PATH, &[&path[..], &[n.as_str()]].concat())?;
                }
                continue;
            }
            match v {
                Some(v) => self.set_inline(PATH, &path, &v)?,
                None => {
                    self.remove(PATH, &path)?;
                }
            }
        }
        Ok(EditReport { added: !there, ..EditReport::default() })
    }

    /// Refused, naming the first read problem, while `region`'s `snappy` entry in the
    /// description doesn't read whole.
    pub fn snappy_read(&self, region: &str) -> Result<()> {
        let here = format!("regions/{region}/snappy");
        let Some((_, problems)) = self.description() else { return Ok(()) };
        match problems.iter().find(|p| p.at == here || p.at.starts_with(&format!("{here}/"))) {
            Some(p) => Err(refuse(format!(
                "the snappy entry of region {region} in {PATH} doesn't read ({}: {}): mend it by hand first",
                p.at, p.message
            ))),
            None => Ok(()),
        }
    }

    /// Takes the `snappy` entry out of `region` of the description (its `snappyHexMeshDict`
    /// stays as it is, the case's own again); whether there was one.
    pub fn undescribe_snappy(&mut self, region: &str) -> Result<bool> {
        name("region", region)?;
        let doc = self.editable()?;
        if !once(doc, &["regions", region, "snappy"])? {
            return Ok(false);
        }
        self.remove(PATH, &["regions", region, "snappy"])?;
        Ok(true)
    }

    /// Sets `region`'s `mesh` entry to the steps `steps` (built in `constant/polyMesh`), in
    /// place of the mesh it had: what `mesh.snappy` gives a region meshed by blocks alone, or
    /// without a mesh. Refused for a mesh entry that is there more than once.
    pub fn describe_root_mesh(&mut self, region: &str, steps: &[crate::workflow::RootStep]) -> Result<EditReport> {
        name("region", region)?;
        let doc = self.editable()?;
        if !once(doc, &["regions", region])? {
            return Err(refuse(format!("region {region} is not in {PATH}: describe it first")));
        }
        once(doc, &["regions", region, "mesh"])?;
        let added = doc.get(&["regions", region, "mesh"]).is_none();
        let value = format!("( {} )", crate::description::root_steps(steps));
        self.set_inline(PATH, &["regions", region, "mesh"], &value)?;
        Ok(EditReport { added, ..EditReport::default() })
    }

    /// Sets the description's `features` (whether `surfaceFeatures` runs first) to `on`: what
    /// `mesh.snappy` turns on for a surface that asks for feature edges.
    pub fn describe_features(&mut self, on: bool) -> Result<EditReport> {
        let doc = self.editable()?;
        once(doc, &["features"])?;
        let added = doc.get(&["features"]).is_none();
        self.set_inline(PATH, &["features"], if on { "yes" } else { "no" })?;
        Ok(EditReport { added, ..EditReport::default() })
    }

    /// Gives `region` the mesh `sp`: split from another region's mesh by a cell zone
    /// (`mesh { from split; of …; zone …; }`), in place of the mesh it had. Refused while the
    /// region has blocks or a box (they would be left to no mesh): take them out first. What
    /// the split names isn't checked against the case here (the case check does it).
    pub fn describe_split(&mut self, region: &str, sp: &crate::workflow::Split) -> Result<EditReport> {
        name("region", region)?;
        name("region split from", &sp.of)?;
        let zone = sp.zone.as_deref().ok_or_else(|| refuse("the split needs its cell zone".into()))?;
        name("cell zone", zone)?;
        if sp.of == region {
            return Err(refuse(format!("region {region} can't be split from its own mesh")));
        }
        if crate::workflow::part_name(zone) {
            return Err(refuse(format!(
                "the cell zone can't be named {zone}: splitMeshRegions names the parts outside it so (region and a number)"
            )));
        }
        let path_ok = !sp.dict.starts_with('/')
            && sp.dict.contains('/')
            && !sp.dict.split('/').any(|c| c == ".." || c == "." || c.is_empty())
            && sp.dict.split('/').all(plain_name);
        if !path_ok {
            return Err(refuse(format!(
                "dict `{}` is not a path in the case's directories of plain names (system/<region>/topoSetDict)",
                sp.dict
            )));
        }
        let doc = self.editable()?;
        if !once(doc, &["regions", region])? {
            return Err(refuse(format!("region {region} is not in {PATH}: describe it first")));
        }
        once(doc, &["regions", region, "mesh"])?;
        for (key, what) in [("blocks", "blocks"), ("box", "a box"), ("snappy", "a snappy entry")] {
            if once(doc, &["regions", region, key])? {
                return Err(refuse(format!(
                    "region {region} has {what} in {PATH}, which a split mesh doesn't read: take them out first (mesh.block or mesh.snappy remove: true)"
                )));
            }
        }
        let added = doc.get(&["regions", region, "mesh"]).is_none();
        let mut value = format!("{{ from split; of {}; zone {};", sp.of, zone);
        if sp.dict != crate::workflow::Split::default_dict(&sp.of) {
            value.push_str(&format!(" dict \"{}\";", sp.dict));
        }
        value.push_str(" }");
        self.set_inline(PATH, &["regions", region, "mesh"], &value)?;
        Ok(EditReport { added, ..EditReport::default() })
    }

    /// Takes `region`'s split mesh out of the description (it is then built by no step).
    /// Refused when its mesh is not a split.
    pub fn undescribe_split(&mut self, region: &str) -> Result<EditReport> {
        name("region", region)?;
        let doc = self.editable()?;
        if !once(doc, &["regions", region, "mesh"])? {
            return Err(refuse(format!("region {region} has no mesh in {PATH}")));
        }
        let split = doc
            .get(&["regions", region, "mesh"])
            .and_then(|e| e.dict())
            .and_then(|d| d.get("from"))
            .and_then(|e| e.words())
            .is_some_and(|w| w.len() == 1 && w.first().is_some_and(|x| unquote(x) == "split"));
        if !split {
            return Err(refuse(format!("the mesh of region {region} in {PATH} is not split from another region")));
        }
        self.remove(PATH, &["regions", region, "mesh"])?;
        Ok(EditReport::default())
    }

    /// Gives the description's entry at `path` the key `to`; an error when it isn't there.
    fn rename_described(&mut self, path: &[&str], to: &str) -> Result<()> {
        let doc = self.dict_mut(PATH)?;
        let renamed = doc.rename(path, to).map_err(|source| Error::Dict { path: PATH.to_string(), source })?;
        if !renamed {
            return Err(Error::Dict {
                path: PATH.to_string(),
                source: umcf_foam_dict::Error::NotFound(path.join("/")),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "description_edit_tests.rs"]
mod tests;
