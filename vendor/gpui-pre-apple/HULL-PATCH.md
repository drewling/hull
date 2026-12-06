# Hull patch to gpui-pre-apple 0.3.15

Published `gpui-pre-apple` 0.3.15 plus the renderer half of the glass cutout in `../gpui-pre`.

- `vendor/gpui/src/scene.rs`: the same `BorderStyle::Clear = 2` variant. `build.rs` runs cbindgen on this
  snapshot of gpui to generate the shader header, so without it `BorderStyle_Clear` is undefined and the
  Metal library fails to build at startup.
- `src/shaders.metal`: `is_opaque_rectangle` excludes `BorderStyle_Clear` quads, so a square-cornered
  cutout is not drawn by the opaque pass.
- `src/metal_renderer.rs`: `glass_cutout_pipeline_state` is the quad pipeline with source factor
  Zero and destination factor OneMinusSourceAlpha, which clears the target where the quad covers.
  `Quads` batches are split into runs of normal and `Clear` quads; `draw_quads` takes a `clear` flag
  to choose the pipeline.

Drop this patch when upstream gains an equivalent.
