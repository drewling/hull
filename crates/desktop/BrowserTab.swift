import AppKit

final class BrowserTab {
    let browser: BrowserConnection
    let session: String
    private var world: Int?
    private(set) var frame = ""

    init(_ browser: BrowserConnection, id: String) throws {
        self.browser = browser
        guard let session = try browser.command("Target.attachToTarget", ["targetId": id, "flatten": true])["sessionId"] as? String else {
            throw ToolError("Could not attach to the selected tab.")
        }
        self.session = session
        try command("Page.enable")
    }

    @discardableResult
    func command(_ method: String, _ params: BrowserJSON = [:]) throws -> BrowserJSON {
        try browser.command(method, params, session: session)
    }

    func call(_ name: String, _ args: BrowserJSON) throws -> BrowserJSON {
        if name == "browser_dialog" {
            let action = args["action"] as? String
            let dialog = browser.dialog(session)
            if action == "inspect" { return dialog ?? ["present": false] }
            guard let current = dialog?["dialog_id"] as? String, current == args["dialog_id"] as? String,
                  action == "accept" || action == "dismiss" else { throw ToolError("Inspect the current dialog before answering it.") }
            var params: BrowserJSON = ["accept": action == "accept"]
            if let text = args["prompt_text"] as? String { params["promptText"] = text }
            try command("Page.handleJavaScriptDialog", params)
            return ["handled": current]
        }
        if let dialog = browser.dialog(session) { return ["dialog": dialog, "acted": false] }
        switch name {
        case "get_browser_state": return try snapshot(args)
        case "browser_navigate":
            guard let address = args["url"] as? String, let url = URL(string: address),
                  address == "about:blank" || (["https", "http"].contains(url.scheme?.lowercased()) && url.host != nil && url.user == nil && url.password == nil)
            else { throw ToolError("Specify an HTTP or HTTPS URL without embedded credentials, or about:blank.") }
            world = nil
            let navigation = try command("Page.navigate", ["url": url.absoluteString])
            if let error = navigation["errorText"] as? String { throw ToolError("Navigation failed. \(error)") }
            if let loader = navigation["loaderId"] as? String, args["observe"] as? Bool == true {
                return ["dispatched": true, "loaderId": loader]
            }
        case "browser_motion_policy":
            guard browser.owned, let mode = args["mode"] as? String, ["reduce", "default"].contains(mode) else {
                throw ToolError("Motion emulation supports reduce or default on an isolated tab.")
            }
            let features = mode == "reduce" ? [["name": "prefers-reduced-motion", "value": "reduce"]] : []
            try command("Emulation.setEmulatedMedia", ["features": features])
        case "browser_select":
            return try element(args, """
                if (!(e instanceof HTMLSelectElement) || e.multiple || e.disabled || (a.label == null) === (a.value == null))
                    throw Error('Specify a single select and one label or value')
                const options = Array.from(e.options).filter(o => a.label != null ? o.label === a.label : o.value === a.value)
                if (options.length !== 1 || options[0].matches(':disabled')) throw Error('Select option is missing, disabled or ambiguous')
                e.selectedIndex = options[0].index
                for (const name of ['input','change']) e.dispatchEvent(new Event(name, {bubbles:true}))
                return {selected:e.value}
                """)
        case "browser_type":
            guard let text = args["text"] as? String else { throw ToolError("Supply text.") }
            let focus = try element(args, """
                if (!(e instanceof HTMLInputElement || e instanceof HTMLTextAreaElement || e.isContentEditable)
                    || e.matches(':disabled,[readonly],[type=file]')) throw Error('This element is not editable')
                e.focus()
                if (e.getRootNode().activeElement !== e) throw Error('Cannot focus this field')
                if (a.replace && e.isContentEditable) {
                    const r = new Range(); r.selectNodeContents(e); const s = getSelection()
                    s.removeAllRanges(); s.addRange(r)
                } else if (a.replace) e.select()
                return {focused:true}
                """)
            if focus["dialog"] != nil { return focus }
            if args["mode"] as? String == "keystrokes" {
                for ch in text {
                    if browser.dialog(session) != nil { break }
                    try command("Input.dispatchKeyEvent", ["type": "keyDown", "key": String(ch), "text": String(ch)])
                    if browser.dialog(session) == nil { try command("Input.dispatchKeyEvent", ["type": "keyUp", "key": String(ch)]) }
                }
            } else {
                try command("Input.insertText", ["text": text])
            }
        case "browser_click", "browser_pointer":
            try pointer(args, gesture: name == "browser_click" ? "click" : args["action"] as? String ?? "")
        case "browser_set_input_files": return try setFiles(args)
        case "browser_download": return try download(args)
        default: throw ToolError("Unknown browser operation.")
        }
        if let dialog = browser.dialog(session) { return ["dialog": dialog] }
        return ["dispatched": true]
    }

    // Element handles live only in an isolated execution world on this exact tab.
    // Navigation destroys that world. Never resolve an old reference against a new DOM.
    func evaluate(_ script: String, args: BrowserJSON, object: Bool = false, waitForDOM: Bool = false) throws -> BrowserJSON {
        guard let world else { throw ToolError("Read this tab with get_browser_state to obtain current refs.") }
        let json = String(decoding: try JSONSerialization.data(withJSONObject: args), as: UTF8.self)
        let expression = "((a)=>{\n\(script)\n})(\(json))"
        let ready = "new Promise(resolve => document.addEventListener('DOMContentLoaded', resolve, {once:true}))"
        let result = try command("Runtime.evaluate", [
            "expression": waitForDOM ? "(document.readyState === 'loading' ? \(ready) : Promise.resolve()).then(()=>\(expression))" : expression,
            "awaitPromise": waitForDOM, "contextId": world, "returnByValue": !object
        ])
        if result["dialog"] != nil { return result }
        if let error = result["exceptionDetails"] as? BrowserJSON {
            let exception = error["exception"] as? BrowserJSON
            let message = (exception?["description"] as? String)?.split(separator: "\n").first
            throw ToolError(message.map(String.init) ?? "Could not inspect the current page.")
        }
        guard let output = result["result"] as? BrowserJSON else { throw ToolError("The tab did not return a result.") }
        if object { return output }
        guard let value = output["value"] as? BrowserJSON else { throw ToolError("The page changed during this call.") }
        return value
    }

    func element(_ args: BrowserJSON, _ body: String, object: Bool = false) throws -> BrowserJSON {
        // Never send host paths or unrelated tool arguments into the page.
        let input = args.filter { ["ref", "value", "label", "replace", "action", "delta_x", "delta_y", "multiple", "destination_ref", "scrollToTarget"].contains($0.key) }
        return try evaluate("""
            const e = globalThis.hullElements?.get(a.ref)
            if (!e?.isConnected) throw Error('Stale element ref. Read the current tab again.')
            \(body)
            """, args: input, object: object)
    }

    func snapshot(_ args: BrowserJSON, loader: String? = nil) throws -> BrowserJSON {
        guard let tree = try command("Page.getFrameTree")["frameTree"] as? BrowserJSON,
              let top = tree["frame"] as? BrowserJSON, let id = top["id"] as? String else {
            throw ToolError("No active frame.")
        }
        if let loader, top["loaderId"] as? String != loader {
            throw ToolError("The page changed during navigation. Read the current tab again.")
        }
        frame = id
        world = try command("Page.createIsolatedWorld", ["frameId": id, "worldName": "Hull-\(session)"])["executionContextId"] as? Int
        var result: BrowserJSON = [:]
        if args["include_snapshot"] as? Bool != false {
            var input = args.filter { ["query", "scope_ref", "continuation", "snapshot_format"].contains($0.key) }
            input["prefix"] = "p" + UUID().uuidString
            result = try evaluate(Self.readPage, args: input, waitForDOM: loader != nil)
        }
        if args["include_screenshot"] as? Bool == true {
            let format = args["screenshot_format"] as? String ?? "png"
            guard ["png","jpeg"].contains(format) else { throw ToolError("Expected png or jpeg.") }
            var params: BrowserJSON = ["format": format]
            if format == "jpeg" { params["quality"] = args["screenshot_quality"] ?? 85 }
            if let clip = args["screenshot_clip"] as? BrowserJSON {
                params["clip"] = clip.merging(["scale": 1]) { old, _ in old }
            }
            if let maxSize = args["max_image_dimension"] as? Double, maxSize > 0 {
                guard let metrics = try command("Page.getLayoutMetrics")["cssVisualViewport"] as? BrowserJSON else {
                    throw ToolError("Cannot measure the browser viewport.")
                }
                var clip = params["clip"] as? BrowserJSON ?? ["x": metrics["pageX"] ?? 0, "y": metrics["pageY"] ?? 0,
                    "width": metrics["clientWidth"] ?? 0, "height": metrics["clientHeight"] ?? 0]
                let side = max(clip["width"] as? Double ?? 0, clip["height"] as? Double ?? 0)
                clip["scale"] = min(1, maxSize / side)
                params["clip"] = clip
            }
            guard let encoded = try command("Page.captureScreenshot", params)["data"] as? String,
                  let image = Data(base64Encoded: encoded) else { throw ToolError("Chrome did not return a screenshot.") }
            result["image"] = image
        }
        return result
    }

    private static let readPage = """
        const root = a.scope_ref ? globalThis.hullElements?.get(a.scope_ref) : document
        if (!root?.isConnected) throw Error('Scope is stale. Read the tab again.')
        const query = (a.query || '').toLowerCase()
        let snapshot = globalThis.hullSnapshot
        if (a.continuation) {
            if (!snapshot || a.continuation !== snapshot.token) throw Error('Stale continuation. Read the tab again.')
        } else {
            const elements = globalThis.hullElements = new Map(), rows = []
            const visit = node => {
                for (const e of node.querySelectorAll('*')) {
                    if (e.shadowRoot) visit(e.shadowRoot)
                    const tag = e.localName
                    const actionable = e.matches('a[href],button,input,textarea,select,summary,[tabindex],[contenteditable],[onclick],[role]')
                    const content = e.matches('h1,h2,h3,h4,h5,h6,p,li,td,th,iframe,video,img,canvas,pre,label')
                    const plain = !e.childElementCount && e.innerText?.trim() && !e.closest('select,button,a,p,label,li,td,th,h1,h2,h3,h4,h5,h6')
                    if (!actionable && !content && !plain) continue
                    const rect = e.getBoundingClientRect()
                    if (!rect.width || !rect.height || getComputedStyle(e).visibility !== 'visible') continue
                    const label = (e.getAttribute('aria-label') || e.labels?.[0]?.innerText || e.innerText || e.alt || e.placeholder || e.title || e.name || '').trim()
                    if (query && !(tag+' '+label).toLowerCase().includes(query)) continue
                    const ref = a.prefix+':'+elements.size
                    elements.set(ref,e)
                    const visible = rect.bottom>0 && rect.right>0 && rect.left<innerWidth && rect.top<innerHeight
                    const row = {ref,role:e.getAttribute('role') || tag,label,visible}
                    if (e.matches(':disabled')) row.disabled = true
                    if (tag === 'input') row.type = e.type
                    if (tag === 'select') row.options = Array.from(e.options, o=>({label:o.label,value:o.value,selected:o.selected}))
                    if (e.matches('input[type=checkbox],input[type=radio]')) row.checked = e.checked
                    if (e.matches('input:not([type=password]):not([type=file]),textarea')) row.value = e.value
                    if (a.snapshot_format === 'dom_refs_v1') row.tag = tag
                    rows.push(row)
                }
            }
            visit(root)
            rows.sort((a,b)=>Number(b.visible)-Number(a.visible))
            snapshot = globalThis.hullSnapshot = {rows,offset:0}
        }
        const elements = snapshot.rows.slice(snapshot.offset,snapshot.offset+100)
        snapshot.offset += elements.length
        snapshot.token = snapshot.offset<snapshot.rows.length ? a.prefix : null
        return {title:document.title,url:location.protocol==='data:' ? 'data:' : location.href,elements,continuation:snapshot.token,ready:document.readyState}
        """
}
