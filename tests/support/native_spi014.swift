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

func findLast(_ element: AXUIElement, _ label: String) -> AXUIElement? {
    for child in (attr(element, kAXChildrenAttribute) as? [AXUIElement] ?? []).reversed() {
        if let match = findLast(child, label) { return match }
    }
    if [kAXValueAttribute, kAXTitleAttribute, kAXDescriptionAttribute].contains(where: {
        (attr(element, $0) as? String) == label
    }) { return element }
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
} else if action == "resume" {
    // Real public keyboard shortcut: preserve the draft while opening discovery.
    NSRunningApplication(processIdentifier: pid)?.activate(options: [])
    Thread.sleep(forTimeInterval: 0.1)
    for down in [true, false] {
        let event = CGEvent(keyboardEventSource: nil, virtualKey: 31, keyDown: down)!
        event.flags = [.maskCommand, .maskShift]
        event.post(tap: .cghidEventTap)
        Thread.sleep(forTimeInterval: 0.1)
    }
} else if action == "scroll" || action == "bounds" || action == "bounds-last" {
    let parts = argument.components(separatedBy: "\t")
    guard let element = (action == "bounds-last" ? findLast(app, parts[0]) : find(app, parts[0])),
          let position = attr(element, kAXPositionAttribute),
          let size = attr(element, kAXSizeAttribute) else {
        fatalError("No accessible scroll/bounds target: \(parts[0])")
    }
    var origin = CGPoint.zero
    var dimensions = CGSize.zero
    AXValueGetValue(position as! AXValue, .cgPoint, &origin)
    AXValueGetValue(size as! AXValue, .cgSize, &dimensions)
    if action == "bounds" || action == "bounds-last" {
        print("[\(origin.x),\(origin.y),\(dimensions.width),\(dimensions.height)]")
    } else {
        let point = CGPoint(x: parts[0] == "Chat transcript" ? origin.x + 2 : origin.x + dimensions.width / 2, y: origin.y + dimensions.height / 2)
        CGEvent(mouseEventSource: nil, mouseType: .mouseMoved,
                mouseCursorPosition: point, mouseButton: .left)?.post(tap: .cghidEventTap)
        Thread.sleep(forTimeInterval: 0.1)
        CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1,
                wheel1: Int32(parts[1])!, wheel2: 0, wheel3: 0)?.post(tap: .cghidEventTap)
        Thread.sleep(forTimeInterval: 0.2)
    }
} else if action == "expanded" {
    guard let element = find(app, argument) else { fatalError("No disclosure: \(argument)") }
    if let expanded = attr(element, kAXExpandedAttribute) as? NSNumber {
        print(expanded.boolValue ? "true" : "false")
    } else { print("unavailable") }
} else if action == "terminate" {
    // Same AppKit termination request as Dock Quit, targeted only at this PID.
    guard NSRunningApplication(processIdentifier: pid)?.terminate() == true else {
        fatalError("Native app termination request failed")
    }
} else if action == "close" {
    guard let windows = attr(app, kAXWindowsAttribute) as? [AXUIElement],
          let window = windows.first, let button = attr(window, kAXCloseButtonAttribute) else {
        fatalError("No owned close button")
    }
    // A physical close-button click avoids an AXPress reply race when the
    // target exits before Accessibility can return its result. Tests still
    // assert the app exit code and owned-child reaping independently.
    if argument != "ax" {
        let element = button as! AXUIElement
        let position = attr(element, kAXPositionAttribute) as! AXValue
        let size = attr(element, kAXSizeAttribute) as! AXValue
        var origin = CGPoint.zero
        var dimensions = CGSize.zero
        AXValueGetValue(position, .cgPoint, &origin)
        AXValueGetValue(size, .cgSize, &dimensions)
        let point = CGPoint(x: origin.x + dimensions.width / 2, y: origin.y + dimensions.height / 2)
        for type in [CGEventType.leftMouseDown, .leftMouseUp] {
            CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: point,
                    mouseButton: .left)?.post(tap: .cghidEventTap)
            Thread.sleep(forTimeInterval: 0.1)
        }
    } else {
        guard AXUIElementPerformAction(button as! AXUIElement, kAXPressAction as CFString) == .success else {
            fatalError("Native window close failed")
        }
    }
} else if action == "tree" || action == "window-tree" {
    func walk(_ element: AXUIElement) {
        for key in [kAXValueAttribute, kAXTitleAttribute, kAXDescriptionAttribute] {
            if let text = attr(element, key) as? String { print(text) }
        }
        for child in (attr(element, kAXChildrenAttribute) as? [AXUIElement] ?? []) { walk(child) }
    }
    if action == "window-tree" {
        // Exclude the system menubar/recent-items from fixture evidence.
        for window in (attr(app, kAXWindowsAttribute) as? [AXUIElement] ?? []) { walk(window) }
    } else if argument.isEmpty {
        walk(app)
    } else {
        guard let target = find(app, argument) else {
            fatalError("No accessible subtree: \(argument)")
        }
        walk(target)
    }
}
