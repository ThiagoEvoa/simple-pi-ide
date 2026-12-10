// Native rendered regression for SPI-013 / SE-5. The GPUI test backend does
// not expose glyph colors. Run against an own-window, shadow-free screenshot
// captured with `screencapture -o -l<window-id> file.png` and explicit label bounds:
// swift tests/support/assert_native_text_contrast.swift file.png x y w h backgroundHex
// Bounds are in screenshot pixels, not screen coordinates. A label-only region
// must contain at least 30 painted pixels at WCAG normal-text contrast (4.5:1).
// This complements, not replaces, inspection of the complete native window.
import AppKit

let args = CommandLine.arguments
guard args.count == 7,
       let data = try? Data(contentsOf: URL(fileURLWithPath: args[1])),
       let image = NSBitmapImageRep(data: data),
       let x = Int(args[2]), let y = Int(args[3]),
       let width = Int(args[4]), let height = Int(args[5]),
       let background = UInt32(args[6], radix: 16),
       x >= 0, y >= 0, width > 0, height > 0,
       x + width <= image.pixelsWide, y + height <= image.pixelsHigh else {
    fatalError("Expected screenshot, pixel x/y/w/h, six-digit background hex")
}
func linear(_ value: Double) -> Double {
    value <= 0.04045 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4)
}
func luminance(_ r: Double, _ g: Double, _ b: Double) -> Double {
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}
let backgroundLuminance = luminance(
    Double((background >> 16) & 255) / 255,
    Double((background >> 8) & 255) / 255,
    Double(background & 255) / 255)
var contrastingPixels = 0
var peakContrast = 1.0
for row in y..<(y + height) {
    for col in x..<(x + width) {
        guard let color = image.colorAt(x: col, y: row)?.usingColorSpace(.sRGB) else {
            fatalError("Cannot read sRGB screenshot pixel")
        }
        let light = luminance(color.redComponent, color.greenComponent, color.blueComponent)
        let ratio = (max(light, backgroundLuminance) + 0.05) / (min(light, backgroundLuminance) + 0.05)
        peakContrast = max(peakContrast, ratio)
        if ratio >= 4.5 { contrastingPixels += 1 }
    }
}
print("contrasting pixels: \(contrastingPixels), peak contrast: \(peakContrast)")
if contrastingPixels < 30 {
    fputs("Required label is not visibly readable at 4.5:1 contrast\n", stderr)
    exit(1)
}
