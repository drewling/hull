package dev.hull.sample

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Rule
import org.junit.Test

class JourneyTest {
    @get:Rule val app = createAndroidComposeRule<MainActivity>()
    private fun text(label: String) = app.onNodeWithText(label)
    private fun tap(label: String) = text(label).performClick()
    private fun await(label: String) = app.waitUntil(7000) {
        app.onAllNodesWithText(label).fetchSemanticsNodes().isNotEmpty()
    }
    private fun connect() {
        tap("Start pairing")
        text("Simulate approval on Office Mac").assertIsNotEnabled()
        tap("The codes match")
        tap("Simulate approval on Office Mac")
    }
    private fun scenario(name: String) {
        tap("Sample scenario: Normal")
        text(name).performScrollTo().performClick()
    }
    private fun back() {
        InstrumentationRegistry.getInstrumentation().sendKeyDownUpSync(4)
        app.waitForIdle()
    }
    private val field get() = app.onNode(hasSetTextAction())
    private val question = questions.first()

    @Test fun answerOnceAndReturnToHistory() {
        connect()
        tap(question.title)
        text("Answer").assertIsNotEnabled()
        text("From launch-notes.md · read only").assertIsDisplayed()
        tap(question.choices.first())
        tap("Answer")
        await("You answered just now")
        text("Answer").assertDoesNotExist()
        tap("Result · Timetable published")
        text("Timetable published").assertIsDisplayed()
        back()
        text("You answered just now").assertIsDisplayed()
        back()
        text("Answered").assertIsSelected()
        tap(question.title)
        text("Answer").assertDoesNotExist()
    }

    @Test fun draftAndSelectionAreSeparateAndSetOnlyHasNoComposer() {
        connect()
        tap(questions[1].title)
        field.assertDoesNotExist()
        back()
        tap(question.title)
        field.performTextInput("Hold")
        app.onNodeWithContentDescription("Back").performClick()
        tap(question.title)
        field.assertTextContains("Hold")
        tap(question.choices.first())
        field.assertTextContains("Hold")
        field.performTextReplacement("Hold publication")
        text(question.choices.first()).assertIsNotSelected()
        tap("Answer")
        await("You answered just now")
        text("Hold publication").assertIsDisplayed()
    }

    @Test fun reselectingAfterTypingSendsOnlyTheVisibleChoice() {
        connect()
        scenario("Not received")
        tap(question.title)
        val choice = question.choices.first()
        tap(choice)
        field.performTextInput("Publish on Monday instead")
        text(choice).assertIsNotSelected()
        tap(choice)
        text(choice).assertIsSelected()
        tap("Answer")
        await("Retry")
        text(choice).assertIsSelected()
        text("Publish on Monday instead").assertDoesNotExist()
        tap("Retry")
        await("You answered just now")
        text(choice).assertIsDisplayed()
        text("Publish on Monday instead").assertDoesNotExist()
    }

    @Test fun retryOnlyAfterNegativeReceipt() {
        connect()
        scenario("Not received")
        tap(question.title)
        tap(question.choices.first())
        tap("Answer")
        await("Checking whether your answer arrived")
        text("Retry").assertDoesNotExist()
        await("Retry")
        tap("Retry")
        await("You answered just now")
    }
}
