import AppKit

private let browserHomes = [
    "com.google.Chrome": "Google/Chrome",
    "com.brave.Browser": "BraveSoftware/Brave-Browser",
    "com.microsoft.edgemac": "Microsoft Edge",
    "org.chromium.Chromium": "Chromium",
]

func defaultBrowser() -> URL? {
    URL(string: "https://example.com").flatMap { NSWorkspace.shared.urlForApplication(toOpen: $0) }
}

private func runningBrowser(_ args: BrowserJSON) throws -> NSRunningApplication {
    guard let pid = args["pid"] as? Int32, pid > 0,
          let app = NSRunningApplication(processIdentifier: pid),
          let id = app.bundleIdentifier, browserHomes[id] != nil else {
        throw ToolError("Specify the pid of a running Chrome, Brave, Chromium or Edge browser. Use page for read-only access to other browsers.")
    }
    return app
}

private func output(_ executable: String, _ arguments: [String]) throws -> String {
    let process = Process(), pipe = Pipe()
    process.executableURL = URL(fileURLWithPath: executable)
    process.arguments = arguments
    process.standardOutput = pipe
    process.standardError = FileHandle.nullDevice
    try process.run()
    let data = pipe.fileHandleForReading.readDataToEndOfFile()
    process.waitUntilExit()
    return String(decoding: data, as: UTF8.self)
}

// A DevToolsActivePort file alone could point at a different application.
private func existingEndpoint(_ app: NSRunningApplication) throws -> URL {
    let pid = String(app.processIdentifier)
    guard let id = app.bundleIdentifier, let subpath = browserHomes[id] else {
        throw ToolError("Unsupported Chromium application.")
    }
    var root = FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent("Library/Application Support").appendingPathComponent(subpath)
    let command = try output("/bin/ps", ["-ww", "-p", pid, "-o", "command="])
    if let marker = command.range(of: " --user-data-dir=") {
        let part = command[marker.upperBound...]
        let path = part[..<(part.range(of: " --")?.lowerBound ?? part.endIndex)]
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard path.hasPrefix("/") else { throw ToolError("Cannot verify this browser profile.") }
        root = URL(fileURLWithPath: path)
    }
    let file = root.appendingPathComponent("DevToolsActivePort")
    let lines = (try? String(contentsOf: file, encoding: .utf8))?.split(separator: "\n") ?? []
    guard lines.count == 2, let port = UInt16(lines[0]), port > 0,
          lines[1] == "/devtools/browser" || (lines[1].hasPrefix("/devtools/browser/") &&
              lines[1].dropFirst("/devtools/browser/".count).allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") }),
          let url = URL(string: "ws://127.0.0.1:\(port)\(lines[1])") else {
        throw ToolError("No approved DevTools endpoint for this profile. Enable remote debugging in the browser and retry, use page for visible text, or explicitly request an isolated browser.")
    }
    let listeners = try output("/usr/sbin/lsof", ["-nP", "-a", "-p", pid, "-iTCP", "-sTCP:LISTEN", "-Fn"])
    guard listeners.split(separator: "\n").contains("n127.0.0.1:\(port)") else {
        throw ToolError("The requested browser does not own the debugging port.")
    }
    return url
}

func nativeBounds(_ app: NSRunningApplication, _ window: CGWindowID) throws -> CGRect {
    guard let windows = CGWindowListCopyWindowInfo(.optionIncludingWindow, window) as? [BrowserJSON],
          let info = windows.first, info[kCGWindowOwnerPID as String] as? Int32 == app.processIdentifier,
          let bounds = info[kCGWindowBounds as String] as? BrowserJSON,
          let rect = CGRect(dictionaryRepresentation: bounds as CFDictionary) else {
        throw ToolError("The requested browser window is no longer available.")
    }
    return rect
}

private final class BrowserTarget {
    let id = UUID().uuidString
    let session: String
    let connection: BrowserConnection
    let application: NSRunningApplication?
    let nativeWindow: CGWindowID?
    var window: Int?
    var tabs: [String: BrowserTab] = [:]
    var members: Set<String> = []

    init(_ args: BrowserJSON, launch: Bool) throws {
        session = args["session"] as? String ?? "default"
        if launch {
            var executable: URL?
            if args["pid"] != nil {
                executable = try runningBrowser(args).executableURL
            } else {
                // Other Chromium browsers, such as Aside, can show their own first page, fail to take
                // screenshots and keep running after the pipe closes.
                let preferred = defaultBrowser().flatMap { Bundle(url: $0)?.bundleIdentifier }
                let known = ["com.google.Chrome", "com.brave.Browser", "com.microsoft.edgemac", "org.chromium.Chromium"]
                for id in known.filter({ $0 == preferred }) + known {
                    if let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: id),
                       let bundle = Bundle(url: url), bundle.bundleIdentifier == id, let path = bundle.executableURL {
                        executable = path
                        break
                    }
                }
            }
            guard let executable else { throw ToolError("Install Chrome, Edge, Brave or Chromium to launch an isolated browser.") }
            let profile = args["profile"] as? BrowserJSON ?? [:]
            let mode = profile["mode"] as? String ?? "isolated_new"
            let transient = mode == "isolated_new"
            let fm = FileManager.default
            var root: URL
            if transient {
                root = fm.temporaryDirectory.appendingPathComponent("hull-browser-" + UUID().uuidString)
            } else {
                guard mode == "isolated_named", let name = profile["name"] as? String,
                      !name.isEmpty, name.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") })
                else { throw ToolError("A named profile needs a name made of letters, numbers, dashes or underscores.") }
                guard let home = ProcessInfo.processInfo.environment["HOME"], home.hasPrefix("/") else {
                    throw ToolError("Named browser profiles require a home directory.")
                }
                root = URL(fileURLWithPath: home).resolvingSymlinksInPath()
                for part in ["Library", "Application Support", "Hull", "Browser Profiles"] {
                    root.appendPathComponent(part)
                    if !fm.fileExists(atPath: root.path) {
                        try fm.createDirectory(at: root, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
                    }
                    guard try root.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink == false else {
                        throw ToolError("Cannot use a linked browser profile directory.")
                    }
                }
                root.appendPathComponent(name)
            }
            try fm.createDirectory(at: root, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            guard try root.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink == false else {
                throw ToolError("Cannot use a linked browser profile.")
            }
            application = nil
            nativeWindow = nil
            connection = try BrowserConnection(executable: executable, profile: root, transient: transient,
                                               foreground: args["delivery_mode"] as? String == "foreground")
        } else {
            let app = try runningBrowser(args)
            guard let window = args["window_id"] as? CGWindowID else {
                throw ToolError("Supply the browser's native window_id and pid.")
            }
            _ = try nativeBounds(app, window)
            application = app
            nativeWindow = window
            connection = try BrowserConnection(endpoint: existingEndpoint(app))
        }
    }

    private func windowInfo(_ tab: String) throws -> BrowserJSON {
        try connection.command("Browser.getWindowForTarget", ["targetId": tab])
    }

    func list() throws -> BrowserJSON {
        let result = try connection.command("Target.getTargets")
        let pages = (result["targetInfos"] as? [BrowserJSON] ?? []).filter { $0["type"] as? String == "page" }
        var selected: [BrowserJSON] = []
        var matches = Set<Int>()
        var frame: CGRect?
        if let application, let nativeWindow {
            guard !application.isTerminated else { throw ToolError("The browser exited.") }
            frame = try nativeBounds(application, nativeWindow)
        }
        for page in pages {
            guard let tab = page["targetId"] as? String else { continue }
            if let frame {
                let info = try windowInfo(tab)
                guard let id = info["windowId"] as? Int, let b = info["bounds"] as? BrowserJSON,
                      let x = b["left"] as? Double, let y = b["top"] as? Double,
                      let width = b["width"] as? Double, let height = b["height"] as? Double,
                      frame == CGRect(x: x, y: y, width: width, height: height) else { continue }
                matches.insert(id)
            }
            let url = page["url"] as? String ?? ""
            let title = page["title"] as? String ?? ""
            selected.append(["tab_id": tab, "title": title.hasPrefix("data:") ? "" : title,
                             "url": url.hasPrefix("data:") ? "data:" : url])
        }
        if frame != nil {
            guard matches.count == 1, window == nil || window == matches.first else {
                throw ToolError("Cannot match this window to exactly one browser window. Separate overlapping windows and bind again.")
            }
            window = matches.first
        }
        guard !selected.isEmpty else { throw ToolError("This browser has no available page tabs.") }
        members = Set(selected.compactMap { $0["tab_id"] as? String })
        return ["target_id": id, "tabs": selected, "isolated": connection.owned]
    }

    func tab(_ id: String) throws -> BrowserTab {
        guard members.contains(id) else { throw ToolError("Unknown tab. Request the target's current tabs.") }
        if let window, let application, let nativeWindow {
            guard !application.isTerminated, try windowInfo(id)["windowId"] as? Int == window else {
                throw ToolError("The tab changed windows. Bind the new window first.")
            }
            _ = try nativeBounds(application, nativeWindow)
        }
        if let tab = tabs[id] { return tab }
        let tab = try BrowserTab(connection, id: id)
        tabs[id] = tab
        return tab
    }
}

final class Browser {
    private var targets: [String: BrowserTarget] = [:]

    func call(_ name: String, _ args: BrowserJSON) throws -> BrowserJSON {
        if name == "page" { return try readBrowserPage(args) }
        let session = args["session"] as? String ?? "default"
        let target: BrowserTarget
        if name == "browser_prepare" || (name == "get_browser_state" && args["target_id"] == nil) {
            let launch = name == "browser_prepare" && args["allow_launch"] as? Bool == true
            guard !launch || (args["window_id"] == nil && args["strategy"] == nil) else {
                throw ToolError("Choose an existing window or an isolated launch, never both.")
            }
            if !launch, let existing = targets.values.first(where: {
                $0.session == session && $0.application?.processIdentifier == args["pid"] as? Int32
                    && $0.nativeWindow != nil && $0.nativeWindow == args["window_id"] as? CGWindowID
            }) {
                target = existing
            } else {
                target = try BrowserTarget(args, launch: launch)
            }
            let list = try target.list()
            targets[target.id] = target
            return list
        }
        guard let key = args["target_id"] as? String, let bound = targets[key], bound.session == session else {
            throw ToolError("Unknown browser target in this session. Bind it with get_browser_state or browser_prepare.")
        }
        target = bound
        if name == "get_browser_state", args["tab_id"] == nil { return try target.list() }
        guard let id = args["tab_id"] as? String else { throw ToolError("Supply tab_id from the current target.") }
        let tab = try target.tab(id)
        var result = try tab.call(name, args)
        if args["observe"] as? Bool == true, name != "get_browser_state", result["dialog"] == nil {
            let loader = result.removeValue(forKey: "loaderId") as? String
            do { result["observation"] = try tab.snapshot([:], loader: loader) }
            catch { result["observation_error"] = error.localizedDescription }
        }
        result["target_id"] = target.id
        result["tab_id"] = id
        return result
    }
}
