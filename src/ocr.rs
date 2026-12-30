//! 可插拔屏幕 OCR 与 AI 视觉定位标注模块（零外部 crate 依赖）
//!
//! 速度与定位方案：
//! - **带坐标框的极速 OCR**：兼容 `scripts/ocr_macos_vision.sh`（macOS Apple Vision，~50-120ms，
//!   输出归一化坐标框 `x_pct/y_pct/w_pct/h_pct`）以及传统纯文本 OCR 脚本，供 `kvm_click_text` 实现零偏差文字点击。
//! - **截图网格标尺与局部裁剪**：支持 `--annotate-cmd`（如 `scripts/annotate_macos.sh`）或宿主机 `ffmpeg`
//!   对截图叠绘 `0.1~0.9` 全局标尺网格、局部放大裁剪与光标准星；在无图形工具的 64MB 板端自动优雅降级返回原图。

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::json::{escape_json_str, parse_json, JsonValue};

const MAX_VISION_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const VISION_HTTP_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct OcrBox {
    pub text: String,
    pub x_pct: f64,
    pub y_pct: f64,
    pub w_pct: f64,
    pub h_pct: f64,
    pub confidence: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct OcrResult {
    pub text: String,
    pub boxes: Vec<OcrBox>,
    pub engine: String,
    pub elapsed_ms: u128,
}

impl OcrResult {
    /// 将所有带坐标框的文字序列化为 JSON 数组，供 `/api/ocr` 和 MCP `kvm_ocr` 返回
    pub fn boxes_to_json(&self) -> String {
        let mut out = String::from("[");
        for (i, b) in self.boxes.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&format!(
                r#"{{"text":"{}","x_pct":{:.4},"y_pct":{:.4},"w_pct":{:.4},"h_pct":{:.4}"#,
                escape_json_str(&b.text),
                b.x_pct,
                b.y_pct,
                b.w_pct,
                b.h_pct
            ));
            if let Some(c) = b.confidence {
                out.push_str(&format!(r#","confidence":{c:.3}"#));
            }
            out.push('}');
        }
        out.push(']');
        out
    }

    /// 在 OCR 结果中查找匹配目标文字的候选框（精确匹配优先 > 前缀匹配 > 子串匹配，不区分大小写）
    pub fn find_boxes(&self, query: &str, exact: bool) -> Vec<&OcrBox> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut scored: Vec<(u8, usize, &OcrBox)> = Vec::new();
        for (idx, b) in self.boxes.iter().enumerate() {
            let t = b.text.trim().to_lowercase();
            if t == q {
                scored.push((0, idx, b));
            } else if !exact && t.starts_with(&q) {
                scored.push((1, idx, b));
            } else if !exact && t.contains(&q) {
                scored.push((2, idx, b));
            }
        }
        scored.sort_by_key(|(rank, idx, _)| (*rank, *idx));
        scored.into_iter().map(|(_, _, b)| b).collect()
    }

    /// 输出紧凑的「坐标 + 文本」列表，大幅节省多模态模型 Token 并避免坐标幻觉
    pub fn format_compact_locations(&self, limit: usize) -> String {
        if self.boxes.is_empty() {
            return self.text.clone();
        }
        self.boxes
            .iter()
            .take(limit)
            .map(|b| format!("[{:.3}, {:.3}] {}", b.x_pct, b.y_pct, b.text))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// 解析外部 OCR 命令的标准输出：自动兼容带坐标框的 JSON 与传统纯文本输出
pub fn parse_ocr_output(raw: &str) -> (String, Vec<OcrBox>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (String::new(), Vec::new());
    }

    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(val) = parse_json(trimmed) {
            let (explicit_text, arr_opt) = match &val {
                JsonValue::Object(_) => (
                    val.get("text").and_then(|v| v.as_str()).map(str::to_string),
                    val.get("boxes").and_then(|v| v.as_array()),
                ),
                JsonValue::Array(a) => (None, Some(a.as_slice())),
                _ => (None, None),
            };

            if let Some(arr) = arr_opt {
                let mut boxes = Vec::with_capacity(arr.len());
                for item in arr {
                    let Some(text) = item.get("text").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let Some(x_pct) = item.get("x_pct").and_then(|v| v.as_f64()) else {
                        continue;
                    };
                    let Some(y_pct) = item.get("y_pct").and_then(|v| v.as_f64()) else {
                        continue;
                    };
                    let w_pct = item
                        .get("w_pct")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0)
                        .clamp(0.0, 1.0);
                    let h_pct = item
                        .get("h_pct")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0)
                        .clamp(0.0, 1.0);
                    let confidence = item.get("confidence").and_then(|v| v.as_f64());
                    boxes.push(OcrBox {
                        text: text.to_string(),
                        x_pct: x_pct.clamp(0.0, 1.0),
                        y_pct: y_pct.clamp(0.0, 1.0),
                        w_pct,
                        h_pct,
                        confidence,
                    });
                }

                let text = explicit_text.unwrap_or_else(|| {
                    boxes
                        .iter()
                        .map(|b| b.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                });
                return (text, boxes);
            }
        }
    }

    (trimmed.to_string(), Vec::new())
}

pub struct OcrRunner {
    cmd: Option<String>,
    worker_url: Mutex<Option<String>>,
}

impl OcrRunner {
    pub fn new(cmd: Option<String>, worker_url: Option<String>) -> Self {
        Self {
            cmd,
            worker_url: Mutex::new(
                worker_url
                    .map(|u| u.trim().trim_end_matches('/').to_string())
                    .filter(|s| !s.is_empty()),
            ),
        }
    }

    pub fn set_worker_url(&self, worker_url: Option<String>) {
        if let Ok(mut g) = self.worker_url.lock() {
            *g = worker_url
                .map(|u| u.trim().trim_end_matches('/').to_string())
                .filter(|s| !s.is_empty());
        }
    }

    pub fn worker_url(&self) -> Option<String> {
        self.worker_url.lock().ok().and_then(|g| g.clone())
    }

    pub fn is_configured(&self) -> bool {
        self.cmd.is_some() || self.worker_url().is_some()
    }

    pub fn engine_name(&self) -> String {
        if let Some(ref c) = self.cmd {
            return c.clone();
        }
        if let Some(u) = self.worker_url() {
            return u;
        }
        "unconfigured".to_string()
    }

    /// 对当前最新 JPEG 截图执行 OCR（优先本地 `--ocr-cmd`，否则转发至远端 `--vision-worker`）
    pub fn recognize_jpeg(&self, jpeg_bytes: &[u8]) -> Result<OcrResult, String> {
        if let Some(ref cmd_path) = self.cmd {
            let tmp_file = temp_file_path("ocr", "jpg");
            fs::write(&tmp_file, jpeg_bytes).map_err(|e| format!("写入临时截图失败: {e}"))?;

            let started = Instant::now();
            let output = Command::new(cmd_path).arg(&tmp_file).output();
            let _ = fs::remove_file(&tmp_file);

            let output = output.map_err(|e| format!("调用 OCR 命令 '{cmd_path}' 失败: {e}"))?;
            let elapsed_ms = started.elapsed().as_millis();

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                return Err(format!("OCR 进程退出异常 ({}): {stderr}", output.status));
            }

            let raw = String::from_utf8_lossy(&output.stdout);
            let (text, boxes) = parse_ocr_output(&raw);
            return Ok(OcrResult {
                text,
                boxes,
                engine: cmd_path.clone(),
                elapsed_ms,
            });
        }

        if let Some(base_url) = self.worker_url() {
            let started = Instant::now();
            let (status, body) = http_post_binary(&base_url, "/ocr", "image/jpeg", jpeg_bytes)?;
            let elapsed_ms = started.elapsed().as_millis();
            if status != 200 {
                let err_txt = String::from_utf8_lossy(&body).trim().to_string();
                return Err(format!(
                    "远端 Vision Worker ({base_url}/ocr) 返回 HTTP {status}: {err_txt}"
                ));
            }
            let raw = String::from_utf8_lossy(&body);
            let engine = parse_json(&raw)
                .ok()
                .and_then(|v| v.get("engine").and_then(|e| e.as_str()).map(str::to_string))
                .unwrap_or_else(|| format!("remote:{base_url}"));
            let (text, boxes) = parse_ocr_output(&raw);
            return Ok(OcrResult {
                text,
                boxes,
                engine,
                elapsed_ms,
            });
        }

        Err(
            "未配置 OCR 引擎（可在网页「板端设备管理」填入 Vision Worker 地址，或配置本地 --ocr-cmd）"
                .to_string(),
        )
    }
}

/// 可选截图网格标尺与局部裁剪器（零 Rust 图形依赖，支持 `--annotate-cmd`、远端 `--vision-worker` 或宿主机 `ffmpeg`）
pub struct ImageAnnotator {
    cmd: Option<String>,
    worker_url: Mutex<Option<String>>,
}

impl ImageAnnotator {
    pub fn new(cmd: Option<String>, worker_url: Option<String>) -> Self {
        Self {
            cmd,
            worker_url: Mutex::new(
                worker_url
                    .map(|u| u.trim().trim_end_matches('/').to_string())
                    .filter(|s| !s.is_empty()),
            ),
        }
    }

    pub fn set_worker_url(&self, worker_url: Option<String>) {
        if let Ok(mut g) = self.worker_url.lock() {
            *g = worker_url
                .map(|u| u.trim().trim_end_matches('/').to_string())
                .filter(|s| !s.is_empty());
        }
    }

    pub fn worker_url(&self) -> Option<String> {
        self.worker_url.lock().ok().and_then(|g| g.clone())
    }

    pub fn is_configured(&self) -> bool {
        self.cmd.is_some() || self.worker_url().is_some()
    }

    /// 对 JPEG 执行可选局部裁剪与 0.1~0.9 全局标尺叠绘。
    /// 返回 `(jpeg_bytes, transformed, note)`；若当前环境无标注工具，自动安全回退原图。
    pub fn process_jpeg(
        &self,
        jpeg_bytes: &[u8],
        grid: bool,
        crop: Option<[f64; 4]>,
        cursor: Option<(f64, f64)>,
    ) -> (Vec<u8>, bool, String) {
        if !grid && crop.is_none() {
            return (jpeg_bytes.to_vec(), false, String::new());
        }

        let [x1, y1, x2, y2] = crop.unwrap_or([0.0, 0.0, 1.0, 1.0]);

        // 1. 优先使用用户配置的 --annotate-cmd（如 ./scripts/annotate_macos.sh）
        if let Some(ref cmd_path) = self.cmd {
            let in_file = temp_file_path("ann_in", "jpg");
            let out_file = temp_file_path("ann_out", "jpg");
            if fs::write(&in_file, jpeg_bytes).is_ok() {
                let mut cmd = Command::new(cmd_path);
                cmd.arg(&in_file)
                    .arg(&out_file)
                    .arg(if grid { "1" } else { "0" })
                    .arg(format!("{x1:.4}"))
                    .arg(format!("{y1:.4}"))
                    .arg(format!("{x2:.4}"))
                    .arg(format!("{y2:.4}"));
                if let Some((cx, cy)) = cursor {
                    cmd.arg(format!("{cx:.4}")).arg(format!("{cy:.4}"));
                }
                let ok = cmd.output().map(|o| o.status.success()).unwrap_or(false);
                let out_bytes = if ok { fs::read(&out_file).ok() } else { None };
                let _ = fs::remove_file(&in_file);
                let _ = fs::remove_file(&out_file);
                if let Some(bytes) = out_bytes {
                    if !bytes.is_empty() {
                        return (
                            bytes,
                            true,
                            format!(
                                "Applied annotator (grid={grid}, crop=[{x1:.2},{y1:.2},{x2:.2},{y2:.2}])."
                            ),
                        );
                    }
                }
            }
        }

        // 2. 转发至远端 --vision-worker（Win/Linux/Mac 上的 scripts/vision_worker.py）
        if let Some(base_url) = self.worker_url() {
            let mut path = format!(
                "/annotate?grid={}&x1={x1:.4}&y1={y1:.4}&x2={x2:.4}&y2={y2:.4}",
                if grid { 1 } else { 0 }
            );
            if let Some((cx, cy)) = cursor {
                path.push_str(&format!("&cx={cx:.4}&cy={cy:.4}"));
            }
            if let Ok((200, bytes)) = http_post_binary(&base_url, &path, "image/jpeg", jpeg_bytes) {
                if !bytes.is_empty() {
                    return (
                        bytes,
                        true,
                        format!(
                            "Applied remote vision worker annotator (grid={grid}, crop=[{x1:.2},{y1:.2},{x2:.2},{y2:.2}])."
                        ),
                    );
                }
            }
        }

        // 3. 尝试回退宿主机 ffmpeg（支持 crop + drawgrid）
        let in_file = temp_file_path("ff_in", "jpg");
        let out_file = temp_file_path("ff_out", "jpg");
        if fs::write(&in_file, jpeg_bytes).is_ok() {
            let mut filters = Vec::new();
            if crop.is_some() {
                let w_f = (x2 - x1).clamp(0.02, 1.0);
                let h_f = (y2 - y1).clamp(0.02, 1.0);
                filters.push(format!(
                    "crop=iw*{w_f:.4}:ih*{h_f:.4}:iw*{x1:.4}:ih*{y1:.4}"
                ));
            }
            if grid {
                filters.push("drawgrid=w=iw/10:h=ih/10:t=1:c=cyan@0.45".to_string());
            }
            let vf = filters.join(",");
            let ok = Command::new("ffmpeg")
                .args(["-y", "-loglevel", "error", "-i"])
                .arg(&in_file)
                .args(["-vf", &vf, "-frames:v", "1"])
                .arg(&out_file)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            let out_bytes = if ok { fs::read(&out_file).ok() } else { None };
            let _ = fs::remove_file(&in_file);
            let _ = fs::remove_file(&out_file);
            if let Some(bytes) = out_bytes {
                if !bytes.is_empty() {
                    return (
                        bytes,
                        true,
                        format!(
                            "Applied ffmpeg filter (grid={grid}, crop=[{x1:.2},{y1:.2},{x2:.2},{y2:.2}])."
                        ),
                    );
                }
            }
        }

        (
            jpeg_bytes.to_vec(),
            false,
            "Note: grid/crop requested, but no --annotate-cmd, --vision-worker, or ffmpeg is available on this host; returned full raw frame.".to_string(),
        )
    }
}

/// 零外部依赖极简 HTTP/1.1 二进制 POST 客户端（支持 `http://host:port[/prefix]`，专供板端卸载视觉任务）
fn http_post_binary(
    base_url: &str,
    rel_path: &str,
    content_type: &str,
    payload: &[u8],
) -> Result<(u16, Vec<u8>), String> {
    let rest = base_url
        .strip_prefix("http://")
        .ok_or_else(|| format!("vision-worker 仅支持 http:// 地址，收到: {base_url}"))?;
    let (host_port, base_prefix) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].trim_end_matches('/')),
        None => (rest, ""),
    };
    let addr_str = if host_port.contains(':') {
        host_port.to_string()
    } else {
        format!("{host_port}:80")
    };
    let full_path = format!("{base_prefix}{rel_path}");

    let sock_addr = addr_str
        .to_socket_addrs()
        .map_err(|e| format!("无法解析 vision-worker 地址 '{addr_str}': {e}"))?
        .next()
        .ok_or_else(|| format!("vision-worker 地址 '{addr_str}' 无可用 IP"))?;

    let mut stream = TcpStream::connect_timeout(&sock_addr, Duration::from_secs(5))
        .map_err(|e| format!("连接 vision-worker ({addr_str}) 失败: {e}"))?;
    let _ = stream.set_read_timeout(Some(VISION_HTTP_TIMEOUT));
    let _ = stream.set_write_timeout(Some(VISION_HTTP_TIMEOUT));

    let header = format!(
        "POST {full_path} HTTP/1.1\r\nHost: {host_port}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream
        .write_all(header.as_bytes())
        .and_then(|_| stream.write_all(payload))
        .map_err(|e| format!("发送请求到 vision-worker 失败: {e}"))?;

    let mut raw = Vec::new();
    stream
        .take((MAX_VISION_RESPONSE_BYTES + 16 * 1024) as u64)
        .read_to_end(&mut raw)
        .map_err(|e| format!("读取 vision-worker 响应失败: {e}"))?;

    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "vision-worker 返回了非标准 HTTP 响应".to_string())?;
    let head_str = String::from_utf8_lossy(&raw[..sep]);
    let status = head_str
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| "无法解析 vision-worker HTTP 状态码".to_string())?;

    let is_chunked = head_str
        .lines()
        .any(|l| l.to_ascii_lowercase().starts_with("transfer-encoding:") && l.to_ascii_lowercase().contains("chunked"));
    let body_slice = &raw[sep + 4..];
    let body = if is_chunked {
        decode_chunked_body(body_slice)
    } else {
        body_slice.to_vec()
    };

    Ok((status, body))
}

fn decode_chunked_body(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let Some(pos) = data.windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_str = String::from_utf8_lossy(&data[..pos]);
        let hex_part = size_str.split(';').next().unwrap_or("").trim();
        let Ok(chunk_len) = usize::from_str_radix(hex_part, 16) else {
            break;
        };
        data = &data[pos + 2..];
        if chunk_len == 0 || chunk_len > data.len() {
            break;
        }
        out.extend_from_slice(&data[..chunk_len]);
        data = &data[chunk_len..];
        if data.starts_with(b"\r\n") {
            data = &data[2..];
        }
    }
    out
}

fn temp_file_path(tag: &str, ext: &str) -> PathBuf {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "luckfox_kvm_{tag}_{}_{ts}.{ext}",
        std::process::id()
    ))
}
