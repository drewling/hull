import AppKit
import ScriptingBridge
import UniformTypeIdentifiers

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

/// Whether other windows hide all of this one. macOS tells such an app that it is hidden, and a
/// browser then stops drawing it and leaves its accessibility tree behind.
func isCovered(_ id: CGWindowID) -> Bool {
  guard let window = windowInfo(id),
    let above = CGWindowListCopyWindowInfo([.optionOnScreenAboveWindow], id) as? [Fields]
  else { return false }
  var showing = [window.frame]
  for other in above {
    guard other["kCGWindowLayer"] as? Int == 0, other["kCGWindowAlpha"] as? Double == 1,
      let raw = other["kCGWindowBounds"] as? [String: Any],
      let cover = CGRect(dictionaryRepresentation: raw as CFDictionary)
    else { continue }
    showing = showing.flatMap { part -> [CGRect] in
      let hidden = part.intersection(cover)
      if hidden.isEmpty { return [part] }
      // What is left of the part above, below, left and right of the hidden piece.
      return [
        CGRect(x: part.minX, y: part.minY, width: part.width, height: hidden.minY - part.minY),
        CGRect(x: part.minX, y: hidden.maxY, width: part.width, height: part.maxY - hidden.maxY),
        CGRect(x: part.minX, y: hidden.minY, width: hidden.minX - part.minX, height: hidden.height),
        CGRect(
          x: hidden.maxX, y: hidden.minY, width: part.maxX - hidden.maxX, height: hidden.height),
      ].filter { !$0.isEmpty }
    }
  }
  return showing.isEmpty
}

/// Titled windows on screen, frontmost first. Apps also keep tiny and offscreen ones.
private func mainWindows(_ filter: Fields = [:]) throws -> [Fields] {
  try windows(filter.merging(["on_screen_only": true]) { $1 }).filter {
    $0["layer"] as? Int == 0 && $0["title"] as? String != ""
  }
}

/// The app the user is in. AppKit only brings this up to date while the run loop turns.
private func frontmostPid() -> pid_t? {
  RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.02))
  return NSWorkspace.shared.frontmostApplication?.processIdentifier
}

/// The window server's own front process, which changes as soon as an app takes it. AppKit reports
/// that only once the new window is up, and asking the user's app to come back waits on its main
/// thread, so both go to the window server.
enum FrontProcess {
  private typealias Read = @convention(c) (UnsafeMutableRawPointer) -> Int32
  private typealias Take = @convention(c) (UnsafeMutableRawPointer, UInt32, UInt32) -> Int32
  private typealias Find = @convention(c) (pid_t, UnsafeMutableRawPointer) -> Int32
  private static let skyLight = dlopen(
    "/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight", RTLD_NOW)
  private static let read = unsafeBitCast(dlsym(skyLight, "_SLPSGetFrontProcess")!, to: Read.self)
  private static let take = unsafeBitCast(
    dlsym(skyLight, "_SLPSSetFrontProcessWithOptions")!, to: Take.self)
  private static let find = unsafeBitCast(
    dlsym(UnsafeMutableRawPointer(bitPattern: -2), "GetProcessForPID")!, to: Find.self)

  static func isHeld(by pid: pid_t) -> Bool {
    var front: UInt64 = 0
    var process: UInt64 = 0
    return read(&front) == 0 && find(pid, &process) == 0 && front == process
  }

  static func give(to pid: pid_t, window: CGWindowID) {
    var process: UInt64 = 0
    let userGenerated: UInt32 = 0x200
    if find(pid, &process) == 0 { _ = take(&process, window, userGenerated) }
  }
}

/// A browser brings itself forward a moment after it is sent a link or asked for a window, whatever
/// else it was asked. So it is put back behind the user's app at once, until it has left it alone
/// for a while or the user goes elsewhere.
func keepInFront(_ userApp: pid_t, of browser: pid_t) {
  // Being the front app does not raise a window the browser has put above the user's.
  let window = focusedWindow(of: userApp)
  let number = window.flatMap(windowID) ?? 0
  let now = { ProcessInfo.processInfo.systemUptime }
  var deadline = now() + 1
  while now() < deadline {
    RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.001))
    let front = NSWorkspace.shared.frontmostApplication?.processIdentifier
    guard front == userApp || front == browser else { return }
    guard FrontProcess.isHeld(by: browser) else { continue }
    deadline = min(deadline, now() + 0.3)
    FrontProcess.give(to: userApp, window: number)
    if let window { AXUIElementPerformAction(window, kAXRaiseAction as CFString) }
  }
}

/// Keeps the user's app in front while a click runs in a browser behind it, and for a moment after,
/// because the browser asks for the front late and may ask again.
final class FrontHold {
  private let timer: DispatchSourceTimer

  init?(over browser: pid_t) {
    guard let user = frontmostPid(), user != browser else { return nil }
    let window = focusedWindow(of: user)
    let number = window.flatMap(windowID) ?? 0
    timer = DispatchSource.makeTimerSource(queue: .global(qos: .userInteractive))
    timer.schedule(deadline: .now(), repeating: .milliseconds(2))
    timer.setEventHandler {
      guard FrontProcess.isHeld(by: browser) else { return }
      FrontProcess.give(to: user, window: number)
      if let window { AXUIElementPerformAction(window, kAXRaiseAction as CFString) }
    }
    timer.resume()
  }

  func release() {
    let timer = timer
    DispatchQueue.global().asyncAfter(deadline: .now() + 0.5) { timer.cancel() }
  }
}

private func focusedWindow(of pid: pid_t) -> AXUIElement? {
  axGet(AXUIElementCreateApplication(pid), kAXFocusedWindowAttribute)
    .map { unsafeBitCast($0, to: AXUIElement.self) }
}

/// A window of the app that is new since `before`, or its front window once that one's title
/// changed. A browser may give a link a window of its own and leave it behind another. A page that
/// was already open changes neither, so the front window also counts after a short wait.
private func openedWindow(_ pid: Int, since before: [Int: String]) throws -> Fields {
  let start = ProcessInfo.processInfo.systemUptime
  while true {
    let waited = ProcessInfo.processInfo.systemUptime - start
    let open = try mainWindows(["pid": pid])
    if let new = open.first(where: { before[$0["window_id"] as? Int ?? 0] == nil }) { return new }
    if let front = open.first, let id = front["window_id"] as? Int {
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
  let userApp = urls.isEmpty ? nil : frontmostPid()
  let before = try Dictionary(
    uniqueKeysWithValues: (urls.isEmpty ? [] : windows([:])).compactMap { window in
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
  if let userApp, userApp != pid_t(pid) { keepInFront(userApp, of: pid_t(pid)) }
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

func opened(_ window: CGWindowID) -> Bool { openedPages[window] != nil }

/// The app bundle of a running program. The kernel names the program, because AppKit at times
/// reports no application for a running one, which would leave a browser's tabs unguarded.
private func appBundle(_ pid: pid_t) -> Bundle? {
  var path = [CChar](repeating: 0, count: Int(MAXPATHLEN) * 4)
  guard proc_pidpath(pid, &path, UInt32(path.count)) > 0 else { return nil }
  // <name>.app/Contents/MacOS/<program>. Safari's path differs from its registered one.
  let bundle = URL(fileURLWithFileSystemRepresentation: path, isDirectory: false, relativeTo: nil)
    .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
  return Bundle(url: bundle)
}

/// An app that opens web links and pages holds the user's tabs.
func isBrowser(_ pid: pid_t) -> Bool {
  guard let id = appBundle(pid)?.bundleIdentifier else { return false }
  let workspace = NSWorkspace.shared
  return [
    workspace.urlsForApplications(toOpen: URL(string: "https://a.example")!),
    workspace.urlsForApplications(toOpen: .html),
  ].allSatisfy { apps in apps.contains { Bundle(url: $0)?.bundleIdentifier == id } }
}

/// Whether the browser draws with Chromium: any but Safari and Firefox's family, which ships XUL.
func isChromiumBrowser(_ pid: pid_t) -> Bool {
  guard isBrowser(pid), let app = appBundle(pid) else { return false }
  return app.bundleIdentifier?.hasPrefix("com.apple.Safari") != true
    && !FileManager.default.fileExists(
      atPath: app.bundleURL.appendingPathComponent("Contents/MacOS/XUL").path)
}

/// The user shares the browser. A window the agent opened a page in takes input only while it
/// shows such a page, and nothing else in a browser is closed or reloaded. Returns the page's
/// address when the keys would close or reload it.
func confirmPage(_ name: String, _ args: Fields, pid: pid_t, id: CGWindowID, window: AXUIElement)
  throws -> URL?
{
  let modifiers = Set((args["modifiers"] as? [String] ?? []).map { $0.lowercased() })
  let pressed = pressedKeys(args).map { $0.lowercased() }
  let keys = Set(pressed)
  let closing =
    name == "press_key" && !modifiers.isDisjoint(with: ["cmd", "command"])
    && !keys.isDisjoint(with: ["w", "r", "q"])
  let browser = closing && isBrowser(pid)
  let opened = openedPages[id] ?? []
  let wholeWindow = keys.contains("w") && modifiers.contains("shift")
  if browser, pressed.count != 1 {
    throw ToolError(
      "Send Command-W or Command-R separately. A browser tab close or reload cannot be combined with other keys.")
  }
  if browser, opened.isEmpty || wholeWindow || keys.contains("q") {
    throw ToolError(
      "That would close or reload the user's tabs. Only a tab you opened with launch_app can be closed or reloaded.")
  }
  if opened.isEmpty { return nil }
  let now = Page(window)
  let moved = ToolError(
    "This window no longer shows the page you opened (the user may have switched tabs), so nothing was sent. Open it again with launch_app.")
  guard let page = opened.first(where: { $0.shows(now, exactly: closing) }) else { throw moved }
  guard browser else { return nil }
  // Only ever a tab on the site that was opened. Once this one is on another site, the address it
  // was opened with would find some other tab.
  guard let url = now.url, let first = page.url else { return page.url }
  guard Page.sameSite(url, first) else { throw moved }
  return url
}

enum TabAction { case close, reload, load }

/// A browser ignores close and reload keys in the background, and raises itself to open a window of
/// the agent's own. Its scripting dictionary does both behind the user's work.
func scriptTab(_ pid: pid_t, showing page: URL, _ action: TabAction) throws {
  let unsupported = ToolError(
    action == .close
      ? "This browser cannot close a tab from the background, so the page stays open."
      : "This browser cannot reload a tab from the background. Click its Reload button instead.")
  let windowsKey = Selector(("windows"))
  guard let browser = SBApplication(processIdentifier: pid), browser.responds(to: windowsKey),
    let windows = browser.value(forKey: "windows") as? SBElementArray
  else { throw unsupported }
  func checkAllowed() throws {
    guard let error = browser.lastError() as NSError? else { return }
    throw ToolError(
      error.code == errAEEventNotPermitted
        ? "macOS blocked it. The user can allow Hull to control this browser in System Settings > Privacy & Security > Automation."
        : "The browser refused: \(error.localizedDescription)")
  }
  let matches = windows.flatMap {
    ($0 as? SBObject)?.value(forKey: "tabs") as? SBElementArray ?? SBElementArray()
  }
  .compactMap { $0 as? SBObject }
  .filter {
    ($0.value(forKey: "URL") as? String).flatMap { URL(string: $0) }
      .map { realAddress($0).absoluteString } == page.absoluteString
  }
  try checkAllowed()
  guard matches.count == 1, let tab = matches.first else {
    throw ToolError(
      "\(matches.isEmpty ? "No tab" : "More than one tab") shows \(page.absoluteString), so nothing was done.")
  }
  // Chromium's dictionary names these close and reload; Safari's only has the standard close.
  let plain = Selector((action == .close ? "close" : "reload"))
  let saving = Selector(("closeSaving:savingIn:"))
  if action == .load {
    tab.setValue(page.absoluteString, forKey: "URL")
  } else if tab.responds(to: plain) {
    tab.perform(plain)
  } else if action == .close, tab.responds(to: saving) {
    typealias Close = @convention(c) (AnyObject, Selector, UInt32, AnyObject?) -> Void
    let neverSave: UInt32 = 0x6E6F_2020  // 'no  '
    unsafeBitCast(tab.method(for: saving), to: Close.self)(tab, saving, neverSave, nil)
  } else {
    throw unsupported
  }
  try checkAllowed()
}

/// A reload takes the page away for a moment, so it answers once the page is back. Aside leaves a
/// reloaded pop-up window blank while other windows cover it, until it is sent the address again.
func awaitReload(_ pid: pid_t, _ page: URL, in window: AXUIElement) throws {
  // The old page is still there at first.
  RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.6))
  let deadline = ProcessInfo.processInfo.systemUptime + 0.5
  while Page(window).url == nil {
    guard ProcessInfo.processInfo.systemUptime < deadline else {
      let userApp = frontmostPid()
      try scriptTab(pid, showing: page, .load)
      if let userApp, userApp != pid { keepInFront(userApp, of: pid) }
      return
    }
    RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.05))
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
      guard let pid = args["pid"] as? Int32, pid > 0, pid != getpid(), !isBrowser(pid),
        let app = NSRunningApplication(processIdentifier: pid),
        app.terminate()
      else { throw ToolError("App unavailable or quit refused") }
      return ["quit_requested": true]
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
          == .success
      else { throw ToolError("Could not set frame. Inspect the current bounds before retrying.") }
      // A browser serving a screen reader animates a move, and a size set during it undoes it.
      let animates = axGet(AXUIElementCreateApplication(t.pid), screenReader) as? Bool == true
      let settle = {
        if animates { RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.4)) }
      }
      settle()
      guard
        AXUIElementSetAttributeValue(t.window, kAXSizeAttribute as CFString, dimensions) == .success
      else { throw ToolError("Could not set frame. Inspect the current bounds before retrying.") }
      settle()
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
