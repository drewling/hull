import AppKit

// Safari, Firefox and embedded web views expose visible content through AX,
// even when the browser does not allow scripts from Apple Events.
func readBrowserPage(_ args: BrowserJSON) throws -> BrowserJSON {
    guard let pid = args["pid"] as? Int32, pid > 0, let id = args["window_id"] as? CGWindowID,
          let app = NSRunningApplication(processIdentifier: pid), let bundle = app.bundleIdentifier,
          let action = args["action"] as? String, ["get_text","query_dom"].contains(action)
    else { throw ToolError("Use get_text or query_dom with pid and window_id.") }
    let window = try axWindow(pid, id)
    let selector = (args["css_selector"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
    if action == "query_dom" && !selector.isEmpty && selector != "*" {
        guard ["com.apple.Safari", "com.apple.SafariTechnologyPreview", "com.google.Chrome",
               "com.brave.Browser", "com.microsoft.edgemac", "org.chromium.Chromium"].contains(bundle)
        else { throw ToolError("CSS queries require Safari or Chromium with JavaScript from Apple Events enabled. Use get_text for AX content.") }
        let input: BrowserJSON = ["selector":selector,"attributes":args["attributes"] as? [String] ?? []]
        let json = String(decoding: try JSONSerialization.data(withJSONObject: input), as: UTF8.self)
        let script = """
        ((a)=>JSON.stringify(Array.from(document.querySelectorAll(a.selector),e=>({
          tag:e.localName,text:e.innerText,attributes:Object.fromEntries(a.attributes.map(k=>[k,e.getAttribute(k)]))
        }))))(\(json))
        """
        let literal = script.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"")
        // Chromium's AppleScript window ID is a session ID, not a CGWindowID.
        let frame = try nativeBounds(app, id)
        let rect = [frame.minX, frame.minY, frame.maxX, frame.maxY].map { String(Int($0)) }.joined(separator: ",")
        let operation = bundle.hasPrefix("com.apple.Safari")
            ? "do JavaScript \"\(literal)\" in current tab of targetWindow"
            : "execute active tab of targetWindow javascript \"\(literal)\""
        let source = """
        tell application id "\(bundle)"
            set targetWindow to missing value
            repeat with candidate in windows
                if bounds of candidate is {\(rect)} then
                    if targetWindow is not missing value then error "Ambiguous browser window"
                    set targetWindow to window id (id of candidate)
                end if
            end repeat
            if targetWindow is missing value then error "Window unavailable"
            return \(operation)
        end tell
        """
        var error: NSDictionary?
        guard NSRunningApplication.runningApplications(withBundleIdentifier: bundle).map(\.processIdentifier) == [pid],
              let code = NSAppleScript(source: source),
              let value = code.executeAndReturnError(&error).stringValue,
              let rows = try JSONSerialization.jsonObject(with: Data(value.utf8)) as? [BrowserJSON] else {
            throw ToolError("Cannot read the requested window's DOM. Check for overlapping windows or multiple browser profiles, the selector and permission for JavaScript from Apple Events.")
        }
        return ["source":"javascript", "elements":rows]
    }
    var stack = [(window, false)], rows: [BrowserJSON] = []
    var seen = Set<AXUIElement>()
    var found = false
    while let (node, inside) = stack.popLast() {
        guard seen.insert(node).inserted else { continue }
        let role = axGet(node, kAXRoleAttribute) as? String ?? ""
        let web = inside || role == "AXWebArea"
        if web {
            found = true
            let text = [kAXTitleAttribute, kAXDescriptionAttribute, kAXValueAttribute]
                .compactMap { axGet(node, $0) as? String }.first { !$0.isEmpty }
            if let text, axGet(node, kAXSubroleAttribute) as? String != "AXSecureTextField" {
                if rows.last?["text"] as? String != text { rows.append(["role":role, "text":text]) }
            }
        }
        let children = axGet(node, kAXChildrenAttribute) as? [AXUIElement] ?? []
        for child in children.reversed() { stack.append((child,web)) }
    }
    guard found else { throw ToolError("No accessible web content in this window. Check the target and Accessibility permission.") }
    if action == "get_text" { return ["source":"accessibility", "text":rows.compactMap { $0["text"] as? String }.joined(separator:"\n")] }
    return ["source":"accessibility", "elements":rows]
}
