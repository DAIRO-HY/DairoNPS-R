import SwiftUI
import UIKit

/**
 * 跟随系统深色/浅色模式自动切换的颜色
 */
extension Color {
    init(light: UInt32, dark: UInt32) {
        self.init(UIColor { trait in
            trait.userInterfaceStyle == .dark ? UIColor(hex: dark) : UIColor(hex: light)
        })
    }
}

extension UIColor {
    convenience init(hex: UInt32, alpha: CGFloat = 1) {
        self.init(
            red: CGFloat((hex >> 16) & 0xFF) / 255,
            green: CGFloat((hex >> 8) & 0xFF) / 255,
            blue: CGFloat(hex & 0xFF) / 255,
            alpha: alpha
        )
    }
}

/**
 * App配色，和后台网站同一套颜色
 */
enum AppColor {
    static let bg = Color(light: 0xF3F6FB, dark: 0x070D18)
    static let card = Color(light: 0xFFFFFF, dark: 0x0D1829)
    static let field = Color(light: 0xF8FAFC, dark: 0x0A1424)
    static let line = Color(light: 0xDFE6F0, dark: 0x1C2C45)
    static let gridLine = Color(light: 0xE6ECF4, dark: 0x16263D)
    static let text = Color(light: 0x0F172A, dark: 0xE6EDF7)
    static let muted = Color(light: 0x56657B, dark: 0x93A4BD)

    //下行(入网)
    static let cyan = Color(light: 0x0E7490, dark: 0x22D3EE)

    //上行(出网)
    static let purple = Color(light: 0x6D28D9, dark: 0xA78BFA)
    static let green = Color(light: 0x047857, dark: 0x34D399)
    static let red = Color(light: 0xDC2626, dark: 0xF87171)
    static let blue = Color(light: 0x2563EB, dark: 0x3B82F6)

    //LOGO底色
    static let brand = Color(UIColor(hex: 0x003D6E))
}

/**
 * 等宽数字字体
 */
extension Font {
    static func mono(_ size: CGFloat, _ weight: Font.Weight = .regular) -> Font {
        .system(size: size, weight: weight, design: .monospaced)
    }
}

/**
 * 背景淡网格
 */
struct GridBackground: View {
    var body: some View {
        GeometryReader { geo in
            Path { path in
                let step: CGFloat = 32
                var x: CGFloat = 0
                while x <= geo.size.width {
                    path.move(to: CGPoint(x: x, y: 0))
                    path.addLine(to: CGPoint(x: x, y: geo.size.height))
                    x += step
                }
                var y: CGFloat = 0
                while y <= geo.size.height {
                    path.move(to: CGPoint(x: 0, y: y))
                    path.addLine(to: CGPoint(x: geo.size.width, y: y))
                    y += step
                }
            }
            .stroke(AppColor.blue.opacity(0.06), lineWidth: 1)
        }
        .background(AppColor.bg)
        .ignoresSafeArea()
        .allowsHitTesting(false)
    }
}

/**
 * LOGO：深蓝底+白色盾牌
 */
struct LogoMark: View {
    var size: CGFloat
    var radius: CGFloat
    var body: some View {
        Image("logo")
            .resizable()
            .interpolation(.high)
            .frame(width: size, height: size)
            .clipShape(RoundedRectangle(cornerRadius: radius, style: .continuous))
            .accessibilityHidden(true)
    }
}

/**
 * 卡片容器
 */
struct CardView<Content: View>: View {
    var spacing: CGFloat = 14
    var padding: CGFloat = 18
    @ViewBuilder var content: () -> Content
    var body: some View {
        VStack(alignment: .leading, spacing: spacing) {
            content()
        }
        .padding(padding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(AppColor.card)
        .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).stroke(AppColor.line, lineWidth: 1))
    }
}

/**
 * 卡片标题
 */
struct CardTitle<Trailing: View>: View {
    let title: String
    @ViewBuilder var trailing: () -> Trailing
    var body: some View {
        HStack {
            Text(title).font(.system(size: 15, weight: .semibold)).foregroundColor(AppColor.text)
            Spacer()
            trailing()
        }
    }
}

extension CardTitle where Trailing == EmptyView {
    init(_ title: String) {
        self.title = title
        self.trailing = { EmptyView() }
    }
}

/**
 * 把"1.24MB"这样的字符串拆成数字和单位
 */
func splitSize(_ text: String) -> (String, String) {
    let idx = text.firstIndex { !($0.isNumber || $0 == ".") } ?? text.endIndex
    return (String(text[..<idx]), String(text[idx...]))
}
