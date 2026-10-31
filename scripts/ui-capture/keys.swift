// Post key events to one pid without activating it.
// usage: keys <pid> <token>...   tokens include cmd+k, cmdshift+v, shift+tab, text:<string>, sleep:<ms>
import CoreGraphics
import Foundation
import AppKit
import ApplicationServices
import ImageIO

func fail(_ message: String) -> Never {
  fputs("keys: \(message)\n", stderr)
  exit(2)
}

guard CommandLine.arguments.count >= 2,
  let pidValue = Int32(CommandLine.arguments[1]), pidValue > 0
else {
  fail("usage: keys <pid> <token>...")
}
let pid = pid_t(pidValue)

func focusedCaptureMode() -> Bool {
  ProcessInfo.processInfo.environment["HULL_CAPTURE_ACTIVATE_PID"] == "1"
}

func processCommand(_ targetPID: pid_t) -> String? {
  let process = Process()
  let output = Pipe()
  process.executableURL = URL(fileURLWithPath: "/bin/ps")
  process.arguments = ["-p", String(targetPID), "-o", "command=", "-ww"]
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

func liveWindowBounds(_ targetPID: pid_t, _ windowID: CGWindowID) -> CGRect? {
  guard let rows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
    as? [[String: Any]] else { return nil }
  let matches = rows.filter { row in
    (row[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value == targetPID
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

func axWindowBounds(_ element: AXUIElement) -> CGRect? {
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

func verifyFocusedTarget(requireFreshShot: Bool = false) -> (windowID: CGWindowID, bounds: CGRect) {
  guard focusedCaptureMode(),
    let windowText = ProcessInfo.processInfo.environment["HULL_CAPTURE_WINDOW_ID"],
    let windowValue = UInt32(windowText), windowValue > 0,
    let expectedCommand = ProcessInfo.processInfo.environment["HULL_CAPTURE_EXPECTED_COMMAND"],
    let actualCommand = processCommand(pid), actualCommand == expectedCommand,
    let app = NSRunningApplication(processIdentifier: pid), app.isActive,
    NSWorkspace.shared.frontmostApplication?.processIdentifier == pid,
    AXIsProcessTrusted()
  else { fail("focused-target identity/frontmost preflight failed") }

  let windowID = CGWindowID(windowValue)
  guard let bounds = liveWindowBounds(pid, windowID) else {
    fail("window \(windowID) is no longer the visible layer-0 window owned by pid \(pid)")
  }
  let appElement = AXUIElementCreateApplication(pid)
  var windowsValue: CFTypeRef?
  guard AXUIElementCopyAttributeValue(appElement, kAXWindowsAttribute as CFString, &windowsValue) == .success,
    let windows = windowsValue as? [AXUIElement], windows.count == 1,
    let accessibleBounds = axWindowBounds(windows[0]), sameBounds(accessibleBounds, bounds)
  else { fail("the live AX window no longer matches window \(windowID) and its CG bounds") }
  var focusedValue: CFTypeRef?
  guard AXUIElementCopyAttributeValue(appElement, kAXFocusedWindowAttribute as CFString, &focusedValue) == .success,
    let focused = focusedValue, CFEqual(focused, windows[0])
  else { fail("window \(windowID) is not the focused AX window for pid \(pid)") }

  if requireFreshShot {
    guard let encodedBounds = ProcessInfo.processInfo.environment["HULL_CAPTURE_LAST_BOUNDS"] else {
      fail("no measured bounds are associated with the latest screenshot")
    }
    let numbers = encodedBounds.split(separator: ",").compactMap { Double($0) }
    guard numbers.count == 4, numbers.allSatisfy(\.isFinite) else {
      fail("invalid bounds recorded for the latest screenshot")
    }
    let shotBounds = CGRect(x: numbers[0], y: numbers[1], width: numbers[2], height: numbers[3])
    guard sameBounds(bounds, shotBounds) else {
      fail("window bounds changed since the screenshot; capture a new frame before clicking")
    }
  }
  return (windowID, bounds)
}

let codes: [String: CGKeyCode] = [
  "a": 0, "b": 11, "c": 8, "d": 2, "e": 14, "f": 3, "g": 5, "h": 4, "i": 34,
  "j": 38, "k": 40, "l": 37, "m": 46, "n": 45, "o": 31, "p": 35, "q": 12,
  "r": 15, "s": 1, "t": 17, "u": 32, "v": 9, "w": 13, "x": 7, "y": 16, "z": 6,
  "0": 29, "1": 18, "2": 19, "3": 20, "4": 21, "5": 23, "6": 22, "7": 26, "8": 28, "9": 25,
  "down": 125, "up": 126, "left": 123, "right": 124, "enter": 36, "esc": 53, "bs": 51, "pgdn": 121, "pgup": 116,
  "\\": 42, "tab": 48,
]
func post(_ code: CGKeyCode, _ flags: CGEventFlags = [], text: String? = nil) {
  for down in [true, false] {
    if focusedCaptureMode() { _ = verifyFocusedTarget() }
    guard let e = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down) else {
      fail("could not create keyboard event")
    }
    e.flags = flags
    if let t = text { let u = Array(t.utf16); e.keyboardSetUnicodeString(stringLength: u.count, unicodeString: u) }
    e.postToPid(pid)
    usleep(30_000)
  }
}
let textCodes: [Character: CGKeyCode] = [
  "a": 0, "b": 11, "c": 8, "d": 2, "e": 14, "f": 3, "g": 5, "h": 4, "i": 34,
  "j": 38, "k": 40, "l": 37, "m": 46, "n": 45, "o": 31, "p": 35, "q": 12,
  "r": 15, "s": 1, "t": 17, "u": 32, "v": 9, "w": 13, "x": 7, "y": 16, "z": 6,
  " ": 49, "-": 27, "0": 29, "1": 18, "2": 19, "3": 20, "4": 21, "5": 23,
  "6": 22, "7": 26, "8": 28, "9": 25,
]
var tokens = Array(CommandLine.arguments.dropFirst(2))
if tokens.first?.hasPrefix("text:") == true, tokens.count > 1 {
  tokens = [tokens.joined(separator: " ")]
}
for tok in tokens {
  if tok.hasPrefix("text:") {
    for ch in tok.dropFirst(5).replacingOccurrences(of: "_", with: " ") {
      guard let code = textCodes[Character(String(ch).lowercased())] else {
        fail("unsupported text character \(ch)")
      }
      post(code, text: String(ch))
    }
  } else if tok.hasPrefix("sleep:") {
    guard let milliseconds = UInt32(tok.dropFirst(6)) else {
      fail("invalid sleep token \(tok)")
    }
    usleep(milliseconds * 1000)
  } else if tok == "enterhold" {
    if focusedCaptureMode() { _ = verifyFocusedTarget() }
    guard let d = CGEvent(keyboardEventSource: nil, virtualKey: 36, keyDown: true) else {
      fail("could not create keyboard event")
    }
    d.postToPid(pid); usleep(300_000)
    for _ in 0..<6 {
      guard let r = CGEvent(keyboardEventSource: nil, virtualKey: 36, keyDown: true) else {
        fail("could not create keyboard event")
      }
      r.setIntegerValueField(.keyboardEventAutorepeat, value: 1); r.postToPid(pid); usleep(60_000)
    }
    guard let up = CGEvent(keyboardEventSource: nil, virtualKey: 36, keyDown: false) else {
      fail("could not create keyboard event")
    }
    up.postToPid(pid)
  } else if tok.hasPrefix("click-image:") {
    guard focusedCaptureMode() else { fail("click-image requires HULL_CAPTURE_ACTIVATE_PID=1") }
    let components = tok.split(separator: ":", omittingEmptySubsequences: false)
    guard components.count == 3 else { fail("use click-image:x,y:button-x,button-y,button-width,button-height") }
    let clickValues = components[1].split(separator: ",").compactMap { Double($0) }
    let buttonValues = components[2].split(separator: ",").compactMap { Double($0) }
    guard clickValues.count == 2, buttonValues.count == 4,
      clickValues.allSatisfy(\.isFinite), buttonValues.allSatisfy(\.isFinite),
      buttonValues[2] > 4, buttonValues[3] > 4
    else { fail("invalid click-image coordinates or button bounds") }
    let clickInImage = CGPoint(x: clickValues[0], y: clickValues[1])
    let measuredButton = CGRect(x: buttonValues[0], y: buttonValues[1], width: buttonValues[2], height: buttonValues[3])
    guard measuredButton.insetBy(dx: 2, dy: 2).contains(clickInImage) else {
      fail("the click point is not inset inside the measured Retry bounds")
    }
    guard let shotPath = ProcessInfo.processInfo.environment["HULL_CAPTURE_LAST_SHOT"],
      let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: shotPath) as CFURL, nil),
      let image = CGImageSourceCreateImageAtIndex(source, 0, nil), image.width > 0, image.height > 0
    else { fail("could not read the latest screenshot dimensions") }
    let target = verifyFocusedTarget(requireFreshShot: true)
    guard clickInImage.x >= 0, clickInImage.y >= 0,
      clickInImage.x < CGFloat(image.width), clickInImage.y < CGFloat(image.height)
    else { fail("click point is outside the latest screenshot") }
    let screenPoint = CGPoint(
      x: target.bounds.minX + clickInImage.x * target.bounds.width / CGFloat(image.width),
      y: target.bounds.minY + clickInImage.y * target.bounds.height / CGFloat(image.height)
    )
    guard target.bounds.insetBy(dx: 1, dy: 1).contains(screenPoint) else {
      fail("converted click point is outside the live window bounds")
    }
    fputs("click guard: pid=\(pid) argv=verified window=\(target.windowID) image=\(image.width)x\(image.height) bounds=\(target.bounds.origin.x),\(target.bounds.origin.y),\(target.bounds.width),\(target.bounds.height) button=\(measuredButton) screen=\(screenPoint.x),\(screenPoint.y)\n", stderr)
    guard let down = CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: screenPoint, mouseButton: .left),
      let up = CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: screenPoint, mouseButton: .left)
    else { fail("could not create guarded pointer events") }
    let finalTarget = verifyFocusedTarget(requireFreshShot: true)
    guard finalTarget.windowID == target.windowID, sameBounds(finalTarget.bounds, target.bounds) else {
      fail("target window changed immediately before the guarded click")
    }
    down.postToPid(pid)
    usleep(50_000)
    up.postToPid(pid)
  } else if tok.hasPrefix("move:") || tok.hasPrefix("click:") {
    if focusedCaptureMode() { fail("focused proof mode accepts only the guarded click-image token") }
    // screen points x,y
    let components = tok.split(separator: ":")
    guard components.count == 2 else { fail("invalid pointer token \(tok)") }
    let values = components[1].split(separator: ",").compactMap { Double($0) }
    guard values.count == 2 else { fail("invalid pointer token \(tok)") }
    let parts = values
    let p = CGPoint(x: parts[0], y: parts[1])
    if tok.hasPrefix("move:") {
      guard let event = CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: p, mouseButton: .left) else {
        fail("could not create pointer event")
      }
      event.postToPid(pid)
    } else {
      guard let down = CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: p, mouseButton: .left) else {
        fail("could not create pointer event")
      }
      down.postToPid(pid)
      usleep(50_000)
      guard let up = CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: p, mouseButton: .left) else {
        fail("could not create pointer event")
      }
      up.postToPid(pid)
    }
  } else if tok.hasPrefix("shift+") {
    let key = String(tok.dropFirst(6))
    guard let code = codes[key] else { fail("unknown token \(tok)") }
    post(code, .maskShift)
  } else if tok.hasPrefix("cmdshift+") {
    let key = String(tok.dropFirst(9))
    guard let code = codes[key] else { fail("unknown token \(tok)") }
    post(code, [.maskCommand, .maskShift])
  } else if tok.hasPrefix("cmd+") {
    let key = String(tok.dropFirst(4))
    guard let code = codes[key] else { fail("unknown token \(tok)") }
    post(code, .maskCommand)
  } else {
    guard let code = codes[tok] else { fail("unknown token \(tok)") }
    post(code)
  }
  usleep(120_000)
}
