# Android study: Inbox → question → answer → back
This replaces the direction in [android.md](android.md) for this journey. Pairing, results and failure states are not part of the study; android.md still describes their rules and will be redrawn only after this is accepted.

## What ColorOS 17 actually does
Watched as frames from OPPO's own clips: `fluid-motion.mp4` and `flexible-feedback.mp4` on [the story page](https://www.oppo.com/en/newsroom/stories/oppo-color-os-17-smooth/), and the launch reel on [coloros17](https://www.oppo.com/en/coloros17/).

| Clip, time | Frame by frame |
|---|---|
| Lock to Home, 2.0–2.8 s at 30 fps | One clock. Its two lines ("10", "30") slide past each other and settle as "10:30". There is never a second clock fading in. Digits keep full opacity and overlap mid-way. |
| Same | Icons arrive from large and near, slightly below, and shrink into their grid; the dock follows a few frames later. Fast first, long soft settle (about 0.5 s of motion, most of the distance in the first 0.2 s). The wallpaper never fades. |
| Call screen, End pressed, 3.0–4.6 s at 15 fps | While held the button lifts, narrows and brightens; released, it drops, widens past rest and settles. Feedback starts on touch-down, not on release. |
| Call screen, Mute, 1.8–2.5 s | The circle fills from dim to white in place over a few frames; nothing else moves. |
| More menu, 5.6–6.4 s at 30 fps | The panel grows out of the button that opened it, small and faint to full, overshooting slightly upward. |
| Same, finger moving | One highlight slides from Hold to Add call to Switch to video call, following the finger, never two at once. |
| Player demo (Lead's reference cut) | A soft light starts under the fingertip on the scrubber, a transport button or empty card and stays in that area while the finger is down; it follows a drag and fades where it was. The rest of the card does not react. On Next, only the artwork and title change; the card stays. |
| Launch reel | "Create" and "+" separate as one liquid shape; the music island grows in place from a capsule to a card. Surfaces change size; they do not cross-fade into different surfaces. |

Taken: one object that travels, growth from the thing touched, touch-down feedback, one sliding selection, opaque surfaces. Not taken: glass, glows, wallpaper effects. These are marketing renders, so timings are estimates, not OPPO's values.

## Shape and hierarchy
- **Inbox:** large title, then each question as a card (seat icon, question in 18 sp medium, "Seat · project · age"). Nothing else competes; **Sample** is one small chip in the header that opens the scenario sheet.
- **Question:** an opaque sheet of content height over the Inbox, which stays put under a scrim. Grabber, the same header as the row, evidence, three choices, one button. Everything you touch is in the lower half.

## One armed answer
One radio group: choice 1, choice 2, **Write your own**. Exactly one is armed or none is.
| State | Button |
|---|---|
| Nothing armed | "Choose an answer", disabled |
| A choice armed | "Send this choice" |
| Own armed, empty | "Write your answer", disabled |
| Own armed, text | "Send my words" |

- Arming "Write your own" opens the field inside that option and raises the keyboard.
- Arming a choice keeps the typed draft and shows it under the group as "Your words (not sending): …". Arming own again restores it.
- One selection outline slides between options. The button label changes with it.
- Sent: the choices give way to the recorded answer and **Done**. Back on the Inbox the same row reads "Answered just now" for 1.2 s, then leaves; the list closes the gap.

## Motion
One progress value, 0 (row) to 1 (sheet), drives everything. Spring: damping 0.86, stiffness 380.
- **Open:** the sheet's top, sides and corners grow from the touched row's bounds. The header is one composable at one width and style, so it only travels; it never reflows, scales or cross-fades, and the row's slot stays empty while it is away. Content below is uncovered by the growing sheet, not faded in. Scrim follows progress.
- **Finger:** dragging the grabber, or the body when scrolled to the top, moves progress 1:1. Release closes above 600 dp/s downward or below 0.65, otherwise returns.
- **Interrupt and reverse:** any touch, Back or tap during motion takes over from the current value and velocity.
- **Predictive Back:** progress = 1 − 0.35 × gesture while held; commit goes to 0, cancel to 1.
- **Return:** to the same row at the same scroll position.
- **Local feedback:** the pressed tint starts at the touch point and is clipped to the touched row, option or button (the bounded Compose ripple). Nothing outside it changes on press.
- **Touch:** rows, options and button scale to 0.97 on touch-down and spring back (damping 0.6, stiffness 700). A light haptic when an answer is armed; a confirm haptic only after the Mac confirms.
- **Keyboard:** the sheet's bottom follows the IME inset frame by frame; the body scrolls; the header stays.
- **Never:** whole-page fades, two copies of a title, see-through surfaces over text.

## Reduced motion
When system animations are off: the sheet appears and disappears at once, no scale, no slide of the selection outline, no predictive preview. Drag still works and snaps. State changes are announced to TalkBack; focus goes to the title on open and back to the row on close.

## Frames
`Android study · 1-inbox` … `7-returned`, light and dark. `2-opening` is one instant of the motion, not a state. The dashed slot marks the row’s kept space; the app draws it empty.
