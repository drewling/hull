import AppKit

struct ToolError: LocalizedError {
  let message: String
  init(_ message: String) { self.message = message }
  var errorDescription: String? { message }
}

private typealias Object = [String: Any]
private let catalogs =
  try JSONSerialization.jsonObject(with: Data(catalogJSON.utf8)) as? [String: [Object]]
guard let server = CommandLine.arguments.dropFirst().first, let tools = catalogs?[server] else {
  exit(64)
}
private let catalogOnly = CommandLine.arguments.contains("--catalog")
private let sessions = Sessions()
private let browser = Browser()

@Sendable private func invoke(_ params: Object) throws -> Object {
  guard !catalogOnly, let name = params["name"] as? String,
    tools.contains(where: { $0["name"] as? String == name })
  else { throw ToolError("Unknown or inactive tool") }
  let args = params["arguments"] as? Object ?? [:]
  var output = try server == "computer-use" ? sessions.call(name, args) : browser.call(name, args)
  var content = [Object]()
  if let image = output.removeValue(forKey: "image") as? Data {
    content.append([
      "type": "image", "data": image.base64EncodedString(),
      "mimeType": image.first == 0xff ? "image/jpeg" : "image/png",
    ])
  }
  guard JSONSerialization.isValidJSONObject(output) else { throw ToolError("Invalid tool result") }
  return [
    "content": content, "structuredContent": output, "isError": output["isError"] as? Bool ?? false,
  ]
}

private func respond(_ line: String) {
  guard let request = try? JSONSerialization.jsonObject(with: Data(line.utf8)) as? Object,
    let id = request["id"]
  else { return }
  let params = request["params"] as? Object ?? [:]
  var reply: Object = ["jsonrpc": "2.0", "id": id]
  let capabilities = ["tools": Object()]
  switch request["method"] as? String {
  case "server/discover":
    reply["result"] =
      [
        "resultType": "complete", "supportedVersions": ["2026-07-28", "2025-11-25"],
        "capabilities": capabilities, "ttlMs": 0, "cacheScope": "private",
      ] as Object
  case "initialize":
    reply["result"] =
      [
        "protocolVersion": params["protocolVersion"] ?? "2025-11-25",
        "capabilities": capabilities, "serverInfo": ["name": server, "version": "1"],
      ] as Object
  case "ping": reply["result"] = Object()
  case "tools/list": reply["result"] = ["tools": tools]
  case "tools/call":
    do { reply["result"] = try invoke(params) } catch {
      reply["result"] =
        ["isError": true, "content": [["type": "text", "text": error.localizedDescription]]]
        as Object
    }
  default: reply["error"] = ["code": -32601, "message": "Method not found"] as Object
  }
  do {
    var data = try JSONSerialization.data(withJSONObject: reply, options: .sortedKeys)
    data.append(10)
    try FileHandle.standardOutput.write(contentsOf: data)
  } catch { exit(1) }
}

// Keep reading independently of AppKit so parent EOF interrupts even a running batch.
// Serial delivery prevents a nested run loop from starting the next action early.
private let requests = OperationQueue()
requests.maxConcurrentOperationCount = 1
DispatchQueue.global().async {
  while let line = readLine() {
    requests.addOperation {
      let finished = DispatchSemaphore(value: 0)
      RunLoop.main.perform {
        autoreleasepool { respond(line) }
        finished.signal()
      }
      finished.wait()
    }
  }
  _exit(0)
}
if catalogOnly {
  RunLoop.main.run()
  exit(0)
}
let app = NSApplication.shared
app.setActivationPolicy(.accessory)
app.run()
