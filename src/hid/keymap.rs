//! USB HID 键盘 Usage ID 映射表（Boot Protocol, Usage Page 0x07）
//! 支持：
//! 1. ASCII 字符自动转 `(modifier, keycode)`（用于文本粘贴发送）
//! 2. 浏览器 `KeyboardEvent.code` 转 HID Usage ID（用于实时键盘捕获）
//! 3. 常用快捷键与组合键宏（Win+D, Ctrl+Alt+Del, Alt+Tab 等）

pub const MOD_LCTRL: u8 = 0x01;
pub const MOD_LSHIFT: u8 = 0x02;
pub const MOD_LALT: u8 = 0x04;
pub const MOD_LGUI: u8 = 0x08;
pub const MOD_RCTRL: u8 = 0x10;
pub const MOD_RSHIFT: u8 = 0x20;
pub const MOD_RALT: u8 = 0x40;
pub const MOD_RGUI: u8 = 0x80;

/// 将 ASCII 字符转换为 `(modifier, hid_keycode)`（标准 US QWERTY 布局）
pub fn char_to_hid(c: char) -> Option<(u8, u8)> {
    match c {
        'a'..='z' => Some((0x00, 0x04 + (c as u8 - b'a'))),
        'A'..='Z' => Some((MOD_LSHIFT, 0x04 + (c as u8 - b'A'))),
        '1'..='9' => Some((0x00, 0x1E + (c as u8 - b'1'))),
        '0' => Some((0x00, 0x27)),
        '\n' | '\r' => Some((0x00, 0x28)),
        '\t' => Some((0x00, 0x2B)),
        ' ' => Some((0x00, 0x2C)),
        '-' => Some((0x00, 0x2D)),
        '=' => Some((0x00, 0x2E)),
        '[' => Some((0x00, 0x2F)),
        ']' => Some((0x00, 0x30)),
        '\\' => Some((0x00, 0x31)),
        ';' => Some((0x00, 0x33)),
        '\'' => Some((0x00, 0x34)),
        '`' => Some((0x00, 0x35)),
        ',' => Some((0x00, 0x36)),
        '.' => Some((0x00, 0x37)),
        '/' => Some((0x00, 0x38)),
        // Shift 符号
        '!' => Some((MOD_LSHIFT, 0x1E)),
        '@' => Some((MOD_LSHIFT, 0x1F)),
        '#' => Some((MOD_LSHIFT, 0x20)),
        '$' => Some((MOD_LSHIFT, 0x21)),
        '%' => Some((MOD_LSHIFT, 0x22)),
        '^' => Some((MOD_LSHIFT, 0x23)),
        '&' => Some((MOD_LSHIFT, 0x24)),
        '*' => Some((MOD_LSHIFT, 0x25)),
        '(' => Some((MOD_LSHIFT, 0x26)),
        ')' => Some((MOD_LSHIFT, 0x27)),
        '_' => Some((MOD_LSHIFT, 0x2D)),
        '+' => Some((MOD_LSHIFT, 0x2E)),
        '{' => Some((MOD_LSHIFT, 0x2F)),
        '}' => Some((MOD_LSHIFT, 0x30)),
        '|' => Some((MOD_LSHIFT, 0x31)),
        ':' => Some((MOD_LSHIFT, 0x33)),
        '"' => Some((MOD_LSHIFT, 0x34)),
        '~' => Some((MOD_LSHIFT, 0x35)),
        '<' => Some((MOD_LSHIFT, 0x36)),
        '>' => Some((MOD_LSHIFT, 0x37)),
        '?' => Some((MOD_LSHIFT, 0x38)),
        _ => None,
    }
}

/// 若浏览器 `KeyboardEvent.code` 属于修饰键，返回对应的 modifier bitmask
pub fn code_to_modifier(code: &str) -> Option<u8> {
    match code {
        "ControlLeft" => Some(MOD_LCTRL),
        "ShiftLeft" => Some(MOD_LSHIFT),
        "AltLeft" => Some(MOD_LALT),
        "MetaLeft" => Some(MOD_LGUI),
        "ControlRight" => Some(MOD_RCTRL),
        "ShiftRight" => Some(MOD_RSHIFT),
        "AltRight" => Some(MOD_RALT),
        "MetaRight" => Some(MOD_RGUI),
        _ => None,
    }
}

/// 将浏览器 `KeyboardEvent.code` 映射为标准 USB HID Usage ID
pub fn code_to_hid_usage(code: &str) -> Option<u8> {
    if let Some(rest) = code.strip_prefix("Key") {
        let bytes = rest.as_bytes();
        if bytes.len() == 1 && bytes[0].is_ascii_uppercase() {
            return Some(0x04 + (bytes[0] - b'A'));
        }
    }
    if let Some(rest) = code.strip_prefix("Digit") {
        let bytes = rest.as_bytes();
        if bytes.len() == 1 && bytes[0].is_ascii_digit() {
            return Some(if bytes[0] == b'0' {
                0x27
            } else {
                0x1E + (bytes[0] - b'1')
            });
        }
    }

    match code {
        "Enter" => Some(0x28),
        "Escape" => Some(0x29),
        "Backspace" => Some(0x2A),
        "Tab" => Some(0x2B),
        "Space" => Some(0x2C),
        "Minus" => Some(0x2D),
        "Equal" => Some(0x2E),
        "BracketLeft" => Some(0x2F),
        "BracketRight" => Some(0x30),
        "Backslash" => Some(0x31),
        "Semicolon" => Some(0x33),
        "Quote" => Some(0x34),
        "Backquote" => Some(0x35),
        "Comma" => Some(0x36),
        "Period" => Some(0x37),
        "Slash" => Some(0x38),
        "CapsLock" => Some(0x39),
        "F1" => Some(0x3A),
        "F2" => Some(0x3B),
        "F3" => Some(0x3C),
        "F4" => Some(0x3D),
        "F5" => Some(0x3E),
        "F6" => Some(0x3F),
        "F7" => Some(0x40),
        "F8" => Some(0x41),
        "F9" => Some(0x42),
        "F10" => Some(0x43),
        "F11" => Some(0x44),
        "F12" => Some(0x45),
        "PrintScreen" => Some(0x46),
        "ScrollLock" => Some(0x47),
        "Pause" => Some(0x48),
        "Insert" => Some(0x49),
        "Home" => Some(0x4A),
        "PageUp" => Some(0x4B),
        "Delete" => Some(0x4C),
        "End" => Some(0x4D),
        "PageDown" => Some(0x4E),
        "ArrowRight" => Some(0x4F),
        "ArrowLeft" => Some(0x50),
        "ArrowDown" => Some(0x51),
        "ArrowUp" => Some(0x52),
        "NumLock" => Some(0x53),
        "NumpadDivide" => Some(0x54),
        "NumpadMultiply" => Some(0x55),
        "NumpadSubtract" => Some(0x56),
        "NumpadAdd" => Some(0x57),
        "NumpadEnter" => Some(0x58),
        "Numpad1" => Some(0x59),
        "Numpad2" => Some(0x5A),
        "Numpad3" => Some(0x5B),
        "Numpad4" => Some(0x5C),
        "Numpad5" => Some(0x5D),
        "Numpad6" => Some(0x5E),
        "Numpad7" => Some(0x5F),
        "Numpad8" => Some(0x60),
        "Numpad9" => Some(0x61),
        "Numpad0" => Some(0x62),
        "NumpadDecimal" => Some(0x63),
        "ContextMenu" => Some(0x65),
        _ => None,
    }
}

/// 预设组合键指令（兼容文档 v0.1 `/api/key` 的 `enter` / `win_d` 并扩展常用运维键）
pub fn preset_key(name: &str) -> Option<(u8, u8, &'static str)> {
    match name.trim().to_ascii_lowercase().as_str() {
        "enter" => Some((0x00, 0x28, "Enter")),
        "esc" | "escape" => Some((0x00, 0x29, "Escape")),
        "tab" => Some((0x00, 0x2B, "Tab")),
        "backspace" => Some((0x00, 0x2A, "Backspace")),
        "win" | "meta" | "super" => Some((MOD_LGUI, 0x00, "Win/Meta")),
        "win_d" => Some((MOD_LGUI, 0x07, "Win+D (显示桌面)")),
        "win_l" => Some((MOD_LGUI, 0x0F, "Win+L (锁屏)")),
        "win_r" => Some((MOD_LGUI, 0x15, "Win+R (运行)")),
        "win_shift_s" => Some((MOD_LGUI | MOD_LSHIFT, 0x16, "Win+Shift+S (区域截图)")),
        "alt_tab" => Some((MOD_LALT, 0x2B, "Alt+Tab (切换窗口)")),
        "alt_f4" => Some((MOD_LALT, 0x3D, "Alt+F4 (关闭窗口)")),
        "ctrl_alt_del" => Some((MOD_LCTRL | MOD_LALT, 0x4C, "Ctrl+Alt+Del")),
        "ctrl_alt_t" => Some((MOD_LCTRL | MOD_LALT, 0x17, "Ctrl+Alt+T (Linux 终端)")),
        "ctrl_shift_esc" => Some((MOD_LCTRL | MOD_LSHIFT, 0x29, "Ctrl+Shift+Esc (任务管理器)")),
        "ctrl_shift_c" => Some((MOD_LCTRL | MOD_LSHIFT, 0x06, "Ctrl+Shift+C (终端复制)")),
        "ctrl_shift_v" => Some((MOD_LCTRL | MOD_LSHIFT, 0x19, "Ctrl+Shift+V (终端粘贴)")),
        "ctrl_c" => Some((MOD_LCTRL, 0x06, "Ctrl+C")),
        "ctrl_v" => Some((MOD_LCTRL, 0x19, "Ctrl+V")),
        "ctrl_z" => Some((MOD_LCTRL, 0x1D, "Ctrl+Z (撤销)")),
        "ctrl_a" => Some((MOD_LCTRL, 0x04, "Ctrl+A (全选)")),
        "cmd_space" => Some((MOD_LGUI, 0x2C, "Cmd+Space (聚焦搜索)")),
        "cmd_c" => Some((MOD_LGUI, 0x06, "Cmd+C (复制)")),
        "cmd_v" => Some((MOD_LGUI, 0x19, "Cmd+V (粘贴)")),
        "cmd_z" => Some((MOD_LGUI, 0x1D, "Cmd+Z (撤销)")),
        "cmd_a" => Some((MOD_LGUI, 0x04, "Cmd+A (全选)")),
        "cmd_tab" => Some((MOD_LGUI, 0x2B, "Cmd+Tab (切应用)")),
        "cmd_w" => Some((MOD_LGUI, 0x1A, "Cmd+W (关窗口)")),
        "cmd_q" => Some((MOD_LGUI, 0x14, "Cmd+Q (退应用)")),
        "cmd_lock" => Some((MOD_LCTRL | MOD_LGUI, 0x14, "Ctrl+Cmd+Q (锁屏)")),
        "up" => Some((0x00, 0x52, "Up")),
        "down" => Some((0x00, 0x51, "Down")),
        "left" => Some((0x00, 0x50, "Left")),
        "right" => Some((0x00, 0x4F, "Right")),
        "f2" => Some((0x00, 0x3B, "F2 (BIOS)")),
        "f12" => Some((0x00, 0x45, "F12 (启动菜单)")),
        "del" | "delete" => Some((0x00, 0x4C, "Delete (BIOS)")),
        "prtsc" | "printscreen" => Some((0x00, 0x46, "PrintScreen")),
        _ => None,
    }
}
