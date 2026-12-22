import Foundation

extension BrowserTab {
    private func point(_ args: BrowserJSON, scroll: Bool = true) throws -> (Double, Double) {
        var input = args
        input["scrollToTarget"] = scroll
        let position = args["ref"] == nil ? args : try element(input, """
            if (a.scrollToTarget) e.scrollIntoView({block:'nearest', inline:'nearest',behavior:'instant'})
            const b=e.getBoundingClientRect()
            const x=(Math.max(0,b.left)+Math.min(innerWidth,b.right))/2
            const y=(Math.max(0,b.top)+Math.min(innerHeight,b.bottom))/2
            const top=e.getRootNode().elementFromPoint(x,y)
            if (!b.width || !b.height || !e.contains(top) || e.matches(':disabled'))
                throw Error('Target is hidden, disabled or covered')
            return {x,y}
            """)
        guard let x = position["x"] as? Double, let y = position["y"] as? Double, x >= 0, y >= 0 else {
            throw ToolError("Specify a ref or non-negative viewport coordinates.")
        }
        return (x, y)
    }

    func pointer(_ args: BrowserJSON, gesture: String) throws {
        if args["input_route"] as? String == "dom_event" {
            var input = args
            input["action"] = gesture
            _ = try element(input, """
                if (e.matches(':disabled')) throw Error('Disabled control')
                function emit(target,type,button=0) {
                    const EventType = type.startsWith('pointer') ? PointerEvent : MouseEvent
                    const rect = target.getBoundingClientRect()
                    target.dispatchEvent(new EventType(type,{bubbles:true,cancelable:true,composed:true,
                        clientX:rect.left+rect.width/2,clientY:rect.top+rect.height/2,button}))
                }
                switch (a.action) {
                case 'hover':
                    for (const name of ['pointerover','mouseover','pointermove','mousemove']) emit(e,name)
                    break
                case 'scroll':
                    e.dispatchEvent(new WheelEvent('wheel',{bubbles:true,deltaX:a.delta_x,deltaY:a.delta_y}))
                    break
                case 'drag': {
                    const end = globalThis.hullElements.get(a.destination_ref)
                    if (!end?.isConnected) throw Error('DOM drag requires a current destination_ref')
                    emit(e,'pointerdown'); emit(e,'mousedown')
                    emit(end,'pointermove'); emit(end,'mousemove'); emit(end,'pointerup'); emit(end,'mouseup')
                    break
                }
                case 'click': case 'double_click': case 'right_click':
                    for(let i=0;i<(a.action==='double_click'?2:1);i++) {
                        const right = a.action==='right_click'
                        for(const name of ['pointerdown','mousedown','pointerup','mouseup',right?'contextmenu':'click'])
                            emit(e,name,right?2:0)
                    }
                    if(a.action==='double_click') emit(e,'dblclick')
                    break
                default: throw Error('Unknown gesture')
                }
                return {}
                """)
            return
        }
        guard args["input_route"] == nil || args["input_route"] as? String == "trusted" else {
            throw ToolError("Choose trusted or dom_event.")
        }
        let (x,y) = try point(args)
        func send(_ type: String, _ fields: BrowserJSON = [:]) throws {
            guard browser.dialog(session) == nil else { return }
            var params: BrowserJSON = ["type": type, "x": x, "y": y]
            params.merge(fields) { _, new in new }
            try command("Input.dispatchMouseEvent", params)
        }
        switch gesture {
        case "hover": try send("mouseMoved")
        case "scroll":
            let dx = args["delta_x"] as? Double ?? 0, dy = args["delta_y"] as? Double ?? 0
            guard dx != 0 || dy != 0 else { throw ToolError("Set delta_x or delta_y for a scroll.") }
            try send("mouseWheel", ["deltaX": dx, "deltaY": dy])
        case "drag":
            let (endX,endY) = try point(["ref":args["destination_ref"], "x":args["to_x"], "y":args["to_y"]].compactMapValues { $0 })
            let (currentX, currentY) = try point(args, scroll: false)
            guard currentX == x && currentY == y else {
                throw ToolError("Drag source moved while revealing the destination; choose visible targets.")
            }
            try send("mouseMoved")
            try send("mousePressed", ["button":"left", "clickCount":1])
            let release: BrowserJSON = ["button":"left", "clickCount":1, "x":endX, "y":endY]
            do {
                for i in 1...8 {
                    let t = Double(i)/8
                    try send("mouseMoved", ["button":"left", "buttons":1, "x":x+(endX-x)*t, "y":y+(endY-y)*t])
                }
            } catch {
                try send("mouseReleased", release)
                throw error
            }
            try send("mouseReleased", release)
        case "click", "right_click", "double_click":
            for count in 1...(gesture == "double_click" ? 2 : 1) {
                let fields: BrowserJSON = ["button": gesture == "right_click" ? "right" : "left", "clickCount": count]
                try send("mousePressed", fields)
                try send("mouseReleased", fields)
            }
        default: throw ToolError("Specify a supported pointer gesture.")
        }
    }

    func setFiles(_ args: BrowserJSON) throws -> BrowserJSON {
        guard let files = args["files"] as? [String], !files.isEmpty else { throw ToolError("Choose at least one file.") }
        for path in files {
            let url = URL(fileURLWithPath: path)
            guard path.hasPrefix("/"), url.resolvingSymlinksInPath().path == url.standardizedFileURL.path,
                  let info = try? url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey]),
                  info.isSymbolicLink == false, info.isRegularFile == true
            else { throw ToolError("Every file must be a canonical path to a regular file.") }
        }
        var input = args
        input["multiple"] = files.count > 1
        let node = try element(input, """
            if (!(e instanceof HTMLInputElement) || e.type !== 'file' || e.disabled || (a.multiple && !e.multiple))
                throw Error('Choose an enabled file input accepting these files')
            return e
            """, object: true)
        guard let object = node["objectId"] as? String else { throw ToolError("No live file input.") }
        defer { _ = try? command("Runtime.releaseObject", ["objectId": object]) }
        try command("DOM.setFileInputFiles", ["objectId": object, "files": files])
        return ["file_count": files.count]
    }

    func download(_ args: BrowserJSON) throws -> BrowserJSON {
        guard browser.owned, let path = args["destination_root"] as? String, path.hasPrefix("/"),
              !frame.isEmpty, args["ref"] != nil else {
            throw ToolError("A download requires an isolated tab, a fresh ref and an approved directory.")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        guard directory.resolvingSymlinksInPath().path == directory.standardizedFileURL.path,
              try directory.resourceValues(forKeys: [.isDirectoryKey]).isDirectory == true
        else { throw ToolError("Choose a canonical download directory.") }
        let manager = FileManager.default
        let staging = manager.temporaryDirectory.appendingPathComponent("hull-download-" + UUID().uuidString)
        try manager.createDirectory(at: staging, withIntermediateDirectories: false, attributes: [.posixPermissions:0o700])
        defer { try? manager.removeItem(at: staging) }
        try browser.command("Browser.setDownloadBehavior", ["behavior":"allowAndName", "downloadPath":staging.path, "eventsEnabled":true])
        browser.trackDownload(frame: frame)
        defer {
            browser.trackDownload(frame: nil)
            _ = try? browser.command("Browser.setDownloadBehavior", ["behavior":"default", "eventsEnabled":false])
        }
        try pointer(args, gesture: "click")
        if let dialog = browser.dialog(session) { return ["dialog": dialog] }
        let timeout = args["timeout_ms"] as? Double ?? 30000
        let result = try browser.waitForDownload(until: Date().addingTimeInterval(timeout/1000))
        guard let guid = result["guid"] as? String, UUID(uuidString: guid) != nil,
              let name = result["suggestedFilename"] as? String, !name.isEmpty,
              ![".", ".."].contains(name), !name.contains("/"), !name.contains(":") else {
            throw ToolError("The browser provided an invalid download name.")
        }
        let source = staging.appendingPathComponent(guid)
        let info = try source.resourceValues(forKeys: [.isRegularFileKey,.isSymbolicLinkKey,.fileSizeKey])
        guard info.isRegularFile == true, info.isSymbolicLink == false else { throw ToolError("Expected a regular file.") }
        do { try manager.moveItem(at: source, to: directory.appendingPathComponent(name)) }
        catch { throw ToolError("Could not save the download. Check directory permissions and existing files.") }
        return ["filename": name, "bytes": info.fileSize ?? 0]
    }
}
