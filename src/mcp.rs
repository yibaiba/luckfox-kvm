//! 原生 MCP (Model Context Protocol, Streamable HTTP JSON-RPC 2.0) 与原子宏序列执行引擎
//!
//! 采用高内聚「5 工具域架构」（默认暴露 5 个工具覆盖 v0.7 全量能力，大幅降低客户端工具槽占用与 Schema Token）：
//! 1. `kvm_screen` : 截图（含网格/局部放大/OCR 标注）、OCR 坐标框、按字点击、画质/帧率档位切换
//! 2. `kvm_input`  : 打字、快捷键/组合键、绝对鼠标（移动/确认截图/点击/滚轮）、原子多步宏、紧急释放卡键
//! 3. `kvm_deck`   : 多系统宏面板查询/执行、目标主机 OS 自动/手动切换
//! 4. `kvm_share`  : 共享剪贴板读写与纯键盘 Base64 注入、中转箱文件与纯键盘下发、FAT16 虚拟 U 盘、ISO 虚拟光驱
//! 5. `kvm_system` : 硬件遥测、WoL/ATX 电源、板端服务日志、USB/NPU 一键诊断、安全审计日志
//!
//! 同时支持极简 3 工具模式（`?profile=minimal` 或控制台切换，仅暴露 `kvm_screen` / `kvm_input` / `kvm_system`），
//! 兼容 Antigravity、Cursor、Windsurf、Claude Desktop、Cherry Studio 等各类有工具数量限制的客户端。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use crate::auth::base64_encode;
use crate::board::{collect_usb_diagnostics, read_log_tail};
use crate::config::HidMode;
use crate::deck::TargetOs;
use crate::hid::keymap::{
    code_to_hid_usage, MOD_LALT, MOD_LCTRL, MOD_LGUI, MOD_LSHIFT,
};
use crate::hid::mouse::ABS_COORD_MAX;
use crate::json::{escape_json_str, parse_json, JsonValue};
use crate::server::{build_status_json, AppState};
use crate::share::{build_hid_inject_command, MAX_HID_INJECT_BYTES};
use crate::system::{send_wol, AtxAction};
use crate::video::{VideoManager, VideoProfile};

const MAX_MACRO_STEPS: usize = 32;
const MAX_MACRO_TOTAL_SLEEP_MS: u64 = 10_000;

/// MCP 工具集暴露档位（控制 `tools/list` 数量以适配客户端工具上限与上下文预算）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpProfile {
    /// 默认 5 工具全能模式：kvm_screen / kvm_input / kvm_deck / kvm_share / kvm_system
    Compact,
    /// 极简 3 工具模式：kvm_screen / kvm_input / kvm_system
    Minimal,
}

impl McpProfile {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "compact" | "full" | "5" | "default" => Some(Self::Compact),
            "minimal" | "min" | "3" => Some(Self::Minimal),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Minimal => "minimal",
        }
    }

    pub fn tool_count(&self) -> usize {
        match self {
            Self::Compact => 5,
            Self::Minimal => 3,
        }
    }
}

/// MCP 接管总开关、工具档位与调用遥测
pub struct McpControl {
    enabled: AtomicBool,
    profile: Mutex<McpProfile>,
    call_count: AtomicU64,
    last_tool: Mutex<String>,
}

impl Default for McpControl {
    fn default() -> Self {
        Self::new()
    }
}

impl McpControl {
    pub fn new() -> Self {
        Self {
            enabled: AtomicBool::new(true),
            profile: Mutex::new(McpProfile::Compact),
            call_count: AtomicU64::new(0),
            last_tool: Mutex::new(String::new()),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&self, val: bool) {
        self.enabled.store(val, Ordering::Relaxed);
    }

    pub fn profile(&self) -> McpProfile {
        self.profile
            .lock()
            .map(|g| *g)
            .unwrap_or(McpProfile::Compact)
    }

    pub fn set_profile(&self, prof: McpProfile) {
        if let Ok(mut g) = self.profile.lock() {
            *g = prof;
        }
    }

    pub fn record_call(&self, name: &str) {
        self.call_count.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut g) = self.last_tool.lock() {
            *g = name.to_string();
        }
    }

    pub fn call_count(&self) -> u64 {
        self.call_count.load(Ordering::Relaxed)
    }

    pub fn last_tool(&self) -> String {
        self.last_tool
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

/// MCP HTTP 响应封装（区分常规 JSON-RPC 响应与 202 Notification）
pub struct McpHttpReply {
    pub status: u16,
    pub body: String,
}

/// 处理 `POST /mcp`（可选 `?profile=compact|minimal`）JSON-RPC 2.0 请求
pub fn handle_mcp_jsonrpc(
    state: &AppState,
    raw_body: &str,
    profile_override: Option<McpProfile>,
) -> McpHttpReply {
    let req = match parse_json(raw_body) {
        Ok(v) => v,
        Err(e) => {
            return McpHttpReply {
                status: 400,
                body: rpc_error("null", -32700, &format!("Parse error: {e}")),
            };
        }
    };

    let id_json = req.get("id").map(|v| v.to_json_string());
    let Some(method) = req.get("method").and_then(|v| v.as_str()) else {
        return McpHttpReply {
            status: 400,
            body: rpc_error(
                id_json.as_deref().unwrap_or("null"),
                -32600,
                "Invalid Request: missing method",
            ),
        };
    };

    // JSON-RPC Notification（无 id 或 notifications/*）：返回 202 Accepted
    if id_json.is_none() || method.starts_with("notifications/") {
        return McpHttpReply {
            status: 202,
            body: String::new(),
        };
    }

    let id = id_json.unwrap();
    let params = req.get("params");
    let effective_profile = profile_override.unwrap_or_else(|| state.mcp.profile());

    if !state.mcp.is_enabled() && method == "tools/call" {
        return McpHttpReply {
            status: 200,
            body: rpc_result(
                &id,
                r#"{"content":[{"type":"text","text":"MCP AI 接管开关已在 Web 控制台手动关闭，请先开启后再调用"}],"isError":true}"#,
            ),
        };
    }

    let body = match method {
        "initialize" => {
            let client_ver = params
                .and_then(|p| p.get("protocolVersion"))
                .and_then(|v| v.as_str())
                .unwrap_or("2025-03-26");
            let negotiated = match client_ver {
                "2024-11-05" | "2025-03-26" => client_ver,
                _ => "2025-03-26",
            };
            let result = format!(
                r#"{{"protocolVersion":"{negotiated}","capabilities":{{"tools":{{"listChanged":false}}}},"serverInfo":{{"name":"luckfox-kvm","version":"{}"}},"instructions":"Luckfox Pico Mini B IP KVM MCP Server (5-tool unified architecture, minimal 3-tool mode via ?profile=minimal). Best workflow: (1) Prefer keyboard shortcuts via kvm_input(action='key') or kvm_deck(action='run') over mouse clicks. (2) For labeled buttons/menus, use kvm_screen(action='click_text') or kvm_screen(action='ocr') for pixel-accurate bounding boxes. (3) For icon-only UI, call kvm_screen(action='screenshot', grid=true, crop=[x1,y1,x2,y2]), then kvm_input(action='mouse', mouse_action='move', return_screenshot=true) to verify alignment before clicking."}}"#,
                env!("CARGO_PKG_VERSION")
            );
            rpc_result(&id, &result)
        }
        "ping" => rpc_result(&id, "{}"),
        "tools/list" => rpc_result(&id, &tools_list_result_json(effective_profile)),
        "tools/call" => {
            let tool_name = params
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let args = params.and_then(|p| p.get("arguments"));
            let action_tag = args
                .and_then(|a| a.get("action"))
                .and_then(|v| v.as_str())
                .map(|a| format!("{tool_name}.{a}"))
                .unwrap_or_else(|| tool_name.to_string());
            state.mcp.record_call(&action_tag);
            match dispatch_tool(state, tool_name, args) {
                Ok(content_json) => {
                    rpc_result(&id, &format!(r#"{{"content":{content_json},"isError":false}}"#))
                }
                Err(err_msg) => rpc_result(
                    &id,
                    &format!(
                        r#"{{"content":[{{"type":"text","text":"{}"}}],"isError":true}}"#,
                        escape_json_str(&err_msg)
                    ),
                ),
            }
        }
        other => rpc_error(&id, -32601, &format!("Method not found: {other}")),
    };

    McpHttpReply { status: 200, body }
}

/// 执行原子组合宏序列（同时服务于 `POST /api/macro` 和 MCP `kvm_input(action="macro")`）
pub fn execute_macro_steps(state: &AppState, steps: &[JsonValue]) -> Result<String, String> {
    if state.read_only.is_locked() {
        return Err("当前处于只读保护模式，已拦截宏执行".to_string());
    }
    if steps.is_empty() {
        return Err("宏序列 steps 不能为空".to_string());
    }
    if steps.len() > MAX_MACRO_STEPS {
        return Err(format!("单次宏步骤数不能超过 {MAX_MACRO_STEPS} 步"));
    }

    let mut total_sleep_ms = 0u64;
    let mut executed = 0usize;

    for (idx, step) in steps.iter().enumerate() {
        let op = step
            .get("op")
            .and_then(|v| v.as_str())
            .ok_or_else(|| format!("第 {} 步缺少 op 字段", idx + 1))?;

        match op {
            "type" => {
                let text = step
                    .get("text")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| format!("第 {} 步 type 缺少 text 字段", idx + 1))?;
                let delay = step
                    .get("delay_ms")
                    .and_then(|v| v.as_u64())
                    .map(|ms| ms.min(200));
                state.keyboard.type_text_with_delay(text, delay)?;
            }
            "key" => {
                if let Some(preset) = step
                    .get("preset")
                    .or_else(|| step.get("key"))
                    .and_then(|v| v.as_str())
                {
                    state.keyboard.send_preset(preset)?;
                } else if let Some(code) = step.get("code").and_then(|v| v.as_str()) {
                    let mod_mask = parse_modifiers_array(step.get("modifiers"));
                    let usage = code_to_hid_usage(code)
                        .ok_or_else(|| format!("第 {} 步不支持的键码: {code}", idx + 1))?;
                    state.keyboard.tap(mod_mask, usage, code)?;
                } else {
                    return Err(format!("第 {} 步 key 需提供 preset/key 或 code", idx + 1));
                }
            }
            "click" => {
                let (x, y) = resolve_abs_coords(step)?;
                let action = step
                    .get("action")
                    .and_then(|v| v.as_str())
                    .unwrap_or("left");
                let wheel = step.get("wheel").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                perform_abs_mouse_action(state, x, y, action, wheel)?;
            }
            "sleep" => {
                let ms = step
                    .get("ms")
                    .and_then(|v| v.as_u64())
                    .ok_or_else(|| format!("第 {} 步 sleep 缺少 ms 字段", idx + 1))?
                    .min(5000);
                total_sleep_ms += ms;
                if total_sleep_ms > MAX_MACRO_TOTAL_SLEEP_MS {
                    return Err(format!(
                        "宏总等待时长超过上限 ({MAX_MACRO_TOTAL_SLEEP_MS}ms)"
                    ));
                }
                if ms > 0 {
                    thread::sleep(Duration::from_millis(ms));
                }
            }
            "release" => {
                state.keyboard.release_all()?;
                state.mouse.release_all()?;
            }
            other => {
                return Err(format!("第 {} 步存在未知操作 op='{other}'", idx + 1));
            }
        }
        executed += 1;
    }

    Ok(format!("宏序列执行完成，共执行 {executed} 步"))
}

fn dispatch_tool(
    state: &AppState,
    name: &str,
    args: Option<&JsonValue>,
) -> Result<String, String> {
    match name {
        "kvm_screen" => handle_screen_tool(state, args),
        "kvm_input" => handle_input_tool(state, args),
        "kvm_deck" => handle_deck_tool(state, args),
        "kvm_share" => handle_share_tool(state, args),
        "kvm_system" => handle_system_tool(state, args),
        other => Err(format!(
            "未知 MCP 工具: {other}（可用工具: kvm_screen | kvm_input | kvm_deck | kvm_share | kvm_system）"
        )),
    }
}

/// 1. `kvm_screen`: screenshot | ocr | click_text | profile
fn handle_screen_tool(state: &AppState, args: Option<&JsonValue>) -> Result<String, String> {
    let action = args
        .and_then(|a| a.get("action"))
        .and_then(|v| v.as_str())
        .unwrap_or("screenshot");

    match action {
        "screenshot" => {
            if let Some((seq, jpeg)) = state.video.latest_frame() {
                let grid = args
                    .and_then(|a| a.get("grid"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let include_ocr = args
                    .and_then(|a| a.get("include_ocr"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let crop = parse_crop_arg(args.and_then(|a| a.get("crop")))?;
                let (cx, cy) = state.mouse.last_abs_pos_pct();

                let dims_str = VideoManager::jpeg_dimensions(&jpeg)
                    .map(|(w, h)| format!("{w}x{h}"))
                    .unwrap_or_else(|| "unknown".to_string());

                let (out_jpeg, transformed, ann_note) =
                    state.annotator.process_jpeg(&jpeg, grid, crop, Some((cx, cy)));
                let b64 = base64_encode(&out_jpeg);

                let mut summary = format!(
                    "Captured live JPEG frame #{seq} ({dims_str}, {} bytes). Current cursor: ({cx:.3}, {cy:.3}). Use normalized x_pct/y_pct in [0.0, 1.0].",
                    out_jpeg.len()
                );
                if !ann_note.is_empty() {
                    summary.push(' ');
                    summary.push_str(&ann_note);
                }
                if transformed && crop.is_some() {
                    summary.push_str(" Grid labels remain in global full-screen [0.0, 1.0] coordinates.");
                }
                if include_ocr {
                    match state.ocr.recognize_jpeg(&jpeg) {
                        Ok(ocr) => {
                            state.deck.ingest_ocr_text(&ocr.text);
                            summary.push_str(&format!(
                                "\nOCR ({}ms, {} boxes):\n{}",
                                ocr.elapsed_ms,
                                ocr.boxes.len(),
                                ocr.format_compact_locations(60)
                            ));
                        }
                        Err(e) => {
                            summary.push_str(&format!("\nOCR unavailable: {e}"));
                        }
                    }
                }

                Ok(format!(
                    r#"[{{"type":"image","data":"{b64}","mimeType":"image/jpeg"}},{{"type":"text","text":"{}"}}]"#,
                    escape_json_str(&summary)
                ))
            } else {
                let svg = state.video.render_placeholder_svg(
                    state.transport.backend_name(),
                    state.transport.keyboard_ready(),
                );
                Ok(text_content_array(&format!(
                    "当前暂无实时 MJPEG 视频帧（阶段一单板模式或 MS2109 未推送画面）。设备状态 SVG 长度 {} 字节；接入 MS2109 后本工具将直接返回 image/jpeg 截图。",
                    svg.len()
                )))
            }
        }
        "ocr" => {
            let Some((_, jpeg)) = state.video.latest_frame() else {
                return Err(
                    "当前暂无实时 JPEG 视频帧可供 OCR（请先接入 MS2109 或通过 /api/video/ingest 推入截图）"
                        .to_string(),
                );
            };
            let res = state.ocr.recognize_jpeg(&jpeg)?;
            state.deck.ingest_ocr_text(&res.text);
            let out = format!(
                r#"{{"engine":"{}","elapsed_ms":{},"text":"{}","boxes":{}}}"#,
                escape_json_str(&res.engine),
                res.elapsed_ms,
                escape_json_str(&res.text),
                res.boxes_to_json()
            );
            Ok(text_content_array(&out))
        }
        "click_text" => {
            ensure_writable(state)?;
            let a = args.ok_or_else(|| "缺少参数对象".to_string())?;
            let query = a
                .get("text")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "action='click_text' 缺少必需参数 text".to_string())?;
            let click_act = a
                .get("click_action")
                .or_else(|| a.get("mouse_action"))
                .and_then(|v| v.as_str())
                .unwrap_or("left");
            let exact = a.get("exact").and_then(|v| v.as_bool()).unwrap_or(false);
            let index = a.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let offset_x = a.get("offset_x_pct").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let offset_y = a.get("offset_y_pct").and_then(|v| v.as_f64()).unwrap_or(0.0);

            let Some((_, jpeg)) = state.video.latest_frame() else {
                return Err("当前暂无实时 JPEG 视频帧可供 OCR 定位点击".to_string());
            };
            let ocr = state.ocr.recognize_jpeg(&jpeg)?;
            if ocr.boxes.is_empty() {
                return Err(
                    "当前 OCR 引擎仅返回了纯文本，未包含坐标框 (boxes)；请使用支持 JSON 坐标框的 OCR 引擎"
                        .to_string(),
                );
            }
            let matches = ocr.find_boxes(query, exact);
            let Some(hit) = matches.get(index) else {
                let sample = ocr.format_compact_locations(12);
                return Err(format!(
                    "未在当前画面找到文字 '{query}' (exact={exact}, 匹配数={})。画面可见文字坐标示例：\n{sample}",
                    matches.len()
                ));
            };

            let target_xp = (hit.x_pct + offset_x).clamp(0.0, 1.0);
            let target_yp = (hit.y_pct + offset_y).clamp(0.0, 1.0);
            let x = (target_xp * ABS_COORD_MAX as f64).round() as i32;
            let y = (target_yp * ABS_COORD_MAX as f64).round() as i32;
            let click_msg = perform_abs_mouse_action(state, x, y, click_act, 0)?;

            Ok(text_content_array(&format!(
                "已定位文字「{}」(第 {}/{} 项, OCR {}ms) -> ({target_xp:.4}, {target_yp:.4})，{click_msg}",
                hit.text,
                index + 1,
                matches.len(),
                ocr.elapsed_ms
            )))
        }
        "profile" => {
            let raw = args
                .and_then(|a| a.get("video_profile").or_else(|| a.get("profile")))
                .and_then(|v| v.as_str())
                .ok_or_else(|| "action='profile' 需提供 video_profile (1080p | 720p | 480p)".to_string())?;
            let prof = VideoProfile::parse(raw)
                .ok_or_else(|| format!("未知画质档位 '{raw}'（可选 1080p | 720p | 480p）"))?;
            let apply_hw = state.config.hid_mode != HidMode::Mock;
            let applied = state.video.set_profile(prof, apply_hw)?;
            let _ = state.settings.update_video_profile(applied.id());
            Ok(text_content_array(&format!(
                r#"{{"ok":true,"profile":"{}","label":"{}","resolution":"{}","target_fps":{}}}"#,
                applied.id(),
                applied.label(),
                applied.resolution(),
                applied.target_fps()
            )))
        }
        other => Err(format!(
            "未知 kvm_screen action: {other}（可选 screenshot | ocr | click_text | profile）"
        )),
    }
}

/// 2. `kvm_input`: type | key | mouse | macro | release
fn handle_input_tool(state: &AppState, args: Option<&JsonValue>) -> Result<String, String> {
    let a = args.ok_or_else(|| "缺少参数对象".to_string())?;
    let action = a
        .get("action")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "缺少必需参数 action (type | key | mouse | macro | release)".to_string())?;

    match action {
        "type" => {
            ensure_writable(state)?;
            let text = a
                .get("text")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "action='type' 缺少必需参数 text".to_string())?;
            let delay = a
                .get("delay_ms")
                .and_then(|v| v.as_u64())
                .map(|ms| ms.min(200));
            let press_enter = a
                .get("press_enter")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let full = if press_enter {
                format!("{text}\n")
            } else {
                text.to_string()
            };
            let (sent, skipped, delivery) = state.keyboard.type_text_with_delay(&full, delay)?;
            Ok(text_content_array(&format!(
                "已输入 {sent} 个字符（跳过 {skipped} 个），通道: {}",
                delivery.as_str()
            )))
        }
        "key" => {
            ensure_writable(state)?;
            if let Some(preset) = a.get("preset").and_then(|v| v.as_str()) {
                let (label, delivery) = state.keyboard.send_preset(preset)?;
                Ok(text_content_array(&format!(
                    "已发送快捷键 {label} [{}]",
                    delivery.as_str()
                )))
            } else if let Some(code) = a.get("code").and_then(|v| v.as_str()) {
                let mod_mask = parse_modifiers_array(a.get("modifiers"));
                let usage = code_to_hid_usage(code)
                    .ok_or_else(|| format!("不支持的键码: {code}"))?;
                let delivery = state.keyboard.tap(mod_mask, usage, code)?;
                Ok(text_content_array(&format!(
                    "已发送按键 {code} (mod=0x{mod_mask:02X}) [{}]",
                    delivery.as_str()
                )))
            } else {
                Err("action='key' 请提供 preset（如 cmd_space / win_d / ctrl_alt_del / f2）或 code（如 KeyA / Enter）".to_string())
            }
        }
        "mouse" => {
            ensure_writable(state)?;
            let (x, y) = resolve_abs_coords(a)?;
            let mouse_act = a
                .get("mouse_action")
                .and_then(|v| v.as_str())
                .unwrap_or("left");
            let wheel = a.get("wheel").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let return_shot = a
                .get("return_screenshot")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let grid = a.get("grid").and_then(|v| v.as_bool()).unwrap_or(false);
            let msg = perform_abs_mouse_action(state, x, y, mouse_act, wheel)?;

            if return_shot {
                thread::sleep(Duration::from_millis(80));
                if let Some((seq, jpeg)) = state.video.latest_frame() {
                    let (cx, cy) = state.mouse.last_abs_pos_pct();
                    let (out_jpeg, _, ann_note) =
                        state.annotator.process_jpeg(&jpeg, grid, None, Some((cx, cy)));
                    let b64 = base64_encode(&out_jpeg);
                    let mut note = format!(
                        "{msg} ({cx:.3}, {cy:.3}). Returned live verification frame #{seq}."
                    );
                    if !ann_note.is_empty() {
                        note.push(' ');
                        note.push_str(&ann_note);
                    }
                    return Ok(format!(
                        r#"[{{"type":"image","data":"{b64}","mimeType":"image/jpeg"}},{{"type":"text","text":"{}"}}]"#,
                        escape_json_str(&note)
                    ));
                }
            }
            Ok(text_content_array(&msg))
        }
        "macro" => {
            let steps = a
                .get("steps")
                .and_then(|v| v.as_array())
                .ok_or_else(|| "action='macro' 缺少必需数组参数 steps".to_string())?;
            let msg = execute_macro_steps(state, steps)?;
            Ok(text_content_array(&msg))
        }
        "release" => {
            state.keyboard.release_all()?;
            state.mouse.release_all()?;
            Ok(text_content_array("已释放全部键盘与鼠标按键"))
        }
        other => Err(format!(
            "未知 kvm_input action: {other}（可选 type | key | mouse | macro | release）"
        )),
    }
}

/// 3. `kvm_deck`: list | run | get_os | set_os
fn handle_deck_tool(state: &AppState, args: Option<&JsonValue>) -> Result<String, String> {
    let action = args
        .and_then(|a| a.get("action"))
        .and_then(|v| v.as_str())
        .unwrap_or("list");

    match action {
        "list" => {
            let req_os = args
                .and_then(|a| a.get("os"))
                .and_then(|v| v.as_str())
                .and_then(TargetOs::parse);
            let out = format!(
                r#"{{"target":{},"pads":{}}}"#,
                state.deck.os_status_json(),
                state.deck.get_json_for_os(req_os)
            );
            Ok(text_content_array(&out))
        }
        "run" => {
            let pad_id = args
                .and_then(|a| a.get("id"))
                .and_then(|v| v.as_str())
                .ok_or_else(|| "action='run' 需提供按钮 id".to_string())?;
            let req_os = args
                .and_then(|a| a.get("os"))
                .and_then(|v| v.as_str())
                .and_then(TargetOs::parse);
            let (title, steps) = state.deck.find_pad_steps_for_os(req_os, pad_id)?;
            execute_macro_steps(state, &steps)?;
            Ok(text_content_array(&format!("已执行 Stream Deck 宏按钮: {title}")))
        }
        "get_os" => Ok(text_content_array(&state.deck.os_status_json())),
        "set_os" => {
            let mode = args
                .and_then(|a| a.get("mode"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if mode == "auto" {
                state.deck.set_auto_mode()?;
                return Ok(text_content_array(&state.deck.os_status_json()));
            }
            let os_str = args
                .and_then(|a| a.get("os"))
                .and_then(|v| v.as_str())
                .ok_or_else(|| "action='set_os' 需提供 mode='auto' 或 os='mac|win|linux'".to_string())?;
            let os = TargetOs::parse(os_str)
                .ok_or_else(|| format!("不支持的目标系统 '{os_str}'（可选 mac | win | linux）"))?;
            state.deck.set_manual_os(os)?;
            Ok(text_content_array(&state.deck.os_status_json()))
        }
        other => Err(format!(
            "未知 kvm_deck action: {other}（可选 list | run | get_os | set_os）"
        )),
    }
}

/// 4. `kvm_share`: clip_get | clip_set | clip_inject | files | file_inject | usb_status | usb_mount | usb_eject | iso_list | iso_mount | iso_eject
fn handle_share_tool(state: &AppState, args: Option<&JsonValue>) -> Result<String, String> {
    let a = args.ok_or_else(|| "缺少参数对象".to_string())?;
    let action = a
        .get("action")
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            "缺少必需参数 action (clip_get|clip_set|clip_inject|files|file_inject|usb_status|usb_mount|usb_eject|iso_list|iso_mount|iso_eject)"
                .to_string()
        })?;

    match action {
        "clip_get" => Ok(text_content_array(&state.clipboard.to_json())),
        "clip_set" => {
            let text = a
                .get("text")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "action='clip_set' 需提供 text 参数".to_string())?;
            state.clipboard.set(text.to_string(), "mcp")?;
            Ok(text_content_array(&state.clipboard.to_json()))
        }
        "clip_inject" => {
            ensure_writable(state)?;
            let detected_os = state.deck.os_snapshot().os.as_str().to_string();
            let os = a
                .get("os")
                .and_then(|v| v.as_str())
                .unwrap_or(&detected_os);
            let text = a
                .get("text")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| state.clipboard.get().text);
            let cmd = build_hid_inject_command("clipboard", os, text.as_bytes(), None)?;
            let (sent, _, delivery) = state.keyboard.type_text_with_delay(&cmd, Some(32))?;
            Ok(text_content_array(&format!(
                "已通过纯 USB 键盘 Base64 注入 {} 字节到 {os} 剪贴板（{sent} 字符，通道 {}）",
                text.len(),
                delivery.as_str()
            )))
        }
        "files" => {
            let (storage, files) = state.share.list_files();
            let mut items = String::from("[");
            for (i, f) in files.iter().enumerate() {
                if i > 0 {
                    items.push(',');
                }
                items.push_str(&format!(
                    r#"{{"name":"{}","size_bytes":{}}}"#,
                    escape_json_str(&f.name),
                    f.size_bytes
                ));
            }
            items.push(']');
            let out = format!(
                r#"{{"storage":{{"is_sdcard":{},"used_bytes":{},"max_bytes":{}}},"files":{items},"pipe":{},"usbdrive":{}}}"#,
                storage.is_sdcard,
                storage.used_bytes,
                storage.max_bytes,
                state.pipe.status_json(),
                state.usbdrive.status_json()
            );
            Ok(text_content_array(&out))
        }
        "file_inject" => {
            ensure_writable(state)?;
            let filename = a
                .get("filename")
                .or_else(|| a.get("file"))
                .and_then(|v| v.as_str())
                .ok_or_else(|| "action='file_inject' 需提供 filename 参数".to_string())?;
            let detected_os = state.deck.os_snapshot().os.as_str().to_string();
            let os = a
                .get("os")
                .and_then(|v| v.as_str())
                .unwrap_or(&detected_os);
            let (safe_name, bytes) = state
                .share
                .read_file_bytes_limited(filename, MAX_HID_INJECT_BYTES)?;
            let cmd = build_hid_inject_command("file", os, &bytes, Some(&safe_name))?;
            let (sent, _, delivery) = state.keyboard.type_text_with_delay(&cmd, Some(30))?;
            Ok(text_content_array(&format!(
                "已通过纯 USB 键盘 Base64 下发文件「{safe_name}」({} 字节) 到 {os} 终端（{sent} 字符，通道 {}）",
                bytes.len(),
                delivery.as_str()
            )))
        }
        "usb_status" => Ok(text_content_array(&state.usbdrive.status_json())),
        "usb_mount" => {
            ensure_writable(state)?;
            let writable = a.get("writable").and_then(|v| v.as_bool()).unwrap_or(true);
            let (msg, _) = state.usbdrive.pack_and_mount(&state.share, writable)?;
            Ok(text_content_array(&msg))
        }
        "usb_eject" => {
            ensure_writable(state)?;
            let sync = a.get("sync").and_then(|v| v.as_bool()).unwrap_or(true);
            let (msg, _, _) = state.usbdrive.eject_and_sync(&state.share, sync)?;
            Ok(text_content_array(&msg))
        }
        "iso_list" => {
            let images = state.media.list_images();
            let names: Vec<String> = images
                .iter()
                .map(|i| format!("{} ({}B)", i.name, i.size_bytes))
                .collect();
            let mounted = state.media.current_mounted().unwrap_or_else(|| "none".into());
            Ok(text_content_array(&format!(
                "mounted={mounted}, iso_dir={}, images=[{}]",
                state.media.iso_dir().display(),
                names.join(", ")
            )))
        }
        "iso_mount" => {
            ensure_writable(state)?;
            let file = a
                .get("file")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "action='iso_mount' 需提供 file 参数".to_string())?;
            Ok(text_content_array(&state.media.mount(file)?))
        }
        "iso_eject" => {
            ensure_writable(state)?;
            Ok(text_content_array(&state.media.eject()?))
        }
        other => Err(format!("未知 kvm_share action: {other}")),
    }
}

/// 5. `kvm_system`: status | power | logs | diag | audit
fn handle_system_tool(state: &AppState, args: Option<&JsonValue>) -> Result<String, String> {
    let action = args
        .and_then(|a| a.get("action"))
        .and_then(|v| v.as_str())
        .unwrap_or("status");

    match action {
        "status" => Ok(text_content_array(&build_status_json(state))),
        "power" => {
            let a = args.ok_or_else(|| "缺少参数对象".to_string())?;
            let p_act = a
                .get("power_action")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    "action='power' 需提供 power_action (wol | power_short | power_long | reset_short)"
                        .to_string()
                })?;
            if p_act == "wol" {
                let mac = a
                    .get("mac")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| "WoL 需要提供 mac 参数".to_string())?;
                let broadcast = a
                    .get("broadcast")
                    .and_then(|v| v.as_str())
                    .unwrap_or("255.255.255.255:9");
                Ok(text_content_array(&send_wol(mac, broadcast)?))
            } else {
                ensure_writable(state)?;
                let act = AtxAction::parse(p_act)
                    .ok_or_else(|| format!("未知电源动作: {p_act}"))?;
                Ok(text_content_array(&state.atx.trigger(act)?))
            }
        }
        "logs" => {
            let lines = args
                .and_then(|a| a.get("lines"))
                .and_then(|v| v.as_u64())
                .unwrap_or(60)
                .clamp(1, 200) as usize;
            Ok(text_content_array(&read_log_tail(&state.config.log_file, lines)))
        }
        "diag" => {
            let simulated = state.config.hid_mode == HidMode::Mock;
            Ok(text_content_array(&collect_usb_diagnostics(simulated)))
        }
        "audit" => {
            let limit = args
                .and_then(|a| a.get("limit"))
                .and_then(|v| v.as_u64())
                .unwrap_or(30)
                .clamp(1, 100) as usize;
            Ok(text_content_array(&state.audit.to_json(limit)))
        }
        other => Err(format!(
            "未知 kvm_system action: {other}（可选 status | power | logs | diag | audit）"
        )),
    }
}

fn ensure_writable(state: &AppState) -> Result<(), String> {
    if state.read_only.is_locked() {
        Err("当前处于只读保护模式（硬件只读开关或软件锁已开启），已拦截写入".to_string())
    } else {
        Ok(())
    }
}

fn parse_modifiers_array(val: Option<&JsonValue>) -> u8 {
    let mut mask = 0u8;
    if let Some(arr) = val.and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(s) = item.as_str() {
                match s.to_ascii_lowercase().as_str() {
                    "ctrl" | "control" => mask |= MOD_LCTRL,
                    "shift" => mask |= MOD_LSHIFT,
                    "alt" | "option" => mask |= MOD_LALT,
                    "meta" | "win" | "cmd" | "super" => mask |= MOD_LGUI,
                    _ => {}
                }
            }
        }
    }
    mask
}

fn parse_crop_arg(val: Option<&JsonValue>) -> Result<Option<[f64; 4]>, String> {
    let Some(v) = val else {
        return Ok(None);
    };
    let arr = v
        .as_array()
        .ok_or_else(|| "crop 必须是包含 4 个归一化数字的数组 [x1, y1, x2, y2]".to_string())?;
    if arr.len() != 4 {
        return Err("crop 数组长度必须为 4: [x1, y1, x2, y2]".to_string());
    }
    let nums: Option<Vec<f64>> = arr.iter().map(|n| n.as_f64()).collect();
    let Some(nums) = nums else {
        return Err("crop 数组元素必须全部为数字".to_string());
    };
    let x1 = nums[0].clamp(0.0, 1.0);
    let y1 = nums[1].clamp(0.0, 1.0);
    let x2 = nums[2].clamp(0.0, 1.0);
    let y2 = nums[3].clamp(0.0, 1.0);
    if x2 <= x1 + 0.01 || y2 <= y1 + 0.01 {
        return Err("crop 区域无效，需满足 x2 > x1 且 y2 > y1".to_string());
    }
    Ok(Some([x1, y1, x2, y2]))
}

fn resolve_abs_coords(obj: &JsonValue) -> Result<(i32, i32), String> {
    if let (Some(xp), Some(yp)) = (
        obj.get("x_pct").and_then(|v| v.as_f64()),
        obj.get("y_pct").and_then(|v| v.as_f64()),
    ) {
        let x = (xp.clamp(0.0, 1.0) * ABS_COORD_MAX as f64).round() as i32;
        let y = (yp.clamp(0.0, 1.0) * ABS_COORD_MAX as f64).round() as i32;
        return Ok((x, y));
    }
    if let (Some(x), Some(y)) = (
        obj.get("x").and_then(|v| v.as_i64()),
        obj.get("y").and_then(|v| v.as_i64()),
    ) {
        return Ok((x as i32, y as i32));
    }
    Err("请提供归一化坐标 x_pct/y_pct (0.0~1.0) 或绝对坐标 x/y (0~32767)".to_string())
}

fn perform_abs_mouse_action(
    state: &AppState,
    x: i32,
    y: i32,
    action: &str,
    wheel: i32,
) -> Result<String, String> {
    match action {
        "move" => {
            state.mouse.move_abs(x, y, Some(0), wheel)?;
        }
        "left" => {
            state.mouse.move_abs(x, y, Some(0x01), wheel)?;
            state.mouse.move_abs(x, y, Some(0x00), 0)?;
        }
        "right" => {
            state.mouse.move_abs(x, y, Some(0x02), wheel)?;
            state.mouse.move_abs(x, y, Some(0x00), 0)?;
        }
        "middle" => {
            state.mouse.move_abs(x, y, Some(0x04), wheel)?;
            state.mouse.move_abs(x, y, Some(0x00), 0)?;
        }
        "double_left" => {
            for _ in 0..2 {
                state.mouse.move_abs(x, y, Some(0x01), 0)?;
                state.mouse.move_abs(x, y, Some(0x00), 0)?;
                thread::sleep(Duration::from_millis(40));
            }
        }
        other => return Err(format!("未知鼠标动作: {other}")),
    }
    Ok(format!("已执行绝对鼠标动作 {action} @({x}, {y})"))
}

fn text_content_array(text: &str) -> String {
    format!(r#"[{{"type":"text","text":"{}"}}]"#, escape_json_str(text))
}

fn rpc_result(id_json: &str, result_json: &str) -> String {
    format!(r#"{{"jsonrpc":"2.0","id":{id_json},"result":{result_json}}}"#)
}

fn rpc_error(id_json: &str, code: i32, message: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id_json},"error":{{"code":{code},"message":"{}"}}}}"#,
        escape_json_str(message)
    )
}

const TOOL_SCREEN_SCHEMA: &str = r#"{"name":"kvm_screen","description":"Inspect or target the host screen: capture JPEG screenshot (with optional grid ruler, crop zoom, or OCR overlay), extract OCR bounding boxes, click a visible text label accurately, or switch video quality profile (1080p/720p/480p).","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["screenshot","ocr","click_text","profile"],"default":"screenshot"},"grid":{"type":"boolean"},"crop":{"type":"array","items":{"type":"number","minimum":0,"maximum":1},"minItems":4,"maxItems":4},"include_ocr":{"type":"boolean"},"text":{"type":"string"},"click_action":{"type":"string","enum":["left","right","double_left","move"]},"exact":{"type":"boolean"},"index":{"type":"integer","minimum":0},"offset_x_pct":{"type":"number","minimum":-0.5,"maximum":0.5},"offset_y_pct":{"type":"number","minimum":-0.5,"maximum":0.5},"video_profile":{"type":"string","enum":["1080p","720p","480p"]}}}}"#;

const TOOL_INPUT_SCHEMA: &str = r#"{"name":"kvm_input","description":"Control target USB HID keyboard and absolute mouse: type ASCII text, press preset shortcuts or key+modifiers, move/click/scroll absolute mouse (set return_screenshot=true to verify cursor position), execute an atomic multi-step macro, or emergency release all held keys.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["type","key","mouse","macro","release"]},"text":{"type":"string"},"delay_ms":{"type":"integer","minimum":0,"maximum":200},"press_enter":{"type":"boolean"},"preset":{"type":"string"},"code":{"type":"string"},"modifiers":{"type":"array","items":{"type":"string","enum":["ctrl","shift","alt","meta"]}},"x_pct":{"type":"number","minimum":0,"maximum":1},"y_pct":{"type":"number","minimum":0,"maximum":1},"x":{"type":"integer","minimum":0,"maximum":32767},"y":{"type":"integer","minimum":0,"maximum":32767},"mouse_action":{"type":"string","enum":["move","left","right","middle","double_left"]},"wheel":{"type":"integer"},"return_screenshot":{"type":"boolean"},"grid":{"type":"boolean"},"steps":{"type":"array","items":{"type":"object","properties":{"op":{"type":"string","enum":["type","key","click","sleep","release"]}},"required":["op"]}}},"required":["action"]}}"#;

const TOOL_DECK_SCHEMA: &str = r#"{"name":"kvm_deck","description":"Manage multi-OS Stream Deck macro pads and target host OS profile: list pads, run a saved macro pad by id, inspect detected OS, or switch OS mode (auto/mac/win/linux).","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["list","run","get_os","set_os"],"default":"list"},"id":{"type":"string"},"mode":{"type":"string","enum":["auto","manual"]},"os":{"type":"string","enum":["mac","win","linux"]}}}}"#;

const TOOL_SHARE_SCHEMA: &str = r#"{"name":"kvm_share","description":"Transfer clipboard text or files with the target host: get/set UTF-8 shared clipboard, pure-HID Base64 inject clipboard or <=16KB drop-box file into target terminal, list drop-box files, mount/eject FAT16 virtual USB flash drive, or list/mount/eject TF-card ISO virtual CD-ROM.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["clip_get","clip_set","clip_inject","files","file_inject","usb_status","usb_mount","usb_eject","iso_list","iso_mount","iso_eject"]},"text":{"type":"string"},"filename":{"type":"string"},"file":{"type":"string"},"os":{"type":"string","enum":["mac","win","linux"]},"writable":{"type":"boolean"},"sync":{"type":"boolean"}},"required":["action"]}}"#;

const TOOL_SYSTEM_SCHEMA: &str = r#"{"name":"kvm_system","description":"Inspect and manage the Luckfox KVM board and target power: get hardware status (RAM/temp/HID/video/OS/lockouts), trigger WoL or ATX power/reset, read board service logs, run read-only USB/HID/NPU diagnostics, or view security audit logs.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["status","power","logs","diag","audit"],"default":"status"},"power_action":{"type":"string","enum":["wol","power_short","power_long","reset_short"]},"mac":{"type":"string"},"broadcast":{"type":"string"},"lines":{"type":"integer","minimum":1,"maximum":200},"limit":{"type":"integer","minimum":1,"maximum":100}}}}"#;

fn tools_list_result_json(profile: McpProfile) -> String {
    match profile {
        McpProfile::Minimal => format!(
            r#"{{"tools":[{TOOL_SCREEN_SCHEMA},{TOOL_INPUT_SCHEMA},{TOOL_SYSTEM_SCHEMA}]}}"#
        ),
        McpProfile::Compact => format!(
            r#"{{"tools":[{TOOL_SCREEN_SCHEMA},{TOOL_INPUT_SCHEMA},{TOOL_DECK_SCHEMA},{TOOL_SHARE_SCHEMA},{TOOL_SYSTEM_SCHEMA}]}}"#
        ),
    }
}
