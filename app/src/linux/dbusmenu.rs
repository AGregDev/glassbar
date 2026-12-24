//! A tray icon's menu (`com.canonical.dbusmenu`), read one level at a time: programs fill a menu
//! or a submenu when they are told that it is about to show.

use crate::linux::bus;
use std::collections::HashMap;
use zbus::zvariant::{OwnedValue, Value};

const MENU: &str = "com.canonical.dbusmenu";

/// A row of a menu.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub id: i32,
    pub text: String,
    /// Can be picked.
    pub live: bool,
    /// Ticked, or the chosen one of several.
    pub on: bool,
    /// Opens rows of its own.
    pub more: bool,
}

impl Row {
    /// A line between rows.
    pub fn line(&self) -> bool {
        self.text.is_empty()
    }
}

/// A menu as its program sends it: a version, and the part asked for (its number, what is said
/// of it, the rows in it).
type Layout = (u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>));

/// The rows under `parent` (0: the menu itself), as they are now.
pub fn rows(service: &str, path: &str, parent: i32) -> Result<Vec<Row>, String> {
    // (Not every program knows this call, or answers it.)
    let _ = bus::call(bus::session(), service, path, MENU, "AboutToShow", &(parent,));
    let every: &[&str] = &[];
    let m = bus::call(bus::session(), service, path, MENU, "GetLayout", &(parent, 1i32, every))?;
    let body = m.body();
    let (_, (_, _, list)): Layout = body.deserialize().map_err(|e| e.to_string())?;
    Ok(tidy(list.iter().filter_map(|v| row(v)).collect()))
}

/// Tells the program what happened to a row: "opened", "clicked", "closed".
pub fn event(service: &str, path: &str, id: i32, what: &str) -> Result<(), String> {
    bus::call(bus::session(), service, path, MENU, "Event", &(id, what, Value::I32(0), 0u32)).map(|_| ())
}

/// One row, from the program's description of it. None for one it hides.
fn row(v: &Value<'_>) -> Option<Row> {
    let Value::Structure(s) = v else { return None };
    let [Value::I32(id), Value::Dict(d), ..] = s.fields() else { return None };
    let get = |name: &str| {
        let v = d.iter().find(|(k, _)| matches!(k, Value::Str(k) if k.as_str() == name)).map(|(_, v)| v)?;
        Some(if let Value::Value(v) = v { &**v } else { v })
    };
    let text = |name: &str| if let Some(Value::Str(t)) = get(name) { t.as_str() } else { "" };
    let yes = |name: &str| !matches!(get(name), Some(Value::Bool(false)));
    if !yes("visible") {
        return None;
    }
    if text("type") == "separator" {
        return Some(Row { id: *id, ..Row::default() });
    }
    let label = plain(text("label"));
    // (A row without words is only a picture: there is nothing to show for it.)
    (!label.is_empty()).then(|| Row {
        id: *id,
        text: label,
        live: yes("enabled"),
        on: matches!(text("toggle-type"), "checkmark" | "radio") && matches!(get("toggle-state"), Some(Value::I32(1))),
        more: text("children-display") == "submenu",
    })
}

/// A label without the underscores that mark its key ("__" stands for one).
fn plain(label: &str) -> String {
    let mut out = String::new();
    let mut chars = label.chars();
    while let Some(c) = chars.next() {
        match c {
            '_' => out.extend(chars.next()),
            '\n' | '\t' => out.push(' '),
            c => out.push(c),
        }
    }
    out.trim().to_owned()
}

/// Lines only between rows: none first, last, or twice in a row.
fn tidy(rows: Vec<Row>) -> Vec<Row> {
    let mut out: Vec<Row> = Vec::new();
    for r in rows {
        if !r.line() || out.last().is_some_and(|l| !l.line()) {
            out.push(r);
        }
    }
    if out.last().is_some_and(Row::line) {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::StructureBuilder;

    /// A row as programs send it.
    fn sent(id: i32, props: &[(&str, Value<'static>)]) -> Value<'static> {
        let d: HashMap<String, Value<'static>> = props.iter().map(|(k, v)| ((*k).to_owned(), v.try_clone().expect("a copy"))).collect();
        Value::from(StructureBuilder::new().add_field(id).add_field(d).add_field(Vec::<Value<'static>>::new()).build().expect("a row"))
    }

    #[test]
    fn rows_are_read_as_programs_describe_them() {
        let list = [
            sent(1, &[("type", "separator".into())]),
            sent(2, &[("label", "_Open My__App".into())]),
            sent(3, &[("label", "Hidden".into()), ("visible", false.into())]),
            sent(4, &[("label", "Mute".into()), ("toggle-type", "checkmark".into()), ("toggle-state", 1i32.into()), ("enabled", false.into())]),
            sent(5, &[("type", "separator".into())]),
            sent(6, &[("type", "separator".into())]),
            sent(7, &[("label", "Status".into()), ("children-display", "submenu".into())]),
            sent(8, &[("type", "separator".into())]),
        ];
        let rows = tidy(list.iter().filter_map(row).collect());
        let open = Row { id: 2, text: "Open My_App".into(), live: true, on: false, more: false };
        let mute = Row { id: 4, text: "Mute".into(), live: false, on: true, more: false };
        let status = Row { id: 7, text: "Status".into(), live: true, on: false, more: true };
        assert_eq!(rows, [open, mute, Row { id: 5, ..Row::default() }, status]);
    }
}
