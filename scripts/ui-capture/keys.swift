// Post key events to one pid without activating it.
// usage: keys <pid> <token>...   tokens: cmd+k, down, up, enter, esc, bs, text:<string>, sleep:<ms>
import CoreGraphics
import Foundation

let pid = pid_t(CommandLine.arguments[1])!
let codes: [String: CGKeyCode] = [
  "k": 40, "down": 125, "up": 126, "enter": 36, "esc": 53, "bs": 51, "pgdn": 121, "pgup": 116, "a": 0, "\\": 42, "tab": 48,
  "1": 18, "2": 19, "3": 20, "n": 45, "t": 17, "o": 31, "p": 35, "j": 38, "i": 34, "g": 5,
]
func post(_ code: CGKeyCode, _ flags: CGEventFlags = [], text: String? = nil) {
  for down in [true, false] {
    let e = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down)!
    e.flags = flags
    if let t = text { let u = Array(t.utf16); e.keyboardSetUnicodeString(stringLength: u.count, unicodeString: u) }
    e.postToPid(pid)
    usleep(30_000)
  }
}
for tok in CommandLine.arguments.dropFirst(2) {
  if tok.hasPrefix("text:") {
    let us: [Character: CGKeyCode] = ["a":0,"s":1,"d":2,"f":3,"h":4,"g":5,"z":6,"x":7,"c":8,"v":9,"b":11,"q":12,"w":13,"e":14,"r":15,"y":16,"t":17,"o":31,"u":32,"i":34,"p":35,"l":37,"j":38,"k":40,"n":45,"m":46," ":49,"-":27,"1":18,"2":19,"3":20,"4":21,"5":23,"6":22,"7":26,"8":28,"9":25,"0":29]
    for ch in tok.dropFirst(5).replacingOccurrences(of: "_", with: " ") { post(us[ch] ?? 0, text: String(ch)) }
  } else if tok.hasPrefix("sleep:") {
    usleep(UInt32(tok.dropFirst(6))! * 1000)
  } else if tok == "enterhold" {
    let d = CGEvent(keyboardEventSource: nil, virtualKey: 36, keyDown: true)!; d.postToPid(pid); usleep(300_000)
    for _ in 0..<6 {
      let r = CGEvent(keyboardEventSource: nil, virtualKey: 36, keyDown: true)!
      r.setIntegerValueField(.keyboardEventAutorepeat, value: 1); r.postToPid(pid); usleep(60_000)
    }
    CGEvent(keyboardEventSource: nil, virtualKey: 36, keyDown: false)!.postToPid(pid)
  } else if tok.hasPrefix("move:") || tok.hasPrefix("click:") {
    // screen points x,y
    let parts = tok.split(separator: ":")[1].split(separator: ",").map { Double($0)! }
    let p = CGPoint(x: parts[0], y: parts[1])
    if tok.hasPrefix("move:") {
      CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: p, mouseButton: .left)!.postToPid(pid)
    } else {
      CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: p, mouseButton: .left)!.postToPid(pid)
      usleep(50_000)
      CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: p, mouseButton: .left)!.postToPid(pid)
    }
  } else if tok.hasPrefix("shift+") {
    post(codes[String(tok.dropFirst(6))]!, .maskShift)
  } else if tok.hasPrefix("cmd+") {
    post(codes[String(tok.dropFirst(4))]!, .maskCommand)
  } else {
    post(codes[tok]!)
  }
  usleep(120_000)
}
