package dev.hull.sample

import androidx.activity.BackEventCompat
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test

class JourneyTest {
    @get:Rule val app = createAndroidComposeRule<MainActivity>()
    private val question = questions.first()
    private val choice = question.choices.first()

    private fun text(label: String) = app.onNodeWithText(label)
    private fun tap(label: String) = text(label).performClick()
    private fun row() = tap(question.title)
    private val sheet get() = app.onNodeWithTag("sheet")
    private val field get() = app.onNode(hasSetTextAction())
    private fun await(label: String) = app.waitUntil(7000) {
        app.onAllNodesWithText(label).fetchSemanticsNodes().isNotEmpty()
    }
    private fun armed() = app.onAllNodes(isSelected() and
        SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.RadioButton))
    private fun back() {
        app.runOnUiThread { app.activity.onBackPressedDispatcher.onBackPressed() }
        app.waitForIdle()
    }
    private fun gesture(progress: Float? = null, end: String? = null) {
        app.runOnUiThread {
            val dispatcher = app.activity.onBackPressedDispatcher
            val event = BackEventCompat(0f, 0f, progress ?: 0f, BackEventCompat.EDGE_LEFT)
            when {
                end == "start" -> dispatcher.dispatchOnBackStarted(event)
                end == "cancel" -> dispatcher.dispatchOnBackCancelled()
                end == "commit" -> dispatcher.onBackPressed()
                else -> dispatcher.dispatchOnBackProgressed(event)
            }
        }
        app.waitForIdle()
    }

    @Test fun exactlyOneAnswerIsArmedAndOnlyThatOneIsSent() {
        row()
        text("Choose an answer").assertIsDisplayed()
        armed().assertCountEquals(0)
        tap(choice)
        text("Send this choice").assertIsDisplayed()
        tap("Write your own")
        armed().assertCountEquals(0) // the field is the armed answer; no choice is on screen
        text("Write your answer").assertIsDisplayed()
        field.performTextInput("Publish on Monday")
        text("Send my words").assertIsDisplayed()
        // Writing takes the group's place; going back keeps the words and arms nothing.
        text(choice).assertDoesNotExist()
        tap("Choose a listed answer")
        armed().assertCountEquals(0)
        field.assertDoesNotExist()
        tap(question.choices[1])
        armed().assertCountEquals(1)
        app.onNodeWithText("Not sending: Publish on Monday", substring = true, useUnmergedTree = true).assertExists()
        tap("Send this choice")
        await("Done")
        text(question.choices[1]).assertIsDisplayed()
        app.onNodeWithText("Publish on Monday", substring = true).assertDoesNotExist()
        app.mainClock.autoAdvance = false
        tap("Done")
        app.mainClock.advanceTimeBy(700)
        text("Answered just now · ${question.choices[1]}").assertExists()
        app.mainClock.autoAdvance = true
        // Then the card leaves and the count follows.
        app.waitUntil(7000) { app.onAllNodesWithText(question.title).fetchSemanticsNodes().isEmpty() }
        text("2 need you · Office Mac").assertIsDisplayed()
    }

    @Test fun backReturnsToTheSameRowAndKeepsTheDraft() {
        val before = text(question.title).getUnclippedBoundsInRoot()
        row()
        tap("Write your own")
        field.performTextInput("Hold")
        app.waitForIdle()
        back() // the keyboard first, when it is up
        if (app.onAllNodesWithTag("sheet").fetchSemanticsNodes().isNotEmpty()) back()
        sheet.assertDoesNotExist()
        val after = text(question.title).getUnclippedBoundsInRoot()
        assertTrue("row moved: $before -> $after", before.top == after.top)
        row()
        field.assertTextContains("Hold")
        text(choice).assertDoesNotExist()
    }

    @Test fun backGestureFollowsTheFingerAndCanBeReversed() {
        row()
        val rest = sheet.getUnclippedBoundsInRoot()
        gesture(end = "start")
        gesture(1f)
        val away = sheet.fetchSemanticsNode()
        val held = text("Choose an answer").getUnclippedBoundsInRoot()
        gesture(.2f)
        val returned = text("Choose an answer").getUnclippedBoundsInRoot()
        // Back shrinks the sheet up towards its row; easing off brings it down again.
        assertTrue("sheet did not follow back: $held $returned", returned.top - held.top > 8.dp)
        gesture(end = "cancel")
        assertTrue(away.id == sheet.fetchSemanticsNode().id)
        assertTrue(rest.top == sheet.getUnclippedBoundsInRoot().top)
        gesture(end = "start")
        gesture(.6f)
        gesture(end = "commit")
        sheet.assertDoesNotExist()
        text(question.title).assertIsDisplayed()
    }

    @Test fun closingCanBeInterruptedAndADragNeedsToGoFarEnough() {
        row()
        val handle = app.onNodeWithContentDescription("Close question")
        handle.performTouchInput { swipeDown(endY = centerY + 40f, durationMillis = 600) }
        sheet.assertIsDisplayed()
        app.mainClock.autoAdvance = false
        back()
        app.mainClock.advanceTimeBy(64)
        sheet.performTouchInput { click(topCenter.copy(y = 60f)) }
        app.mainClock.autoAdvance = true
        app.waitForIdle()
        text("Choose an answer").assertIsDisplayed()
        handle.performTouchInput { swipeDown(endY = centerY + 1500f, durationMillis = 100) }
        app.waitForIdle()
        sheet.assertDoesNotExist()
    }

    @Test fun retryOnlyAfterTheMacSaysItNeverArrived() {
        app.onNodeWithContentDescription("Sample scenario").performClick()
        tap("Not received")
        row()
        tap(choice)
        tap("Send this choice")
        await("Checking whether your answer arrived")
        text("Retry").assertDoesNotExist()
        await("Retry")
        tap("Retry")
        await("Done")
        text(choice).assertIsDisplayed()
    }

    @Test fun setOnlyQuestionOffersNoWriting() {
        tap(questions[1].title)
        text("Write your own").assertDoesNotExist()
        field.assertDoesNotExist()
    }
}
