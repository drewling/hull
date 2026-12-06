# Alpha audit

This is the remaining work from the alpha review. Keep the original item IDs so ongoing work can refer to them. Remove a task when it lands. The [product goals](../GOAL.md) define the release bar.

## A4. Model picker

The original target was under 700 lines across the model controls. The composer and default-model selector now [share a menu](https://github.com/tayoonabule/hull/pull/6390). Review the remaining focus restoration, save retry and send-blocking logic together. Preserve keyboard navigation, accessibility, drafts and recovery when a model change fails.

## C. FigCraft cleanup

Compare the revised components and screens in the live **Hull · Product design** file.

- **C1–C2.** Group the design system into Foundations, Atoms, Molecules and Organisms. Consolidate duplicate controls and keep variants for states the app displays.
- **C3.** Bind glass layers to the shared style, including the composer panel. Remove unused opaque variants and stray blurs.
- **C4–C5.** Resolve remaining structure findings and run the structure and layout lints together. Compare screen exports before and after and retain the visible states. The signed [screen sweep](https://github.com/tayoonabule/hull/pull/6447) left light-mode focus rings unchecked.

The sweep and real-model smoke results are recorded in that PR. Run the release smoke against the candidate as specified in [GOAL.md](../GOAL.md).
