# Hull Sample for Android

A debug-only Kotlin/Compose walkthrough for [#7971](https://github.com/drewling/hull/issues/7971). **Office Mac is an in-memory example.** There is no network access, real pairing, message delivery, agent run, push registration or phone credential. Use fictional answers. Starting a new process resets the session. [Host requirements](HOST.md) describe what a real computer would need to provide.

## Run on a disposable emulator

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

Start pairing, compare the sample code, then tap **Approve as Mac** in the sample tray. In **Needs you**, open the timetable question. Select an option or write an answer. Only the selected source is submitted. **Sending** is local; the recorded panel appears only after the sample host confirms. Open **Result** for the simulated outcome. The photo question accepts preset options only.

- System Back dismisses the keyboard first, then returns to Inbox with the draft intact. From Result, Back returns to the recorded answer, then Answered. From pairing it cancels. At Inbox Android handles leaving the app.
- Pull to refresh. **Scenario** in the tray starts a fresh session of fixtures, replacing previous answers and drafts. **Offline** keeps the loaded questions; Try again simulates reconnect without sending. **Lost confirmation** checks the original ID. **Not received** offers Retry only after that check. **Already answered** simulates another device winning at submit. **Withdrawn** opens Answered with read-only explanations.
- The tablet layout is intentionally single-pane. No desktop host, cross-process persistence, real task continuation or lock-screen actions are part of the sample.
