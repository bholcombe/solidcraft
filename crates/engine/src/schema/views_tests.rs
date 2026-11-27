use super::{CanvasRegisterParams, CompareViewsParams, FromViewsParams, ViewCaptureParams};
use crate::schema::input_schema_for;
use crate::schema::tests::assert_keys;

#[test]
fn schemas_and_the_key_check_agree() {
    assert_keys(
        input_schema_for::<ViewCaptureParams>(),
        &["bodies", "height_px", "margin_px", "mm_per_px", "origin_world", "ortho", "path", "style", "view", "width_px"],
    );
    assert_keys(input_schema_for::<FromViewsParams>(), &["body_name", "curves", "depth_mm", "resolution", "symmetric_x", "tolerance_px", "views"]);
    assert_keys(input_schema_for::<CompareViewsParams>(), &["bodies", "overlay_dir", "views"]);
    assert_keys(input_schema_for::<CanvasRegisterParams>(), &["fit", "images", "landmarks", "merge", "merged_path", "mirror", "overlay_path"]);
}
