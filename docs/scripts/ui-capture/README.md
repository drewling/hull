# UI capture

Native screenshots of the built app, taken any time. The app launches in the background, its window is parked off screen, keys go to the process directly, and `screencapture -l` reads the window. It does not take focus, move the owner's windows, or wait for idle time.

```sh
cargo build -p hull-app
docs/scripts/ui-capture/capture.sh target/shots/light light 1280x800 docs/scripts/ui-capture/workbench.scn
docs/scripts/ui-capture/capture.sh target/shots/dark dark 1280x800 docs/scripts/ui-capture/workbench.scn
docs/scripts/ui-capture/capture.sh target/shots/rail light 760x480 docs/scripts/ui-capture/workbench.scn
docs/scripts/ui-capture/capture.sh target/shots/noproj light 1280x800 docs/scripts/ui-capture/states.scn HULL_FIXTURE_STATE=no-project
```

Limits: the screen must be unlocked, because macOS does not composite window buffers while locked. The terminal running it needs Accessibility permission for System Events. Hover states need a real pointer and are not covered.

`keys.swift` and `wid.swift` are compiled into `target/ui-capture/` on first use.
