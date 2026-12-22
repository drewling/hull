import AppKit
import ApplicationServices
import Carbon
import CoreGraphics

extension Desktop {
  func validateInputOptions(_ args: Fields) throws {
    if let mode = args["delivery_mode"] as? String, !["background", "foreground"].contains(mode) {
      throw ToolError("Unsupported delivery mode")
    }
    if let wait = args["post_action_wait"] as? String, !["default", "none"].contains(wait) {
      throw ToolError("Unsupported post_action_wait")
    }
    if args["locked_input"] as? Bool == true || args["scope"] as? String == "desktop"
      || args["target"] != nil || args["foreground_fallback"] as? Bool == true
    {
      throw ToolError("Use an explicit window and a fresh element_token or screenshot coordinates")
    }
  }

  func input(_ name: String, _ args: [String: Any]) throws -> [String: Any] {
    let pasteboard = NSPasteboard.general
    if name == "clipboard_read" {
      var result: [String: Any] = ["types": (pasteboard.types ?? []).map(\.rawValue)]
      if args["include_text"] as? Bool == true, let text = pasteboard.string(forType: .string) {
        result["text"] = text
      }
      return result
    }
    if name == "clipboard_write" {
      let items = [args["text"], args["file_path"], args["image_path"]].compactMap { $0 as? String }
      guard items.count == 1 else { throw ToolError("Provide exactly one clipboard value") }
      var objects: [NSPasteboardWriting] = []
      if let text = args["text"] as? String { objects = [text as NSString] }
      if let path = args["file_path"] as? String {
        guard path.hasPrefix("/"), FileManager.default.fileExists(atPath: path) else {
          throw ToolError("File does not exist")
        }
        objects = [URL(fileURLWithPath: path) as NSURL]
      }
      if let path = args["image_path"] as? String {
        guard path.hasPrefix("/"), let image = NSImage(contentsOfFile: path) else {
          throw ToolError("Cannot read image")
        }
        objects = [image]
      }
      pasteboard.clearContents()
      guard pasteboard.writeObjects(objects) else { throw ToolError("Clipboard write failed") }
      return ["ok": true]
    }
    if name == "get_cursor_position" {
      guard let event = CGEvent(source: nil) else { throw ToolError("Cannot read cursor position") }
      return ["x": event.location.x, "y": event.location.y]
    }
    try validateInputOptions(args)
    if name == "move_cursor", args["pid"] == nil && args["window_id"] == nil {
      guard let x = args["x"] as? Double, let y = args["y"] as? Double,
        NSScreen.screens.contains(where: {
          $0.frame.contains(CGPoint(x: x, y: CGDisplayBounds(CGMainDisplayID()).height - y))
        })
      else { throw ToolError("Point outside desktop") }
      indicate(CGPoint(x: x, y: y), click: false)
      return ["ok": true]
    }
    let t = try target(args)
    let waitsAfterAction = name != "move_cursor" && args["post_action_wait"] as? String != "none"
    let app = AXUIElementCreateApplication(t.pid)
    func activityState() -> (AXUIElement?, Int?, pid_t?) {
      let focused = axGet(app, kAXFocusedWindowAttribute).flatMap { value -> AXUIElement? in
        guard CFGetTypeID(value) == AXUIElementGetTypeID() else { return nil }
        return unsafeBitCast(value, to: AXUIElement.self)
      }
      return (
        focused, (axGet(app, kAXWindowsAttribute) as? [AXUIElement])?.count,
        NSWorkspace.shared.frontmostApplication?.processIdentifier
      )
    }
    let stateBefore = waitsAfterAction ? activityState() : nil
    // The wait counts from dispatch, so the cursor's travel is part of it.
    var dispatched: TimeInterval?
    defer {
      if let (focusedBefore, windowCountBefore, frontmostBefore) = stateBefore {
        let deadline = (dispatched ?? ProcessInfo.processInfo.systemUptime) + 0.1
        while ProcessInfo.processInfo.systemUptime < deadline {
          let (focusedNow, windowCountNow, frontmostNow) = activityState()
          let focusChanged =
            (focusedBefore == nil) != (focusedNow == nil)
            || (focusedBefore != nil && focusedNow != nil && !CFEqual(focusedBefore!, focusedNow!))
          if frontmostBefore != frontmostNow
            || windowCountBefore != windowCountNow || focusChanged
          {
            break
          }
          let remaining = deadline - ProcessInfo.processInfo.systemUptime
          RunLoop.current.run(until: Date(timeIntervalSinceNow: min(remaining, 0.01)))
        }
      }
    }
    if args["delivery_mode"] as? String == "foreground",
      NSWorkspace.shared.frontmostApplication?.processIdentifier != t.pid
    {
      throw ToolError("Foreground delivery requires the target app already be frontmost")
    }
    func flags(_ keys: [String]) throws -> CGEventFlags {
      var result: CGEventFlags = []
      for key in keys.map({ $0.lowercased() }) {
        switch key {
        case "cmd", "command": result.insert(.maskCommand)
        case "shift": result.insert(.maskShift)
        case "alt", "option": result.insert(.maskAlternate)
        case "ctrl", "control": result.insert(.maskControl)
        case "fn": result.insert(.maskSecondaryFn)
        default: throw ToolError("Unsupported modifier: \(key)")
        }
      }
      return result
    }
    func location(_ x: String, _ y: String) throws -> CGPoint {
      if let element = t.element, args[x] == nil && args[y] == nil {
        let frame = try axFrame(element)
        let center = CGPoint(x: frame.midX, y: frame.midY)
        guard t.frame.contains(center) else { throw ToolError("Element outside window") }
        return center
      }
      guard let x = args[x] as? NSNumber, let y = args[y] as? NSNumber else {
        throw ToolError("Coordinates required")
      }
      let local = try capture.point(args, CGPoint(x: x.doubleValue, y: y.doubleValue))
      guard local.x >= 0, local.y >= 0, local.x < t.frame.width, local.y < t.frame.height else {
        throw ToolError("Point outside window")
      }
      return CGPoint(x: t.frame.minX + local.x, y: t.frame.minY + local.y)
    }
    func post(_ event: CGEvent) throws {
      // Background AppKit windows need both the event window number and a local point.
      guard let symbol = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "CGEventSetWindowLocation"),
        let number = CGEventField(rawValue: 51)
      else { throw ToolError("Window-targeted input is unavailable on this Mac") }
      let local = unsafeBitCast(symbol, to: (@convention(c) (CGEvent, Double, Double) -> Void).self)
      let point = event.location
      local(event, point.x - t.frame.minX, point.y - t.frame.minY)
      event.setIntegerValueField(number, value: Int64(t.id))
      event.setIntegerValueField(.mouseEventWindowUnderMousePointer, value: Int64(t.id))
      event.setIntegerValueField(
        .mouseEventWindowUnderMousePointerThatCanHandleThisEvent, value: Int64(t.id))
      event.postToPid(t.pid)
    }
    func focusPoint() throws {
      let p = try location("x", "y")
      for type in [CGEventType.leftMouseDown, .leftMouseUp] {
        guard
          let event = CGEvent(
            mouseEventSource: nil, mouseType: type, mouseCursorPosition: p, mouseButton: .left)
        else { throw ToolError("Cannot create mouse event") }
        try post(event)
      }
      indicate(p, click: true)
    }
    func checkFocus() throws {
      guard let focused = axGet(app, kAXFocusedWindowAttribute), CFEqual(focused, t.window)
      else { throw ToolError("Target window is not the application's focused window") }
    }
    if name == "set_value" || name == "type_text" {
      let key = name == "set_value" ? "value" : "text"
      guard let value = args[key] as? String else { throw ToolError("Missing \(key)") }
      let delay = args["delay_ms"] as? Int ?? 0
      guard delay >= 0 else { throw ToolError("delay_ms must be nonnegative") }
      if let element = t.element {
        let attribute = name == "set_value" ? kAXValueAttribute : kAXSelectedTextAttribute
        guard delay == 0 else {
          throw ToolError("For paced typing, use a focused window or x and y")
        }
        let status = AXUIElementSetAttributeValue(element, attribute as CFString, value as CFString)
        guard status == .success else {
          throw ToolError("AX text input failed: \(status.rawValue)")
        }
        return ["ok": true]
      }
      guard name == "type_text" else { throw ToolError("An element_token is required") }
      if args["x"] != nil || args["y"] != nil { try focusPoint() }
      func type(_ utf16: [UInt16]) throws {
        try checkFocus()
        for down in [true, false] {
          guard let event = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: down) else {
            throw ToolError("Cannot create text event")
          }
          event.keyboardSetUnicodeString(stringLength: utf16.count, unicodeString: utf16)
          event.postToPid(t.pid)
        }
      }
      if delay == 0 {
        try type(Array(value.utf16))
      } else {
        for (index, character) in value.enumerated() {
          if index > 0 { Thread.sleep(forTimeInterval: Double(delay) / 1000) }
          try type(Array(String(character).utf16))
        }
      }
      return ["ok": true]
    }
    if name == "click", let element = t.element {
      guard args["modifier"] == nil, args["button"] == nil, args["count"] == nil else {
        throw ToolError("Mouse options require coordinates")
      }
      let actionNames = [
        "press": kAXPressAction, "show_menu": kAXShowMenuAction, "pick": kAXPickAction,
        "confirm": kAXConfirmAction, "cancel": kAXCancelAction,
      ]
      let action = args["action"] as? String ?? "press"
      let frame = try axFrame(element)
      let point = CGPoint(x: frame.midX, y: frame.midY)
      var status = AXError.success
      let perform = {
        status = AXUIElementPerformAction(element, (actionNames[action] ?? action) as CFString)
      }
      if cursor.leads {
        indicate(point, click: true)
        dispatched = ProcessInfo.processInfo.systemUptime
        perform()
      } else {
        // The target takes about 100 ms to press a control: travel while it does.
        dispatched = ProcessInfo.processInfo.systemUptime
        let pressed = DispatchGroup()
        DispatchQueue.global(qos: .userInteractive).async(group: pressed, execute: perform)
        indicate(point, click: true)
        pressed.wait()
      }
      guard status == .success else { throw ToolError("AX action failed: \(status.rawValue)") }
      return ["ok": true]
    }
    if name == "invoke_menu" {
      guard let path = args["path"] as? [String], !path.isEmpty else {
        throw ToolError("Menu path required")
      }
      let app = AXUIElementCreateApplication(t.pid)
      guard var node = axGet(app, kAXMenuBarAttribute) else {
        throw ToolError("Menu bar unavailable")
      }
      func menuTitle(_ text: String) -> String {
        text.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(
          of: "...", with: "…")
      }
      for title in path {
        let parent = unsafeBitCast(node, to: AXUIElement.self)
        var items = axGet(parent, kAXChildrenAttribute) as? [AXUIElement] ?? []
        if items.count == 1, axGet(items[0], kAXRoleAttribute) as? String == kAXMenuRole {
          items = axGet(items[0], kAXChildrenAttribute) as? [AXUIElement] ?? []
        }
        let expected = menuTitle(title)
        let matches = items.filter {
          menuTitle(axGet($0, kAXTitleAttribute) as? String ?? "") == expected
        }
        guard !expected.isEmpty, matches.count == 1, let next = matches.first else {
          throw ToolError("Menu item missing or ambiguous: \(title)")
        }
        node = next
      }
      let status = AXUIElementPerformAction(
        unsafeBitCast(node, to: AXUIElement.self), kAXPressAction as CFString)
      guard status == .success else { throw ToolError("Menu action failed: \(status.rawValue)") }
      return ["ok": true]
    }
    if name == "press_key" || name == "hotkey" {
      if args["x"] != nil || args["y"] != nil { try focusPoint() }
      try checkFocus()
      let keys =
        name == "hotkey"
        ? (args["keys"] as? [String] ?? [])
        : ((args["modifiers"] as? [String] ?? []) + [args["key"] as? String ?? ""])
      let special: [String: CGKeyCode] = [
        "return": 36, "enter": 36, "tab": 48, "space": 49, "delete": 51, "backspace": 51,
        "escape": 53, "esc": 53, "forward_delete": 117, "home": 115, "end": 119, "pageup": 116,
        "pagedown": 121, "left": 123, "right": 124, "down": 125, "up": 126, "f1": 122, "f2": 120,
        "f3": 99, "f4": 118, "f5": 96, "f6": 97, "f7": 98, "f8": 100, "f9": 101, "f10": 109,
        "f11": 103, "f12": 111,
      ]
      let modifiers = Set(["cmd", "command", "shift", "alt", "option", "ctrl", "control", "fn"])
      let modifiersUsed = keys.filter { modifiers.contains($0.lowercased()) }
      let normal = keys.filter { !modifiers.contains($0.lowercased()) }
      guard normal.count == 1 else { throw ToolError("One non-modifier key is required") }
      let key = normal[0].lowercased()
      var code = special[key]
      if code == nil, key.utf16.count == 1,
        let source = TISCopyCurrentKeyboardLayoutInputSource()?.takeRetainedValue(),
        let raw = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData)
      {
        let data = Unmanaged<CFData>.fromOpaque(raw).takeUnretainedValue()
        if let bytes = CFDataGetBytePtr(data) {
          let layout = UnsafeRawPointer(bytes).assumingMemoryBound(to: UCKeyboardLayout.self)
          for candidate in 0..<128 {
            var state: UInt32 = 0
            var length = 0
            var chars = [UniChar](repeating: 0, count: 4)
            let status = UCKeyTranslate(
              layout, UInt16(candidate), UInt16(kUCKeyActionDisplay), 0, UInt32(LMGetKbdType()),
              OptionBits(kUCKeyTranslateNoDeadKeysBit), &state, chars.count, &length, &chars)
            if status == noErr, String(utf16CodeUnits: chars, count: length).lowercased() == key {
              code = CGKeyCode(candidate)
              break
            }
          }
        }
      }
      guard let code else { throw ToolError("Unsupported key: \(key)") }
      let eventFlags = try flags(modifiersUsed)
      for down in [true, false] {
        guard let event = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down) else {
          throw ToolError("Cannot create key event")
        }
        event.flags = eventFlags
        event.postToPid(t.pid)
      }
      return ["ok": true]
    }
    if name == "move_cursor" {
      let point = try location("x", "y")
      indicate(point, click: false)
      return ["ok": true]
    }
    if name == "click" || name == "double_click" || name == "right_click" || name == "drag" {

      let mouseFlags = try flags(args["modifier"] as? [String] ?? [])
      let start = try location(name == "drag" ? "from_x" : "x", name == "drag" ? "from_y" : "y")
      let end = name == "drag" ? try location("to_x", "to_y") : start
      let buttonName = name == "right_click" ? "right" : (args["button"] as? String ?? "left")
      guard ["left", "right", "middle"].contains(buttonName) else {
        throw ToolError("Invalid mouse button")
      }
      let button: CGMouseButton =
        buttonName == "right" ? .right : (buttonName == "middle" ? .center : .left)
      let down: CGEventType =
        button == .right ? .rightMouseDown : (button == .center ? .otherMouseDown : .leftMouseDown)
      let up: CGEventType =
        button == .right ? .rightMouseUp : (button == .center ? .otherMouseUp : .leftMouseUp)
      let dragged: CGEventType =
        button == .right
        ? .rightMouseDragged : (button == .center ? .otherMouseDragged : .leftMouseDragged)
      let count = name == "double_click" ? 2 : (args["count"] as? Int ?? 1)
      guard count > 0 else { throw ToolError("Invalid click count") }
      func mouse(_ type: CGEventType, _ p: CGPoint, _ count: Int) throws {
        guard
          let event = CGEvent(
            mouseEventSource: nil, mouseType: type, mouseCursorPosition: p, mouseButton: button)
        else { throw ToolError("Cannot create mouse event") }
        event.flags = mouseFlags
        event.setIntegerValueField(.mouseEventClickState, value: Int64(count))
        try post(event)
      }
      let steps = args["steps"] as? Int ?? 20
      let duration = args["duration_ms"] as? Int ?? 500
      guard steps > 0, duration >= 0 else { throw ToolError("Invalid drag timing") }
      let leads = name == "drag" || cursor.leads
      if leads { indicate(start, click: true) }
      guard CFEqual(try axWindow(t.pid, t.id), t.window), try axFrame(t.window) == t.frame else {
        throw ToolError("Target changed during pointer movement")
      }
      dispatched = ProcessInfo.processInfo.systemUptime
      try mouse(.mouseMoved, start, 0)
      for n in 1...count {
        try mouse(down, start, n)
        Thread.sleep(forTimeInterval: 0.015)
        if name == "drag" {
          for i in 1...steps {
            let f = CGFloat(i) / CGFloat(steps)
            let p = CGPoint(x: start.x + (end.x - start.x) * f, y: start.y + (end.y - start.y) * f)
            try mouse(dragged, p, n)
            indicate(p, click: false)
            Thread.sleep(forTimeInterval: Double(duration) / Double(steps) / 1000)
          }
        }
        try mouse(up, end, n)
      }
      if !leads { indicate(start, click: true) }
      // A drag has been moving throughout, so it still gets the whole wait.
      if name == "drag" { dispatched = nil }
      return ["ok": true]
    }
    if name == "scroll" {
      let p = try location("x", "y")
      let direction = args["direction"] as? String ?? "down"
      let amount = args["amount"] as? Int ?? 3
      guard amount > 0, Int32(exactly: amount) != nil,
        ["up", "down", "left", "right"].contains(direction)
      else { throw ToolError("Invalid scroll") }
      let delta = Int32((direction == "down" || direction == "right") ? -amount : amount)
      guard
        let event = CGEvent(
          scrollWheelEvent2Source: nil, units: .line, wheelCount: 2,
          wheel1: direction == "up" || direction == "down" ? delta : 0,
          wheel2: direction == "left" || direction == "right" ? delta : 0, wheel3: 0)
      else { throw ToolError("Cannot create scroll event") }
      event.location = p
      dispatched = ProcessInfo.processInfo.systemUptime
      try post(event)
      indicate(p, click: false)
      return ["ok": true]
    }
    throw ToolError("Unsupported input action: \(name)")
  }
}
