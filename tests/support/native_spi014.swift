// Opt-in macOS fixture: targets only the PID passed by native_spi014.py.
import AppKit
import ApplicationServices

let pid = pid_t(CommandLine.arguments[1])!
let action = CommandLine.arguments[2]
let argument = CommandLine.arguments.count > 3 ? CommandLine.arguments[3] : ""
guard AXIsProcessTrusted() else {
    fatalError("Enable Accessibility permission for the test terminal")
}
let app = AXUIElementCreateApplication(pid)

func attr(_ element: AXUIElement, _ key: String) -> CFTypeRef? {
    var value: CFTypeRef?
    AXUIElementCopyAttributeValue(element, key as CFString, &value)
    return value
}

func find(_ element: AXUIElement, _ label: String) -> AXUIElement? {
    if [kAXValueAttribute, kAXTitleAttribute, kAXDescriptionAttribute].contains(where: {
        (attr(element, $0) as? String) == label
    }) {
        return element
    }
    for child in (attr(element, kAXChildrenAttribute) as? [AXUIElement] ?? []) {
        if let match = find(child, label) { return match }
    }
    return nil
}

if action == "click" {
    NSRunningApplication(processIdentifier: pid)?.activate(options: [])
    Thread.sleep(forTimeInterval: 0.1)
    guard let element = find(app, argument),
          let position = attr(element, kAXPositionAttribute),
          let size = attr(element, kAXSizeAttribute) else {
        fatalError("No accessible target: \(argument)")
    }
    var origin = CGPoint.zero
    var dimensions = CGSize.zero
    AXValueGetValue(position as! AXValue, .cgPoint, &origin)
    AXValueGetValue(size as! AXValue, .cgSize, &dimensions)
    let point = CGPoint(x: origin.x + dimensions.width / 2, y: origin.y + dimensions.height / 2)
    CGEvent(mouseEventSource: nil, mouseType: .mouseMoved,
            mouseCursorPosition: point, mouseButton: .left)?.post(tap: .cghidEventTap)
    Thread.sleep(forTimeInterval: 0.1)
    for type in [CGEventType.leftMouseDown, .leftMouseUp] {
        let event = CGEvent(mouseEventSource: nil, mouseType: type,
                            mouseCursorPosition: point, mouseButton: .left)!
        event.setIntegerValueField(.mouseEventClickState, value: 1)
        event.post(tap: .cghidEventTap)
        Thread.sleep(forTimeInterval: 0.15)
    }
} else if action == "close" {
    guard let windows = attr(app, kAXWindowsAttribute) as? [AXUIElement],
          let window = windows.first, let button = attr(window, kAXCloseButtonAttribute) else {
        fatalError("No owned close button")
    }
    guard AXUIElementPerformAction(button as! AXUIElement, kAXPressAction as CFString) == .success else {
        fatalError("Native window close failed")
    }
} else if action == "tree" {
    func walk(_ element: AXUIElement) {
        for key in [kAXValueAttribute, kAXTitleAttribute, kAXDescriptionAttribute] {
            if let text = attr(element, key) as? String { print(text) }
        }
        for child in (attr(element, kAXChildrenAttribute) as? [AXUIElement] ?? []) { walk(child) }
    }
    walk(app)
}
