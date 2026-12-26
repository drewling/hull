import AppKit

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let window = NSWindow(
  contentRect: NSRect(x: 60, y: 80, width: 480, height: 190),
  styleMask: [.titled, .resizable], backing: .buffered, defer: false)
window.title = "Hull desktop fixture"
let label = NSTextField(labelWithString: "Ready")
label.frame = NSRect(x: 32, y: 145, width: 408, height: 30)
window.contentView?.addSubview(label)
let pacedText = NSTextField(string: "")
pacedText.placeholderString = "Paced text"
pacedText.setAccessibilityLabel("Paced text")
pacedText.frame = NSRect(x: 16, y: 82, width: 280, height: 28)
window.contentView?.addSubview(pacedText)
final class FixtureShape: NSView {
  let icon: Bool
  init(frame: NSRect, icon: Bool) { self.icon = icon; super.init(frame: frame) }
  required init?(coder: NSCoder) { nil }
  override func draw(_ dirtyRect: NSRect) {
    NSColor.black.setStroke()
    if icon {
      NSBezierPath(ovalIn: bounds.insetBy(dx: 3, dy: 3)).stroke()
      NSBezierPath(ovalIn: bounds.insetBy(dx: 14, dy: 14)).stroke()
    } else {
      NSBezierPath(rect: bounds.insetBy(dx: 3, dy: 3)).stroke()
    }
  }
}
window.contentView?.addSubview(FixtureShape(frame: NSRect(x: 324, y: 78, width: 44, height: 44), icon: true))
window.contentView?.addSubview(FixtureShape(frame: NSRect(x: 400, y: 78, width: 44, height: 44), icon: false))
final class Actions: NSObject {
  @objc func save() { FileHandle.standardOutput.write(Data("Saved\n".utf8)) }
  @objc func choose(_ sender: NSButton) {
    label.stringValue = sender.title
    FileHandle.standardOutput.write(Data((sender.title + "\n").utf8))
  }
}
let actions = Actions()
let bar = NSMenu()
let file = NSMenu(title: "File")
bar.addItem(withTitle: "Fixture", action: nil, keyEquivalent: "").submenu = NSMenu(title: "Fixture")
bar.addItem(withTitle: "File", action: nil, keyEquivalent: "").submenu = file
file.addItem(withTitle: "Save As…", action: #selector(Actions.save), keyEquivalent: "").target = actions
app.mainMenu = bar
for (index, name) in ["Oak", "Pear", "Elm", "Clear"].enumerated() {
  let button = NSButton(title: name, target: actions, action: #selector(Actions.choose(_:)))
  button.frame = NSRect(x: 16 + index * 112, y: 20, width: 108, height: 44)
  window.contentView?.addSubview(button)
}
window.orderFrontRegardless()
FileHandle.standardOutput.write(Data("\(window.windowNumber)\n".utf8))
// A new process can come up in front with the field already editing, so whatever a person is
// typing would land in it ahead of the test's own text.
DispatchQueue.main.async { app.deactivate() }
app.run()
