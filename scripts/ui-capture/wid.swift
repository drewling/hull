import CoreGraphics
import Foundation

func fail(_ message: String) -> Never {
  fputs("wid: \(message)\n", stderr)
  exit(2)
}

guard CommandLine.arguments.count == 2,
  let pid = Int32(CommandLine.arguments[1]), pid > 0
else {
  fail("usage: wid <pid>")
}

guard let list = CGWindowListCopyWindowInfo([.optionAll], kCGNullWindowID) as? [[String: Any]] else {
  fail("could not read the window list")
}

for window in list where
  (window[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value == pid
  && (window[kCGWindowLayer as String] as? NSNumber)?.intValue == 0
{
  guard let number = window[kCGWindowNumber as String] as? NSNumber,
    let bounds = window[kCGWindowBounds as String] as? [String: Any],
    let x = bounds["X"] as? NSNumber,
    let y = bounds["Y"] as? NSNumber,
    let width = bounds["Width"] as? NSNumber,
    let height = bounds["Height"] as? NSNumber
  else {
    fail("window for pid \(pid) has incomplete bounds")
  }
  print("\(number.intValue) \(x.doubleValue) \(y.doubleValue) \(width.doubleValue) \(height.doubleValue)")
}
