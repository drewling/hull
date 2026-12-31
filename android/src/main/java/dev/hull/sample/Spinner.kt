package dev.hull.sample

import android.animation.ValueAnimator
import androidx.compose.animation.core.*
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.material3.LocalContentColor
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.unit.dp
import kotlin.math.PI
import kotlin.math.pow
import kotlin.math.sin

// The Mac's Working loader: crates/app/src/hull_spinner_motion.rs, in its symbol units.
private const val FRAME = 93f
private const val WIDTH = 35.427f
private const val HEIGHT = 26.296f
private const val SHOULDER = 10.582f
private const val BLOCK = 33.235f
private const val LEFT = (FRAME - WIDTH) / 2
private const val TOP = (FRAME - BLOCK - HEIGHT) / 2
private const val HOP_MILLIS = 1600

private class Pose(val lift: Float = 0f, val turns: Float = 0f, val rock: Float = 0f, val squash: Float = 0f)

/** The bowl somersaults off its block, one way and then the other, and rocks as it settles. */
private fun hop(cycles: Float): Pose {
    val phase = cycles % 1f
    val way = if (cycles.toInt() % 2 == 0) 1f else -1f
    val pi = PI.toFloat()
    if (phase < .12f) return Pose(squash = .16f * sin(phase / .12f * pi / 2))
    if (phase < .42f) {
        val air = (phase - .12f) / .3f
        return Pose(lift = 24f * air * (1 - air), turns = way * air * air * (3 - 2 * air),
            squash = .16f * maxOf(1 - 5 * air, -.25f) * (1 - air))
    }
    val rest = (phase - .42f) / .58f
    val fade = (1 - rest).pow(2)
    return Pose(rock = way * .38f * fade * sin(rest * 4 * pi), squash = .2f * fade.pow(2) * sin(rest * 5 * pi))
}

/** Resting and dimmed when system animations are off. */
@Composable internal fun Spinner() {
    val moving = ValueAnimator.areAnimatorsEnabled()
    var pose by remember { mutableStateOf(Pose()) }
    if (moving) LaunchedEffect(Unit) {
        val start = withInfiniteAnimationFrameMillis { it }
        while (true) withInfiniteAnimationFrameMillis { pose = hop((it - start) / HOP_MILLIS.toFloat()) }
    }
    val ink = LocalContentColor.current.copy(alpha = if (moving) 1f else .6f)
    Canvas(Modifier.size(22.dp)) {
        val unit = size.width / FRAME
        withTransform({
            scale(unit, unit, Offset.Zero)
            // Squashing keeps each shape's area; everything above the floor sinks with it.
            scale(1 / (1 - pose.squash), 1 - pose.squash, Offset(FRAME / 2, TOP + BLOCK + HEIGHT))
        }) {
            drawRoundRect(ink, Offset(LEFT, TOP + BLOCK), Size(WIDTH, HEIGHT), CornerRadius(2.53f))
            val shoulder = TOP + SHOULDER
            val roll = pose.rock * (HEIGHT - SHOULDER)
            val small = CornerRadius(2.53f)
            val round = CornerRadius(WIDTH / 2, HEIGHT - SHOULDER)
            withTransform({
                translate(roll, -pose.lift)
                rotate(pose.turns * 360f + pose.rock * 180f / PI.toFloat(), Offset(FRAME / 2, shoulder))
            }) {
                drawPath(Path().apply {
                    addRoundRect(RoundRect(Rect(Offset(LEFT, TOP), Size(WIDTH, HEIGHT)), small, small, round, round))
                }, ink)
            }
        }
    }
}
