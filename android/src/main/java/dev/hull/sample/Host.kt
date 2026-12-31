package dev.hull.sample

import java.util.UUID

/** A single approved project and a single blocked question. See HOST.md for the remote gates. */
internal interface Host {
    fun approve(code: String): Boolean
    fun read(): Decision
    fun reconnect()
    fun answer(command: Answer): Decision
    fun check(id: UUID): Decision
}

internal enum class Scenario(val label: String) {
    Normal("Normal"), Offline("Offline"), Lost("Lost confirmation"), NotReceived("Not received"),
    AlreadyAnswered("Already answered"), Withdrawn("Withdrawn")
}

internal sealed interface Response {
    data class Choice(val option: Int) : Response
    data class Typed(val text: String) : Response
}

internal data class Answer(val revision: Int, val response: Response, val id: UUID = UUID.randomUUID())

internal sealed interface Decision {
    data class Open(val revision: Int) : Decision
    data object Offline : Decision
    data object Checking : Decision
    data object NotReceived : Decision
    data object Withdrawn : Decision
    data class Recorded(val answer: Answer, val elsewhere: Boolean = false) : Decision
    data object Conflict : Decision
}

/** No I/O. All operations take place on the UI thread. Switching scenario starts a new fixture. */
internal class SampleHost(private val scenario: Scenario, private val question: Question = questions.first()) : Host {
    private var dropped: Answer? = null
    private var approved = false
    private var reachable = scenario != Scenario.Offline
    private val open = Decision.Open(1)
    private var current: Decision = open

    override fun approve(code: String): Boolean {
        if (approved || code != CODE) return false
        approved = true
        return true
    }

    override fun read(): Decision {
        check(approved)
        if (scenario == Scenario.Withdrawn) current = Decision.Withdrawn
        return if (reachable) current else Decision.Offline
    }

    override fun reconnect() { reachable = true }

    override fun answer(command: Answer): Decision {
        val state = read()
        if (state is Decision.Recorded) {
            if (state.answer == command) return state
            return Decision.Conflict
        }
        if (state !is Decision.Open) return state
        val valid = when (val response = command.response) {
            is Response.Choice -> response.option in question.choices.indices
            is Response.Typed -> question.acceptsText && response.text.isNotBlank()
        }
        if (!valid || command.revision != state.revision) return Decision.Conflict
        if (scenario == Scenario.NotReceived) {
            if (dropped == null) {
                dropped = command
                return Decision.Checking
            }
            if (dropped != command) return Decision.Conflict
        }
        // The other computer wins the race between opening the question and pressing Answer.
        current = if (scenario == Scenario.AlreadyAnswered) {
            Decision.Recorded(Answer(state.revision, Response.Choice(0)), elsewhere = true)
        } else Decision.Recorded(command)
        return if (scenario == Scenario.Lost) Decision.Checking else current
    }

    override fun check(id: UUID): Decision {
        val state = read()
        if (state is Decision.Open && dropped?.id == id) return Decision.NotReceived
        return if (state is Decision.Recorded && id != state.answer.id) Decision.Conflict else state
    }

    companion object { const val CODE = "418 207" }
}
