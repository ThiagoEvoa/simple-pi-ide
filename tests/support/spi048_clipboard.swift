// SPI-048 disposable external AppKit scratch field and pasteboard observer.
// This is not linked into the IDE. Preserve all original pasteboard types.
import AppKit

let arguments = CommandLine.arguments
let operation = arguments[1]
let path = arguments.count > 2 ? arguments[2] : ""
let board = NSPasteboard.general
if operation == "snapshot" {
    let items = (board.pasteboardItems ?? []).map { item in
        Dictionary(uniqueKeysWithValues: item.types.compactMap { type -> (String, String)? in
            guard let data = item.data(forType: type) else { return nil }
            return (type.rawValue, data.base64EncodedString())
        })
    }
    let data = try JSONSerialization.data(withJSONObject: ["changeCount": board.changeCount, "items": items], options: [.sortedKeys])
    FileHandle.standardOutput.write(data)
} else if operation == "restore" {
    let saved = try JSONSerialization.jsonObject(with: Data(contentsOf: URL(fileURLWithPath: path))) as! [String: Any]
    let items = (saved["items"] as! [[String: String]]).map { types -> NSPasteboardItem in
        let item = NSPasteboardItem()
        for (type, encoded) in types {
            item.setData(Data(base64Encoded: encoded)!, forType: NSPasteboard.PasteboardType(type))
        }
        return item
    }
    board.clearContents()
    if !items.isEmpty { board.writeObjects(items) }
} else if operation == "scratch" {
    final class Observer: NSObject, NSTextViewDelegate {
        let output: String
        init(_ output: String) { self.output = output }
        func textDidChange(_ notification: Notification) {
            let view = notification.object as! NSTextView
            try! view.string.write(toFile: output, atomically: true, encoding: .utf8)
        }
    }
    let app = NSApplication.shared
    app.setActivationPolicy(.regular)
    let menu = NSMenu()
    let editItem = NSMenuItem(title: "Edit", action: nil, keyEquivalent: "")
    let edit = NSMenu(title: "Edit")
    edit.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
    edit.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
    editItem.submenu = edit
    menu.addItem(editItem)
    app.mainMenu = menu
    let window = NSWindow(contentRect: NSRect(x: 150, y: 180, width: 600, height: 280),
                          styleMask: [.titled, .closable], backing: .buffered, defer: false)
    window.title = "SPI048 disposable paste scratch"
    let view = NSTextView(frame: NSRect(x: 0, y: 0, width: 600, height: 280))
    view.isRichText = false
    view.setAccessibilityLabel("SPI048 scratch field")
    let observer = Observer(path)
    view.delegate = observer
    window.contentView = view
    window.makeKeyAndOrderFront(nil)
    window.makeFirstResponder(view)
    app.activate(ignoringOtherApps: true)
    try "".write(toFile: path, atomically: true, encoding: .utf8)
    withExtendedLifetime(observer) { app.run() }
} else {
    fatalError("unknown operation")
}
