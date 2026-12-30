# Android companion, first slice
Job: "Hull needs an answer and I am away from the Mac." Connect, open the Inbox, read the question and its evidence, choose or type one answer, see that the Mac recorded it, then read the result.
This slice is a private sample. It has no network, QR code, address or real Mac: every screen says **Sample**, and the Mac's approval is simulated.

## Screens
1. **Connect**: what this is, then **Start pairing**.
2. **Compare code**: the same six digits on the phone and "Office Mac". **The codes match** waits for approval; **Cancel** returns. A separate, clearly labelled **Simulate approval on Office Mac** stands in for the host.
3. **Inbox**: **Needs you** and **Answered** tabs, the shared question row. Pull to refresh; there are no live updates. A **Sample scenario** control picks: Normal, Offline, Lost confirmation, Not received, Already answered, Withdrawn.
4. **Question**: seat and project on Office Mac, the question, the attached read-only excerpt with its file name, the choices, and, when the question accepts typed text, one answer field.
5. **Answered**: the recorded answer, when and by whom, then **Result** when the task has delivered one.
6. **Result**: the Delivered text, read only.

## Answering
- One answer source. Picking a choice keeps anything typed but dims it; typing clears the selection and the choices stay visible, dimmed. There is no note with a choice.
- A question that only allows set values has no answer field.
- **Answer** is the one primary button, beside the answer field, above the navigation bar or keyboard, disabled until a choice or text exists. With no field it is full width.
- While sending, choices and field are read only and shown at half strength, and the button reads "Sending" with the Hull spinner.
- **Checking**: a lost confirmation shows "Checking whether your answer arrived". Hull reconciles the same command before offering **Retry**; it never sends twice on its own.
- **Not received**: when Office Mac confirms it never got the answer, show "Your answer didn’t arrive" and **Retry**, which sends the same answer once.
- First answer wins. **Already answered** shows the recorded answer read only and says the draft was not sent. **Withdrawn** shows the reason and no controls.
- **Offline**: keep the last loaded content and the draft, say "Office Mac can't be reached · Last seen 14:10", disable Answer, offer **Try again**. Never an empty Inbox.

## Android behaviour
- System Back: Result to Answered, Question to Inbox (draft kept), Inbox leaves the app, Compare code to Connect.
- Top app bar with the back arrow; text uses the Android text styles in sp so system font size applies. Body scrolls under a fixed bar; question and evidence start at the top.
- Keyboard: the answer field and Answer stay above it; the question and evidence scroll. The choices stay visible, dimmed and unselected, while typing.
- Targets are at least 48 dp. Light and dark follow the system through the same semantic colour tokens.
- TalkBack: title, question, excerpt (with file name), choices as one radio group with selected state, field, Answer. Sending, checking, offline and recorded states are live announcements. Scenario and Sample labels are read.
- One pane at every width. A list beside the question is not part of this slice.

## Motion
Interaction reference: OPPO [ColorOS 17](https://www.oppo.com/en/coloros17/) continuity, not its look. Standard Compose APIs only; no new dependency, blur or heavy effect.
- **Row to question:** a shared-bounds transform keeps the row's seat icon and question in place as they grow into the question screen; Back, including predictive Back, returns them to the same row and scroll position.
- **Touch:** a choice fills and ticks on press-down with a light haptic. It does not wait for the Mac.
- **Composer:** follows the keyboard's inset animation frame for frame; it never jumps or lags.
- **Tapped is not delivered:** on Answer the control changes at once to "Sending" with the spinner. The recorded panel and confirm haptic appear only after the Mac confirms. A lost confirmation goes to "Checking", never to success.
- **Reduced motion** (system animations off): no transform or slide; states cross-fade or change at once, and nothing depends on motion to be understood.
