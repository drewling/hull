package dev.hull.sample

import android.animation.ValueAnimator
import androidx.activity.compose.PredictiveBackHandler
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.spring
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Outline
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.*
import androidx.compose.ui.util.lerp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch

/** The space above the sheet's title, holding the drag handle. */
private val HANDLE = 20.dp

/** One progress value from the Inbox row (0) to the open sheet (1), plus the finger's pull. */
internal class SheetMotion(private val scope: CoroutineScope) {
    val progress = Animatable(0f)
    val pull = Animatable(0f)
    private var pulled = 0f
    val present by derivedStateOf { progress.value > 0f }
    var shown: Any? = null

    /** Retargets from wherever the sheet is now, keeping its velocity. */
    suspend fun settle(target: Float) {
        pulled = 0f
        // Read each time: the system setting can change while the app is open.
        if (!ValueAnimator.areAnimatorsEnabled()) {
            progress.snapTo(target)
            pull.snapTo(0f)
        } else coroutineScope {
            launch { progress.animateTo(target, spring(.86f, 380f, .001f)) }
            launch { pull.animateTo(0f, spring(.86f, 380f, .5f)) }
        }
    }

    fun grab() { pulled = pull.value }
    val held get() = pulled > 0f
    fun drag(delta: Float): Float {
        val before = pulled
        pulled = (pulled + delta).coerceAtLeast(0f)
        val next = pulled
        scope.launch { pull.snapTo(next) }
        return pulled - before
    }

    fun release(velocity: Float, height: Int, fling: Float, close: () -> Unit) {
        if (velocity > fling || 1f - pulled / height.coerceAtLeast(1) < .65f) close()
        else scope.launch { settle(1f) }
    }

    fun abandonBack() { scope.launch { settle(1f) } }
}

/** A rounded top and a bottom edge that reveals the content as the sheet grows out of its row. */
private class Reveal(val inset: Float, val top: Float, val height: Float, val radius: Float, val foot: Float) : Shape {
    override fun createOutline(size: Size, layoutDirection: LayoutDirection, density: Density): Outline {
        val corner = CornerRadius(radius)
        return Outline.Rounded(RoundRect(inset, top, size.width - inset, height, corner, corner, CornerRadius(foot), CornerRadius(foot)))
    }
}

@Composable internal fun Sheet(
    motion: SheetMotion, open: Boolean, key: Any, origin: () -> Rect?,
    close: () -> Unit, reopen: () -> Unit,
    content: @Composable ColumnScope.(drag: Modifier) -> Unit
) {
    LaunchedEffect(open, key) {
        // Another row's sheet starts at that row, not where the last one was.
        if (open && motion.shown != key) motion.progress.snapTo(0f)
        if (open) motion.shown = key
        motion.settle(if (open) 1f else 0f)
    }
    PredictiveBackHandler(open) { events ->
        try {
            events.collect {
                if (ValueAnimator.areAnimatorsEnabled()) motion.progress.snapTo(1f - .35f * it.progress)
            }
            close()
        } catch (cancelled: CancellationException) {
            // This coroutine is already cancelled, so the way back runs in the screen's.
            motion.abandonBack()
            throw cancelled
        }
    }
    if (!open && !motion.present) return

    val density = LocalDensity.current
    var height by remember { mutableIntStateOf(0) }
    val fling = with(density) { 600.dp.toPx() }
    val handle = with(density) { HANDLE.toPx() }
    fun release(velocity: Float) = motion.release(velocity, height, fling, close)
    val dragging = rememberDraggableState { motion.drag(it) }
    val drag = Modifier.draggable(dragging, Orientation.Vertical, enabled = open,
        onDragStarted = { motion.grab() }, onDragStopped = { release(it) })
    val scrolling = remember(motion, close) {
        object : NestedScrollConnection {
            override fun onPreScroll(available: Offset, source: NestedScrollSource) =
                if (source == NestedScrollSource.UserInput && motion.held && available.y < 0f)
                    Offset(0f, motion.drag(available.y)) else Offset.Zero
            override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource) =
                if (source == NestedScrollSource.UserInput && available.y > 0f)
                    Offset(0f, motion.drag(available.y)) else Offset.Zero
            override suspend fun onPreFling(available: Velocity) =
                if (!motion.held) Velocity.Zero else available.also { release(it.y) }
        }
    }
    val shade = if (isSystemInDarkTheme()) .6f else .55f
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val screen = constraints.maxHeight
        val max = maxHeight - WindowInsets.statusBars.asPaddingValues().calculateTopPadding() - 48.dp
        Box(Modifier.fillMaxSize().drawBehind {
            val seen = 1f - motion.pull.value / height.coerceAtLeast(1)
            drawRect(Color.Black, alpha = shade * (motion.progress.value * seen).coerceIn(0f, 1f))
        }.then(if (open) Modifier.pointerInput(close) { detectTapGestures { close() } } else Modifier))
        val surface = MaterialTheme.colorScheme.surface
        val card = MaterialTheme.colorScheme.surfaceVariant
        Column(Modifier.align(Alignment.BottomCenter).fillMaxWidth().heightIn(max = max)
            .onSizeChanged { height = it.height }
            .graphicsLayer {
                val p = motion.progress.value.coerceIn(0f, 1f)
                val row = origin()
                val openTop = screen - size.height
                val fromTop = if (row == null) screen.toFloat() else row.top - handle
                val fromHeight = if (row == null) size.height else row.height + handle
                translationY = (fromTop - openTop) * (1f - p) + motion.pull.value
                // The card's sides and corners open out into the sheet's.
                // The handle is uncovered too, so at 0 this is exactly the card.
                // Below the Back preview's range the body folds away faster than the sheet travels,
                // so no half-clipped line lands against the rows underneath.
                val folded = (p / .6f).coerceAtMost(1f).let { p * it * it * (3f - 2f * it) }
                shape = Reveal((row?.left ?: 0f) * (1f - p), if (row == null) 0f else handle * (1f - p), lerp(fromHeight, size.height, folded),
                    28.dp.toPx() * p, 0f)
                clip = true
                shadowElevation = 12.dp.toPx() * (p * 4f).coerceAtMost(1f)
            }
            .drawBehind { drawRect(lerp(card, surface, (motion.progress.value * 4f).coerceIn(0f, 1f))) }
            // A closing sheet is on its way out: a touch brings it back and reaches nothing inside.
            .pointerInput(open) {
                if (!open) awaitPointerEventScope {
                    while (true) {
                        val event = awaitPointerEvent(PointerEventPass.Initial)
                        event.changes.forEach { it.consume() }
                        if (event.type == PointerEventType.Press) reopen()
                    }
                }
            }
            .nestedScroll(scrolling)
            .testTag("sheet")
            .semantics { paneTitle = "Question"; dismiss { close(); true } }
        ) {
            Box(Modifier.fillMaxWidth().height(HANDLE).then(drag)
                .clickable(remember { MutableInteractionSource() }, null, onClickLabel = "Close question",
                    onClick = close)
                .semantics { contentDescription = "Close question" }, Alignment.Center) {
                Box(Modifier.size(32.dp, 4.dp).background(MaterialTheme.colorScheme.outline, CircleShape))
            }
            content(drag)
        }
    }
}
