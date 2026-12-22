import AppKit
import ScreenCaptureKit
import Vision

final class Capture {
    private struct Frame { let image: CGImage; let pid: Int?; let window: Int?; let size: CGSize }
    private var frames: [String: Frame] = [:]
    private var latest: String?
    private var zoomFrame: (String, CGRect)?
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
    func call(_ name: String, _ args: [String: Any]) throws -> [String: Any] {
        switch name {
        case "get_screen_size":
            let d = CGMainDisplayID(), b = CGDisplayBounds(d)
            return ["width": b.width, "height": b.height, "scale_factor": CGFloat(CGDisplayPixelsWide(d)) / b.width]
        case "get_window_state", "get_desktop_state":
            let pid = args["pid"] as? Int, wid = args["window_id"] as? Int
            let isWindow = name == "get_window_state"
            if isWindow && (pid == nil || wid == nil) { throw ToolError("pid and window_id are required") }
            let content = try wait { try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false) }
            let filter: SCContentFilter
            let size: CGSize
            if isWindow {
                guard let window = content.windows.first(where: { Int($0.windowID) == wid! }) else { throw ToolError("window_id_not_found") }
                guard Int(window.owningApplication?.processID ?? -1) == pid else { throw ToolError("window_owner_pid_mismatch") }
                filter = SCContentFilter(desktopIndependentWindow: window); size = window.frame.size
            } else {
                guard let display = content.displays.first(where: { $0.displayID == CGMainDisplayID() }) else { throw ToolError("primary display unavailable") }
                filter = SCContentFilter(display: display, excludingWindows: []); size = display.frame.size
            }
            let config = SCStreamConfiguration()
            let scale = CGFloat(CGDisplayPixelsWide(CGMainDisplayID())) / CGDisplayBounds(CGMainDisplayID()).width
            config.width = max(1, Int(size.width * scale)); config.height = max(1, Int(size.height * scale)); config.showsCursor = false
            let image = try wait { try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config) }
            let id = UUID().uuidString
            frames[id] = Frame(image: image, pid: pid, window: wid, size: size); latest = id; zoomFrame = nil
            guard let data = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]) else { throw ToolError("PNG encoding failed") }
            return ["image": data, "capture_id": id, "screenshot_width": image.width, "screenshot_height": image.height, "screen_width": size.width, "screen_height": size.height, "scale_factor": scale]
        case "zoom":
            guard let id = latest, let frame = frames[id], frame.window == args["window_id"] as? Int else { throw ToolError("screenshot_context_missing") }
            guard let x1 = args["x1"] as? Double, let y1 = args["y1"] as? Double, let x2 = args["x2"] as? Double, let y2 = args["y2"] as? Double, x2 > x1, y2 > y1 else { throw ToolError("invalid zoom bounds") }
            let rect = CGRect(x: x1, y: y1, width: x2-x1, height: y2-y1).insetBy(dx: -(x2-x1)*0.2, dy: -(y2-y1)*0.2).intersection(CGRect(x: 0, y: 0, width: frame.image.width, height: frame.image.height)).integral
            guard !rect.isEmpty, let image = frame.image.cropping(to: rect), let data = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]) else { throw ToolError("zoom region is outside screenshot") }
            zoomFrame = (id, rect)
            return ["image": data, "width": image.width, "height": image.height]
        case "parse_visual_regions":
            guard let id = args["capture_id"] as? String, let frame = frames[id] else { throw ToolError("capture_id not found") }
            let options = args["options"] as? [String: Any] ?? [:]
            if let kinds = options["kinds"] as? [String], kinds.contains("icon") { throw ToolError("icon recognition is unavailable") }
            let request = VNRecognizeTextRequest(); request.recognitionLevel = .accurate
            try VNImageRequestHandler(cgImage: frame.image).perform([request])
            let regions: [[String: Any]] = (request.results ?? []).enumerated().compactMap { index, observation in
                guard let text = observation.topCandidates(1).first, text.confidence >= (options["min_confidence"] as? Float ?? 0) else { return nil }
                let r = observation.boundingBox
                return ["id": "\(index)", "kind": "text", "text": text.string, "confidence": text.confidence, "interactive": false, "bounds": ["x": Int(r.minX * CGFloat(frame.image.width)), "y": Int((1-r.maxY) * CGFloat(frame.image.height)), "width": Int(r.width * CGFloat(frame.image.width)), "height": Int(r.height * CGFloat(frame.image.height))]]
            }
            return ["regions": Array(regions.prefix(options["max_regions"] as? Int ?? regions.count))]
        default: throw ToolError("unsupported capture operation: \(name)")
        }
    }
    func point(_ args: [String: Any], _ point: CGPoint) throws -> CGPoint {
        let id = args["capture_id"] as? String ?? latest
        guard let id, let frame = frames[id] else { throw ToolError("screenshot_context_missing") }
        guard frame.window == args["window_id"] as? Int, frame.pid == args["pid"] as? Int else { throw ToolError("capture does not match target") }
        var p = point
        if args["from_zoom"] as? Bool == true {
            guard let (zoomID, rect) = zoomFrame, zoomID == id else { throw ToolError("zoom_context_missing") }
            p = CGPoint(x: rect.minX + p.x, y: rect.minY + p.y)
        }
        guard p.x >= 0, p.y >= 0, p.x < CGFloat(frame.image.width), p.y < CGFloat(frame.image.height) else { throw ToolError("point outside capture") }
        return CGPoint(x: p.x * frame.size.width / CGFloat(frame.image.width), y: p.y * frame.size.height / CGFloat(frame.image.height))
    }
}
