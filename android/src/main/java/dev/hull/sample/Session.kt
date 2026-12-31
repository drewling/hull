package dev.hull.sample

import androidx.compose.runtime.*
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

internal enum class Page { Inbox, Question }

/** Rotation and Back keep the in-memory session. Each fixture has its own single-answer ledger. */
internal class Session : ViewModel() {
    var page by mutableStateOf(Page.Inbox)
    var scenario by mutableStateOf(Scenario.Normal)
        private set
    var rows by mutableStateOf(fresh(Scenario.Normal))
        private set
    var active by mutableStateOf(rows.first())
        private set

    /** The row answered in the sheet just closed. It stays in Needs you long enough to be read. */
    var lingering by mutableStateOf<Row?>(null)

    fun scenario(sample: Scenario) {
        if (rows.any { it.busy }) return
        scenario = sample
        rows = fresh(sample)
        active = rows.first()
        lingering = null
    }

    fun reconnect() {
        rows.forEach { it.reconnect() }
    }

    fun open(row: Row) {
        active = row
        row.refresh()
        page = Page.Question
    }

    fun back() {
        if (page != Page.Question) return
        if (active.decision is Decision.Recorded) lingering = active
        page = Page.Inbox
    }

    private fun fresh(sample: Scenario) = questions.map { q ->
        Row(q, sample).also { it.approve() }
    }

    inner class Row(val question: Question, sample: Scenario) {
        private val host: Host = SampleHost(sample, question)
        var decision by mutableStateOf<Decision>(Decision.Open(1))
            private set
        var draft by mutableStateOf("")
            private set
        var choice by mutableStateOf<Int?>(null)
            private set
        /** "Write your own" is the armed answer. Never true while a choice is. */
        var own by mutableStateOf(false)
            private set
        var sending by mutableStateOf(false)
            private set
        private var pending: Answer? = null
        val closed get() = decision is Decision.Recorded || decision == Decision.Withdrawn
        val busy get() = sending || decision == Decision.Checking
        val locked get() = busy || decision == Decision.NotReceived
        /** Exactly what the screen shows as armed; a kept draft is not sent with a choice. */
        private val response get() =
            if (own) draft.takeIf { it.isNotBlank() }?.let { Response.Typed(it.trim()) }
            else choice?.let { Response.Choice(it) }
        val canSend get() = !busy && (decision == Decision.NotReceived ||
            decision is Decision.Open && response != null)

        fun approve() {
            check(host.approve(SampleHost.CODE))
            refresh()
        }

        fun refresh() {
            if (sending) return
            decision = pending?.let { host.check(it.id) } ?: host.read()
            if (decision is Decision.Recorded) pending = null
        }

        fun reconnect() {
            host.reconnect()
            refresh()
        }

        fun choose(index: Int) {
            if (locked) return
            own = false
            choice = index
        }
        fun write() {
            if (locked || !question.acceptsText) return
            own = true
            choice = null
        }
        /** Back to the listed answers. Nothing is armed; the typed words are kept. */
        fun list() { if (!locked) own = false }
        fun type(text: String) { if (!locked && own) draft = text }

        fun send() {
            if (!canSend) return
            val command = pending ?: Answer((decision as Decision.Open).revision, response ?: return)
            sending = true
            pending = command
            viewModelScope.launch {
                delay(750) // Simulated round trip, not evidence of delivery.
                decision = host.answer(command)
                sending = false
                if (decision == Decision.Checking) {
                    delay(2200)
                    if (pending == command) refresh()
                } else pending = null
            }
        }
    }
}
