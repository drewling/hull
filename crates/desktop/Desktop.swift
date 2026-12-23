import AppKit

typealias Fields = [String: Any]

func windowIsOnscreen(_ id: CGWindowID) -> Bool {
  let windows = CGWindowListCopyWindowInfo(.optionIncludingWindow, id) as? [Fields]
  return windows?.first?[kCGWindowIsOnscreen as String] as? Bool == true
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
  let urls = try (args["urls"] as? [String] ?? []).map { value -> URL in
    guard let link = URL(string: value), ["http", "https"].contains(link.scheme?.lowercased()),
      link.host != nil
    else { throw ToolError("Use HTTP(S) URLs") }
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
    url = urls.first.flatMap { workspace.urlForApplication(toOpen: $0) }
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
  return urls.isEmpty ? ["pid": pid] : try openedWindow(pid, since: before)
}

final class Desktop {
  let capture = Capture()
  var snapshots: [CGWindowID: Snapshot] = [:]
  let cursor: AgentCursor
  var config: Fields = [:]

  init(_ session: String) { cursor = AgentCursor(session) }
  func indicate(_ point: CGPoint, click: Bool) { cursor.show(point, click: click) }

  func call(_ name: String, _ args: Fields) throws -> Fields {
    switch name {
    case "list_apps": return ["apps": applications(matching: args["name"] as? String)]
    case "list_windows": return ["windows": try windows(args)]
    case "get_accessibility_tree":
      return ["apps": applications(), "windows": try windows(["on_screen_only": true])]
    case "get_window_state":
      var options = args
      for key in ["max_depth", "max_elements", "max_image_dimension"] where options[key] == nil {
        options[key] = config["get_window_state." + key] ?? config[key]
      }
      return try state(options)
    case "verify_state": return try verify(args)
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
    case "get_screen_size", "get_desktop_state", "zoom", "parse_visual_regions", "agent_display":
      return try capture.call(name, args)
    case "health_report", "check_permissions":
      return [
        "accessibility": AXIsProcessTrusted(), "screen_recording": CGPreflightScreenCaptureAccess(),
        "displays": NSScreen.screens.count,
        "system": ProcessInfo.processInfo.operatingSystemVersionString,
      ]
    case "set_config":
      try cursor.configure(args)
      config.merge(args.filter { $0.key != "session" }) { _, new in new }
      return config
    case "get_config": return config
    case "get_guide":
      return [
        "guide":
          "Select a unique pid and window_id with list_windows. Read get_window_state and act on element_token values from its tree. Actions wait up to 100 ms by default; use post_action_wait:none for a deliberately quick sequence. Batch known actions in run_steps with observe:{}. For pixels, use the latest screenshot coordinates. Re-read after a change. Use one named session for a demonstration and end_session to hide its cursor."
      ]
    case "get_agent_cursor_state", "set_agent_cursor_enabled", "set_agent_cursor_motion",
      "set_agent_cursor_badge", "set_agent_cursor_theme":
      return try cursor.call(name, args)
    default: return try input(name, args)
    }
  }

  private func verify(_ args: Fields) throws -> Fields {
    let (pid, id) = try windowIDs(args)
    guard let predicates = args["expect"] as? [Fields], !predicates.isEmpty else {
      throw ToolError("Supply expect predicates")
    }
    let deadline =
      ProcessInfo.processInfo.systemUptime + max(0, args["timeout_ms"] as? Double ?? 1000) / 1000
    var consecutive = 0
    let required = max(1, args["stable_samples"] as? Int ?? 1)
    repeat {
      let window = try windows(args).first { $0["window_id"] as? Int == Int(id) }
      var tree: [Fields]?
      let matches = try predicates.allSatisfy { predicate in
        if let test = predicate["window"] as? Fields {
          if let exists = test["exists"] as? Bool, exists != (window != nil) { return false }
          if let expected = test["bounds"] as? [String: Double] {
            guard let actual = window?["bounds"] as? [String: Double] else { return false }
            return actual.allSatisfy {
              abs($0.value - (expected[$0.key] ?? .infinity)) <= (expected["tolerance_px"] ?? 0)
            }
          }
          guard test["exists"] is Bool else { throw ToolError("Specify window.exists or bounds") }
          return true
        }
        guard let test = predicate["element"] as? Fields,
          let selector = test["selector"] as? Fields,
          test["exists"] as? Bool != false
        else { throw ToolError("Specify a positive element selector") }
        if tree == nil { tree = try Snapshot(window: axWindow(pid, id), args: [:]).rows }
        return tree?.contains { row in
          if let role = selector["role"] as? String, row["role"] as? String != role { return false }
          if let label = selector["label_contains"] as? String,
            !(row["title"] as? String ?? "").contains(label)
          {
            return false
          }
          if let value = test["value_equals"] as? String, row["value"] as? String != value {
            return false
          }
          for key in ["enabled", "selected"]
          where test[key] != nil && test[key] as? Bool != row[key] as? Bool { return false }
          return true
        } ?? false
      }
      consecutive = matches ? consecutive + 1 : 0
      if consecutive >= required || ProcessInfo.processInfo.systemUptime >= deadline { break }
      RunLoop.current.run(
        until: Date(
          timeIntervalSinceNow: min(0.08, deadline - ProcessInfo.processInfo.systemUptime)))
    } while true
    var result: Fields = ["satisfied": consecutive >= required, "stable_samples": consecutive]
    if args["include_screenshot"] as? Bool == true {
      result.merge(try capture.call("get_window_state", args)) { _, new in new }
    }
    return result
  }
}
