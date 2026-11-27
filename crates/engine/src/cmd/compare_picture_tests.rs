//! Tests for `inspect.compare_picture` (#1486): synthetic reference pictures drawn in code,
//! written to the temp dir and read back through the vfs like any other reference.

use std::io::Cursor;

use serde_json::{Value, json};

use super::super::Session;
use image::ImageEncoder as _;

fn run(s: &mut Session, cmd: &str, params: Value) -> Value {
    s.execute(cmd, &params).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

fn box_body(s: &mut Session, name: &str, x1: f64, y1: f64, z: f64) {
    let sketch = format!("{name}Sketch");
    run(s, "sketch.create", json!({"plane": "XY", "name": sketch}));
    run(s, "sketch.rectangle.two_point", json!({"p0": [0.0, 0.0], "p1": [x1, y1]}));
    run(s, "sketch.finish", json!({}));
    run(s, "solid.extrude", json!({"sketch": sketch, "distance": z, "operation": "new_body", "body_name": name}));
}

/// A PNG whose pixels come from `paint`.
fn png(w: usize, h: usize, paint: impl Fn(usize, usize) -> [u8; 3]) -> Vec<u8> {
    png_rgba(w, h, |x, y| {
        let [r, g, b] = paint(x, y);
        [r, g, b, 255]
    })
}

/// A PNG with alpha, whose pixels come from `paint`.
fn png_rgba(w: usize, h: usize, paint: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
    let mut img = image::RgbaImage::new(w as u32, h as u32);
    for y in 0..h {
        for x in 0..w {
            img.put_pixel(x as u32, y as u32, image::Rgba(paint(x, y)));
        }
    }
    let mut out = Cursor::new(Vec::new());
    image::codecs::png::PngEncoder::new(&mut out).write_image(img.as_raw(), w as u32, h as u32, image::ExtendedColorType::Rgba8).unwrap();
    out.into_inner()
}

fn jpeg(w: usize, h: usize, paint: impl Fn(usize, usize) -> [u8; 3]) -> Vec<u8> {
    jpeg_q(w, h, 90, paint)
}

fn jpeg_q(w: usize, h: usize, q: u8, paint: impl Fn(usize, usize) -> [u8; 3]) -> Vec<u8> {
    let mut img = image::RgbaImage::new(w as u32, h as u32);
    for y in 0..h {
        for x in 0..w {
            let [r, g, b] = paint(x, y);
            img.put_pixel(x as u32, y as u32, image::Rgba([r, g, b, 255]));
        }
    }
    let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
    let mut out = Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, q)
        .write_image(rgb.as_raw(), w as u32, h as u32, image::ExtendedColorType::Rgb8)
        .unwrap();
    out.into_inner()
}

/// Write a reference into the temp dir and return its path.
fn reference(name: &str, bytes: &[u8]) -> String {
    let path = std::env::temp_dir().join(format!("solidcraft-compare-picture-{}-{name}", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    path.to_string_lossy().into_owned()
}

/// A white rectangle on a grey backdrop: `x0..x1, y0..y1` in pixels.
fn rect_picture(w: usize, h: usize, x0: usize, y0: usize, x1: usize, y1: usize) -> Vec<u8> {
    png(w, h, |x, y| if (x0..x1).contains(&x) && (y0..y1).contains(&y) { [255, 255, 255] } else { [200, 200, 200] })
}

fn edges(v: &Value) -> Vec<Vec<Option<f64>>> {
    ["top", "bottom", "left", "right"]
        .iter()
        .map(|side| v["edges"][side].as_array().unwrap().iter().map(|e| e.as_f64()).collect::<Vec<Option<f64>>>())
        .collect()
}

fn near(v: Option<f64>, want: f64, tol: f64) -> bool {
    v.is_some_and(|e| (e - want).abs() <= tol)
}

#[test]
fn a_matching_picture_scores_high_with_flat_edges() {
    let mut s = Session::default();
    box_body(&mut s, "Box", 20.0, 10.0, 30.0); // front view: 20 wide, 30 tall
    let path = reference("match.png", &rect_picture(200, 280, 20, 20, 180, 260));
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": path, "view": "front"}));
    assert!(out["overlap"].as_f64().unwrap() > 0.95, "overlap {}", out["overlap"]);
    for side in edges(&out) {
        for e in side {
            assert!(near(e, 0.0, 0.6), "edge {e:?}");
        }
    }
    assert!(out.get("overlay").is_none(), "no overlay unless asked for");
    // Asked for, the overlay is a PNG file; the reply names it and never holds the picture.
    let overlay = std::env::temp_dir().join(format!("solidcraft-compare-picture-{}-overlay.png", std::process::id())).to_string_lossy().into_owned();
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": path, "view": "front", "overlay": overlay}));
    assert_eq!(out["overlay"], json!(overlay));
    assert!(std::fs::read(&overlay).unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(out.get("overlay_png").is_none());
    std::fs::remove_file(&overlay).unwrap();
    for bad in [json!(true), json!("overlay.jpg"), json!(3)] {
        assert!(s.execute("inspect.compare_picture", &json!({"reference": path, "view": "front", "overlay": bad})).is_err(), "{bad}");
    }
}

#[test]
fn a_step_in_the_bottom_edge_shows_up_in_mm() {
    let mut s = Session::default();
    box_body(&mut s, "Box", 20.0, 10.0, 30.0);
    // The aligned picture: a plain part 160 x 240 px — the model's own shape at 8 px per mm.
    let aligned_path = reference("aligned.png", &rect_picture(200, 280, 20, 20, 180, 260));
    let aligned = run(&mut s, "inspect.compare_picture", json!({"reference": aligned_path, "view": "front"}));
    // The stepped picture: over its right half the part's bottom edge sits 35 px higher.
    // The width fit gives 8 px per mm, so 35 px is 4.375 mm of the model reaching past
    // the picture.
    let stepped_path = reference(
        "stepped.png",
        &png(200, 280, |x, y| {
            let bottom = if x >= 100 { 225 } else { 260 };
            if (20..180).contains(&x) && (20..bottom).contains(&y) { [255, 255, 255] } else { [200, 200, 200] }
        }),
    );
    let stepped = run(&mut s, "inspect.compare_picture", json!({"reference": stepped_path, "view": "front"}));
    let flat = edges(&aligned)[1].clone();
    let step = edges(&stepped)[1].clone();
    for e in flat.iter() {
        assert!(near(*e, 0.0, 0.6), "flat bottom {e:?}");
    }
    // Stations sit at local x = 16..144 px; the notch starts at local x = 80 (global 100),
    // so stations 5..9 are over it.
    for e in step.iter().take(4) {
        assert!(near(*e, 0.0, 0.6), "step bottom left {e:?}");
    }
    for e in step.iter().skip(4) {
        assert!(near(*e, 4.375, 0.6), "step bottom right {e:?}");
    }
    assert!(stepped["overlap"].as_f64().unwrap() < aligned["overlap"].as_f64().unwrap());
}

/// #1486's example, pinned: `examples/bracket.json` as it is (upright 30 mm) against the
/// same bracket at 40 mm, both from the front, scaled by the 40 mm arm they share.
/// The issue's prototype numbers: overlap 0.865, bottom −9.9 mm at the upright (6 % across),
/// 0.0 mm everywhere else.
#[test]
fn the_issue_bracket_pins_overlap_and_the_short_upright() {
    let mut s = Session::default();
    // The bracket profile of examples/bracket.json: a 40 x 6 arm with a 6-wide upright to
    // 30 mm, on XZ so the front view shows the upright hanging below the arm.
    run(&mut s, "sketch.create", json!({"plane": "XZ", "name": "Profile"}));
    run(&mut s, "sketch.line", json!({"points": [[0, 0], [40, 0], [40, 6], [6, 6], [6, 30], [0, 30]], "closed": true}));
    run(&mut s, "sketch.finish", json!({}));
    run(&mut s, "solid.extrude", json!({"distance": 20.0, "direction": "negative", "body_name": "Bracket"}));
    // The same bracket with the upright at 40 mm, at 20 px per mm: an 800 x 800 part, the
    // 800 x 120 arm on top and the 120-wide upright down to 800, on a grey margin.
    let path = reference(
        "bracket.png",
        &png(840, 840, |x, y| {
            let part = ((20..820).contains(&x) && (20..140).contains(&y)) || ((20..140).contains(&x) && (20..820).contains(&y));
            if part { [255, 255, 255] } else { [200, 200, 200] }
        }),
    );
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": path, "view": "front", "rows": 480, "overlay": false}));
    let overlap = out["overlap"].as_f64().unwrap();
    assert!((overlap - 0.865).abs() <= 0.01, "overlap {overlap}");
    let e = edges(&out);
    // The upright is the first station (x = 80 of 800): the model is 10 mm short there.
    assert!(near(e[1][0], -10.0, 0.2), "bottom at the upright {:?}", e[1][0]);
    for side in 1..9 {
        assert!(near(e[1][side], 0.0, 0.1), "bottom elsewhere {:?}", e[1]);
    }
    for i in 0..9 {
        assert!(near(e[0][i], 0.0, 0.1), "top {:?}", e[0]);
        // Below the model's 30 mm upright the model has no row to answer with: those
        // side stations are null, as documented.
        for side in [e[2].clone(), e[3].clone()] {
            match side[i] {
                None => {}
                Some(v) => assert!(v.abs() <= 0.1, "side {side:?}"),
            }
        }
    }
}

#[test]
fn a_gradient_backdrop_still_separates_from_the_part() {
    let mut s = Session::default();
    box_body(&mut s, "Box", 20.0, 10.0, 30.0);
    // A backdrop that shifts one step per row: the border flood follows it; the step at the
    // part's outline (to white) stops it.
    let path = reference(
        "gradient.png",
        &png(200, 300, |x, y| if (20..180).contains(&x) && (20..280).contains(&y) { [255, 255, 255] } else { [200 + (y / 30) as u8, 200, 200] }),
    );
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": path, "view": "front"}));
    assert!(out["overlap"].as_f64().unwrap() > 0.9, "overlap {}", out["overlap"]);
}

#[test]
fn a_jpeg_reference_works_too() {
    let mut s = Session::default();
    box_body(&mut s, "Box", 20.0, 10.0, 30.0);
    let path =
        reference("match.jpg", &jpeg(200, 300, |x, y| if (20..180).contains(&x) && (20..280).contains(&y) { [255, 255, 255] } else { [40, 40, 40] }));
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": path, "view": "front"}));
    assert!(out["overlap"].as_f64().unwrap() > 0.9, "overlap {}", out["overlap"]);
}

#[test]
fn crop_takes_one_part_off_the_board() {
    let mut s = Session::default();
    box_body(&mut s, "Box", 20.0, 10.0, 30.0);
    // Two parts side by side; the crop keeps the left one, a plain rectangle that matches
    // the model. The right part is bigger overall but L-shaped, so without the crop the
    // largest piece wins and the score drops.
    let path = reference(
        "two.png",
        &png(400, 300, |x, y| {
            let left = (20..180).contains(&x) && (20..260).contains(&y);
            let right = (210..390).contains(&x) && (5..295).contains(&y) && !((300..390).contains(&x) && (100..200).contains(&y));
            if left || right { [255, 255, 255] } else { [200, 200, 200] }
        }),
    );
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": path.clone(), "view": "front", "crop_fraction": [0.0, 0.0, 0.5, 1.0]}));
    // The picture size is the found part's tight frame: the left rectangle is 160 x 240 px.
    assert_eq!(out["picture"]["width"], 160);
    assert!(out["overlap"].as_f64().unwrap() > 0.95, "overlap {}", out["overlap"]);
    let whole = run(&mut s, "inspect.compare_picture", json!({"reference": path, "view": "front"}));
    assert!(whole["overlap"].as_f64().unwrap() < out["overlap"].as_f64().unwrap());
}

#[test]
fn crop_px_has_explicit_units() {
    let mut s = Session::default();
    box_body(&mut s, "Box", 20.0, 10.0, 30.0);
    let path = reference("px.png", &rect_picture(200, 280, 20, 20, 180, 260));
    // Pixels mean pixels: [10, 10, 180, 260] keeps the part with a margin, and a crop of
    // one pixel is one pixel, not the whole picture.
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": path.clone(), "view": "front", "crop_px": [10, 10, 180, 260]}));
    assert!(out["overlap"].as_f64().unwrap() > 0.95, "overlap {}", out["overlap"]);
    let dot = reference("dot.png", &rect_picture(200, 280, 100, 100, 101, 101));
    assert!(
        s.execute("inspect.compare_picture", &json!({"reference": dot, "crop_px": [0, 0, 1, 1]})).unwrap_err().to_string().contains("no part found")
    );
    // Giving both spellings is refused, and so is a fraction above 1.
    assert!(
        s.execute("inspect.compare_picture", &json!({"reference": path, "crop_px": [0, 0, 10, 10], "crop_fraction": [0.0, 0.0, 0.1, 0.1]}))
            .unwrap_err()
            .to_string()
            .contains("not both")
    );
    assert!(
        s.execute("inspect.compare_picture", &json!({"reference": path, "crop_fraction": [0.0, 0.0, 1.5, 1.0]}))
            .unwrap_err()
            .to_string()
            .contains("0..1")
    );
}

#[test]
fn fit_both_never_stretches_the_axes_apart() {
    let mut s = Session::default();
    box_body(&mut s, "Box", 20.0, 10.0, 30.0); // front view: 20 wide, 30 tall
    // A 20 x 20 mm square picture of a 20 x 30 mm model: `both` used to stretch the model
    // to the square and report a perfect 1.000 with every edge at 0.0 mm. One uniform
    // scale (from the width they share) leaves the 10 mm of overhang visible instead.
    let path = reference("square.png", &rect_picture(220, 220, 10, 10, 210, 210));
    let both = run(&mut s, "inspect.compare_picture", json!({"reference": path.clone(), "view": "front", "fit": "both", "overlay": false}));
    assert!((both["overlap"].as_f64().unwrap() - 200.0 / 300.0).abs() < 0.02, "overlap {}", both["overlap"]);
    assert!((both["aspect_mismatch"].as_f64().unwrap() - 1.5).abs() < 0.01, "aspect_mismatch {}", both["aspect_mismatch"]);
    // And `width` is the default: leaving `fit` out answers the same as naming it.
    let plain = run(&mut s, "inspect.compare_picture", json!({"reference": path, "view": "front", "overlay": false}));
    assert_eq!(plain["overlap"], both["overlap"]);
    assert_eq!(plain["edges"], both["edges"]);
}

#[test]
fn fit_width_keeps_the_models_aspect() {
    let mut s = Session::default();
    box_body(&mut s, "Box", 20.0, 10.0, 30.0);
    // The picture part is 160 x 160 px: fit=width scales the model uniformly to 160 x 240,
    // so it hangs 80 px (10 mm) over the picture's height in total, wherever the slide puts
    // it. The overlap of a contained model is 160/240 wherever it sits.
    let path = reference("short.png", &rect_picture(200, 220, 20, 20, 180, 180));
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": path, "view": "front", "fit": "width"}));
    assert!((out["overlap"].as_f64().unwrap() - 160.0 / 240.0).abs() < 0.05, "overlap {}", out["overlap"]);
    let bottom: Vec<Option<f64>> = out["edges"]["bottom"].as_array().unwrap().iter().map(|e| e.as_f64()).collect();
    let top: Vec<Option<f64>> = out["edges"]["top"].as_array().unwrap().iter().map(|e| e.as_f64()).collect();
    for i in 0..9 {
        // The overhang splits between top and bottom but always totals the extra 10 mm.
        assert!(bottom[i].unwrap() >= 0.0 && top[i].unwrap() >= 0.0, "bottom {:?} top {:?}", bottom[i], top[i]);
        assert!((bottom[i].unwrap() + top[i].unwrap() - 10.0).abs() < 0.6, "bottom {:?} top {:?}", bottom[i], top[i]);
    }
}

#[test]
fn a_narrow_model_fits_the_grid_not_the_memory() {
    let mut s = Session::default();
    // A 2 mm x 1000 mm sliver seen from the front: fitted by width against a 1024-wide
    // picture it used to become 1024 x 524 288 booleans. The fitted model now takes the
    // same MAX_GRID cap as the picture, so the comparison just runs.
    box_body(&mut s, "Sliver", 2.0, 1.0, 1000.0);
    let path = reference("sliver.png", &rect_picture(1030, 1010, 3, 5, 1027, 1005));
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": path, "view": "front", "overlay": false}));
    // The shapes are nothing alike (the sliver is 1:500, the picture 1024:1000), and the
    // capped model grid keeps the overlap small — what matters is that it ran at all.
    assert!(out["overlap"].as_f64().unwrap() < 0.1, "overlap {}", out["overlap"]);
}

#[test]
fn ordinary_pictures_keep_their_part() {
    let mut s = Session::default();
    box_body(&mut s, "Box", 20.0, 10.0, 30.0);
    // A part touching the picture's border: only border pixels close to the border's main
    // colour seed the background, so the part's own border pixels do not flood it.
    let border = reference("border.png", &rect_picture(200, 280, 0, 20, 160, 260));
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": border, "view": "front"}));
    assert!(out["overlap"].as_f64().unwrap() > 0.95, "border overlap {}", out["overlap"]);
    // A white part on a (245, 245, 245) studio backdrop: the step of 10 is below BG_STEP,
    // but the stricter retry separates it.
    let studio = reference(
        "studio.png",
        &png(200, 280, |x, y| if (20..180).contains(&x) && (20..260).contains(&y) { [255, 255, 255] } else { [245, 245, 245] }),
    );
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": studio, "view": "front"}));
    assert!(out["overlap"].as_f64().unwrap() > 0.95, "studio overlap {}", out["overlap"]);
    // A part on a transparent background: alpha below 128 is background.
    let alpha = reference(
        "alpha.png",
        &png_rgba(200, 280, |x, y| if (20..180).contains(&x) && (20..260).contains(&y) { [90, 90, 90, 255] } else { [0, 0, 0, 0] }),
    );
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": alpha, "view": "front"}));
    assert!(out["overlap"].as_f64().unwrap() > 0.95, "alpha overlap {}", out["overlap"]);
}

#[test]
fn a_through_hole_counts_the_same_on_both_sides() {
    let mut s = Session::default();
    // A 200 x 200 mm plate with a 100 x 100 mm through-hole, against a picture of itself
    // at 1 px per mm, seen from the top (the hole goes through the plate's faces). The
    // picture's hole is filled by the border flood; the model's hole now gets the same
    // rule, so the plate scores ~1.0 instead of 0.75.
    run(&mut s, "sketch.create", json!({"plane": "XY", "name": "Plate"}));
    run(&mut s, "sketch.rectangle.two_point", json!({"p0": [0.0, 0.0], "p1": [200.0, 200.0]}));
    run(&mut s, "sketch.finish", json!({}));
    run(&mut s, "solid.extrude", json!({"sketch": "Plate", "distance": 10.0, "operation": "new_body", "body_name": "Plate"}));
    run(&mut s, "sketch.create", json!({"plane": "XY", "name": "Hole"}));
    run(&mut s, "sketch.rectangle.two_point", json!({"p0": [50.0, 50.0], "p1": [150.0, 150.0]}));
    run(&mut s, "sketch.finish", json!({}));
    run(&mut s, "solid.extrude", json!({"sketch": "Hole", "distance": 20.0, "operation": "cut"}));
    let path = reference(
        "plate.png",
        &png(220, 220, |x, y| {
            let plate = (10..210).contains(&x) && (10..210).contains(&y);
            let hole = (60..160).contains(&x) && (60..160).contains(&y);
            if plate && !hole { [255, 255, 255] } else { [200, 200, 200] }
        }),
    );
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": path, "view": "top", "overlay": false}));
    assert!(out["overlap"].as_f64().unwrap() > 0.98, "overlap {}", out["overlap"]);
    for side in edges(&out) {
        for e in side {
            assert!(near(e, 0.0, 0.6), "edge {e:?}");
        }
    }
}

#[test]
fn hostile_and_empty_references_fail_cleanly() {
    let mut s = Session::default();
    box_body(&mut s, "Box", 20.0, 10.0, 30.0);
    assert!(s.execute("inspect.compare_picture", &json!({})).is_err());
    // Not an image at all.
    let text = reference("not.png", b"just text, not a picture");
    assert!(s.execute("inspect.compare_picture", &json!({"reference": text})).unwrap_err().to_string().contains("PNG or a JPEG"));
    // A uniform picture: the background eats everything, and says so.
    let flat = reference("flat.png", &png(64, 64, |_, _| [200, 200, 200]));
    assert!(s.execute("inspect.compare_picture", &json!({"reference": flat})).unwrap_err().to_string().contains("no part found"));
    // A fully transparent picture: alpha says there is nothing there.
    let clear = reference("clear.png", &png_rgba(64, 64, |_, _| [0, 0, 0, 0]));
    assert!(s.execute("inspect.compare_picture", &json!({"reference": clear})).unwrap_err().to_string().contains("transparent"));
    // A missing file.
    assert!(s.execute("inspect.compare_picture", &json!({"reference": "no-such-file.png"})).is_err());
    // A bad fit name.
    let path = reference("match2.png", &rect_picture(200, 280, 20, 20, 180, 260));
    assert!(s.execute("inspect.compare_picture", &json!({"reference": path, "fit": "diagonal"})).is_err());
    // overlay: false leaves the PNG out.
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": path, "view": "front", "overlay": false}));
    assert!(out.get("overlay").is_none() && out.get("overlay_png").is_none());
}

/// Reviewer re-test case: a 60 x 60 opaque PNG with a white 40 x 40 square and a single
/// backdrop pixel at alpha 254 used to be read as all part — 1.000 against the 40 x 40
/// square at 0.067 mm/px instead of 0.1. Alpha now decides only when the border is mostly
/// see-through, and a part drawn at alpha 100 on a transparent backdrop is still the part.
#[test]
fn one_translucent_pixel_does_not_switch_to_alpha() {
    let mut s = Session::default();
    box_body(&mut s, "Square", 4.0, 1.0, 4.0); // front view: 4 x 4 mm
    let path = reference(
        "speck.png",
        &png_rgba(60, 60, |x, y| {
            let alpha = if x == 5 && y == 55 { 254 } else { 255 };
            let c = if (10..50).contains(&x) && (10..50).contains(&y) { 255u8 } else { 128 };
            [c, c, c, alpha]
        }),
    );
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": path, "view": "front", "overlay": false}));
    // The part is the 40 x 40 square: 4 mm over 40 px is 0.1 mm/px, not 4/60 = 0.067.
    let mmpp = out["mm_per_px"]["x"].as_f64().unwrap();
    assert!((mmpp - 0.1).abs() < 0.01, "mm_per_px {mmpp}");
    assert!(out["overlap"].as_f64().unwrap() > 0.9, "overlap {}", out["overlap"]);
    // A part drawn at alpha 100 on a transparent backdrop is the part, not the background.
    let faint = reference(
        "faint.png",
        &png_rgba(60, 60, |x, y| if (10..50).contains(&x) && (10..50).contains(&y) { [255, 255, 255, 100] } else { [0, 0, 0, 0] }),
    );
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": faint, "view": "front", "overlay": false}));
    assert!(out["overlap"].as_f64().unwrap() > 0.9, "faint overlap {}", out["overlap"]);
    let mmpp = out["mm_per_px"]["x"].as_f64().unwrap();
    assert!((mmpp - 0.1).abs() < 0.01, "faint mm_per_px {mmpp}");
}

/// Reviewer re-test case: one view cropped off a board — the part touches three sides and
/// takes 270 of the 400 border samples, so the border's main colour is the part's own and
/// the flood eats it: the 15 px backdrop strip becomes "the part" and an exact model scores
/// 0.18. `part_fills_crop: true` says the crop box is the part: no flood, exact model ~1.0.
#[test]
fn a_tight_crop_can_declare_the_box_is_the_part() {
    let mut s = Session::default();
    box_body(&mut s, "Box", 17.0, 10.0, 20.0); // front view: 17 wide, 20 tall
    // The tight crop: the white part fills x 0..85 of a 100 x 100 box, touching three
    // sides — 270 of the border samples — with a 15 px backdrop strip down the right.
    let path = reference("tight.png", &png(100, 100, |x, _| if x < 85 { [255, 255, 255] } else { [200, 200, 200] }));
    let flood = run(&mut s, "inspect.compare_picture", json!({"reference": path.clone(), "view": "front", "overlay": false}));
    assert!(flood["overlap"].as_f64().unwrap() < 0.5, "the flood keeps the strip: overlap {}", flood["overlap"]);
    let out = run(
        &mut s,
        "inspect.compare_picture",
        json!({"reference": path, "view": "front", "crop_px": [0, 0, 85, 100], "part_fills_crop": true, "overlay": false}),
    );
    assert!(out["overlap"].as_f64().unwrap() > 0.95, "overlap {}", out["overlap"]);
    // 17 mm over the 85 px the part fills: 0.2 mm/px.
    assert!((out["mm_per_px"]["x"].as_f64().unwrap() - 0.2).abs() < 0.01, "mm_per_px {}", out["mm_per_px"]);
    // A crop of a 2 x 2 box is the part; a 1 px box is refused.
    let dot = reference("tight-dot.png", &png(4, 4, |_, _| [255, 255, 255]));
    assert!(
        s.execute("inspect.compare_picture", &json!({"reference": dot, "part_fills_crop": true, "crop_px": [0, 0, 1, 1]}))
            .unwrap_err()
            .to_string()
            .contains("2 x 2")
    );
}

/// Reviewer re-test case: holes are filled on both sides, so a model missing a 100 x 100
/// through-hole scores ~1.000 against a picture that shows the hole. That is the contract —
/// outline only — and the command description must say so, so an agent does not read 1.000
/// as "matches".
#[test]
fn the_compare_is_outline_only_holes_are_not_compared() {
    assert!(
        crate::cmd::compare_picture::COMMANDS[0].params.contains("holes are not compared"),
        "the command description must say the compare is outline only"
    );
    let mut s = Session::default();
    // A solid 200 x 200 mm plate against a picture of a plate with a 100 x 100 through-hole.
    box_body(&mut s, "Plate", 200.0, 10.0, 200.0);
    let path = reference(
        "hole-only.png",
        &png(220, 220, |x, y| {
            let plate = (10..210).contains(&x) && (10..210).contains(&y);
            let hole = (60..160).contains(&x) && (60..160).contains(&y);
            if plate && !hole { [255, 255, 255] } else { [200, 200, 200] }
        }),
    );
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": path, "view": "front", "overlay": false}));
    // The outlines match: the hole is not compared, as the description says.
    assert!(out["overlap"].as_f64().unwrap() > 0.98, "overlap {}", out["overlap"]);
}

/// Reviewer re-test case: a white part on (245, 245, 245) saved as JPEG at quality 75 gave
/// "no part" even on the stricter retry — the codec blurs the 10-level step at the part's
/// outline into steps of a few levels each, under any local limit. The third pass takes the
/// backdrop globally: near the border's main colour.
#[test]
fn a_light_jpeg_keeps_its_part() {
    let mut s = Session::default();
    box_body(&mut s, "Box", 20.0, 10.0, 30.0);
    let path = reference(
        "light.jpg",
        &jpeg_q(200, 300, 75, |x, y| if (20..180).contains(&x) && (20..280).contains(&y) { [255, 255, 255] } else { [245, 245, 245] }),
    );
    let out = run(&mut s, "inspect.compare_picture", json!({"reference": path, "view": "front", "overlay": false}));
    assert!(out["overlap"].as_f64().unwrap() > 0.9, "overlap {}", out["overlap"]);
}

/// #19138: a phone photo stored turned (EXIF orientation 6) is measured as it is shown: a 280 x 200
/// file tagged "turn it" answers as the 200 x 280 picture, not as one lying on its side.
#[test]
fn an_exif_orientation_is_applied_to_the_reference() {
    let mut s = Session::default();
    box_body(&mut s, "Box", 20.0, 10.0, 30.0);
    let part = |x0: usize, y0: usize, x1: usize, y1: usize| {
        move |x: usize, y: usize| if (x0..x1).contains(&x) && (y0..y1).contains(&y) { [255, 255, 255] } else { [200, 200, 200] }
    };
    let plain = reference("upright.jpg", &jpeg(200, 280, part(20, 20, 180, 260)));
    // The same part as it is stored turned a quarter: 280 wide, 200 tall.
    let stored = crate::upright_image::tagged(&jpeg(280, 200, part(20, 20, 260, 180)), 6);
    let turned = reference("exif6.jpg", &stored);
    let mut size = |path: &str| {
        let out = run(&mut s, "inspect.compare_picture", json!({"reference": path, "view": "front", "overlay": false}));
        (out["picture"]["width"].as_u64().unwrap(), out["picture"]["height"].as_u64().unwrap())
    };
    let upright = size(&plain);
    assert_eq!(size(&turned), upright, "the tagged file is the same picture as the upright one");
    assert!(upright.1 > upright.0, "{upright:?}");
}

// ---- view.capture, solid.from_views, inspect.compare_views, canvas.register ----

/// A dark part on a white backdrop where `inside` holds.
fn dark_on_white(w: usize, h: usize, inside: impl Fn(f64, f64) -> bool) -> Vec<u8> {
    png(w, h, |x, y| if inside(x as f64 + 0.5, y as f64 + 0.5) { [40, 40, 40] } else { [255, 255, 255] })
}

/// The picture at `path`, decoded, and how many of its pixels are dark.
fn dark_pixels(path: &str) -> (u32, u32, usize, image::RgbaImage) {
    let img = image::open(path).unwrap().to_rgba8();
    let n = img.pixels().filter(|p| p[0] < 128).count();
    (img.width(), img.height(), n, img)
}

fn vec3(v: &Value) -> [f64; 3] {
    [v[0].as_f64().unwrap(), v[1].as_f64().unwrap(), v[2].as_f64().unwrap()]
}

fn close3(got: [f64; 3], want: [f64; 3], tol: f64) -> bool {
    got.iter().zip(want).all(|(g, w)| (g - w).abs() <= tol)
}

fn volume(s: &mut Session, body: &str) -> f64 {
    run(s, "inspect.center_of_mass", json!({"bodies": [body]}))["volume"].as_f64().unwrap()
}

fn capture_path(name: &str) -> String {
    std::env::temp_dir().join(format!("solidcraft-views-{}-{name}.png", std::process::id())).to_string_lossy().into_owned()
}

/// A 40 x 30 x 10 box at the origin, front view at 0.5 mm a pixel with no margin: an 80 x 20
/// picture, every pixel the box, its top-left corner at (0, y, 10) with +X right and +Z up.
#[test]
fn a_front_capture_has_a_known_scale_and_corner() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 10, "body_name": "Plate"}));
    let path = capture_path("front");
    let out = run(&mut s, "view.capture", json!({"path": path, "view": "front", "mm_per_px": 0.5, "margin_px": 0, "style": "silhouette"}));
    assert_eq!((out["width"].as_u64(), out["height"].as_u64()), (Some(80), Some(20)), "{out}");
    assert_eq!(vec3(&out["right"]), [1.0, 0.0, 0.0], "{out}");
    assert_eq!(vec3(&out["up"]), [0.0, 0.0, 1.0], "{out}");
    let o = vec3(&out["origin_world"]);
    assert!((o[0] - 0.0).abs() < 1e-9 && (o[2] - 10.0).abs() < 1e-9, "{out}");
    let (w, h, dark, _) = dark_pixels(&path);
    assert_eq!((w, h, dark), (80, 20, 1600), "every pixel is the box");

    // A margin of 4 pixels: 88 x 28, the box from (4, 4) to (84, 24).
    let out = run(&mut s, "view.capture", json!({"path": path, "mm_per_px": 0.5, "margin_px": 4, "style": "silhouette"}));
    let (w, h, dark, img) = dark_pixels(&path);
    assert_eq!((w, h, dark), (88, 28, 1600), "{out}");
    assert!(img.get_pixel(4, 4)[0] < 128 && img.get_pixel(3, 4)[0] > 128 && img.get_pixel(83, 23)[0] < 128 && img.get_pixel(84, 23)[0] > 128);
    let o = vec3(&out["origin_world"]);
    assert!((o[0] + 2.0).abs() < 1e-9 && (o[2] - 12.0).abs() < 1e-9, "the corner moves out by the margin: {out}");

    // The top view looks down: +X right, +Y up, 80 x 60.
    let out = run(&mut s, "view.capture", json!({"path": path, "view": "top", "mm_per_px": 0.5, "margin_px": 0, "style": "silhouette"}));
    assert_eq!(vec3(&out["up"]), [0.0, 1.0, 0.0], "{out}");
    let o = vec3(&out["origin_world"]);
    assert!((o[0]).abs() < 1e-9 && (o[1] - 30.0).abs() < 1e-9, "{out}");
    assert_eq!(dark_pixels(&path).2, 80 * 60);

    // `{dir, up}` along +Y with Z up is the front view.
    let out = run(&mut s, "view.capture", json!({"path": path, "view": {"dir": [0, 1, 0], "up": [0, 0, 1]}, "mm_per_px": 0.5, "margin_px": 0, "style": "silhouette"}));
    assert_eq!((out["width"].as_u64(), out["height"].as_u64()), (Some(80), Some(20)), "{out}");
    assert_eq!(vec3(&out["right"]), [1.0, 0.0, 0.0], "{out}");
}

/// A fixed frame shows the box where it is in the frame: 1 mm a pixel from (-10, 0, 20), the
/// box covers columns 10 to 50 and rows 10 to 20.
#[test]
fn a_fixed_frame_capture_puts_the_model_where_it_is() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 10, "body_name": "Plate"}));
    let path = capture_path("fixed");
    let out = run(
        &mut s,
        "view.capture",
        json!({"path": path, "origin_world": [-10, 0, 20], "mm_per_px": 1, "width_px": 60, "height_px": 30, "style": "silhouette"}),
    );
    assert_eq!((out["width"].as_u64(), out["height"].as_u64()), (Some(60), Some(30)), "{out}");
    let (_, _, dark, img) = dark_pixels(&path);
    assert_eq!(dark, 400);
    assert!(img.get_pixel(10, 10)[0] < 128 && img.get_pixel(49, 19)[0] < 128 && img.get_pixel(9, 10)[0] > 128 && img.get_pixel(10, 20)[0] > 128);
    // The shaded and edge styles draw the same frame.
    for style in ["shaded", "edges"] {
        let out = run(
            &mut s,
            "view.capture",
            json!({"path": path, "origin_world": [-10, 0, 20], "mm_per_px": 1, "width_px": 60, "height_px": 30, "style": style}),
        );
        let img = image::open(&path).unwrap().to_rgba8();
        assert_eq!((img.width(), img.height()), (60, 30), "{out}");
        assert_eq!(img.get_pixel(2, 2).0, [255, 255, 255, 255], "{style}: the backdrop is plain white");
        assert_ne!(img.get_pixel(30, 15).0, [255, 255, 255, 255], "{style}: the box is drawn in the middle");
    }
}

#[test]
fn view_capture_refuses_what_it_cannot_draw() {
    let mut s = Session::default();
    let path = capture_path("refused");
    assert!(s.execute("view.capture", &json!({"path": path})).is_err(), "nothing to draw");
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10}));
    for p in [
        json!({}),
        json!({"path": "x.jpg"}),
        json!({"path": path, "ortho": false}),
        json!({"path": path, "style": "sketchy"}),
        json!({"path": path, "view": "sideways"}),
        json!({"path": path, "view": {"dir": [0, 0, 1], "up": [0, 0, 2]}}),
        json!({"path": path, "mm_per_px": 0.5, "width_px": 100}),
        json!({"path": path, "mm_per_px": 1e-5}),
        json!({"path": path, "origin_world": [0, 0, 0], "mm_per_px": 1}),
        json!({"path": path, "width_px": 3}),
    ] {
        assert!(s.execute("view.capture", &p).is_err(), "{p}");
    }
}

/// A front view (an 80 x 40 px rectangle at 0.5 mm a pixel: 40 x 20 mm) and a side view (60 x
/// 40 px: 30 x 20 mm) make a 40 x 30 x 20 box, centred on the origin and standing on it.
#[test]
fn two_rectangles_make_a_box() {
    let mut s = Session::default();
    let front = reference("fv-front.png", &dark_on_white(120, 80, |x, y| (20.0..100.0).contains(&x) && (20.0..60.0).contains(&y)));
    let side = reference("fv-side.png", &dark_on_white(100, 80, |x, y| (20.0..80.0).contains(&x) && (20.0..60.0).contains(&y)));
    let out = run(
        &mut s,
        "solid.from_views",
        json!({"body_name": "Block", "views": [
            {"view": "front", "image": front, "mm_per_px": 0.5},
            {"view": "side", "image": side, "mm_per_px": 0.5},
        ]}),
    );
    let lo = vec3(&out["box_mm"][0]);
    let hi = vec3(&out["box_mm"][1]);
    assert!(close3(lo, [-20.0, -15.0, 0.0], 0.3) && close3(hi, [20.0, 15.0, 20.0], 0.3), "{out}");
    let v = volume(&mut s, "Block");
    assert!((v - 24_000.0).abs() < 24_000.0 * 0.03, "volume {v}");
    // Ordinary sketches and extrudes, grouped, one undo step.
    assert_eq!(out["sketches"].as_array().unwrap().len(), 2, "{out}");
    assert!(s.doc.find_feature("Block front view").is_some() && s.doc.find_feature("Block side extrude").is_some());
    assert!(out["group"].as_u64().is_some(), "{out}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc.find_feature("Block front view").is_none(), "one undo removes it all");
}

/// A disc seen from the front (diameter 40 mm) and a rectangle from the top (40 x 30 mm) make a
/// cylinder along Y: pi * 20^2 * 30.
#[test]
fn a_disc_and_a_rectangle_make_a_cylinder() {
    let mut s = Session::default();
    let front = reference("fv-disc.png", &dark_on_white(120, 120, |x, y| (x - 60.0).powi(2) + (y - 60.0).powi(2) < 40.0 * 40.0));
    let top = reference("fv-top.png", &dark_on_white(120, 100, |x, y| (20.0..100.0).contains(&x) && (20.0..80.0).contains(&y)));
    let out = run(
        &mut s,
        "solid.from_views",
        json!({"body_name": "Roller", "views": [
            {"view": "front", "image": front, "mm_per_px": 0.5},
            {"view": "top", "image": top, "mm_per_px": 0.5},
        ]}),
    );
    let lo = vec3(&out["box_mm"][0]);
    let hi = vec3(&out["box_mm"][1]);
    assert!(close3(lo, [-20.0, -15.0, 0.0], 0.4) && close3(hi, [20.0, 15.0, 40.0], 0.4), "{out}");
    let want = std::f64::consts::PI * 400.0 * 30.0;
    let v = volume(&mut s, "Roller");
    assert!((v - want).abs() < want * 0.03, "volume {v} vs {want}");
}

/// `symmetric_x`: a front view with a tab on the left only gets the tab on both sides, the
/// +X half is traced and mirrored in the sketch, and the body is symmetric about x = 0.
#[test]
fn symmetric_x_builds_the_half_and_mirrors_it() {
    let mut s = Session::default();
    // A 40 x 20 mm block with a 10 x 6 mm tab on its left (picture) side.
    let front = reference(
        "fv-tab.png",
        &dark_on_white(160, 80, |x, y| ((40.0..120.0).contains(&x) && (20.0..60.0).contains(&y)) || ((20.0..40.0).contains(&x) && (30.0..42.0).contains(&y))),
    );
    let side = reference("fv-tab-side.png", &dark_on_white(100, 80, |x, y| (20.0..80.0).contains(&x) && (20.0..60.0).contains(&y)));
    let out = run(
        &mut s,
        "solid.from_views",
        json!({"body_name": "Tabbed", "symmetric_x": true, "views": [
            {"view": "front", "image": front, "mm_per_px": 0.5, "origin_px": [80, 60]},
            {"view": "side", "image": side, "mm_per_px": 0.5},
        ]}),
    );
    let lo = vec3(&out["box_mm"][0]);
    let hi = vec3(&out["box_mm"][1]);
    assert!((lo[0] + 30.0).abs() < 0.4 && (hi[0] - 30.0).abs() < 0.4, "a tab on each side: {out}");
    let want = (40.0 * 20.0 + 2.0 * 10.0 * 6.0) * 30.0;
    let v = volume(&mut s, "Tabbed");
    assert!((v - want).abs() < want * 0.03, "volume {v} vs {want}");
    // The front sketch is its +X half and that half's mirror image: exactly symmetric.
    let id = out["sketches"][0]["sketch"].as_u64().unwrap();
    let sk = s.model.state().sketch(id).unwrap().clone();
    let areas: Vec<f64> = sk.profiles.iter().map(|p| p.area).collect();
    assert_eq!(areas.len(), 1, "one outline, closed across the centre line: {areas:?}");
}

/// The build, compare and adjust loop: capture a box's front and right views, compare the box
/// with them (a perfect match), then with a reference 4 mm wider on its right.
#[test]
fn compare_views_scores_a_capture_of_the_model_as_a_match() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 10, "body_name": "Plate"}));
    let mut views = Vec::new();
    for view in ["front", "right"] {
        let path = capture_path(&format!("cmp-{view}"));
        let out = run(&mut s, "view.capture", json!({"path": path, "view": view, "mm_per_px": 0.25, "style": "silhouette"}));
        views.push(json!({"view": view, "image": path, "mm_per_px": 0.25, "origin_px": [0, 0], "origin_world": out["origin_world"]}));
    }
    let out = run(&mut s, "inspect.compare_views", json!({"views": views}));
    assert!(out["score"].as_f64().unwrap() > 0.995, "{out}");
    for v in out["views"].as_array().unwrap() {
        assert!(v["max_offset_mm"].as_f64().unwrap().abs() <= 0.25 + 1e-9, "{v}");
    }

    // A front reference 44 mm wide (the box is 40): its right edge reaches 4 mm past the box.
    let wide = reference("cmp-wide.png", &dark_on_white(240, 80, |x, y| (20.0..196.0).contains(&x) && (20.0..60.0).contains(&y)));
    let out = run(
        &mut s,
        "inspect.compare_views",
        json!({"views": [{"view": "front", "image": wide, "mm_per_px": 0.25, "origin_px": [20, 60], "origin_world": [0, 0, 0]}], "overlay_dir": std::env::temp_dir()}),
    );
    let v = &out["views"][0];
    let iou = v["iou"].as_f64().unwrap();
    assert!((iou - 40.0 / 44.0).abs() < 0.01, "{v}");
    let first = &v["offsets"][0];
    assert_eq!(first["side"], "right", "{v}");
    assert!((first["offset_mm"].as_f64().unwrap() + 4.0).abs() < 0.3, "the model falls 4 mm short: {v}");
    assert_eq!(vec3(&first["outward"]), [1.0, 0.0, 0.0], "{v}");
    assert!((v["reference_only_mm2"].as_f64().unwrap() - 40.0).abs() < 2.0, "4 x 10 mm missing: {v}");
    assert!(std::path::Path::new(v["overlay"].as_str().unwrap()).exists(), "{v}");
}

/// A mirrored view: the back of an L-shaped plate is the front turned over.
#[test]
fn a_back_view_is_the_front_turned_over() {
    let mut s = Session::default();
    // An L: a 40 x 10 mm base and a 10 x 30 mm upright on its left (from the front).
    let l_front = |x: f64, y: f64| ((20.0..100.0).contains(&x) && (60.0..80.0).contains(&y)) || ((20.0..40.0).contains(&x) && (20.0..80.0).contains(&y));
    let front = reference("l-front.png", &dark_on_white(120, 100, l_front));
    let back = reference("l-back.png", &dark_on_white(120, 100, move |x, y| l_front(120.0 - x, y)));
    let side = reference("l-side.png", &dark_on_white(60, 100, |x, y| (20.0..40.0).contains(&x) && (20.0..80.0).contains(&y)));
    run(
        &mut s,
        "solid.from_views",
        json!({"body_name": "L", "views": [
            {"view": "front", "image": front, "mm_per_px": 0.5},
            {"view": "side", "image": side, "mm_per_px": 0.5},
        ]}),
    );
    // The back picture as a back view lines up with the model; read as a front view it doesn't.
    let as_back = run(&mut s, "inspect.compare_views", json!({"views": [{"view": "back", "image": back, "mm_per_px": 0.5}]}));
    assert!(as_back["score"].as_f64().unwrap() > 0.97, "{as_back}");
    let as_front = run(&mut s, "inspect.compare_views", json!({"views": [{"view": "front", "image": back, "mm_per_px": 0.5}]}));
    assert!(as_front["score"].as_f64().unwrap() < 0.8, "{as_front}");
    // `mirror` turns it over: read as a front view, it matches again.
    let mirrored = run(&mut s, "inspect.compare_views", json!({"views": [{"view": "front", "image": back, "mm_per_px": 0.5, "mirror": true}]}));
    assert!(mirrored["score"].as_f64().unwrap() > 0.97, "{mirrored}");
}

/// Two pictures of opposite sides: the back drawn 10% larger and moved. Lined up by the boxes,
/// they agree; with `mirror: false` the L shapes disagree.
#[test]
fn register_lines_up_opposite_views() {
    let mut s = Session::default();
    let l_front = |x: f64, y: f64| ((20.0..100.0).contains(&x) && (60.0..80.0).contains(&y)) || ((20.0..40.0).contains(&x) && (20.0..80.0).contains(&y));
    let front = reference("reg-front.png", &dark_on_white(120, 100, l_front));
    // The back: turned over, 1.1 times as large, 7 px right and 5 px down.
    let back = reference("reg-back.png", &dark_on_white(150, 120, move |x, y| l_front(120.0 - (x - 7.0) / 1.1, (y - 5.0) / 1.1)));
    let merged = capture_path("reg-merged");
    let out = run(&mut s, "canvas.register", json!({"images": [{"image": front}, {"image": back}], "merged_path": merged}));
    assert!(out["iou"].as_f64().unwrap() > 0.95, "{out}");
    for k in 0..2 {
        assert!((out["scale"][k].as_f64().unwrap() - 1.0 / 1.1).abs() < 0.02, "{out}");
    }
    assert!(std::path::Path::new(&merged).exists());
    let (w, h, dark, _) = dark_pixels(&merged);
    assert_eq!((w, h), (120, 100), "the merged part is on the first picture's pixels");
    // The L is 80 x 20 + 20 x 40 = 2400 pixels.
    assert!((dark as f64 - 2400.0).abs() < 150.0, "the merged L keeps about the L's area: {dark}");
    let unmirrored = run(&mut s, "canvas.register", json!({"images": [{"image": front}, {"image": back}], "mirror": false}));
    assert!(unmirrored["iou"].as_f64().unwrap() < 0.8, "{unmirrored}");
    // Landmarks: three of the L's corners. Front (x, y) is at (7 + 1.1 (120 - x), 5 + 1.1 y) in the back.
    let lm = run(
        &mut s,
        "canvas.register",
        json!({"images": [{"image": front}, {"image": back}], "landmarks": [[[20, 80], [117, 93]], [[40, 20], [95, 27]], [[100, 60], [29, 71]]]}),
    );
    assert_eq!(lm["method"], "landmarks", "{lm}");
    assert!(lm["iou"].as_f64().unwrap() > 0.93 && lm["landmark_error_px"].as_f64().unwrap() < 2.0, "{lm}");
}

#[test]
fn reference_views_refuse_bad_input_cleanly() {
    let mut s = Session::default();
    let ok = reference("bad-ok.png", &dark_on_white(60, 60, |x, y| (10.0..50.0).contains(&x) && (10.0..50.0).contains(&y)));
    let blank = reference("bad-blank.png", &dark_on_white(60, 60, |_, _| false));
    for views in [
        json!([]),
        json!([{"view": "iso", "image": ok, "mm_per_px": 1}]),
        json!([{"view": "front", "image": ok}]),
        json!([{"view": "front", "image": ok, "mm_per_px": 1, "height_mm": 10}]),
        json!([{"view": "front", "image": ok, "mm_per_px": -1}]),
        json!([{"view": "front", "image": blank, "mm_per_px": 1}]),
        json!([{"view": "front", "image": "/nonexistent.png", "mm_per_px": 1}]),
        json!([{"view": "front", "image": ok, "mm_per_px": 1, "mask": {"at_px": [500, 5]}}]),
        json!([{"view": "front", "image": ok, "mm_per_px": 1, "crop_px": [100, 100, 10, 10]}]),
        json!([{"view": "front", "image": ok, "mm_per_px": 1, "pieces": "some"}]),
    ] {
        assert!(s.execute("solid.from_views", &json!({"body_name": "X", "views": views})).is_err(), "{views}");
    }
    assert!(s.execute("solid.from_views", &json!({"views": [{"view": "front", "image": ok, "mm_per_px": 1}]})).is_err(), "no body_name");
    assert!(
        s.execute("solid.from_views", &json!({"body_name": "X", "symmetric_x": true, "views": [{"view": "side", "image": ok, "mm_per_px": 1}]})).is_err(),
        "nothing to mirror"
    );
    assert!(s.doc.features.is_empty(), "nothing is added");
    // `height_mm` sets the scale from the part: 40 px tall as 20 mm.
    let out = run(&mut s, "solid.from_views", json!({"body_name": "Cube", "views": [{"view": "front", "image": ok, "height_mm": 20}], "depth_mm": 20}));
    assert!((out["sketches"][0]["mm_per_px"].as_f64().unwrap() - 0.5).abs() < 1e-9, "{out}");
}

// ---- audit regressions: mask polarity, every piece, outline distance, capture size, centre lines ----

/// An L-step solid: a 40 x 30 x 10 slab with a 10 x 30 x 20 block on its left end.
fn l_step(s: &mut Session) {
    run(s, "solid.box", json!({"length": 40, "width": 30, "height": 10, "body_name": "L"}));
    run(s, "solid.box", json!({"length": 10, "width": 30, "height": 20, "operation": "join", "targets": ["L"]}));
}

/// A crop tighter than the part leaves the border mostly on the part: the brightness split
/// would take the backdrop for the part and the part for the backdrop, so it is refused, and an
/// ordinary picture says which side it took.
#[test]
fn a_crop_tighter_than_the_part_is_refused_not_inverted() {
    let mut s = Session::default();
    l_step(&mut s);
    let path = capture_path("polarity");
    let cap = run(&mut s, "view.capture", json!({"path": path, "view": "front", "mm_per_px": 0.1, "style": "silhouette"}));
    let view = json!({"view": "front", "image": path, "mm_per_px": 0.1, "origin_px": [0, 0], "origin_world": cap["origin_world"]});
    let ok = run(&mut s, "inspect.compare_views", json!({"views": [view]}));
    assert_eq!(ok["views"][0]["mask"], "dark", "{ok}");
    assert!(ok["score"].as_f64().unwrap() > 0.99, "{ok}");
    let mut tight = view.clone();
    tight["crop_px"] = json!([30, 30, 370, 170]);
    let e = s.execute("inspect.compare_views", &json!({"views": [tight.clone()]})).unwrap_err().to_string();
    assert!(e.contains("border"), "{e}");
    let e = s.execute("solid.from_views", &json!({"body_name": "Inverted", "views": [tight]})).unwrap_err().to_string();
    assert!(e.contains("border"), "{e}");
}

/// Two separate parts in the front view make two bodies, each cut by the side view and both
/// listed; a speck under 0.5% of the largest is removed with a note.
#[test]
fn every_piece_is_cut_and_listed_and_specks_are_removed() {
    let mut s = Session::default();
    let front = reference(
        "pieces-front.png",
        &dark_on_white(200, 80, |x, y| ((20.0..80.0).contains(&x) || (120.0..180.0).contains(&x)) && (20.0..60.0).contains(&y)),
    );
    let side = reference("pieces-side.png", &dark_on_white(100, 80, |x, y| (20.0..80.0).contains(&x) && (20.0..60.0).contains(&y)));
    let out = run(
        &mut s,
        "solid.from_views",
        json!({"body_name": "Pair", "views": [{"view": "front", "image": front, "mm_per_px": 0.5}, {"view": "side", "image": side, "mm_per_px": 0.5}]}),
    );
    let bodies = out["bodies"].as_array().unwrap();
    assert_eq!(bodies.len(), 2, "{out}");
    for b in bodies {
        // 30 x 30 x 20 mm each: the side view cut both to 30 mm deep.
        let (lo, hi) = (vec3(&b["box_mm"][0]), vec3(&b["box_mm"][1]));
        assert!((hi[1] - lo[1] - 30.0).abs() < 0.4, "{b}");
        assert!((b["volume_mm3"].as_f64().unwrap() - 18_000.0).abs() < 600.0, "{b}");
    }
    assert!(out["note"].as_str().unwrap().contains("2 separate bodies"), "{out}");

    // A 3 x 3 pixel speck beside a 60 x 40 pixel block.
    let front = reference(
        "speck-front.png",
        &dark_on_white(200, 80, |x, y| ((20.0..80.0).contains(&x) && (20.0..60.0).contains(&y)) || ((150.0..153.0).contains(&x) && (40.0..43.0).contains(&y))),
    );
    let out = run(
        &mut s,
        "solid.from_views",
        json!({"body_name": "Specky", "views": [{"view": "front", "image": front, "mm_per_px": 0.5, "pieces": "all"}, {"view": "side", "image": side, "mm_per_px": 0.5}]}),
    );
    assert_eq!(out["bodies"].as_array().unwrap().len(), 1, "{out}");
    assert!(out["note"].as_str().unwrap().contains("speck"), "{out}");
    assert!((vec3(&out["box_mm"][1])[0] - vec3(&out["box_mm"][0])[0] - 30.0).abs() < 0.4, "the box is the block's: {out}");
}

/// Offsets are distances to the nearest outline: a box 2 mm off measures 2 mm, not the width of
/// a whole row; a reference one pixel smaller all round measures one pixel.
#[test]
fn outline_offsets_are_distances_to_the_nearest_outline() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 10, "body_name": "Plate"}));
    let path = capture_path("shifted");
    let cap = run(&mut s, "view.capture", json!({"path": path, "view": "front", "mm_per_px": 0.25, "style": "silhouette"}));
    let o = vec3(&cap["origin_world"]);
    let out = run(
        &mut s,
        "inspect.compare_views",
        json!({"views": [{"view": "front", "image": path, "mm_per_px": 0.25, "origin_px": [0, 0], "origin_world": [o[0] + 2.0, o[1], o[2]]}]}),
    );
    let v = &out["views"][0];
    let max = v["max_offset_mm"].as_f64().unwrap();
    assert!((max.abs() - 2.0).abs() <= 0.3, "{v}");
    // The box is 160 x 40 px at 0.25 mm; the reference 158 x 38 px, one pixel in all round.
    let smaller = reference("halo.png", &dark_on_white(200, 80, |x, y| (21.0..179.0).contains(&x) && (21.0..59.0).contains(&y)));
    let out = run(
        &mut s,
        "inspect.compare_views",
        json!({"views": [{"view": "front", "image": smaller, "mm_per_px": 0.25, "origin_px": [20, 60], "origin_world": [0, 0, 0]}]}),
    );
    let v = &out["views"][0];
    for off in v["offsets"].as_array().unwrap() {
        assert!((off["offset_mm"].as_f64().unwrap() - 0.25).abs() <= 0.11, "{v}");
    }
}

/// A shaded capture is exactly the silhouette's size: fed back, it matches the model.
#[test]
fn a_shaded_capture_matches_its_own_model() {
    let mut s = Session::default();
    l_step(&mut s);
    let path = capture_path("shaded-self");
    let cap = run(&mut s, "view.capture", json!({"path": path, "view": "front", "mm_per_px": 0.1}));
    let out = run(
        &mut s,
        "inspect.compare_views",
        json!({"views": [{"view": "front", "image": path, "mm_per_px": 0.1, "origin_px": [0, 0], "origin_world": cap["origin_world"]}]}),
    );
    let v = &out["views"][0];
    assert!(v["iou"].as_f64().unwrap() > 0.995, "{v}");
    assert!(v["area_difference_mm2"].as_f64().unwrap().abs() < 0.01 * v["model_area_mm2"].as_f64().unwrap(), "{v}");
}

/// Register scales by the height unless asked, and always says how far the proportions differ.
#[test]
fn register_reports_proportions_it_does_not_stretch_away() {
    let mut s = Session::default();
    let front = reference("prop-front.png", &dark_on_white(160, 100, |x, y| (20.0..100.0).contains(&x) && (20.0..80.0).contains(&y)));
    // The same block drawn 1.2 times as wide.
    let wide = reference("prop-wide.png", &dark_on_white(160, 100, |x, y| (20.0..116.0).contains(&x) && (20.0..80.0).contains(&y)));
    let out = run(&mut s, "canvas.register", json!({"images": [{"image": front}, {"image": wide}]}));
    assert!((out["scale_ratio"].as_f64().unwrap() - 1.0 / 1.2).abs() < 0.02, "{out}");
    assert!(out["iou"].as_f64().unwrap() < 0.9 && out["iou"] == out["iou_uniform"], "{out}");
    let stretched = run(&mut s, "canvas.register", json!({"images": [{"image": front}, {"image": wide}], "fit": "stretch"}));
    assert!(stretched["iou"].as_f64().unwrap() > 0.97, "{stretched}");
    assert!((stretched["iou_uniform"].as_f64().unwrap() - out["iou"].as_f64().unwrap()).abs() < 0.01, "{stretched}");
}

/// `symmetric_x` mirrors about the registered centre line, origin_world's x, and refuses a part
/// whose middle is off that line; the sketch planes run through origin_world in depth.
#[test]
fn symmetric_x_uses_the_registered_centre_line_and_planes_follow_origin_world() {
    let mut s = Session::default();
    let front = reference("centre-front.png", &dark_on_white(160, 80, |x, y| (40.0..120.0).contains(&x) && (20.0..60.0).contains(&y)));
    let side = reference("centre-side.png", &dark_on_white(100, 80, |x, y| (20.0..80.0).contains(&x) && (20.0..60.0).contains(&y)));
    let out = run(
        &mut s,
        "solid.from_views",
        json!({"body_name": "Moved", "symmetric_x": true, "views": [
            {"view": "front", "image": front, "mm_per_px": 0.5, "origin_world": [10, 0, 0]},
            {"view": "side", "image": side, "mm_per_px": 0.5, "origin_world": [10, 0, 0]},
        ]}),
    );
    let (lo, hi) = (vec3(&out["box_mm"][0]), vec3(&out["box_mm"][1]));
    assert!((lo[0] - (-10.0)).abs() < 0.3 && (hi[0] - 30.0).abs() < 0.3, "symmetric about x = 10: {out}");
    // The centre line through the block's left part: refused, not widened.
    let e = s
        .execute(
            "solid.from_views",
            &json!({"body_name": "Off", "symmetric_x": true, "views": [{"view": "front", "image": front, "mm_per_px": 0.5, "origin_px": [50, 60]}, {"view": "side", "image": side, "mm_per_px": 0.5}]}),
        )
        .unwrap_err()
        .to_string();
    assert!(e.contains("centred"), "{e}");
    // A front view registered at y = 50 with a 10 mm depth spans y 45 to 55.
    let out = run(&mut s, "solid.from_views", json!({"body_name": "Deep", "depth_mm": 10, "views": [{"view": "front", "image": front, "mm_per_px": 0.5, "origin_world": [0, 50, 0]}]}));
    let (lo, hi) = (vec3(&out["box_mm"][0]), vec3(&out["box_mm"][1]));
    assert!((lo[1] - 45.0).abs() < 1e-6 && (hi[1] - 55.0).abs() < 1e-6, "{out}");
    // Errors name the command they come from.
    let e = s.execute("view.capture", &json!({"path": capture_path("named"), "bodies": ["nope"]})).unwrap_err().to_string();
    assert!(e.contains("view.capture") && !e.contains("inspect.silhouette"), "{e}");
}
