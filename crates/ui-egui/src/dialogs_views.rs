//! Dialogs for the reference-view tools: Capture View (`view.capture`), Solid from Views
//! (`solid.from_views`) and Compare Views (`inspect.compare_views`). The commands check the
//! pictures, scales and sizes; the dialogs only read their fields.
use crate::{
    SolveApp,
    dialogs::{Kind, check},
    selection::SelInput,
    ui_kit::{choice_row, row, text_row},
};
use serde_json::{Value, json};
use solidcraft_engine::doc::expr::Kind as ValueKind;

/// Capture View's directions: the current view, then the standard views by command name.
const CAPTURE_VIEWS: [&str; 8] = ["current", "front", "back", "left", "right", "top", "bottom", "iso"];
const CAPTURE_VIEW_LABELS: [&str; 8] =
    ["ui.views.current", "ui.views.front", "ui.views.back", "ui.views.left", "ui.views.right", "ui.views.top", "ui.views.bottom", "ui.views.iso"];
const STYLES: [&str; 3] = ["shaded", "silhouette", "edges"];
const STYLE_LABELS: [&str; 3] = ["ui.views.style_shaded", "ui.views.style_silhouette", "ui.views.style_edges"];
/// The reference views the dialog offers: the view the command reads and its label.
pub const SLOTS: [(&str, &str); 4] = [("front", "ui.views.front"), ("back", "ui.views.back"), ("side", "ui.views.side"), ("top", "ui.views.top")];

#[derive(Clone, Debug, Default)]
pub struct Capture {
    /// An index into `CAPTURE_VIEWS`.
    pub view: usize,
    /// An index into `STYLES`.
    pub style: usize,
    /// The size of a pixel; empty fits the model in 1024 pixels.
    pub scale: String,
}

/// One reference picture in the dialog: its path and the part's size in it (its height, or its
/// width for the top view), both empty when the view is not used.
#[derive(Clone, Debug, Default)]
pub struct RefRow {
    pub image: String,
    pub size: String,
}

#[derive(Clone, Debug)]
pub struct Views {
    /// Compare Views rather than Solid from Views.
    pub compare: bool,
    /// One row per `SLOTS` entry.
    pub rows: Vec<RefRow>,
    pub body_name: String,
    pub symmetric: bool,
}

pub fn start(_: &SolveApp, id: &str) -> Option<(Kind, Vec<SelInput>)> {
    let views = |compare: bool| Views { compare, rows: vec![RefRow::default(); SLOTS.len()], body_name: "Part".into(), symmetric: false };
    match id {
        "view.capture" => Some((Kind::CaptureView(Capture { view: 1, ..Capture::default() }), Vec::new())),
        "solid.from_views" => Some((Kind::RefViews(views(false)), Vec::new())),
        "inspect.compare_views" => Some((Kind::RefViews(views(true)), Vec::new())),
        _ => None,
    }
}

pub fn command_id(k: &Views) -> &'static str {
    if k.compare { "inspect.compare_views" } else { "solid.from_views" }
}

pub fn capture_rows(app: &SolveApp, ui: &mut egui::Ui, k: &mut Capture) -> bool {
    let views: Vec<&str> = CAPTURE_VIEW_LABELS.iter().map(|l| app.tr(l)).collect();
    choice_row(ui, app.tr("ui.views.view"), "views_capture_view", &mut k.view, &views);
    let styles: Vec<&str> = STYLE_LABELS.iter().map(|l| app.tr(l)).collect();
    choice_row(ui, app.tr("ui.views.style"), "views_capture_style", &mut k.style, &styles);
    let (enter, _) = text_row(ui, app.tr("ui.views.mm_per_px"), &mut k.scale, app.tr("ui.views.mm_per_px_hint"));
    crate::ui_kit::text(ui, app.tr("ui.views.capture_note"), crate::ui_kit::Text::Note("capture note"));
    enter
}

pub fn views_rows(app: &mut SolveApp, ui: &mut egui::Ui, k: &mut Views) -> bool {
    let mut enter = false;
    let mut browse = None;
    for (i, (view, label)) in SLOTS.iter().enumerate() {
        let Some(r) = k.rows.get_mut(i) else { continue };
        crate::ui_kit::section_heading(ui, app.tr(label));
        let (e, _) = text_row(ui, app.tr("ui.views.image"), &mut r.image, app.tr("ui.views.image_hint"));
        enter |= e;
        if ui.button(app.tr("ui.views.browse")).clicked() {
            browse = Some(i);
        }
        let size_label = if *view == "top" { "ui.views.width_mm" } else { "ui.views.height_mm" };
        let (e, _) = text_row(ui, app.tr(size_label), &mut r.size, "");
        enter |= e;
    }
    if !k.compare {
        let (e, _) = text_row(ui, app.tr("ui.views.body_name"), &mut k.body_name, "");
        enter |= e;
        row(ui, app.tr("ui.views.symmetric"), |ui| check(ui, &mut k.symmetric));
    }
    crate::ui_kit::text(ui, app.tr("ui.views.views_note"), crate::ui_kit::Text::Note("views note"));
    if let Some(i) = browse {
        app.pick_open_for(&["png", "jpg", "jpeg"], move |app, path| {
            if let Some(path) = path
                && let Some(d) = app.dialog.as_mut()
                && let Kind::RefViews(k) = &mut d.kind
                && let Some(r) = k.rows.get_mut(i)
            {
                r.image = path;
            }
        });
    }
    enter
}

/// The reference views the rows give, as the commands read them.
fn view_params(app: &SolveApp, k: &Views) -> Result<Vec<Value>, String> {
    let mut views = Vec::new();
    for ((view, label), r) in SLOTS.iter().zip(&k.rows) {
        if r.image.trim().is_empty() {
            continue;
        }
        let size = crate::length_input::eval(&app.session.doc, r.size.trim(), ValueKind::Length).map_err(|e| format!("{}: {e}", app.tr(label)))?;
        if !(size.is_finite() && size > 0.0) {
            return Err(format!("{}: {}", app.tr(label), app.tr("ui.views.size_needed")));
        }
        let key = if *view == "top" { "width_mm" } else { "height_mm" };
        views.push(json!({"view": view, "image": r.image.trim(), key: size}));
    }
    if views.is_empty() {
        return Err(app.tr("ui.views.picture_needed").to_owned());
    }
    Ok(views)
}

pub fn commands(app: &SolveApp, k: &Views) -> Result<Vec<(String, Value)>, String> {
    let views = view_params(app, k)?;
    Ok(vec![("solid.from_views".into(), json!({"views": views, "body_name": k.body_name.trim(), "symmetric_x": k.symmetric}))])
}

/// Compare Views: runs the comparison and says the score in the status line.
pub fn run_compare(app: &mut SolveApp, k: &Views) -> Result<(), String> {
    let views = view_params(app, k)?;
    let reply = app.run("inspect.compare_views", json!({"views": views}))?;
    let score = reply.get("score").and_then(Value::as_f64).unwrap_or(0.0);
    let worst = reply.get("worst_view").and_then(Value::as_str).unwrap_or("");
    let text = solidcraft_ui_text::format("ui.views.compare_status", &[("score", &format!("{:.0}", score * 100.0)), ("view", worst)]);
    app.set_status(text, false);
    Ok(())
}

/// Capture View: asks for the file, then writes the picture.
pub fn run_capture(app: &mut SolveApp, k: &Capture) -> Result<(), String> {
    let mut params = json!({"style": STYLES.get(k.style).copied().unwrap_or("shaded")});
    match CAPTURE_VIEWS.get(k.view).copied() {
        Some("current") | None => {
            let (_, up, back) = app.cam.basis();
            params["view"] = json!({"dir": [-back.x, -back.y, -back.z], "up": [up.x, up.y, up.z]});
        }
        Some(name) => params["view"] = json!(name),
    }
    if !k.scale.trim().is_empty() {
        let mm = crate::length_input::eval(&app.session.doc, k.scale.trim(), ValueKind::Length).map_err(|e| format!("{}: {e}", app.tr("ui.views.mm_per_px")))?;
        params["mm_per_px"] = json!(mm);
    }
    app.pick_save(&format!("{}-view.png", app.session.doc.name), &["png"], move |app, path| {
        if let Some(path) = path {
            let mut params = params;
            params["path"] = json!(path);
            match app.run("view.capture", params) {
                Ok(reply) => {
                    let mm = reply.get("mm_per_px").and_then(Value::as_f64).unwrap_or(0.0);
                    let text = solidcraft_ui_text::format("ui.views.capture_status", &[("mm", &format!("{mm:.4}")), ("path", &path)]);
                    app.set_status(text, false);
                }
                Err(why) => app.set_status(why, true),
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ribbon_opens_the_view_dialogs_and_they_build_their_commands() {
        let mut h = crate::scenario::Harness::new();
        h.app.start("view.capture");
        h.frames(2);
        assert!(matches!(h.app.dialog.as_ref().map(|d| &d.kind), Some(Kind::CaptureView(_))));
        h.app.dialog = None;
        h.app.start("solid.from_views");
        h.frames(2);
        let mut k = match h.app.dialog.as_ref().map(|d| &d.kind) {
            Some(Kind::RefViews(k)) => k.clone(),
            _ => panic!("Solid from Views is open"),
        };
        assert!(!k.compare);
        assert!(commands(&h.app, &k).is_err(), "no picture yet");
        k.rows[0].image = "/tmp/front.png".into();
        k.rows[0].size = "120 mm".into();
        k.rows[3].image = "/tmp/top.png".into();
        k.rows[3].size = "90".into();
        k.symmetric = true;
        let made = commands(&h.app, &k).unwrap();
        assert_eq!(made[0].0, "solid.from_views");
        assert_eq!(made[0].1["views"][0], json!({"view": "front", "image": "/tmp/front.png", "height_mm": 120.0}));
        assert_eq!(made[0].1["views"][1], json!({"view": "top", "image": "/tmp/top.png", "width_mm": 90.0}));
        assert_eq!(made[0].1["symmetric_x"], true);
        // A picture without a size is refused before anything runs.
        k.rows[2].image = "/tmp/side.png".into();
        assert!(commands(&h.app, &k).is_err());
        h.app.dialog = None;
        h.app.start("inspect.compare_views");
        h.frames(2);
        assert!(matches!(h.app.dialog.as_ref().map(|d| &d.kind), Some(Kind::RefViews(Views { compare: true, .. }))));
    }
}
