package dev.hull.sample

import org.junit.Assert.*
import org.junit.Test
import java.util.UUID

class HostTest {
    private fun connected(scenario: Scenario): Host = SampleHost(scenario).apply {
        assertTrue(approve(SampleHost.CODE))
    }

    @Test fun comparisonIsRequiredAndSingleUse() {
        val host = SampleHost(Scenario.Normal)
        assertFalse(host.approve("000 000"))
        assertThrows(IllegalStateException::class.java) { host.read() }
        assertTrue(host.approve(SampleHost.CODE))
        assertFalse(host.approve(SampleHost.CODE))
    }

    @Test fun onlyOneImmutableAnswerEvenAfterLostConfirmation() {
        val host = connected(Scenario.Lost)
        val command = Answer(1, Response.Typed("Hold publication."))
        assertEquals(Decision.Checking, host.answer(command))
        assertEquals(Decision.Conflict, host.check(UUID.randomUUID()))
        val receipt = Decision.Recorded(command)
        assertEquals(receipt, host.check(command.id))
        assertEquals(receipt, host.answer(command))
        assertEquals(Decision.Conflict, host.answer(command.copy(response = Response.Choice(0))))
        assertEquals(Decision.Conflict, host.answer(command.copy(id = UUID.randomUUID())))
        assertEquals(receipt, host.read())
    }

    @Test fun noWriteForStaleInvalidOfflineOrWithdrawnQuestions() {
        val host = connected(Scenario.Normal)
        val command = Answer(1, Response.Choice(0))
        assertEquals(Decision.Conflict, host.answer(command.copy(revision = 0)))
        assertEquals(Decision.Conflict, host.answer(Answer(1, Response.Typed("  "))))
        assertEquals(Decision.Conflict, host.answer(Answer(1, Response.Choice(10))))
        assertEquals(Decision.Open(1), host.read())
        assertEquals(Decision.Offline, connected(Scenario.Offline).answer(command))
        assertEquals(Decision.Withdrawn, connected(Scenario.Withdrawn).answer(command))
        val winner = connected(Scenario.AlreadyAnswered).answer(command) as Decision.Recorded
        assertTrue(winner.elsewhere)
        assertNotEquals(command.id, winner.answer.id)
    }

    @Test fun retryReusesCommandAndSetOnlyRejectsText() {
        val host = connected(Scenario.NotReceived)
        val command = Answer(1, Response.Choice(0))
        assertEquals(Decision.Checking, host.answer(command))
        assertNull(host.result())
        assertEquals(Decision.NotReceived, host.check(command.id))
        assertEquals(Decision.Conflict, host.answer(command.copy(id = UUID.randomUUID())))
        assertEquals(Decision.Recorded(command), host.answer(command))
        val fixed = SampleHost(Scenario.Normal, questions[1])
        fixed.approve(SampleHost.CODE)
        assertEquals(Decision.Conflict, fixed.answer(Answer(1, Response.Typed("Other"))))
    }
}
