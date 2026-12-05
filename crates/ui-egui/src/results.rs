//! What the results card shows besides diagnostics: a workflow description (`workflow.show`,
//! `workflow.import`): the problems in it and the notes of its import first, then its settings,
//! then region by region. Each part has a limit of its own, so neither can hide the other.

use serde_json::Value;

/// The most problem and note lines shown, and the most description lines.
pub const MESSAGES: usize = 200;
pub const DESCRIPTION: usize = 300;
/// The most steps listed for one region, and restored fields for one `setFields`.
const ITEMS: usize = 20;

/// The first [`ITEMS`] of `items`, then how many more there are.
fn some(items: impl ExactSizeIterator<Item = String>) -> Vec<String> {
    let more = items.len().saturating_sub(ITEMS);
    let mut out: Vec<String> = items.take(ITEMS).collect();
    if more > 0 {
        out.push(format!("… and {more} more"));
    }
    out
}

/// How a line is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Warning,
    Info,
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn list<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// A step with what it is given: `blockMesh(blockMeshDict.air)`, `setSet(batch)`,
/// `background(air)`, `setFields(restore 0/T.orig→T)`.
fn step(st: &Value) -> String {
    let name = s(st, "step");
    let arg = ["dict", "batch", "of"].iter().find_map(|k| st.get(*k).and_then(Value::as_str));
    if let Some(a) = arg {
        return format!("{name}({a})");
    }
    let restore = some(list(st, "restore").iter().map(|r| format!("{}→{}", s(r, "backup"), s(r, "field"))));
    if restore.is_empty() { name } else { format!("{name}(restore {})", restore.join(", ")) }
}

/// The lines of one part, at most `limit` of them: a line past the limit is counted, not made.
struct Part<'a> {
    out: &'a mut Vec<(Kind, String)>,
    left: usize,
    more: usize,
}

impl<'a> Part<'a> {
    fn new(out: &'a mut Vec<(Kind, String)>, limit: usize) -> Self {
        Part { out, left: limit, more: 0 }
    }

    fn full(&self) -> bool {
        self.left == 0
    }

    fn push(&mut self, kind: Kind, line: impl FnOnce() -> String) {
        if self.left == 0 {
            self.more += 1;
        } else {
            self.left -= 1;
            self.out.push((kind, line()));
        }
    }

    /// `n` lines past the limit, counted without being made.
    fn skip(&mut self, n: usize) {
        self.more += n;
    }

    /// Says how many lines didn't fit.
    fn end(self) {
        if self.more > 0 {
            self.out.push((Kind::Info, format!("… and {} more", self.more)));
        }
    }
}

/// The lines of a command's workflow `description` with its `problems` and `notes` (at most
/// [`MESSAGES`] of these and [`DESCRIPTION`] of the description, each with a line saying how many
/// more); empty when it returned no description (other commands' notes and problems are theirs
/// to show).
pub fn lines(data: &Value) -> Vec<(Kind, String)> {
    let mut out = Vec::new();
    let Some(d) = data.get("description").filter(|d| d.is_object()) else { return out };
    let mut messages = Part::new(&mut out, MESSAGES);
    for p in list(data, "problems") {
        messages.push(Kind::Warning, || format!("{}: {}", s(p, "at"), s(p, "message")));
    }
    for n in list(data, "notes").iter().filter_map(Value::as_str) {
        messages.push(Kind::Info, || n.to_string());
    }
    messages.end();
    let mut desc = Part::new(&mut out, DESCRIPTION);
    let mut settings = Vec::new();
    if let Some(v) = d.get("version").and_then(Value::as_str) {
        settings.push(format!("for {v}"));
    }
    if d.get("features").and_then(Value::as_bool) == Some(true) {
        settings.push("surfaceFeatures".to_string());
    }
    if let Some(r) = d.get("radiation").filter(|r| r.is_object()) {
        let mut what = Vec::new();
        if r.get("viewFactors").and_then(Value::as_bool) == Some(true) {
            what.push("view factors".to_string());
        }
        if r.get("solarRayTracing").and_then(Value::as_bool) == Some(true) {
            what.push("solar ray tracing".to_string());
        }
        if let Some(l) = r.get("lai").and_then(Value::as_str) {
            what.push(format!("LAI on {l}"));
        }
        let what = if what.is_empty() { String::new() } else { format!(" ({})", what.join(", ")) };
        settings.push(format!("radiation on {}{what}", s(r, "region")));
    }
    let components: Vec<&str> = list(d, "components")
        .iter()
        .filter_map(Value::as_str)
        .map(|c| match c {
            "temperatureLimit" => "temperature limit",
            "blending" => "blending layer",
            other => other,
        })
        .collect();
    if !components.is_empty() {
        settings.push(components.join(", "));
    }
    match d.get("solver").and_then(Value::as_str) {
        Some(sv) => settings.push(format!("solver {sv}")),
        None => settings.push("no solver run".to_string()),
    }
    if d.get("reconstruct").and_then(Value::as_bool) == Some(true) {
        settings.push("reconstructed".to_string());
    }
    desc.push(Kind::Text, || settings.join(", "));
    if let Some(chosen) = d.get("settings").and_then(Value::as_object).filter(|o| !o.is_empty()) {
        let text: Vec<String> = chosen
            .iter()
            .map(|(k, v)| match v {
                Value::Object(o) if k == "materials" || k == "numerics" => {
                    format!("{k} {}", o.keys().cloned().collect::<Vec<_>>().join(", "))
                }
                Value::Array(a) => {
                    format!("{k} {}", a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" to "))
                }
                Value::Object(o) => format!(
                    "{k} {}",
                    o.iter()
                        .map(|(ck, cv)| format!("{ck} {}", cv.as_str().unwrap_or("")))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                other => format!("{k} {}", other.as_str().unwrap_or("")),
            })
            .collect();
        desc.push(Kind::Text, || format!("settings: {}", text.join("; ")));
    }
    for r in list(d, "regions") {
        let patches = list(r, "patches");
        let materials = list(r, "materials");
        let zones = list(r, "zones");
        let lines = 1 + patches.len() + usize::from(!materials.is_empty()) + usize::from(!zones.is_empty());
        if desc.full() {
            desc.skip(lines);
            continue;
        }
        let mesh = match r.get("mesh") {
            Some(Value::String(m)) => format!(", mesh {m}"),
            Some(Value::Array(steps)) => {
                format!(", mesh {}", some(steps.iter().map(step)).join(" "))
            }
            _ => String::new(),
        };
        let steps = some(list(r, "steps").iter().map(step));
        let steps = if steps.is_empty() { String::new() } else { format!(", steps {}", steps.join(" ")) };
        desc.push(Kind::Text, || format!("{} ({}){mesh}{steps}", s(r, "name"), s(r, "kind")));
        for (i, p) in patches.iter().enumerate() {
            if desc.full() {
                desc.skip(patches.len() - i);
                break;
            }
            let role = p.get("role").and_then(Value::as_str).unwrap_or("no role");
            let partner = p
                .get("partner")
                .filter(|q| q.is_object())
                .map(|q| format!(" → {}/{}", s(q, "region"), s(q, "patch")))
                .unwrap_or_default();
            let from = p
                .get("from")
                .and_then(Value::as_array)
                .filter(|f| !f.is_empty())
                .map(|f| {
                    format!(
                        ", made of {}",
                        some(f.iter().map(|x| x.as_str().unwrap_or_default().to_string())).join(" ")
                    )
                })
                .unwrap_or_default();
            let kind = p.get("type").and_then(Value::as_str).map(|t| format!(", type {t}")).unwrap_or_default();
            desc.push(Kind::Text, || format!("    {}: {role}{partner}{from}{kind}", s(p, "name")));
        }
        if !materials.is_empty() {
            let names = some(materials.iter().map(|m| match m.get("model").and_then(Value::as_str) {
                Some(model) => format!("{} ({model})", s(m, "name")),
                None => s(m, "name"),
            }));
            desc.push(Kind::Text, || format!("    materials: {}", names.join(", ")));
        }
        if !zones.is_empty() {
            // A zone by what it is made of: a box, or the inside of a surface.
            let names = some(zones.iter().map(|z| match z.get("surface").and_then(Value::as_str) {
                Some(file) => format!("{} (inside {file})", s(z, "name")),
                None => format!("{} (box)", s(z, "name")),
            }));
            desc.push(Kind::Text, || format!("    zones: {}", names.join(", ")));
        }
    }
    desc.end();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_description_is_shown_problems_first_then_settings_then_regions() {
        let data = json!({
            "description": {
                "version": "OpenFOAM-8", "features": true, "solver": "urbanMicroclimateFoam", "reconstruct": true,
                "components": ["grass", "temperatureLimit", "blending"],
                "settings": { "deltaT": "1800", "temperatureLimit": ["283.15", "370.15"],
                              "blending": { "dampingThickness": "60", "alphaCoeffU": "0.3", "alphaCoeffT": "0.3" } },
                "radiation": { "region": "street", "lai": "air", "viewFactors": true, "solarRayTracing": false },
                "regions": [
                    { "name": "air", "kind": "fluid", "mesh": "blocks",
                      "steps": [
                        { "step": "createPatch" },
                        { "step": "setSet", "batch": "system/air/setSet.batch" },
                        { "step": "setFields", "restore": [{ "backup": "0/air/T.orig", "field": "T" }] },
                      ],
                      "patches": [
                        { "name": "inlet", "role": "inlet", "partner": null },
                        { "name": "ground", "role": "coupled", "partner": { "region": "street", "patch": "top" } },
                        { "name": "odd", "role": null, "partner": null, "from": ["defaultFaces", "region1_to_.*"], "type": "wall" },
                      ] },
                    { "name": "street", "kind": "solid", "mesh": [{ "step": "blockMesh", "dict": "blockMeshDict.street" }],
                      "steps": [], "patches": [],
                      "materials": [{ "name": "soil", "model": "Soil" }, { "name": "plaster", "model": null }],
                      "zones": [{ "name": "soil", "min": [0, 0, -1], "max": [1, 1, 0] }, { "name": "trees", "surface": "trees.stl", "outside": [[0, 0, 9]] }] },
                ],
            },
            "problems": [{ "at": "regions/air", "message": "unknown key" }],
            "notes": ["a note"],
        });
        assert_eq!(
            lines(&data),
            vec![
                (Kind::Warning, "regions/air: unknown key".to_string()),
                (Kind::Info, "a note".to_string()),
                (
                    Kind::Text,
                    "for OpenFOAM-8, surfaceFeatures, radiation on street (view factors, LAI on air), grass, temperature limit, blending layer, solver urbanMicroclimateFoam, reconstructed"
                        .to_string()
                ),
                (
                    Kind::Text,
                    "settings: blending alphaCoeffT 0.3, alphaCoeffU 0.3, dampingThickness 60; deltaT 1800; temperatureLimit 283.15 to 370.15"
                        .to_string()
                ),
                (
                    Kind::Text,
                    "air (fluid), mesh blocks, steps createPatch setSet(system/air/setSet.batch) setFields(restore 0/air/T.orig→T)"
                        .to_string()
                ),
                (Kind::Text, "    inlet: inlet".to_string()),
                (Kind::Text, "    ground: coupled → street/top".to_string()),
                (Kind::Text, "    odd: no role, made of defaultFaces region1_to_.*, type wall".to_string()),
                (Kind::Text, "street (solid), mesh blockMesh(blockMeshDict.street)".to_string()),
                (Kind::Text, "    materials: soil (Soil), plaster".to_string()),
                (Kind::Text, "    zones: soil (box), trees (inside trees.stl)".to_string()),
            ]
        );
    }

    #[test]
    fn a_long_materials_list_is_cut_short() {
        let materials: Vec<Value> = (0..ITEMS + 3).map(|i| json!({ "name": format!("m{i}"), "model": null })).collect();
        let data = json!({ "description": { "regions": [
            { "name": "wall", "kind": "solid", "patches": [], "materials": materials },
        ], "solver": null }, "problems": [], "notes": [] });
        let shown = lines(&data);
        let line = shown.iter().find(|(_, l)| l.starts_with("    materials:")).map(|(_, l)| l.as_str()).unwrap_or("");
        assert!(line.ends_with(", … and 3 more"), "{line}");
        assert_eq!(line.matches(", m").count(), ITEMS - 1, "{line}");
    }

    #[test]
    fn an_empty_description_still_shows() {
        let data = json!({ "description": { "regions": [], "solver": null }, "problems": [], "notes": [] });
        assert_eq!(lines(&data), vec![(Kind::Text, "no solver run".to_string())]);
    }

    #[test]
    fn many_notes_dont_hide_the_description() {
        let notes: Vec<String> = (0..600).map(|i| format!("note {i}")).collect();
        let restore: Vec<Value> = (0..30).map(|i| json!({ "backup": format!("b{i}"), "field": "T" })).collect();
        let data = json!({
            "description": { "solver": null, "regions": [
                { "name": "air", "kind": "fluid", "steps": [{ "step": "setFields", "restore": restore }], "patches": [] },
            ] },
            "notes": notes,
        });
        let l = lines(&data);
        assert_eq!(l[MESSAGES], (Kind::Info, "… and 400 more".to_string()));
        assert_eq!(l[MESSAGES + 1], (Kind::Text, "no solver run".to_string()));
        assert!(l[MESSAGES + 2].1.ends_with("b19→T, … and 10 more)"), "{:?}", l[MESSAGES + 2]);
        assert_eq!(l.len(), MESSAGES + 3);
    }

    #[test]
    fn many_patches_are_counted_not_shown() {
        let patches: Vec<Value> = (0..400).map(|i| json!({ "name": format!("p{i}"), "role": "side" })).collect();
        let data = json!({ "description": { "solver": null, "regions": [
            { "name": "a", "kind": "fluid", "patches": patches },
            { "name": "b", "kind": "solid", "patches": [{ "name": "q", "role": "ground" }] },
        ] } });
        let l = lines(&data);
        // The settings, region a and 298 of its patches; 102 of them, region b and its patch left.
        assert_eq!(l.len(), DESCRIPTION + 1);
        assert_eq!(l[DESCRIPTION - 1], (Kind::Text, "    p297: side".to_string()));
        assert_eq!(l[DESCRIPTION], (Kind::Info, "… and 104 more".to_string()));
    }

    #[test]
    fn many_steps_are_cut_short() {
        let steps: Vec<Value> = (0..25).map(|_| json!({ "step": "topoSet" })).collect();
        let data = json!({ "description": { "solver": null, "regions": [
            { "name": "air", "kind": "fluid", "mesh": steps, "steps": steps, "patches": [] },
        ] } });
        let l = lines(&data);
        let twenty = vec!["topoSet"; 20].join(" ");
        assert_eq!(l[1].1, format!("air (fluid), mesh {twenty} … and 5 more, steps {twenty} … and 5 more"));
    }

    #[test]
    fn other_results_have_no_lines() {
        assert!(lines(&json!({ "diagnostics": [] })).is_empty());
        assert!(lines(&json!(null)).is_empty());
        assert!(lines(&json!({ "description": "text", "notes": [1] })).is_empty());
        assert!(lines(&json!({ "problems": ["a"], "notes": ["b"] })).is_empty());
    }

    #[test]
    fn a_background_step_names_the_region_it_starts_from() {
        assert_eq!(step(&json!({ "step": "background", "of": "air" })), "background(air)");
        assert_eq!(
            step(&json!({ "step": "blockMesh", "dict": "system/air/blockMeshDict" })),
            "blockMesh(system/air/blockMeshDict)"
        );
    }
}
