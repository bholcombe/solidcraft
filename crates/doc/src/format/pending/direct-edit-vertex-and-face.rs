//! Two direct-edit features for bodies whose faces are all flat. `move_vertex` saves the corner it
//! moves (`at`), a point on each face around it (`corner`, named, so the corner is found again
//! where those faces meet after earlier edits), where it goes (`to`, or `offset` from the corner,
//! or `target`: a point on each face around a corner of `target_body`) and its `body`.
//! `rotate_face` saves the picked face (`face`), the axis (`origin`, `axis`, and `axis_faces`: a
//! point on each of the two faces along a picked edge, so the axis follows that edge), the
//! `angle` expression (right-handed about `axis`) and its `body`. Older designs need no
//! transformation, since they have neither feature. The last release opens such a design with a
//! warning, skips these features, and keeps what it can't read when it saves.
