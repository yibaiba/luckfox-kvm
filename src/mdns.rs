//! 零依赖纯 Rust 局域网 mDNS / DNS-SD 自动发现服务（RFC 6762 / RFC 6763）
//!
//! 监听标准组播 `224.0.0.251:5353`，无需安装 `avahi-daemon`，开箱即支持：
//! - iPhone / iPad / macOS (Bonjour)、Windows 10/11 原生 mDNS、Android 12+ 与 Linux；
//! - 直接解析 `http://luckfox-kvm.local:<port>`（自动应答 `A` 记录，IP 变动或 BLE 配网成功后主动广播）；
//! - 同时暴露 DNS-SD 服务浏览记录（`_http._tcp.local` 与 `_luckfox-kvm._tcp.local`，附带 `SRV`/`TXT`/`A`）。

use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::board::read_ipv4_interfaces;

pub const MDNS_MULTICAST_IP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
pub const MDNS_PORT: u16 = 5353;

const QTYPE_A: u16 = 1;
const QTYPE_PTR: u16 = 12;
const QTYPE_TXT: u16 = 16;
const QTYPE_SRV: u16 = 33;
const QTYPE_ANY: u16 = 255;

const CLASS_IN: u16 = 1;
const CLASS_IN_FLUSH: u16 = 0x8001;
const DEFAULT_TTL_SECS: u32 = 120;

/// 规范化主机名为 RFC 1123 小写标签（去掉 `.local` 后缀，非法字符转为 `-`）
pub fn sanitize_mdns_hostname(raw: &str) -> String {
    let stripped = raw
        .trim()
        .trim_end_matches('.')
        .trim_end_matches(".local")
        .trim_end_matches(".LOCAL");
    let mut out = String::with_capacity(stripped.len());
    for ch in stripped.chars() {
        let lc = ch.to_ascii_lowercase();
        if lc.is_ascii_alphanumeric() || lc == '-' {
            out.push(lc);
        } else if !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "luckfox-kvm".to_string()
    } else {
        trimmed
    }
}

#[derive(Debug, Clone)]
pub struct MdnsStatus {
    pub hostname: String,
    pub fqdn: String,
    pub url: String,
    pub port: u16,
    pub active_ip: String,
    pub running: bool,
    pub multicast_joined: bool,
    pub queries_answered: u64,
    pub announcements_sent: u64,
    pub last_error: String,
}

pub struct MdnsResponder {
    host_label: String,
    fqdn: String,
    http_port: u16,
    wifi_iface: String,
    simulated_only: bool,
    running: AtomicBool,
    multicast_joined: AtomicBool,
    announce_requested: AtomicBool,
    queries_answered: AtomicU64,
    announcements_sent: AtomicU64,
    state: Mutex<(Option<Ipv4Addr>, String)>,
}

impl MdnsResponder {
    pub fn new(
        hostname: &str,
        http_port: u16,
        wifi_iface: String,
        simulated_only: bool,
    ) -> Arc<Self> {
        let host_label = sanitize_mdns_hostname(hostname);
        let fqdn = format!("{host_label}.local");
        let init_ip = pick_best_lan_ipv4(&wifi_iface);
        Arc::new(Self {
            host_label,
            fqdn,
            http_port,
            wifi_iface,
            simulated_only,
            running: AtomicBool::new(false),
            multicast_joined: AtomicBool::new(false),
            announce_requested: AtomicBool::new(false),
            queries_answered: AtomicU64::new(0),
            announcements_sent: AtomicU64::new(0),
            state: Mutex::new((init_ip, String::new())),
        })
    }

    pub fn fqdn(&self) -> &str {
        &self.fqdn
    }

    pub fn url(&self) -> String {
        if self.http_port == 80 {
            format!("http://{}", self.fqdn)
        } else {
            format!("http://{}:{}", self.fqdn, self.http_port)
        }
    }

    /// 主动触发一次 mDNS 宣告（例如 BLE 无网配网获取新 Wi-Fi IP 后立即广播）
    pub fn announce_now(&self) {
        self.announce_requested.store(true, Ordering::Release);
    }

    pub fn status(&self) -> MdnsStatus {
        let (ip_opt, last_err) = self
            .state
            .lock()
            .map(|g| (g.0, g.1.clone()))
            .unwrap_or((None, String::new()));
        MdnsStatus {
            hostname: self.host_label.clone(),
            fqdn: self.fqdn.clone(),
            url: self.url(),
            port: self.http_port,
            active_ip: ip_opt.map(|ip| ip.to_string()).unwrap_or_default(),
            running: self.running.load(Ordering::Relaxed),
            multicast_joined: self.multicast_joined.load(Ordering::Relaxed),
            queries_answered: self.queries_answered.load(Ordering::Relaxed),
            announcements_sent: self.announcements_sent.load(Ordering::Relaxed),
            last_error: last_err,
        }
    }

    /// 后台启动 UDP 224.0.0.251:5353 mDNS 应答线程（极低 CPU / 内存占用）
    pub fn spawn(self: &Arc<Self>) {
        if self.simulated_only
            || self
                .running
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return;
        }
        let responder = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("kvm-mdns".to_string())
            .spawn(move || {
                let sock = match bind_mdns_socket() {
                    Ok(s) => s,
                    Err(e) => {
                        if let Ok(mut g) = responder.state.lock() {
                            g.1 = e;
                        }
                        responder.running.store(false, Ordering::Release);
                        return;
                    }
                };
                let mcast_dst = SocketAddrV4::new(MDNS_MULTICAST_IP, MDNS_PORT);
                let mut joined_ips: Vec<Ipv4Addr> = Vec::new();
                let mut last_net_check = Instant::now() - Duration::from_secs(30);
                let mut cur_ip: Option<Ipv4Addr> = None;
                let mut last_ip: Option<Ipv4Addr> = None;
                let mut last_announce = Instant::now() - Duration::from_secs(60);
                let mut startup_burst = 3u8;
                let mut buf = [0u8; 1500];

                loop {
                    let manual_req = responder.announce_requested.swap(false, Ordering::AcqRel);
                    // [FW-P0-6 FIXED] 仅每 5 秒或收到主动宣告请求时才刷新网卡 IP 与组播成员，严禁每收一个 UDP 包就 fork `ip`！
                    if manual_req || last_net_check.elapsed() >= Duration::from_secs(5) {
                        last_net_check = Instant::now();
                        cur_ip = pick_best_lan_ipv4(&responder.wifi_iface);
                        let ip_changed = cur_ip.is_some() && cur_ip != last_ip;
                        if ip_changed {
                            last_ip = cur_ip;
                            startup_burst = 3;
                            if let Ok(mut g) = responder.state.lock() {
                                g.0 = cur_ip;
                            }
                        }
                        let join_err = sync_multicast_memberships(&sock, &mut joined_ips);
                        let has_mcast = !joined_ips.is_empty();
                        responder
                            .multicast_joined
                            .store(has_mcast, Ordering::Relaxed);
                        if let Ok(mut g) = responder.state.lock() {
                            if has_mcast {
                                g.1.clear();
                            } else if let Some(err) = join_err {
                                g.1 = err;
                            }
                        }
                    }

                    if let Some(ip) = cur_ip {
                        if manual_req
                            || (startup_burst > 0
                                && last_announce.elapsed() >= Duration::from_secs(1))
                            || last_announce.elapsed() >= Duration::from_secs(45)
                        {
                            if startup_burst > 0 {
                                startup_burst -= 1;
                            }
                            last_announce = Instant::now();
                            let pkt = build_announcement_packet(
                                &responder.host_label,
                                responder.http_port,
                                ip,
                            );
                            let _ = set_multicast_if_v4(&sock, ip);
                            if sock.send_to(&pkt, mcast_dst).is_ok() {
                                responder.announcements_sent.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }

                    match sock.recv_from(&mut buf) {
                        Ok((n, src)) if n >= 12 => {
                            let Some(ip) = cur_ip else {
                                continue;
                            };
                            let legacy_unicast = src.port() != MDNS_PORT;
                            if let Some((reply, unicast)) = handle_mdns_query(
                                &buf[..n],
                                &responder.host_label,
                                responder.http_port,
                                ip,
                                legacy_unicast,
                            ) {
                                let target = if unicast || legacy_unicast {
                                    src
                                } else {
                                    let _ = set_multicast_if_v4(&sock, ip);
                                    std::net::SocketAddr::V4(mcast_dst)
                                };
                                if sock.send_to(&reply, target).is_ok() {
                                    responder.queries_answered.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) => {}
                        Err(e) => {
                            if let Ok(mut g) = responder.state.lock() {
                                g.1 = format!("mDNS 接收异常: {e}");
                            }
                            thread::sleep(Duration::from_secs(1));
                        }
                    }
                }
            });
    }
}

/// 挑选板端最适合局域网自动发现的 IPv4（优先 Wi-Fi `wlan0`，其次以太网 `eth*` / `en*`，最后 `usb0`）
pub fn pick_best_lan_ipv4(wifi_iface: &str) -> Option<Ipv4Addr> {
    let ifaces = read_ipv4_interfaces();
    let pick = ifaces
        .iter()
        .find(|i| i.iface == wifi_iface)
        .or_else(|| ifaces.iter().find(|i| i.iface.starts_with("wl")))
        .or_else(|| {
            ifaces
                .iter()
                .find(|i| i.iface.starts_with("eth") || i.iface.starts_with("en"))
        })
        .or_else(|| ifaces.first())?;
    pick.ip.parse::<Ipv4Addr>().ok()
}

/// 构造 RFC 6762 启动/变动主动宣告报文（同时通告 `A`、`_http._tcp` 及 `_luckfox-kvm._tcp` 的 `PTR`/`SRV`/`TXT`）
pub fn build_announcement_packet(host_label: &str, http_port: u16, ip: Ipv4Addr) -> Vec<u8> {
    let fqdn = format!("{host_label}.local");
    let http_svc = "_http._tcp.local";
    let kvm_svc = "_luckfox-kvm._tcp.local";
    let http_inst = format!("Luckfox KVM ({host_label}).{http_svc}");
    let kvm_inst = format!("Luckfox KVM ({host_label}).{kvm_svc}");
    let txt_entries = [
        "path=/",
        "mcp=/mcp",
        concat!("ver=", env!("CARGO_PKG_VERSION")),
    ];

    let mut answers = Vec::new();
    answers.push(encode_rr_a(&fqdn, ip, DEFAULT_TTL_SECS, true));
    answers.push(encode_rr_ptr(http_svc, &http_inst, DEFAULT_TTL_SECS));
    answers.push(encode_rr_ptr(kvm_svc, &kvm_inst, DEFAULT_TTL_SECS));
    answers.push(encode_rr_srv(&http_inst, http_port, &fqdn, DEFAULT_TTL_SECS, true));
    answers.push(encode_rr_txt(&http_inst, &txt_entries, DEFAULT_TTL_SECS, true));
    answers.push(encode_rr_srv(&kvm_inst, http_port, &fqdn, DEFAULT_TTL_SECS, true));
    answers.push(encode_rr_txt(&kvm_inst, &txt_entries, DEFAULT_TTL_SECS, true));

    assemble_dns_response(0, &[], &answers, &[])
}

/// 解析入站 mDNS 查询包；若命中本机 `.local` 或 `_http._tcp.local` / `_luckfox-kvm._tcp.local`，
/// 返回 `(DNS 响应字节, 是否请求单播回复)`
pub fn handle_mdns_query(
    packet: &[u8],
    host_label: &str,
    http_port: u16,
    ip: Ipv4Addr,
    echo_question: bool,
) -> Option<(Vec<u8>, bool)> {
    if packet.len() < 12 {
        return None;
    }
    let tx_id = u16::from_be_bytes([packet[0], packet[1]]);
    let flags = u16::from_be_bytes([packet[2], packet[3]]);
    // QR bit (0x8000) == 1 表示是别人的响应包，忽略
    if (flags & 0x8000) != 0 {
        return None;
    }
    let qdcount = u16::from_be_bytes([packet[4], packet[5]]) as usize;
    if qdcount == 0 || qdcount > 32 {
        return None;
    }

    let fqdn = format!("{host_label}.local");
    let http_svc = "_http._tcp.local";
    let kvm_svc = "_luckfox-kvm._tcp.local";
    let meta_svc = "_services._dns-sd._udp.local";
    let http_inst = format!("Luckfox KVM ({host_label}).{http_svc}");
    let kvm_inst = format!("Luckfox KVM ({host_label}).{kvm_svc}");

    let mut offset = 12usize;
    let mut answers = Vec::new();
    let mut additionals = Vec::new();
    let mut matched_questions = Vec::new();
    let mut want_unicast = false;
    let mut added_a = false;
    let mut added_http_srv_txt = false;
    let mut added_kvm_srv_txt = false;
    let flush = !echo_question; // RFC 6762 §6.7: legacy unicast 禁止置位 cache-flush

    for _ in 0..qdcount {
        let (qname, next_off) = decode_dns_name(packet, offset)?;
        if next_off + 4 > packet.len() {
            return None;
        }
        let qtype = u16::from_be_bytes([packet[next_off], packet[next_off + 1]]);
        let qclass_raw = u16::from_be_bytes([packet[next_off + 2], packet[next_off + 3]]);
        offset = next_off + 4;

        let qu = (qclass_raw & 0x8000) != 0;
        let qclass = qclass_raw & 0x7FFF;
        if qclass != CLASS_IN && qclass != QTYPE_ANY {
            continue;
        }

        let ql = qname.to_ascii_lowercase();
        let mut matched = false;

        if ql == fqdn && (qtype == QTYPE_A || qtype == QTYPE_ANY) {
            if !added_a {
                answers.push(encode_rr_a(&fqdn, ip, DEFAULT_TTL_SECS, flush));
                added_a = true;
            }
            matched = true;
        } else if ql == meta_svc && (qtype == QTYPE_PTR || qtype == QTYPE_ANY) {
            answers.push(encode_rr_ptr(meta_svc, http_svc, DEFAULT_TTL_SECS));
            answers.push(encode_rr_ptr(meta_svc, kvm_svc, DEFAULT_TTL_SECS));
            matched = true;
        } else if (ql == http_svc || ql == kvm_svc) && (qtype == QTYPE_PTR || qtype == QTYPE_ANY) {
            let is_http = ql == http_svc;
            let inst = if is_http { &http_inst } else { &kvm_inst };
            let added_flag = if is_http {
                &mut added_http_srv_txt
            } else {
                &mut added_kvm_srv_txt
            };
            answers.push(encode_rr_ptr(&ql, inst, DEFAULT_TTL_SECS));
            if !*added_flag {
                additionals.push(encode_rr_srv(inst, http_port, &fqdn, DEFAULT_TTL_SECS, flush));
                additionals.push(encode_rr_txt(
                    inst,
                    &[
                        "path=/",
                        "mcp=/mcp",
                        concat!("ver=", env!("CARGO_PKG_VERSION")),
                    ],
                    DEFAULT_TTL_SECS,
                    flush,
                ));
                *added_flag = true;
            }
            if !added_a {
                additionals.push(encode_rr_a(&fqdn, ip, DEFAULT_TTL_SECS, flush));
                added_a = true;
            }
            matched = true;
        } else if (ql == http_inst.to_ascii_lowercase() || ql == kvm_inst.to_ascii_lowercase())
            && matches!(qtype, QTYPE_SRV | QTYPE_TXT | QTYPE_ANY)
        {
            let inst = if ql == http_inst.to_ascii_lowercase() {
                &http_inst
            } else {
                &kvm_inst
            };
            if qtype == QTYPE_SRV || qtype == QTYPE_ANY {
                answers.push(encode_rr_srv(inst, http_port, &fqdn, DEFAULT_TTL_SECS, flush));
                if !added_a {
                    additionals.push(encode_rr_a(&fqdn, ip, DEFAULT_TTL_SECS, flush));
                    added_a = true;
                }
            }
            if qtype == QTYPE_TXT || qtype == QTYPE_ANY {
                answers.push(encode_rr_txt(
                    inst,
                    &[
                        "path=/",
                        "mcp=/mcp",
                        concat!("ver=", env!("CARGO_PKG_VERSION")),
                    ],
                    DEFAULT_TTL_SECS,
                    flush,
                ));
            }
            matched = true;
        }

        if matched {
            if qu {
                want_unicast = true;
            }
            if echo_question {
                // 重新无压缩编码回显问题，避免原始报文中的压缩指针在新响应中偏移失效
                let mut q_enc = encode_dns_name(&qname);
                q_enc.extend_from_slice(&qtype.to_be_bytes());
                q_enc.extend_from_slice(&qclass.to_be_bytes());
                matched_questions.push(q_enc);
            }
        }
    }

    if answers.is_empty() {
        return None;
    }

    let resp_id = if echo_question { tx_id } else { 0 };
    let pkt = assemble_dns_response(resp_id, &matched_questions, &answers, &additionals);
    Some((pkt, want_unicast || echo_question))
}

fn assemble_dns_response(
    tx_id: u16,
    questions: &[Vec<u8>],
    answers: &[Vec<u8>],
    additionals: &[Vec<u8>],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(256);
    out.extend_from_slice(&tx_id.to_be_bytes());
    out.extend_from_slice(&0x8400u16.to_be_bytes()); // QR=1, AA=1 (Authoritative Answer)
    out.extend_from_slice(&(questions.len() as u16).to_be_bytes());
    out.extend_from_slice(&(answers.len() as u16).to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT = 0
    out.extend_from_slice(&(additionals.len() as u16).to_be_bytes());
    for q in questions {
        out.extend_from_slice(q);
    }
    for rr in answers {
        out.extend_from_slice(rr);
    }
    for rr in additionals {
        out.extend_from_slice(rr);
    }
    out
}

/// 解码 RFC 1035 DNS 域名（支持压缩指针 `0xC0` 与循环防死锁保护）
pub fn decode_dns_name(packet: &[u8], start: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut pos = start;
    let mut end_pos = None;
    let mut jumps = 0u8;

    loop {
        if pos >= packet.len() || jumps > 12 {
            return None;
        }
        let len = packet[pos];
        if len == 0 {
            let next = end_pos.unwrap_or(pos + 1);
            return Some((labels.join("."), next));
        }
        if (len & 0xC0) == 0xC0 {
            if pos + 1 >= packet.len() {
                return None;
            }
            let ptr = (((len & 0x3F) as usize) << 8) | (packet[pos + 1] as usize);
            if end_pos.is_none() {
                end_pos = Some(pos + 2);
            }
            pos = ptr;
            jumps += 1;
            continue;
        }
        let l = len as usize;
        if pos + 1 + l > packet.len() {
            return None;
        }
        let label = std::str::from_utf8(&packet[pos + 1..pos + 1 + l]).ok()?;
        labels.push(label.to_string());
        pos += 1 + l;
    }
}

pub fn encode_dns_name(name: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len() + 2);
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() {
            continue;
        }
        let b = label.as_bytes();
        let take = b.len().min(63);
        out.push(take as u8);
        out.extend_from_slice(&b[..take]);
    }
    out.push(0);
    out
}

fn encode_rr(name: &str, rtype: u16, rclass: u16, ttl: u32, rdata: &[u8]) -> Vec<u8> {
    let mut rr = encode_dns_name(name);
    rr.extend_from_slice(&rtype.to_be_bytes());
    rr.extend_from_slice(&rclass.to_be_bytes());
    rr.extend_from_slice(&ttl.to_be_bytes());
    rr.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    rr.extend_from_slice(rdata);
    rr
}

fn encode_rr_a(name: &str, ip: Ipv4Addr, ttl: u32, flush: bool) -> Vec<u8> {
    encode_rr(
        name,
        QTYPE_A,
        if flush { CLASS_IN_FLUSH } else { CLASS_IN },
        ttl,
        &ip.octets(),
    )
}

fn encode_rr_ptr(service: &str, instance: &str, ttl: u32) -> Vec<u8> {
    let rdata = encode_dns_name(instance);
    encode_rr(service, QTYPE_PTR, CLASS_IN, ttl, &rdata)
}

fn encode_rr_srv(instance: &str, port: u16, target: &str, ttl: u32, flush: bool) -> Vec<u8> {
    let mut rdata = Vec::with_capacity(6 + target.len() + 2);
    rdata.extend_from_slice(&0u16.to_be_bytes()); // priority
    rdata.extend_from_slice(&0u16.to_be_bytes()); // weight
    rdata.extend_from_slice(&port.to_be_bytes());
    rdata.extend_from_slice(&encode_dns_name(target));
    encode_rr(
        instance,
        QTYPE_SRV,
        if flush { CLASS_IN_FLUSH } else { CLASS_IN },
        ttl,
        &rdata,
    )
}

fn encode_rr_txt(instance: &str, entries: &[&str], ttl: u32, flush: bool) -> Vec<u8> {
    let mut rdata = Vec::new();
    for &entry in entries {
        let b = entry.as_bytes();
        let take = b.len().min(255);
        rdata.push(take as u8);
        rdata.extend_from_slice(&b[..take]);
    }
    if rdata.is_empty() {
        rdata.push(0);
    }
    encode_rr(
        instance,
        QTYPE_TXT,
        if flush { CLASS_IN_FLUSH } else { CLASS_IN },
        ttl,
        &rdata,
    )
}

/// 绑定共享端口 `0.0.0.0:5353`（纯 Rust 零外部 crate；组播成员按活动网卡 IP 动态加入，避免无默认路由时退出）
fn bind_mdns_socket() -> Result<UdpSocket, String> {
    #[cfg(unix)]
    let sock = unix_bind_reuse_udp(MDNS_PORT)?;
    #[cfg(not(unix))]
    let sock = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MDNS_PORT))
        .map_err(|e| format!("绑定 UDP 5353 失败: {e}"))?;

    let _ = sock.set_multicast_ttl_v4(255);
    let _ = sock.set_multicast_loop_v4(true);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(800)));
    Ok(sock)
}

/// 按当前每个活跃 IPv4 网卡（`wlan0`/`eth0`/`usb0`）显式加入 `224.0.0.251` 组播组；
/// 解决嵌入式 Linux 无默认路由时 `join_multicast_v4(224.0.0.251, 0.0.0.0)` 返回 `ENODEV` 的问题。
fn sync_multicast_memberships(sock: &UdpSocket, joined_ips: &mut Vec<Ipv4Addr>) -> Option<String> {
    let mut active: Vec<Ipv4Addr> = read_ipv4_interfaces()
        .into_iter()
        .filter_map(|i| i.ip.parse::<Ipv4Addr>().ok())
        .collect();
    if active.is_empty() {
        active.push(Ipv4Addr::UNSPECIFIED);
    }
    // 清理已下线网卡 IP 并主动退组，防止长期 DHCP 换 IP 超出 igmp_max_memberships (20)
    joined_ips.retain(|ip| {
        if active.contains(ip) {
            true
        } else {
            let _ = sock.leave_multicast_v4(&MDNS_MULTICAST_IP, ip);
            false
        }
    });

    let mut last_err: Option<String> = None;
    for ip in active {
        if joined_ips.contains(&ip) {
            continue;
        }
        match sock.join_multicast_v4(&MDNS_MULTICAST_IP, &ip) {
            Ok(()) => joined_ips.push(ip),
            Err(e) => {
                // EADDRINUSE 表示已经加入过该组播组
                if e.raw_os_error() == Some(98) || e.raw_os_error() == Some(48) {
                    joined_ips.push(ip);
                } else {
                    last_err = Some(format!("加入组播 224.0.0.251 ({ip}) 失败: {e}"));
                }
            }
        }
    }
    last_err
}

#[cfg(unix)]
fn set_multicast_if_v4(sock: &UdpSocket, iface_ip: Ipv4Addr) -> Result<(), std::io::Error> {
    use std::os::unix::io::AsRawFd;

    const IPPROTO_IP: i32 = 0;
    #[cfg(target_os = "linux")]
    const IP_MULTICAST_IF: i32 = 32;
    #[cfg(target_os = "macos")]
    const IP_MULTICAST_IF: i32 = 9;

    extern "C" {
        fn setsockopt(fd: i32, level: i32, optname: i32, optval: *const u8, optlen: u32) -> i32;
    }

    let octets = iface_ip.octets();
    let rc = unsafe {
        setsockopt(
            sock.as_raw_fd(),
            IPPROTO_IP,
            IP_MULTICAST_IF,
            octets.as_ptr(),
            octets.len() as u32,
        )
    };
    if rc < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(unix))]
fn set_multicast_if_v4(_sock: &UdpSocket, _iface_ip: Ipv4Addr) -> Result<(), std::io::Error> {
    Ok(())
}

#[cfg(unix)]
fn unix_bind_reuse_udp(port: u16) -> Result<UdpSocket, String> {
    use std::mem;
    use std::os::unix::io::FromRawFd;

    const AF_INET: i32 = 2;
    const SOCK_DGRAM: i32 = 2;

    #[cfg(target_os = "linux")]
    const SOL_SOCKET: i32 = 1;
    #[cfg(target_os = "linux")]
    const SO_REUSEADDR: i32 = 2;
    #[cfg(target_os = "linux")]
    const SO_REUSEPORT: i32 = 15;

    #[cfg(target_os = "macos")]
    const SOL_SOCKET: i32 = 0xFFFF;
    #[cfg(target_os = "macos")]
    const SO_REUSEADDR: i32 = 0x0004;
    #[cfg(target_os = "macos")]
    const SO_REUSEPORT: i32 = 0x0200;

    #[cfg(target_os = "linux")]
    #[repr(C)]
    struct SockAddrIn {
        sin_family: u16,
        sin_port: u16,
        sin_addr: u32,
        sin_zero: [u8; 8],
    }

    #[cfg(target_os = "macos")]
    #[repr(C)]
    struct SockAddrIn {
        sin_len: u8,
        sin_family: u8,
        sin_port: u16,
        sin_addr: u32,
        sin_zero: [u8; 8],
    }

    extern "C" {
        fn socket(domain: i32, ty: i32, protocol: i32) -> i32;
        fn setsockopt(fd: i32, level: i32, optname: i32, optval: *const u8, optlen: u32) -> i32;
        fn bind(fd: i32, addr: *const u8, addrlen: u32) -> i32;
        fn close(fd: i32) -> i32;
    }

    let fd = unsafe { socket(AF_INET, SOCK_DGRAM, 0) };
    if fd < 0 {
        return Err(format!(
            "创建 mDNS UDP 套接字失败: {}",
            std::io::Error::last_os_error()
        ));
    }
    let yes: i32 = 1;
    unsafe {
        let _ = setsockopt(
            fd,
            SOL_SOCKET,
            SO_REUSEADDR,
            &yes as *const i32 as *const u8,
            mem::size_of::<i32>() as u32,
        );
        let _ = setsockopt(
            fd,
            SOL_SOCKET,
            SO_REUSEPORT,
            &yes as *const i32 as *const u8,
            mem::size_of::<i32>() as u32,
        );
    }

    #[cfg(target_os = "linux")]
    let addr = SockAddrIn {
        sin_family: AF_INET as u16,
        sin_port: port.to_be(),
        sin_addr: 0,
        sin_zero: [0; 8],
    };
    #[cfg(target_os = "macos")]
    let addr = SockAddrIn {
        sin_len: mem::size_of::<SockAddrIn>() as u8,
        sin_family: AF_INET as u8,
        sin_port: port.to_be(),
        sin_addr: 0,
        sin_zero: [0; 8],
    };

    if unsafe {
        bind(
            fd,
            &addr as *const SockAddrIn as *const u8,
            mem::size_of::<SockAddrIn>() as u32,
        )
    } < 0
    {
        let err = std::io::Error::last_os_error();
        unsafe { close(fd) };
        return Err(format!("绑定 mDNS UDP:{port} 失败: {err}"));
    }

    // SAFETY: fd 是刚成功创建并 bind 的独立有效 UDP 套接字描述符
    Ok(unsafe { UdpSocket::from_raw_fd(fd) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_query(tx_id: u16, name: &str, qtype: u16, unicast: bool) -> Vec<u8> {
        let mut pkt = Vec::new();
        pkt.extend_from_slice(&tx_id.to_be_bytes());
        pkt.extend_from_slice(&0u16.to_be_bytes()); // standard query
        pkt.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT = 1
        pkt.extend_from_slice(&0u16.to_be_bytes());
        pkt.extend_from_slice(&0u16.to_be_bytes());
        pkt.extend_from_slice(&0u16.to_be_bytes());
        pkt.extend_from_slice(&encode_dns_name(name));
        pkt.extend_from_slice(&qtype.to_be_bytes());
        let cls = if unicast { CLASS_IN_FLUSH } else { CLASS_IN };
        pkt.extend_from_slice(&cls.to_be_bytes());
        pkt
    }

    #[test]
    fn test_mdns_hostname_sanitization() {
        assert_eq!(sanitize_mdns_hostname("Luckfox-KVM.local"), "luckfox-kvm");
        assert_eq!(sanitize_mdns_hostname("My Lab KVM!"), "my-lab-kvm");
        assert_eq!(sanitize_mdns_hostname("..."), "luckfox-kvm");
    }

    #[test]
    fn test_mdns_a_query_case_insensitive_and_ip_answer() {
        let ip = Ipv4Addr::new(192, 168, 50, 88);
        let q = build_query(0x1234, "LUCKFOX-KVM.LOCAL", QTYPE_A, true);
        let (rsp, unicast) =
            handle_mdns_query(&q, "luckfox-kvm", 8080, ip, false).expect("A answer");
        assert!(unicast);
        // Header: QR=1, AA=1, ANCOUNT=1
        assert_eq!(u16::from_be_bytes([rsp[2], rsp[3]]), 0x8400);
        assert_eq!(u16::from_be_bytes([rsp[6], rsp[7]]), 1);
        assert_eq!(&rsp[rsp.len() - 4..], &[192, 168, 50, 88]);

        // 不相关域名不响应
        let other = build_query(0, "printer.local", QTYPE_A, false);
        assert!(handle_mdns_query(&other, "luckfox-kvm", 8080, ip, false).is_none());
    }

    #[test]
    fn test_mdns_dnssd_ptr_query_includes_srv_txt_and_a_additionals() {
        let ip = Ipv4Addr::new(10, 0, 1, 42);
        let q = build_query(0, "_http._tcp.local", QTYPE_PTR, false);
        let (rsp, unicast) =
            handle_mdns_query(&q, "luckfox-kvm", 8080, ip, false).expect("PTR answer");
        assert!(!unicast);
        // ANCOUNT=1 (PTR), ARCOUNT=3 (SRV + TXT + A)
        assert_eq!(u16::from_be_bytes([rsp[6], rsp[7]]), 1);
        assert_eq!(u16::from_be_bytes([rsp[10], rsp[11]]), 3);
        assert!(rsp.windows(8).any(|w| w == b"mcp=/mcp"));
        assert!(rsp.windows(4).any(|w| w == [10, 0, 1, 42]));
    }

    #[test]
    fn test_mdns_announcement_packet_and_name_compression_decode() {
        let pkt = build_announcement_packet("luckfox-kvm", 8080, Ipv4Addr::new(172, 32, 0, 93));
        assert_eq!(u16::from_be_bytes([pkt[6], pkt[7]]), 7);
        // 构造带压缩指针的 DNS 名称包检验 decode_dns_name
        let mut comp = vec![0u8; 12];
        comp.extend_from_slice(b"\x05local\x00"); // offset 12
        let ptr_start = comp.len();
        comp.extend_from_slice(b"\x0bluckfox-kvm\xC0\x0C"); // pointer -> offset 12
        let (name, next) = decode_dns_name(&comp, ptr_start).expect("compressed decode");
        assert_eq!(name, "luckfox-kvm.local");
        assert_eq!(next, comp.len());
    }

    #[test]
    fn test_mdns_legacy_unicast_clears_cache_flush_and_echoes_question() {
        let ip = Ipv4Addr::new(192, 168, 1, 55);
        let q = build_query(0xBEEF, "luckfox-kvm.local", QTYPE_A, false);
        let (rsp, unicast) =
            handle_mdns_query(&q, "luckfox-kvm", 8080, ip, true).expect("legacy unicast A");
        assert!(unicast);
        // Legacy unicast must preserve TX ID & echo QDCOUNT = 1
        assert_eq!(u16::from_be_bytes([rsp[0], rsp[1]]), 0xBEEF);
        assert_eq!(u16::from_be_bytes([rsp[4], rsp[5]]), 1);
        assert_eq!(u16::from_be_bytes([rsp[6], rsp[7]]), 1);
        // Must NOT set cache-flush bit (0x8001) on legacy unicast answer
        assert!(!rsp.windows(2).any(|w| w == CLASS_IN_FLUSH.to_be_bytes()));
    }
}
