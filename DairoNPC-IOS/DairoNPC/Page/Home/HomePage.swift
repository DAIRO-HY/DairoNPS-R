import SwiftUI

struct HomePage: View {
    @StateObject private var vm = HomeViewModel()

    //是否显示秘钥
    @State private var showKey = false

    @Environment(\.horizontalSizeClass) private var sizeClass

    /// iPad等宽屏: 两栏布局,网速曲线拉高填满屏幕;iPhone和iPad分屏的窄窗口: 单栏
    private var isWide: Bool { self.sizeClass == .regular }

    /// 宽屏时内容的最大宽度
    private var maxContentWidth: CGFloat { self.isWide ? 980 : 640 }

    var body: some View {
        GeometryReader { geo in
            ScrollView {
                Group {
                    if self.isWide {
                        self.wideLayout()
                            //内容不够一屏时撑满一屏(网速曲线拉高),否则下半屏是空的
                            .frame(minHeight: max(geo.size.height - 12 - 28, 0), alignment: .top)
                            .padding(.horizontal, 28)
                            .padding(.top, 12)
                            .padding(.bottom, 28)
                    } else {
                        self.compactLayout()
                            .padding(.horizontal, 16)
                            .padding(.top, 4)
                            .padding(.bottom, 32)
                    }
                }
                .frame(maxWidth: self.maxContentWidth)
                .frame(maxWidth: .infinity)
            }
        }
        .background(GridBackground())
        .safeAreaInset(edge: .top, spacing: 0) {
            self.topBar()
        }
        .onAppear {
            self.vm.loopGetStatus()
        }
        .onDisappear {
            self.vm.cancelLoopGetStatus()
        }
    }

    /**
     * 单栏布局(iPhone)
     */
    private func compactLayout() -> some View {
        VStack(spacing: 14) {
            self.statusView()
            self.speedView()
            self.dataSizeView()
            self.connectCountView()
            self.infoView()
        }
    }

    /**
     * 宽屏布局(iPad)
     */
    private func wideLayout() -> some View {
        VStack(spacing: 18) {
            self.statusView()
            self.speedView()
            HStack(alignment: .top, spacing: 18) {
                self.dataSizeView()
                self.connectCountView()
            }
            self.infoView()
        }
    }

    /**
     * 顶部栏
     */
    private func topBar() -> some View {
        HStack(spacing: 10) {
            LogoMark(size: 34, radius: 9)
            Text("DairoNPC")
                .font(.system(size: 18, weight: .bold))
                .foregroundColor(AppColor.text)
            Spacer()
            Button(action: self.vm.onResetClick) {
                Image(systemName: "gearshape")
                    .font(.system(size: 18))
                    .foregroundColor(AppColor.muted)
                    .frame(width: 44, height: 44)
                    .background(AppColor.card)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(AppColor.line, lineWidth: 1))
            }
            .accessibilityLabel("设置")
        }
        .padding(.horizontal, self.isWide ? 28 : 16)
        .padding(.vertical, 8)
        .frame(maxWidth: self.maxContentWidth)
        .frame(maxWidth: .infinity)
        .background(AppColor.bg.opacity(0.94).ignoresSafeArea(edges: .top))
    }

    /**
     * 连接状态
     */
    private func statusView() -> some View {
        let connState = self.vm.state.connState
        let color: Color
        let label: String
        var message = self.vm.state.npcStatus.connectMsg
        switch connState {
        case .connected:
            color = AppColor.green
            label = "已连接"
            if message.isEmpty { message = "与服务端通信正常" }
        case .disconnected:
            color = AppColor.red
            label = "未连接"
            if message.isEmpty { message = "正在尝试连接服务端" }
        case .stopped:
            color = AppColor.muted
            label = "未启动"
            message = "点击下方按钮启动连接"
        }
        let setting = self.vm.state.npcSetting
        let info = HStack(spacing: 18) {
            StatusRing(color: color, breathing: connState == .connected)
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 8) {
                    Circle().fill(color).frame(width: 9, height: 9)
                    Text(label).font(.system(size: 24, weight: .bold)).foregroundColor(color)
                }
                Text(message)
                    .font(.system(size: 13))
                    .foregroundColor(AppColor.muted)
                    .lineLimit(2)
                Text("\(setting.host):\(setting.tcpPort)")
                    .font(.mono(13))
                    .foregroundColor(AppColor.text)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            .accessibilityElement(children: .combine)
        }
        return CardView(spacing: 18, padding: 20) {
            if self.isWide {
                //宽屏: 按钮放在右侧
                HStack(spacing: 18) {
                    info
                    Spacer(minLength: 0)
                    self.powerButton().frame(width: 220)
                }
            } else {
                info
                self.powerButton()
            }
        }
    }

    /**
     * 启动/断开连接按钮
     */
    private func powerButton() -> some View {
        Button(action: self.vm.onOpenNpcClick) {
            HStack(spacing: 8) {
                Image(systemName: "power")
                Text(self.vm.state.isOpened ? "断开连接" : "启动连接")
            }
            .font(.system(size: 16, weight: .semibold))
            .frame(maxWidth: .infinity, minHeight: 48)
            .foregroundColor(self.vm.state.isOpened ? AppColor.red : .white)
            .background(self.vm.state.isOpened ? Color.clear : AppColor.blue)
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .stroke(self.vm.state.isOpened ? AppColor.red : Color.clear, lineWidth: 1)
            )
        }
    }

    /**
     * 实时网速
     */
    private func speedView() -> some View {
        CardView {
            CardTitle(title: "实时网速") {
                HStack(spacing: 12) {
                    self.legend(AppColor.purple, "上行")
                    self.legend(AppColor.cyan, "下行")
                }
            }
            HStack(spacing: 12) {
                self.speedValue("arrow.up", AppColor.purple, "上行", self.vm.state.upSpeed)
                self.speedValue("arrow.down", AppColor.cyan, "下行", self.vm.state.downSpeed)
            }
            SpeedChart(upList: self.vm.state.upSpeedHistory, downList: self.vm.state.downSpeedHistory)
                //宽屏时拉高,填满屏幕剩余的高度
                .frame(minHeight: self.isWide ? 220 : 96, maxHeight: self.isWide ? .infinity : 96)
                .accessibilityHidden(true)
            HStack {
                Text("60 秒前")
                Spacer()
                Text("现在")
            }
            .font(.mono(11))
            .foregroundColor(AppColor.muted)
        }
    }

    private func legend(_ color: Color, _ text: String) -> some View {
        HStack(spacing: 5) {
            RoundedRectangle(cornerRadius: 2).fill(color).frame(width: 8, height: 8)
            Text(text).font(.system(size: 12)).foregroundColor(AppColor.muted)
        }
    }

    private func speedValue(_ icon: String, _ color: Color, _ title: String, _ speed: Int64) -> some View {
        let (num, unit) = splitSize(speed.readableSize)
        return VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 4) {
                Image(systemName: icon).font(.system(size: 11, weight: .semibold)).foregroundColor(color)
                Text(title).font(.system(size: 12)).foregroundColor(AppColor.muted)
            }
            HStack(alignment: .firstTextBaseline, spacing: 4) {
                Text(num).font(.mono(20, .semibold)).foregroundColor(AppColor.text)
                Text(unit + "/s").font(.mono(12)).foregroundColor(AppColor.muted)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }

    /**
     * 累计流量
     */
    private func dataSizeView() -> some View {
        CardView {
            CardTitle("累计流量")
            HStack(spacing: 10) {
                StatTile(icon: "arrow.up", color: AppColor.purple, title: "上行", text: self.vm.state.npcStatus.upLen.readableSize)
                StatTile(icon: "arrow.down", color: AppColor.cyan, title: "下行", text: self.vm.state.npcStatus.downLen.readableSize)
            }
        }
    }

    /**
     * 连接数量
     */
    private func connectCountView() -> some View {
        CardView {
            CardTitle("连接")
            HStack(spacing: 10) {
                StatTile(icon: "link", color: AppColor.blue, title: "桥接数", text: String(self.vm.state.npcStatus.bridgeCount))
                StatTile(icon: "square.stack.3d.up", color: AppColor.blue, title: "连接池", text: String(self.vm.state.npcStatus.poolCount))
            }
        }
    }

    /**
     * 客户端信息
     */
    private func infoView() -> some View {
        CardView(spacing: 10) {
            CardTitle("客户端信息")
            VStack(spacing: 6) {
                self.infoRow("NPC 版本", self.vm.state.npcInfo.version)
                self.infoRow("客户端 ID", String(self.vm.state.npcStatus.clientId))
                HStack {
                    Text("连接秘钥").font(.system(size: 14)).foregroundColor(AppColor.muted)
                    Spacer()
                    Text(self.showKey ? self.vm.state.npcSetting.key : "••••••••••••")
                        .font(.mono(14))
                        .foregroundColor(AppColor.text)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .textSelection(.enabled)
                    Button {
                        self.showKey.toggle()
                    } label: {
                        Image(systemName: self.showKey ? "eye.slash" : "eye")
                            .font(.system(size: 15))
                            .foregroundColor(AppColor.muted)
                            .frame(width: 36, height: 36)
                    }
                    .accessibilityLabel(self.showKey ? "隐藏秘钥" : "显示秘钥")
                    .padding(.trailing, -8)
                }
                .frame(minHeight: 28)
            }
        }
    }

    private func infoRow(_ title: String, _ value: String) -> some View {
        HStack {
            Text(title).font(.system(size: 14)).foregroundColor(AppColor.muted)
            Spacer()
            Text(value).font(.mono(14)).foregroundColor(AppColor.text)
        }
        .frame(minHeight: 28)
    }
}

/**
 * 数字小格
 */
private struct StatTile: View {
    let icon: String
    let color: Color
    let title: String
    let text: String
    var body: some View {
        let (num, unit) = splitSize(self.text)
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Image(systemName: self.icon).font(.system(size: 13, weight: .semibold)).foregroundColor(self.color)
                Text(self.title).font(.system(size: 13)).foregroundColor(AppColor.muted)
            }
            HStack(alignment: .firstTextBaseline, spacing: 5) {
                Text(num).font(.mono(22, .semibold)).foregroundColor(AppColor.text)
                if !unit.isEmpty {
                    Text(unit).font(.mono(12)).foregroundColor(AppColor.muted)
                }
            }
            .lineLimit(1)
            .minimumScaleFactor(0.7)
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(AppColor.field)
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(AppColor.line, lineWidth: 1))
        .accessibilityElement(children: .combine)
    }
}

/**
 * LOGO外面的状态光环，已连接时有呼吸动画
 */
private struct StatusRing: View {
    let color: Color
    let breathing: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var animate = false
    @State private var lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled

    var body: some View {
        let playing = self.breathing && !self.reduceMotion && !self.lowPower
        ZStack {
            if playing {
                Circle()
                    .stroke(self.color, lineWidth: 2)
                    .scaleEffect(self.animate ? 1.22 : 1)
                    .opacity(self.animate ? 0 : 0.7)
                    .onAppear {
                        self.animate = false
                        withAnimation(.easeOut(duration: 2.4).repeatForever(autoreverses: false)) {
                            self.animate = true
                        }
                    }
                    .onDisappear { self.animate = false }
            }
            Circle().fill(self.color.opacity(0.14))
            Circle().stroke(self.color, lineWidth: 2)
            LogoMark(size: 56, radius: 16)
        }
        .frame(width: 88, height: 88)
        .onReceive(NotificationCenter.default.publisher(for: .NSProcessInfoPowerStateDidChange)) { _ in
            self.lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
        }
        .accessibilityHidden(true)
    }
}

/**
 * 最近60秒网速曲线
 */
private struct SpeedChart: View {
    let upList: [Double]
    let downList: [Double]

    var body: some View {
        GeometryReader { geo in
            let maxValue = max(self.upList.max() ?? 0, self.downList.max() ?? 0, 1) * 1.1
            ZStack {
                Path { p in
                    for y in [0.0, 0.5, 1.0] {
                        let yy = 4 + (geo.size.height - 8) * y
                        p.move(to: CGPoint(x: 0, y: yy))
                        p.addLine(to: CGPoint(x: geo.size.width, y: yy))
                    }
                }
                .stroke(AppColor.gridLine, lineWidth: 1)
                self.area(self.upList, maxValue, geo.size).fill(
                    LinearGradient(colors: [AppColor.purple.opacity(0.3), AppColor.purple.opacity(0)], startPoint: .top, endPoint: .bottom)
                )
                self.line(self.upList, maxValue, geo.size).stroke(AppColor.purple, style: StrokeStyle(lineWidth: 2, lineJoin: .round))
                self.area(self.downList, maxValue, geo.size).fill(
                    LinearGradient(colors: [AppColor.cyan.opacity(0.28), AppColor.cyan.opacity(0)], startPoint: .top, endPoint: .bottom)
                )
                self.line(self.downList, maxValue, geo.size).stroke(AppColor.cyan, style: StrokeStyle(lineWidth: 2, lineJoin: .round))
            }
        }
    }

    private func point(_ list: [Double], _ i: Int, _ maxValue: Double, _ size: CGSize) -> CGPoint {
        let x = size.width * CGFloat(i) / CGFloat(max(list.count - 1, 1))
        let y = size.height - 1 - (size.height - 6) * CGFloat(list[i] / maxValue)
        return CGPoint(x: x, y: y)
    }

    private func line(_ list: [Double], _ maxValue: Double, _ size: CGSize) -> Path {
        Path { p in
            for i in list.indices {
                let pt = self.point(list, i, maxValue, size)
                if i == 0 { p.move(to: pt) } else { p.addLine(to: pt) }
            }
        }
    }

    private func area(_ list: [Double], _ maxValue: Double, _ size: CGSize) -> Path {
        var p = self.line(list, maxValue, size)
        p.addLine(to: CGPoint(x: size.width, y: size.height))
        p.addLine(to: CGPoint(x: 0, y: size.height))
        p.closeSubpath()
        return p
    }
}

#Preview {
    HomePage()
}
