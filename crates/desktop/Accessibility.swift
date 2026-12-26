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

func windowID(_ window: AXUIElement) -> CGWindowID? {
  var number: CGWindowID = 0
  return windowNumber(window, &number) == .success ? number : nil
}

let screenReader = "AXEnhancedUserInterface"
private var browsers: [pid_t: Bool] = [:]
private var turnedOn: Set<pid_t> = []

/// Chromium gives a page's controls no press, and a restored window no content at all, until a
/// screen reader asks for them. Without this, a click on a web button reports success and does
/// nothing.
private func showPages(_ pid: pid_t, _ app: AXUIElement) {
  let browser = browsers[pid] ?? isBrowser(pid)
  browsers[pid] = browser
  guard browser, axGet(app, screenReader) as? Bool != true else { return }
  // Chromium answers that this is not implemented, and turns it on two seconds later.
  AXUIElementSetAttributeValue(app, screenReader as CFString, kCFBooleanTrue)
  guard axGet(app, screenReader) as? Bool == true else { return browsers[pid] = false }
  turnedOn.insert(pid)
  RunLoop.current.run(until: Date(timeIntervalSinceNow: 2.3))
}

/// Screen reader mode slows a browser, so it goes back as it was when the run ends.
func leavePages() {
  for pid in turnedOn {
    AXUIElementSetAttributeValue(
      AXUIElementCreateApplication(pid), screenReader as CFString, kCFBooleanFalse)
  }
}

func axWindow(_ pid: pid_t, _ id: CGWindowID) throws -> AXUIElement {
  guard pid > 0, id > 0 else { throw ToolError("Invalid pid or window_id") }
  guard AXIsProcessTrusted() else {
    throw ToolError("Hull needs Accessibility access in System Settings > Privacy & Security.")
  }
  let app = AXUIElementCreateApplication(pid)
  showPages(pid, app)
  var windows = axGet(app, kAXWindowsAttribute) as? [AXUIElement] ?? []
  for window in windows {
    windows += axGet(window, "AXSheets") as? [AXUIElement] ?? []
  }
  guard let window = windows.first(where: { windowID($0) == id }) else {
    throw ToolError(
      "Window no longer available to Accessibility for this pid. Refresh list_windows.")
  }
  return window
}

private func frame(position: Any?, size dimensions: Any?) -> CGRect? {
  var origin = CGPoint.zero
  var size = CGSize.zero
  guard let position = position.map({ $0 as CFTypeRef }),
    CFGetTypeID(position) == AXValueGetTypeID(),
    let dimensions = dimensions.map({ $0 as CFTypeRef }),
    CFGetTypeID(dimensions) == AXValueGetTypeID(),
    AXValueGetValue(position as! AXValue, .cgPoint, &origin),
    AXValueGetValue(dimensions as! AXValue, .cgSize, &size)
  else { return nil }
  return CGRect(origin: origin, size: size)
}

func axFrame(_ element: AXUIElement) throws -> CGRect {
  guard
    let frame = frame(
      position: axGet(element, kAXPositionAttribute), size: axGet(element, kAXSizeAttribute))
  else { throw ToolError("Target has no accessible bounds") }
  return frame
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

private let labelAttributes = [kAXTitleAttribute, kAXDescriptionAttribute, kAXHelpAttribute]

private func label(_ element: AXUIElement) -> String {
  for key in labelAttributes {
    if let text = axGet(element, key) as? String, !text.isEmpty { return text }
  }
  return ""
}

/// Everything a row holds, read in one round trip to the app.
private func axRow(_ element: AXUIElement) -> [String: Any] {
  let names =
    labelAttributes + [
      kAXChildrenAttribute, kAXRoleAttribute, kAXSubroleAttribute, kAXValueAttribute,
      kAXEnabledAttribute, kAXSelectedAttribute, kAXFocusedAttribute, kAXPositionAttribute,
      kAXSizeAttribute,
    ]
  var values: CFArray?
  guard
    AXUIElementCopyMultipleAttributeValues(element, names as CFArray, [], &values) == .success,
    let values = values as? [Any]
  else { return [:] }
  // A missing attribute arrives as an AXValue holding its error, which no cast below accepts.
  return Dictionary(uniqueKeysWithValues: zip(names, values))
}

/// A file's address by its real path. Browsers name /tmp/x as /private/tmp/x, and both are the one
/// file. An address that cannot be resolved stays as it is, so it matches only itself.
func realAddress(_ url: URL) -> URL {
  guard url.isFileURL, let path = realpath(url.path, nil) else { return url }
  defer { free(path) }
  var parts = URLComponents(url: url, resolvingAgainstBaseURL: true)
  parts?.path = String(cString: path)
  return parts?.url ?? url
}

/// A page as its window showed it: the selected tab, or where the app shows none, its address.
struct Page {
  private var tab: AXUIElement?
  private(set) var url: URL?

  init(_ window: AXUIElement, opened: URL? = nil) {
    var pending = [window]
    var addresses: [URL] = []
    var index = 0
    while index < pending.count && index < 2000 {
      let node = pending[index]
      let attributes = axRow(node)
      index += 1
      if attributes[kAXRoleAttribute] as? String == "AXWebArea" {
        if let address = axGet(node, "AXURL") as? URL { addresses.append(address) }
        continue
      }
      if attributes[kAXSubroleAttribute] as? String == "AXTabButton",
        attributes[kAXValueAttribute] as? Bool == true
      {
        tab = node
      }
      pending += attributes[kAXChildrenAttribute] as? [AXUIElement] ?? []
    }
    // A side panel is a web area too, so a web or file address wins.
    url = (addresses.first { ["http", "https", "file"].contains($0.scheme) } ?? addresses.first)
      .map(realAddress)
    // The page may still be loading, showing the address of the one before.
    if let opened = opened.map(realAddress), url.map({ Self.sameSite($0, opened) }) != true {
      url = opened
    }
  }

  static func sameSite(_ a: URL, _ b: URL) -> Bool {
    a.isFileURL
      ? b.isFileURL && a.deletingLastPathComponent().path == b.deletingLastPathComponent().path
      : a.host == b.host && a.port == b.port && a.scheme == b.scheme
  }

  /// Whether a window showing `now` still shows this page. With no tab before or now, the agent's
  /// own clicks and redirects may have moved it to another site, so it still takes input. Closing
  /// and reloading need the exact address there, and are refused where there is neither.
  func shows(_ now: Page, exactly: Bool) -> Bool {
    if let tab { return now.tab.map { CFEqual($0, tab) } == true }
    guard let url, let current = now.url else { return !exactly }
    if !exactly { return now.tab == nil || Self.sameSite(current, url) }
    return Self.sameSite(current, url) && current.query == url.query
      && current.path.trimmingPrefix("/") == url.path.trimmingPrefix("/")
  }
}

struct Snapshot {
  let id = String(format: "s%08x", UInt32.random(in: 1...UInt32.max))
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
      let attributes = axRow(node)
      if let children = attributes[kAXChildrenAttribute] as? [AXUIElement] {
        pending += children.reversed().map { ($0, depth + 1) }
      }
      guard let role = attributes[kAXRoleAttribute] as? String else {
        partial = true
        continue
      }
      let title =
        labelAttributes.lazy.compactMap { attributes[$0] as? String }.first { !$0.isEmpty } ?? ""
      var row: [String: Any] = ["role": role, "depth": depth]
      if !title.isEmpty { row["title"] = title }
      if attributes[kAXSubroleAttribute] as? String != "AXSecureTextField",
        let value = attributes[kAXValueAttribute], value is String || value is NSNumber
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
      row["enabled"] = attributes[kAXEnabledAttribute] as? Bool
      row["selected"] = attributes[kAXSelectedAttribute] as? Bool
      row["focused"] = attributes[kAXFocusedAttribute] as? Bool
      row["element_token"] = "\(id):\(elements.count)"
      if let frame = frame(
        position: attributes[kAXPositionAttribute], size: attributes[kAXSizeAttribute])
      {
        row["bounds"] = bounds(frame)
      }
      elements.append(node)
      rows.append(row)
    }
    if seen.isEmpty || (rows.isEmpty && query.isEmpty) {
      throw ToolError("No accessible elements. Use capture_mode vision for a screenshot.")
    }
  }

  func row(_ token: String) -> [String: Any]? {
    rows.first { $0["element_token"] as? String == token }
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
      guard let reads = snapshots[id], let token = token as? String else {
        throw ToolError("Read this window before using an element_token")
      }
      guard let snapshot = reads.first(where: { token.hasPrefix($0.id + ":") }) else {
        throw ToolError("Stale element_token. Read get_window_state again.")
      }
      element = try snapshot.resolve(token, in: window)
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
      let previous = snapshots[id]?.last
      let snapshot = try Snapshot(window: window, args: args)
      snapshots[id] = Array(((snapshots[id] ?? []) + [snapshot]).suffix(16))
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
      result["truncated"] = snapshot.partial
    }
    if isCovered(id) {
      result["covered"] =
        "Other windows hide all of this one, so it may have stopped drawing: this screenshot and tree can be old. Clicks and typing still arrive, so do not repeat them. To see the result, set_window_frame it where it shows, for instance on an agent_display."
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
