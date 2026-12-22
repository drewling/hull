import AppKit

// AX has no public window-number attribute. Never infer identity from title or geometry.
@_silgen_name("_AXUIElementGetWindow")
private func windowNumber(_ element: AXUIElement, _ id: UnsafeMutablePointer<CGWindowID>) -> AXError

func axGet(_ element: AXUIElement, _ attribute: String) -> CFTypeRef? {
  var value: CFTypeRef?
  guard AXUIElementCopyAttributeValue(element, attribute as CFString, &value) == .success else {
    return nil
  }
  return value
}

func axWindow(_ pid: pid_t, _ id: CGWindowID) throws -> AXUIElement {
  guard pid > 0, id > 0 else { throw ToolError("Invalid pid or window_id") }
  guard AXIsProcessTrusted() else {
    throw ToolError("Hull needs Accessibility access in System Settings > Privacy & Security.")
  }
  let app = AXUIElementCreateApplication(pid)
  var windows = axGet(app, kAXWindowsAttribute) as? [AXUIElement] ?? []
  for window in windows {
    windows += axGet(window, "AXSheets") as? [AXUIElement] ?? []
  }
  guard
    let window = windows.first(where: {
      var number: CGWindowID = 0
      return windowNumber($0, &number) == .success && number == id
    })
  else {
    throw ToolError(
      "Window no longer available to Accessibility for this pid. Refresh list_windows.")
  }
  return window
}

func axFrame(_ element: AXUIElement) throws -> CGRect {
  var origin = CGPoint.zero
  var size = CGSize.zero
  guard let position = axGet(element, kAXPositionAttribute),
    CFGetTypeID(position) == AXValueGetTypeID(),
    let dimensions = axGet(element, kAXSizeAttribute),
    CFGetTypeID(dimensions) == AXValueGetTypeID(),
    AXValueGetValue(position as! AXValue, .cgPoint, &origin),
    AXValueGetValue(dimensions as! AXValue, .cgSize, &size)
  else { throw ToolError("Target has no accessible bounds") }
  return CGRect(origin: origin, size: size)
}

func bounds(_ frame: CGRect) -> [String: Double] {
  ["x": frame.minX, "y": frame.minY, "width": frame.width, "height": frame.height]
}

func windowIDs(_ args: [String: Any]) throws -> (pid_t, CGWindowID) {
  guard let pid = args["pid"] as? Int, let process = pid_t(exactly: pid), process > 0,
    let number = args["window_id"] as? Int, let window = CGWindowID(exactly: number), window > 0
  else { throw ToolError("Use pid and window_id from list_windows") }
  return (process, window)
}

private func label(_ element: AXUIElement) -> String {
  for key in [kAXTitleAttribute, kAXDescriptionAttribute, kAXHelpAttribute] {
    if let text = axGet(element, key) as? String, !text.isEmpty { return text }
  }
  return ""
}

struct Snapshot {
  let revision = UInt32.random(in: 1...UInt32.max)
  var id: String { String(format: "s%08x", revision) }
  let window: AXUIElement
  private var elements: [AXUIElement] = []
  private(set) var rows: [[String: Any]] = []
  private(set) var partial = false

  init(window: AXUIElement, args: [String: Any]) throws {
    self.window = window
    let depthLimit = args["max_depth"] as? Int ?? 40
    let countLimit = args["max_elements"] as? Int ?? 1000
    let query = args["query"] as? String ?? ""
    let deadline =
      ProcessInfo.processInfo.systemUptime
      + max(100, args["timeout_ms"] as? Double ?? 1000) / 1000
    var pending = [(window, 0)]
    var seen = Set<AXUIElement>()
    while let (node, depth) = pending.popLast() {
      if ProcessInfo.processInfo.systemUptime >= deadline {
        partial = true
        break
      }
      guard seen.insert(node).inserted else { continue }
      if depth > depthLimit {
        partial = true
        continue
      }
      if rows.count >= countLimit {
        partial = true
        break
      }
      if let children = axGet(node, kAXChildrenAttribute) as? [AXUIElement] {
        pending += children.reversed().map { ($0, depth + 1) }
      }
      guard let role = axGet(node, kAXRoleAttribute) as? String else {
        partial = true
        continue
      }
      let title = label(node)
      var row: [String: Any] = ["role": role, "depth": depth]
      if !title.isEmpty { row["title"] = title }
      if axGet(node, kAXSubroleAttribute) as? String != "AXSecureTextField",
        let value = axGet(node, kAXValueAttribute), value is String || value is NSNumber
      {
        row["value"] = value
      }
      if !query.isEmpty
        && ![title, role, row["value"] as? String ?? ""].contains(where: {
          $0.localizedCaseInsensitiveContains(query)
        })
      {
        continue
      }
      row["enabled"] = axGet(node, kAXEnabledAttribute) as? Bool
      row["selected"] = axGet(node, kAXSelectedAttribute) as? Bool
      row["focused"] = axGet(node, kAXFocusedAttribute) as? Bool
      row["element_token"] = "\(id):\(elements.count)"
      if let frame = try? axFrame(node) { row["bounds"] = bounds(frame) }
      elements.append(node)
      rows.append(row)
    }
    if seen.isEmpty || (rows.isEmpty && query.isEmpty) {
      throw ToolError("No accessible elements. Use capture_mode vision for a screenshot.")
    }
  }

  func resolve(_ token: String, in current: AXUIElement) throws -> AXUIElement {
    guard CFEqual(current, window), token.hasPrefix(id + ":"),
      let index = Int(token.dropFirst(id.count + 1)), elements.indices.contains(index),
      let role = axGet(elements[index], kAXRoleAttribute) as? String,
      role == rows[index]["role"] as? String,
      label(elements[index]) == (rows[index]["title"] as? String ?? "")
    else { throw ToolError("Stale element_token. Read get_window_state again.") }
    let element = elements[index]
    if !CFEqual(element, current) {
      guard let owner = axGet(element, kAXWindowAttribute), CFEqual(owner, current) else {
        throw ToolError("Element no longer belongs to this window")
      }
    }
    return element
  }
}

private func observedRow(_ row: Fields) -> NSDictionary {
  var fields = row
  fields.removeValue(forKey: "element_token")
  return fields as NSDictionary
}

extension Desktop {
  func target(_ args: [String: Any]) throws -> (
    pid: pid_t, id: CGWindowID, window: AXUIElement, frame: CGRect, element: AXUIElement?
  ) {
    let (pid, id) = try windowIDs(args)
    let window = try axWindow(pid, id)
    var element: AXUIElement?
    if let token = args["element_token"] {
      guard let snapshot = snapshots[id], let token = token as? String else {
        throw ToolError("Read this window before using an element_token")
      }
      element = try snapshot.resolve(token, in: window)
    }
    if let revision = args["ui_tree_revision"], revision as? UInt32 != snapshots[id]?.revision {
      throw ToolError("Stale tree revision")
    }
    return (pid, id, window, try axFrame(window), element)
  }

  func state(_ args: [String: Any]) throws -> [String: Any] {
    let (pid, id) = try windowIDs(args)
    var result: [String: Any] = ["pid": Int(pid), "window_id": Int(id)]
    if args["include_accessibility_tree"] as? Bool != false
      && args["capture_mode"] as? String != "vision"
    {
      let window = try axWindow(pid, id)
      let previous = snapshots[id]
      let snapshot = try Snapshot(window: window, args: args)
      snapshots[id] = snapshot
      result["title"] = label(window)
      result["bounds"] = bounds(try axFrame(window))
      if let since = args["since"] as? String,
        let previous,
        since == "latest" || since == previous.id
      {
        result["tree"] = snapshot.rows.enumerated().compactMap { index, row in
          previous.rows.indices.contains(index)
            && observedRow(previous.rows[index]) == observedRow(row)
            ? nil : row
        }
        result["removed_element_count"] = max(0, previous.rows.count - snapshot.rows.count)
        result["since_status"] = "changed"
      } else {
        result["tree"] = snapshot.rows
        if args["since"] != nil { result["since_status"] = "full_snapshot" }
      }
      result["snapshot_id"] = snapshot.id
      result["ui_tree_revision"] = snapshot.revision
      result["truncated"] = snapshot.partial
    }
    let pixelsOnly =
      args["capture_mode"] as? String == "vision"
      || args["include_accessibility_tree"] as? Bool == false
    if args["include_screenshot"] as? Bool ?? pixelsOnly {
      result.merge(try capture.call("get_window_state", args)) { _, new in new }
    }
    return result
  }
}
