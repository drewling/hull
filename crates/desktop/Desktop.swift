import AppKit

typealias Fields = [String: Any]

/// One window's owner and frame, hidden or not, without listing the rest.
func windowInfo(_ id: CGWindowID) -> (pid: Int, frame: CGRect)? {
  // The one call that answers for a hidden window by number. It takes the numbers as pointers.
  var ids = [UnsafeRawPointer(bitPattern: UInt(id))]
  guard let array = CFArrayCreate(nil, &ids, 1, nil),
    let info = (CGWindowListCreateDescriptionFromArray(array) as? [Fields])?.first,
    let pid = info[kCGWindowOwnerPID as String] as? Int,
    let raw = info[kCGWindowBounds as String] as? [String: Any],
    let frame = CGRect(dictionaryRepresentation: raw as CFDictionary)
  else { return nil }
  return (pid, frame)
}

private func windows(_ args: Fields) throws -> [Fields] {
  var options: CGWindowListOption = [.excludeDesktopElements]
  if args["on_screen_only"] as? Bool == true { options.insert(.optionOnScreenOnly) }
  guard let list = CGWindowListCopyWindowInfo(options, kCGNullWindowID) as? [Fields] else {
    throw ToolError("WindowServer unavailable")
  }
  let filter = args["pid"] as? Int
  return list.compactMap { item in
    guard let pid = item["kCGWindowOwnerPID"] as? Int, pid != getpid(),
      let owner = item["kCGWindowOwnerName"] as? String,
      let id = item["kCGWindowNumber"] as? Int,
      let layer = item["kCGWindowLayer"] as? Int,
      let raw = item["kCGWindowBounds"] as? [String: Double],
      let frame = CGRect(dictionaryRepresentation: raw as CFDictionary), !frame.isEmpty,
      filter.map({ $0 == pid }) ?? (layer == 0 || layer == 8),
      (args["app"] as? String).map({ owner.localizedCaseInsensitiveContains($0) }) ?? true
    else { return nil }
    return [
      "pid": pid, "window_id": id, "app": owner, "title": item["kCGWindowName"] as? String ?? "",
      "bounds": bounds(frame), "on_screen": item["kCGWindowIsOnscreen"] as? Bool ?? false,
      "layer": layer,
    ]
  }
}

/// Running apps, or with a name, every installed or running app that matches it.
private func applications(matching query: String? = nil) -> [Fields] {
  var list: [Fields] = []
  var seen = Set<URL>()
  func add(_ url: URL, _ app: NSRunningApplication?) {
    seen.insert(url)
    let name = app?.localizedName ?? url.deletingPathExtension().lastPathComponent
    let bundle = app?.bundleIdentifier ?? Bundle(url: url)?.bundleIdentifier ?? ""
    if let query,
      ![name, bundle, url.path].contains(where: { $0.localizedCaseInsensitiveContains(query) })
    {
      return
    }
    list.append([
      "name": name, "bundle_id": bundle, "path": url.path, "pid": Int(app?.processIdentifier ?? 0), "running": app != nil,
      "active": app?.isActive ?? false, "hidden": app?.isHidden ?? false,
    ])
  }
  for app in NSWorkspace.shared.runningApplications where app.activationPolicy == .regular {
    if let url = app.bundleURL { add(url, app) }
  }
  guard query != nil else { return list }
  let fm = FileManager.default
  for base in fm.urls(for: .applicationDirectory, in: .allDomainsMask) {
    guard
      let walker = fm.enumerator(
        at: base, includingPropertiesForKeys: nil,
        options: [.skipsPackageDescendants, .skipsHiddenFiles])
    else { continue }
    for case let url as URL in walker where url.pathExtension == "app" && !seen.contains(url) {
      add(url, nil)
    }
  }
  return list
}

/// Titled windows on screen, frontmost first. Apps also keep tiny and offscreen ones.
private func mainWindows(_ filter: Fields = [:]) throws -> [Fields] {
  try windows(filter.merging(["on_screen_only": true]) { $1 }).filter {
    $0["layer"] as? Int == 0 && $0["title"] as? String != ""
  }
}

/// The app's front window, once it is new or its title changed since `before`. A page that was
/// already open changes neither, so the front window also counts after a short wait.
private func openedWindow(_ pid: Int, since before: [Int: String]) throws -> Fields {
  let start = ProcessInfo.processInfo.systemUptime
  while true {
    let waited = ProcessInfo.processInfo.systemUptime - start
    if let front = try mainWindows(["pid": pid]).first, let id = front["window_id"] as? Int {
      if before[id] != front["title"] as? String || waited > 2 { return front }
    } else if waited > 10 {
      return [
        "pid": pid,
        "note":
          "Opened, but the app has no titled window on screen. It may be hidden, minimized or on another Space, or Hull may lack Screen Recording access. Check list_windows before opening it again.",
      ]
    }
    RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.05))
  }
}

private func launch(_ args: Fields) throws -> Fields {
  let workspace = NSWorkspace.shared
  let named = args["bundle_id"] != nil || args["name"] != nil
  let urls = try (args["urls"] as? [String] ?? []).map { value -> URL in
    guard let link = URL(string: value),
      link.isFileURL || ["http", "https"].contains(link.scheme?.lowercased()) && link.host != nil
    else { throw ToolError("Use http, https or file:// URLs") }
    // Another app could run a local file. The default browser only shows it.
    if link.isFileURL {
      guard !named else { throw ToolError("Open a local file with urls alone") }
      guard FileManager.default.fileExists(atPath: link.path) else {
        throw ToolError("File does not exist")
      }
    }
    return link
  }
  let url: URL?
  if let id = args["bundle_id"] as? String {
    url = workspace.urlForApplication(withBundleIdentifier: id)
  } else if let name = args["name"] as? String {
    url = applications(matching: name).first {
      ($0["name"] as? String)?.caseInsensitiveCompare(name) == .orderedSame
        || $0["path"] as? String == name
    }
    .flatMap { $0["path"] as? String }.map { URL(fileURLWithPath: $0) }
  } else {
    url = urls.isEmpty ? nil : workspace.urlForApplication(toOpen: URL(string: "https://a.example")!)
  }
  guard let url else { throw ToolError("Application not found. Check list_apps.") }
  let config = NSWorkspace.OpenConfiguration()
  config.activates = false
  config.arguments = args["additional_arguments"] as? [String] ?? []
  config.createsNewApplicationInstance = args["creates_new_application_instance"] as? Bool ?? false
  let before = try Dictionary(
    uniqueKeysWithValues: (urls.isEmpty ? [] : mainWindows()).compactMap { window in
      (window["window_id"] as? Int).map { ($0, window["title"] as? String ?? "") }
    })
  var result: Result<NSRunningApplication, Error>?
  let completion: (NSRunningApplication?, Error?) -> Void = { app, error in
    DispatchQueue.main.async {
      result = app.map(Result.success) ?? .failure(error ?? ToolError("Launch failed"))
    }
  }
  if urls.isEmpty {
    workspace.openApplication(at: url, configuration: config, completionHandler: completion)
  } else {
    workspace.open(
      urls, withApplicationAt: url, configuration: config, completionHandler: completion)
  }
  let deadline = Date(timeIntervalSinceNow: 30)
  while result == nil {
    guard Date() < deadline else {
      throw ToolError(
        "The app did not report that it opened within 30 s. It may still open; check list_apps before launching it again."
      )
    }
    RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.01))
  }
  let pid = Int(try result!.get().processIdentifier)
  guard let link = urls.last else { return ["pid": pid] }
  let window = try openedWindow(pid, since: before)
  if let id = (window["window_id"] as? Int).map(CGWindowID.init),
    let element = try? axWindow(pid_t(pid), id)
  {
    openedPages[id, default: []].append(Page(element, opened: link))
  }
  return window
}

/// The pages this worker opened, by window.
private var openedPages: [CGWindowID: [Page]] = [:]

/// The user shares the browser. A window the agent opened a page in takes input only while it
/// shows such a page, and nothing else in a browser is closed or reloaded.
func confirmPage(_ name: String, _ args: Fields, pid: pid_t, id: CGWindowID, window: AXUIElement)
  throws
{
  let modifiers = Set((args["modifiers"] as? [String] ?? []).map { $0.lowercased() })
  let keys = Set(pressedKeys(args).map { $0.lowercased() })
  let closing =
    name == "press_key" && !modifiers.isDisjoint(with: ["cmd", "command"])
    && !keys.isDisjoint(with: ["w", "r", "q"])
  let opened = openedPages[id] ?? []
  if closing,
    let app = NSRunningApplication(processIdentifier: pid)?.bundleURL,
    NSWorkspace.shared.urlsForApplications(toOpen: URL(string: "https://a.example")!)
      .contains(where: { $0.path == app.path }),
    opened.isEmpty || keys.contains("q") || keys.contains("w") && modifiers.contains("shift")
  {
    throw ToolError(
      "That would close or reload the user's tabs. Only a tab you opened with launch_app can be closed or reloaded.")
  }
  if opened.isEmpty { return }
  let now = Page(window)
  guard opened.contains(where: { $0.shows(now, exactly: closing) }) else {
    throw ToolError(
      "This window no longer shows the page you opened (the user may have switched tabs), so nothing was sent. Open it again with launch_app.")
  }
}

final class Desktop {
  let capture = Capture()
  /// Recent reads of each window, so a token stays good while its element does.
  var snapshots: [CGWindowID: [Snapshot]] = [:]
  let cursor: AgentCursor

  init(_ session: String) { cursor = AgentCursor(session) }
  func indicate(_ point: CGPoint, click: Bool) { cursor.show(point, click: click) }

  func call(_ name: String, _ args: Fields) throws -> Fields {
    switch name {
    case "list_apps": return ["apps": applications(matching: args["name"] as? String)]
    case "list_windows": return ["windows": try windows(args)]
    case "get_window_state": return try state(args)
    case "launch_app": return try launch(args)
    case "kill_app":
      guard let pid = args["pid"] as? Int32, pid > 0, pid != getpid(),
        let app = NSRunningApplication(processIdentifier: pid),
        app.terminate()
      else { throw ToolError("App unavailable or quit refused") }
      return ["quit_requested": true]
    case "bring_to_front":
      let t = try target(args)
      guard let app = NSRunningApplication(processIdentifier: t.pid), app.activate(),
        AXUIElementPerformAction(t.window, kAXRaiseAction as CFString) == .success
      else { throw ToolError("Could not raise window") }
      return ["raised": true]
    case "set_window_frame":
      let t = try target(args)
      guard let x = args["x"] as? Double, let y = args["y"] as? Double,
        let width = args["width"] as? Double, width > 0, let height = args["height"] as? Double,
        height > 0
      else { throw ToolError("Invalid frame") }
      var origin = CGPoint(x: x, y: y)
      var size = CGSize(width: width, height: height)
      guard let position = AXValueCreate(.cgPoint, &origin),
        let dimensions = AXValueCreate(.cgSize, &size),
        AXUIElementSetAttributeValue(t.window, kAXPositionAttribute as CFString, position)
          == .success,
        AXUIElementSetAttributeValue(t.window, kAXSizeAttribute as CFString, dimensions) == .success
      else { throw ToolError("Could not set frame. Inspect the current bounds before retrying.") }
      return ["bounds": bounds(try axFrame(t.window))]
    case "get_desktop_state", "zoom", "parse_visual_regions", "agent_display":
      return try capture.call(name, args)
    case "check_permissions":
      return [
        "accessibility": AXIsProcessTrusted(), "screen_recording": CGPreflightScreenCaptureAccess(),
        "displays": NSScreen.screens.count,
        "system": ProcessInfo.processInfo.operatingSystemVersionString,
      ]
    case "get_agent_cursor_state", "set_agent_cursor_enabled", "set_agent_cursor_motion",
      "set_agent_cursor_badge", "set_agent_cursor_theme":
      return try cursor.call(name, args)
    default: return try input(name, args)
    }
  }
}
