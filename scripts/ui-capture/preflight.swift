import AppKit
import ApplicationServices
import CoreGraphics
import Foundation

struct TargetWindow {
  let element: AXUIElement
  let bounds: CGRect
}

func fail(_ message: String) -> Never {
  fputs("preflight: \(message)\n", stderr)
  exit(2)
}

func processCommand(_ pid: pid_t) -> String? {
  let process = Process()
  let output = Pipe()
  process.executableURL = URL(fileURLWithPath: "/bin/ps")
  process.arguments = ["-p", String(pid), "-o", "command=", "-ww"]
  process.standardOutput = output
  process.standardError = Pipe()
  do {
    try process.run()
    let data = output.fileHandleForReading.readDataToEndOfFile()
    process.waitUntilExit()
    guard process.terminationStatus == 0 else { return nil }
    return String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines)
  } catch {
    return nil
  }
}

func windowBounds(pid: pid_t, windowID: CGWindowID) -> CGRect? {
  guard let rows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
    as? [[String: Any]] else { return nil }
  let matches = rows.filter { row in
    (row[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value == pid
      && (row[kCGWindowNumber as String] as? NSNumber)?.uint32Value == windowID
      && (row[kCGWindowLayer as String] as? NSNumber)?.intValue == 0
      && ((row[kCGWindowAlpha as String] as? NSNumber)?.doubleValue ?? 0) > 0
  }
  guard matches.count == 1,
    let rawBounds = matches[0][kCGWindowBounds as String] as? NSDictionary
  else { return nil }
  var bounds = CGRect.zero
  guard CGRectMakeWithDictionaryRepresentation(rawBounds, &bounds), bounds.width > 0, bounds.height > 0 else {
    return nil
  }
  return bounds
}

func axBounds(_ element: AXUIElement) -> CGRect? {
  var positionValue: CFTypeRef?
  var sizeValue: CFTypeRef?
  guard AXUIElementCopyAttributeValue(element, kAXPositionAttribute as CFString, &positionValue) == .success,
    AXUIElementCopyAttributeValue(element, kAXSizeAttribute as CFString, &sizeValue) == .success,
    let positionValue,
    let sizeValue,
    CFGetTypeID(positionValue) == AXValueGetTypeID(),
    CFGetTypeID(sizeValue) == AXValueGetTypeID()
  else { return nil }
  let position = unsafeBitCast(positionValue, to: AXValue.self)
  let size = unsafeBitCast(sizeValue, to: AXValue.self)
  var origin = CGPoint.zero
  var dimensions = CGSize.zero
  guard AXValueGetValue(position, .cgPoint, &origin), AXValueGetValue(size, .cgSize, &dimensions) else {
    return nil
  }
  return CGRect(origin: origin, size: dimensions)
}

func close(_ lhs: CGFloat, _ rhs: CGFloat) -> Bool {
  abs(lhs - rhs) <= 1
}

func sameBounds(_ lhs: CGRect, _ rhs: CGRect) -> Bool {
  close(lhs.origin.x, rhs.origin.x)
    && close(lhs.origin.y, rhs.origin.y)
    && close(lhs.width, rhs.width)
    && close(lhs.height, rhs.height)
}

func targetWindow(pid: pid_t, windowID: CGWindowID) -> TargetWindow? {
  guard let bounds = windowBounds(pid: pid, windowID: windowID) else { return nil }
  let app = AXUIElementCreateApplication(pid)
  var value: CFTypeRef?
  guard AXUIElementCopyAttributeValue(app, kAXWindowsAttribute as CFString, &value) == .success,
    let windows = value as? [AXUIElement], windows.count == 1,
    let accessibleBounds = axBounds(windows[0]), sameBounds(accessibleBounds, bounds)
  else { return nil }
  return TargetWindow(element: windows[0], bounds: bounds)
}

func isFrontmost(_ app: NSRunningApplication, pid: pid_t) -> Bool {
  app.isActive && NSWorkspace.shared.frontmostApplication?.processIdentifier == pid
}

func isFocused(_ appElement: AXUIElement, target: AXUIElement) -> Bool {
  var focusedValue: CFTypeRef?
  guard AXUIElementCopyAttributeValue(appElement, kAXFocusedWindowAttribute as CFString, &focusedValue) == .success,
    let focused = focusedValue
  else { return false }
  return CFEqual(focused, target)
}

guard CommandLine.arguments.count == 5,
  let pidValue = Int32(CommandLine.arguments[1]), pidValue > 0,
  let windowValue = UInt32(CommandLine.arguments[2]), windowValue > 0
else {
  fail("usage: preflight <pid> <window-id> <expected-command> <identity|activate|focused>")
}

let pid = pid_t(pidValue)
let windowID = CGWindowID(windowValue)
let expectedCommand = CommandLine.arguments[3]
let mode = CommandLine.arguments[4]
guard ["identity", "activate", "focused"].contains(mode) else {
  fail("mode must be identity, activate, or focused")
}
guard AXIsProcessTrusted() else { fail("this terminal lacks Accessibility permission") }
guard let app = NSRunningApplication(processIdentifier: pid),
  let actualCommand = processCommand(pid), actualCommand == expectedCommand
else { fail("pid \(pid) no longer has the expected executable and argv") }
guard let target = targetWindow(pid: pid, windowID: windowID) else {
  fail("window \(windowID) is not the single visible layer-0 window owned by pid \(pid), or its AX bounds do not match")
}

let appElement = AXUIElementCreateApplication(pid)
if mode == "activate" {
  guard app.activate(options: []) else { fail("macOS did not activate the verified pid \(pid)") }
  var focused = false
  for _ in 0..<50 {
    if isFrontmost(app, pid: pid) && isFocused(appElement, target: target.element) {
      focused = true
      break
    }
    usleep(100_000)
  }
  guard focused else { fail("pid \(pid) did not become frontmost with window \(windowID) focused") }
} else if mode == "focused" {
  guard isFrontmost(app, pid: pid) else { fail("pid \(pid) is not the current frontmost application") }
  guard isFocused(appElement, target: target.element) else { fail("window \(windowID) is not the focused AX window for pid \(pid)") }
}

let frontmost = isFrontmost(app, pid: pid)
let focused = isFocused(appElement, target: target.element)
let bounds = target.bounds
print("pid=\(pid) argv=verified window=\(windowID) bounds=\(bounds.origin.x),\(bounds.origin.y),\(bounds.width),\(bounds.height) frontmost=\(frontmost) focused=\(focused)")
