import Foundation
import JavaScriptCore

@_silgen_name("JSContextGroupSetExecutionTimeLimit")
private func setExecutionLimit(
  _ group: JSContextGroupRef, _ seconds: Double,
  _ callback: (@convention(c) (JSContextRef?, UnsafeMutableRawPointer?) -> Bool)?,
  _ context: UnsafeMutableRawPointer?)
@_silgen_name("JSContextGroupClearExecutionTimeLimit")
private func clearExecutionLimit(_ group: JSContextGroupRef)

final class Sessions {
  private var desktops: [String: Desktop] = [:]
  private var ended = Set<String>()
  private var recordings: [String: Recording] = [:]
  private var runRecorder: String?
  private let actions: Set<String> = [
    "click", "double_click", "right_click", "set_value", "type_text", "press_key", "hotkey",
    "scroll", "drag", "move_cursor",
  ]

  func call(_ name: String, _ args: [String: Any]) throws -> [String: Any] {
    let session = args["session"] as? String ?? "default"
    if name == "start_session" {
      ended.remove(session)
      let desktop = getDesktop(session)
      for (key, tool) in [
        ("cursor_motion", "set_agent_cursor_motion"), ("cursor_theme", "set_agent_cursor_theme"),
        ("cursor_badge", "set_agent_cursor_badge"),
      ] {
        if let options = args[key] as? [String: Any] { _ = try desktop.call(tool, options) }
      }
      return ["session": session, "status": "active"]
    }
    if name == "list_sessions" {
      return ["sessions": desktops.keys.sorted().map { ["session": $0, "status": "active"] }]
    }
    if name == "end_session" {
      defer {
        desktops.removeValue(forKey: session)
        recordings.removeValue(forKey: session)
        if runRecorder == session { runRecorder = nil }
        ended.insert(session)
      }
      if let desktop = desktops[session], let recording = recordings[session] {
        _ = try recording.call("stop_recording", [:], desktop: desktop)
      }
      return ["session": session, "status": "ended"]
    }
    if name == "get_session" {
      return ["session": session, "status": desktops[session] == nil ? "ended" : "active"]
    }
    if ended.contains(session) { throw ToolError("Session ended; call start_session to revive it") }
    let desktop = getDesktop(session)
    let recording = recordings[runRecorder ?? session] ?? Recording()
    if name == "start_recording" {
      let scope = args["scope"] as? String ?? "session"
      guard ["run", "session"].contains(scope) else { throw ToolError("Use session or run scope") }
      guard runRecorder == nil, scope != "run" || recordings.isEmpty else {
        throw ToolError("Stop overlapping recordings before starting a run recording")
      }
      let result = try recording.call(name, args, desktop: desktop)
      recordings[session] = recording
      if scope == "run" { runRecorder = session }
      return result
    }
    if name == "stop_recording" {
      if let runRecorder, runRecorder != session {
        throw ToolError("Stop the run recording from the session that started it")
      }
      runRecorder = nil
      recordings.removeValue(forKey: session)
    }
    if name == "run_steps" { return try runSteps(desktop, recording, args) }
    if name == "run_script" { return try runScript(desktop, recording, args) }
    if ["stop_recording", "get_recording_state", "replay_trajectory"].contains(
      name)
    {
      return try recording.call(name, args, desktop: desktop)
    }
    return try recording.action(name, args, desktop: desktop)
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
      guard let windows = listing["windows"] as? [[String: Any]] else {
        throw ToolError("Window list unavailable")
      }
      let matches = windows.filter { window in
        if let pid = input["pid"] as? Int, window["pid"] as? Int != pid { return false }
        if let id = input["window_id"] as? Int, window["window_id"] as? Int != id { return false }
        if let app = input["app"] as? String,
          !(window["app"] as? String ?? "").localizedCaseInsensitiveContains(app)
        {
          return false
        }
        if let title = input["window"] as? String,
          !(window["title"] as? String ?? "").localizedCaseInsensitiveContains(title)
        {
          return false
        }
        return true
      }
      guard matches.count == 1, let window = matches.first else {
        throw ToolError("Window target must match exactly one window")
      }
      input["pid"] = window["pid"]
      input["window_id"] = window["window_id"]
    }
    if input["role"] != nil || input["name"] != nil {
      let state = try desktop.call(
        "get_window_state",
        ["pid": input["pid"]!, "window_id": input["window_id"]!, "include_screenshot": false])
      guard let tree = state["tree"] as? [[String: Any]] else {
        throw ToolError("Window accessibility tree unavailable")
      }
      let role = input["role"] as? String
      let name = input["name"] as? String
      let matches = tree.filter { element in
        if let role,
          (element["role"] as? String ?? "").lowercased().replacingOccurrences(of: "ax", with: "")
            != role.lowercased().replacingOccurrences(of: "ax", with: "")
        {
          return false
        }
        if let name, !(element["title"] as? String ?? "").localizedCaseInsensitiveContains(name) {
          return false
        }
        return element["element_token"] != nil
      }
      let exact = matches.filter {
        name != nil && ($0["title"] as? String ?? "").caseInsensitiveCompare(name!) == .orderedSame
      }
      let candidates = exact.isEmpty ? matches : exact
      guard candidates.count <= 1 || input["nth"] != nil else {
        throw ToolError("Several elements match. Use an element_token or nth.")
      }
      let nth = input["nth"] as? Int ?? 0
      guard nth >= 0, nth < candidates.count, let token = candidates[nth]["element_token"] else {
        throw ToolError("Element target not found")
      }
      input["element_token"] = token
    }
    for key in ["app", "window", "role", "name", "nth"] { input.removeValue(forKey: key) }
  }

  private func check(
    _ desktop: Desktop, _ predicate: [String: Any], defaults: [String: Any], timeout: Int
  ) throws {
    let supported: Set<String> = [
      "role", "name", "text", "gone", "value", "value_contains", "enabled", "selected", "app",
      "window", "timeout_ms", "pid", "window_id",
    ]
    if let unsupported = predicate.keys.first(where: { !supported.contains($0) }) {
      throw ToolError("Unsupported predicate: \(unsupported)")
    }
    guard !predicate.isEmpty else { throw ToolError("Empty condition") }
    var base = defaults
    for (key, value) in predicate { base[key] = value }
    let end = Date().addingTimeInterval(Double(predicate["timeout_ms"] as? Int ?? timeout) / 1000)
    while true {
      var target = base
      do {
        try resolveTarget(desktop, &target)
        if predicate["gone"] as? Bool == true { throw ToolError("Element is still present") }
        if predicate["text"] != nil || predicate["value"] != nil
          || predicate["value_contains"] != nil || predicate["enabled"] != nil
          || predicate["selected"] != nil
        {
          let state = try desktop.call(
            "get_window_state",
            ["pid": target["pid"]!, "window_id": target["window_id"]!, "include_screenshot": false])
          guard let tree = state["tree"] as? [[String: Any]],
            let element = tree.first(where: { element in
              if let role = predicate["role"] as? String,
                (element["role"] as? String ?? "").lowercased().replacingOccurrences(
                  of: "ax", with: "") != role.lowercased().replacingOccurrences(of: "ax", with: "")
              {
                return false
              }
              if let name = predicate["name"] as? String,
                !(element["title"] as? String ?? "").localizedCaseInsensitiveContains(name)
              {
                return false
              }
              if let text = predicate["text"] as? String,
                !String(describing: element["value"] ?? "").contains(text)
                  && !(element["title"] as? String ?? "").contains(text)
              {
                return false
              }
              return true
            })
          else { throw ToolError("Element target not found") }
          let value = String(describing: element["value"] ?? "")
          if let expected = predicate["value"] as? String, value != expected {
            throw ToolError("Value does not match")
          }
          if let expected = predicate["value_contains"] as? String, !value.contains(expected) {
            throw ToolError("Value does not contain expected text")
          }
          if let expected = predicate["text"] as? String,
            !value.contains(expected) && !(element["title"] as? String ?? "").contains(expected)
          {
            throw ToolError("Text does not match")
          }
          if let expected = predicate["enabled"] as? Bool, element["enabled"] as? Bool != expected {
            throw ToolError("Enabled state does not match")
          }
          if let expected = predicate["selected"] as? Bool, element["selected"] as? Bool != expected
          {
            throw ToolError("Selected state does not match")
          }
        }
        return
      } catch {
        if predicate["gone"] as? Bool == true
          && error.localizedDescription == "Element target not found"
        {
          return
        }
        if Date().timeIntervalSince1970 >= end.timeIntervalSince1970 { throw error }
      }
      Thread.sleep(forTimeInterval: 0.1)
    }
  }

  private func runScript(_ desktop: Desktop, _ recording: Recording, _ args: [String: Any]) throws
    -> [String: Any]
  {
    guard let script = args["script"] as? String, !script.isEmpty else {
      throw ToolError("script is required")
    }
    guard let context = JSContext(), let group = JSContextGetGroup(context.jsGlobalContextRef)
    else { throw ToolError("JavaScript context unavailable") }
    let timeout = args["timeout_ms"] as? Int ?? 30000
    guard timeout > 0 else { throw ToolError("timeout_ms must be positive") }
    setExecutionLimit(group, Double(timeout) / 1000, { _, _ in true }, nil)
    defer { clearExecutionLimit(group) }
    var remaining = args["max_calls"] as? Int
    if let remaining, remaining < 1 { throw ToolError("max_calls must be positive") }
    let end = ProcessInfo.processInfo.systemUptime + Double(timeout) / 1000
    var failure: String?
    context.exceptionHandler = { _, exception in
      failure = exception?.toString() ?? "JavaScript error"
    }
    let bridge: @convention(block) (String, JSValue) -> JSValue = { name, value in
      do {
        var input = value.toDictionary() as? [String: Any] ?? [:]
        let secondsLeft = end - ProcessInfo.processInfo.systemUptime
        guard secondsLeft > 0 else { throw ToolError("Script timed out") }
        if let count = remaining {
          guard count > 0 else { throw ToolError("Script reached max_calls") }
          remaining = count - 1
        }
        if name == "bind_window" {
          guard input["pid"] is Int || !(input["app"] as? String ?? "").isEmpty else {
            throw ToolError("Specify an app or pid")
          }
          try self.resolveTarget(desktop, &input)
          return JSValue(object: input, in: context)
        }
        if name == "sleep" {
          guard let ms = input["ms"] as? Double, ms >= 0, ms / 1000 < secondsLeft else {
            throw ToolError("Invalid sleep or script timeout exceeded")
          }
          RunLoop.current.run(until: Date(timeIntervalSinceNow: ms / 1000))
          return JSValue(undefinedIn: context)
        }
        if name == "wait_for" {
          guard var predicate = input.removeValue(forKey: "predicate") as? Fields else {
            throw ToolError("Specify a predicate")
          }
          predicate["timeout_ms"] = min(
            predicate["timeout_ms"] as? Int ?? 5000, Int(secondsLeft * 1000))
          try self.check(desktop, predicate, defaults: input, timeout: 5000)
          return JSValue(bool: true, in: context)
        }
        if (self.actions.contains(name)
          || ["get_window_state", "verify_state", "zoom"].contains(name))
          && (input["app"] != nil || input["window"] != nil || input["role"] != nil
            || input["name"] != nil)
        {
          try self.resolveTarget(desktop, &input)
        }
        var result = try recording.action(name, input, desktop: desktop)
        if let image = result.removeValue(forKey: "image") as? Data {
          result["image"] = image.base64EncodedString()
        }
        guard JSONSerialization.isValidJSONObject(result) else {
          throw ToolError("Tool result cannot be returned to JavaScript")
        }
        return JSValue(object: result, in: context)
      } catch {
        context.exception = JSValue(newErrorFromMessage: error.localizedDescription, in: context)
        return JSValue(undefinedIn: context)
      }
    }
    defer { context.setObject(nil, forKeyedSubscript: "__call" as NSString) }
    context.setObject(bridge, forKeyedSubscript: "__call" as NSString)
    context.evaluateScript(
      """
      const desktop = Object.freeze({
        call: (name, args = {}) => __call(name, args),
        listApps: () => __call("list_apps", {}),
        listWindows: (args = {}) => __call("list_windows", args),
        sleep: ms => __call("sleep", {ms}),
        launch: name => desktop.getApp(__call("launch_app", {name})),
        getApp(target) {
          const base = __call("bind_window", typeof target === "string" ? {app: target}
            : {pid: target.pid, ...((target.windowId ?? target.window_id) == null ? {}
              : {window_id: target.windowId ?? target.window_id})});
          const call = (name, args) => __call(name, {...args, ...base});
          const point = t => Array.isArray(t) ? {x:t[0], y:t[1]}
            : typeof t === "string" ? {element_token:t} : t;
          const getState = opts => call("get_window_state", {include_screenshot:false, ...opts});
          const waitFor = predicate => call("wait_for", {predicate});
          return {
            getState, waitFor,
            query({role, name, text} = {}) {
              const lower = v => String(v ?? "").toLowerCase();
              const normalize = v => lower(v).replace(/^ax/, "");
              return getState().tree.filter(row =>
                (!role || normalize(row.role) === normalize(role)) &&
                (!name || lower(row.title).includes(lower(name))) &&
                (!text || [row.title, row.value].some(v => lower(v).includes(lower(text)))));
            },
            verify: tests => [].concat(tests).every(waitFor),
            click: t => call("click", point(t)),
            doubleClick: t => call("double_click", point(t)),
            rightClick: t => call("right_click", point(t)),
            typeText: (text, t) => call("type_text", {...point(t), text}),
            pressKey: (key, t) => call("press_key", {...point(t), key}),
            hotkey: keys => call("hotkey", {keys}),
            setValue: (t, value) => call("set_value", {...point(t), value}),
            scroll: (t, direction, amount = 1) => call("scroll", {...point(t), direction, amount}),
            drag: ([from_x, from_y], [to_x, to_y]) => call("drag", {from_x, from_y, to_x, to_y}),
            zoom: ([x1, y1, x2, y2]) => call("zoom", {x1, y1, x2, y2})
          };
        }
      });
      """
    )
    context.evaluateScript(
      "var __done = false, __result, __error; (async function(){\n" + script
        + "\n})().then(v => { __result = v; __done = true }, e => { __error = String(e); __done = true });"
    )
    if let failure { throw ToolError(failure) }
    guard context.objectForKeyedSubscript("__done").toBool() else {
      throw ToolError("Script did not complete")
    }
    if let error = context.objectForKeyedSubscript("__error"), !error.isUndefined {
      throw ToolError(error.toString())
    }
    let result = context.objectForKeyedSubscript("__result")
    guard let result, !result.isUndefined else { return ["result": NSNull()] }
    let object = result.toObject() ?? NSNull()
    guard JSONSerialization.isValidJSONObject([object]) else {
      throw ToolError("Script result must be JSON")
    }
    return ["result": object]
  }

  private func runSteps(_ desktop: Desktop, _ recording: Recording, _ args: [String: Any]) throws
    -> [String: Any]
  {
    guard let steps = args["steps"] as? [[String: Any]], !steps.isEmpty else {
      throw ToolError("steps must contain actions")
    }
    let delay = args["delay_ms"] as? Int ?? 0
    guard delay >= 0 else { throw ToolError("delay_ms must be nonnegative") }
    let postActionWait = args["post_action_wait"] as? String
    guard postActionWait == nil || ["default", "none"].contains(postActionWait!) else {
      throw ToolError("post_action_wait must be default or none")
    }
    var results: [[String: Any]] = []
    var last: [String: Any] = [:]
    for (index, step) in steps.enumerated() {
      do {
        if let predicate = step["wait_for"] as? [String: Any] {
          try check(desktop, predicate, defaults: args, timeout: step["timeout_ms"] as? Int ?? 5000)
        }
        if step["tool"] == nil && !step.keys.contains(where: { actions.contains($0) }) {
          guard step["wait_for"] is [String: Any] || step["expect"] is [[String: Any]] else {
            throw ToolError("Expected a tool, wait_for or expect")
          }
          if let expectations = step["expect"] as? [[String: Any]] {
            for predicate in expectations {
              try check(
                desktop, predicate, defaults: args, timeout: step["timeout_ms"] as? Int ?? 2000)
            }
          }
          results.append(["status": "ok"])
          continue
        }
        var tool = step["tool"] as? String
        var input = step["args"] as? [String: Any] ?? [:]
        if tool == nil, let key = step.keys.first(where: { actions.contains($0) }) {
          tool = key
          input = step[key] as? [String: Any] ?? [:]
        }
        guard let tool, actions.contains(tool) else { throw ToolError("Unknown batch action") }
        if step["args"] == nil && step[tool] == nil { input = step.filter { $0.key != "tool" } }
        for key in [
          "pid", "window_id", "app", "window", "delivery_mode", "post_action_wait", "session",
        ]
        where input[key] == nil { input[key] = args[key] }
        try resolveTarget(desktop, &input)
        last = input
        let result = try recording.action(tool, input, desktop: desktop)
        if let expectations = step["expect"] as? [[String: Any]] {
          for predicate in expectations {
            try check(
              desktop, predicate, defaults: input, timeout: step["timeout_ms"] as? Int ?? 2000)
          }
        }
        results.append(["tool": tool, "status": "ok", "result": result])
      } catch {
        results.append(["status": "error", "error": error.localizedDescription])
        break
      }
      if index + 1 < steps.count && delay > 0 {
        Thread.sleep(forTimeInterval: Double(delay) / 1000)
      }
    }
    var output: [String: Any] = [
      "steps": results, "isError": results.last?["status"] as? String == "error",
    ]
    if var observe = args["observe"] as? [String: Any] {
      for key in ["pid", "window_id"] where observe[key] == nil {
        observe[key] = last[key] ?? args[key]
      }
      if observe["include_screenshot"] == nil { observe["include_screenshot"] = false }
      if observe["max_elements"] == nil { observe["max_elements"] = 250 }
      if observe["window_id"] == nil {
        for key in ["app", "window"] { observe[key] = args[key] }
        try resolveTarget(desktop, &observe)
      }
      var observation = try desktop.call("get_window_state", observe)
      if let image = observation.removeValue(forKey: "image") { output["image"] = image }
      output["observation"] = observation
    }
    return output
  }
}
