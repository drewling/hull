package dev.hull.sample

internal data class Question(
    val seat: String, val age: String, val title: String, val file: String,
    val excerpt: String, val choices: List<String>, val acceptsText: Boolean = true,
    val previous: Int? = null
)

internal val questions = listOf(
    Question("Reviewer", "1m", "Publish the timetable with the 07:10 return marked provisional?",
        "launch-notes.md", "Sunday sailings are confirmed from 5 April. The 07:10 return has no crew yet, so it is listed as provisional.",
        listOf("Publish, with only the 07:10 marked provisional", "Hold until the 07:10 crew is confirmed")),
    Question("Designer", "8m", "Which photo should lead the timetable page?", "photos.md",
        "The harbour and ferry photos are both cleared for the spring page.",
        listOf("The harbour", "The ferry"), acceptsText = false),
    Question("Reviewer", "23m", "Where should lost-property requests go?", "service.md",
        "The pier office closes at 17:00. The service desk is open until the last sailing.",
        listOf("The service desk", "The pier office")),
    Question("Designer", "2h", "When should we announce the fare change?", "fares.md", "",
        listOf("On Monday", "On Friday"), previous = 0),
    Question("Reviewer", "1d", "Which pier map should riders see first?", "maps.md", "",
        listOf("The accessible route", "The full site"), previous = 0)
)

internal fun Question.label(response: Response) = when (response) {
    is Response.Typed -> response.text
    is Response.Choice -> choices[response.option]
}

internal data class Result(val title: String, val body: String)
