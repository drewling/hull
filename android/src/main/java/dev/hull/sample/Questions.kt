package dev.hull.sample

internal data class Question(
    val seat: String, val age: String, val title: String, val file: String,
    val excerpt: String, val choices: List<String>, val acceptsText: Boolean = true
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
        listOf("The service desk", "The pier office"))
)

internal fun Question.label(response: Response) = when (response) {
    is Response.Typed -> response.text
    is Response.Choice -> choices[response.option]
}
