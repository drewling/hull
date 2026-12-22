import AppKit

final class AgentCursor {
  private let session: String
  private var panel: NSPanel?
  private var timer: Timer?
  private var enabled = true
  private var badge = true
  private var theme = "blue"
  private var motion: Fields = [:]
  private var reduced = "auto"
  private var point: CGPoint?

  init(_ session: String) { self.session = session }
  deinit {
    timer?.invalidate()
    panel?.orderOut(nil)
  }

  func configure(_ config: Fields) {
    if let value = config["cursor.badges"] as? String { badge = value != "off" }
    for key in ["timing", "style"] {
      if let value = config["cursor.motion." + key] { motion[key] = value }
    }
    if let value = config["cursor.motion"] as? String { reduced = value == "off" ? "on" : "auto" }
  }

  // AppKit's occlusion notification can arrive after the next MCP request.
  private var visible: Bool {
    guard let panel, panel.isVisible, !panel.frame.isEmpty,
      let id = CGWindowID(exactly: panel.windowNumber)
    else { return false }
    return windowIsOnscreen(id)
  }

  func call(_ name: String, _ args: Fields) throws -> Fields {
    switch name {
    case "set_agent_cursor_enabled":
      guard let value = args["enabled"] as? Bool else { throw ToolError("Specify enabled") }
      enabled = value
      if !value {
        panel?.orderOut(nil)
        timer?.invalidate()
      }
    case "set_agent_cursor_badge":
      guard let value = args["show_session_label"] as? Bool else {
        throw ToolError("Specify show_session_label")
      }
      badge = value
    case "set_agent_cursor_motion":
      motion.merge(args.filter { $0.key != "session" }) { _, new in new }
    case "set_agent_cursor_theme":
      guard let value = args["theme_id"] as? String,
        ["blue", "orange", "green", "purple", "default"].contains(value)
      else { throw ToolError("Use blue, orange, green or purple") }
      theme = value
      reduced = args["reduced_motion"] as? String ?? reduced
    default: break
    }
    if name != "get_agent_cursor_state", let point, enabled { show(point, click: false) }
    var state: Fields = [
      "session": session, "enabled": enabled,
      "visible": visible,
      "motion": motion, "theme_id": theme, "show_session_label": badge,
    ]
    if let point { state["position"] = ["x": point.x, "y": point.y] }
    return state
  }

  func show(_ destination: CGPoint, click: Bool) {
    guard enabled else { return }
    timer?.invalidate()
    let window =
      panel
      ?? NSPanel(
        contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered,
        defer: false)
    if panel == nil {
      panel = window
      window.isOpaque = false
      window.backgroundColor = .clear
      window.hasShadow = false
      window.hidesOnDeactivate = false
      window.ignoresMouseEvents = true
      window.level = .screenSaver
      window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
    }
    let color =
      ["green": NSColor.systemGreen, "orange": .systemOrange, "purple": .systemPurple][theme]
      ?? .systemBlue
    let label = NSTextField(labelWithString: session)
    label.font = .boldSystemFont(ofSize: 12)
    label.textColor = .white
    label.alignment = .center
    label.lineBreakMode = .byTruncatingTail
    let width = min(200, label.intrinsicContentSize.width + 16)
    let content = NSView(frame: NSRect(x: 0, y: 0, width: width + 60, height: 80))
    let arrow = NSImageView(frame: NSRect(x: 12, y: 30, width: 34, height: 34))
    arrow.image = NSImage(systemSymbolName: "cursorarrow", accessibilityDescription: nil)
    arrow.imageScaling = .scaleProportionallyUpOrDown
    arrow.contentTintColor = color
    arrow.wantsLayer = true
    arrow.layer?.shadowColor = NSColor.white.cgColor
    arrow.layer?.shadowRadius = 2
    arrow.layer?.shadowOpacity = 1
    arrow.layer?.shadowOffset = .zero
    if click {
      let ring = NSView(frame: NSRect(x: 1, y: 42, width: 36, height: 36))
      ring.wantsLayer = true
      ring.layer?.cornerRadius = 18
      ring.layer?.borderWidth = 2
      ring.layer?.borderColor = color.cgColor
      ring.layer?.backgroundColor = color.withAlphaComponent(0.18).cgColor
      content.addSubview(ring)
    }
    content.addSubview(arrow)
    if badge {
      let tag = NSView(frame: NSRect(x: 33, y: 8, width: width, height: 22))
      tag.wantsLayer = true
      tag.layer?.backgroundColor = color.blended(withFraction: 0.27, of: .black)?.cgColor
      tag.layer?.cornerRadius = 8
      label.frame = NSRect(x: 6, y: 3, width: width - 12, height: 16)
      tag.addSubview(label)
      content.addSubview(tag)
    }
    let size = content.frame.size
    window.setContentSize(size)
    window.contentView = content
    let height = CGDisplayBounds(CGMainDisplayID()).height
    func place(_ p: CGPoint) {
      window.setFrame(
        NSRect(origin: CGPoint(x: p.x - 19, y: height - p.y - 60), size: size), display: true)
    }
    let timing = motion["timing"] as? String ?? "native"
    let duration =
      (motion["glide_duration_ms"] as? Double ?? [
        "deliberate": 450, "calm": 350, "relaxed": 300, "steady": 220, "fitts": 180,
      ][timing] ?? 100) / 1000
    if let start = point, start != destination, window.isVisible, duration > 0,
      reduced == "off"
        || (reduced == "auto" && !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion)
    {
      let began = ProcessInfo.processInfo.systemUptime
      while true {
        let t = (ProcessInfo.processInfo.systemUptime - began) / duration
        if t >= 1 { break }
        let f = t * t * (3 - 2 * t)
        let arc =
          motion["style"] as? String == "classic" ? 0 : (motion["arc_size"] as? Double ?? 16)
        place(
          CGPoint(
            x: start.x + (destination.x - start.x) * f,
            y: start.y + (destination.y - start.y) * f - sin(t * .pi) * arc))
        RunLoop.current.run(until: Date(timeIntervalSinceNow: 1 / 60))
      }
    }
    point = destination
    place(destination)
    window.orderFrontRegardless()
    window.displayIfNeeded()
    CATransaction.flush()
    if click, let dwell = motion["dwell_after_click_ms"] as? Double, dwell > 0 {
      RunLoop.current.run(until: Date(timeIntervalSinceNow: dwell / 1000))
    }
    let idle = motion["idle_hide_ms"] as? Double ?? 3000
    if idle > 0 {
      timer = Timer.scheduledTimer(withTimeInterval: idle / 1000, repeats: false) {
        [weak window] _ in window?.orderOut(nil)
      }
    }
  }
}
