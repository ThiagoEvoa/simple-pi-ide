// Opt-in macOS fixture: SPI-050 keyboard-journey support. Targets only the
// PID passed by native_spi050.py. Reads the focused accessibility element and
// inventories labeled controls; no input synthesis (osascript owns keys), no
// mouse input, no credentials, no personal state.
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

func text(_ element: AXUIElement, _ key: String) -> String {
    guard let value = attr(element, key) else { return "" }
    if let string = value as? String { return string }
    if let number = value as? NSNumber { return number.stringValue }
    return ""
}

func find(_ element: AXUIElement, _ label: String) -> AXUIElement? {
    if [kAXValueAttribute, kAXTitleAttribute, kAXDescriptionAttribute].contains(where: {
        text(element, $0) == label
    }) {
        return element
    }
    for child in (attr(element, kAXChildrenAttribute) as? [AXUIElement] ?? []) {
        if let match = find(child, label) { return match }
    }
    return nil
}

if action == "window-id" {
    let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
    guard let window = windows.first(where: {
        ($0[kCGWindowOwnerPID as String] as? Int) == Int(pid) &&
        ($0[kCGWindowLayer as String] as? Int) == 0
    }), let number = window[kCGWindowNumber as String] as? Int else {
        fatalError("No on-screen window for owned PID")
    }
    print(number)
} else if action == "focus" {
    // Print the focused element's role/identifier/labels, or "none".
    var value: CFTypeRef?
    AXUIElementCopyAttributeValue(app, kAXFocusedUIElementAttribute as CFString, &value)
    guard let element = value as! AXUIElement? else {
        print("none")
        exit(0)
    }
    let role = text(element, kAXRoleAttribute)
    let identifier = text(element, kAXIdentifierAttribute)
    let title = text(element, kAXTitleAttribute)
    let description = text(element, kAXDescriptionAttribute)
    let val = text(element, kAXValueAttribute)
    print("\(role) | id=\(identifier) | title=\(title) | desc=\(description) | value=\(val.prefix(120))")
} else if action == "describe" {
    // Report whether a labeled control exists and how it is exposed.
    // Walk windows (not the app element) to match the window-tree walk.
    for window in (attr(app, kAXWindowsAttribute) as? [AXUIElement] ?? []) {
        if let element = find(window, argument) {
            let role = text(element, kAXRoleAttribute)
            let identifier = text(element, kAXIdentifierAttribute)
            let subrole = text(element, kAXSubroleAttribute)
            print("FOUND role=\(role) subrole=\(subrole) id=\(identifier)")
            exit(0)
        }
    }
    print("MISSING")
} else {
    fatalError("Unknown action: \(action)")
}