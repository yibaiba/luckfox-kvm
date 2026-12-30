//! 零依赖 HTTP Basic Auth 鉴权、公网防暴破限流与安全操作审计模块
//! - 纯 Rust Base64 编解码 + 常量时间比对，避免引入额外加密库膨胀体积
//! - `AuthRateLimiter`：60 秒内同一 IP 连续认证失败 5 次自动封禁 180 秒（返回 HTTP 429），防公网暴破
//! - `AuditLog`：120 条环形安全审计流，记录认证失败、锁屏/重启、密码修改、OTA、AI MCP 调用等关键动作

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::json::escape_json_str;

pub struct BasicAuth {
    expected_credentials: String,
}

impl BasicAuth {
    pub fn new(user: &str, password: &str) -> Self {
        Self {
            expected_credentials: format!("{user}:{password}"),
        }
    }

    pub fn verify_header(&self, auth_header: Option<&str>) -> bool {
        let Some(header) = auth_header else {
            return false;
        };
        let Some(encoded) = header
            .strip_prefix("Basic ")
            .or_else(|| header.strip_prefix("basic "))
        else {
            return false;
        };
        let Some(decoded_bytes) = base64_decode(encoded.trim()) else {
            return false;
        };
        constant_time_eq(&decoded_bytes, self.expected_credentials.as_bytes())
    }
}

/// 公网防暴破限流器（滑动窗口失败计数 + 临时封禁）
#[derive(Debug, Clone)]
struct FailRecord {
    window_start: Instant,
    fails: u32,
    blocked_until: Option<Instant>,
}

pub struct AuthRateLimiter {
    max_fails: u32,
    window: Duration,
    lockout: Duration,
    records: Mutex<HashMap<String, FailRecord>>,
}

impl Default for AuthRateLimiter {
    fn default() -> Self {
        Self::new(5, Duration::from_secs(60), Duration::from_secs(180))
    }
}

impl AuthRateLimiter {
    pub fn new(max_fails: u32, window: Duration, lockout: Duration) -> Self {
        Self {
            max_fails: max_fails.max(1),
            window,
            lockout,
            records: Mutex::new(HashMap::new()),
        }
    }

    /// 检查客户端 IP 当前是否处于封禁期，若被封禁返回剩余秒数
    pub fn check_blocked(&self, ip: &str) -> Option<u64> {
        let Ok(mut map) = self.records.lock() else {
            return None;
        };
        let now = Instant::now();
        if let Some(rec) = map.get(ip) {
            if let Some(until) = rec.blocked_until {
                if until > now {
                    return Some(until.saturating_duration_since(now).as_secs().max(1));
                }
            }
        }
        // 已过封禁期则顺手清理
        if map.len() > 128 {
            map.retain(|_, r| {
                r.blocked_until.is_some_and(|u| u > now)
                    || now.saturating_duration_since(r.window_start) < self.window
            });
        }
        None
    }

    /// 记录一次认证失败，返回 `(当前窗口失败次数, 是否刚触发封禁, 封禁秒数)`
    pub fn record_failure(&self, ip: &str) -> (u32, bool, u64) {
        let Ok(mut map) = self.records.lock() else {
            return (1, false, 0);
        };
        let now = Instant::now();
        if map.len() >= 256 && !map.contains_key(ip) {
            map.retain(|_, r| {
                r.blocked_until.is_some_and(|u| u > now)
                    || now.saturating_duration_since(r.window_start) < self.window
            });
        }
        let rec = map.entry(ip.to_string()).or_insert_with(|| FailRecord {
            window_start: now,
            fails: 0,
            blocked_until: None,
        });
        if now.saturating_duration_since(rec.window_start) >= self.window {
            rec.window_start = now;
            rec.fails = 0;
            rec.blocked_until = None;
        }
        rec.fails += 1;
        if rec.fails >= self.max_fails {
            rec.blocked_until = Some(now + self.lockout);
            (rec.fails, true, self.lockout.as_secs())
        } else {
            (rec.fails, false, 0)
        }
    }

    /// 认证成功后清除该 IP 的失败计数
    pub fn record_success(&self, ip: &str) {
        if let Ok(mut map) = self.records.lock() {
            map.remove(ip);
        }
    }

    /// 返回当前被封禁中的 IP 数量
    pub fn active_lockouts(&self) -> usize {
        let Ok(map) = self.records.lock() else {
            return 0;
        };
        let now = Instant::now();
        map.values()
            .filter(|r| r.blocked_until.is_some_and(|u| u > now))
            .count()
    }
}

/// 关键操作安全审计日志（内存环形缓冲，固定上限不撑爆 RAM）
#[derive(Debug, Clone)]
pub struct AuditEntry {
    pub seq: u64,
    pub timestamp_ms: u128,
    pub ip: String,
    pub actor: &'static str,
    pub action: &'static str,
    pub ok: bool,
    pub detail: String,
}

pub struct AuditLog {
    capacity: usize,
    inner: Mutex<(u64, VecDeque<AuditEntry>)>,
}

impl AuditLog {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(16);
        Self {
            capacity: cap,
            inner: Mutex::new((0, VecDeque::with_capacity(cap))),
        }
    }

    pub fn record(
        &self,
        ip: &str,
        actor: &'static str,
        action: &'static str,
        ok: bool,
        detail: impl Into<String>,
    ) {
        let detail_s = detail.into();
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        println!(
            "[Audit] actor={actor} action={action} ok={ok} ip={ip} detail={detail_s}"
        );
        if let Ok(mut g) = self.inner.lock() {
            g.0 += 1;
            let seq = g.0;
            if g.1.len() >= self.capacity {
                g.1.pop_front();
            }
            g.1.push_back(AuditEntry {
                seq,
                timestamp_ms: ts,
                ip: ip.to_string(),
                actor,
                action,
                ok,
                detail: detail_s,
            });
        }
    }

    pub fn recent(&self, limit: usize) -> Vec<AuditEntry> {
        let Ok(g) = self.inner.lock() else {
            return Vec::new();
        };
        let n = limit.clamp(1, self.capacity);
        let skip = g.1.len().saturating_sub(n);
        g.1.iter().skip(skip).cloned().collect()
    }

    pub fn to_json(&self, limit: usize) -> String {
        let entries = self.recent(limit);
        let mut out = String::from("[");
        for (i, e) in entries.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&format!(
                r#"{{"seq":{},"timestamp_ms":{},"ip":"{}","actor":"{}","action":"{}","ok":{},"detail":"{}"}}"#,
                e.seq,
                e.timestamp_ms,
                escape_json_str(&e.ip),
                e.actor,
                e.action,
                e.ok,
                escape_json_str(&e.detail)
            ));
        }
        out.push(']');
        out
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let bytes: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if bytes.is_empty() || bytes.len() % 4 != 0 {
        return None;
    }

    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for chunk in bytes.chunks_exact(4) {
        let v0 = decode_b64_char(chunk[0])?;
        let v1 = decode_b64_char(chunk[1])?;
        out.push((v0 << 2) | (v1 >> 4));

        if chunk[2] != b'=' {
            let v2 = decode_b64_char(chunk[2])?;
            out.push((v1 << 4) | (v2 >> 2));
            if chunk[3] != b'=' {
                let v3 = decode_b64_char(chunk[3])?;
                out.push((v2 << 6) | v3);
            }
        } else if chunk[3] != b'=' {
            return None;
        }
    }
    Some(out)
}

fn decode_b64_char(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// 纯 Rust Base64 编码（用于 MCP `kvm_screenshot` 及纯键盘 Base64 终端注入）
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}
