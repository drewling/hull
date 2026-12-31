package dev.hull.sample

import androidx.compose.animation.core.*
import androidx.compose.animation.animateColorAsState
import androidx.compose.foundation.shape.RoundedCornerShape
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
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.*
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable internal fun Glyph(kind: String, modifier: Modifier) {
    val color = when (kind) { "back" -> colors.onSurface; "file" -> colors.onSurfaceVariant; else -> colors.tertiary }
    Canvas(modifier) {
        val w = size.width
        val stroke = w / 11
        fun line(x: Float, y: Float, x2: Float, y2: Float) =
            drawLine(color, Offset(x*w, y*w), Offset(x2*w, y2*w), stroke)
        when (kind) {
            "back" -> {
                line(.12f,.5f,.88f,.5f); line(.12f,.5f,.5f,.12f); line(.12f,.5f,.5f,.88f)
            }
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

@Composable internal fun Spinner() {
    val angle by rememberInfiniteTransition(label = "Hull").animateFloat(0f, 360f,
        infiniteRepeatable(tween(1200, easing = LinearEasing)), label = "Waiting")
    val ink = LocalContentColor.current
    Canvas(Modifier.size(14.dp).graphicsLayer { rotationZ = angle }) {
        val w = size.width
        drawArc(ink, 0f, 180f, true, Offset(.2f*w, -.12f*w), Size(.6f*w, .64f*w))
        drawRect(ink, Offset(.2f*w, .57f*w), Size(.6f*w, .42f*w))
    }
}

@Composable internal fun Option(label: String, selected: Boolean, enabled: Boolean = true,
                                dim: Boolean = false, onClick: () -> Unit) {
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val fill by animateColorAsState(if (selected || pressed) colors.primaryContainer else colors.surfaceVariant,
        tween(if (pressed) 45 else 140), label = "Choice fill")
    val scale by animateFloatAsState(if (pressed) .985f else 1f,
        spring(stiffness = Spring.StiffnessMediumLow, dampingRatio = Spring.DampingRatioNoBouncy), label = "Choice press")
    val feedback = LocalHapticFeedback.current

    Row(full.heightIn(min = 56.dp).graphicsLayer { scaleX = scale; scaleY = scale }
        .alpha(if (dim && !pressed) .5f else 1f).clip(rounded)
        .background(fill)
        .then(if (selected || pressed) Modifier.border(1.dp, colors.primary, rounded) else Modifier)
        .selectable(selected, interaction, ripple(), enabled, Role.RadioButton) {
            if (!selected) feedback.performHapticFeedback(HapticFeedbackType.SegmentTick)
            onClick()
        }
        .padding(horizontal = 14.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        RadioButton(selected, null, Modifier.size(18.dp))
        Text(label, lineHeight = 20.sp)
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

@Composable internal fun ColumnScope.QuestionView(row: Session.Row, shared: @Composable (String) -> Modifier,
                                                reconnect: () -> Unit, result: () -> Unit) {
    val q = row.question
    val state = row.decision
    val feedback = LocalHapticFeedback.current
    var previous by remember { mutableStateOf(state) }
    val scroll = rememberScrollState()
    val focus = LocalFocusManager.current
    LaunchedEffect(state) {
        if (state is Decision.Recorded && previous !is Decision.Recorded && !state.elsewhere) {
            feedback.performHapticFeedback(HapticFeedbackType.Confirm)
        }
        previous = state
        scroll.scrollTo(0)
    }
    Column(full.weight(1f).verticalScroll(scroll).padding(horizontal = 16.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp)) {
        when (state) {
            Decision.Checking -> Notice("Checking whether your answer arrived",
                "Hull is asking Office Mac about the same answer. Nothing is sent twice.")
            Decision.NotReceived -> Notice("Your answer didn’t arrive", "Retry sends the same answer once.", true)
            Decision.Withdrawn -> Notice("Question withdrawn", if (q == questions.first()) "Reviewer withdrew it: the 07:10 crew was confirmed." else "${q.seat} withdrew this question.")
            Decision.Offline -> OfflineNotice(true)
            Decision.Conflict -> Notice("Question changed", "Your answer was not sent. Refresh the Inbox.")
            is Decision.Recorded -> if (state.elsewhere) Notice("Already answered",
                "Another device answered first. Your answer was not sent.")
            is Decision.Open -> Unit
        }
        if (state == Decision.Offline) TextButton(reconnect, full) { Text("Try again") }
        Heading(q.title, shared(q.title))
        if (state is Decision.Recorded) {
            Column(full.then(announce).background(colors.surfaceVariant, rounded).padding(12.dp)) {
                Caption(when {
                    state.elsewhere -> "Answered on Office Mac · 2m ago"
                    q.previous != null -> "You answered ${q.age} ago"
                    else -> "You answered just now"
                })
                Text(q.label(state.answer.response), style = MaterialTheme.typography.bodyMedium)
            }
            row.result?.let {
                Row(full.heightIn(min = 48.dp).clip(rounded).border(1.dp, colors.outline, rounded)
                    .clickable(role = Role.Button, onClick = result).padding(12.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    Glyph("file", Modifier.size(16.dp))
                    Spacer(Modifier.width(8.dp))
                    Text("Result · ${it.title}", Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                    Text("›", color = colors.onSurfaceVariant)
                }
            }
        } else {
            Column(full.background(colors.surfaceVariant, rounded).semantics(mergeDescendants = true) {}
                .padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Glyph("file", Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                    Caption("${q.file} · read only")
                }
                Row(full.height(IntrinsicSize.Min)) {
                    Spacer(Modifier.width(2.dp).fillMaxHeight().background(colors.outline))
                    Text("“${q.excerpt}”", Modifier.padding(start = 12.dp), lineHeight = 21.sp)
                }
            }
        }
        if (!row.closed) {
            Text("Choose an answer", style = MaterialTheme.typography.labelLarge)
            Column(full.selectableGroup(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                q.choices.forEachIndexed { i, label ->
                    Option(label, row.choice == i, !row.locked, row.busy || (row.choice == null && row.draft.isNotBlank())) {
                        focus.clearFocus()
                        row.choose(i)
                    }
                }
            }
        }
    }
    if (!row.closed) Composer(row)
}

@Composable private fun Composer(row: Session.Row) {
    val focus = LocalFocusManager.current
    var focused by remember { mutableStateOf(false) }
    HorizontalDivider(color = colors.outline)
    if (row.question.acceptsText && row.choice == null && row.draft.isNotBlank() && !row.locked) {
        Box(full.padding(start = 16.dp, top = 10.dp, end = 16.dp)) {
            Caption("Sends your words instead of a choice")
        }
    }
    Row(full.padding(horizontal = 16.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        val custom = row.question.acceptsText
        if (custom) BasicTextField(row.visibleDraft, row::type,
            modifier = Modifier.weight(1f).heightIn(min = 48.dp).onFocusChanged { focused = it.isFocused }
                .border(1.dp, if (focused) colors.primary else colors.outline, RoundedCornerShape(24.dp))
                .alpha(if (row.choice != null || row.busy) .5f else 1f)
                .semantics { contentDescription = "Write an answer" },
            readOnly = row.locked, maxLines = 3,
            textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.onSurface),
            cursorBrush = SolidColor(colors.primary), decorationBox = { input ->
                Box(full.padding(horizontal = 16.dp, vertical = 10.dp), Alignment.CenterStart) {
                    if (row.visibleDraft.isEmpty()) Text("Write an answer", color = colors.onSurfaceVariant)
                    input()
                }
            })
        val label = when {
            row.sending -> "Sending"
            row.decision == Decision.Checking -> "Checking"
            row.decision == Decision.NotReceived -> "Retry"
            else -> "Answer"
        }
        Action(label, if (custom) announce else full.then(announce), enabled = row.canSend, loading = row.busy) {
            focus.clearFocus()
            row.send()
        }
    }
}
