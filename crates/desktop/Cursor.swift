import AppKit

/// The seat doing the work, which Hull supplies. Plain text: no control or bidi characters.
private let seatName: String = {
  let raw = ProcessInfo.processInfo.environment["HULL_SEAT_NAME"] ?? ""
  let plain = raw.unicodeScalars.filter {
    $0.properties.generalCategory != .control && !$0.properties.isBidiControl
  }
  let name = String(String.UnicodeScalarView(plain)).trimmingCharacters(in: .whitespaces)
  return name.isEmpty ? "Hull" : name
}()

private let orange = NSColor(srgbRed: 1, green: 0.4, blue: 0, alpha: 1)

// The Cursor page of the Hull logo design (docs/design/references/cursor.svg). The tip the
// cursor hangs from is at (4, 3) of the drawing.
private func drawing(_ data: String, _ e: CGFloat, _ f: CGFloat) -> CGPath {
  let placed = CGAffineTransform(a: 0.98057, b: 0.196167, c: -0.196167, d: 0.98057, tx: e, ty: f)
    .concatenating(CGAffineTransform(a: 1, b: 0, c: 0, d: -1, tx: -4, ty: 3))
  let path = CGMutablePath()
  let scanner = Scanner(string: data)
  func point() -> CGPoint {
    CGPoint(x: scanner.scanDouble() ?? 0, y: scanner.scanDouble() ?? 0)
  }
  while let command = scanner.scanCharacter() {
    switch command {
    case "M": path.move(to: point(), transform: placed)
    case "L": path.addLine(to: point(), transform: placed)
    case "C":
      repeat {
        let first = point()
        let second = point()
        path.addCurve(to: point(), control1: first, control2: second, transform: placed)
        // Further numbers continue the curve.
        let index = scanner.currentIndex
        let more = scanner.scanDouble() != nil
        scanner.currentIndex = index
        if !more { break }
      } while true
    default: path.closeSubpath()
    }
  }
  return path
}

private let fillPath = drawing(
  "M0.291 0.291C0.58 0.003 1.016 -0.08 1.391 0.082L17.38 6.578C17.78 6.74 18.03 7.14 18.001 7.57C17.972 8 17.672 8.364 17.254 8.472L11.13 10.052C10.601 10.188 10.188 10.6 10.051 11.128L8.472 17.254C8.364 17.672 8 17.972 7.57 18.001C7.14 18.03 6.74 17.78 6.578 17.38L0.079 1.384L0.079 1.384C-0.079 1.011 0.004 0.579 0.291 0.291Z",
  3.715, 2.324)
private let outlinePath = drawing(
  "M0.438 0.438C0.872 0.004 1.527 -0.121 2.089 0.123L18.068 6.614C18.668 6.859 19.043 7.459 19 8.103C18.957 8.748 18.506 9.293 17.88 9.456L11.755 11.036C11.401 11.127 11.126 11.402 11.035 11.754L9.456 17.878C9.293 18.506 8.748 18.957 8.103 19C7.459 19.043 6.859 18.668 6.615 18.069L0.118 2.076L0.118 2.076C-0.119 1.516 0.008 0.868 0.438 0.438ZM2.413 2.413L7.897 15.913L9.099 11.252C9.373 10.195 10.199 9.371 11.255 9.1L15.913 7.898L15.913 7.898L2.413 2.413Z",
  3.322, 1.736)

/// The body hanging from the tip: a damped pendulum, in radians from the designed angle.
private struct Swing {
  /// How fast it swings, in radians a second, and how soon it settles, as a damping ratio.
  static let frequency = 2 * Double.pi * 3
  static let damping = 0.35
  /// The furthest a move pulls it, and the speed in points a second giving 3/4 of that.
  static let limit = 0.6
  static let speed = 3000.0

  var angle = 0.0
  var velocity = 0.0
  var time = ProcessInfo.processInfo.systemUptime

  /// Where it is at `now`, having been pulled toward `target` since `time`.
  func at(_ now: Double, toward target: Double = 0) -> Swing {
    let t = max(0, now - time)
    let decay = Self.damping * Self.frequency
    let w = Self.frequency * sqrt(1 - Self.damping * Self.damping)
    let x = angle - target
    let b = (velocity + decay * x) / w
    let e = exp(-decay * t)
    let position = e * (x * cos(w * t) + b * sin(w * t))
    return Swing(
      angle: target + position,
      velocity: -decay * position + e * w * (b * cos(w * t) - x * sin(w * t)), time: now)
  }

  /// The angle a tip moving at `velocity`, in screen points a second, drags the body to.
  static func trail(_ velocity: CGPoint) -> Double {
    let length = hypot(velocity.x, velocity.y)
    guard length > 0 else { return 0 }
    // The sine of the angle from the resting body, down and right, to straight behind.
    let side = (0.55 * velocity.y - 0.83 * velocity.x) / length
    return limit * side * tanh(length / speed)
  }
}

final class AgentCursor {
  private let session: String
  private var panel: NSPanel?
  private var timer: Timer?
  private var enabled = true
  private var badge = true
  private var theme = "orange"
  private var motion: Fields = [:]
  private var reduced = "auto"
  private var point: CGPoint?

  init(_ session: String) { self.session = session }
  deinit {
    timer?.invalidate()
    panel?.orderOut(nil)
  }

  private var swing = Swing()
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
    for (key, value) in config where key.hasPrefix("cursor.motion.") {
      update[String(key.dropFirst("cursor.motion.".count))] = value
    }
    try setMotion(update)
    if let value = config["cursor.badges"] as? String { badge = value != "off" }
    if let value = config["cursor.motion"] as? String { reduced = value == "off" ? "on" : "auto" }
  }

  private func setMotion(_ args: Fields) throws {
    var updated = motion
    for (key, value) in args where key != "session" && !(value is NSNull) {
      switch key {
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
        ["orange", "blue", "green", "purple", "default"].contains(value)
      else { throw ToolError("Use orange, blue, green or purple") }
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
      "motion": motion, "theme_id": theme, "show_session_label": badge, "label": seatName,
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
      ["blue": NSColor.systemBlue, "green": .systemGreen, "purple": .systemPurple][theme] ?? orange
    let pale =
      color == orange
      ? NSColor(srgbRed: 1, green: 0.855, blue: 0.76, alpha: 1)
      : color.blended(withFraction: 0.75, of: .white) ?? .white
    // The tip, in the overlay's coordinates from its bottom left.
    let tip = CGPoint(x: 24, y: 44)
    let text = NSTextField(labelWithString: seatName)
    text.font = .systemFont(ofSize: 12)
    text.textColor = color
    text.lineBreakMode = .byTruncatingTail
    let width = min(200, ceil(text.intrinsicContentSize.width) + 18)
    let content = NSView(
      frame: NSRect(x: 0, y: 0, width: badge ? tip.x + 11 + width : tip.x + 26, height: 68))
    content.wantsLayer = true
    let fill = CAShapeLayer()
    fill.path = fillPath
    fill.fillColor = pale.cgColor
    fill.fillRule = .evenOdd
    let outline = CAShapeLayer()
    outline.path = outlinePath
    outline.fillColor = color.cgColor
    outline.fillRule = .evenOdd
    // Turns and scales about its position, the tip.
    let arrow = CALayer()
    arrow.position = tip
    arrow.shadowColor = color.cgColor
    arrow.shadowOpacity = 0.4
    arrow.shadowOffset = CGSize(width: 0, height: -1)
    arrow.shadowRadius = 1.5
    arrow.addSublayer(fill)
    arrow.addSublayer(outline)
    content.layer?.addSublayer(arrow)
    if badge {
      let pill = NSView(frame: NSRect(x: tip.x + 9, y: tip.y - 42, width: width, height: 25))
      pill.wantsLayer = true
      pill.layer?.backgroundColor = NSColor.white.cgColor
      pill.layer?.borderColor = pale.cgColor
      pill.layer?.borderWidth = 1
      pill.layer?.cornerRadius = 12.5
      text.frame = NSRect(x: 7, y: 5, width: width - 14, height: 15)
      pill.addSubview(text)
      content.addSubview(pill)
    }
    let size = content.frame.size
    window.setContentSize(size)
    window.contentView = content
    let path = CursorPath(
      from: point ?? destination, to: destination, heading: heading, motion: motion)
    func turn(_ angle: Double) {
      CATransaction.begin()
      CATransaction.setDisableActions(true)
      arrow.transform = CATransform3DMakeRotation(reduceMotion ? 0 : angle, 0, 0, 1)
      CATransaction.commit()
    }
    // A new move picks up wherever the last one left the swing.
    swing = swing.at(ProcessInfo.processInfo.systemUptime)
    turn(swing.angle)
    let height = CGDisplayBounds(CGMainDisplayID()).height
    func place(_ p: CGPoint) {
      window.setFrame(
        NSRect(origin: CGPoint(x: p.x - tip.x, y: height - p.y - tip.y), size: size),
        display: true)
    }
    if let start = point, start != destination, window.isVisible, path.duration > 0, !reduceMotion {
      let began = ProcessInfo.processInfo.systemUptime
      var last = start
      while true {
        let t = (ProcessInfo.processInfo.systemUptime - began) / path.duration
        if t >= 1 || reduceMotion { break }
        let p = path.sample(t)
        let now = ProcessInfo.processInfo.systemUptime
        let elapsed = max(now - swing.time, 1 / 240)
        swing = swing.at(
          now,
          toward: Swing.trail(CGPoint(x: (p.x - last.x) / elapsed, y: (p.y - last.y) / elapsed)))
        turn(swing.angle)
        place(p)
        last = p
        RunLoop.current.run(until: Date(timeIntervalSinceNow: 1 / 60))
      }
    }
    if path.distance > 0 { heading = path.direction }
    point = destination
    place(destination)
    turn(0)
    // The settle plays in the window server, so it never holds up the next action.
    if reduceMotion {
      swing = Swing()
    } else {
      swing = swing.at(ProcessInfo.processInfo.systemUptime)
      let settle = CAKeyframeAnimation(keyPath: "transform.rotation.z")
      settle.values = (0...72).map {
        $0 == 72 ? 0 : swing.at(swing.time + Double($0) / 60).angle
      }
      settle.duration = 1.2
      arrow.add(settle, forKey: "settle")
    }
    if click && reduceMotion {
      // A sign that does not move: the body fills, then fades back.
      let flash = CABasicAnimation(keyPath: "fillColor")
      flash.fromValue = color.cgColor
      flash.duration = 0.35
      fill.add(flash, forKey: "click")
    } else if click {
      let press = CAKeyframeAnimation(keyPath: "transform.scale")
      press.values = [1, 0.75, 1]
      press.duration = 0.18
      arrow.add(press, forKey: "click")
    }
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
