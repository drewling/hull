import AppKit
import ScreenCaptureKit
import Vision

@_silgen_name("hull_display_create") private func hullDisplayCreate(
  _ name: UnsafePointer<CChar>, _ width: UInt32, _ height: UInt32, _ serial: UInt32,
  _ id: UnsafeMutablePointer<UInt32>
) -> UnsafeMutableRawPointer?
@_silgen_name("hull_display_release") private func hullDisplayRelease(
  _ display: UnsafeMutableRawPointer)
// ScreenCaptureKit reaches a hidden window only by listing every window on the Mac, which takes
// tens of seconds. This captures one window by number, hidden or not.
@_silgen_name("CGSMainConnectionID") private func connectionID() -> UInt32
@_silgen_name("CGSHWCaptureWindowList") private func captureWindows(
  _ connection: UInt32, _ ids: UnsafeMutablePointer<CGWindowID>, _ count: Int32, _ options: UInt32
) -> Unmanaged<CFArray>?

private func windowImage(_ id: CGWindowID) throws -> CGImage {
  var id = id
  // The window server now and then answers with nothing, and the next request works.
  for _ in 0..<3 {
    // Full resolution, without the display's clip shape.
    let images = captureWindows(connectionID(), &id, 1, 1 << 11 | 1 << 8)?.takeRetainedValue()
    if let image = (images as? [CGImage])?.first { return image }
    Thread.sleep(forTimeInterval: 0.05)
  }
  throw ToolError("Window capture failed")
}

private func recognizeText(in image: CGImage) throws -> [VNRecognizedTextObservation] {
  let request = VNRecognizeTextRequest()
  // .fast misses much of the small or coloured text games and pages use.
  request.recognitionLevel = .accurate
  try VNImageRequestHandler(cgImage: image).perform([request])
  return request.results ?? []
}

/// macOS prepares the text model on a new build's first read, which takes half a minute or more.
func prepareTextRecognition() {
  DispatchQueue.global().async {
    // The reading model loads only once there is text to read.
    let text = NSImage(size: CGSize(width: 240, height: 48), flipped: false) { area in
      NSColor.white.setFill()
      area.fill()
      "Hull 123".draw(
        at: .zero,
        withAttributes: [.font: NSFont.systemFont(ofSize: 32), .foregroundColor: NSColor.black])
      return true
    }
    if let image = text.cgImage(forProposedRect: nil, context: nil, hints: nil) {
      _ = try? recognizeText(in: image)
    }
  }
}

func awaitCapture<T>(_ operation: @escaping () async throws -> T) throws -> T {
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

final class Capture {
  private var displays: [UInt32: UnsafeMutableRawPointer] = [:]
  deinit { for display in displays.values { hullDisplayRelease(display) } }
  private struct Frame {
    /// Full resolution, for zoom and text recognition.
    let image: CGImage
    /// Pixels of the screenshot sent out, the space every coordinate uses.
    let pixels: CGSize
    let pid: Int?
    let window: Int?
    let size: CGSize
  }
  /// The latest screenshot of each window and of the desktop, by capture ID.
  private var frames: [String: Frame] = [:]
  /// The capture, the region a zoom shows in its pixels, and the zoomed image's size.
  private var zoomFrame: (String, CGRect, CGSize)?

  // Claude shrinks an image over 1568 px or about 1,568 patches of 28 px before reading it, and
  // then answers in the smaller image's coordinates. Sending no more than that keeps clicks true.
  private func fitted(_ image: CGImage, _ cap: Int?) throws -> CGImage {
    let width = CGFloat(image.width)
    let height = CGFloat(image.height)
    let ratio =
      cap.map { $0 > 0 ? CGFloat($0) / max(width, height) : 1 }
      ?? min(1568 / max(width, height), sqrt(1_100_000 / (width * height)))
    if ratio >= 1 { return image }
    guard
      let space = CGColorSpace(name: CGColorSpace.sRGB),
      let context = CGContext(
        data: nil, width: max(1, Int(width * ratio)), height: max(1, Int(height * ratio)),
        bitsPerComponent: 8, bytesPerRow: 0, space: space,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
    else { throw ToolError("Screenshot scaling failed") }
    context.interpolationQuality = .high
    context.draw(image, in: CGRect(x: 0, y: 0, width: context.width, height: context.height))
    guard let scaled = context.makeImage() else { throw ToolError("Screenshot scaling failed") }
    return scaled
  }
  private func description(_ display: CGDirectDisplayID) -> Fields {
    var result: Fields = bounds(CGDisplayBounds(display))
    result["display_id"] = display
    return result
  }
  func call(_ name: String, _ args: [String: Any]) throws -> [String: Any] {
    switch name {
    case "get_window_state", "get_desktop_state":
      guard CGPreflightScreenCaptureAccess() else {
        throw ToolError(
          "Hull needs Screen Recording access in System Settings > Privacy & Security.")
      }
      let pid = args["pid"] as? Int
      let wid = args["window_id"] as? Int
      let size: CGSize
      let image: CGImage
      if name == "get_window_state" {
        let (_, target) = try windowIDs(args)
        guard let window = windowInfo(target) else { throw ToolError("window_id_not_found") }
        guard window.pid == pid else { throw ToolError("window_owner_pid_mismatch") }
        size = window.frame.size
        image = try windowImage(target)
      } else {
        let content = try awaitCapture {
          try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        }
        guard let display = content.displays.first(where: { $0.displayID == CGMainDisplayID() })
        else { throw ToolError("primary display unavailable") }
        let filter = SCContentFilter(display: display, excludingWindows: [])
        size = display.frame.size
        let config = SCStreamConfiguration()
        let scale = CGFloat(filter.pointPixelScale)
        config.width = max(1, Int(size.width * scale))
        config.height = max(1, Int(size.height * scale))
        config.showsCursor = false
        image = try awaitCapture {
          try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
        }
      }
      let id = UUID().uuidString
      frames = frames.filter { $0.value.window != wid || $0.value.pid != pid }
      let sent = try fitted(image, args["max_image_dimension"] as? Int)
      let pixels = CGSize(width: sent.width, height: sent.height)
      frames[id] = Frame(image: image, pixels: pixels, pid: pid, window: wid, size: size)
      zoomFrame = nil
      let format = args["screenshot_format"] as? String ?? "png"
      let encoding: NSBitmapImageRep.FileType
      let properties: [NSBitmapImageRep.PropertyKey: Any]
      switch format {
      case "png":
        encoding = .png
        properties = [:]
      case "jpeg":
        encoding = .jpeg
        properties = [.compressionFactor: (args["screenshot_quality"] as? Double ?? 85) / 100]
      default: throw ToolError("screenshot_format must be png or jpeg")
      }
      guard let data = NSBitmapImageRep(cgImage: sent).representation(using: encoding, properties: properties)
      else { throw ToolError("Screenshot encoding failed") }
      var result: [String: Any] = [
        "capture_id": id, "screenshot_width": sent.width, "screenshot_height": sent.height,
        "screen_width": size.width, "screen_height": size.height,
        "scale_factor": CGFloat(sent.width) / size.width,
        "screenshot_format": format,
      ]
      if let path = args["screenshot_out_file"] as? String {
        let expanded = (path as NSString).expandingTildeInPath
        try data.write(to: URL(fileURLWithPath: expanded), options: .atomic)
        result["screenshot_file_path"] = expanded
      } else {
        result["image"] = data
      }
      return result
    case "agent_display":
      switch args["action"] as? String {
      case "list": return ["displays": displays.keys.sorted().map { description($0) }]
      case "remove":
        guard let raw = args["display_id"] as? Int, let id = UInt32(exactly: raw),
          let display = displays.removeValue(forKey: id)
        else { throw ToolError("display_id not found in this session") }
        hullDisplayRelease(display)
        return ["display_id": id, "removed": true]
      case "create":
        let width = args["width"] as? Int ?? 1920
        let height = args["height"] as? Int ?? 1080
        guard let w = UInt32(exactly: width), let h = UInt32(exactly: height), w > 0, h > 0 else {
          throw ToolError("width and height must be positive integers")
        }
        var id: UInt32 = 0
        let serial = UInt32.random(in: 1...UInt32.max)
        guard
          let display = (args["name"] as? String ?? "Agent Desktop").withCString({
            hullDisplayCreate($0, w, h, serial, &id)
          })
        else { throw ToolError("virtual display creation failed") }
        displays[id] = display
        return description(id)
      default: throw ToolError("action must be create, list, or remove")
      }
    case "zoom":
      guard let (id, frame) = frame(of: args)
      else { throw ToolError("Screenshot this window before zooming") }
      guard let x1 = args["x1"] as? Double, let y1 = args["y1"] as? Double,
        let x2 = args["x2"] as? Double, let y2 = args["y2"] as? Double, x2 > x1, y2 > y1
      else { throw ToolError("invalid zoom bounds") }
      let full = CGFloat(frame.image.width) / frame.pixels.width
      let region = CGRect(x: x1, y: y1, width: x2 - x1, height: y2 - y1).insetBy(
        dx: -(x2 - x1) * 0.2, dy: -(y2 - y1) * 0.2
      ).applying(CGAffineTransform(scaleX: full, y: full))
        .intersection(CGRect(x: 0, y: 0, width: frame.image.width, height: frame.image.height))
        .integral
      guard !region.isEmpty, let crop = frame.image.cropping(to: region) else {
        throw ToolError("zoom region is outside screenshot")
      }
      let image = try fitted(crop, nil)
      guard let data = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])
      else { throw ToolError("Screenshot encoding failed") }
      zoomFrame = (
        id, region.applying(CGAffineTransform(scaleX: 1 / full, y: 1 / full)),
        CGSize(width: image.width, height: image.height)
      )
      return ["image": data, "width": image.width, "height": image.height]
    case "parse_visual_regions":
      guard let id = args["capture_id"] as? String, let frame = frames[id] else {
        throw ToolError("capture_id not found")
      }
      let options = args["options"] as? [String: Any] ?? [:]
      let kinds = options["kinds"] as? [String] ?? ["text", "icon"]
      var regions: [[String: Any]] = (kinds.contains("text") ? try recognizeText(in: frame.image) : [])
        .enumerated().compactMap { index, observation in
          guard let text = observation.topCandidates(1).first,
            text.confidence >= (options["min_confidence"] as? Float ?? 0)
          else { return nil }
          let r = observation.boundingBox
          return [
            "id": "\(index)", "kind": "text", "text": text.string, "confidence": text.confidence,
            "interactive": false,
            "bounds": [
              "x": Int(r.minX * frame.pixels.width),
              "y": Int((1 - r.maxY) * frame.pixels.height),
              "width": Int(r.width * frame.pixels.width),
              "height": Int(r.height * frame.pixels.height),
            ],
          ]
        }
      if kinds.contains("rectangle") {
        let rectangles = VNDetectRectanglesRequest()
        rectangles.maximumObservations = 100
        rectangles.minimumConfidence = options["min_confidence"] as? Float ?? 0.5
        try VNImageRequestHandler(cgImage: frame.image).perform([rectangles])
        for (index, observation) in (rectangles.results ?? []).enumerated() {
          let r = observation.boundingBox
          let bounds: Fields = [
            "x": Int(r.minX * frame.pixels.width),
            "y": Int((1 - r.maxY) * frame.pixels.height),
            "width": Int(r.width * frame.pixels.width),
            "height": Int(r.height * frame.pixels.height),
          ]
          regions.append([
            "id": "rectangle-\(index)", "kind": "rectangle",
            "confidence": observation.confidence, "interactive": false, "bounds": bounds,
          ])
        }
      }
      if kinds.contains("icon") {
        let contours = VNDetectContoursRequest()
        contours.contrastAdjustment = 1
        try VNImageRequestHandler(cgImage: frame.image).perform([contours])
        for (index, contour) in (contours.results?.first?.topLevelContours ?? []).enumerated() {
          guard !contour.childContours.isEmpty else { continue }
          let r = contour.normalizedPath.boundingBox
          let width = Int(r.width * frame.pixels.width)
          let height = Int(r.height * frame.pixels.height)
          guard (8...128).contains(width), (8...128).contains(height) else { continue }
          regions.append([
            "id": "icon-candidate-\(index)", "kind": "icon_candidate",
            "confidence": 0.5, "interactive": false,
            "bounds": [
              "x": Int(r.minX * frame.pixels.width),
              "y": Int((1 - r.maxY) * frame.pixels.height),
              "width": width, "height": height,
            ],
          ])
        }
      }
      return [
        "regions": Array(regions.prefix(max(0, options["max_regions"] as? Int ?? regions.count))),
        "note":
          "Icon candidates and rectangles are visual candidates, not recognized or verified controls.",
      ]
    default: throw ToolError("unsupported capture operation: \(name)")
    }
  }
  private func frame(of args: [String: Any]) -> (String, Frame)? {
    let pid = args["pid"] as? Int
    let window = args["window_id"] as? Int
    return frames.first { $0.value.pid == pid && $0.value.window == window }
      .map { ($0.key, $0.value) }
  }

  /// A position in the window's points. `point` is in the pixels of its latest screenshot, or
  /// already in window points when it has none.
  func point(_ args: [String: Any], _ point: CGPoint) throws -> CGPoint {
    let fromZoom = args["from_zoom"] as? Bool == true
    let found = frame(of: args)
    if let id = args["capture_id"] as? String, id != found?.0 {
      throw ToolError("That capture_id is not this window's latest screenshot. Leave capture_id out.")
    }
    guard let (id, frame) = found else {
      if fromZoom { throw ToolError("Screenshot and zoom this window before using from_zoom") }
      return point
    }
    if let wid = frame.window {
      guard let info = windowInfo(CGWindowID(wid)), info.pid == frame.pid,
        info.frame.size == frame.size
      else { throw ToolError("The window was closed or resized. Screenshot it again.") }
    }
    var p = point
    if fromZoom {
      guard let (zoomID, rect, pixels) = zoomFrame, zoomID == id else {
        throw ToolError("zoom_context_missing")
      }
      p = CGPoint(
        x: rect.minX + p.x * rect.width / pixels.width,
        y: rect.minY + p.y * rect.height / pixels.height)
    }
    guard p.x >= 0, p.y >= 0, p.x < frame.pixels.width, p.y < frame.pixels.height else {
      throw ToolError(
        "(\(Int(point.x)), \(Int(point.y))) is outside this window's latest screenshot. "
          + "Use its pixels: \(Int(frame.pixels.width))x\(Int(frame.pixels.height)).")
    }
    return CGPoint(
      x: p.x * frame.size.width / frame.pixels.width,
      y: p.y * frame.size.height / frame.pixels.height)
  }
}
