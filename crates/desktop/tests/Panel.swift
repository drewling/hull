import AppKit

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let window = NSWindow(
  contentRect: NSRect(x: 60, y: 80, width: 480, height: 145),
  styleMask: [.titled, .resizable], backing: .buffered, defer: false)
window.title = "Hull desktop fixture"
let label = NSTextField(labelWithString: "Ready")
label.frame = NSRect(x: 32, y: 90, width: 408, height: 30)
window.contentView?.addSubview(label)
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
  button.frame = NSRect(x: 16 + index * 112, y: 24, width: 108, height: 44)
  window.contentView?.addSubview(button)
}
window.orderFrontRegardless()
FileHandle.standardOutput.write(Data("\(window.windowNumber)\n".utf8))
app.run()
