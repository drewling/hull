# GPUI Windows backend

Hull vendors `gpui-pre-windows` 0.3.15 from the Zed snapshot at `a36d4850f3c087bfef8a3552e2e15d72d97efdf4`. The source crate checksum is `b0613af77cece0b3ed9086a77a4f799010ff9f0ce2be32766e5eea738a7c1858`. The Apache 2.0 license is included.

The Windows backend verifies Desktop Acrylic through DWM before the first window reveal. It uses an opaque surface when system preferences disallow transparency or DWM cannot confirm the setting. Changes to the effective mode use GPUI's existing appearance callback so Hull can repaint its sidebar and root surface.
