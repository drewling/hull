**[The Apple Doesn’t Fall Far From the Tree](https://www.raphaelsalaja.com/work/apple)** by Raphael Salaja, published on 4 November 2026. He reverse-engineered Apple’s springs and transitions, checked them against recordings, and made a web package with interactive demos. Most measurements came from the iOS Simulator, rather than a physical phone. [He inspected Apple’s animation settings and code, sampled animations at 120 times per second, and tested his implementation against those recordings.](https://www.raphaelsalaja.com/work/apple)

## The useful bit: three spring presets

Rather than one universal animation timing, Apple uses springs with different amounts of bounce. These are the three named SwiftUI presets Salaja measured:

- **Smooth:** `0.5s` response, `1.0` damping, `0` bounce. No overshoot. Good default for panels, windows and movement that should feel composed.
- **Snappy:** `0.5s` response, `0.85` damping, `0.15` bounce. Very slight overshoot. Good for responsive interface elements and state changes.
- **Bouncy:** `0.5s` response, `0.7` damping, `0.3` bounce. Noticeable overshoot. Better for playful or emphasized interactions, used sparingly.

[His measurements put snappy’s overshoot below 1% and bouncy’s at roughly 5%. He also measured `.interactiveSpring` at a `0.15s` response and `0.85` damping, intended for motion following a finger.](https://www.raphaelsalaja.com/work/apple)

**Important:** spring *response* is not the same as a hard animation duration. The spring can continue settling after that time. Damping controls how much it oscillates: `1` means no overshoot; lower values are bouncier.

## How to use them

### In SwiftUI

The presets are built in, so you don’t need to reproduce the physics yourself:

```swift
withAnimation(.smooth) {
    isOpen.toggle()
}

withAnimation(.snappy) {
    isSelected.toggle()
}

withAnimation(.bouncy) {
    showConfirmation.toggle()
}
```

You can also tune a preset, or create a custom spring:

```swift
withAnimation(.snappy(duration: 0.35)) {
    isOpen.toggle()
}

withAnimation(.spring(duration: 0.5, bounce: 0.15)) {
    isOpen.toggle()
}
```

Apple describes its presets as starting points that can be tuned to the interaction, rather than values that must be used unchanged. Apple’s WWDC session covers both the presets and custom duration and bounce parameters.

### On the web with Motion

The author packaged the measured presets so you can use them directly:

```bash
npm install @web-kits/springboard motion
```

```jsx
import { motion } from "motion/react";
import { swiftui } from "@web-kits/springboard/motion";

<motion.div
  animate={{ x: isOpen ? 200 : 0 }}
  transition={swiftui.snappy}
/>
```

The package also includes an export for converting springs to CSS `linear()` easing. The tradeoff is that a baked CSS curve cannot carry the current spring velocity into a new target when interrupted; a live spring is better for interactions users can reverse midway. [The author documents both approaches and provides examples.](https://www.raphaelsalaja.com/work/apple)

### If your animation library needs physics values

These are the approximate equivalents using **mass 1**, calculated from the author’s conversion:

- **Smooth:** `stiffness: 157.9`, `damping: 25.1`
- **Snappy:** `stiffness: 157.9`, `damping: 21.4`
- **Bouncy:** `stiffness: 157.9`, `damping: 17.6`
- **Interactive:** `stiffness: 1754.6`, `damping: 71.2`

For example, in Motion:

```jsx
transition={{
  type: "spring",
  mass: 1,
  stiffness: 157.9,
  damping: 21.4
}}
```

These are a useful starting point, although different animation engines can handle settling and interruption differently.

## Other Apple timings he found

For more specific effects, rather than general UI presets:

- **Opening an iPhone app:** `0.24s` response, damping `1`.
- **Closing it:** `0.336s` response, damping `1`.
- **Home screen behind the app:** `0.7s` response, damping `0.88`; it scales down to `0.88`.
- **macOS Genie minimize:** approximately `0.5s`, with a mesh deformation rather than a simple scale. [These are measurements of particular system transitions, not a universal rule for all Apple UI.](https://www.raphaelsalaja.com/work/apple)

There are ordinary easing curves too: Apple’s standard `ease`, `ease-in`, `ease-out`, and `ease-in-out` match the corresponding CSS Bézier keywords. The article reports SwiftUI’s default `.easeInOut` at `0.35s`. [Those are fixed curves, unlike the interruptible spring presets.](https://www.raphaelsalaja.com/work/apple)

**My practical recommendation:** start with **smooth** for larger surfaces and **snappy** for smaller interactive changes. Reserve **bouncy** for moments where you actually want to draw attention. For reduced-motion settings, offer a short fade or an immediate change instead of large movement.
