//
//  SettingPage.swift
//  DairoNPC
//
//  Created by zhoulq on 2026/05/15.
//

import SwiftUI

struct SettingPage: View {

    @StateObject var vm = SettingViewModel()

    //是否显示秘钥
    @State private var showKey = false

    @Environment(\.horizontalSizeClass) private var sizeClass

    var body: some View {
        //iPad等宽屏时表单在屏幕中间,否则下半屏是空的
        let isWide = self.sizeClass == .regular
        GeometryReader { geo in
            ScrollView {
                VStack(spacing: 28) {
                    VStack(spacing: 14) {
                        LogoMark(size: 76, radius: 20)
                            .shadow(color: AppColor.blue.opacity(0.35), radius: 18)
                        Text("连接到 DairoNPS 服务端")
                            .font(.system(size: 24, weight: .bold))
                            .foregroundColor(AppColor.text)
                            .padding(.top, 4)
                        Text("填写服务端地址和连接秘钥。秘钥在服务端后台的“客户端”页面里查看。")
                            .font(.system(size: 14))
                            .foregroundColor(AppColor.muted)
                            .multilineTextAlignment(.center)
                            .lineSpacing(4)
                    }
                    CardView(spacing: 16, padding: 20) {
                        self.field("服务器", icon: "server.rack", placeholder: "例如 nps.example.com", text: $vm.state.npcSetting.host, keyboard: .URL)
                        self.field("端口", icon: "number", placeholder: "默认 1881", text: $vm.state.npcSetting.tcpPort, keyboard: .numberPad)
                        self.keyField()
                        if let error = self.vm.state.error {
                            HStack(spacing: 8) {
                                Image(systemName: "exclamationmark.circle")
                                Text(error)
                            }
                            .font(.system(size: 13))
                            .foregroundColor(AppColor.red)
                            .padding(.horizontal, 12)
                            .padding(.vertical, 10)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(AppColor.red.opacity(0.08))
                            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).stroke(AppColor.red, lineWidth: 1))
                        }
                        Button(action: self.vm.save) {
                            Text("保存并连接")
                                .font(.system(size: 16, weight: .semibold))
                                .foregroundColor(.white)
                                .frame(maxWidth: .infinity, minHeight: 50)
                                .background(AppColor.blue)
                                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                                .shadow(color: AppColor.blue.opacity(0.3), radius: 12, y: 6)
                        }
                        .padding(.top, 4)
                    }
                    Text("通信全程加密 · DairoNPC \(NPCRustBridge.getInfo().version)")
                        .font(.system(size: 12))
                        .foregroundColor(AppColor.muted)
                }
                .frame(maxWidth: isWide ? 480 : 420)
                .padding(.horizontal, 20)
                .padding(.top, isWide ? 32 : 48)
                .padding(.bottom, 32)
                .frame(maxWidth: .infinity, minHeight: isWide ? geo.size.height : nil)
            }
        }
        .scrollDismissesKeyboardIfAvailable()
        .background(GridBackground())
    }

    /**
     * 文本输入框
     */
    private func field(_ label: String, icon: String, placeholder: String, text: Binding<String>, keyboard: UIKeyboardType) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(label).font(.system(size: 13, weight: .medium)).foregroundColor(AppColor.muted)
            HStack(spacing: 10) {
                Image(systemName: icon)
                    .font(.system(size: 15))
                    .foregroundColor(AppColor.muted)
                    .frame(width: 20)
                TextField(placeholder, text: text)
                    .keyboardType(keyboard)
                    .textInputAutocapitalization(.never)
                    .disableAutocorrection(true)
                    .font(.system(size: 15))
                    .foregroundColor(AppColor.text)
                    .accessibilityLabel(label)
            }
            .fieldBox()
        }
    }

    /**
     * 秘钥输入框，可以切换显示
     */
    private func keyField() -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("秘钥").font(.system(size: 13, weight: .medium)).foregroundColor(AppColor.muted)
            HStack(spacing: 10) {
                Image(systemName: "key")
                    .font(.system(size: 15))
                    .foregroundColor(AppColor.muted)
                    .frame(width: 20)
                Group {
                    if self.showKey {
                        TextField("请输入秘钥", text: $vm.state.npcSetting.key)
                    } else {
                        SecureField("请输入秘钥", text: $vm.state.npcSetting.key)
                    }
                }
                .textInputAutocapitalization(.never)
                .disableAutocorrection(true)
                .font(.system(size: 15))
                .foregroundColor(AppColor.text)
                .accessibilityLabel("秘钥")
                Button {
                    self.showKey.toggle()
                } label: {
                    Image(systemName: self.showKey ? "eye.slash" : "eye")
                        .font(.system(size: 15))
                        .foregroundColor(AppColor.muted)
                        .frame(width: 40, height: 40)
                }
                .accessibilityLabel(self.showKey ? "隐藏秘钥" : "显示秘钥")
            }
            .fieldBox(trailing: 4)
        }
    }
}

private extension View {

    /**
     * 输入框外框
     */
    func fieldBox(trailing: CGFloat = 14) -> some View {
        self
            .padding(.leading, 14)
            .padding(.trailing, trailing)
            .frame(minHeight: 50)
            .background(AppColor.field)
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(AppColor.line, lineWidth: 1))
    }

    /**
     * 滚动时收起键盘(iOS16+)
     */
    @ViewBuilder
    func scrollDismissesKeyboardIfAvailable() -> some View {
        if #available(iOS 16.0, *) {
            self.scrollDismissesKeyboard(.interactively)
        } else {
            self
        }
    }
}

#Preview {
    SettingPage()
}
