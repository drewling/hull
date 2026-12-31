# Hull Sample for Android

A debug-only Kotlin/Compose interaction study for [#7971](https://github.com/drewling/hull/issues/7971): Inbox → question → answer → back ([design](../docs/design/screens/android-study.md)). **Office Mac is an in-memory example.** There is no network access, pairing, message delivery, agent run, push or phone credential. Use fictional answers; a new process resets the session. [Host requirements](HOST.md) describe what a real computer would need to provide.

## Run

Use JDK 17 and the Android SDK with platform 35, build-tools 35.0.0 and platform-tools. Set `ANDROID_HOME` and `JAVA_HOME`. From this folder:

```sh
./gradlew assembleDebug testDebugUnitTest assembleDebugAndroidTest
# Set serial to your disposable emulator, never a personal phone.
serial=emulator-5554
adb -s "$serial" install -r build/outputs/apk/debug/HullSample-debug.apk
adb -s "$serial" shell am start -n dev.hull.sample/.MainActivity
adb -s "$serial" install -r build/outputs/apk/androidTest/debug/HullSample-debug-androidTest.apk
adb -s "$serial" shell am instrument -w dev.hull.sample.test/androidx.test.runner.AndroidJUnitRunner
```

This is a standalone Gradle build. The macOS and Windows builds do not depend on it. Release variants are disabled.

## Walk through it

Open a question in **Needs you**. It grows out of its card. Arm one answer: a choice, or **Write your own**. Only the armed one is sent; typed words are kept while a choice is armed. Drag the sheet down, tap outside it or use Back to return to the same card; a draft survives.

The **Sample** chip picks what the pretend computer does next: offline, lost confirmation, not received, already answered or withdrawn. It starts fresh sample questions.
