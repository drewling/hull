// Post key events to one pid without activating it.
// usage: keys <pid> <token>...   tokens include cmd+k, cmdshift+v, shift+tab, text:<string>, sleep:<ms>
import CoreGraphics
import Foundation

func fail(_ message: String) -> Never {
  fputs("keys: \(message)\n", stderr)
  exit(2)
}

guard CommandLine.arguments.count >= 2,
  let pidValue = Int32(CommandLine.arguments[1]), pidValue > 0
else {
  fail("usage: keys <pid> <token>...")
}
let pid = pid_t(pidValue)
let codes: [String: CGKeyCode] = [
  "a": 0, "b": 11, "c": 8, "d": 2, "e": 14, "f": 3, "g": 5, "h": 4, "i": 34,
  "j": 38, "k": 40, "l": 37, "m": 46, "n": 45, "o": 31, "p": 35, "q": 12,
  "r": 15, "s": 1, "t": 17, "u": 32, "v": 9, "w": 13, "x": 7, "y": 16, "z": 6,
  "0": 29, "1": 18, "2": 19, "3": 20, "4": 21, "5": 23, "6": 22, "7": 26, "8": 28, "9": 25,
  "down": 125, "up": 126, "left": 123, "right": 124, "enter": 36, "esc": 53, "bs": 51, "pgdn": 121, "pgup": 116,
  "\\": 42, "tab": 48,
]
func post(_ code: CGKeyCode, _ flags: CGEventFlags = [], text: String? = nil) {
  for down in [true, false] {
    guard let e = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down) else {
      fail("could not create keyboard event")
    }
    e.flags = flags
    if let t = text { let u = Array(t.utf16); e.keyboardSetUnicodeString(stringLength: u.count, unicodeString: u) }
    e.postToPid(pid)
    usleep(30_000)
  }
}
let textCodes: [Character: CGKeyCode] = [
  "a": 0, "b": 11, "c": 8, "d": 2, "e": 14, "f": 3, "g": 5, "h": 4, "i": 34,
  "j": 38, "k": 40, "l": 37, "m": 46, "n": 45, "o": 31, "p": 35, "q": 12,
  "r": 15, "s": 1, "t": 17, "u": 32, "v": 9, "w": 13, "x": 7, "y": 16, "z": 6,
  " ": 49, "-": 27, "0": 29, "1": 18, "2": 19, "3": 20, "4": 21, "5": 23,
  "6": 22, "7": 26, "8": 28, "9": 25,
]
var tokens = Array(CommandLine.arguments.dropFirst(2))
if tokens.first?.hasPrefix("text:") == true, tokens.count > 1 {
  tokens = [tokens.joined(separator: " ")]
}
for tok in tokens {
  if tok.hasPrefix("text:") {
    for ch in tok.dropFirst(5).replacingOccurrences(of: "_", with: " ") {
      guard let code = textCodes[Character(String(ch).lowercased())] else {
        fail("unsupported text character \(ch)")
      }
      post(code, text: String(ch))
    }
  } else if tok.hasPrefix("sleep:") {
    guard let milliseconds = UInt32(tok.dropFirst(6)) else {
      fail("invalid sleep token \(tok)")
    }
    usleep(milliseconds * 1000)
  } else if tok == "enterhold" {
    guard let d = CGEvent(keyboardEventSource: nil, virtualKey: 36, keyDown: true) else {
      fail("could not create keyboard event")
    }
    d.postToPid(pid); usleep(300_000)
    for _ in 0..<6 {
      guard let r = CGEvent(keyboardEventSource: nil, virtualKey: 36, keyDown: true) else {
        fail("could not create keyboard event")
      }
      r.setIntegerValueField(.keyboardEventAutorepeat, value: 1); r.postToPid(pid); usleep(60_000)
    }
    guard let up = CGEvent(keyboardEventSource: nil, virtualKey: 36, keyDown: false) else {
      fail("could not create keyboard event")
    }
    up.postToPid(pid)
  } else if tok.hasPrefix("move:") || tok.hasPrefix("click:") {
    // screen points x,y
    let components = tok.split(separator: ":")
    guard components.count == 2 else { fail("invalid pointer token \(tok)") }
    let values = components[1].split(separator: ",").compactMap { Double($0) }
    guard values.count == 2 else { fail("invalid pointer token \(tok)") }
    let parts = values
    let p = CGPoint(x: parts[0], y: parts[1])
    if tok.hasPrefix("move:") {
      guard let event = CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: p, mouseButton: .left) else {
        fail("could not create pointer event")
      }
      event.postToPid(pid)
    } else {
      guard let down = CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: p, mouseButton: .left) else {
        fail("could not create pointer event")
      }
      down.postToPid(pid)
      usleep(50_000)
      guard let up = CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: p, mouseButton: .left) else {
        fail("could not create pointer event")
      }
      up.postToPid(pid)
    }
  } else if tok.hasPrefix("shift+") {
    let key = String(tok.dropFirst(6))
    guard let code = codes[key] else { fail("unknown token \(tok)") }
    post(code, .maskShift)
  } else if tok.hasPrefix("cmdshift+") {
    let key = String(tok.dropFirst(9))
    guard let code = codes[key] else { fail("unknown token \(tok)") }
    post(code, [.maskCommand, .maskShift])
  } else if tok.hasPrefix("cmd+") {
    let key = String(tok.dropFirst(4))
    guard let code = codes[key] else { fail("unknown token \(tok)") }
    post(code, .maskCommand)
  } else {
    guard let code = codes[tok] else { fail("unknown token \(tok)") }
    post(code)
  }
  usleep(120_000)
}
