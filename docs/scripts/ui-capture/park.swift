// Size a process's first window and park it off screen, without activating it.
// usage: park <pid> <width> <height>
// Uses the Accessibility API directly, so it needs only the caller's own Accessibility
// permission, not System Events automation. Retries while the window is not yet exposed.
import ApplicationServices
import Foundation

let args = CommandLine.arguments
guard args.count == 4, let pid = pid_t(args[1]), let w = Double(args[2]), let h = Double(args[3]) else {
  FileHandle.standardError.write("usage: park <pid> <width> <height>\n".data(using: .utf8)!)
  exit(2)
}
guard AXIsProcessTrusted() else {
  FileHandle.standardError.write("park: this terminal lacks Accessibility permission\n".data(using: .utf8)!)
  exit(3)
}
let app = AXUIElementCreateApplication(pid)
for _ in 0..<40 {
  var value: CFTypeRef?
  if AXUIElementCopyAttributeValue(app, kAXWindowsAttribute as CFString, &value) == .success,
    let windows = value as? [AXUIElement], let win = windows.first
  {
    var size = CGSize(width: w, height: h)
    var origin = CGPoint(x: -(w - 4), y: 200)
    let s = AXUIElementSetAttributeValue(win, kAXSizeAttribute as CFString, AXValueCreate(.cgSize, &size)!)
    let p = AXUIElementSetAttributeValue(win, kAXPositionAttribute as CFString, AXValueCreate(.cgPoint, &origin)!)
    if s == .success && p == .success { exit(0) }
  }
  usleep(250_000)
}
FileHandle.standardError.write("park: no accessible window for pid \(pid)\n".data(using: .utf8)!)
exit(4)
