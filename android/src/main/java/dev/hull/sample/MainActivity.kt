@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
package dev.hull.sample

import android.os.Bundle
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.foundation.focusable
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.AnimatedVisibility
import android.animation.ValueAnimator
import androidx.activity.ComponentActivity
import androidx.activity.compose.*
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.*
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent { Hull(viewModel()) }
    }
}

private val light = lightColorScheme(
    primary = Color(0xff546bda), onPrimary = Color.White, surface = Color.White,
    onSurface = Color(0xff18181b), onSurfaceVariant = Color(0xff52525b),
    surfaceVariant = Color(0xfff4f4f5), secondaryContainer = Color(0xffececed),
    primaryContainer = Color(0xfff6f7fe), outline = Color(0xffe4e4e7),
    tertiary = Color(0xff08785c), error = Color(0xff884900)
)
private val dark = darkColorScheme(
    primary = Color(0xff8aa0ff), onPrimary = Color(0xff101115), surface = Color(0xff0f0f10),
    onSurface = Color(0xffececef), onSurfaceVariant = Color(0xffb0b0b8),
    surfaceVariant = Color(0xff161618), secondaryContainer = Color(0xff1c1c1f),
    primaryContainer = Color(0xff232327), outline = Color(0xff2a2a2e),
    tertiary = Color(0xff6ed4b7), error = Color(0xffffba73)
)
internal val colors @Composable get() = MaterialTheme.colorScheme
internal val rounded = RoundedCornerShape(8.dp)
internal val full = Modifier.fillMaxWidth()
internal val announce = Modifier.semantics { liveRegion = LiveRegionMode.Polite }

@Composable internal fun Caption(text: String) {
    Text(text, fontSize = 12.sp, lineHeight = 16.sp, color = colors.onSurfaceVariant)
}

@Composable internal fun Heading(text: String, modifier: Modifier = Modifier) {
    Text(text, modifier.semantics { heading() }, fontSize = 22.sp, lineHeight = 27.sp,
        fontWeight = FontWeight.Medium)
}

@Composable private fun Hull(session: Session) {
    MaterialTheme(colorScheme = if (isSystemInDarkTheme()) dark else light) {
        Surface(Modifier.fillMaxSize()) {
            val listScroll = rememberScrollState()
            val focus = LocalFocusManager.current
            val scope = rememberCoroutineScope()
            val motion = remember { SheetMotion(scope) }
            val origins = remember { mutableStateMapOf<String, Rect>() }
            val open = session.page == Page.Question
            val row = session.active
            val close = { focus.clearFocus(); session.back() }
            Box {
                Box(if (open) Modifier.clearAndSetSemantics {} else Modifier) {
                    Inbox(session, listScroll, origins, hidden = row.takeIf { open || motion.present },
                        returned = row.takeIf { !open && !motion.present })
                }
                Sheet(motion, open, row, { origins[row.question.title] }, close, { session.open(row) }) { drag ->
                    val title = remember { FocusRequester() }
                    LaunchedEffect(row, open) { if (open) title.requestFocus() }
                    RowHeader(row, drag.focusRequester(title).focusable(),
                        note = "${row.question.seat} · Launch".takeIf { row.decision is Decision.Recorded })
                    QuestionView(row, session::reconnect, close)
                }
            }
        }
    }
}

/** The one title: the same in the list and in the sheet, so it only ever moves. */
@Composable internal fun RowHeader(row: Session.Row, modifier: Modifier = Modifier, note: String? = null,
                                  answered: Boolean = false) {
    val q = row.question
    // Two edges: the icon sits in a 20 dp column at 20 dp, every text starts at 52 dp.
    Row(full.then(modifier).padding(start = 20.dp, end = 20.dp, top = 14.dp, bottom = 14.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Box(Modifier.width(20.dp).height(24.dp), Alignment.Center) {
            Glyph(if (answered) "check" else q.seat, Modifier.size(16.dp))
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(q.title, Modifier.semantics { heading() }, fontSize = 18.sp, lineHeight = 24.sp,
                fontWeight = FontWeight.Medium)
            Text(note ?: "${q.seat} · Launch · ${q.age}", fontSize = 12.sp, lineHeight = 16.sp,
                color = colors.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** A control gives a little under the finger and springs back. */
@Composable internal fun Modifier.pressed(source: MutableInteractionSource): Modifier {
    val down by source.collectIsPressedAsState()
    val scale by animateFloatAsState(if (down && ValueAnimator.areAnimatorsEnabled()) .97f else 1f,
        spring(.6f, 700f), label = "Press")
    return graphicsLayer { scaleX = scale; scaleY = scale }
}

@Composable private fun Inbox(session: Session, scroll: ScrollState, origins: MutableMap<String, Rect>,
                              hidden: Session.Row?, returned: Session.Row?) {
    var menu by remember { mutableStateOf(false) }
    var refreshing by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val waiting = session.rows.count { it.decision !is Decision.Recorded }
    LaunchedEffect(session.lingering) {
        if (session.lingering != null) {
            delay(1200)
            session.lingering = null
        }
    }
    Column(Modifier.fillMaxSize().safeDrawingPadding()) {
        Row(full.padding(horizontal = 20.dp, vertical = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text("Inbox", Modifier.semantics { heading() }, fontSize = 36.sp, lineHeight = 44.sp)
                Caption(if (waiting == 0) "Office Mac" else "$waiting need you · Office Mac")
            }
            val ink = colors.onSurfaceVariant
            Box(Modifier.heightIn(min = 48.dp)
                .clickable(role = Role.Button, enabled = session.rows.none { it.busy }) { menu = true }
                .semantics { contentDescription = "Sample scenario" }, Alignment.Center) {
                Box(Modifier.drawBehind {
                    drawRoundRect(ink, cornerRadius = CornerRadius(12.dp.toPx()), style = Stroke(1.dp.toPx(),
                        pathEffect = PathEffect.dashPathEffect(floatArrayOf(3.dp.toPx(), 3.dp.toPx()))))
                }.padding(horizontal = 10.dp, vertical = 4.dp)) {
                    Caption(if (session.scenario == Scenario.Normal) "Sample" else "Sample · ${session.scenario.label}")
                }
            }
        }
        PullToRefreshBox(refreshing, {
            scope.launch {
                refreshing = true
                session.rows.forEach { it.refresh() }
                delay(300)
                refreshing = false
            }
        }, modifier = Modifier.weight(1f)) {
            Column(Modifier.fillMaxSize().verticalScroll(scroll)) {
                if (session.rows.any { it.decision == Decision.Offline }) {
                    Box(full.padding(16.dp)) { OfflineNotice(false) }
                }
                var any = false
                session.rows.forEach { row ->
                    val listed = row.decision !is Decision.Recorded || row == session.lingering || row == hidden
                    any = any || listed
                    key(row) {
                        AnimatedVisibility(listed, enter = EnterTransition.None,
                            exit = if (ValueAnimator.areAnimatorsEnabled()) shrinkVertically() else ExitTransition.None) {
                            val touch = remember { MutableInteractionSource() }
                            val focus = remember { FocusRequester() }
                            var opened by remember { mutableStateOf(false) }
                            LaunchedEffect(returned) {
                                if (returned == row && opened) {
                                    opened = false
                                    focus.requestFocus()
                                }
                            }
                            val answered = row == session.lingering
                            Column {
                            Box(full.onGloballyPositioned {
                                origins[row.question.title] = Rect(it.positionInRoot(), it.size.toSize())
                            }.graphicsLayer { alpha = if (row == hidden) 0f else 1f }
                                .pressed(touch).background(if (answered) colors.secondaryContainer else colors.surface)
                                .focusRequester(focus).clickable(touch, ripple()) {
                                    opened = true
                                    session.open(row)
                                }) {
                                val decision = row.decision
                                RowHeader(row, answered = answered, note = if (answered && decision is Decision.Recorded)
                                    "Answered just now · ${row.question.label(decision.answer.response)}" else null)
                            }
                            HorizontalDivider(Modifier.padding(start = 52.dp), color = colors.outline)
                            }
                        }
                    }
                }
                if (!any) Column(full.padding(20.dp)) {
                    Text("Nothing waiting on you", style = MaterialTheme.typography.titleSmall)
                    Caption("Questions for you will appear here.")
                }
            }
        }
    }
    if (menu) ModalBottomSheet({ menu = false }, containerColor = colors.surface,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(full.selectableGroup().verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("Sample scenario", fontSize = 18.sp, fontWeight = FontWeight.Medium)
            Text("Choose what Office Mac does next. Starts a fresh sample.", style = MaterialTheme.typography.bodyMedium)
            Scenario.entries.forEach { scenario ->
                Option(scenario.label, session.scenario == scenario) {
                    session.scenario(scenario)
                    menu = false
                }
            }
        }
    }
}
