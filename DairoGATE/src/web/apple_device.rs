//! iPhone / iPad 型号代号与名称对照表
//!
//! iOS客户端上报的是型号代号(例如 iPhone16,1),这里转换成便于识别的名称(例如 iPhone 15 Pro)
//! 苹果每出一款新机型,在这里补一行即可,查不到的机型会直接显示型号代号
//! 数据库里保存的是原始设备信息,只在显示时转换,所以更新对照表后旧记录也会显示新名称

/// 型号代号 → 名称
const DEVICES: &[(&str, &str)] = &[
    // ---------------- iPhone ----------------
    ("iPhone11,2", "iPhone XS"),
    ("iPhone11,4", "iPhone XS Max"),
    ("iPhone11,6", "iPhone XS Max"),
    ("iPhone11,8", "iPhone XR"),
    ("iPhone12,1", "iPhone 11"),
    ("iPhone12,3", "iPhone 11 Pro"),
    ("iPhone12,5", "iPhone 11 Pro Max"),
    ("iPhone12,8", "iPhone SE (第2代)"),
    ("iPhone13,1", "iPhone 12 mini"),
    ("iPhone13,2", "iPhone 12"),
    ("iPhone13,3", "iPhone 12 Pro"),
    ("iPhone13,4", "iPhone 12 Pro Max"),
    ("iPhone14,2", "iPhone 13 Pro"),
    ("iPhone14,3", "iPhone 13 Pro Max"),
    ("iPhone14,4", "iPhone 13 mini"),
    ("iPhone14,5", "iPhone 13"),
    ("iPhone14,6", "iPhone SE (第3代)"),
    ("iPhone14,7", "iPhone 14"),
    ("iPhone14,8", "iPhone 14 Plus"),
    ("iPhone15,2", "iPhone 14 Pro"),
    ("iPhone15,3", "iPhone 14 Pro Max"),
    ("iPhone15,4", "iPhone 15"),
    ("iPhone15,5", "iPhone 15 Plus"),
    ("iPhone16,1", "iPhone 15 Pro"),
    ("iPhone16,2", "iPhone 15 Pro Max"),
    ("iPhone17,1", "iPhone 16 Pro"),
    ("iPhone17,2", "iPhone 16 Pro Max"),
    ("iPhone17,3", "iPhone 16"),
    ("iPhone17,4", "iPhone 16 Plus"),
    ("iPhone17,5", "iPhone 16e"),
    // ---------------- iPad ----------------
    ("iPad7,11", "iPad (第7代)"),
    ("iPad7,12", "iPad (第7代)"),
    ("iPad11,6", "iPad (第8代)"),
    ("iPad11,7", "iPad (第8代)"),
    ("iPad12,1", "iPad (第9代)"),
    ("iPad12,2", "iPad (第9代)"),
    ("iPad13,18", "iPad (第10代)"),
    ("iPad13,19", "iPad (第10代)"),
    ("iPad11,1", "iPad mini (第5代)"),
    ("iPad11,2", "iPad mini (第5代)"),
    ("iPad14,1", "iPad mini (第6代)"),
    ("iPad14,2", "iPad mini (第6代)"),
    ("iPad16,1", "iPad mini (A17 Pro)"),
    ("iPad16,2", "iPad mini (A17 Pro)"),
    ("iPad11,3", "iPad Air (第3代)"),
    ("iPad11,4", "iPad Air (第3代)"),
    ("iPad13,1", "iPad Air (第4代)"),
    ("iPad13,2", "iPad Air (第4代)"),
    ("iPad13,16", "iPad Air (第5代)"),
    ("iPad13,17", "iPad Air (第5代)"),
    ("iPad14,8", "iPad Air 11英寸 (M2)"),
    ("iPad14,9", "iPad Air 11英寸 (M2)"),
    ("iPad14,10", "iPad Air 13英寸 (M2)"),
    ("iPad14,11", "iPad Air 13英寸 (M2)"),
    ("iPad8,1", "iPad Pro 11英寸 (第1代)"),
    ("iPad8,2", "iPad Pro 11英寸 (第1代)"),
    ("iPad8,3", "iPad Pro 11英寸 (第1代)"),
    ("iPad8,4", "iPad Pro 11英寸 (第1代)"),
    ("iPad8,5", "iPad Pro 12.9英寸 (第3代)"),
    ("iPad8,6", "iPad Pro 12.9英寸 (第3代)"),
    ("iPad8,7", "iPad Pro 12.9英寸 (第3代)"),
    ("iPad8,8", "iPad Pro 12.9英寸 (第3代)"),
    ("iPad8,9", "iPad Pro 11英寸 (第2代)"),
    ("iPad8,10", "iPad Pro 11英寸 (第2代)"),
    ("iPad8,11", "iPad Pro 12.9英寸 (第4代)"),
    ("iPad8,12", "iPad Pro 12.9英寸 (第4代)"),
    ("iPad13,4", "iPad Pro 11英寸 (第3代)"),
    ("iPad13,5", "iPad Pro 11英寸 (第3代)"),
    ("iPad13,6", "iPad Pro 11英寸 (第3代)"),
    ("iPad13,7", "iPad Pro 11英寸 (第3代)"),
    ("iPad13,8", "iPad Pro 12.9英寸 (第5代)"),
    ("iPad13,9", "iPad Pro 12.9英寸 (第5代)"),
    ("iPad13,10", "iPad Pro 12.9英寸 (第5代)"),
    ("iPad13,11", "iPad Pro 12.9英寸 (第5代)"),
    ("iPad14,3", "iPad Pro 11英寸 (第4代)"),
    ("iPad14,4", "iPad Pro 11英寸 (第4代)"),
    ("iPad14,5", "iPad Pro 12.9英寸 (第6代)"),
    ("iPad14,6", "iPad Pro 12.9英寸 (第6代)"),
    ("iPad16,3", "iPad Pro 11英寸 (M4)"),
    ("iPad16,4", "iPad Pro 11英寸 (M4)"),
    ("iPad16,5", "iPad Pro 13英寸 (M4)"),
    ("iPad16,6", "iPad Pro 13英寸 (M4)"),
    // ---------------- iPod ----------------
    ("iPod9,1", "iPod touch (第7代)"),
];

/// 转换成便于显示的设备信息,型号代号能查到时显示为"名称 (型号代号)"
/// 例如: iPhone16,1 / iOS 18.2 → iPhone 15 Pro (iPhone16,1) / iOS 18.2
pub fn display_name(device: &str) -> String {
    device
        .split(' ')
        .map(|word| match DEVICES.iter().find(|(code, _)| *code == word) {
            Some((code, name)) => format!("{} ({})", name, code),
            None => word.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_device() {
        assert_eq!(display_name("iPhone16,1 / iOS 18.2"), "iPhone 15 Pro (iPhone16,1) / iOS 18.2");
        assert_eq!(display_name("iPad16,5 / iOS 18.2"), "iPad Pro 13英寸 (M4) (iPad16,5) / iOS 18.2");
        assert_eq!(display_name("Simulator iPhone17,1 / iOS 26.2"), "Simulator iPhone 16 Pro (iPhone17,1) / iOS 26.2");
    }

    #[test]
    fn unknown_device_keeps_code() {
        assert_eq!(display_name("iPhone99,1 / iOS 30.0"), "iPhone99,1 / iOS 30.0");
        assert_eq!(display_name("Google Pixel 8 / Android 15"), "Google Pixel 8 / Android 15");
        assert_eq!(display_name("nas-01 / linux x86_64"), "nas-01 / linux x86_64");
        assert_eq!(display_name(""), "");
    }

    #[test]
    fn no_duplicate_code() {
        let mut codes: Vec<&str> = DEVICES.iter().map(|(code, _)| *code).collect();
        let len = codes.len();
        codes.sort();
        codes.dedup();
        assert_eq!(codes.len(), len, "对照表里有重复的型号代号");
    }
}
