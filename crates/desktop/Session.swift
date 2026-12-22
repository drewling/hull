import Foundation
import JavaScriptCore

final class Sessions {
    private var desktops: [String: Desktop] = [:]
    private var ended = Set<String>()
    private let actions: Set<String> = ["click", "double_click", "right_click", "set_value", "type_text", "press_key", "hotkey", "scroll", "drag", "move_cursor"]

    func call(_ name: String, _ args: [String: Any]) throws -> [String: Any] {
        let session = args["session"] as? String ?? "default"
        if name == "start_session" {
            ended.remove(session)
            let desktop = getDesktop(session)
            for (key, tool) in [("cursor_motion", "set_agent_cursor_motion"), ("cursor_theme", "set_agent_cursor_theme"), ("cursor_badge", "set_agent_cursor_badge")] {
                if let options = args[key] as? [String: Any] { _ = try desktop.call(tool, options) }
            }
            return ["session": session, "status": "active"]
        }
        if name == "list_sessions" { return ["sessions": desktops.keys.sorted().map { ["session": $0, "status": "active"] }] }
        if name == "end_session" {
            if let desktop = desktops.removeValue(forKey: session) { _ = try desktop.call("set_agent_cursor_enabled", ["enabled": false]) }
            ended.insert(session)
            return ["session": session, "status": "ended"]
        }
        if name == "get_session" { return ["session": session, "status": desktops[session] == nil ? "ended" : "active"] }
        if ended.contains(session) { throw ToolError("Session ended; call start_session to revive it") }
        let desktop = getDesktop(session)
        if name == "run_steps" { return try runSteps(desktop, args) }
        if name == "run_script" { throw ToolError("Script execution is not available") }
        if ["start_recording", "stop_recording", "get_recording_state", "replay_trajectory"].contains(name) { throw ToolError("Recording and replay are not available") }
        return try desktop.call(name, args)
    }

    private func getDesktop(_ session: String) -> Desktop {
        if let desktop = desktops[session] { return desktop }
        let desktop = Desktop(session)
        desktops[session] = desktop
        return desktop
    }

    private func resolveTarget(_ desktop: Desktop, _ input: inout [String: Any]) throws {
        if input["pid"] == nil || input["window_id"] == nil {
            let listing = try desktop.call("list_windows", [:])
            guard let windows = listing["windows"] as? [[String: Any]] else { throw ToolError("Window list unavailable") }
            let matches = windows.filter { window in
                if let pid = input["pid"] as? Int, window["pid"] as? Int != pid { return false }
                if let id = input["window_id"] as? Int, window["window_id"] as? Int != id { return false }
                if let app = input["app"] as? String, !(window["app"] as? String ?? "").localizedCaseInsensitiveContains(app) { return false }
                if let title = input["window"] as? String, !(window["title"] as? String ?? "").localizedCaseInsensitiveContains(title) { return false }
                return true
            }
            guard matches.count == 1, let window = matches.first else { throw ToolError("Window target must match exactly one window") }
            input["pid"] = window["pid"]; input["window_id"] = window["window_id"]
        }
        if input["role"] != nil || input["name"] != nil {
            let state = try desktop.call("get_window_state", ["pid": input["pid"]!, "window_id": input["window_id"]!, "include_screenshot": false])
            guard let tree = state["tree"] as? [[String: Any]] else { throw ToolError("Window accessibility tree unavailable") }
            let role = input["role"] as? String
            let name = input["name"] as? String
            let matches = tree.filter { element in
                if let role, (element["role"] as? String ?? "").caseInsensitiveCompare(role) != .orderedSame { return false }
                if let name, !(element["title"] as? String ?? "").localizedCaseInsensitiveContains(name) { return false }
                return element["element_token"] != nil
            }
            let exact = matches.filter { name != nil && ($0["title"] as? String ?? "").caseInsensitiveCompare(name!) == .orderedSame }
            let candidates = exact.isEmpty ? matches : exact
            let nth = input["nth"] as? Int ?? 0
            guard nth >= 0, nth < candidates.count, let token = candidates[nth]["element_token"] else { throw ToolError("Element target not found") }
            input["element_token"] = token
        }
        for key in ["app", "window", "role", "name", "nth"] { input.removeValue(forKey: key) }
    }

    private func runSteps(_ desktop: Desktop, _ args: [String: Any]) throws -> [String: Any] {
        guard let steps = args["steps"] as? [[String: Any]], !steps.isEmpty, steps.count <= 64 else { throw ToolError("steps must contain 1 to 64 actions") }
        let delay = args["delay_ms"] as? Int ?? 0
        guard (0...2000).contains(delay) else { throw ToolError("delay_ms must be between 0 and 2000") }
        var results: [[String: Any]] = []
        var last: [String: Any] = [:]
        for (index, step) in steps.enumerated() {
            do {
                guard step["wait_for"] == nil, step["expect"] == nil else { throw ToolError("wait_for and expect are not available") }
                var tool = step["tool"] as? String
                var input = step["args"] as? [String: Any] ?? [:]
                if tool == nil, let key = step.keys.first(where: { actions.contains($0) }) { tool = key; input = step[key] as? [String: Any] ?? [:] }
                guard let tool, actions.contains(tool) else { throw ToolError("Unknown batch action") }
                if step["args"] == nil && step[tool] == nil { input = step.filter { $0.key != "tool" } }
                for key in ["pid", "window_id", "app", "window", "delivery_mode", "session"] where input[key] == nil { input[key] = args[key] }
                try resolveTarget(desktop, &input)
                last = input
                let result = try desktop.call(tool, input)
                results.append(["tool": tool, "status": "ok", "result": result])
            } catch {
                results.append(["status": "error", "error": error.localizedDescription])
                break
            }
            if index + 1 < steps.count && delay > 0 { Thread.sleep(forTimeInterval: Double(delay) / 1000) }
        }
        var output: [String: Any] = ["steps": results]
        if var observe = args["observe"] as? [String: Any] {
            for key in ["pid", "window_id"] where observe[key] == nil { observe[key] = last[key] ?? args[key] }
            if observe["include_screenshot"] == nil { observe["include_screenshot"] = false }
            if observe["max_elements"] == nil { observe["max_elements"] = 250 }
            var observation = try desktop.call("get_window_state", observe)
            if let image = observation.removeValue(forKey: "image") { output["image"] = image }
            output["observation"] = observation
        }
        return output
    }
}
