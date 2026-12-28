# Vendored crates

`sdocx/` is [sdocx](https://github.com/twangodev/sdocx) 1.1.0 (GPL-3.0) from crates.io,
without its tests and examples, with two changes:

- `src/note.rs`, `parse_object_spans`: some Samsung Notes files store pictures and recordings inside the
  typed text without the two trailing layout fields. sdocx (up to 2.0.0) refuses to open
  those notes ("embedded object size … exceeds its …-byte span"). They now read as a
  normal block.
- `src/render.rs`, `DocumentTextCache::body_lines`: new; gives the position of each line of
  the typed text on a page, so that the editor can edit it in place.
