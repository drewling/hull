@file:OptIn(androidx.compose.animation.ExperimentalSharedTransitionApi::class,
    androidx.compose.material3.ExperimentalMaterial3Api::class)
package dev.hull.sample

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.*
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.*
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import android.animation.ValueAnimator
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.*
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.CancellationException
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

@Composable internal fun Action(label: String, modifier: Modifier = Modifier, primary: Boolean = true,
                                enabled: Boolean = true, loading: Boolean = false, click: () -> Unit) {
    Button(click, modifier.heightIn(min = 48.dp), enabled = enabled,
        colors = ButtonDefaults.buttonColors(
            containerColor = if (primary) colors.primary else colors.secondaryContainer,
            contentColor = if (primary) colors.onPrimary else colors.onSurface,
            disabledContainerColor = colors.surfaceVariant,
            disabledContentColor = colors.onSurfaceVariant),
        contentPadding = PaddingValues(horizontal = 14.dp, vertical = 8.dp)) {
        if (loading) { Spinner(); Spacer(Modifier.width(6.dp)) }
        Text(label, fontSize = 14.sp)
    }
}

@Composable private fun Hull(session: Session) {
    MaterialTheme(colorScheme = if (isSystemInDarkTheme()) dark else light) {
        Surface(Modifier.fillMaxSize()) {
            val listScroll = rememberScrollState()
            val navigation = remember { SeekableTransitionState(session.page) }
            val transition = rememberTransition(navigation, "Inbox journey")
            LaunchedEffect(session.page) { navigation.animateTo(session.page) }
            val focus = LocalFocusManager.current
            PredictiveBackHandler(session.page !in listOf(Page.Connect, Page.Inbox)) { events ->
                val from = session.page
                val previous = when (from) {
                    Page.Question -> Page.Inbox
                    Page.Result -> Page.Question
                    else -> Page.Connect
                }
                try {
                    events.collect { if (ValueAnimator.areAnimatorsEnabled()) navigation.seekTo(it.progress, previous) }
                    session.back()
                } catch (cancel: CancellationException) {
                    navigation.animateTo(from)
                }
            }
            SharedTransitionLayout(Modifier.safeDrawingPadding().imePadding()) {
                transition.AnimatedContent(transitionSpec = {
                    fadeIn(tween(180)) togetherWith fadeOut(tween(120))
                }) { page ->
                    val shared: @Composable (String) -> Modifier = { key ->
                        Modifier.sharedBounds(rememberSharedContentState(key), this@AnimatedContent,
                            boundsTransform = { _, _ -> tween(240) })
                    }
                    Column(Modifier.fillMaxSize()) {
                        val row = session.active
                        val detail = page == Page.Question || page == Page.Result
                        val title = when (page) {
                            Page.Compare -> "Compare codes"
                            Page.Question -> row.question.seat
                            else -> page.name
                        }
                        val subtitle = when {
                            detail -> "Launch · Office Mac · Sample"
                            page == Page.Connect -> "Sample"
                            else -> "Office Mac · Sample"
                        }
                        Row(full.heightIn(min = 72.dp).padding(end = 16.dp),
                            verticalAlignment = Alignment.CenterVertically) {
                            if (page == Page.Inbox || page == Page.Connect) Spacer(Modifier.width(16.dp))
                            else IconButton({ focus.clearFocus(); session.back() },
                                Modifier.semantics { contentDescription = "Back" }) {
                                Glyph("back", Modifier.size(22.dp))
                            }
                            Column {
                                Text(title, Modifier.semantics { heading() }, fontSize = 18.sp,
                                    fontWeight = FontWeight.Medium)
                                Caption(subtitle)
                            }
                        }
                        when (page) {
                            Page.Inbox -> Inbox(session, listScroll, shared)
                            Page.Question -> QuestionView(row, shared, session::reconnect) { session.page = Page.Result }
                            Page.Result -> row.result?.let { result ->
                                Column(full.verticalScroll(rememberScrollState()).padding(16.dp),
                                    verticalArrangement = Arrangement.spacedBy(12.dp)) {
                                    Heading(result.title)
                                    Caption("From ${row.question.seat} · just now")
                                    Text(result.body)
                                }
                            }
                            else -> Pairing(page, session)
                        }
                    }
                }
            }
        }
    }
}

@Composable private fun ColumnScope.Pairing(page: Page, session: Session) {
    val waiting = page == Page.Connecting
    Column(full.weight(1f).verticalScroll(rememberScrollState()).padding(24.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp)) {
        if (page == Page.Connect) {
            Heading("Answer Hull from your phone")
            Text("Pair with the computer running your project. This sample has no network: nothing is sent anywhere.", color = colors.onSurfaceVariant)
        } else {
            if (waiting) Row(announce, verticalAlignment = Alignment.CenterVertically) {
                Spinner(); Spacer(Modifier.width(12.dp)); Text("Waiting for approval on Office Mac")
            } else Text("Check that Office Mac shows the same code.")
            Text(SampleHost.CODE, Modifier.align(Alignment.CenterHorizontally),
                fontSize = 40.sp, lineHeight = 48.sp)
            val outline = colors.onSurfaceVariant
            Box(full) {
                Canvas(Modifier.matchParentSize()) {
                    drawRoundRect(outline, cornerRadius = androidx.compose.ui.geometry.CornerRadius(12.dp.toPx()),
                        style = Stroke(1.dp.toPx(), pathEffect = PathEffect.dashPathEffect(floatArrayOf(8f, 8f))))
                }
                Column(full.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("Sample: simulated Office Mac", style = MaterialTheme.typography.titleSmall)
                    if (!waiting) Caption("Stands in for approving on the computer.")
                    Action("Simulate approval on Office Mac", full, enabled = waiting) { session.connect() }
                }
            }
        }
    }
    Column(full.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (page == Page.Connect) Action("Start pairing", full) { session.page = Page.Compare }
        else {
            if (!waiting) Action("The codes match", full) { session.page = Page.Connecting }
            Action("Cancel", full, primary = false) { session.back() }
        }
    }
}

@Composable private fun Inbox(session: Session, scroll: ScrollState, shared: @Composable (String) -> Modifier) {
    var menu by remember { mutableStateOf(false) }
    var refreshing by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val rows = session.rows.filter { it.closed == session.history }
    val waiting = session.rows.count { !it.closed }
    PullToRefreshBox(refreshing, {
        scope.launch {
            refreshing = true
            session.rows.forEach { it.refresh() }
            delay(300)
            refreshing = false
        }
    }) {
        Column(Modifier.fillMaxSize().verticalScroll(scroll)) {
            Row(full.padding(horizontal = 40.dp).clip(RoundedCornerShape(28.dp)).background(colors.surfaceVariant)) {
                listOf(false, true).forEach { history ->
                    val selected = history == session.history
                    Box(Modifier.weight(1f).heightIn(min = 48.dp).clip(RoundedCornerShape(28.dp))
                        .background(if (selected) colors.secondaryContainer else Color.Transparent)
                        .clickable(role = Role.Tab) { session.history = history }
                        .semantics { this.selected = selected }.padding(8.dp), Alignment.Center) {
                        Text(if (history) "Answered" else if (waiting > 0) "Needs you   $waiting" else "Needs you",
                            style = MaterialTheme.typography.labelLarge)
                    }
                }
            }
            if (session.rows.any { it.decision == Decision.Offline }) {
                Box(full.padding(16.dp)) { OfflineNotice(false) }
            }
            Action("Sample scenario: ${session.scenario.label}", Modifier.padding(start = 16.dp, top = 8.dp),
                primary = false, enabled = session.rows.none { it.busy }) { menu = true }
            rows.forEach { row ->
                val q = row.question
                Row(full.clickable { session.open(row) }.padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Glyph(q.seat, shared("seat:${q.title}").size(16.dp))
                    Column(Modifier.weight(1f)) {
                        Text(q.title, shared(q.title), style = MaterialTheme.typography.titleSmall)
                        Caption("${q.seat} · Launch")
                    }
                    Caption(q.age)
                }
                HorizontalDivider(color = colors.outline)
            }
            if (rows.isEmpty()) Column(full.padding(16.dp)) {
                Text("Nothing waiting on you", style = MaterialTheme.typography.titleSmall)
                Caption("Questions for you will appear here.")
            }
        }
    }
    if (menu) ModalBottomSheet({ menu = false }, containerColor = colors.surface) {
        Column(full.verticalScroll(rememberScrollState()).padding(16.dp),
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
