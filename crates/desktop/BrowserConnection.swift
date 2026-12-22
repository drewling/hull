import AppKit

typealias BrowserJSON = [String: Any]

// Commands are serialized by the MCP loop. Keep reading events while a command is
// outstanding because Chrome can hold its reply until a page dialog is dismissed.
final class BrowserConnection {
    let owned: Bool
    private var input: FileHandle?
    private var socket: URLSessionWebSocketTask?
    private let condition = NSCondition()
    private var closed = false
    private var nextID = 0
    private var reply: BrowserJSON?
    private var dialogs: [String: BrowserJSON] = [:]
    private var downloadFrame: String?
    private var download: BrowserJSON = [:]

    init(executable: URL, profile: URL, transient: Bool, foreground: Bool) throws {
        owned = true
        let browser = Process()
        let commands = Pipe(), events = Pipe()
        // Chrome reads and writes NUL-delimited CDP on descriptors 3 and 4. The
        // supervising shell removes only our temporary profile, even on Hull exit.
        browser.executableURL = URL(fileURLWithPath: "/bin/sh")
        browser.arguments = ["-c", """
            profile=$1
            transient=$2
            shift 2
            "$@" 3<&0 4>&1 </dev/null >/dev/null
            if [ "$transient" = yes ]; then /bin/rm -rf -- "$profile"; fi
            """, "hull-browser", profile.path, transient ? "yes" : "no", executable.path,
            "--user-data-dir=\(profile.path)", "--remote-debugging-pipe",
            "--no-first-run", "--no-default-browser-check", "--disable-background-networking"]
            + (foreground ? [] : ["--headless=new"]) + ["about:blank"]
        browser.standardInput = commands
        browser.standardOutput = events
        browser.standardError = FileHandle.nullDevice
        try browser.run()
        input = commands.fileHandleForWriting
        let reader = events.fileHandleForReading
        DispatchQueue.global().async { [weak self] in
            var buffer = Data()
            while true {
                let chunk = reader.availableData
                if chunk.isEmpty { break }
                buffer.append(chunk)
                while let end = buffer.firstIndex(of: 0) {
                    self?.receive(buffer[..<end])
                    buffer.removeSubrange(...end)
                }
            }
            self?.disconnect()
        }
    }

    init(endpoint: URL) {
        owned = false
        let config = URLSessionConfiguration.ephemeral
        config.httpCookieStorage = nil
        config.urlCredentialStorage = nil
        let task = URLSession(configuration: config).webSocketTask(with: endpoint)
        socket = task
        task.resume()
        readSocket()
    }

    deinit {
        try? input?.close()
        socket?.cancel(with: .goingAway, reason: nil)
    }

    private func readSocket() {
        socket?.receive { [weak self] message in
            switch message {
            case .success(.data(let data)): self?.receive(data)
            case .success(.string(let text)): self?.receive(Data(text.utf8))
            default: self?.disconnect(); return
            }
            self?.readSocket()
        }
    }

    private func disconnect() {
        condition.lock()
        closed = true
        condition.broadcast()
        condition.unlock()
    }

    private func receive(_ data: Data) {
        guard let event = try? JSONSerialization.jsonObject(with: data) as? BrowserJSON else {
            disconnect()
            return
        }
        condition.lock()
        defer { condition.broadcast(); condition.unlock() }
        let params = event["params"] as? BrowserJSON ?? [:]
        let session = event["sessionId"] as? String ?? ""
        if let id = event["id"] as? Int, id == nextID {
            reply = event
        } else {
            switch event["method"] as? String {
            case "Page.javascriptDialogOpening":
                dialogs[session] = ["present": true, "dialog_id": UUID().uuidString,
                                    "kind": params["type"] ?? "", "message": params["message"] ?? ""]
            case "Page.javascriptDialogClosed":
                dialogs.removeValue(forKey: session)
            case "Browser.downloadWillBegin":
                if let frame = downloadFrame, params["frameId"] as? String == frame, download.isEmpty {
                    download = params
                }
            case "Browser.downloadProgress":
                if let guid = download["guid"] as? String, guid == params["guid"] as? String {
                    download["state"] = params["state"]
                }
            default: break
            }
        }
    }

    func dialog(_ session: String) -> BrowserJSON? {
        condition.lock()
        defer { condition.unlock() }
        return dialogs[session]
    }

    func trackDownload(frame: String?) {
        condition.lock()
        downloadFrame = frame
        download = [:]
        condition.unlock()
    }

    func waitForDownload(until deadline: Date) throws -> BrowserJSON {
        condition.lock()
        defer { condition.unlock() }
        while !closed {
            switch download["state"] as? String {
            case "completed": return download
            case "canceled": throw ToolError("Chrome cancelled the download.")
            default:
                if !condition.wait(until: deadline) {
                    throw ToolError("The download did not finish before the deadline. Check the page before retrying.")
                }
            }
        }
        throw ToolError("Chrome disconnected during the download.")
    }

    @discardableResult
    func command(_ method: String, _ params: BrowserJSON = [:], session: String? = nil) throws -> BrowserJSON {
        condition.lock()
        nextID += 1
        reply = nil
        var request: BrowserJSON = ["id": nextID, "method": method, "params": params]
        condition.unlock()
        if let session { request["sessionId"] = session }
        var data = try JSONSerialization.data(withJSONObject: request)
        if let input {
            data.append(0)
            try input.write(contentsOf: data)
        } else if let socket {
            socket.send(.string(String(decoding: data, as: UTF8.self))) { [weak self] error in
                if error != nil { self?.disconnect() }
            }
        }
        let deadline = Date(timeIntervalSinceNow: 30)
        condition.lock()
        defer { condition.unlock() }
        while reply == nil && !closed {
            if let session, method != "Page.handleJavaScriptDialog", let dialog = dialogs[session] {
                return ["dialog": dialog]
            }
            if !condition.wait(until: deadline), reply == nil {
                throw ToolError("The browser did not answer \(method) within 30 s. It may still have acted; read the page before retrying.")
            }
        }
        guard let reply else { throw ToolError("The browser connection closed. Check the actual page before continuing.") }
        if let error = reply["error"] as? BrowserJSON {
            throw ToolError("\(method) failed. \(error["message"] as? String ?? "Check the tab and read it again.")")
        }
        return reply["result"] as? BrowserJSON ?? [:]
    }
}
