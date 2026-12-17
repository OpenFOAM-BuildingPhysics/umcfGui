//! A region's field files against its described patches (gaps row 4, part 5): the patches a
//! field has no entry for, and what each gets. That is the entry of another patch with the same
//! role in the same file, copied, so the case's own values and choices carry over. When the file
//! has no patch of that role, it is the role's entry ([`template`]). A patch gets none when
//! neither is there, or when the entries of its role read data by the patch's own name
//! (`timeVaryingMappedFixedValue`, the mesoscale models' boundary data). Such a patch is named
//! for the user to give.
//!
//! [`Case::fill_fields`](crate::Case::fill_fields) edits the files with it, keeping every byte it
//! doesn't add.

use std::collections::HashSet;

use crate::RegionKind;
use crate::description::{RegionDesc, Role};

/// One entry of a field's `boundaryField`, as [`missing`] needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// The key without quotes: a patch name, a group, or a pattern.
    pub name: String,
    /// The key was quoted: OpenFOAM matches it as a regular expression when it holds one's
    /// characters, and so may give other patches their entry (taken so here whatever it holds).
    pub pattern: bool,
    /// What the entry would be copied as: `None` when it can't be (not a dictionary, or data
    /// lists of one value per face).
    pub copy: Option<Copy>,
}

/// What an entry holds that decides whether it may be copied to another patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    /// Its `type` without quotes, when it has one of its own.
    pub kind: Option<String>,
    /// Its text, without the key.
    pub text: String,
}

/// A field file as [`missing`] reads it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct File {
    /// Its `boundaryField` entries in file order.
    pub keys: Vec<Key>,
    /// It takes entries from elsewhere too (`#include`, `$macro`).
    pub indirect: bool,
    /// Its `internalField` isn't uniform (a value per cell): `$internalField` can't be a patch's
    /// value.
    pub nonuniform: bool,
}

/// A patch as the mesh has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meshed {
    /// Its type (`patch`, `wall`, `symmetryPlane`, `mappedWall`, …).
    pub kind: String,
    /// The groups it is in, with the one OpenFOAM gives its type ([`crate::patch_groups`]).
    pub groups: Vec<String>,
}

/// What a patch without an entry gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The entry of this patch of the same role (and the same kind of patch), copied.
    Patch(String),
    /// Its role's entry ([`template`]).
    Role,
    /// `{ type <its type>; }`: a constraint type's own condition (`symmetryPlane`, `wedge`, …).
    Constraint(String),
    /// None: named, for the user to give. The reason says why.
    None(Why),
}

/// Why a patch gets no entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// It has no role.
    NoRole,
    /// Its role has no entry for this field ([`template`]), and no patch of its role has one
    /// that can be copied.
    NoTemplate,
    /// The patches of its role have entries that can't be copied: they read data by their own
    /// name (`timeVaryingMappedFixedValue`), hold data lists, or aren't dictionaries.
    OwnData,
    /// Its role's entry takes `$internalField` as its value, and the field's isn't uniform.
    Nonuniform,
    /// Its type (this one) pairs its faces with others' (`cyclic`, `processor`, …).
    Paired(String),
    /// Its name isn't a plain word: it would have to be written quoted, which OpenFOAM reads as a
    /// pattern.
    NotPlain,
    /// The entry it would get (of this type) is a coupled condition, which needs a mapped patch,
    /// and the patch isn't one nor has a partner the workflow maps it to.
    NeedsMapped(String),
    /// The entry it would get (of this type) is a wall function's, and the patch isn't a wall.
    NotWall(String),
}

/// A field file's patches without an entry.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Missing {
    /// Each patch without an entry, in the description's order, and what it gets.
    pub add: Vec<(String, Source)>,
    /// Patches without an entry of their own or of a group they are in, in a file whose entries
    /// by pattern, `#include` or `$macro` may give them one: left, named.
    pub maybe: Vec<String>,
}

/// The described patches of region `r` that a field (`field`, its file's name) has no entry for,
/// and what each gets. `mesh` gives a patch as the mesh has it, `None` for one not meshed yet:
/// its type is then its description's (`type`), else its role's
/// ([`crate::create_patch::role_type`]), and a wall's is in the group `wall`. A patch that takes
/// no entry (`empty`, which OpenFOAM gives one itself) is passed over.
pub fn missing(field: &str, r: &RegionDesc, file: &File, mesh: &dyn Fn(&str) -> Option<Meshed>) -> Missing {
    use std::collections::HashMap;
    let keys = &file.keys;
    let own: HashSet<&str> = keys.iter().filter(|k| !k.pattern).map(|k| k.name.as_str()).collect();
    // The last entry of each name (the one OpenFOAM reads).
    let mut last: HashMap<&str, &Key> = HashMap::new();
    // Names given more than once: OpenFOAM merges their entries, which a copy of the last alone
    // would miss (its `type` may be in an earlier one).
    let mut twice: HashSet<&str> = HashSet::new();
    for k in keys.iter().filter(|k| !k.pattern) {
        if last.insert(k.name.as_str(), k).is_some() {
            twice.insert(k.name.as_str());
        }
    }
    let elsewhere = file.indirect || keys.iter().any(|k| k.pattern);
    // Each patch's type and groups.
    let typed: Vec<Meshed> = r.patches.iter().map(|p| typed(r, p, mesh)).collect();
    // The patches with an entry of their own, by role, in the description's order.
    let mut by_role: Vec<(Role, Vec<(usize, &Key)>)> = Vec::new();
    for (i, p) in r.patches.iter().enumerate() {
        if let (Some(role), Some(k)) = (p.role, last.get(p.name.as_str())) {
            match by_role.iter_mut().find(|(x, _)| *x == role) {
                Some((_, v)) => v.push((i, *k)),
                None => by_role.push((role, vec![(i, *k)])),
            }
        }
    }
    let mut out = Missing::default();
    for (i, p) in r.patches.iter().enumerate() {
        let Some(Meshed { kind, groups }) = typed.get(i) else { continue };
        if own.contains(p.name.as_str()) || groups.iter().any(|g| own.contains(g.as_str())) || kind == "empty" {
            continue;
        }
        if elsewhere {
            out.maybe.push(p.name.clone());
            continue;
        }
        let source = if !crate::description_edit::plain_name(&p.name) {
            Source::None(Why::NotPlain)
        } else if crate::is_constraint_type(kind) {
            Source::Constraint(kind.clone())
        } else if crate::COUPLED.contains(&kind.as_str()) {
            Source::None(Why::Paired(kind.clone()))
        } else if let Some(role) = p.role {
            // The other patches of its role, of its kind of patch, with an entry of their own.
            let class = crate::condition_kind(kind);
            let siblings: Vec<(&str, Option<&Copy>)> = by_role
                .iter()
                .filter(|(x, _)| *x == role)
                .flat_map(|(_, v)| v)
                .filter(|(j, _)| *j != i && typed.get(*j).is_some_and(|t| crate::condition_kind(&t.kind) == class))
                .filter_map(|(j, k)| {
                    r.patches
                        .get(*j)
                        .map(|q| (q.name.as_str(), k.copy.as_ref().filter(|_| !twice.contains(q.name.as_str()))))
                })
                .collect();
            let plain = matches!(class, "wall" | "patch");
            // A coupled condition only on a patch that is mapped, or that its partner makes so
            // (when the region's steps run changeDictionary); a wall function only on a wall.
            let mapped = is_mapped(kind) || (p.partner.is_some() && crate::coupling::runs(r));
            let fits = |t: &str| {
                if needs_mapped(t) && !mapped {
                    Err(Why::NeedsMapped(t.to_string()))
                } else if t.contains("WallFunction") && class != "wall" {
                    Err(Why::NotWall(t.to_string()))
                } else {
                    Ok(())
                }
            };
            // The first copyable sibling whose entry fits it; else why the first doesn't.
            let mut misfit = None;
            let found = siblings
                .iter()
                .filter_map(|(name, c)| c.filter(|c| copyable(c, name)).map(|c| (name, c)))
                .find(|(_, c)| match fits(c.kind.as_deref().unwrap_or("")) {
                    // An entry taking the internalField, which isn't uniform here: its values
                    // are the cells', not the patch's faces'.
                    Ok(()) if file.nonuniform && uncommented(&c.text).contains("internalField") => {
                        misfit.get_or_insert(Why::Nonuniform);
                        false
                    }
                    Ok(()) => true,
                    Err(w) => {
                        misfit.get_or_insert(w);
                        false
                    }
                });
            match (found, misfit) {
                (Some((name, _)), _) => Source::Patch((*name).to_string()),
                (None, Some(w)) => Source::None(w),
                (None, None) if !siblings.is_empty() => Source::None(Why::OwnData),
                (None, None) => match template(r.kind, field, role) {
                    Some(t) if plain && file.nonuniform && t.contains("$internalField") => {
                        Source::None(Why::Nonuniform)
                    }
                    Some(t) if plain => match fits(template_type(t)) {
                        Ok(()) => Source::Role,
                        Err(w) => Source::None(w),
                    },
                    _ => Source::None(Why::NoTemplate),
                },
            }
        } else {
            Source::None(Why::NoRole)
        };
        out.add.push((p.name.clone(), source));
    }
    out
}

/// Patch `p` of region `r` as the mesh has it, else as it will be: its description's `type`,
/// else its role's ([`crate::create_patch::role_type`]), in the group OpenFOAM gives that type
/// (`wall` for a wall's, its own for a constraint type's).
pub fn typed(r: &RegionDesc, p: &crate::description::PatchDesc, mesh: &dyn Fn(&str) -> Option<Meshed>) -> Meshed {
    if let Some(m) = mesh(&p.name) {
        return m;
    }
    let kind = p
        .kind
        .clone()
        .unwrap_or_else(|| p.role.map_or("patch", |role| crate::create_patch::role_type(r.kind, role)).to_string());
    let mut groups = Vec::new();
    if crate::is_wall_type(&kind) {
        groups.push("wall".to_string());
    }
    if crate::is_constraint_type(&kind) {
        groups.push(kind.clone());
    }
    Meshed { kind, groups }
}

/// Whether a condition of type `t` needs a mapped patch: urbanMicroclimateFoam's coupled
/// conditions (all `CFDHAM…` but `…TransferCoeffInterior`), as the `bc.patch-type` check has it.
fn needs_mapped(t: &str) -> bool {
    (t.starts_with("compressible::CFDHAM") && !t.ends_with("TransferCoeffInterior"))
        // OpenFOAM-8's and -12's coupled temperatures stop on a patch that isn't mapped.
        || [
            "compressible::turbulentTemperatureCoupledBaffleMixed",
            "compressible::turbulentTemperatureRadCoupledMixed",
            "coupledTemperature",
        ]
        .contains(&t)
        // The mapped conditions that read the faces a mapped patch maps theirs to (a recycling
        // inlet's, say) and stop on any other: not those that may carry a map of their own
        // (`mappedField`, `mappedValue`) or read a `mappedInternal` patch's cells
        // (`mappedInternalValue`, the vegetation's `mappedLeafTemperature`).
        || [
            "mapped",
            "mappedFixedInternalValue",
            "mappedFlowRate",
            "mappedFlowRateVelocity",
            "mappedVelocityFlux",
            "movingMappedWallVelocity",
        ]
        .contains(&t)
}

/// Whether a patch type maps its faces to another region's as the coupled conditions need: the
/// `bc.patch-type` check's list for either version (not `mappedInternal`).
fn is_mapped(kind: &str) -> bool {
    [
        "mapped",
        "mappedPatch",
        "mappedWall",
        "mappedExtrudedWall",
        "nonConformalMappedWall",
        "mappedWallVariableThickness",
    ]
    .contains(&kind)
}

/// `text` without its comments (`// …` to the end of the line, `/* … */`), strings and verbatim
/// blocks (`#{ … #}`) kept as they are.
fn uncommented(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '"' {
            // A string to its closing quote (a `\"` in it not closing it), or to the end.
            let mut end = rest.len();
            let mut escaped = false;
            for (i, ch) in rest.char_indices().skip(1) {
                match ch {
                    '\\' if !escaped => escaped = true,
                    '"' if !escaped => {
                        end = i + 1;
                        break;
                    }
                    _ => escaped = false,
                }
            }
            out.push_str(rest.get(..end).unwrap_or(rest));
            rest = rest.get(end..).unwrap_or("");
        } else if let Some(after) = rest.strip_prefix("//") {
            rest = after.find('\n').and_then(|i| after.get(i..)).unwrap_or("");
        } else if let Some(after) = rest.strip_prefix("/*") {
            rest = after.find("*/").and_then(|i| after.get(i + 2..)).unwrap_or("");
            out.push(' ');
        } else if rest.starts_with("#{") {
            // A verbatim block keeps its text, comment markers and quotes included.
            let end = rest.get(2..).and_then(|s| s.find("#}")).map_or(rest.len(), |i| i + 4);
            out.push_str(rest.get(..end).unwrap_or(rest));
            rest = rest.get(end..).unwrap_or("");
        } else {
            out.push(c);
            rest = rest.get(c.len_utf8()..).unwrap_or("");
        }
    }
    out
}

/// The `type` of a [`template`].
fn template_type(t: &str) -> &str {
    t.split("type ").nth(1).and_then(|x| x.split(';').next()).unwrap_or("")
}

/// Whether patch `name`'s entry is right for another patch too: not one that reads data by the
/// patch's name (`timeVaryingMapped…`: `constant/boundaryData/<patch>` unless `dataDir` says
/// otherwise) or names the patch in its text (a file of its own).
fn copyable(c: &Copy, name: &str) -> bool {
    if c.kind.as_deref().is_some_and(|k| k.starts_with("timeVaryingMapped")) {
        return false;
    }
    // The patch's name as a word of its own (a path's part, a word, between dots), not inside
    // another: `west.side` in `west.side.dat`, not `west` in `westerly`.
    // Each start of a part (the word's, or after a dot) where the name runs to the word's end or
    // a dot: no allocation, however long the word.
    !c.text.split(|ch: char| !(ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | ':'))).any(|w| {
        std::iter::once(0)
            .chain(w.match_indices('.').map(|(i, _)| i + 1))
            .any(|i| w[i..].strip_prefix(name).is_some_and(|rest| rest.is_empty() || rest.starts_with('.')))
    })
}

/// The entry a patch of `role` gets in `field` of a region of `kind` when the file has no patch
/// of that role: the street canyons' and 3×3 cases' own, `$internalField` for their values.
/// `None` where it can't be told without the case (an inlet's profile, the radiation's
/// emissivity and albedo, a solid's room side, the vegetation region's mapped fields).
pub fn template(kind: RegionKind, field: &str, role: Role) -> Option<&'static str> {
    const SLIP: &str = "{ type slip; }";
    const ZERO: &str = "{ type zeroGradient; }";
    match kind {
        RegionKind::Fluid => {
            let known = ["U", "p", "p_rgh", "T", "w", "k", "epsilon", "nut", "alphat", "gcr"];
            if !known.contains(&field) {
                return None;
            }
            // p is computed from p_rgh: calculated on every patch.
            if field == "p"
                && matches!(role, Role::Inlet | Role::Side | Role::Top | Role::Outlet | Role::Ground | Role::Coupled)
            {
                return Some("{ type calculated; value $internalField; }");
            }
            match role {
                Role::Side | Role::Top => Some(SLIP),
                Role::Outlet => Some(match field {
                    "U" => "{ type inletOutlet; inletValue uniform (0 0 0); value $internalField; }",
                    "T" | "w" => "{ type inletOutlet; inletValue $internalField; value $internalField; }",
                    "p_rgh" | "gcr" => "{ type fixedValue; value $internalField; }",
                    "k" | "epsilon" => ZERO,
                    _ => "{ type calculated; value $internalField; }",
                }),
                Role::Ground | Role::Coupled => Some(match (field, role) {
                    ("U", _) => "{ type fixedValue; value uniform (0 0 0); }",
                    ("k", _) => "{ type kqRWallFunction; value $internalField; }",
                    ("epsilon", _) => "{ type epsilonWallFunction; value $internalField; }",
                    ("nut", _) => "{ type nutkWallFunction; value $internalField; }",
                    ("alphat", _) => "{ type compressible::alphatWallFunction; Prt 0.85; value $internalField; }",
                    ("p_rgh", _) => "{ type fixedFluxPressure; value $internalField; }",
                    ("gcr", _) => "{ type fixedValue; value $internalField; }",
                    ("T", Role::Coupled) => {
                        "{ type compressible::CFDHAMfluidTemperatureCoupledMixed; value $internalField; }"
                    }
                    ("w", Role::Coupled) => {
                        "{ type compressible::CFDHAMfluidMoistureCoupledImpermeable; value $internalField; }"
                    }
                    _ => ZERO,
                }),
                _ => None,
            }
        }
        RegionKind::Solid => {
            if !["Ts", "pc", "ws"].contains(&field) {
                return None;
            }
            match (role, field) {
                (Role::Side | Role::Top | Role::Bottom, _) | (Role::Interior, "pc" | "ws") | (Role::Coupled, "ws") => {
                    Some(ZERO)
                }
                (Role::Coupled, "Ts") => Some(
                    "{ type compressible::CFDHAMsolidTemperatureCoupledMixed; qrNbr qr; qsNbr qs; value $internalField; }",
                ),
                (Role::Coupled, "pc") => {
                    Some("{ type compressible::CFDHAMsolidMoistureCoupledImpermeable; value $internalField; }")
                }
                _ => None,
            }
        }
        RegionKind::Vegetation | RegionKind::Single => None,
    }
}

/// A field file as [`missing`] reads it; `None` for a file without `boundaryField` (not a field:
/// a table). A `boundaryField` that isn't a dictionary of its own, or that a file with an
/// `internalField` takes from an `#include` or `$macro`, takes its entries from elsewhere.
pub fn keys(doc: &umcf_foam_dict::Document) -> Option<File> {
    use umcf_foam_dict::Item;
    let text = |e: &str| doc.root.get(e).and_then(umcf_foam_dict::Entry::value_text).map(|v| v.trim().to_string());
    let internal = text("internalField");
    // A `$macro` is taken as what it names at the top level; one this can't follow, as not
    // uniform (the safe side: `$internalField` is then given to no patch).
    let resolved = match internal.as_deref().and_then(|v| v.strip_prefix('$')) {
        Some(name) => text(name.trim_start_matches('{').trim_end_matches('}')).filter(|v| !v.starts_with('$')),
        None => internal.clone(),
    };
    let nonuniform = match internal {
        // None here: one an `#include` or a `$macro` at the top may bring is taken as not uniform.
        None => doc.root.items.iter().any(|i| matches!(i, Item::Directive { .. } | Item::Macro { .. })),
        Some(_) => resolved.is_none_or(|v| v.starts_with("nonuniform") || v.contains(umcf_foam_field::PLACEHOLDER)),
    };
    let Some(entry) = doc.root.get("boundaryField") else {
        // A field's (its internalField here, or a header naming a field class) whose rest may
        // come from an include or a macro.
        let field_class = doc
            .root
            .get("FoamFile")
            .and_then(umcf_foam_dict::Entry::dict)
            .and_then(|h| h.get("class"))
            .and_then(umcf_foam_dict::Entry::value_text)
            .map(|c| umcf_foam_dict::unquote(c.trim()).to_string())
            .is_some_and(|c| c.ends_with("Field") && !c.starts_with("uniformDimensioned"));
        let from_elsewhere = (internal.is_some() || field_class)
            && doc.root.items.iter().any(|i| matches!(i, Item::Directive { .. } | Item::Macro { .. }));
        return from_elsewhere.then(|| File { keys: Vec::new(), indirect: true, nonuniform });
    };
    let Some(bf) = entry.dict() else { return Some(File { keys: Vec::new(), indirect: true, nonuniform }) };
    let indirect = bf.items.iter().any(|i| matches!(i, Item::Directive { .. } | Item::Macro { .. }));
    let keys = bf
        .entries()
        .filter(|e| !e.key().is_empty())
        .map(|e| Key {
            name: e.key().to_string(),
            pattern: e.key.text.starts_with('"'),
            // A dictionary of its own `type` (not one from a macro, `type $wallT;` either, which no
            // rule here could judge) and without data lists.
            copy: e.dict().filter(|b| !b.to_string().contains(umcf_foam_field::PLACEHOLDER)).and_then(|b| {
                let kind = b
                    .get("type")
                    .and_then(umcf_foam_dict::Entry::value_text)
                    .map(|t| umcf_foam_dict::unquote(t.trim()).to_string())
                    .filter(|t| !t.starts_with('$'))?;
                Some(Copy { kind: Some(kind), text: b.to_string() })
            }),
        })
        .collect();
    Some(File { keys, indirect, nonuniform })
}

/// What [`Why`] says, for a note.
pub fn why(w: &Why) -> String {
    match w {
        Why::NoRole => "it has no role (workflow.patch gives it one)".to_string(),
        Why::NoTemplate => {
            "its role has no entry umcfGui can give it in this field, and no other patch of its role has one".to_string()
        }
        Why::OwnData => "the other patches of its role have entries that can't be copied to it (data of their own: timeVaryingMappedFixedValue reads constant/boundaryData/<patch>, a file named after the patch, data lists; an entry given more than once, which OpenFOAM merges; or an entry that isn't a dictionary or has no type of its own): it needs its own".to_string(),
        Why::Nonuniform => {
            "its role's entry, or the other patches of its role's, takes the field's internalField, which isn't uniform here".to_string()
        }
        Why::Paired(kind) => format!("its type {kind} pairs its faces with others': it takes a condition of its own"),
        Why::NotPlain => "its name isn't a plain word (written quoted, OpenFOAM would read it as a pattern)".to_string(),
        Why::NeedsMapped(t) => format!(
            "its entry would be {t}, which needs a mapped patch, and it isn't one nor has a partner that makes it one (workflow.patch gives it one; the region's steps must run changeDictionary)"
        ),
        Why::NotWall(t) => format!("its entry would be {t}, a wall function, and it isn't a wall"),
    }
}

#[cfg(test)]
#[path = "field_entries_tests.rs"]
mod tests;
