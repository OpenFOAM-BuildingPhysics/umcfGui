//! Forms for the commands whose card used to take JSON: each command's fields (`Spec`), the
//! state of a card's form ([`FormState`]), the parameters built from it, and the drawing.
//!
//! A form fills the same parameters the JSON did: each field is one key, left out while it is
//! empty (the command's default). *Edit as JSON* shows those parameters as text, for what a form
//! doesn't cover; back on the form, the keys it has go into its fields and the rest are kept and
//! sent as they are. A refusal that names a parameter to pass (`pass "replace": true`) offers it
//! as a checkbox under the error.

use std::collections::{BTreeMap, BTreeSet};

use eframe::egui::{self, RichText, Ui, vec2};
use serde_json::{Map, Value, json};

/// What a field takes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    /// Text, with a hint shown while it is empty.
    Text(&'static str),
    /// A number (its unit or default as the hint).
    Number(&'static str),
    /// A whole number of 0 or more.
    Count(&'static str),
    /// A checkbox, off by default: sent as `true` when ticked.
    Flag,
    /// A checkbox, on by default: sent as `false` when unticked.
    FlagOn,
    /// One of these words; the first, when empty, is the command's default (left out).
    Choice(&'static [&'static str]),
    /// One STL surface of the case (`constant/triSurface`), by file name.
    Surface,
    /// Several STL surfaces of the case: a list (none ticked: left out).
    Surfaces,
    /// Several mesh regions of the case: a list (none ticked: left out).
    Regions,
    /// A file anywhere, its path typed or chosen in the system's dialog (*Browse…*), with
    /// these extensions offered.
    File(&'static [&'static str]),
    /// A region of the workflow description (`system/umcfWorkflow`).
    WorkflowRegion,
    /// Numbers, one per label (a box's six margins): a list, sent when every one is given.
    Numbers(&'static [&'static str]),
    /// Whole numbers, one per label (the cells along x, y and z): a list, as [`Kind::Numbers`].
    Counts(&'static [&'static str]),
    /// An axis of a grid of blocks, as a table: a row per station, with the cells and their
    /// grading to the next (`[station, [cells, grading], station, …]`). Sent only when changed
    /// from what the form was filled with.
    Axis,
    /// Blocks of a grid left out, `[[i, j, k], …]`: ticked on a layer of the grid the axes'
    /// fields (these keys) make, or listed. Sent only when changed.
    Missing(&'static [&'static str; 3]),
    /// A patch name for each of these sides (`{"west": "inlet", …}`): only those changed are
    /// sent, one emptied as `null` (taken away).
    Sides(&'static [&'static str]),
    /// A name typed, or picked from those the card offers ([`FormState::options`] under the
    /// field's key): a region, a patch, a material of the description.
    Pick(&'static str),
    /// A checkbox sent either way (`"on": true` or `false`), on to start with.
    Switch,
    /// Several names the card offers (the patches of a region): a list, none ticked left out.
    Names,
    /// One of these words, sent only when changed from what the form was filled with; emptied:
    /// `null` (taken away). A patch's role.
    Role(&'static [&'static str]),
    /// A name typed or picked (as [`Kind::Pick`]), sent as [`Kind::Role`] is: a material's model.
    Model,
    /// Names typed, apart by spaces (with the hint while empty), sent as a list only when changed
    /// from what the form was filled with; emptied: `null`. The patches a patch is made of.
    Words(&'static str),
    /// The region and patch a patch is coupled to (`{"region", "patch"}`), each typed or picked:
    /// sent only when changed, both emptied: `null`.
    Partner,
    /// A directory, its path typed or chosen in the system's folder dialog (*Browse…*).
    Folder,
    /// A new case's regions, a row each: name, kind and a solid's materials (`soil Soil;
    /// brick Hamstad5Brick`): `[{"name", "kind", "materials": [{"name", "model"}]}]`.
    RegionRows,
    /// A new region's materials, a row each: the cell zone's name and its model, picked from
    /// those the card offers: `[{"name", "model"}]`.
    MaterialRows,
    /// A material's coefficients, a row each, name and value, filled from the case: only those
    /// changed are sent (`{"rho": 1700}`), one taken away as `null`.
    Coefficients,
    /// Numbers by name, one per key (a blending layer's coefficients): those given, as an
    /// object.
    NumberMap(&'static [&'static str]),
    /// A snappy entry's surfaces, a row each ([`SURFACE_COLS`]), filled from the region's
    /// entry: sent as [`Kind::Coefficients`] is, by name: a row changed with the cells changed
    /// (one emptied as `null`), a row added with its cells given, a row taken away as `null`.
    SnappySurfaces,
    /// A snappy entry's refinement boxes, a row each ([`BOX_COLS`]), sent as
    /// [`Kind::SnappySurfaces`] (a box's cells all given).
    SnappyBoxes,
}

/// The columns of a [`Kind::SnappySurfaces`] row, by the key each sets (the name first).
pub(crate) const SURFACE_COLS: [&str; 7] = ["name", "file", "mode", "level", "distance", "layers", "features"];
/// The columns of a [`Kind::SnappyBoxes`] row.
pub(crate) const BOX_COLS: [&str; 4] = ["name", "min", "max", "level"];

/// A snappy table's columns.
fn snappy_cols(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::SnappySurfaces => &SURFACE_COLS,
        Kind::SnappyBoxes => &BOX_COLS,
        _ => &[],
    }
}

/// A number's text, a whole one without its `.0` (`2`, not `2.0`).
pub(crate) fn number_text(v: &Value) -> String {
    match v.as_f64() {
        Some(x) if v.is_f64() && x.fract() == 0.0 && x.abs() < 1e15 => format!("{x:.0}"),
        _ => as_text(v),
    }
}

/// A value with its numbers as `f64`, so that `2` and `2.0` compare the same.
fn by_value(v: Value) -> Value {
    match v {
        Value::Number(n) => n.as_f64().map_or(Value::Number(n), |x| json!(x)),
        Value::Array(a) => Value::Array(a.into_iter().map(by_value).collect()),
        other => other,
    }
}

/// Whether two texts of a snappy table's cell of column `key` in row `name` say the same, as OK
/// takes them (`2` and `2.0`, `1 3` and `1, 3`): an empty file is the default, `<name>.stl`, and
/// a surface's level of one number is both (`2` is `2 2`; a box's level is one number).
fn same_snappy(kind: Kind, key: &str, name: &str, a: &str, b: &str) -> bool {
    let as_file = |c: &str| if key == "file" && c.is_empty() { format!("{name}.stl") } else { c.to_string() };
    let (a, b) = (as_file(a), as_file(b));
    let pair = kind == Kind::SnappySurfaces && key == "level";
    let read =
        |t: &str| snappy_cell_json(key, t).map(|v| if pair && v.is_number() { json!([v, v]) } else { v }).map(by_value);
    a == b
        || match (read(&a), read(&b)) {
            (Ok(x), Ok(y)) if !a.is_empty() && !b.is_empty() => x == y,
            _ => false,
        }
}

/// A cell of a snappy table from its JSON (`key` its column); `None` for a value it can't hold.
fn snappy_cell_text(kind: Kind, key: &str, v: &Value) -> Option<String> {
    let whole = |x: &Value| x.as_u64().map(|n| n.to_string());
    // A table cell is trimmed: a padded one (`" c.stl "`) would be sent changed.
    let plain = |t: &str| (!t.contains([PARTS, ROWS]) && t.trim() == t).then(|| t.to_string());
    match (key, v) {
        ("level" | "distance" | "layers" | "features", Value::Null) => Some(String::new()),
        ("file" | "mode", Value::String(t)) => plain(t),
        ("file", Value::Null) => Some(String::new()),
        // A surface's level, the least and the most (a box's is one number).
        ("level", Value::Array(a)) if kind == Kind::SnappySurfaces && a.len() == 2 => {
            Some(format!("{} {}", whole(a.first()?)?, whole(a.get(1)?)?))
        }
        // A box's level.
        ("level", x) => whole(x),
        ("layers", x) if x.as_u64() == Some(0) => Some(String::new()),
        ("layers" | "features", x) => whole(x),
        ("distance", Value::Array(a)) => {
            let pairs: Option<Vec<String>> = a
                .iter()
                .map(|p| {
                    let p = p.as_array().filter(|p| p.len() == 2)?;
                    let d = p.first().filter(|d| d.is_number())?;
                    Some(format!("{} {}", number_text(d), whole(p.get(1)?)?))
                })
                .collect();
            pairs.map(|p| p.join("; "))
        }
        ("min" | "max", Value::Array(a)) if a.len() == 3 && a.iter().all(Value::is_number) => {
            Some(a.iter().map(number_text).collect::<Vec<_>>().join(" "))
        }
        _ => None,
    }
}

/// A box by its two corners.
pub(crate) type Corners = [[f64; 3]; 2];

/// The refinement boxes of a [`Kind::SnappyBoxes`] field's text, by name: each its corners,
/// or what keeps it from being read.
pub(crate) fn snappy_boxes(text: &str) -> Vec<(String, Result<Corners, String>)> {
    let corner = |t: &str, key: &str| -> Result<[f64; 3], String> {
        let v = snappy_cell_json(key, t)?;
        let n: Vec<f64> = v.as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
        match n.as_slice() {
            [x, y, z] if n.iter().all(|c| c.is_finite()) => Ok([*x, *y, *z]),
            _ => Err(format!("{key} `{t}` is three numbers, x y z")),
        }
    };
    table_rows(text, BOX_COLS.len())
        .into_iter()
        .map(|r| {
            let cell = |k: usize| r.get(k).map(String::as_str).unwrap_or("");
            let lo = corner(cell(1), "min");
            let hi = corner(cell(2), "max");
            (cell(0).to_string(), lo.and_then(|lo| hi.map(|hi| [lo, hi])))
        })
        .collect()
}

/// The inside point of a [`Kind::Numbers`] field's text, when its three parts are numbers.
pub(crate) fn point_of(text: &str) -> Option<[f64; 3]> {
    let p: Option<Vec<f64>> =
        parts(text, 3).iter().map(|t| t.trim().parse::<f64>().ok().filter(|x| x.is_finite())).collect();
    match p.as_deref() {
        Some([x, y, z]) if text.matches(PARTS).count() == 2 => Some([*x, *y, *z]),
        _ => None,
    }
}

/// The JSON of a snappy table's cell (`key` its column, `t` not empty); what it should be.
fn snappy_cell_json(key: &str, t: &str) -> Result<Value, String> {
    let words: Vec<&str> = t.split(|c: char| c == ',' || c.is_whitespace()).filter(|x| !x.is_empty()).collect();
    let whole = |w: &str| w.parse::<u32>().ok();
    // As the inside point's fields read them (`.5`, `5.`, `1e2`), finite.
    let number = |w: &str| {
        serde_json::from_str::<Value>(w)
            .ok()
            .filter(Value::is_number)
            .or_else(|| w.parse::<f64>().ok().filter(|x| x.is_finite()).map(|x| json!(x)))
    };
    match key {
        "file" | "mode" => Ok(json!(t)),
        "level" | "layers" | "features" if words.len() == 1 => words
            .first()
            .and_then(|w| whole(w))
            .map(|n| json!(n))
            .ok_or_else(|| format!("{key} `{t}` isn't a whole number")),
        // A surface's level: the least and the most.
        "level" if words.len() == 2 => {
            match (words.first().and_then(|w| whole(w)), words.get(1).and_then(|w| whole(w))) {
                (Some(a), Some(b)) => Ok(json!([a, b])),
                _ => Err(format!("level `{t}` is two whole numbers, the least and the most")),
            }
        }
        "distance" => {
            let mut out = Vec::new();
            for pair in t.split(';').map(str::trim).filter(|p| !p.is_empty()) {
                let w: Vec<&str> =
                    pair.split(|c: char| c == ',' || c.is_whitespace()).filter(|x| !x.is_empty()).collect();
                match w.as_slice() {
                    [d, l] => match (number(d), whole(l)) {
                        (Some(d), Some(l)) => out.push(json!([d, l])),
                        _ => return Err(format!("distance `{pair}` is a distance and a whole level")),
                    },
                    _ => return Err(format!("distance `{pair}` is a distance and a level (`2 4; 4 2`)")),
                }
            }
            Ok(Value::Array(out))
        }
        "min" | "max" => {
            let n: Option<Vec<Value>> = words.iter().map(|w| number(w)).collect();
            match n {
                Some(n) if n.len() == 3 => Ok(Value::Array(n)),
                _ => Err(format!("{key} `{t}` is three numbers, x y z")),
            }
        }
        "level" => Err(format!("level `{t}` is one or two whole numbers")),
        "layers" | "features" => Err(format!("{key} `{t}` is a whole number")),
        _ => Err(format!("{key} `{t}` isn't what it takes")),
    }
}

/// The parameters that name what a command acts on, kept with `remove: true`.
const NAMES_WHAT: [&str; 3] = ["region", "patch", "material"];

/// Where a [`Kind::Partner`] field's patches are offered, in [`FormState::options`] (its
/// regions under the field's key).
pub(crate) const PARTNER_PATCHES: &str = "partner/patch";

/// The rows of a [`Kind::Axis`] or [`Kind::Missing`] field's text.
const ROWS: char = '\n';

/// Whether a field is sent only when changed from what the form was filled with.
fn sent_when_changed(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Axis
            | Kind::Missing(_)
            | Kind::Sides(_)
            | Kind::Role(_)
            | Kind::Model
            | Kind::Words(_)
            | Kind::Partner
            | Kind::Coefficients
            | Kind::SnappySurfaces
            | Kind::SnappyBoxes
    )
}

/// Whether a JSON value is a number, or text that reads as one (the case's settings come as
/// their files' text).
fn numeric(v: &Value) -> bool {
    v.is_number() || v.as_str().is_some_and(|t| serde_json::from_str::<Value>(t.trim()).is_ok_and(|x| x.is_number()))
}

/// A cell's text: the separators taken out.
fn cell(t: &str) -> String {
    t.replace([PARTS, ROWS], "")
}

/// Whether a row of a table field's text is blank.
fn blank_row(r: &str) -> bool {
    r.chars().all(|c| c == PARTS || c.is_whitespace())
}

/// The number of rows of a table field's text (blank ones left out), counted without making them.
pub(crate) fn table_row_count(text: &str) -> usize {
    text.split(ROWS).filter(|r| !blank_row(r)).count()
}

/// The rows of a table field's text (blank ones left out), each its `n` cells.
pub(crate) fn table_rows(text: &str, n: usize) -> Vec<Vec<String>> {
    text.split(ROWS)
        .filter(|r| !blank_row(r))
        .map(|r| {
            let mut v: Vec<String> = r.split(PARTS).take(n).map(|c| c.trim().to_string()).collect();
            v.resize(n, String::new());
            v
        })
        .collect()
}

/// A material list's text (`soil Soil; brick Hamstad5Brick`) from its JSON; `None` for one it
/// can't hold.
fn materials_text(v: &Value) -> Option<String> {
    let items: Option<Vec<String>> = v
        .as_array()?
        .iter()
        .map(|m| {
            let m = m.as_object()?;
            let name = m.get("name")?.as_str()?;
            let model = m.get("model").map(|x| x.as_str().map(str::to_string)).unwrap_or(Some(String::new()))?;
            let ok = |t: &str| !t.contains([PARTS, ROWS, ';']) && !t.contains(char::is_whitespace);
            (m.keys().all(|k| k == "name" || k == "model") && ok(name) && ok(&model))
                .then(|| if model.is_empty() { name.to_string() } else { format!("{name} {model}") })
        })
        .collect();
    items.map(|v| v.join("; "))
}

/// The JSON of a material list's text: `[{"name", "model"}]`; an error naming what isn't
/// `name model`.
fn materials_json(label: &str, text: &str) -> Result<Value, String> {
    let mut out = Vec::new();
    for m in text.split(';').map(str::trim).filter(|m| !m.is_empty()) {
        let w: Vec<&str> = m.split_whitespace().collect();
        match w.as_slice() {
            [name, model] => out.push(json!({"name": name, "model": model})),
            _ => return Err(format!("{label}: `{m}` isn't a material `name model`")),
        }
    }
    Ok(Value::Array(out))
}

/// A grading as JSON: a number, or sections `a b c; a b c` as `[[a, b, c], …]`; blank: 1.
fn grading_json(text: &str) -> Option<Value> {
    let text = text.trim();
    if text.is_empty() {
        return Some(json!(1));
    }
    if !text.contains(|c: char| c == ';' || c == ',' || c.is_whitespace()) {
        return serde_json::from_str::<Value>(text).ok().filter(Value::is_number);
    }
    let mut sections = Vec::new();
    for s in text.split(';').filter(|s| !s.trim().is_empty()) {
        let three: Option<Vec<Value>> = s
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|x| !x.is_empty())
            .map(|x| serde_json::from_str::<Value>(x).ok().filter(Value::is_number))
            .collect();
        match three {
            Some(t) if t.len() == 3 => sections.push(Value::Array(t)),
            _ => return None,
        }
    }
    (!sections.is_empty()).then_some(Value::Array(sections))
}

/// A grading's text: a number, or sections `a b c; a b c`.
fn grading_text(v: &Value) -> Option<String> {
    match v {
        Value::Number(n) => Some(n.to_string()),
        Value::Array(sections) if !sections.is_empty() => {
            let parts: Option<Vec<String>> = sections
                .iter()
                .map(|s| {
                    let t = s.as_array().filter(|t| t.len() == 3 && t.iter().all(Value::is_number))?;
                    Some(t.iter().map(as_text).collect::<Vec<_>>().join(" "))
                })
                .collect();
            parts.map(|p| p.join("; "))
        }
        _ => None,
    }
}

/// A row of an axis' table: its station, and the cells and grading to the next.
fn axis_row(line: &str) -> [String; 3] {
    let mut p = line.split(PARTS).map(str::to_string);
    [p.next().unwrap_or_default(), p.next().unwrap_or_default(), p.next().unwrap_or_default()]
}

/// The text of a [`Kind::Axis`], [`Kind::Missing`] or [`Kind::Sides`] field from its JSON;
/// `None` for a value it can't hold. Sides: over `start`'s parts (their keys merge).
pub(crate) fn grid_text(kind: Kind, v: &Value, start: &str) -> Option<String> {
    match kind {
        Kind::Axis => {
            let items = v.as_array()?;
            if items.len() % 2 == 0 {
                return None;
            }
            let mut rows = Vec::with_capacity(items.len() / 2 + 1);
            for pair in items.chunks(2) {
                let station = pair.first().filter(|x| x.is_number()).map(as_text)?;
                match pair.get(1) {
                    Some(span) => {
                        let two = span.as_array().filter(|t| t.len() == 2)?;
                        let cells = two.first().and_then(Value::as_u64)?;
                        let grading = grading_text(two.get(1)?)?;
                        rows.push(format!("{station}{PARTS}{cells}{PARTS}{grading}"));
                    }
                    None => rows.push(station),
                }
            }
            Some(rows.join(&ROWS.to_string()))
        }
        Kind::Missing(_) => {
            let rows: Option<Vec<String>> = v
                .as_array()?
                .iter()
                .map(|b| {
                    let b = b.as_array().filter(|b| b.len() == 3)?;
                    let n: Option<Vec<String>> = b.iter().map(|x| x.as_u64().map(|x| x.to_string())).collect();
                    n.map(|n| n.join(" "))
                })
                .collect();
            rows.map(|r| r.join(&ROWS.to_string()))
        }
        Kind::Sides(names) => {
            let m = v.as_object()?;
            let mut p = parts(start, names.len());
            for (k, n) in m {
                let at = names.iter().position(|x| x == k)?;
                let slot = p.get_mut(at)?;
                match n {
                    Value::Null => slot.clear(),
                    Value::String(n) if !n.contains(PARTS) => *slot = n.clone(),
                    _ => return None,
                }
            }
            Some(p.join(&PARTS.to_string()))
        }
        Kind::Role(_) | Kind::Model => match v {
            Value::Null => Some(String::new()),
            Value::String(t) => Some(t.clone()),
            _ => None,
        },
        Kind::Words(_) => match v {
            Value::Null => Some(String::new()),
            Value::Array(items) => {
                let words: Option<Vec<&str>> = items
                    .iter()
                    .map(|x| x.as_str().filter(|t| !t.is_empty() && !t.contains(char::is_whitespace)))
                    .collect();
                Some(words?.join(" "))
            }
            _ => None,
        },
        Kind::RegionRows => {
            let rows: Option<Vec<String>> = v
                .as_array()?
                .iter()
                .map(|r| {
                    let r = r.as_object()?;
                    if !r.keys().all(|k| matches!(k.as_str(), "name" | "kind" | "materials")) {
                        return None;
                    }
                    let name = r.get("name")?.as_str()?;
                    let kind = r.get("kind").map_or(Some(""), Value::as_str)?;
                    let materials = r.get("materials").map_or(Some(String::new()), materials_text)?;
                    let ok = |t: &str| !t.contains([PARTS, ROWS]);
                    (ok(name) && ok(kind)).then(|| format!("{name}{PARTS}{kind}{PARTS}{materials}"))
                })
                .collect();
            rows.map(|r| r.join(&ROWS.to_string()))
        }
        Kind::MaterialRows => {
            let text = materials_text(v)?;
            Some(
                text.split("; ")
                    .filter(|m| !m.is_empty())
                    .map(|m| m.replacen(' ', &PARTS.to_string(), 1))
                    .collect::<Vec<_>>()
                    .join(&ROWS.to_string()),
            )
        }
        Kind::Coefficients => {
            // Over what the card was filled with: a key given sets its row, null takes it away.
            let m = v.as_object()?;
            let mut rows = table_rows(start, 2);
            for (k, x) in m {
                if k.contains([PARTS, ROWS]) {
                    return None;
                }
                let at = rows.iter().position(|r| r.first() == Some(k));
                match (x, at) {
                    (Value::Null, Some(i)) => {
                        rows.remove(i);
                    }
                    (Value::Null, None) => {}
                    (Value::Number(n), Some(i)) => {
                        if let Some(slot) = rows.get_mut(i).and_then(|r| r.get_mut(1)) {
                            *slot = n.to_string();
                        }
                    }
                    (Value::Number(n), None) => rows.push(vec![k.clone(), n.to_string()]),
                    _ => return None,
                }
            }
            Some(rows.iter().map(|r| r.join(&PARTS.to_string())).collect::<Vec<_>>().join(&ROWS.to_string()))
        }
        Kind::SnappySurfaces | Kind::SnappyBoxes => {
            // Over what the card was filled with, by name: a row given null taken away, its
            // keys given set.
            let cols = snappy_cols(kind);
            let m = v.as_object()?;
            // Each row, `None` once taken away, found by name (looked up, not searched).
            let mut rows: Vec<Option<Vec<String>>> = table_rows(start, cols.len()).into_iter().map(Some).collect();
            let mut index: BTreeMap<String, usize> = BTreeMap::new();
            for (i, r) in rows.iter().enumerate() {
                index.entry(r.as_ref().and_then(|r| r.first()).cloned().unwrap_or_default()).or_insert(i);
            }
            for (name, x) in m {
                // A name the table's trimmed cells would change (` b`): kept as JSON.
                if name.is_empty() || name.contains([PARTS, ROWS]) || name.trim() != name {
                    return None;
                }
                let at = index.get(name).copied();
                let o = match (x, at) {
                    (Value::Null, Some(i)) => {
                        *rows.get_mut(i)? = None;
                        index.remove(name);
                        continue;
                    }
                    // Nothing to take away here: kept as the JSON has it, sent so.
                    (Value::Null, None) => return None,
                    (Value::Object(o), _) => o,
                    _ => return None,
                };
                let i = match at {
                    Some(i) => i,
                    // A row the table doesn't have, without what a new one needs (a change to
                    // an entry's row it can't show): kept as JSON, for the command to merge.
                    None if (kind == Kind::SnappySurfaces && !o.contains_key("mode"))
                        || (kind == Kind::SnappyBoxes
                            && !["min", "max", "level"].iter().all(|k| o.contains_key(*k))) =>
                    {
                        return None;
                    }
                    None => {
                        let mut row = vec![String::new(); cols.len()];
                        if let Some(first) = row.first_mut() {
                            first.clone_from(name);
                        }
                        rows.push(Some(row));
                        index.insert(name.clone(), rows.len() - 1);
                        rows.len() - 1
                    }
                };
                for (k, x) in o {
                    // A box's key given null (left as it was by the command): kept as JSON.
                    if kind == Kind::SnappyBoxes && x.is_null() {
                        return None;
                    }
                    let col = cols.iter().skip(1).position(|c| c == k)? + 1;
                    let text = snappy_cell_text(kind, k, x)?;
                    *rows.get_mut(i)?.as_mut()?.get_mut(col)? = text;
                }
            }
            Some(rows.iter().flatten().map(|r| r.join(&PARTS.to_string())).collect::<Vec<_>>().join(&ROWS.to_string()))
        }
        Kind::NumberMap(keys) => {
            let m = v.as_object()?;
            // An empty one too is held, for the command to refuse (not taken for null).
            if m.is_empty() || !m.keys().all(|k| keys.contains(&k.as_str())) || !m.values().all(numeric) {
                return None;
            }
            Some(
                keys.iter()
                    .map(|k| m.get(*k).map(as_text).unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join(&PARTS.to_string()),
            )
        }
        Kind::Partner => match v {
            Value::Null => Some(String::new()),
            Value::Object(m) => {
                let (r, p) = (m.get("region")?.as_str()?, m.get("patch")?.as_str()?);
                (m.len() == 2 && !r.contains(PARTS) && !p.contains(PARTS)).then(|| format!("{r}{PARTS}{p}"))
            }
            _ => None,
        },
        _ => None,
    }
}

/// A JSON value as the user has it (`value`), filled from `was`, put over the case as it is
/// `now`: left as filled, it follows the case (`None`: gone with it); objects entry by entry,
/// at any depth, so an entry changed keeps its change while the others follow; anything else
/// changed stays as the user has it (`None`: taken away by the user).
pub(crate) fn merge_json(value: Option<&Value>, was: Option<&Value>, now: Option<&Value>) -> Option<Value> {
    if value == was {
        return now.cloned();
    }
    let empty = Map::new();
    match (value, was.unwrap_or(&Value::Null), now) {
        (Some(Value::Object(v)), Value::Object(_) | Value::Null, Some(Value::Object(n))) => {
            let w = was.and_then(Value::as_object).unwrap_or(&empty);
            let mut out = Map::new();
            // In the order the case has them, then those only the user has.
            let keys = n.keys().chain(v.keys().filter(|k| !n.contains_key(*k)));
            for k in keys {
                if let Some(x) = merge_json(v.get(k), w.get(k), n.get(k)) {
                    out.insert(k.clone(), x);
                }
            }
            Some(Value::Object(out))
        }
        _ => value.cloned(),
    }
}

/// A table's text typed in (`value`), filled from `was`, put over the case as it is `now`, row
/// by row by its first cell: a row not typed in (as it was filled) takes the case's, one typed
/// over keeps the cells typed and takes the case's for the others, one taken away stays away,
/// one added stays (with an empty value as given: `null`, taken out).
///
/// With a row gone from the case, the row goes too unless it was typed over.
///
/// A name typed twice: the first merged, the others kept as typed while the first stays (for OK
/// to refuse), or, with the first gone, when typed over or added.
pub(crate) fn merge_rows(value: &str, was: &str, now: &str, n: usize) -> String {
    merge_rows_by(value, was, now, n, false, &|_, _, a, b| a == b)
}

/// [`merge_rows`] for a [`Kind::SnappySurfaces`] or [`Kind::SnappyBoxes`] table: a cell retyped
/// to the same value (`2, 3` for `2 3`, an empty file for `<name>.stl`) is left as filled, as OK
/// takes it, so it follows the case.
pub(crate) fn merge_snappy_rows(kind: Kind, value: &str, was: &str, now: &str) -> String {
    let cols = snappy_cols(kind);
    merge_rows_by(value, was, now, cols.len(), true, &|name, k, a, b| {
        cols.get(k).is_some_and(|key| same_snappy(kind, key, name, a, b))
    })
}

/// [`merge_rows`], two cells of column `c` in row `name` the same when `same(name, c, a, b)`;
/// `fill_added`: see the added row below.
fn merge_rows_by(
    value: &str,
    was: &str,
    now: &str,
    n: usize,
    fill_added: bool,
    same: &dyn Fn(&str, usize, &str, &str) -> bool,
) -> String {
    let (all, w, m) = (table_rows(value, n), table_rows(was, n), table_rows(now, n));
    let name_of = |r: &[String]| r.first().cloned().unwrap_or_default();
    // A name typed twice: the first merged, the others kept as typed (at the end), for OK to
    // refuse.
    let mut names = BTreeSet::new();
    let (v, again): (Vec<Vec<String>>, Vec<Vec<String>>) = all.into_iter().partition(|r| names.insert(name_of(r)));
    // Rows by name, the first of each (looked up, not searched: a long table pasted in stays quick).
    let by_name = |t: &[Vec<String>]| {
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for r in t {
            out.entry(name_of(r)).or_insert_with(|| r.clone());
        }
        out
    };
    let (typed, filled) = (by_name(&v), by_name(&w));
    let mut out: Vec<Vec<String>> = Vec::new();
    for row in &m {
        let name = name_of(row);
        out.push(match (typed.get(&name), filled.get(&name)) {
            // Taken away by the user.
            (None, Some(_)) => continue,
            // Typed over: each cell typed stays, each left as filled takes the case's.
            (Some(t), Some(f)) if t != f => t
                .iter()
                .zip(f)
                .zip(row)
                .enumerate()
                .map(|(c, ((t, f), now))| if same(&name, c, t, f) { now.clone() } else { t.clone() })
                .collect(),
            // Added by the user, the case gaining it meanwhile: the user's; with `fill_added`
            // (where an empty cell of a new row is left out, not taken out), the case's in the
            // cells left empty.
            (Some(t), None) => t
                .iter()
                .zip(row)
                .map(|(t, now)| if fill_added && t.is_empty() { now.clone() } else { t.clone() })
                .collect(),
            _ => row.clone(),
        });
    }
    // Added, or typed over (a cell retyped to the same isn't).
    let mine = |row: &[String]| {
        let name = name_of(row);
        filled.get(&name).is_none_or(|f| row.iter().zip(f).enumerate().any(|(c, (t, f))| !same(&name, c, t, f)))
    };
    let in_case: BTreeSet<String> = m.iter().map(|r| name_of(r)).collect();
    for row in &v {
        // Added or typed over, a row the case has taken away since: the user's, kept.
        if mine(row) && !in_case.contains(&name_of(row)) {
            out.push(row.clone());
        }
    }
    // A name typed again: kept beside its first; with the first gone (not typed in, the case
    // took it away), by the same rule as a row of its own.
    let kept_names: BTreeSet<String> = out.iter().map(|r| name_of(r)).collect();
    let mut kept_again: BTreeSet<String> = BTreeSet::new();
    for row in again {
        let name = name_of(&row);
        if kept_names.contains(&name) || kept_again.contains(&name) || mine(&row) {
            kept_again.insert(name);
            out.push(row);
        }
    }
    out.iter().map(|r| r.join(&PARTS.to_string())).collect::<Vec<_>>().join(&ROWS.to_string())
}

/// A [`Kind::Sides`] text typed in (`value`), filled from `was`, put over the grid as it is
/// `now`: each side not typed in (as it was filled) takes the grid's, the others stay.
pub(crate) fn merge_sides(value: &str, was: &str, now: &str, n: usize) -> String {
    let (v, w, m) = (parts(value, n), parts(was, n), parts(now, n));
    let out: Vec<String> =
        v.iter().zip(&w).zip(&m).map(|((v, w), m)| if v.trim() == w.trim() { m.clone() } else { v.clone() }).collect();
    out.join(&PARTS.to_string())
}

/// The JSON of a [`Kind::Axis`], [`Kind::Missing`] or [`Kind::Sides`] field's text (`was`:
/// what the form was filled with); `None` to leave it out; an error naming the field.
fn grid_json(f: &Field, text: &str, was: &str) -> Result<Option<Value>, String> {
    let blank = |t: &str| t.chars().all(|c| c == PARTS || c == ROWS || c.is_whitespace());
    let rows = |t: &str| -> Vec<String> {
        t.split(ROWS).filter(|r| !blank(r)).map(|r| r.trim().to_string()).collect::<Vec<_>>()
    };
    match f.kind {
        Kind::Axis => {
            let (now, then) = (rows(text), rows(was));
            if now == then {
                return Ok(None);
            }
            if now.is_empty() {
                return Err(format!("{}: give its stations (an axis isn't taken away)", f.label));
            }
            let mut out = Vec::with_capacity(2 * now.len());
            for (i, r) in now.iter().enumerate() {
                let [station, cells, grading] = axis_row(r);
                let row = i + 1;
                if r.matches(PARTS).count() > 2 {
                    return Err(format!("{} (row {row}): `{r}` has more than station|cells|grading", f.label));
                }
                let station =
                    serde_json::from_str::<Value>(station.trim()).ok().filter(Value::is_number).ok_or_else(|| {
                        format!("{} (row {row}): the station `{}` isn't a number", f.label, station.trim())
                    })?;
                out.push(station);
                if i + 1 < now.len() {
                    let cells = cells.trim().parse::<u64>().map_err(|_| {
                        format!(
                            "{} (row {row}): the cells to the next station `{}` aren't a whole number",
                            f.label,
                            cells.trim()
                        )
                    })?;
                    let grading = grading_json(&grading).ok_or_else(|| {
                        format!(
                            "{} (row {row}): the grading `{}` is a number, or sections `fraction cells-fraction expansion; …`",
                            f.label,
                            grading.trim()
                        )
                    })?;
                    out.push(json!([cells, grading]));
                }
            }
            Ok(Some(Value::Array(out)))
        }
        Kind::Missing(_) => {
            let (now, then) = (rows(text), rows(was));
            if now == then {
                return Ok(None);
            }
            let mut out = Vec::with_capacity(now.len());
            for r in &now {
                let n: Option<Vec<u64>> = block_parts(r).into_iter().map(|x| x.parse().ok()).collect();
                match n.as_deref() {
                    Some([i, j, k]) => out.push(json!([i, j, k])),
                    _ => return Err(format!("{}: `{r}` isn't a block `i j k` (whole numbers from 0)", f.label)),
                }
            }
            Ok(Some(Value::Array(out)))
        }
        Kind::Sides(names) => {
            let (now, then) = (parts(text, names.len()), parts(was, names.len()));
            let mut m = Map::new();
            for ((name, n), w) in names.iter().zip(&now).zip(&then) {
                let (n, w) = (n.trim(), w.trim());
                if n == w {
                    continue;
                }
                m.insert(name.to_string(), if n.is_empty() { Value::Null } else { json!(n) });
            }
            Ok((!m.is_empty()).then_some(Value::Object(m)))
        }
        Kind::Coefficients => {
            let (now, then) = (table_rows(text, 2), table_rows(was, 2));
            let mut m = Map::new();
            // Every row's name, changed or not: a name twice is refused either way.
            let mut seen = BTreeSet::new();
            for r in &now {
                let (Some(k), Some(x)) = (r.first(), r.get(1)) else { continue };
                if k.is_empty() {
                    return Err(format!("{}: a coefficient without its name ({x})", f.label));
                }
                if !seen.insert(k.clone()) {
                    return Err(format!("{}: {k} is given twice", f.label));
                }
                let before = then.iter().find(|w| w.first() == Some(k)).and_then(|w| w.get(1));
                if before == Some(x) {
                    continue;
                }
                let value = if x.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_str::<Value>(x)
                        .ok()
                        .filter(Value::is_number)
                        .ok_or_else(|| format!("{} ({k}): `{x}` isn't a number", f.label))?
                };
                m.insert(k.clone(), value);
            }
            // A row taken away: the coefficient taken out.
            for w in &then {
                if let Some(k) = w.first()
                    && !now.iter().any(|r| r.first() == Some(k))
                {
                    m.insert(k.clone(), Value::Null);
                }
            }
            Ok((!m.is_empty()).then_some(Value::Object(m)))
        }
        Kind::SnappySurfaces | Kind::SnappyBoxes => {
            let cols = snappy_cols(f.kind);
            let (now, then) = (table_rows(text, cols.len()), table_rows(was, cols.len()));
            // Looked up by name, not searched (a long table pasted in stays quick).
            let mut filled: BTreeMap<&str, &Vec<String>> = BTreeMap::new();
            for w in &then {
                filled.entry(w.first().map_or("", String::as_str)).or_insert(w);
            }
            let typed: BTreeSet<&str> = now.iter().map(|r| r.first().map_or("", String::as_str)).collect();
            let mut m = Map::new();
            let mut seen = BTreeSet::new();
            for r in &now {
                let name = r.first().map(String::as_str).unwrap_or("");
                if name.is_empty() {
                    return Err(format!("{}: a row without its name", f.label));
                }
                if !seen.insert(name) {
                    return Err(format!("{}: {name} is given twice", f.label));
                }
                let before = filled.get(name);
                let mut o = Map::new();
                for (k, key) in cols.iter().enumerate().skip(1) {
                    let t = r.get(k).map(String::as_str).unwrap_or("");
                    let old = before.and_then(|b| b.get(k)).map(String::as_str);
                    if old.is_some_and(|o| same_snappy(f.kind, key, name, o, t)) {
                        continue;
                    }
                    if t.is_empty() {
                        if *key == "mode" {
                            return Err(format!("{} ({name}): give its mode, cut or refine", f.label));
                        }
                        if f.kind == Kind::SnappyBoxes {
                            return Err(format!("{} ({name}): give its min, max and level", f.label));
                        }
                        // Emptied: taken away (a new row's empty cells: left out).
                        if before.is_some() {
                            o.insert((*key).to_string(), Value::Null);
                        }
                        continue;
                    }
                    let mut v = snappy_cell_json(key, t).map_err(|e| format!("{} ({name}): {e}", f.label))?;
                    // A surface's level of one number: the least and the most; a box's is one.
                    if f.kind == Kind::SnappySurfaces && *key == "level" && v.is_number() {
                        v = json!([v, v]);
                    }
                    if f.kind == Kind::SnappyBoxes && *key == "level" && !v.is_number() {
                        return Err(format!("{} ({name}): level `{t}` is one whole number", f.label));
                    }
                    o.insert((*key).to_string(), v);
                }
                if before.is_none() && f.kind == Kind::SnappySurfaces && !o.contains_key("mode") {
                    return Err(format!("{} ({name}): give its mode, cut or refine", f.label));
                }
                if before.is_none() || !o.is_empty() {
                    m.insert(name.to_string(), Value::Object(o));
                }
            }
            // A row taken away: taken out.
            for k in filled.keys() {
                if !typed.contains(k) {
                    m.insert((*k).to_string(), Value::Null);
                }
            }
            Ok((!m.is_empty()).then_some(Value::Object(m)))
        }
        Kind::Role(_) | Kind::Model => {
            let (now, then) = (text.trim(), was.trim());
            if now == then {
                return Ok(None);
            }
            Ok(Some(if now.is_empty() { Value::Null } else { json!(now) }))
        }
        Kind::Words(_) => {
            let (now, then): (Vec<&str>, Vec<&str>) =
                (text.split_whitespace().collect(), was.split_whitespace().collect());
            if now == then {
                return Ok(None);
            }
            Ok(Some(if now.is_empty() { Value::Null } else { json!(now) }))
        }
        Kind::Partner => {
            let (now, then) = (parts(text, 2), parts(was, 2));
            let trim = |v: &[String]| v.iter().map(|x| x.trim().to_string()).collect::<Vec<_>>();
            let (now, then) = (trim(&now), trim(&then));
            if now == then {
                return Ok(None);
            }
            match (now.first().map(String::as_str), now.get(1).map(String::as_str)) {
                (Some(""), Some("")) => Ok(Some(Value::Null)),
                (Some(r), Some(p)) if !r.is_empty() && !p.is_empty() => Ok(Some(json!({"region": r, "patch": p}))),
                _ => Err(format!("{}: give the region and the patch (or neither, to take it away)", f.label)),
            }
        }
        _ => Ok(None),
    }
}

/// The text of a [`Kind::Numbers`] or [`Kind::Counts`] field: its parts, one per label.
const PARTS: char = '|';

pub(crate) fn parts(text: &str, n: usize) -> Vec<String> {
    let mut v: Vec<String> = text.split(PARTS).map(str::to_string).collect();
    v.resize(n, String::new());
    v
}

/// One field: the parameter it sets, its label, what it takes, and a tooltip.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    pub tip: &'static str,
}

/// A command's form.
#[derive(Debug)]
pub(crate) struct Spec {
    pub id: &'static str,
    /// A line above the fields.
    pub intro: &'static str,
    pub fields: &'static [Field],
    /// Only the fields changed from what the form was filled with are sent (`control.set`:
    /// the entries as the case has them, set again only where changed).
    pub changed_only: bool,
}

const fn field(key: &'static str, label: &'static str, kind: Kind, tip: &'static str) -> Field {
    Field { key, label, kind, tip }
}

// Both cases: the dialogs on Linux match the pattern as written (OpenFOAM takes only the
// lower-case ones; geometry.import names the copy so).
const STL: &[&str] = &["stl", "stlb", "gz", "STL", "STLB", "GZ"];

static SPECS: &[Spec] = &[
    Spec {
        id: "geometry.import",
        intro: "Copies an STL file into constant/triSurface (Save writes it).",
        fields: &[
            field("path", "File", Kind::File(STL), "The STL file (ASCII or binary, gzip-compressed too)"),
            field(
                "name",
                "Name",
                Kind::Text("the file's own"),
                "Its name in constant/triSurface (.stl, .stlb, .stl.gz or .stlb.gz)",
            ),
            field("scale", "Scale", Kind::Number("1 (0.001 for mm)"), "A factor for the coordinates"),
            field("replace", "Replace a surface of that name", Kind::Flag, ""),
        ],
        changed_only: false,
    },
    Spec {
        id: "geometry.trees",
        intro: "Tree crowns from a table, one tree a line: x y z CD CH (the crown's base, diameter and height).",
        fields: &[
            field("table", "Table in the case", Kind::Text("a file of the case"), "Give this or a table file"),
            field("path", "Table file", Kind::File(&["txt", "csv", "dat"]), "A file outside the case, instead"),
            field("name", "Surface", Kind::Text("trees.stl"), "Its name in constant/triSurface"),
            field("solid", "Solid", Kind::Text("trees"), "The surface's one region"),
            field("replace", "Replace a surface of that name", Kind::Flag, ""),
        ],
        changed_only: false,
    },
    Spec {
        id: "geometry.repair",
        intro: "The safe repairs of a surface; with none ticked, degenerate triangles and orientation.",
        fields: &[
            field("file", "Surface", Kind::Surface, "A surface of the case"),
            field(
                "weld",
                "Weld within",
                Kind::Number("m"),
                "Each vertex within this distance of one before it is moved onto it",
            ),
            field("degenerate", "Remove degenerate and duplicate triangles", Kind::Flag, ""),
            field("orient", "Orient the normals (closed parts outward)", Kind::Flag, ""),
        ],
        changed_only: false,
    },
    Spec {
        id: "geometry.scale",
        intro: "Multiplies a surface's coordinates.",
        fields: &[
            field("file", "Surface", Kind::Surface, "A surface of the case"),
            field("factor", "Factor", Kind::Number("0.001 for mm to m"), "A positive number"),
        ],
        changed_only: false,
    },
    Spec {
        id: "control.set",
        intro: "The run controls of system/controlDict; only those changed are set.",
        fields: &[
            field("startFrom", "Start from", Kind::Choice(&["", "startTime", "firstTime", "latestTime"]), ""),
            field("startTime", "Start time", Kind::Number("s"), ""),
            field("stopAt", "Stop at", Kind::Choice(&["", "endTime", "writeNow", "noWriteNow", "nextWrite"]), ""),
            field("endTime", "End time", Kind::Number("s"), ""),
            field("deltaT", "Time step", Kind::Number("s"), ""),
            field(
                "writeControl",
                "Write control",
                Kind::Choice(&["", "timeStep", "runTime", "adjustableRunTime", "cpuTime", "clockTime"]),
                "",
            ),
            field(
                "writeInterval",
                "Write interval",
                Kind::Number(""),
                "In steps or seconds, as the write control says",
            ),
            field("purgeWrite", "Keep times", Kind::Count("0: all"), "How many written times are kept"),
            field("writeFormat", "Write format", Kind::Choice(&["", "ascii", "binary"]), ""),
            field("writePrecision", "Write precision", Kind::Count("6"), ""),
            field("writeCompression", "Compression", Kind::Choice(&["", "off", "on"]), ""),
            field("timeFormat", "Time format", Kind::Choice(&["", "general", "fixed", "scientific"]), ""),
            field("timePrecision", "Time precision", Kind::Count("6"), ""),
            field("runTimeModifiable", "Read changes while running", Kind::Choice(&["", "true", "false"]), ""),
        ],
        changed_only: true,
    },
    Spec {
        id: "mesh.box",
        intro: "A box around the case's surfaces: the region's blocks, and its blockMeshDict.",
        fields: &[
            field("region", "Region", Kind::WorkflowRegion, "A region of system/umcfWorkflow"),
            field("surfaces", "Surfaces", Kind::Surfaces, "None ticked: the box's, else every surface"),
            field(
                "margin",
                "Margins",
                Kind::Numbers(&["West", "East", "South", "North", "Ground", "Top"]),
                "How far the box reaches past the surfaces on each side (m): west/east along x, south/north along y, ground/top along z",
            ),
            field("cellSize", "Cell size", Kind::Number("m"), "Cubes; or the cells along each axis below"),
            field("cells", "Cells", Kind::Counts(&["x", "y", "z"]), "Instead of a cell size"),
            field(
                "reshape",
                "Replace blocks not made from the box",
                Kind::Flag,
                "Blocks given by Block mesh, read by Write workflow description, or edited since the box made them",
            ),
            field(
                "replace",
                "Write over a blockMeshDict edited by hand",
                Kind::Flag,
                "Save keeps the one there in the backup",
            ),
        ],
        changed_only: false,
    },
    Spec {
        id: "mesh.snappy",
        intro: "A region meshed from the case's STL surfaces by snappyHexMesh: its snappy entry, and its snappyHexMeshDict written from it after the surfaces are checked. While the card is open the 3D view shows the blocks its mesh starts from (the region's, or those of the region whose background it starts from), the refinement boxes and the inside point.",
        fields: &[
            field("region", "Region", Kind::WorkflowRegion, "A fluid or vegetation region of system/umcfWorkflow"),
            field(
                "background",
                "Background from",
                Kind::Model,
                "The region whose background mesh (what its blockMesh made) it starts from, kept for it by Allprepare: one listed before it and built by steps of its own starting with blockMesh (the vegetation from the air's, as the windAroundBuildings tutorials mesh it); filled from the region's mesh; empty: a blockMesh of its own (the one it has, else from system/<region>/blockMeshDict), sent as null when emptied",
            ),
            field(
                "inside",
                "Inside point",
                Kind::Numbers(&["x", "y", "z"]),
                "A point in the cells the region keeps (m), shown in the 3D view; filled from the region's snappy entry; empty: not sent (the entry's stays)",
            ),
            field(
                "surfaces",
                "Surfaces",
                Kind::SnappySurfaces,
                "The STL surfaces it cuts at or refines near, a row each, filled from the region's snappy entry. File: in constant/triSurface (empty: <name>.stl). Mode: cut (the mesh ends at it, a patch of its name) or refine (only the cells near it). Level: the least and the most (`2 3`; one number for both) of a cutting surface. Distance: a refining surface's distances and levels, the nearest first (`2 4; 4 2`). Layers: cells added along a cutting surface. Features: the level its feature edges are refined to. A cell emptied takes it away, a row taken away the surface; a row renamed is the surface taken out and a new one added (its role and solids go with the old name). A patch's role: Describe a patch, or Edit as JSON (the table is then not offered, the surfaces sent as the JSON has them)",
            ),
            field(
                "boxes",
                "Refinement boxes",
                Kind::SnappyBoxes,
                "Boxes whose cells are refined to their level, a row each (min and max: x y z, m; level: one whole number), shown in the 3D view; filled from the region's snappy entry. Every cell is needed; a row taken away takes the box out, a row renamed is the box taken out and a new one added",
            ),
            field(
                "expansion",
                "Layer expansion",
                Kind::Number("the region's"),
                "The layers' expansion ratio; filled from the region's entry; empty: left as the region's (1.2 when it has none; null in Edit as JSON takes it away)",
            ),
            field(
                "firstLayer",
                "First layer",
                Kind::Number("the region's"),
                "The first layer's thickness (m); filled from the region's entry; empty: left as the region's (relative to the cells when it has none; null in Edit as JSON takes it away)",
            ),
            field(
                "replace",
                "Write over a snappyHexMeshDict edited by hand",
                Kind::Flag,
                "Save keeps the one there in the backup",
            ),
            field("remove", "Take the snappy entry out", Kind::Flag, "Its snappyHexMeshDict stays, the case's own"),
        ],
        changed_only: false,
    },
    Spec {
        id: "mesh.split",
        intro: "A region's mesh split from another's by a cell zone: the cells outside it (the street canyon's vegetation is the air without the trees).",
        fields: &[
            field("region", "Region", Kind::WorkflowRegion, "A region of system/umcfWorkflow"),
            field("of", "Split from", Kind::Pick("a region built before it"), "Its mesh is copied"),
            field("zone", "Cell zone", Kind::Pick("the zone taken out"), "Made in the copy by the dictionary"),
            field(
                "dict",
                "Dictionary",
                Kind::Text("system/<split from>/topoSetDict"),
                "The topoSetDict that makes the zone",
            ),
            field("remove", "Take the split out", Kind::Flag, "The region is then built by no step"),
        ],
        changed_only: false,
    },
    Spec {
        id: "mesh.block",
        intro: "A region's grid of blocks: its stations and cells along each axis, the blocks left out (the buildings) and the sides' patches; its blockMeshDict written from them.",
        fields: &[
            field("region", "Region", Kind::WorkflowRegion, "A region of system/umcfWorkflow"),
            field("x", "x", Kind::Axis, "The stations along x, west to east"),
            field("y", "y", Kind::Axis, "The stations along y, south to north"),
            field("z", "z", Kind::Axis, "The stations along z"),
            field(
                "missing",
                "Missing blocks",
                Kind::Missing(&["x", "y", "z"]),
                "Blocks left out (the buildings), counted from 0 along x, y and z",
            ),
            field(
                "patches",
                "Patches",
                Kind::Sides(&["west", "east", "south", "north", "ground", "top", "missing"]),
                "Each side's patch; empty: its faces left to blockMesh's own (defaultFaces)",
            ),
            field(
                "replace",
                "Write over a blockMeshDict edited by hand",
                Kind::Flag,
                "Save keeps the one there in the backup",
            ),
            field(
                "remove",
                "Take the blocks out of the description",
                Kind::Flag,
                "With the box they were made from; the blockMeshDict stays",
            ),
        ],
        changed_only: false,
    },
    Spec {
        id: "workflow.import",
        intro: "Writes system/umcfWorkflow from the case: its scripts, regions, patches, materials, components, settings and grids of blocks (Save writes it).",
        fields: &[field(
            "replace",
            "Write over the case's system/umcfWorkflow",
            Kind::Flag,
            "Its comments and hand edits are not kept",
        )],
        changed_only: false,
    },
    Spec {
        id: "workflow.region",
        intro: "A region of system/umcfWorkflow: added with its kind, given another kind, or taken out.",
        fields: &[
            field(
                "region",
                "Region",
                Kind::Pick("a name"),
                "A new region, or one of the description; one plain OpenFOAM word",
            ),
            field("kind", "Kind", Kind::Choice(&["fluid", "solid", "vegetation"]), "A solid with materials stays one"),
            field(
                "remove",
                "Take the region out",
                Kind::Flag,
                "What still names it (coupled patches, the radiation) is listed",
            ),
        ],
        changed_only: false,
    },
    Spec {
        id: "workflow.patch",
        intro: "A patch of a region of system/umcfWorkflow: its role, its partner, the patches createPatch makes it of and their type, how faceAgglomerate coarsens it (the radiation region's), or a new name (a patch the region doesn't list is added).",
        fields: &[
            field("region", "Region", Kind::WorkflowRegion, "A region of system/umcfWorkflow"),
            field("patch", "Patch", Kind::Pick("a patch, or a new one"), "A patch of the region, or a new one"),
            field(
                "role",
                "Role",
                Kind::Role(&[
                    "inlet", "outlet", "side", "top", "ground", "coupled", "canopy", "interior", "bottom", "sky",
                ]),
                "none: taken away",
            ),
            field("partner", "Coupled to", Kind::Partner, "The region and patch it is coupled to; neither: taken away"),
            field(
                "from",
                "Made of",
                Kind::Words("defaultFaces"),
                "The patches createPatch makes it of, apart by spaces (one that isn't a plain name is a pattern); none: taken away",
            ),
            field(
                "type",
                "Type",
                Kind::Model,
                "The type createPatch makes it of, over the one its role gives (wall for a plain wall); empty: by its role",
            ),
            field(
                "viewFactors",
                "View factors",
                Kind::NumberMap(&["nFacesInCoarsestLevel", "featureAngle"]),
                "A patch of the radiation region: how faceAgglomerate coarsens it (faces in the coarsest level, feature angle in degrees, 0 when only it is empty); empty: by its role",
            ),
            field(
                "name",
                "New name",
                Kind::Text("as it is"),
                "The partners and the region's blocks follow; patch.set renames it in the case",
            ),
        ],
        changed_only: false,
    },
    Spec {
        id: "workflow.material",
        intro: "A material of a solid region of system/umcfWorkflow: the cell zone built of it and its model.",
        fields: &[
            field("region", "Region", Kind::Pick("a solid region"), "A solid region of system/umcfWorkflow"),
            field("material", "Material", Kind::Pick("its cell zone"), "Added when the region doesn't list it"),
            field("model", "Model", Kind::Model, "Its buildingMaterialModel; empty: taken away"),
            field("remove", "Take the material out", Kind::Flag, ""),
        ],
        changed_only: false,
    },
    Spec {
        id: "workflow.zone",
        intro: "A cell zone of a region of system/umcfWorkflow, made by its topoSet (or OpenFOAM-8 setSet) step or by a split from it: a solid's material zone, the air's trees. Its cells: a box, or a closed surface and a point outside it. Write the dictionaries writes the files that make it.",
        fields: &[
            field("region", "Region", Kind::WorkflowRegion, "A region of system/umcfWorkflow"),
            field(
                "zone",
                "Cell zone",
                Kind::Pick("its name"),
                "Added last when the region doesn't list it (the zones are made in their order)",
            ),
            field(
                "min",
                "Box from",
                Kind::Numbers(&["x", "y", "z"]),
                "The box's lowest corner (m): the cells whose centres are in the box; filled from the zone; give both corners, or a surface",
            ),
            field("max", "Box to", Kind::Numbers(&["x", "y", "z"]), "The box's highest corner (m)"),
            field(
                "surface",
                "Surface",
                Kind::Surface,
                "A closed STL surface of constant/triSurface: the cells inside it and those it cuts; give a point outside it too",
            ),
            field(
                "outside",
                "Outside point",
                Kind::Numbers(&["x", "y", "z"]),
                "A point on the side of the surface that isn't the zone's (m); more than one: Edit as JSON",
            ),
            field("remove", "Take the zone out", Kind::Flag, "A region split by it is listed"),
        ],
        changed_only: false,
    },
    Spec {
        id: "workflow.component",
        intro: "Switches a component in the case's files and in system/umcfWorkflow.",
        fields: &[
            field("component", "Component", Kind::Choice(&["grass", "temperatureLimit", "blending"]), ""),
            field("on", "On", Kind::Switch, "Off keeps the coefficients"),
            field("patches", "Grass on", Kind::Names, "The patches of air the grass grows on (grass, on only)"),
        ],
        changed_only: false,
    },
    Spec {
        id: "workflow.scripts",
        intro: "Writes Allprepare, Allrun and Allclean from system/umcfWorkflow (Save writes them, executable).",
        fields: &[field(
            "replace",
            "Write over scripts that are there and differ",
            Kind::Flag,
            "Save keeps a backup of each",
        )],
        changed_only: false,
    },
    Spec {
        id: "workflow.dictionaries",
        intro: "Writes each region's changeDictionaryDict from the patches' roles and partners in system/umcfWorkflow, each createPatchDict from the patches made of others, and each topoSetDict (or OpenFOAM-8 setSet batch) from the regions' cell zones (Save writes them).",
        fields: &[
            field(
                "region",
                "Region",
                Kind::WorkflowRegion,
                "Left to choose: every region whose steps run changeDictionary, topoSet or setSet, whose mesh or steps run createPatch, or that is split or split from",
            ),
            field(
                "replace",
                "Write over dictionaries edited by hand",
                Kind::Flag,
                "Or not written by umcfGui; Save keeps a backup of each",
            ),
        ],
        changed_only: false,
    },
    Spec {
        id: "case.new",
        intro: "A new case in a directory of its own, from the urbanMicroclimateFoam tutorials' configuration, opened when written.",
        fields: &[
            field("path", "Directory", Kind::Folder, "One that isn't there, or is empty"),
            field("version", "OpenFOAM", Kind::Choice(&["12", "8"]), ""),
            field(
                "regions",
                "Regions",
                Kind::RegionRows,
                "At least one fluid; a solid's materials as `name model; …` (the vegetation region is named vegetation)",
            ),
            field(
                "radiation",
                "Radiation on",
                Kind::Pick("none"),
                "A fluid or the vegetation (it needs a fluid named air)",
            ),
            field(
                "grass",
                "Grass",
                Kind::Flag,
                "Its patches are named once the air is meshed (it needs the radiation)",
            ),
            field("temperatureLimit", "Temperature limit", Kind::Flag, ""),
            field("blending", "Blending layer", Kind::Flag, "It needs z up"),
            field("up", "Up", Kind::Choice(&["", "x", "y", "z"]), "The axis gravity points down; z by default"),
        ],
        changed_only: false,
    },
    Spec {
        id: "region.add",
        intro: "A region added to the case, with the settings of its kind (it has no mesh yet).",
        fields: &[
            field("region", "Name", Kind::Text("a plain name"), "The vegetation region is named vegetation"),
            field("kind", "Kind", Kind::Choice(&["fluid", "solid", "vegetation"]), ""),
            field(
                "materials",
                "Materials",
                Kind::MaterialRows,
                "A solid's: the cell zone built of each, and its model; none: those the workflow description gives it",
            ),
        ],
        changed_only: false,
    },
    Spec {
        id: "material.set",
        intro: "A material's coefficients in its solid's transportProperties, filled from the case; only those changed are set.",
        fields: &[
            field("region", "Region", Kind::Pick("a solid region"), ""),
            field("material", "Material", Kind::Pick("one of its materials"), ""),
            field(
                "coefficients",
                "Coefficients",
                Kind::Coefficients,
                "A row taken away, or its value emptied, takes it out (not rho, cap, lambda1 or lambda2)",
            ),
        ],
        changed_only: false,
    },
    Spec {
        id: "workflow.settings",
        intro: "The case's settings, as its files have them; only those changed are set. The material library and the numerics are in Edit as JSON.",
        fields: &[
            field("deltaT", "Time step", Kind::Number("s"), ""),
            field("endTime", "End time", Kind::Number("s"), ""),
            field("writeInterval", "Write interval", Kind::Number(""), "In the case's write control's unit"),
            field("turbulence", "Turbulence", Kind::Pick("RAS model"), "The fluids' RAS model"),
            field("temperatureLimit", "Temperature limit", Kind::Numbers(&["min", "max"]), "In kelvin"),
            field(
                "blending",
                "Blending",
                Kind::NumberMap(&["dampingThickness", "alphaCoeffU", "alphaCoeffT"]),
                "The blending layer's coefficients",
            ),
            field("from", "From a case", Kind::Folder, "Another case's settings, those given here over them"),
        ],
        changed_only: true,
    },
    Spec {
        id: "scene.snapshot",
        intro: "A PNG of the case in 3D, drawn by the CPU renderer.",
        fields: &[
            field("regions", "Regions", Kind::Regions, "None ticked: every region with a mesh"),
            field("surfaces", "Surfaces", Kind::Surfaces, "None ticked: every surface, when no region is drawn"),
            field("view", "View", Kind::Choice(&["", "iso", "top", "bottom", "front", "back", "left", "right"]), ""),
            field("zoom", "Zoom", Kind::Number("1: the whole scene"), ""),
            field("width", "Width", Kind::Count("1280 px"), "At most 8192, and 4096 × 4096 together"),
            field("height", "Height", Kind::Count("800 px"), "At most 8192, and 4096 × 4096 together"),
            field("colour_by", "Colour by", Kind::Choice(&["", "patch", "object"]), ""),
            field("edges", "Draw the faces' edges", Kind::Flag, ""),
            field("grid", "Grid", Kind::FlagOn, "A grid on the ground"),
            field("origin", "Origin", Kind::FlagOn, "The origin's planes and axes"),
            field("dark", "Dark background", Kind::FlagOn, ""),
        ],
        changed_only: false,
    },
];

/// The form of command `id`, if it has one.
pub(crate) fn spec(id: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.id == id)
}

/// A card's form: the text of each field, the lists ticked, what it was filled with, the
/// parameters a refusal offered and those ticked, and the keys it doesn't show.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FormState {
    pub(crate) values: BTreeMap<&'static str, String>,
    pub(crate) lists: BTreeMap<&'static str, BTreeSet<String>>,
    pub(crate) initial: BTreeMap<&'static str, String>,
    /// Parameters a refusal named (`replace`, `reshape`, …), and those ticked.
    pub(crate) offered: Vec<String>,
    pub(crate) passed: BTreeSet<String>,
    /// The labels of the form's fields a refusal names to go on (`replace`: *Replace a surface
    /// of that name*).
    pub(crate) pointed: Vec<&'static str>,
    /// The lists as the form was filled (to tell what was ticked since).
    pub(crate) initial_lists: BTreeMap<&'static str, BTreeSet<String>>,
    /// Keys of the JSON the form has no field for: sent as they are.
    pub(crate) extra: Map<String, Value>,
    /// Shown as JSON text (the card's `params`) instead of the fields.
    pub(crate) json: bool,
    /// What the surfaces and regions were when the card opened.
    pub(crate) surfaces: Vec<String>,
    pub(crate) regions: Vec<String>,
    /// The regions of the workflow description, for a [`Kind::WorkflowRegion`].
    pub(crate) workflow_regions: Vec<String>,
    /// The region the form was last filled for (the box card fills its fields from the
    /// region's box when the region changes).
    pub(crate) filled_for: Option<String>,
    /// Parameters from *Edit as JSON* naming another region than the form was filled for:
    /// laid over that region's grid once it is filled from it (the block card).
    pub(crate) refill: Option<Value>,
    /// The names a card offers its [`Kind::Pick`], [`Kind::Model`], [`Kind::Partner`] and
    /// [`Kind::Names`] fields, by key (set each frame from the case).
    pub(crate) options: BTreeMap<&'static str, Vec<String>>,
    /// The keys the form has no field for as it was filled (the case's settings): with
    /// `changed_only`, only those changed since are sent.
    pub(crate) initial_extra: Map<String, Value>,
    /// What a card filled in from the description that its fields can't show (a zone's outside
    /// points, more than one), held in `extra` for *Edit as JSON* and sending: taken out again
    /// when another is chosen, unless changed since.
    pub(crate) filled_extra: Map<String, Value>,
}

fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

impl FormState {
    /// Whether something was typed or ticked since the form was filled: a field's text other
    /// than it was (empty parts counted as empty), a list other than it was.
    pub(crate) fn typed(&self) -> bool {
        let empty = |t: &str| t.chars().all(|c| c == PARTS || c == ROWS || c.is_whitespace());
        let differs = |k: &&'static str, v: &String| {
            let was = self.initial.get(k).map(String::as_str).unwrap_or("");
            v != was && !(empty(v) && empty(was))
        };
        let lists = |m: &BTreeMap<&'static str, BTreeSet<String>>| -> BTreeMap<&'static str, BTreeSet<String>> {
            m.iter().filter(|(_, s)| !s.is_empty()).map(|(k, s)| (*k, s.clone())).collect()
        };
        self.values.iter().any(|(k, v)| differs(k, v)) || lists(&self.lists) != lists(&self.initial_lists)
    }

    /// A form with `values` as its fields' text, and these as what it was filled with.
    pub(crate) fn filled(values: BTreeMap<&'static str, String>) -> Self {
        FormState { initial: values.clone(), values, ..FormState::default() }
    }

    /// The parameters the form makes; an error naming a field whose text isn't what it takes.
    pub(crate) fn params(&self, spec: &Spec) -> Result<Value, String> {
        self.params_for(spec, true)
    }

    /// [`FormState::params`]; `sending`: for OK (a card with nothing to send says so), else for
    /// the JSON view.
    fn params_for(&self, spec: &Spec, sending: bool) -> Result<Value, String> {
        let unchanged = |k: &String, v: &Value| spec.changed_only && self.initial_extra.get(k) == Some(v);
        // *Take … out* ticked: only what names what is taken out goes with it (the commands
        // refuse anything else with remove), whatever the other fields hold, unread.
        if spec.fields.iter().any(|f| f.key == "remove")
            && self.values.get("remove").map(String::as_str) == Some("true")
        {
            // The zone card names its zone too (the split card's zone isn't what it takes out).
            let names: &[&str] = if spec.id == "workflow.zone" { &["region", "zone"] } else { &NAMES_WHAT };
            let mut out: Map<String, Value> = self
                .extra
                .iter()
                .filter(|(k, _)| names.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            for &k in names {
                let text = self.values.get(k).map(|t| t.trim()).unwrap_or("");
                if !text.is_empty() && spec.fields.iter().any(|f| f.key == k) {
                    out.insert(k.to_string(), json!(text));
                }
            }
            out.insert("remove".to_string(), Value::Bool(true));
            return Ok(Value::Object(out));
        }
        // What the form has no field for, as the case had it: not sent when only the changed are.
        let mut out: Map<String, Value> =
            self.extra.iter().filter(|(k, v)| !unchanged(k, v)).map(|(k, v)| (k.clone(), v.clone())).collect();
        for f in spec.fields {
            if f.kind == Kind::Names {
                // Sent when changed from what the card was filled with (the patches the case
                // has), all unticked as `[]`.
                let now = self.lists.get(f.key).cloned().unwrap_or_default();
                let was = self.initial_lists.get(f.key).cloned().unwrap_or_default();
                if now != was && !self.extra.contains_key(f.key) {
                    out.insert(f.key.to_string(), json!(now.iter().collect::<Vec<_>>()));
                }
                continue;
            }
            if let Kind::Surfaces | Kind::Regions = f.kind {
                let list: Vec<&String> = self.lists.get(f.key).map(|s| s.iter().collect()).unwrap_or_default();
                // None ticked: left out (or what the JSON had that a list can't hold, kept).
                if !list.is_empty() {
                    out.insert(f.key.to_string(), json!(list));
                }
                continue;
            }
            if sent_when_changed(f.kind) {
                let text = self.values.get(f.key).map(String::as_str).unwrap_or("");
                // What the JSON had that the field can't hold: kept, sent as it is.
                if text.trim().is_empty() && self.extra.contains_key(f.key) {
                    continue;
                }
                let was = self.initial.get(f.key).map(String::as_str).unwrap_or("");
                if let Some(v) = grid_json(f, text, was)? {
                    out.insert(f.key.to_string(), v);
                }
                continue;
            }
            if let Kind::RegionRows | Kind::MaterialRows = f.kind {
                let text = self.values.get(f.key).map(String::as_str).unwrap_or("");
                if text.trim().is_empty() && self.extra.contains_key(f.key) {
                    continue;
                }
                let mut list = Vec::new();
                for r in table_rows(text, 3) {
                    let (name, second) =
                        (r.first().cloned().unwrap_or_default(), r.get(1).cloned().unwrap_or_default());
                    if name.is_empty() {
                        return Err(format!("{}: a row without its name", f.label));
                    }
                    if f.kind == Kind::MaterialRows {
                        if second.is_empty() {
                            return Err(format!("{} ({name}): give its model", f.label));
                        }
                        list.push(json!({"name": name, "model": second}));
                        continue;
                    }
                    let mut row = json!({"name": name, "kind": second});
                    let materials = r.get(2).cloned().unwrap_or_default();
                    if !materials.is_empty() {
                        row["materials"] = materials_json(&format!("{} ({name})", f.label), &materials)?;
                    }
                    list.push(row);
                }
                if !list.is_empty() {
                    out.insert(f.key.to_string(), Value::Array(list));
                }
                continue;
            }
            if let Kind::Numbers(labels) | Kind::Counts(labels) | Kind::NumberMap(labels) = f.kind {
                let v = parts(self.values.get(f.key).map(String::as_str).unwrap_or(""), labels.len());
                // Left as the case has it: not sent (the settings).
                let was = parts(self.initial.get(f.key).map(String::as_str).unwrap_or(""), labels.len());
                if v.iter().all(|p| p.trim().is_empty()) {
                    // Numbers by name filled from the case, emptied: taken away (a patch's view
                    // factors, by its role then).
                    // (Not over what Edit as JSON held that the field can't show.)
                    if matches!(f.kind, Kind::NumberMap(_))
                        && !spec.changed_only
                        && was.iter().any(|p| !p.trim().is_empty())
                        && !out.contains_key(f.key)
                    {
                        out.insert(f.key.to_string(), Value::Null);
                    }
                    continue;
                }
                if spec.changed_only && v.iter().map(|x| x.trim()).eq(was.iter().map(|x| x.trim())) {
                    continue;
                }
                // Numbers by name filled from the case and left so: not sent (a patch's view
                // factors, with its role changed).
                if matches!(f.kind, Kind::NumberMap(_)) && v.iter().map(|x| x.trim()).eq(was.iter().map(|x| x.trim())) {
                    // (What Edit as JSON held is given up for them.)
                    out.remove(f.key);
                    continue;
                }
                if let Kind::NumberMap(keys) = f.kind {
                    let mut m = Map::new();
                    for (p, k) in v.iter().zip(keys.iter()) {
                        let p = p.trim();
                        if p.is_empty() {
                            // A patch's featureAngle may be left out (0).
                            if *k == "featureAngle" {
                                continue;
                            }
                            return Err(format!("{}: give all {} (none to leave them)", f.label, keys.len()));
                        }
                        let n = serde_json::from_str::<Value>(p)
                            .ok()
                            .filter(Value::is_number)
                            .ok_or_else(|| format!("{} ({k}): `{p}` isn't a number", f.label))?;
                        m.insert(k.to_string(), n);
                    }
                    out.insert(f.key.to_string(), Value::Object(m));
                    continue;
                }
                let mut list = Vec::with_capacity(v.len());
                for (p, label) in v.iter().zip(labels.iter()) {
                    let p = p.trim();
                    let n = match f.kind {
                        Kind::Counts(_) => p.parse::<u64>().ok().map(|n| json!(n)),
                        _ => serde_json::from_str::<Value>(p).ok().filter(Value::is_number),
                    };
                    match n {
                        Some(n) => list.push(n),
                        None if p.is_empty() => {
                            return Err(format!("{}: give all {} (none for the default)", f.label, labels.len()));
                        }
                        None => return Err(format!("{} ({label}): `{p}` isn't a number", f.label)),
                    }
                }
                out.insert(f.key.to_string(), Value::Array(list));
                continue;
            }
            let text = self.values.get(f.key).map(|s| s.trim()).unwrap_or("");
            // A value from the JSON the field can't hold, kept aside (`extra`) and the field
            // left empty: sent as it is, for the command to say what is wrong with it.
            if text.is_empty() && self.extra.contains_key(f.key) {
                continue;
            }
            let initial = self.initial.get(f.key).map(|s| s.trim()).unwrap_or("");
            if spec.changed_only && initial == text {
                continue;
            }
            // An entry the case has, emptied (or set to default): nothing would change it.
            if spec.changed_only && text.is_empty() {
                let how = if spec.id == "control.set" { " (dict.remove does)" } else { "" };
                return Err(format!(
                    "{}: the case has it ({initial}); an empty field doesn't take it out of the file{how}",
                    f.label
                ));
            }
            // OpenFOAM text where a number goes (controlDict): a macro or a directive only.
            let foam_text = spec.changed_only && text.starts_with(['$', '#']);
            let value = match f.kind {
                Kind::Switch => Some(Value::Bool(text != "false")),
                Kind::Flag => (text == "true").then_some(Value::Bool(true)),
                Kind::FlagOn => (text == "false").then_some(Value::Bool(false)),
                _ if text.is_empty() => None,
                // As typed: `7200` stays a whole number, `1e3` a float.
                Kind::Number(_) => match serde_json::from_str::<Value>(text).ok().filter(Value::is_number) {
                    Some(x) => Some(x),
                    None if foam_text => Some(json!(text)),
                    None => return Err(format!("{}: `{text}` isn't a number", f.label)),
                },
                Kind::Count(_) => match text.parse::<u64>() {
                    Ok(n) => Some(json!(n)),
                    Err(_) if foam_text => Some(json!(text)),
                    Err(_) => return Err(format!("{}: `{text}` isn't a whole number", f.label)),
                },
                _ => Some(json!(text)),
            };
            // Nothing in the field: left out, or what the JSON had that the field can't hold
            // (in `extra`), kept.
            if let Some(v) = value {
                out.insert(f.key.to_string(), v);
            }
        }
        for p in &self.passed {
            out.insert(p.clone(), Value::Bool(true));
        }
        // A material's coefficients: none changed, nothing to set.
        if sending && spec.id == "material.set" && !out.contains_key("coefficients") {
            return Err("Coefficients: none changed".to_string());
        }
        // The grass's patches go only with the grass switched on (the command refuses them
        // otherwise).
        if spec.id == "workflow.component"
            && (out.get("component") != Some(&json!("grass")) || out.get("on") == Some(&Value::Bool(false)))
            && !self.extra.contains_key("patches")
        {
            out.remove("patches");
        }
        Ok(Value::Object(out))
    }

    /// The parameters as *Edit as JSON* shows them: what OK sends, and what the form has no
    /// field for as the case has it too (the settings' material library and numerics), to edit
    /// there.
    pub(crate) fn json_view(&self, spec: &Spec) -> Result<Value, String> {
        let mut v = self.params_for(spec, false)?;
        if let Some(o) = v.as_object_mut() {
            for (k, x) in &self.extra {
                // Numbers by name typed since: what was held for the field is given up (as OK
                // gives it up).
                let typed = spec.fields.iter().any(|f| {
                    f.key == k.as_str()
                        && matches!(f.kind, Kind::NumberMap(_))
                        && self.values.get(f.key).is_some_and(|v| v.split(PARTS).any(|p| !p.trim().is_empty()))
                });
                if typed {
                    continue;
                }
                o.entry(k.clone()).or_insert_with(|| x.clone());
            }
        }
        Ok(v)
    }

    /// Fills the fields from `params` (back from the JSON): the keys of fields go in them, the
    /// rest are kept as they are; the parameters passed follow those set `true`.
    /// A value the field can't hold (a flag that isn't `true` or `false`, a list that isn't of
    /// names, a list or a map for a text) is kept as it is with the keys the form has no field
    /// for, and sent so: the command says what is wrong with it. Not a JSON object: an error.
    pub(crate) fn fill(&mut self, spec: &Spec, params: &Value) -> Result<(), String> {
        let Some(map) = params.as_object() else {
            return Err("the parameters are a JSON object: {\"key\": value, …}".to_string());
        };
        let mut extra = map.clone();
        for f in spec.fields {
            let v = extra.remove(f.key);
            let keep = |extra: &mut Map<String, Value>, v: &Value| {
                extra.insert(f.key.to_string(), v.clone());
            };
            match f.kind {
                Kind::Surfaces | Kind::Regions | Kind::Names => {
                    let names: Option<BTreeSet<String>> = match &v {
                        // Names the JSON leaves out: as the card was filled (unchanged, so not
                        // sent); the others none.
                        None if f.kind == Kind::Names => {
                            Some(self.initial_lists.get(f.key).cloned().unwrap_or_default())
                        }
                        None => Some(BTreeSet::new()),
                        Some(Value::Array(a)) => a
                            .iter()
                            .map(|x| {
                                x.as_str().map(|n| n.strip_prefix("constant/triSurface/").unwrap_or(n).to_string())
                            })
                            .collect(),
                        Some(_) => None,
                    };
                    match (names, &v) {
                        (Some(set), _) => {
                            self.lists.insert(f.key, set);
                        }
                        (None, Some(v)) => {
                            self.lists.insert(f.key, BTreeSet::new());
                            keep(&mut extra, v);
                        }
                        (None, None) => {}
                    }
                }
                k if sent_when_changed(k) => {
                    // Left out: as the form was filled (unchanged).
                    let was = self.initial.get(f.key).cloned().unwrap_or_default();
                    // An explicit `null` where there is nothing to take away (a new patch's
                    // role): kept and sent as it is.
                    if v == Some(Value::Null) && was.trim().is_empty() {
                        extra.insert(f.key.to_string(), Value::Null);
                        self.values.insert(f.key, String::new());
                        continue;
                    }
                    let text = match &v {
                        None => Some(was.clone()),
                        Some(v) => grid_text(f.kind, v, &was),
                    };
                    match (text, &v) {
                        (Some(t), _) => {
                            self.values.insert(f.key, t);
                        }
                        (None, Some(v)) => {
                            keep(&mut extra, v);
                            self.values.insert(f.key, String::new());
                        }
                        (None, None) => {}
                    }
                }
                Kind::RegionRows | Kind::MaterialRows | Kind::NumberMap(_) => {
                    let text = match &v {
                        // Left out: as the case has it when only the changed are sent, and numbers
                        // by name (left out as unchanged; null takes them away).
                        None if spec.changed_only || matches!(f.kind, Kind::NumberMap(_)) => {
                            Some(self.initial.get(f.key).cloned().unwrap_or_default())
                        }
                        None => Some(String::new()),
                        Some(v) => grid_text(f.kind, v, ""),
                    };
                    match (text, &v) {
                        (Some(t), _) => {
                            self.values.insert(f.key, t);
                        }
                        (None, Some(v)) => {
                            keep(&mut extra, v);
                            self.values.insert(f.key, String::new());
                        }
                        (None, None) => {}
                    }
                }
                Kind::Numbers(labels) | Kind::Counts(labels) => {
                    let list: Option<Vec<String>> = match &v {
                        None if spec.changed_only => {
                            Some(parts(self.initial.get(f.key).map(String::as_str).unwrap_or(""), labels.len()))
                        }
                        None => Some(Vec::new()),
                        Some(Value::Array(a)) if a.len() == labels.len() && a.iter().all(numeric) => {
                            Some(a.iter().map(as_text).collect())
                        }
                        Some(_) => None,
                    };
                    match list {
                        Some(l) => {
                            self.values.insert(f.key, l.join(&PARTS.to_string()));
                        }
                        None => {
                            if let Some(v) = &v {
                                keep(&mut extra, v);
                            }
                            self.values.insert(f.key, String::new());
                        }
                    }
                }
                Kind::Switch => {
                    let on = match &v {
                        None => true,
                        Some(Value::Bool(b)) => *b,
                        Some(other) => {
                            // Kept and sent as it is (the field left empty), for the command
                            // to refuse by name.
                            keep(&mut extra, other);
                            self.values.insert(f.key, String::new());
                            continue;
                        }
                    };
                    self.values.insert(f.key, on.to_string());
                }
                Kind::FlagOn | Kind::Flag => {
                    let on = match &v {
                        None => f.kind == Kind::FlagOn,
                        Some(Value::Bool(b)) => *b,
                        Some(other) => {
                            keep(&mut extra, other);
                            f.kind == Kind::FlagOn
                        }
                    };
                    let text = match (f.kind, on) {
                        (_, true) => "true",
                        (Kind::FlagOn, false) => "false",
                        _ => "",
                    };
                    self.values.insert(f.key, text.to_string());
                }
                _ => {
                    let text = match &v {
                        Some(v @ (Value::Array(_) | Value::Object(_) | Value::Null)) => {
                            keep(&mut extra, v);
                            String::new()
                        }
                        // A name or a word the field takes as text only (not `true`, not 7).
                        Some(v)
                            if !v.is_string()
                                && match f.kind {
                                    Kind::Pick(_)
                                    | Kind::WorkflowRegion
                                    | Kind::Surface
                                    | Kind::Text(_)
                                    | Kind::File(_) => true,
                                    // A word it offers (a version, 12) as its text; the run
                                    // controls' words read `true` or 7 as their text, as the file
                                    // has them.
                                    Kind::Choice(options) => {
                                        !spec.changed_only && !options.contains(&as_text(v).as_str())
                                    }
                                    _ => false,
                                } =>
                        {
                            keep(&mut extra, v);
                            String::new()
                        }
                        Some(v) => as_text(v),
                        // Left out: as the form had it when changed_only (unchanged), else empty.
                        None if spec.changed_only => self.initial.get(f.key).cloned().unwrap_or_default(),
                        None => String::new(),
                    };
                    self.values.insert(f.key, text);
                }
            }
        }
        self.passed = self.offered.iter().filter(|k| extra.get(*k) == Some(&Value::Bool(true))).cloned().collect();
        for k in &self.passed {
            extra.remove(k);
        }
        self.extra = extra;
        Ok(())
    }

    /// Takes the parameters a refusal names (`pass "replace": true`) that the form has no
    /// field for, to offer them as checkboxes.
    /// One the form has a field for is pointed to instead (`pointed`: its label).
    pub(crate) fn offer(&mut self, spec: &Spec, error: &str) {
        self.pointed.clear();
        for k in offered(error) {
            match spec.fields.iter().find(|f| f.key == k) {
                Some(f) => self.pointed.push(f.label),
                None if !self.offered.contains(&k) => self.offered.push(k),
                None => {}
            }
        }
    }
}

/// The parameters an error tells to pass as `true`: each `"name": true` in it.
pub(crate) fn offered(error: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = error;
    let mut seen = 0usize;
    while let Some(at) = rest.find("\": true") {
        let before = rest.get(..at).unwrap_or("");
        let all_before = error.get(..seen + at).unwrap_or("");
        // Only what follows a `pass`, and not a key of an example's object (`{"found": true}`).
        let told = all_before.to_ascii_lowercase().contains("pass ");
        let braces = all_before.matches('{').count() > all_before.matches('}').count();
        if let Some(open) = before.rfind('"')
            && told
            && !braces
        {
            let name = before.get(open + 1..).unwrap_or("");
            if !name.is_empty()
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !out.iter().any(|o| o == name)
            {
                out.push(name.to_string());
            }
        }
        seen += at + 7;
        rest = rest.get(at + 7..).unwrap_or("");
    }
    out
}

/// What a field asks of the window: a file chosen in the system's dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct FileAsk {
    pub key: &'static str,
    pub extensions: &'static [&'static str],
    /// A directory, in the system's folder dialog.
    pub folder: bool,
}

/// Draws the form's fields; a *Browse…* pressed asks for a file (when the window has a
/// dialog: `browse`).
pub(crate) fn show(
    ui: &mut Ui,
    spec: &Spec,
    form: &mut FormState,
    width: f32,
    browse: bool,
    browse_folder: bool,
) -> Option<FileAsk> {
    let mut ask = None;
    let wide = (width - 120.0).max(120.0);
    egui::Grid::new(("form", spec.id)).num_columns(2).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
        for f in spec.fields {
            match f.kind {
                Kind::Flag | Kind::FlagOn => {
                    ui.label("");
                    let mut on = match form.values.get(f.key) {
                        Some(v) => v == "true",
                        None => f.kind == Kind::FlagOn,
                    };
                    let r = ui.checkbox(&mut on, f.label);
                    if !f.tip.is_empty() {
                        r.on_hover_text(f.tip);
                    }
                    form.values.insert(f.key, if on { "true" } else { "false" }.to_string());
                    if f.kind == Kind::Flag && !on {
                        form.values.insert(f.key, String::new());
                    }
                }
                Kind::Switch => {
                    ui.label("");
                    let mut on = form.values.get(f.key).is_none_or(|v| v != "false");
                    let r = ui.checkbox(&mut on, f.label);
                    // Set only when clicked: left alone, a value from the JSON it can't hold
                    // (kept aside, the field empty) is sent as it is.
                    if r.changed() {
                        form.values.insert(f.key, on.to_string());
                    }
                    if !f.tip.is_empty() {
                        r.on_hover_text(f.tip);
                    }
                }
                Kind::Pick(_) | Kind::Model | Kind::Role(_) | Kind::Partner | Kind::Names => {
                    let label = ui.label(f.label);
                    if !f.tip.is_empty() {
                        label.clone().on_hover_text(f.tip);
                    }
                    let offered = form.options.get(f.key).cloned().unwrap_or_default();
                    match f.kind {
                        Kind::Pick(hint) => {
                            let text = form.values.entry(f.key).or_default();
                            pick(ui, (spec.id, f.key), text, &offered, hint, wide, label.id);
                        }
                        Kind::Model => {
                            let text = form.values.entry(f.key).or_default();
                            pick(ui, (spec.id, f.key), text, &offered, "none", wide, label.id);
                        }
                        Kind::Role(options) => {
                            let text = form.values.entry(f.key).or_default();
                            let shown = if text.is_empty() { "none".to_string() } else { text.clone() };
                            egui::ComboBox::from_id_salt(("role", spec.id, f.key))
                                .selected_text(shown)
                                .width(wide)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(text, String::new(), "none");
                                    for o in options {
                                        ui.selectable_value(text, o.to_string(), *o);
                                    }
                                })
                                .response
                                .labelled_by(label.id);
                        }
                        Kind::Partner => {
                            let patches = form.options.get(PARTNER_PATCHES).cloned().unwrap_or_default();
                            let text = form.values.entry(f.key).or_default();
                            let mut v = parts(text, 2);
                            ui.vertical(|ui| {
                                if let [region, patch] = v.as_mut_slice() {
                                    let half = (wide - 4.0).max(80.0);
                                    pick(ui, (spec.id, "partner-region"), region, &offered, "region", half, label.id);
                                    pick(ui, (spec.id, "partner-patch"), patch, &patches, "patch", half, label.id);
                                }
                            });
                            for p in &mut v {
                                if p.contains(PARTS) {
                                    *p = p.replace(PARTS, "");
                                }
                            }
                            *text =
                                if v.iter().all(String::is_empty) { String::new() } else { v.join(&PARTS.to_string()) };
                        }
                        _ => {
                            // Names: those the card offers, and those ticked it doesn't (from the
                            // JSON), to untick.
                            let set = form.lists.entry(f.key).or_default();
                            let mut all = offered;
                            for n in set.iter() {
                                if !all.contains(n) {
                                    all.push(n.clone());
                                }
                            }
                            let mut clicked = false;
                            ui.vertical(|ui| {
                                if all.is_empty() {
                                    ui.label(RichText::new("none").weak());
                                }
                                egui::ScrollArea::vertical().id_salt(("names", f.key)).max_height(110.0).show(
                                    ui,
                                    |ui| {
                                        for name in &all {
                                            let mut on = set.contains(name);
                                            if ui.checkbox(&mut on, name.as_str()).changed() {
                                                clicked = true;
                                                if on {
                                                    set.insert(name.clone());
                                                } else {
                                                    set.remove(name);
                                                }
                                            }
                                        }
                                    },
                                );
                            });
                            // A tick replaces what the JSON gave that the list couldn't hold.
                            if clicked {
                                form.extra.remove(f.key);
                            }
                        }
                    }
                }
                Kind::RegionRows
                | Kind::MaterialRows
                | Kind::Coefficients
                | Kind::SnappySurfaces
                | Kind::SnappyBoxes => {
                    let label = ui.label(f.label);
                    if !f.tip.is_empty() {
                        label.on_hover_text(f.tip);
                    }
                    let offered = form.options.get(f.key).cloned().unwrap_or_default();
                    // What Edit as JSON gave that a table sent by its changes can't hold: sent
                    // as it is, so the table isn't offered (rows typed would be sent over it,
                    // the entry's other rows taken out).
                    let held = sent_when_changed(f.kind) && form.extra.contains_key(f.key);
                    let text = form.values.entry(f.key).or_default();
                    let cols: Vec<Col<'_>> = match f.kind {
                        Kind::RegionRows => vec![
                            Col::Text("Name", 64.0, "air"),
                            Col::Choice("Kind", 80.0, &["fluid", "solid", "vegetation"]),
                            Col::Text("Materials", 92.0, "name model; …"),
                        ],
                        Kind::MaterialRows => {
                            vec![Col::Text("Cell zone", 90.0, "brick"), Col::Pick("Model", 130.0, &offered)]
                        }
                        Kind::SnappySurfaces => vec![
                            Col::Text("Name", 76.0, "buildings"),
                            Col::Pick("File", 120.0, &form.surfaces),
                            Col::Choice("Mode", 58.0, &["cut", "refine"]),
                            Col::Text("Level", 40.0, ""),
                            Col::Text("Distance", 64.0, ""),
                            Col::Text("Layers", 40.0, ""),
                            Col::Text("Features", 40.0, ""),
                        ],
                        Kind::SnappyBoxes => vec![
                            Col::Text("Name", 70.0, "street"),
                            Col::Text("Min", 96.0, "x y z"),
                            Col::Text("Max", 96.0, "x y z"),
                            Col::Text("Level", 40.0, "2"),
                        ],
                        _ => {
                            vec![Col::Pick("Coefficient", 106.0, &offered), Col::Text("Value", 66.0, "none: out")]
                        }
                    };
                    if held {
                        ui.label(RichText::new("As Edit as JSON gives it: changed there").weak());
                    } else {
                        ui.vertical(|ui| table(ui, (spec.id, f.key), text, &cols));
                    }
                }
                Kind::Axis | Kind::Missing(_) | Kind::Sides(_) => {
                    let label = ui.label(f.label);
                    if !f.tip.is_empty() {
                        label.on_hover_text(f.tip);
                    }
                    let counts = match f.kind {
                        Kind::Missing(axes) => {
                            Some(axes.map(|k| stations(form.values.get(k).map_or("", String::as_str))))
                        }
                        _ => None,
                    };
                    let text = form.values.entry(f.key).or_default();
                    ui.vertical(|ui| match f.kind {
                        Kind::Axis => axis_table(ui, (spec.id, f.key), text),
                        Kind::Missing(_) => missing_blocks(ui, (spec.id, f.key), text, counts.unwrap_or_default()),
                        Kind::Sides(names) => sides(ui, (spec.id, f.key), text, names),
                        _ => {}
                    });
                }
                Kind::Surfaces | Kind::Regions => {
                    let label = ui.label(f.label);
                    if !f.tip.is_empty() {
                        label.on_hover_text(f.tip);
                    }
                    let mut all = if f.kind == Kind::Surfaces { form.surfaces.clone() } else { form.regions.clone() };
                    // Names ticked that the case doesn't list (from the JSON): shown, to untick.
                    for n in form.lists.get(f.key).into_iter().flatten() {
                        if !all.contains(n) {
                            all.push(n.clone());
                        }
                    }
                    ui.vertical(|ui| {
                        if all.is_empty() {
                            ui.label(RichText::new("none in the case").weak());
                        }
                        let set = form.lists.entry(f.key).or_default();
                        egui::ScrollArea::vertical().id_salt(("list", f.key)).max_height(110.0).show(ui, |ui| {
                            for name in &all {
                                let mut on = set.contains(name);
                                let shown = if name.is_empty() { "(single region)" } else { name.as_str() };
                                if ui.checkbox(&mut on, shown).changed() {
                                    if on {
                                        set.insert(name.clone());
                                    } else {
                                        set.remove(name);
                                    }
                                }
                            }
                        });
                    });
                }
                _ => {
                    let label = ui.label(f.label);
                    if !f.tip.is_empty() {
                        label.clone().on_hover_text(f.tip);
                    }
                    let text = form.values.entry(f.key).or_default();
                    match f.kind {
                        Kind::Choice(options) => {
                            // The first empty: the command's default; else one must be chosen.
                            let empty = if options.first() == Some(&"") { "default" } else { "choose…" };
                            let shown = if text.is_empty() { empty.to_string() } else { text.clone() };
                            egui::ComboBox::from_id_salt(("choice", spec.id, f.key))
                                .selected_text(shown)
                                .width(wide)
                                .show_ui(ui, |ui| {
                                    for o in options {
                                        let name = if o.is_empty() { "default" } else { o };
                                        ui.selectable_value(text, o.to_string(), name);
                                    }
                                })
                                .response
                                .labelled_by(label.id);
                        }
                        Kind::WorkflowRegion => {
                            let shown = if text.is_empty() { "choose…".to_string() } else { text.clone() };
                            egui::ComboBox::from_id_salt(("wregion", spec.id, f.key))
                                .selected_text(shown)
                                .width(wide)
                                .show_ui(ui, |ui| {
                                    for s in &form.workflow_regions {
                                        ui.selectable_value(text, s.clone(), s);
                                    }
                                })
                                .response
                                .labelled_by(label.id);
                        }
                        Kind::Numbers(labels) | Kind::Counts(labels) => {
                            let mut v = parts(text, labels.len());
                            egui::Grid::new(("parts", spec.id, f.key)).num_columns(2).spacing(vec2(6.0, 4.0)).show(
                                ui,
                                |ui| {
                                    for (k, (p, name)) in v.iter_mut().zip(labels.iter()).enumerate() {
                                        let l = ui.label(RichText::new(*name).size(12.0));
                                        ui.add(egui::TextEdit::singleline(p).desired_width(56.0)).labelled_by(l.id);
                                        // The parts' separator isn't part of a number.
                                        if p.contains(PARTS) {
                                            *p = p.replace(PARTS, "");
                                        }
                                        if k % 2 == 1 {
                                            ui.end_row();
                                        }
                                    }
                                },
                            );
                            *text = v.join(&PARTS.to_string());
                        }
                        Kind::Surface => {
                            let shown = if text.is_empty() { "choose…".to_string() } else { text.clone() };
                            egui::ComboBox::from_id_salt(("surface", spec.id, f.key))
                                .selected_text(shown)
                                .width(wide)
                                .show_ui(ui, |ui| {
                                    for s in &form.surfaces {
                                        ui.selectable_value(text, s.clone(), s);
                                    }
                                })
                                .response
                                .labelled_by(label.id);
                        }
                        Kind::File(ext) => {
                            ui.horizontal(|ui| {
                                let edit =
                                    egui::TextEdit::singleline(text).desired_width(wide - 74.0).hint_text("path");
                                ui.add(edit).labelled_by(label.id);
                                if ui.add_enabled(browse, egui::Button::new("Browse…")).clicked() {
                                    ask = Some(FileAsk { key: f.key, extensions: ext, folder: false });
                                }
                            });
                        }
                        Kind::Folder => {
                            ui.horizontal(|ui| {
                                let edit = egui::TextEdit::singleline(text)
                                    .desired_width(wide - 74.0)
                                    .hint_text("a directory");
                                ui.add(edit).labelled_by(label.id);
                                if ui.add_enabled(browse_folder, egui::Button::new("Browse…")).clicked() {
                                    ask = Some(FileAsk { key: f.key, extensions: &[], folder: true });
                                }
                            });
                        }
                        Kind::NumberMap(keys) => {
                            let mut v = parts(text, keys.len());
                            egui::Grid::new(("map", spec.id, f.key)).num_columns(2).spacing(vec2(6.0, 4.0)).show(
                                ui,
                                |ui| {
                                    for (p, k) in v.iter_mut().zip(keys.iter()) {
                                        let l = ui.label(RichText::new(*k).size(12.0));
                                        ui.add(egui::TextEdit::singleline(p).desired_width(72.0)).labelled_by(l.id);
                                        if p.contains(PARTS) {
                                            *p = p.replace(PARTS, "");
                                        }
                                        ui.end_row();
                                    }
                                },
                            );
                            *text = if v.iter().all(|x| x.trim().is_empty()) {
                                String::new()
                            } else {
                                v.join(&PARTS.to_string())
                            };
                        }
                        Kind::Text(hint) | Kind::Number(hint) | Kind::Count(hint) | Kind::Words(hint) => {
                            let edit = egui::TextEdit::singleline(text).desired_width(wide).hint_text(hint);
                            ui.add(edit).labelled_by(label.id);
                        }
                        Kind::Flag
                        | Kind::FlagOn
                        | Kind::Surfaces
                        | Kind::Regions
                        | Kind::Axis
                        | Kind::Missing(_)
                        | Kind::Sides(_)
                        | Kind::Pick(_)
                        | Kind::Switch
                        | Kind::Names
                        | Kind::Role(_)
                        | Kind::Model
                        | Kind::Partner
                        | Kind::RegionRows
                        | Kind::MaterialRows
                        | Kind::Coefficients
                        | Kind::SnappySurfaces
                        | Kind::SnappyBoxes => {}
                    }
                }
            }
            ui.end_row();
        }
    });
    ask
}

/// A column of a [`table`]: its header and width, and what its cells take.
enum Col<'a> {
    /// Text, with a hint.
    Text(&'a str, f32, &'a str),
    /// One of these words.
    Choice(&'a str, f32, &'static [&'static str]),
    /// A name typed or picked from these.
    Pick(&'a str, f32, &'a [String]),
}

/// A field's rows as a table: a row a line of `text`, its cells parted by `|`; rows added
/// (*+ Row*) and taken away (*−*).
fn table(ui: &mut Ui, id: (&str, &str), text: &mut String, cols: &[Col<'_>]) {
    let n = cols.len();
    // A long table (counted before any row is made) is edited as text, a row a line.
    let lines = if text.is_empty() { 0 } else { text.matches(ROWS).count() + 1 };
    if lines > TABLE_ROWS {
        let l = ui.label(RichText::new(format!("{lines} rows, a row a line, its cells parted by |")).size(12.0));
        egui::ScrollArea::vertical().id_salt(("table-text", id)).max_height(140.0).show(ui, |ui| {
            ui.add(egui::TextEdit::multiline(text).code_editor().desired_rows(6).desired_width(f32::INFINITY))
                .labelled_by(l.id);
        });
        return;
    }
    let mut rows: Vec<Vec<String>> = if text.is_empty() {
        Vec::new()
    } else {
        text.split(ROWS)
            .map(|r| {
                let mut v: Vec<String> = r.split(PARTS).map(str::to_string).collect();
                v.resize(n, String::new());
                v
            })
            .collect()
    };
    let mut remove = None;
    egui::Grid::new(("table", id)).num_columns(n + 1).spacing(vec2(6.0, 3.0)).show(ui, |ui| {
        let headers: Vec<egui::Id> = cols
            .iter()
            .map(|c| {
                let h = match c {
                    Col::Text(h, ..) | Col::Choice(h, ..) | Col::Pick(h, ..) => *h,
                };
                ui.label(RichText::new(h).size(11.5)).id
            })
            .collect();
        ui.label("");
        ui.end_row();
        for (i, row) in rows.iter_mut().enumerate() {
            for (k, (c, cellv)) in cols.iter().zip(row.iter_mut()).enumerate() {
                let head = headers.get(k).copied().unwrap_or(ui.scope_id());
                match c {
                    Col::Text(_, w, hint) => {
                        // Sized: a grid's cell would give it less than it asks for.
                        ui.add_sized(vec2(*w, 20.0), egui::TextEdit::singleline(cellv).hint_text(*hint))
                            .labelled_by(head);
                    }
                    Col::Choice(_, w, options) => {
                        let shown = if cellv.is_empty() { "choose…".to_string() } else { cellv.clone() };
                        egui::ComboBox::from_id_salt(("table-choice", id.0, id.1, i, k))
                            .selected_text(shown)
                            .width(*w)
                            .show_ui(ui, |ui| {
                                for o in *options {
                                    ui.selectable_value(cellv, o.to_string(), *o);
                                }
                            })
                            .response
                            .labelled_by(head);
                    }
                    Col::Pick(_, w, offered) => {
                        pick(ui, (id.0, &format!("{}-{i}-{k}", id.1)), cellv, offered, "", *w, head);
                    }
                }
                *cellv = cell(cellv);
            }
            if ui.small_button("−").on_hover_text("Take this row away").clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        rows.remove(i);
    }
    if ui.small_button("+ Row").clicked() {
        rows.push(vec![String::new(); n]);
    }
    *text = rows.iter().map(|r| r.join(&PARTS.to_string())).collect::<Vec<_>>().join(&ROWS.to_string());
}

/// A name typed, or picked from `offered` in the menu beside it (*▾*).
fn pick(ui: &mut Ui, id: (&str, &str), text: &mut String, offered: &[String], hint: &str, width: f32, label: egui::Id) {
    ui.horizontal(|ui| {
        // Sized: in a table's cell it would get less than it asks for.
        let edit = egui::TextEdit::singleline(text).hint_text(hint);
        ui.add_sized(vec2((width - 30.0).max(60.0), 20.0), edit).labelled_by(label);
        ui.add_enabled_ui(!offered.is_empty(), |ui| {
            egui::ComboBox::from_id_salt(("pick", id.0, id.1))
                .selected_text("")
                .width(16.0)
                .show_ui(ui, |ui| {
                    for o in offered {
                        if ui.selectable_label(o == text, o).clicked() {
                            text.clone_from(o);
                        }
                    }
                })
                .response
                .on_hover_text("Choose one the case has")
                .labelled_by(label);
        });
    });
}

/// The parts of a missing block's row (`1 1 0`, `1,1,0`).
fn block_parts(row: &str) -> Vec<&str> {
    row.split(|c: char| c == ',' || c.is_whitespace()).filter(|x| !x.is_empty()).collect()
}

/// The number of stations an axis' table gives (its rows not blank).
fn stations(text: &str) -> usize {
    table_row_count(text)
}

/// The rows of a table shown at most, past which it is edited as text.
const TABLE_ROWS: usize = 200;

/// An axis as a table: a row per station, with the cells and grading to the next; rows added
/// and taken away. A longer one as text, a row a line (`station|cells|grading`).
fn axis_table(ui: &mut Ui, id: (&str, &str), text: &mut String) {
    // Counted before any row is made: a long axis is edited as text.
    let lines = if text.is_empty() { 0 } else { text.matches(ROWS).count() + 1 };
    if lines > TABLE_ROWS {
        let l = ui.label(RichText::new(format!("{lines} stations, a row a line: station|cells|grading")).size(12.0));
        egui::ScrollArea::vertical().id_salt(("axis-text", id)).max_height(140.0).show(ui, |ui| {
            ui.add(egui::TextEdit::multiline(text).code_editor().desired_rows(6).desired_width(f32::INFINITY))
                .labelled_by(l.id);
        });
        return;
    }
    let mut rows: Vec<[String; 3]> =
        if text.is_empty() { Vec::new() } else { text.split(ROWS).map(axis_row).collect() };
    let mut remove = None;
    let last = rows.len().saturating_sub(1);
    egui::ScrollArea::vertical().id_salt(("axis", id)).max_height(150.0).show(ui, |ui| {
        egui::Grid::new(("axis-grid", id)).num_columns(4).spacing(vec2(6.0, 3.0)).show(ui, |ui| {
            let hs = ui.label(RichText::new("Station (m)").size(11.5)).id;
            let hc = ui.label(RichText::new("Cells to next").size(11.5)).id;
            let hg = ui
                .label(RichText::new("Grading").size(11.5))
                .on_hover_text("Last cell over first; or sections: fraction cells-fraction expansion; …")
                .id;
            ui.label("");
            ui.end_row();
            for (i, [station, cells, grading]) in rows.iter_mut().enumerate() {
                ui.add(egui::TextEdit::singleline(station).desired_width(64.0)).labelled_by(hs);
                if i < last {
                    ui.add(egui::TextEdit::singleline(cells).desired_width(52.0)).labelled_by(hc);
                    ui.add(egui::TextEdit::singleline(grading).desired_width(84.0).hint_text("1")).labelled_by(hg);
                } else {
                    ui.label("");
                    ui.label("");
                }
                if ui.small_button("−").on_hover_text("Take this station away").clicked() {
                    remove = Some(i);
                }
                for t in [&mut *station, &mut *cells, &mut *grading] {
                    if t.contains([PARTS, ROWS]) {
                        *t = t.replace([PARTS, ROWS], "");
                    }
                }
                ui.end_row();
            }
        });
    });
    if let Some(i) = remove {
        rows.remove(i);
    }
    if ui.small_button("+ Station").on_hover_text("A station after the last").clicked() {
        rows.push(Default::default());
    }
    let joined: Vec<String> =
        rows.iter()
            // A row only of its station (the last) as the station; a blank one kept as its parts,
            // to be typed in (blank rows are sent as none).
            .map(|[a, b, c]| {
                if b.is_empty() && c.is_empty() && !a.is_empty() {
                    a.clone()
                } else {
                    format!("{a}{PARTS}{b}{PARTS}{c}")
                }
            })
            .collect();
    *text = joined.join(&ROWS.to_string());
}

/// The most blocks along x or y shown to tick on a layer; past it, listed only.
const TICK_SIDE: usize = 40;

/// Missing blocks: ticked on a layer of the grid (along z; x across, y up), and listed, a block
/// a line (`i j k`).
fn missing_blocks(ui: &mut Ui, id: (&str, &str), text: &mut String, stations: [usize; 3]) {
    let [nx, ny, nz] = stations.map(|s| s.saturating_sub(1));
    // Each row as `i j k`, however typed.
    let mut list: Vec<String> = text.split(ROWS).map(|r| block_parts(r).join(" ")).filter(|r| !r.is_empty()).collect();
    let ticked: std::collections::HashSet<String> = list.iter().cloned().collect();
    let mut toggle = None;
    if nx > 0 && ny > 0 && nz > 0 && nx <= TICK_SIDE && ny <= TICK_SIDE {
        let layer_id = egui::Id::unique(("missing-layer", id));
        let mut k: usize = ui.data(|d| d.get_temp(layer_id)).unwrap_or(0).min(nz - 1);
        ui.horizontal(|ui| {
            let l = ui.label(RichText::new("Layer k (along z)").size(12.0));
            ui.add(egui::DragValue::new(&mut k).range(0..=nz - 1)).labelled_by(l.id);
            ui.label(RichText::new(format!("of {nz}; x across, y up")).size(12.0).weak());
        });
        ui.data_mut(|d| d.insert_temp(layer_id, k));
        let side = (220.0 / nx.max(ny) as f32).clamp(5.0, 18.0);
        let (rect, response) = ui.allocate_exact_size(vec2(side * nx as f32, side * ny as f32), egui::Sense::click());
        let painter = ui.painter_at(rect);
        let v = ui.visuals();
        let (fill, empty, line) = (v.selection.bg_fill, v.extreme_bg_color, v.widgets.noninteractive.bg_stroke);
        for i in 0..nx {
            for j in 0..ny {
                let at = egui::pos2(rect.min.x + i as f32 * side, rect.max.y - (j + 1) as f32 * side);
                let cell = egui::Rect::from_min_size(at, vec2(side, side));
                let on = ticked.contains(&format!("{i} {j} {k}"));
                painter.rect_filled(cell.shrink(0.5), 0.0, if on { fill } else { empty });
                painter.rect_stroke(cell, 0.0, line, egui::StrokeKind::Inside);
            }
        }
        let block = |p: egui::Pos2| {
            let i = ((p.x - rect.min.x) / side).floor();
            let j = ((rect.max.y - p.y) / side).floor();
            (i >= 0.0 && j >= 0.0 && (i as usize) < nx && (j as usize) < ny).then_some((i as usize, j as usize))
        };
        if let Some((i, j)) = response.hover_pos().and_then(block) {
            response.clone().on_hover_text(format!("block {i} {j} {k}"));
        }
        if response.clicked()
            && let Some((i, j)) = response.interact_pointer_pos().and_then(block)
        {
            toggle = Some(format!("{i} {j} {k}"));
        }
    } else if nx > TICK_SIDE || ny > TICK_SIDE {
        ui.label(RichText::new(format!("{nx} × {ny} blocks a layer: listed below")).size(12.0).weak());
    }
    if let Some(b) = toggle {
        // Every row of the block taken away (however typed), or the block added.
        let before = list.len();
        list.retain(|x| *x != b);
        if list.len() == before {
            list.push(b);
        }
        *text = list.join(&ROWS.to_string());
    }
    egui::CollapsingHeader::new(RichText::new(format!("{} missing, as a list", list.len())).size(12.0))
        .id_salt(("missing-list", id))
        .show(ui, |ui| {
            let l = ui.label(RichText::new("A block a line: i j k").size(11.5));
            egui::ScrollArea::vertical().id_salt(("missing-text", id)).max_height(120.0).show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(text)
                        .code_editor()
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .hint_text("i j k, a block a line"),
                )
                .labelled_by(l.id);
            });
        });
}

/// What each side is, for its label.
fn side_hint(name: &str) -> &'static str {
    match name {
        "west" => "x min",
        "east" => "x max",
        "south" => "y min",
        "north" => "y max",
        "ground" => "z min",
        "top" => "z max",
        "missing" => "around the missing blocks",
        _ => "",
    }
}

/// A patch for each side: a name each; empty: none (its faces to blockMesh's own).
fn sides(ui: &mut Ui, id: (&str, &str), text: &mut String, names: &[&str]) {
    let mut v = parts(text, names.len());
    egui::Grid::new(("sides", id)).num_columns(2).spacing(vec2(6.0, 3.0)).show(ui, |ui| {
        for (p, name) in v.iter_mut().zip(names) {
            let l = ui.label(RichText::new(*name).size(12.0)).on_hover_text(side_hint(name));
            ui.add(egui::TextEdit::singleline(p).desired_width(120.0).hint_text(side_hint(name))).labelled_by(l.id);
            if p.contains([PARTS, ROWS]) {
                *p = p.replace([PARTS, ROWS], "");
            }
            ui.end_row();
        }
    });
    *text = v.join(&PARTS.to_string());
}

/// Draws the parameters a refusal offered, as checkboxes.
pub(crate) fn show_offered(ui: &mut Ui, form: &mut FormState) {
    for label in &form.pointed {
        ui.label(format!("To go on: tick “{label}” above."));
    }
    let offered = form.offered.clone();
    for k in offered {
        let mut on = form.passed.contains(&k);
        if ui.checkbox(&mut on, format!("Pass {k}, as the message says")).changed() {
            if on {
                form.passed.insert(k);
            } else {
                form.passed.remove(&k);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_form_sends_what_is_filled_in() {
        let spec = spec("geometry.import").unwrap();
        let mut f = FormState::default();
        f.values.insert("path", " /tmp/a.stl ".to_string());
        f.values.insert("scale", "0.001".to_string());
        f.values.insert("replace", String::new());
        assert_eq!(f.params(spec).unwrap(), json!({"path": "/tmp/a.stl", "scale": 0.001}));
        f.values.insert("replace", "true".to_string());
        assert_eq!(f.params(spec).unwrap()["replace"], json!(true));
        f.values.insert("scale", "a lot".to_string());
        assert!(f.params(spec).unwrap_err().contains("Scale: `a lot` isn't a number"));
    }

    #[test]
    fn run_controls_send_only_what_changed() {
        let spec = spec("control.set").unwrap();
        let mut start = BTreeMap::new();
        start.insert("endTime", "3600".to_string());
        start.insert("deltaT", "$dt".to_string());
        let mut f = FormState::filled(start);
        assert_eq!(f.params(spec).unwrap(), json!({}));
        f.values.insert("endTime", "7200".to_string());
        f.values.insert("writeFormat", "binary".to_string());
        assert_eq!(f.params(spec).unwrap(), json!({"endTime": 7200, "writeFormat": "binary"}));
        // OpenFOAM text where a number goes: a macro or a directive, sent as text; else refused.
        f.values.insert("deltaT", "#calc \"1/2\"".to_string());
        assert_eq!(f.params(spec).unwrap()["deltaT"], json!("#calc \"1/2\""));
        for bad in ["1,5", "3600 s", "72OO"] {
            f.values.insert("deltaT", bad.to_string());
            assert!(f.params(spec).unwrap_err().contains("isn't a number"), "{bad}");
        }
        f.values.insert("deltaT", "$dt".to_string());
        f.values.insert("writePrecision", "6.5".to_string());
        assert!(f.params(spec).unwrap_err().contains("isn't a whole number"));
        f.values.insert("writePrecision", String::new());
        // JSON a number field can't hold: sent as it is (the command refuses it by name).
        let mut g = FormState::filled(BTreeMap::from([("deltaT", "60".to_string())]));
        g.fill(spec, &json!({"deltaT": null, "endTime": [1]})).unwrap();
        assert_eq!(g.params(spec).unwrap(), json!({"deltaT": null, "endTime": [1]}));
        // An entry the case has, emptied: said, not sent as nothing.
        f.values.insert("endTime", String::new());
        assert!(f.params(spec).unwrap_err().contains("dict.remove"));
    }

    #[test]
    fn defaults_on_are_sent_when_turned_off_and_lists_when_ticked() {
        let spec = spec("scene.snapshot").unwrap();
        let mut f = FormState::default();
        f.fill(spec, &json!({})).unwrap();
        assert_eq!(f.params(spec).unwrap(), json!({}));
        f.values.insert("grid", "false".to_string());
        f.lists.entry("regions").or_default().insert("air".to_string());
        assert_eq!(f.params(spec).unwrap(), json!({"grid": false, "regions": ["air"]}));
    }

    #[test]
    fn json_and_form_go_both_ways_keeping_what_the_form_lacks() {
        let spec = spec("scene.snapshot").unwrap();
        let mut f = FormState::default();
        let p = json!({"view": "top", "dark": false, "cuts": [{"region": "air", "found": true}], "regions": ["air"]});
        f.fill(spec, &p).unwrap();
        assert_eq!(f.values.get("view").map(String::as_str), Some("top"));
        assert!(f.extra.contains_key("cuts"));
        assert_eq!(f.params(spec).unwrap(), p);
        // What a field can't hold is kept, and sent as it is; not an object: refused.
        let odd = json!({"edges": "yes", "regions": "air", "zoom": [1, 2]});
        f.fill(spec, &odd).unwrap();
        assert_eq!(f.params(spec).unwrap(), odd);
        assert!(f.fill(spec, &json!([])).is_err());
        // A surface named with its directory goes into the list by its file name.
        f.fill(spec, &json!({"surfaces": ["constant/triSurface/b.stl"]})).unwrap();
        assert_eq!(f.params(spec).unwrap()["surfaces"], json!(["b.stl"]));
    }

    #[test]
    fn a_refusal_offers_the_parameters_it_names() {
        let e = "mesh.box: region air has blocks …: pass \"reshape\": true to replace …; or \"replace\": true, \"reshape\": true";
        assert_eq!(offered(e), ["reshape", "replace"]);
        // Not a key of an example, nor without a pass.
        assert!(offered("cuts: [{\"region\", \"found\": true}, …]: pass one").is_empty());
        assert!(offered("{\"found\": true} is what it takes").is_empty());
        let spec = spec("geometry.import").unwrap();
        let mut f = FormState::default();
        // replace has a field of its own: pointed to, not offered again.
        f.offer(spec, "pass \"replace\": true or \"dropSettings\": true");
        assert_eq!(f.offered, ["dropSettings"]);
        assert_eq!(f.pointed, ["Replace a surface of that name"]);
        f.passed.insert("dropSettings".to_string());
        assert_eq!(f.params(spec).unwrap()["dropSettings"], json!(true));
        // Back from JSON: the offered one ticked as the JSON has it.
        f.fill(spec, &json!({"dropSettings": false})).unwrap();
        assert!(f.passed.is_empty());
        assert_eq!(f.extra.get("dropSettings"), Some(&json!(false)));
    }

    #[test]
    fn a_snappy_table_keeps_as_json_what_its_rows_cant_hold() {
        // A name its trimmed cells would change, a key that isn't a column: kept as JSON.
        assert_eq!(grid_text(Kind::SnappySurfaces, &json!({" b": {"mode": "cut"}}), ""), None);
        assert_eq!(grid_text(Kind::SnappySurfaces, &json!({"b": {"role": "ground"}}), ""), None);
        // A padded file or mode the trimmed cell would send changed: kept as JSON.
        assert_eq!(grid_text(Kind::SnappySurfaces, &json!({"b": {"file": " c.stl "}}), "b|b.stl|cut|||| "), None);
        assert_eq!(grid_text(Kind::SnappySurfaces, &json!({"b": {"mode": "cut "}}), ""), None);
        // A box's level of two numbers (a surface's is): kept as JSON, for the command.
        let street = json!({"s": {"min": [0, 0, 0], "max": [1, 1, 1], "level": [2, 3]}});
        assert_eq!(grid_text(Kind::SnappyBoxes, &street, ""), None);
        // A change to a row the table doesn't have (an entry it can't show): kept as JSON.
        assert_eq!(grid_text(Kind::SnappyBoxes, &json!({"s": {"level": 3}}), ""), None);
        assert_eq!(grid_text(Kind::SnappySurfaces, &json!({"t": {"level": [2, 3]}}), ""), None);
        assert_eq!(
            grid_text(Kind::SnappySurfaces, &json!({"b": {"mode": "cut", "level": [1, 2]}}), "").as_deref(),
            Some("b||cut|1 2|||")
        );
        // A cell's error says what the column takes.
        assert_eq!(snappy_cell_json("layers", "2 3").unwrap_err(), "layers `2 3` is a whole number");
        assert_eq!(snappy_cell_json("level", "1 2 3").unwrap_err(), "level `1 2 3` is one or two whole numbers");
        assert_eq!(snappy_cell_json("layers", "2,").unwrap(), json!(2));
        // An empty file is `<name>.stl`: emptied from it, or left empty over it, unchanged.
        let spec = spec("mesh.snappy").unwrap();
        let field = spec.fields.iter().find(|f| f.key == "surfaces").unwrap();
        assert_eq!(grid_json(field, "b||cut|1 2|||", "b|b.stl|cut|1 2|||").unwrap(), None);
        assert_eq!(grid_json(field, "b|b.stl|cut|1 2|||", "b||cut|1 2|||").unwrap(), None);
        assert_eq!(
            grid_json(field, "b||cut|1 2|||", "b|c.stl|cut|1 2|||").unwrap(),
            Some(json!({"b": {"file": null}}))
        );
    }

    #[test]
    fn a_snappy_forms_surfaces_go_as_json() {
        let spec = spec("mesh.snappy").unwrap();
        let mut f = FormState::default();
        let p = json!({
            "region": "air",
            "inside": [1, 2, 5],
            "firstLayer": 0.15,
            "surfaces": {"buildings": {"mode": "cut", "level": [2, 3]}},
            "boxes": {"street": null},
        });
        f.fill(spec, &p).unwrap();
        assert_eq!(f.params(spec).unwrap(), p);
        // The inside point is three numbers, or none (the region's).
        f.values.insert("inside", "1|2|".to_string());
        assert!(f.params(spec).unwrap_err().contains("Inside point: give all 3"));
        f.values.insert("inside", String::new());
        assert!(f.params(spec).unwrap().get("inside").is_none());
        // Taken out: only the region goes.
        f.values.insert("remove", "true".to_string());
        assert_eq!(f.params(spec).unwrap(), json!({"region": "air", "remove": true}));
    }

    #[test]
    fn a_boxs_margins_and_cells_are_lists() {
        let spec = spec("mesh.box").unwrap();
        let mut f = FormState::default();
        f.fill(spec, &json!({"region": "air", "margin": [1, 2, 3, 4, 0, 6], "cellSize": 2})).unwrap();
        assert_eq!(f.params(spec).unwrap(), json!({"region": "air", "margin": [1, 2, 3, 4, 0, 6], "cellSize": 2}));
        f.values.insert("cells", "10|20|".to_string());
        assert!(f.params(spec).unwrap_err().contains("Cells: give all 3"));
        f.values.insert("cells", "10|20|x".to_string());
        assert!(f.params(spec).unwrap_err().contains("(z): `x`"));
        f.values.insert("cells", "10|20|30".to_string());
        assert_eq!(f.params(spec).unwrap()["cells"], json!([10, 20, 30]));
        // One margin for all (JSON only): kept and sent as it is.
        f.fill(spec, &json!({"margin": 50})).unwrap();
        assert_eq!(f.params(spec).unwrap()["margin"], json!(50));
    }

    #[test]
    fn a_grids_axes_missing_blocks_and_sides_are_sent_when_changed() {
        let spec = spec("mesh.block").unwrap();
        // Filled from a region's grid: as JSON, the same back; unchanged, left out.
        let had = json!({
            "x": [0, [7, 0.5], 200, [10, [[0.5, 0.5, 13.9], [0.5, 0.5, 0.072]]], 590],
            "missing": [[1, 1, 0], [2, 0, 3]],
            "patches": {"west": "inlet", "ground": "ground"},
        });
        let mut f = FormState::default();
        for k in ["x", "missing", "patches"] {
            let field = spec.fields.iter().find(|x| x.key == k).unwrap();
            f.values.insert(field.key, grid_text(field.kind, &had[k], "").unwrap());
        }
        assert_eq!(f.values["x"], "0|7|0.5\n200|10|0.5 0.5 13.9; 0.5 0.5 0.072\n590");
        assert_eq!(f.values["patches"], "inlet||||ground||");
        f.values.insert("region", "air".into());
        f.initial = f.values.clone();
        assert_eq!(f.params(spec).unwrap(), json!({"region": "air"}));
        assert!(!f.typed());
        // A station changed: the whole axis sent; a grading left blank is 1.
        f.values.insert("x", "0|7|0.5\n200|10|\n600".into());
        assert_eq!(f.params(spec).unwrap()["x"], json!([0, [7, 0.5], 200, [10, 1], 600]));
        assert!(f.typed());
        // A side renamed and one emptied: only those, the emptied one as null.
        f.values.insert("patches", "inflow||||||buildings".into());
        assert_eq!(
            f.params(spec).unwrap()["patches"],
            json!({"west": "inflow", "ground": null, "missing": "buildings"})
        );
        // Every missing block taken away: an empty list.
        f.values.insert("missing", " \n".into());
        assert_eq!(f.params(spec).unwrap()["missing"], json!([]));
        // What isn't what the field takes: said by row.
        f.values.insert("x", "0|7|0.5\nfar|10|1\n600".into());
        assert!(f.params(spec).unwrap_err().contains("x (row 2): the station `far`"));
        f.values.insert("x", "0|seven|1\n600".into());
        assert!(f.params(spec).unwrap_err().contains("aren't a whole number"));
        f.values.insert("x", "0|7|1 2\n600".into());
        assert!(f.params(spec).unwrap_err().contains("the grading `1 2`"));
        f.values.insert("x", String::new());
        assert!(f.params(spec).unwrap_err().contains("isn't taken away"));
        f.values.insert("x", "0|7|1|9\n600".into());
        assert!(f.params(spec).unwrap_err().contains("more than station|cells|grading"));
        // Sections typed with tabs or commas; a block with commas.
        f.values.insert("x", "0|7|0.5\t0.5\t2;0.5,0.5,1\n600".into());
        assert_eq!(f.params(spec).unwrap()["x"], json!([0, [7, [[0.5, 0.5, 2], [0.5, 0.5, 1]]], 600]));
        f.values.insert("missing", "1,1,0".into());
        assert_eq!(f.params(spec).unwrap()["missing"], json!([[1, 1, 0]]));
        f.values.insert("x", f.initial["x"].clone());
        f.values.insert("missing", "1 1".into());
        assert!(f.params(spec).unwrap_err().contains("`1 1` isn't a block"));
        // Back from JSON: a key left out stays as filled; patches merge over it; what the
        // fields can't hold is kept and sent as it is.
        f.fill(spec, &json!({"region": "air", "patches": {"top": "sky"}, "y": "bad", "types": {"sky": "patch"}}))
            .unwrap();
        assert_eq!(f.values["missing"], f.initial["missing"]);
        assert_eq!(f.values["patches"], "inlet||||ground|sky|");
        assert_eq!(
            f.params(spec).unwrap(),
            json!({"region": "air", "patches": {"top": "sky"}, "y": "bad", "types": {"sky": "patch"}})
        );
    }

    #[test]
    fn a_role_a_model_and_a_partner_are_sent_when_changed_and_taken_away_when_emptied() {
        let spec = spec("workflow.patch").unwrap();
        let mut f = FormState::default();
        for (k, v) in [("region", "air"), ("patch", "ground"), ("role", "ground"), ("partner", "")] {
            f.values.insert(k, v.to_string());
        }
        f.initial = f.values.clone();
        assert_eq!(f.params(spec).unwrap(), json!({"region": "air", "patch": "ground"}));
        f.values.insert("role", "coupled".into());
        f.values.insert("partner", "street|street_to_air".into());
        assert_eq!(
            f.params(spec).unwrap(),
            json!({"region": "air", "patch": "ground", "role": "coupled", "partner": {"region": "street", "patch": "street_to_air"}})
        );
        // Emptied: taken away; half a partner: said.
        f.initial = f.values.clone();
        f.values.insert("role", String::new());
        f.values.insert("partner", String::new());
        assert_eq!(f.params(spec).unwrap(), json!({"region": "air", "patch": "ground", "role": null, "partner": null}));
        f.values.insert("partner", "street|".into());
        assert!(f.params(spec).unwrap_err().contains("give the region and the patch"));
        // Back from JSON: null and an object go in; a partner of another shape is kept as it is.
        f.fill(spec, &json!({"region": "air", "patch": "ground", "partner": null, "role": "top"})).unwrap();
        assert_eq!(f.values["partner"], "");
        assert_eq!(f.values["role"], "top");
        f.fill(spec, &json!({"region": "air", "patch": "ground", "partner": ["street"]})).unwrap();
        assert_eq!(f.params(spec).unwrap()["partner"], json!(["street"]));
        // The patches it is made of: a list apart by spaces, sent when changed; emptied: null.
        let mut f = FormState::default();
        f.fill(spec, &json!({"region": "air", "patch": "buildings", "from": ["defaultFaces", "region1_to_.*"]}))
            .unwrap();
        assert_eq!(f.values["from"], "defaultFaces region1_to_.*");
        f.initial = f.values.clone();
        assert_eq!(f.params(spec).unwrap(), json!({"region": "air", "patch": "buildings"}));
        f.values.insert("from", "  defaultFaces   region1_to_.* ".into());
        assert_eq!(f.params(spec).unwrap(), json!({"region": "air", "patch": "buildings"}));
        f.values.insert("from", "defaultFaces other".into());
        assert_eq!(f.params(spec).unwrap()["from"], json!(["defaultFaces", "other"]));
        f.values.insert("from", " ".into());
        assert_eq!(f.params(spec).unwrap()["from"], Value::Null);
        f.fill(spec, &json!({"region": "air", "patch": "buildings", "from": null})).unwrap();
        assert_eq!(f.values["from"], "");
        // A switch is sent either way; names ticked as a list.
        let spec = super::spec("workflow.component").unwrap();
        let mut c = FormState::default();
        c.fill(spec, &json!({"component": "grass"})).unwrap();
        assert_eq!(c.params(spec).unwrap(), json!({"component": "grass", "on": true}));
        c.lists.entry("patches").or_default().insert("ground".into());
        assert_eq!(c.params(spec).unwrap(), json!({"component": "grass", "on": true, "patches": ["ground"]}));
        // Left out of the JSON: as the card was filled, not emptied.
        c.initial_lists.insert("patches", c.lists["patches"].clone());
        c.fill(spec, &json!({"component": "grass", "on": true})).unwrap();
        assert!(c.params(spec).unwrap().get("patches").is_none());
        c.lists.entry("patches").or_default().insert("ground".into());
        // Off, or another component: the grass's patches aren't sent.
        c.values.insert("on", "false".into());
        assert_eq!(c.params(spec).unwrap(), json!({"component": "grass", "on": false}));
        c.values.insert("on", "true".into());
        c.values.insert("component", "blending".into());
        assert_eq!(c.params(spec).unwrap(), json!({"component": "blending", "on": true}));
        // All unticked from those the case had: `[]`, so the file's are taken away.
        c.values.insert("component", "grass".into());
        c.initial_lists.insert("patches", c.lists["patches"].clone());
        assert!(c.params(spec).unwrap().get("patches").is_none(), "unchanged: left out");
        c.lists.insert("patches", BTreeSet::new());
        assert_eq!(c.params(spec).unwrap()["patches"], json!([]));
        c.values.insert("component", "grass".into());
        // A bad `on` from the JSON is sent as it is, for the command to refuse; ticked, the box wins.
        c.fill(spec, &json!({"component": "grass", "on": "off"})).unwrap();
        assert_eq!(c.params(spec).unwrap()["on"], json!("off"));
        c.values.insert("on", "false".into());
        assert_eq!(c.params(spec).unwrap()["on"], json!(false));
        // An explicit null for a new patch's role (nothing to take away) is sent as it is; a
        // name that isn't text (`true`) is kept for the command to refuse.
        let spec = super::spec("workflow.patch").unwrap();
        let mut n = FormState::default();
        n.fill(spec, &json!({"region": "air", "patch": "new", "role": null})).unwrap();
        assert_eq!(n.params(spec).unwrap(), json!({"region": "air", "patch": "new", "role": null}));
        let spec = super::spec("workflow.region").unwrap();
        let mut b = FormState::default();
        b.fill(spec, &json!({"region": true, "kind": "fluid"})).unwrap();
        assert_eq!(b.params(spec).unwrap()["region"], json!(true));
        // Taking out sends only what names it, whatever else the form was filled with, and
        // what it doesn't send isn't read (a bad station).
        let blocks = super::spec("mesh.block").unwrap();
        let mut g = FormState::default();
        g.values.insert("region", "air".into());
        g.values.insert("x", "0|1|1\nfar".into());
        g.values.insert("remove", "true".into());
        assert_eq!(g.params(blocks).unwrap(), json!({"region": "air", "remove": true}));
        let spec = super::spec("workflow.region").unwrap();
        let mut r = FormState::default();
        r.fill(spec, &json!({"region": "street", "kind": "solid"})).unwrap();
        r.values.insert("remove", "true".into());
        assert_eq!(r.params(spec).unwrap(), json!({"region": "street", "remove": true}));
        let spec = super::spec("workflow.material").unwrap();
        let mut m = FormState::default();
        m.fill(spec, &json!({"region": "street", "material": "brick", "model": "HamstadBrick", "remove": true}))
            .unwrap();
        assert_eq!(m.params(spec).unwrap(), json!({"region": "street", "material": "brick", "remove": true}));
        // The zone card names its zone, whatever its cells hold.
        let spec = super::spec("workflow.zone").unwrap();
        let mut z = FormState::default();
        z.fill(spec, &json!({"region": "air", "zone": "trees", "min": [0, 0, 0], "max": [1, 1, 1], "remove": true}))
            .unwrap();
        assert_eq!(z.params(spec).unwrap(), json!({"region": "air", "zone": "trees", "remove": true}));
        // The split card's zone isn't what it takes out.
        let spec = super::spec("mesh.split").unwrap();
        if spec.fields.iter().any(|f| f.key == "remove") {
            let mut sp = FormState::default();
            sp.fill(spec, &json!({"region": "vegetation", "zone": "trees", "remove": true})).unwrap();
            assert_eq!(sp.params(spec).unwrap().get("zone"), None);
        }
    }

    #[test]
    fn a_new_cases_regions_a_regions_materials_and_coefficients_as_tables() {
        // A new case: its regions as rows, a solid's materials in the row.
        let spec = spec("case.new").unwrap();
        let mut f = FormState::default();
        let p = json!({"path": "/tmp/x", "version": 12, "regions": [{"name": "air", "kind": "fluid"}, {"name": "street", "kind": "solid", "materials": [{"name": "soil", "model": "Soil"}]}]});
        f.fill(spec, &p).unwrap();
        assert_eq!(f.values["version"], "12", "a word it offers, shown");
        assert_eq!(f.values["regions"], "air|fluid|\nstreet|solid|soil Soil");
        assert_eq!(
            f.params(spec).unwrap(),
            json!({"path": "/tmp/x", "version": "12", "regions": [{"name": "air", "kind": "fluid"}, {"name": "street", "kind": "solid", "materials": [{"name": "soil", "model": "Soil"}]}]})
        );
        f.values.insert("regions", "air|fluid|\n|solid|".into());
        assert!(f.params(spec).unwrap_err().contains("a row without its name"));
        f.values.insert("regions", "street|solid|soil Soil extra".into());
        assert!(f.params(spec).unwrap_err().contains("isn't a material `name model`"));
        // A region's materials.
        let spec = super::spec("region.add").unwrap();
        let mut r = FormState::default();
        r.fill(
            spec,
            &json!({"region": "wall", "kind": "solid", "materials": [{"name": "brick", "model": "Hamstad5Brick"}]}),
        )
        .unwrap();
        assert_eq!(r.values["materials"], "brick|Hamstad5Brick");
        r.values.insert("materials", "brick|Hamstad5Brick\nplaster|".into());
        assert!(r.params(spec).unwrap_err().contains("(plaster): give its model"));
        // A material's coefficients: only those changed, a row taken away or emptied as null.
        let spec = super::spec("material.set").unwrap();
        let mut c = FormState::default();
        for (k, v) in [("region", "street"), ("material", "soil"), ("coefficients", "rho|1600\ncap|850\nmu|3")] {
            c.values.insert(k, v.to_string());
        }
        c.initial = c.values.clone();
        assert!(c.params(spec).unwrap_err().contains("none changed"));
        assert_eq!(c.json_view(spec).unwrap(), json!({"region": "street", "material": "soil"}), "the JSON view opens");
        c.values.insert("coefficients", "rho|1700\ncap|\nwcap|2".into());
        assert_eq!(c.params(spec).unwrap()["coefficients"], json!({"rho": 1700, "cap": null, "wcap": 2, "mu": null}));
        c.values.insert("coefficients", "rho|1600\nrho|1700".into());
        assert!(c.params(spec).unwrap_err().contains("rho is given twice"));
        c.values.insert("coefficients", "rho|lots".into());
        assert!(c.params(spec).unwrap_err().contains("(rho): `lots` isn't a number"));
        // Back from JSON: its keys over what the card was filled with.
        c.fill(spec, &json!({"region": "street", "material": "soil", "coefficients": {"rho": 1800, "mu": null}}))
            .unwrap();
        assert_eq!(c.values["coefficients"], "rho|1800\ncap|850");
        // The settings: as the case has them (text), only those changed sent; what the form
        // has no field for, sent only when changed.
        let spec = super::spec("workflow.settings").unwrap();
        let mut g = FormState::default();
        let had = json!({"deltaT": "1800", "temperatureLimit": ["283.15", "370"], "blending": {"dampingThickness": "60", "alphaCoeffU": "0.3", "alphaCoeffT": "0.3"}, "numerics": {"fluid": {"SIMPLE": {"nNonOrthogonalCorrectors": "1"}}}});
        g.fill(spec, &had).unwrap();
        g.initial = g.values.clone();
        g.initial_extra = g.extra.clone();
        assert_eq!(g.params(spec).unwrap(), json!({}));
        g.values.insert("deltaT", "900".into());
        g.values.insert("temperatureLimit", "283.15|380".into());
        g.values.insert("blending", "50|0.3|0.3".into());
        assert_eq!(
            g.params(spec).unwrap(),
            json!({"deltaT": 900, "temperatureLimit": [283.15, 380], "blending": {"dampingThickness": 50, "alphaCoeffU": 0.3, "alphaCoeffT": 0.3}})
        );
        // Blending: all three or none.
        g.values.insert("blending", "50||0.3".into());
        assert!(g.params(spec).unwrap_err().contains("give all 3"));
        g.values.insert("blending", g.initial["blending"].clone());
        // The JSON view shows the numerics as the case has them, to edit; back from it, what it
        // leaves out stays as the case has it.
        assert!(g.json_view(spec).unwrap().get("numerics").is_some());
        g.fill(spec, &json!({"deltaT": 900})).unwrap();
        assert_eq!(g.values["temperatureLimit"], g.initial["temperatureLimit"]);
        assert_eq!(g.values["blending"], g.initial["blending"]);
        g.extra.insert("numerics".into(), json!({"fluid": {}}));
        assert_eq!(g.params(spec).unwrap()["numerics"], json!({"fluid": {}}));
        // A table typed in, put over the case changed meanwhile: rows not typed follow it, the
        // typed one stays, one taken away stays away.
        assert_eq!(
            merge_rows("rho|1700\ncap|850", "rho|1600\ncap|850\nmu|3", "rho|1600\ncap|900\nmu|3\nwcap|2", 2),
            "rho|1700\ncap|900\nwcap|2"
        );
        // Objects entry by entry: the one changed stays, the others follow the case.
        let had = json!({"fluid": {"SIMPLE": {"n": "1"}, "relax": {"U": "0.3"}}});
        let typed = json!({"fluid": {"SIMPLE": {"n": "2"}, "relax": {"U": "0.3"}}});
        let now = json!({"fluid": {"SIMPLE": {"n": "1"}, "relax": {"U": "0.5"}}});
        assert_eq!(
            merge_json(Some(&typed), Some(&had), Some(&now)),
            Some(json!({"fluid": {"SIMPLE": {"n": "2"}, "relax": {"U": "0.5"}}}))
        );
        assert_eq!(merge_json(Some(&had), Some(&had), None), None, "gone with the case");
        assert_eq!(merge_json(None, Some(&had), Some(&now)), None, "taken away by the user");
        // A row typed over that the case took away meanwhile: kept.
        assert_eq!(merge_rows("rho|1600\nmu|5", "rho|1600\nmu|3", "rho|1600", 2), "rho|1600\nmu|5");
        // A row added that the case gained meanwhile: the user's value.
        assert_eq!(merge_rows("rho|1600\nwcap|5", "rho|1600", "rho|1600\nwcap|2", 2), "rho|1600\nwcap|5");
        // A row of several cells typed over: the cells typed stay, the others follow the case.
        assert_eq!(merge_rows("b|cut|2 3|3", "b|cut|2 3|2", "b|cut|4 4|2", 4), "b|cut|4 4|3");
        // A snappy cell retyped to the same value follows the case as well.
        assert_eq!(
            merge_snappy_rows(Kind::SnappySurfaces, "b|b.stl|cut|2, 3|||", "b|b.stl|cut|2 3|||", "b|b.stl|cut|4 4|||"),
            "b|b.stl|cut|4 4|||"
        );
        // An emptied file is `<name>.stl` here too: another command's file is followed, not
        // sent back to the default.
        assert_eq!(
            merge_snappy_rows(Kind::SnappySurfaces, "b||cut|2 3|||", "b|b.stl|cut|2 3|||", "b|c.stl|cut|2 3|||"),
            "b|c.stl|cut|2 3|||"
        );
        // A row only retyped to the same that the case took away meanwhile: gone with it, not
        // sent back as a new surface.
        assert_eq!(merge_snappy_rows(Kind::SnappySurfaces, "b|b.stl|cut|2, 3|||", "b|b.stl|cut|2 3|||", ""), "");
        // A name typed twice: the first merged (it follows the case, or goes with it), the
        // others kept as typed, for OK to refuse.
        let twice = "s|0 0 0|1 1 1|1\ns|0 0 0|2 2 2|1\nt|0 0 0|1 1 1|1";
        let was = "s|0 0 0|1 1 1|1\nt|0 0 0|1 1 1|1";
        assert_eq!(merge_snappy_rows(Kind::SnappyBoxes, twice, was, ""), "s|0 0 0|2 2 2|1");
        assert_eq!(
            merge_snappy_rows(Kind::SnappyBoxes, twice, was, "s|0 0 0|1 1 1|2\nt|0 0 0|1 1 1|1"),
            "s|0 0 0|1 1 1|2\nt|0 0 0|1 1 1|1\ns|0 0 0|2 2 2|1"
        );
        // Its first gone with the case: a copy as it was filled goes too, one typed over stays.
        let copy = "s|0 0 0|1 1 1|1\ns|0 0 0|1 1 1|1";
        assert_eq!(merge_snappy_rows(Kind::SnappyBoxes, copy, "s|0 0 0|1 1 1|1", ""), "");
        // The coefficients: with the material gone, only the rows typed over or added stay; a
        // row added empty (taken out) that the file gained stays empty.
        assert_eq!(merge_rows("rho|1600\nmu|5\nwcap|2", "rho|1600\nmu|3", "", 2), "mu|5\nwcap|2");
        assert_eq!(merge_rows("rho|1600\nwcap|", "rho|1600", "rho|1600\nwcap|2", 2), "rho|1600\nwcap|");
        // A box's level of two numbers isn't its one (refused at OK, not taken as unchanged).
        assert!(!same_snappy(Kind::SnappyBoxes, "level", "s", "2 2", "2"));
        assert!(same_snappy(Kind::SnappySurfaces, "level", "s", "2 2", "2"));
        // A row added that the case gained meanwhile: the cells left empty take the case's
        // (not sent as taken away).
        assert_eq!(
            merge_snappy_rows(Kind::SnappySurfaces, "c|c.stl|refine||2 2||", "", "c|c.stl|refine||1 1||3"),
            "c|c.stl|refine||2 2||3"
        );
        // One typed over: kept.
        assert_eq!(
            merge_snappy_rows(Kind::SnappySurfaces, "b|b.stl|cut|2 4|||", "b|b.stl|cut|2 3|||", ""),
            "b|b.stl|cut|2 4|||"
        );
    }
}
