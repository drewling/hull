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

  private var effects: [String: String] = [:]
  private var rotation = "off"
  private var floating = false
  private var halo = false
  private var heading = CGPoint.zero
  private var reduceMotion: Bool {
    reduced == "on" || NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
  }

  /// A slowed or dwelling cursor is being watched, so it arrives before the action does.
  var leads: Bool {
    motion["timing"] as? String ?? "native" != "native"
      || motion["glide_duration_ms"] as? Double ?? 100 > 100
      || motion["dwell_after_click_ms"] as? Double ?? 0 > 0
  }

  func configure(_ config: Fields) throws {
    var update: Fields = [:]
    var toggles: Fields = [:]
    for (key, value) in config where key.hasPrefix("cursor.motion.") {
      let name = String(key.dropFirst("cursor.motion.".count))
      if name.hasPrefix("effects.") {
        toggles[String(name.dropFirst(8))] = value
      } else {
        update[name] = value
      }
    }
    update["effects"] = toggles
    try setMotion(update)
    if let value = config["cursor.rotate"] as? String { rotation = value }
    if let value = config["cursor.float"] as? String { floating = value == "on" }
    if let value = config["cursor.halo"] as? String { halo = value == "on" }
    if let value = config["cursor.badges"] as? String { badge = value != "off" }
    if let value = config["cursor.motion"] as? String { reduced = value == "off" ? "on" : "auto" }
  }

  private func setMotion(_ args: Fields) throws {
    var updated = motion
    var settings = effects
    for (key, value) in args where key != "session" && !(value is NSNull) {
      switch key {
      case "effects":
        guard let options = value as? [String: String] else { throw ToolError("Invalid effects") }
        for (effect, toggle) in options {
          guard ["glow", "magnet", "ripple", "squish", "trail"].contains(effect),
            ["on", "off", "default"].contains(toggle)
          else { throw ToolError("Invalid cursor effect or setting") }
          settings[effect] = toggle == "default" ? nil : toggle
        }
      case "style", "timing":
        let choices =
          key == "style"
          ? ["classic", "signature_arc", "magnetic", "adaptive", "spring_settle", "comet_swoop"]
          : ["native", "fixed", "fitts", "deliberate", "calm", "relaxed", "steady"]
        guard let choice = value as? String, choices.contains(choice) else {
          throw ToolError("Unsupported cursor " + key)
        }
        updated[key] = choice
      default:
        let range: ClosedRange<Double>
        switch key {
        case "spring": range = 0.3...1
        case "turn_radius": range = 1...1000
        case "start_handle", "end_handle", "arc_size": range = 0...1
        case "arc_flow": range = -1...1
        case "glide_duration_ms", "dwell_after_click_ms", "idle_hide_ms":
          range = 0...Double.greatestFiniteMagnitude
        default: throw ToolError("Unknown cursor setting: " + key)
        }
        guard let number = value as? Double, range.contains(number) else {
          throw ToolError("Out of range: " + key)
        }
        updated[key] = number
      }
    }
    effects = settings
    updated["effects"] = effects
    motion = updated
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
      try setMotion(args)
    case "set_agent_cursor_theme":
      guard let value = args["theme_id"] as? String,
        ["blue", "orange", "green", "purple", "default"].contains(value)
      else { throw ToolError("Use blue, orange, green or purple") }
      if let policy = args["reduced_motion"] as? String, !["auto", "on", "off"].contains(policy) {
        throw ToolError("Invalid reduced_motion policy")
      }
      theme = value
      reduced = args["reduced_motion"] as? String ?? reduced
    default: break
    }
    if name != "get_agent_cursor_state", let point, enabled { show(point, click: false) }
    var state: Fields = [
      "session": session, "enabled": enabled,
      "visible": visible, "reduced_motion": reduced, "motion_reduced": reduceMotion,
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
    let path = CursorPath(
      from: point ?? destination, to: destination, heading: heading, motion: motion)
    func effect(_ name: String, default active: Bool = false) -> Bool {
      !reduceMotion && (effects[name].map { $0 == "on" } ?? active)
    }
    let glow = effect("glow")
    if glow || halo { arrow.layer?.shadowColor = color.cgColor }
    let trail = effect("trail", default: path.style == "comet_swoop")
    let tail = (0..<(trail ? 4 : 0)).map { i in
      let dot = NSView(frame: NSRect(x: 0, y: 0, width: 6, height: 6))
      dot.wantsLayer = true
      dot.layer?.cornerRadius = 3
      dot.layer?.backgroundColor = color.withAlphaComponent(0.7 - Double(i) * 0.15).cgColor
      content.addSubview(dot)
      return dot
    }
    let magnet = effect("magnet", default: path.style == "magnetic")
    var mark: NSView?
    if click || magnet {
      let ring = NSView(frame: NSRect(x: 1, y: 42, width: 36, height: 36))
      ring.wantsLayer = true
      ring.layer?.cornerRadius = 18
      ring.layer?.borderWidth = 2
      ring.layer?.borderColor = color.cgColor
      ring.layer?.backgroundColor = color.withAlphaComponent(0.18).cgColor
      ring.isHidden = true
      mark = ring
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
    if let start = point, start != destination, window.isVisible, path.duration > 0, !reduceMotion {
      let began = ProcessInfo.processInfo.systemUptime
      var last = start
      while true {
        let t = (ProcessInfo.processInfo.systemUptime - began) / path.duration
        if t >= 1 || reduceMotion { break }
        let p = path.sample(t)
        let dx = p.x - last.x
        let dy = p.y - last.y
        let speed = hypot(dx, dy)
        if rotation != "off" && rotation != "default" && speed > 0 {
          let angle = rotation == "lean" ? -dx / speed * .pi / 6 : atan2(-dy, dx) - .pi * 0.75
          arrow.layer?.setAffineTransform(
            CGAffineTransform(rotationAngle: atan2(sin(angle), cos(angle)) * sin(.pi * t)))
        }
        if glow { arrow.layer?.shadowRadius = min(12, 2 + speed / 3) }
        for (i, dot) in tail.enumerated() {
          let offset = Double(i + 1) * min(0.5, 4 / max(speed, 1))
          dot.setFrameOrigin(CGPoint(x: 16 - offset * dx, y: 57 + offset * dy))
        }
        place(p)
        last = p
        RunLoop.current.run(until: Date(timeIntervalSinceNow: 1 / 60))
      }
    }
    for dot in tail { dot.removeFromSuperview() }
    arrow.layer?.setAffineTransform(.identity)
    arrow.layer?.shadowRadius = halo ? 6 : 2
    if floating && !reduceMotion && !click {
      let bob = CABasicAnimation(keyPath: "transform.translation.y")
      bob.fromValue = 0
      bob.toValue = 3
      bob.autoreverses = true
      bob.duration = 2
      bob.repeatCount = .infinity
      arrow.layer?.add(bob, forKey: "float")
    }
    if path.distance > 0 { heading = path.direction }
    mark?.isHidden = false
    if magnet {
      mark?.layer?.shadowColor = color.cgColor
      mark?.layer?.shadowOpacity = 0.8
      mark?.layer?.shadowRadius = 8
    }
    func pop(_ view: NSView?, from scale: Double) {
      let animation = CABasicAnimation(keyPath: "transform.scale")
      animation.fromValue = scale
      animation.toValue = 1
      animation.duration = 0.18
      view?.layer?.add(animation, forKey: "arrival")
    }
    if click && effect("ripple") { pop(mark, from: 0.25) }
    if click && effect("squish") { pop(arrow, from: 0.75) }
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

private struct CursorPath {
  let style: String
  let duration, distance: Double
  let direction: CGPoint
  private let start, delta, first, second: CGPoint
  private let damping: Double

  init(from start: CGPoint, to end: CGPoint, heading: CGPoint, motion: Fields) {
    self.start = start
    delta = CGPoint(x: end.x - start.x, y: end.y - start.y)
    distance = hypot(delta.x, delta.y)
    direction = distance == 0 ? .zero : CGPoint(x: delta.x / distance, y: delta.y / distance)
    let requested = motion["style"] as? String ?? "signature_arc"
    style = requested == "adaptive" ? (distance > 300 ? "comet_swoop" : "magnetic") : requested
    let timing = motion["timing"] as? String ?? "native"
    let glide = motion["glide_duration_ms"] as? Double
    let fitts = 0.08 + 0.06 * log2(1 + distance / 24)
    switch timing {
    case "fixed": duration = (glide ?? 1430) / 1000
    case "fitts": duration = fitts
    case "deliberate": duration = min(1.3, max(0.45, fitts * 2))
    default:
      duration = (glide ?? ["calm": 750, "relaxed": 450, "steady": 600][timing] ?? 100) / 1000
    }
    damping = motion["spring"] as? Double ?? 0.72
    if style == "classic" {
      let radius = min(distance / 2, motion["turn_radius"] as? Double ?? 80)
      let tangent = heading == .zero ? direction : heading
      first = CGPoint(x: tangent.x * radius, y: tangent.y * radius)
      second = CGPoint(x: delta.x - direction.x * radius, y: delta.y - direction.y * radius)
    } else {
      let size = motion["arc_size"] as? Double ?? 0.25
      let arc =
        style == "magnetic" ? 0 : min(distance * 0.45, 84) * size * (style == "comet_swoop" ? 2 : 1)
      let flow = motion["arc_flow"] as? Double ?? 0
      let a = motion["start_handle"] as? Double ?? 0.3
      let b = 1 - (motion["end_handle"] as? Double ?? 0.3)
      first = CGPoint(
        x: delta.x * a + direction.y * arc * (1 - flow),
        y: delta.y * a - direction.x * arc * (1 - flow))
      second = CGPoint(
        x: delta.x * b + direction.y * arc * (1 + flow),
        y: delta.y * b - direction.x * arc * (1 + flow))
    }
  }

  func sample(_ t: Double) -> CGPoint {
    let u: Double
    switch style {
    case "classic", "spring_settle":
      let x = t * 10
      let w = sqrt(1 - damping * damping)
      let decay = w == 0 ? 1 + x : cos(w * x) + damping * sin(w * x) / w
      u = 1 - exp(-damping * x) * decay * (1 - t * t)
    case "magnetic": u = 1 - pow(1 - t, 3)
    default: u = t * t * (3 - 2 * t)
    }
    let a = 3 * u * (1 - u) * (1 - u)
    let b = 3 * u * u * (1 - u)
    let c = u * u * u
    return CGPoint(
      x: start.x + a * first.x + b * second.x + c * delta.x,
      y: start.y + a * first.y + b * second.y + c * delta.y)
  }
}
