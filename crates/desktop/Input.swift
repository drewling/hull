import AppKit
import ApplicationServices
import CoreGraphics

extension Desktop {
    func input(_ name: String, _ args: [String: Any]) throws -> [String: Any] {
        let pasteboard = NSPasteboard.general
        if name == "clipboard_read" {
            var result: [String: Any] = ["types": (pasteboard.types ?? []).map(\.rawValue)]
            if args["include_text"] as? Bool == true, let text = pasteboard.string(forType: .string) { result["text"] = text }
            return result
        }
        if name == "clipboard_write" {
            let items = [args["text"], args["file_path"], args["image_path"]].compactMap { $0 as? String }
            guard items.count == 1 else { throw ToolError("Provide exactly one clipboard value") }
            var objects: [NSPasteboardWriting] = []
            if let text = args["text"] as? String { objects = [text as NSString] }
            if let path = args["file_path"] as? String {
                guard path.hasPrefix("/"), FileManager.default.fileExists(atPath: path) else { throw ToolError("File does not exist") }
                objects = [URL(fileURLWithPath: path) as NSURL]
            }
            if let path = args["image_path"] as? String {
                guard path.hasPrefix("/"), let image = NSImage(contentsOfFile: path) else { throw ToolError("Cannot read image") }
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
        if args["delivery_mode"] as? String == "foreground" { throw ToolError("Foreground delivery is unavailable") }
        if args["scope"] as? String == "desktop" { throw ToolError("Desktop input is unavailable") }
        if args["modifier"] != nil { throw ToolError("Mouse modifiers are unavailable") }
        let t = try target(args)
        if name == "set_value" || name == "type_text" {
            guard let element = t.element else { throw ToolError("An element_token is required for text input") }
            let key = name == "set_value" ? "value" : "text"
            guard let value = args[key] as? String else { throw ToolError("Missing \(key)") }
            let attribute = name == "set_value" ? kAXValueAttribute : kAXSelectedTextAttribute
            let status = AXUIElementSetAttributeValue(element, attribute as CFString, value as CFString)
            guard status == .success else { throw ToolError("AX text input failed: \(status.rawValue)") }
            return ["ok": true]
        }
        if name == "click", let element = t.element {
            let actionNames = ["press": kAXPressAction, "show_menu": kAXShowMenuAction, "pick": kAXPickAction, "confirm": kAXConfirmAction, "cancel": kAXCancelAction]
            let action = args["action"] as? String ?? "press"
            let status = AXUIElementPerformAction(element, (actionNames[action] ?? action) as CFString)
            guard status == .success else { throw ToolError("AX action failed: \(status.rawValue)") }
            let frame = try axFrame(element)
            indicate(CGPoint(x: frame.midX, y: frame.midY), click: true)
            return ["ok": true]
        }
        if name == "invoke_menu" {
            guard let path = args["path"] as? [String], !path.isEmpty else { throw ToolError("Menu path required") }
            let app = AXUIElementCreateApplication(t.pid)
            guard var node = axGet(app, kAXMenuBarAttribute) else { throw ToolError("Menu bar unavailable") }
            for title in path {
                var queue: [AXUIElement] = [unsafeBitCast(node, to: AXUIElement.self)]
                var found: AXUIElement?
                while !queue.isEmpty {
                    let current = queue.removeFirst()
                    if axGet(current, kAXTitleAttribute) as? String == title { found = current; break }
                    if let children = axGet(current, kAXChildrenAttribute) as? [AXUIElement] { queue.append(contentsOf: children) }
                }
                guard let next = found else { throw ToolError("Menu item not found: \(title)") }
                node = next
            }
            let status = AXUIElementPerformAction(unsafeBitCast(node, to: AXUIElement.self), kAXPressAction as CFString)
            guard status == .success else { throw ToolError("Menu action failed: \(status.rawValue)") }
            return ["ok": true]
        }
        if name == "press_key" || name == "hotkey" {
            guard let focused = axGet(AXUIElementCreateApplication(t.pid), kAXFocusedWindowAttribute), CFEqual(focused, t.window) else { throw ToolError("Target window is not the application's focused window") }
            let keys = name == "hotkey" ? (args["keys"] as? [String] ?? []) : ((args["modifiers"] as? [String] ?? []) + [args["key"] as? String ?? ""])
            let codes: [String: CGKeyCode] = ["a":0,"s":1,"d":2,"f":3,"h":4,"g":5,"z":6,"x":7,"c":8,"v":9,"b":11,"q":12,"w":13,"e":14,"r":15,"y":16,"t":17,"1":18,"2":19,"3":20,"4":21,"6":22,"5":23,"9":25,"7":26,"8":28,"0":29,"o":31,"u":32,"i":34,"p":35,"return":36,"enter":36,"l":37,"j":38,"k":40,"n":45,"m":46,"tab":48,"space":49,"delete":51,"escape":53,"left":123,"right":124,"down":125,"up":126]
            var flags: CGEventFlags = []; var code: CGKeyCode?
            for key in keys.map({ $0.lowercased() }) {
                switch key { case "cmd", "command": flags.insert(.maskCommand); case "shift": flags.insert(.maskShift); case "alt", "option": flags.insert(.maskAlternate); case "ctrl", "control": flags.insert(.maskControl); case "fn": flags.insert(.maskSecondaryFn); default: guard code == nil, let c = codes[key] else { throw ToolError("Unsupported key: \(key)") }; code = c }
            }
            guard let code else { throw ToolError("A non-modifier key is required") }
            for down in [true, false] { guard let event = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down) else { throw ToolError("Cannot create key event") }; event.flags = flags; event.postToPid(t.pid) }
            return ["ok": true]
        }
        func location(_ x: String, _ y: String) throws -> CGPoint {
            guard let x = args[x] as? NSNumber, let y = args[y] as? NSNumber else { throw ToolError("Coordinates required") }
            let local = try capture.point(args, CGPoint(x: x.doubleValue, y: y.doubleValue))
            guard local.x >= 0, local.y >= 0, local.x < t.frame.width, local.y < t.frame.height else { throw ToolError("Point outside window") }
            return CGPoint(x: t.frame.minX + local.x, y: t.frame.minY + local.y)
        }
        func post(_ event: CGEvent) {
            event.setIntegerValueField(.mouseEventWindowUnderMousePointer, value: Int64(t.id))
            event.setIntegerValueField(.mouseEventWindowUnderMousePointerThatCanHandleThisEvent, value: Int64(t.id))
            event.postToPid(t.pid)
        }
        if name == "move_cursor" { let point = try location("x", "y"); indicate(point, click: false); return ["ok": true] }
        if name == "click" || name == "double_click" || name == "right_click" || name == "drag" {
            let start = try location(name == "drag" ? "from_x" : "x", name == "drag" ? "from_y" : "y")
            let end = name == "drag" ? try location("to_x", "to_y") : start
            let button: CGMouseButton = name == "right_click" || args["button"] as? String == "right" ? .right : .left
            let down: CGEventType = button == .right ? .rightMouseDown : .leftMouseDown
            let up: CGEventType = button == .right ? .rightMouseUp : .leftMouseUp
            let dragged: CGEventType = button == .right ? .rightMouseDragged : .leftMouseDragged
            let count = name == "double_click" ? 2 : (args["count"] as? Int ?? 1)
            guard (1...3).contains(count) else { throw ToolError("Invalid click count") }
            func mouse(_ type: CGEventType, _ p: CGPoint, _ count: Int) throws {
                guard let event = CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: p, mouseButton: button) else { throw ToolError("Cannot create mouse event") }
                event.setIntegerValueField(.mouseEventClickState, value: Int64(count)); post(event)
            }
            let steps = args["steps"] as? Int ?? 20, duration = args["duration_ms"] as? Int ?? 500
            guard (1...200).contains(steps), (0...10000).contains(duration) else { throw ToolError("Invalid drag timing") }
            indicate(start, click: true)
            for n in 1...count {
                try mouse(down, start, n)
                if name == "drag" {
                    for i in 1...steps { let f = CGFloat(i) / CGFloat(steps); let p = CGPoint(x: start.x + (end.x-start.x)*f, y: start.y + (end.y-start.y)*f); try mouse(dragged, p, n); indicate(p, click: false); Thread.sleep(forTimeInterval: Double(duration) / Double(steps) / 1000) }
                }
                try mouse(up, end, n)
            }
            return ["ok": true]
        }
        if name == "scroll" {
            let p = try location("x", "y")
            let direction = args["direction"] as? String ?? "down", amount = args["amount"] as? Int ?? 3
            guard (1...50).contains(amount), ["up", "down", "left", "right"].contains(direction) else { throw ToolError("Invalid scroll") }
            let delta = Int32((direction == "down" || direction == "right") ? -amount : amount)
            guard let event = CGEvent(scrollWheelEvent2Source: nil, units: .line, wheelCount: 2, wheel1: direction == "up" || direction == "down" ? delta : 0, wheel2: direction == "left" || direction == "right" ? delta : 0, wheel3: 0) else { throw ToolError("Cannot create scroll event") }
            event.location = p; post(event); indicate(p, click: false); return ["ok": true]
        }
        throw ToolError("Unsupported input action: \(name)")
    }
}
