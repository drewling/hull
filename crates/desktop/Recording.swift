import AppKit
import ScreenCaptureKit

final class Recording {
    private let evidenceDesktop = Desktop("recording")
    private let actions: Set<String> = ["click", "double_click", "right_click", "set_value", "type_text", "press_key", "hotkey", "scroll", "drag", "move_cursor"]
    private var directory: URL?
    private var secrets: [String] = []
    private var includeTree = true
    private var next = 1
    private var stream: SCStream?
    private var videoPath: String?
    private var videoDelegate: VideoDelegate?

    private func wait<T>(_ operation: @escaping () async throws -> T) throws -> T {
        let lock = NSLock()
        var result: Result<T, Error>?
        Task.detached {
            let value: Result<T, Error>
            do { value = .success(try await operation()) } catch { value = .failure(error) }
            lock.withLock { result = value }
        }
        while true {
            if let value = lock.withLock({ result }) { return try value.get() }
            RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.01))
        }
    }

    func call(_ name: String, _ args: [String: Any], desktop: Desktop) throws -> [String: Any] {
        switch name {
        case "start_recording":
            guard directory == nil else { throw ToolError("Recording already active") }
            guard let path = args["output_dir"] as? String, !path.isEmpty else { throw ToolError("output_dir is required") }
            let expanded = (path as NSString).expandingTildeInPath
            guard expanded.hasPrefix("/") else { throw ToolError("output_dir must be absolute") }
            let url = URL(fileURLWithPath: expanded, isDirectory: true)
            let values = args["redact_values"] as? [String] ?? []
            guard !values.contains("") else { throw ToolError("redact_values cannot contain empty strings") }
            if FileManager.default.fileExists(atPath: url.appendingPathComponent("session.json").path) || FileManager.default.fileExists(atPath: url.appendingPathComponent("recording.mp4").path) { throw ToolError("Recording already exists in output_dir") }
            if FileManager.default.fileExists(atPath: url.path), try FileManager.default.contentsOfDirectory(atPath: url.path).contains(where: { $0.hasPrefix("turn-") }) { throw ToolError("Recording already exists in output_dir") }
            try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
            if args["record_video"] as? Bool == true {
                let content = try wait { try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true) }
                guard let display = content.displays.first(where: { $0.displayID == CGMainDisplayID() }) else { throw ToolError("Primary display unavailable") }
                let config = SCStreamConfiguration()
                config.width = CGDisplayPixelsWide(display.displayID); config.height = CGDisplayPixelsHigh(display.displayID)
                config.minimumFrameInterval = CMTime(value: 1, timescale: 30); config.showsCursor = true
                let video = url.appendingPathComponent("recording.mp4")
                let options = SCRecordingOutputConfiguration(); options.outputURL = video
                let delegate = VideoDelegate()
                let recorder = SCRecordingOutput(configuration: options, delegate: delegate)
                let capture = SCStream(filter: SCContentFilter(display: display, excludingWindows: []), configuration: config, delegate: nil)
                try capture.addRecordingOutput(recorder)
                try wait { try await capture.startCapture() }
                stream = capture; videoPath = video.path; videoDelegate = delegate
            }
            directory = url; secrets = values; includeTree = args["include_accessibility_tree"] as? Bool ?? true; next = 1
            let time = Int(Date().timeIntervalSince1970 * 1000)
            do {
                try write(["schema_version": 1, "started_at_unix_ms": time, "started_at_monotonic_ms": time, "video": videoPath != nil], to: url.appendingPathComponent("session.json"))
            } catch {
                if let capture = stream { try? wait { try await capture.stopCapture() } }
                stream = nil; directory = nil; secrets = []; videoPath = nil; videoDelegate = nil
                throw error
            }
            return ["enabled": true, "output_dir": url.path, "next_turn": next]
        case "stop_recording":
            let capture = stream; stream = nil
            directory = nil; secrets = []
            if let capture { try wait { try await capture.stopCapture() } }
            if let failure = videoDelegate?.failure { videoDelegate = nil; throw ToolError("Video recording failed: \(failure)") }
            videoDelegate = nil
            var result: [String: Any] = ["enabled": false]
            if let path = videoPath { result["last_video_path"] = path }; videoPath = nil
            return result
        case "get_recording_state":
            var result: [String: Any] = ["enabled": directory != nil, "next_turn": next]
            if let directory { result["output_dir"] = directory.path }
            if let failure = videoDelegate?.failure { result["last_error"] = failure }
            return result
        case "replay_trajectory":
            guard let path = args["dir"] as? String else { throw ToolError("dir is required") }
            let url = URL(fileURLWithPath: (path as NSString).expandingTildeInPath)
            let turns = try FileManager.default.contentsOfDirectory(at: url, includingPropertiesForKeys: nil).filter { $0.lastPathComponent.hasPrefix("turn-") }.sorted { $0.lastPathComponent < $1.lastPathComponent }
            var results: [[String: Any]] = []
            for (index, turn) in turns.enumerated() {
                let data = try Data(contentsOf: turn.appendingPathComponent("action.json"))
                guard let entry = try JSONSerialization.jsonObject(with: data) as? [String: Any], let tool = entry["tool"] as? String, var input = entry["arguments"] as? [String: Any], actions.contains(tool) else { throw ToolError("Invalid recorded action") }
                if entry["redacted"] as? Bool == true { results.append(["status": "skipped", "reason": "redacted"]); continue }
                do {
                    if input["element_token"] != nil {
                        guard let selector = entry["selector"] as? [String: String], let role = selector["role"], let title = selector["title"], let pid = input["pid"], let window = input["window_id"] else { throw ToolError("Stale recorded element: selector unavailable") }
                        let state = try desktop.call("get_window_state", ["pid": pid, "window_id": window, "include_screenshot": false])
                        guard let rows = state["tree"] as? [[String: Any]] else { throw ToolError("Stale recorded element: tree unavailable") }
                        let matches = rows.filter { ($0["role"] as? String) == role && ($0["title"] as? String ?? "") == title }
                        guard matches.count == 1, let token = matches[0]["element_token"] as? String else { throw ToolError("Stale recorded element: selector is not unique") }
                        input["element_token"] = token; input.removeValue(forKey: "ui_tree_revision")
                    }
                    if input["capture_id"] != nil { throw ToolError("Stale recorded capture_id; capture again before acting") }
                    results.append(["status": "ok", "result": try action(tool, input, desktop: desktop)])
                }
                catch { results.append(["status": "error", "error": error.localizedDescription]); if args["stop_on_error"] as? Bool ?? true { break } }
                if index + 1 < turns.count { Thread.sleep(forTimeInterval: Double(args["delay_ms"] as? Int ?? 500) / 1000) }
            }
            return ["steps": results]
        default: throw ToolError("Unknown recording operation")
        }
    }

    private func write(_ object: Any, to url: URL) throws {
        func redact(_ value: Any) -> Any {
            if var text = value as? String {
                for secret in secrets { text = text.replacingOccurrences(of: secret, with: "[redacted]") }
                return text
            }
            if let array = value as? [Any] { return array.map(redact) }
            if let dict = value as? [String: Any] {
                var output: [String: Any] = [:]
                for (key, value) in dict { output[redact(key) as! String] = redact(value) }
                return output
            }
            return value
        }
        let data = try JSONSerialization.data(withJSONObject: redact(object), options: [.prettyPrinted, .sortedKeys, .fragmentsAllowed])
        try data.write(to: url, options: .atomic)
    }

    func action(_ name: String, _ args: [String: Any], desktop: Desktop) throws -> [String: Any] {
        guard actions.contains(name), let directory else { return try desktop.call(name, args) }
        var selector: [String: String]?
        if let token = args["element_token"] as? String, let target = try? desktop.target(args), let row = desktop.snapshots[target.id]?.rows.first(where: { $0["element_token"] as? String == token }), let role = row["role"] as? String { selector = ["role": role, "title": row["title"] as? String ?? ""] }
        let turn = directory.appendingPathComponent(String(format: "turn-%05d", next)); next += 1
        try FileManager.default.createDirectory(at: turn, withIntermediateDirectories: false)
        func snapshot(_ phase: String) throws {
            var input = args; input["include_screenshot"] = true; input["include_accessibility_tree"] = includeTree
            let state = try evidenceDesktop.call("get_window_state", input)
            var json = state
            if let image = json.removeValue(forKey: "image") as? Data { try image.write(to: turn.appendingPathComponent("\(phase).png")); if phase == "after" { try image.write(to: turn.appendingPathComponent("screenshot.png")) } }
            try write(json, to: turn.appendingPathComponent("\(phase)_state.json"))
            if phase == "after" { try write(json, to: turn.appendingPathComponent("app_state.json")) }
        }
        var evidence: [String: Any] = [:]
        do { try snapshot("before"); evidence["before"] = "ok" } catch { evidence["before"] = error.localizedDescription }
        let result: Result<[String: Any], Error>
        do { result = .success(try desktop.call(name, args)) } catch { result = .failure(error) }
        do { try snapshot("after"); evidence["after"] = "ok" } catch { evidence["after"] = error.localizedDescription }
        func containsSecret(_ value: Any) -> Bool {
            if let text = value as? String { return secrets.contains(where: { text.contains($0) }) }
            if let array = value as? [Any] { return array.contains(where: containsSecret) }
            if let dict = value as? [String: Any] { return dict.keys.contains(where: containsSecret) || dict.values.contains(where: containsSecret) }
            return false
        }
        var entry: [String: Any] = ["tool": name, "arguments": args, "timestamp": ISO8601DateFormatter().string(from: Date()), "redacted": containsSecret(args)]
        if let selector { entry["selector"] = selector }
        switch result { case .success(let value): entry["result"] = value; entry["is_error"] = false
        case .failure(let error): entry["result"] = error.localizedDescription; entry["is_error"] = true }
        if let resultValue = entry["result"], containsSecret(resultValue) { entry["redacted"] = true }
        do {
            try write(entry, to: turn.appendingPathComponent("action.json")); try write(evidence, to: turn.appendingPathComponent("evidence.json"))
        } catch { throw ToolError("Action was dispatched, but recording failed: \(error.localizedDescription)") }
        return try result.get()
    }
}

private final class VideoDelegate: NSObject, SCRecordingOutputDelegate {
    private let lock = NSLock()
    private var storedFailure: String?
    var failure: String? { lock.withLock { storedFailure } }
    func recordingOutput(_ recordingOutput: SCRecordingOutput, didFailWithError error: Error) { lock.withLock { storedFailure = error.localizedDescription } }
}
