//! Three features for bodies whose faces are all flat. `bevel_planar` saves the picked `edges`
//! (empty: every edge of `body`), the `distance` expression and its `body`, with the edges' names
//! and references as a chamfer saves them. `move_vertices` saves the picked `corners`, a point on
//! each face around each corner (`corner_faces`, `face_counts` per corner, named so the corners
//! are found again after earlier edits), where they go (`to` per corner, or `offset`, or
//! `matrix`: 12 numbers) and its `body`. `split_face_line` saves the picked `face`, the line's
//! ends (`from`, `to`) and its `body`. Older designs need no transformation, since they have none
//! of these features. The last release opens such a design with a warning, skips these features,
//! and keeps what it can't read when it saves.
