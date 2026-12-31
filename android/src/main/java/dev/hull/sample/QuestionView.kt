package dev.hull.sample

import androidx.compose.ui.unit.Dp
import androidx.compose.ui.graphics.Color
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.animation.animateColorAsState
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.interaction.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.*
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable internal fun Glyph(kind: String, modifier: Modifier) {
    val color = colors.onSurfaceVariant
    Canvas(modifier) {
        val w = size.width
        val stroke = w / 11
        fun line(x: Float, y: Float, x2: Float, y2: Float) =
            drawLine(color, Offset(x*w, y*w), Offset(x2*w, y2*w), stroke)
        when (kind) {
            "check" -> { line(.12f,.55f,.38f,.8f); line(.38f,.8f,.9f,.24f) }
            "file" -> {
                line(.2f,.08f,.2f,.92f); line(.2f,.92f,.82f,.92f); line(.82f,.92f,.82f,.34f)
                line(.82f,.34f,.56f,.08f); line(.56f,.08f,.2f,.08f)
                line(.35f,.5f,.66f,.5f); line(.35f,.7f,.66f,.7f)
            }
            "Designer" -> {
                drawCircle(color, w*.41f, style = Stroke(stroke))
                for (i in 1..3) drawCircle(color,w*.07f,Offset(i*w/4,if (i==2) w*.29f else w*.47f))
            }
            else -> {
                drawCircle(color, w*.32f, Offset(.43f*w,.43f*w), style = Stroke(stroke))
                line(.66f,.66f,.92f,.92f)
            }
        }
    }
}

/** One row of the answer group: radio at 20 dp, text at 52 dp. The armed one fills; no outline. */
@Composable internal fun Option(label: String, selected: Boolean, enabled: Boolean = true,
                                dim: Boolean = false, note: String? = null, inset: Dp = 12.dp,
                                onClick: () -> Unit) {
    val interaction = remember { MutableInteractionSource() }
    val feedback = LocalHapticFeedback.current
    val fill by animateColorAsState(if (selected) colors.primaryContainer else Color.Transparent, label = "Armed")
    Row(full.heightIn(min = 52.dp).alpha(if (dim) .5f else 1f).background(fill)
        .selectable(selected, interaction, ripple(), enabled, Role.RadioButton) {
            if (!selected) feedback.performHapticFeedback(HapticFeedbackType.SegmentTick)
            onClick()
        }
        .pressed(interaction).padding(start = 20.dp - inset, end = 20.dp - inset, top = 14.dp, bottom = 14.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        RadioButton(selected, null, Modifier.size(20.dp))
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(label, fontSize = 14.sp, lineHeight = 20.sp)
            if (note != null) Text(note, fontSize = 14.sp, lineHeight = 20.sp, color = colors.onSurfaceVariant,
                maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
    }
}

@Composable private fun Notice(title: String, message: String, warning: Boolean = false) {
    val color = if (warning) colors.error else colors.onSurface
    Column(full.then(announce).border(1.dp, if (warning) color else colors.outline, rounded).padding(12.dp)) {
        Text(title, style = MaterialTheme.typography.titleSmall, color = color)
        Text(message, style = MaterialTheme.typography.bodyMedium, color = colors.onSurfaceVariant)
    }
}

@Composable internal fun OfflineNotice(detail: Boolean) {
    Notice("Office Mac can’t be reached", if (detail) "Last seen 14:10. Your answer is kept here."
        else "Last seen 14:10. Showing what was loaded.", true)
}

/** A 20 dp icon column at 20 dp, then content at 52 dp, the sheet's two edges. */
@Composable private fun Edge(icon: String?, line: Dp = 16.dp, content: @Composable ColumnScope.() -> Unit) {
    Row(full.padding(horizontal = 20.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Box(Modifier.width(20.dp).height(line), Alignment.Center) {
            if (icon != null) Glyph(icon, Modifier.size(16.dp))
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp), content = content)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable internal fun ColumnScope.QuestionView(row: Session.Row, reconnect: () -> Unit, done: () -> Unit) {
    val q = row.question
    val state = row.decision
    val feedback = LocalHapticFeedback.current
    var previous by remember(row) { mutableStateOf(state) }
    val scroll = remember(row) { ScrollState(0) }
    LaunchedEffect(row, state) {
        if (state is Decision.Recorded && previous !is Decision.Recorded && !state.elsewhere) {
            feedback.performHapticFeedback(HapticFeedbackType.Confirm)
        }
        if (previous != state) scroll.scrollTo(0)
        previous = state
    }
    // Writing takes the group's place, so nothing is left half cut above the keyboard.
    val writing = row.own && !row.closed
    // Set by the tap that arms writing, so reopening the sheet does not raise the keyboard.
    var raise by remember(row) { mutableStateOf(false) }
    val focus = LocalFocusManager.current
    // With large text the body outgrows the space above the keyboard; keep the field whole.
    val typing = writing && WindowInsets.isImeVisible
    LaunchedEffect(typing, scroll.maxValue) { if (typing) scroll.scrollTo(scroll.maxValue) }
    Column(full.weight(1f, fill = false).verticalScroll(scroll), verticalArrangement = Arrangement.spacedBy(24.dp)) {
        val notice: (@Composable () -> Unit)? = when (state) {
            Decision.Checking -> { { Notice("Checking whether your answer arrived",
                "Hull is asking Office Mac about the same answer. Nothing is sent twice.") } }
            Decision.NotReceived -> { { Notice("Your answer didn’t arrive", "Retry sends the same answer once.", true) } }
            Decision.Withdrawn -> { { Notice("Question withdrawn", if (q == questions.first())
                "Reviewer withdrew it: the 07:10 crew was confirmed." else "${q.seat} withdrew this question.") } }
            Decision.Offline -> { {
                OfflineNotice(true)
                TextButton(reconnect, full) { Text("Try again") }
            } }
            Decision.Conflict -> { { Notice("Question changed", "Your answer was not sent. Refresh the Inbox.") } }
            is Decision.Recorded -> if (state.elsewhere) {
                { Notice("Already answered", "Another device answered first. Your answer was not sent.") }
            } else null
            is Decision.Open -> null
        }
        if (notice != null) Column(Modifier.padding(horizontal = 20.dp)) { notice() }
        if (state is Decision.Recorded) {
            Edge("check") {
                Column(announce) {
                    Caption(if (state.elsewhere) "Answered on Office Mac · 2m ago" else "Sent to Office Mac · just now")
                    Text(q.label(state.answer.response), fontSize = 14.sp, lineHeight = 20.sp)
                }
            }
        } else if (q.excerpt.isNotEmpty()) {
            Box(Modifier.semantics(mergeDescendants = true) {}) {
                Edge("file") {
                    Caption("${q.file} · read only")
                    val bar = colors.outline
                    Text("“${q.excerpt}”", Modifier.drawBehind {
                        drawRect(bar, size = Size(2.dp.toPx(), size.height))
                    }.padding(start = 12.dp), fontSize = 14.sp, lineHeight = 20.sp)
                }
            }
        }
        if (writing) Own(row, raise) { raise = false } else if (!row.closed) Answers(row) { raise = true }
    }
    // More below the fold: a hairline says so.
    if (scroll.canScrollForward) HorizontalDivider(color = colors.outline)
    val label = when {
        row.closed -> "Done"
        row.sending -> "Sending"
        state == Decision.Checking -> "Checking"
        state == Decision.NotReceived -> "Retry"
        row.own -> if (row.draft.isBlank()) "Write your answer" else "Send my words"
        row.choice != null -> "Send this choice"
        else -> "Choose an answer"
    }
    val touch = remember { MutableInteractionSource() }
    val armed = row.closed || row.canSend
    Button({ if (row.closed) done() else { focus.clearFocus(); row.send() } },
        full.windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.ime))
            .padding(start = 12.dp, end = 12.dp, top = 12.dp, bottom = 12.dp)
            .heightIn(min = 56.dp).pressed(touch).then(announce),
        enabled = armed, interactionSource = touch,
        // Unarmed it is a plain label, so only a button that will send looks like one.
        colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary,
            disabledContainerColor = Color.Transparent, disabledContentColor = colors.onSurfaceVariant)) {
        if (row.busy) { Spinner(); Spacer(Modifier.width(8.dp)) }
        Text(label, fontSize = 16.sp)
    }
}

/** One radio group on one surface, so it reads as one choice. */
@Composable private fun Answers(row: Session.Row, writes: () -> Unit) {
    val q = row.question
    val kept = row.draft.takeIf { it.isNotBlank() }?.let { "Not sending: $it" }
    Column(full.padding(horizontal = 12.dp).clip(RoundedCornerShape(16.dp)).background(colors.surfaceVariant)
        .selectableGroup()) {
        q.choices.forEachIndexed { i, label ->
            if (i > 0) HorizontalDivider(Modifier.padding(start = 40.dp), color = colors.outline)
            Option(label, row.choice == i, !row.locked, row.busy) { row.choose(i) }
        }
        if (q.acceptsText) {
            HorizontalDivider(Modifier.padding(start = 40.dp), color = colors.outline)
            Option("Write your own", row.own, !row.locked, row.busy, kept) {
                writes()
                row.write()
            }
        }
    }
}

/** The field in place of the group. The listed answers are one tap away and the words are kept. */
@Composable private fun Own(row: Session.Row, raise: Boolean, raised: () -> Unit) {
    val focus = remember { FocusRequester() }
    val manager = LocalFocusManager.current
    LaunchedEffect(raise) {
        if (raise) {
            focus.requestFocus()
            raised()
        }
    }
    Column(full) {
        Text("Your answer", Modifier.padding(start = 52.dp, bottom = 6.dp), fontSize = 12.sp,
            color = colors.onSurfaceVariant)
        BasicTextField(row.draft, row::type, full.padding(horizontal = 12.dp).focusRequester(focus)
            .alpha(if (row.busy) .5f else 1f).semantics { contentDescription = "Your answer" }
            .border(1.dp, colors.outline, RoundedCornerShape(16.dp))
            .padding(start = 40.dp, end = 16.dp, top = 16.dp, bottom = 16.dp),
            readOnly = row.locked, maxLines = 4,
            textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.onSurface),
            cursorBrush = SolidColor(colors.primary))
        if (!row.locked) TextButton({ manager.clearFocus(); row.list() }, Modifier.padding(start = 40.dp)) {
            Text("Choose a listed answer", fontSize = 12.sp)
        }
    }
}
