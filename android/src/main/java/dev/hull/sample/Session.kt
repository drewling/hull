package dev.hull.sample

import androidx.compose.runtime.*
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

internal enum class Page { Connect, Compare, Connecting, Inbox, Question, Result }

/** Rotation and Back keep the in-memory session. Each fixture has its own single-answer ledger. */
internal class Session : ViewModel() {
    var page by mutableStateOf(Page.Connect)
    var history by mutableStateOf(false)
    var scenario by mutableStateOf(Scenario.Normal)
        private set
    var rows by mutableStateOf(questions.map { Row(it, Scenario.Normal) })
        private set
    var active by mutableStateOf(rows.first())
        private set

    fun connect() {
        if (page != Page.Connecting) return
        rows.forEach { it.approve() }
        page = Page.Inbox
    }

    fun scenario(sample: Scenario) {
        if (rows.any { it.busy }) return
        scenario = sample
        rows = questions.map { q ->
            Row(q, if (q.previous == null) sample else Scenario.Normal).also { it.approve() }
        }
        history = sample == Scenario.Withdrawn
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
        page = when (page) {
            Page.Result -> Page.Question
            Page.Question -> {
                history = active.closed
                Page.Inbox
            }
            else -> Page.Connect
        }
    }

    inner class Row(val question: Question, sample: Scenario) {
        private val host: Host = SampleHost(sample, question)
        var decision by mutableStateOf<Decision>(Decision.Open(1))
            private set
        var draft by mutableStateOf("")
            private set
        var choice by mutableStateOf<Int?>(null)
            private set
        var sending by mutableStateOf(false)
            private set
        private var pending: Answer? = null
        val result get() = if (decision is Decision.Recorded) host.result() else null
        val closed get() = decision is Decision.Recorded || decision == Decision.Withdrawn
        val busy get() = sending || decision == Decision.Checking
        val locked get() = busy || decision == Decision.NotReceived
        // The pending command freezes the exact source shown during send, check and retry.
        private val response get() = choice?.let { Response.Choice(it) }
            ?: draft.takeIf { it.isNotBlank() }?.let { Response.Typed(it) }
        val visibleDraft get() = if (locked && choice != null) "" else draft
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

        fun choose(index: Int) { if (!locked) choice = index }
        fun type(text: String) {
            if (locked || !question.acceptsText) return
            draft = text
            choice = null
        }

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
