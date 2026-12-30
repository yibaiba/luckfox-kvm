//! 零外部依赖纯 Rust ISO/IEC 18004 QR Code（Version 1~6, ECC Level L, Byte 模式）SVG 生成器
//! - 支持最长 134 字节 UTF-8 文本/URL（覆盖所有局域网 IP、Tailscale 与内网穿透地址）
//! - 完整 GF(256) Reed-Solomon 纠错编码 + 8 掩码罚分择优 + 标准 Finder/Timing/Alignment/Format 写入
//! - 输出极简清晰矢量 `<svg>`，手机原生相机 / 微信扫码毫秒级识别，无需任何前端第三方库或联网 CDN

/// QR 版本参数表（ECC Level L，ISO/IEC 18004 Table 9）
struct QrVersionSpec {
    version: usize,
    size: usize,
    data_codewords: usize,
    ec_per_block: usize,
    blocks: usize,
    align_pos: Option<usize>,
}

const SPECS: [QrVersionSpec; 6] = [
    QrVersionSpec { version: 1, size: 21, data_codewords: 19, ec_per_block: 7, blocks: 1, align_pos: None },
    QrVersionSpec { version: 2, size: 25, data_codewords: 34, ec_per_block: 10, blocks: 1, align_pos: Some(18) },
    QrVersionSpec { version: 3, size: 29, data_codewords: 55, ec_per_block: 15, blocks: 1, align_pos: Some(22) },
    QrVersionSpec { version: 4, size: 33, data_codewords: 80, ec_per_block: 20, blocks: 1, align_pos: Some(26) },
    QrVersionSpec { version: 5, size: 37, data_codewords: 108, ec_per_block: 26, blocks: 1, align_pos: Some(30) },
    QrVersionSpec { version: 6, size: 41, data_codewords: 136, ec_per_block: 18, blocks: 2, align_pos: Some(34) },
];

pub struct QrMatrix {
    pub version: usize,
    pub size: usize,
    pub modules: Vec<bool>,
}

impl QrMatrix {
    pub fn get(&self, x: usize, y: usize) -> bool {
        self.modules[y * self.size + x]
    }
}

/// 将任意 UTF-8 字符串（<= 134 字节）编码为标准 QR Code 矩阵
pub fn encode_qr(text: &str) -> Result<QrMatrix, String> {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return Err("二维码内容不能为空".to_string());
    }
    // Byte 模式头部占 4(mode) + 8(count) = 12 bit -> 至少需 bytes.len() + 2 字节容量
    let Some(spec) = SPECS.iter().find(|s| bytes.len() + 2 <= s.data_codewords) else {
        return Err("二维码内容过长（当前上限 134 字节）".to_string());
    };

    // 1. 构造数据码字流 (Mode 0100 + 8-bit length + payload + terminator + 0xEC/0x11 padding)
    let mut bits = Vec::with_capacity(spec.data_codewords * 8);
    push_bits(&mut bits, 0b0100, 4);
    push_bits(&mut bits, bytes.len() as u32, 8);
    for &b in bytes {
        push_bits(&mut bits, b as u32, 8);
    }
    let cap_bits = spec.data_codewords * 8;
    let term = (cap_bits - bits.len()).min(4);
    push_bits(&mut bits, 0, term);
    while bits.len() % 8 != 0 {
        bits.push(false);
    }
    let mut data = Vec::with_capacity(spec.data_codewords);
    for chunk in bits.chunks_exact(8) {
        let mut byte = 0u8;
        for &bit in chunk {
            byte = (byte << 1) | u8::from(bit);
        }
        data.push(byte);
    }
    let mut pad_toggle = false;
    while data.len() < spec.data_codewords {
        data.push(if pad_toggle { 0x11 } else { 0xEC });
        pad_toggle = !pad_toggle;
    }

    // 2. 分块计算 GF(256) Reed-Solomon 纠错码并按规范交织
    let block_data_len = spec.data_codewords / spec.blocks;
    let mut data_blocks = Vec::with_capacity(spec.blocks);
    let mut ec_blocks = Vec::with_capacity(spec.blocks);
    let rs_gen = rs_generator(spec.ec_per_block);

    for b in 0..spec.blocks {
        let slice = &data[b * block_data_len..(b + 1) * block_data_len];
        data_blocks.push(slice);
        ec_blocks.push(rs_remainder(slice, &rs_gen));
    }

    let mut codewords = Vec::with_capacity(spec.data_codewords + spec.blocks * spec.ec_per_block);
    for i in 0..block_data_len {
        for blk in &data_blocks {
            codewords.push(blk[i]);
        }
    }
    for i in 0..spec.ec_per_block {
        for ec in &ec_blocks {
            codewords.push(ec[i]);
        }
    }

    // 3. 铺设功能图形并记录 is_func 掩码
    let n = spec.size;
    let mut base = vec![false; n * n];
    let mut is_func = vec![false; n * n];

    place_finder(&mut base, &mut is_func, n, 0, 0);
    place_finder(&mut base, &mut is_func, n, n - 7, 0);
    place_finder(&mut base, &mut is_func, n, 0, n - 7);

    if let Some(pos) = spec.align_pos {
        place_alignment(&mut base, &mut is_func, n, pos, pos);
    }

    // 定位时序线 (row 6 & col 6)
    for i in 0..n {
        if !is_func[6 * n + i] {
            base[6 * n + i] = i % 2 == 0;
            is_func[6 * n + i] = true;
        }
        if !is_func[i * n + 6] {
            base[i * n + 6] = i % 2 == 0;
            is_func[i * n + 6] = true;
        }
    }

    // 固定暗模块 (x=8, y=4*V+9 = n-8)
    base[(n - 8) * n + 8] = true;
    is_func[(n - 8) * n + 8] = true;

    // 预留格式信息区（避免数据写入覆盖）
    reserve_format_areas(&mut is_func, n);

    // 4. 之字形铺设数据 + ECC 比特
    let mut bit_idx = 0usize;
    let total_bits = codewords.len() * 8;
    let mut x = (n as isize) - 1;
    let mut upward = true;

    while x > 0 {
        if x == 6 {
            x -= 1;
        }
        for step in 0..n {
            let y = if upward { n - 1 - step } else { step };
            for dx in [0isize, -1isize] {
                let cx = (x + dx) as usize;
                let idx = y * n + cx;
                if !is_func[idx] {
                    let bit = if bit_idx < total_bits {
                        ((codewords[bit_idx >> 3] >> (7 - (bit_idx & 7))) & 1) != 0
                    } else {
                        false
                    };
                    base[idx] = bit;
                    bit_idx += 1;
                }
            }
        }
        upward = !upward;
        x -= 2;
    }

    // 5. 枚举 8 种掩码并按标准罚分选择最优矩阵
    let mut best_modules = base.clone();
    let mut best_penalty = u32::MAX;

    for mask in 0..8u8 {
        let mut cand = base.clone();
        for y in 0..n {
            for x in 0..n {
                let idx = y * n + x;
                if !is_func[idx] && mask_bit(mask, x, y) {
                    cand[idx] = !cand[idx];
                }
            }
        }
        write_format_bits(&mut cand, n, mask);
        let pen = evaluate_penalty(&cand, n);
        if pen < best_penalty {
            best_penalty = pen;
            best_modules = cand;
        }
    }

    Ok(QrMatrix {
        version: spec.version,
        size: n,
        modules: best_modules,
    })
}

/// 生成高对比度可扫描矢量 SVG（带 4 模块标准静区，白底深墨色确保各类相机秒扫）
pub fn render_qr_svg(text: &str) -> Result<String, String> {
    let qr = encode_qr(text)?;
    let quiet = 4usize;
    let total = qr.size + quiet * 2;
    let mut path = String::with_capacity(qr.size * qr.size * 5);

    for y in 0..qr.size {
        let mut x = 0usize;
        while x < qr.size {
            if qr.get(x, y) {
                let start_x = x;
                while x < qr.size && qr.get(x, y) {
                    x += 1;
                }
                let run = x - start_x;
                // 合并同行连续暗块为单条水平子路径，极大减小 SVG 体积
                path.push_str(&format!(
                    "M{},{}h{}v1h-{}z",
                    start_x + quiet,
                    y + quiet,
                    run,
                    run
                ));
            } else {
                x += 1;
            }
        }
    }

    Ok(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {total} {total}" shape-rendering="crispEdges" role="img" aria-label="Luckfox KVM 扫码连接二维码"><rect width="{total}" height="{total}" rx="2" fill="#ffffff"/><path d="{path}" fill="#070d1a"/></svg>"##
    ))
}

fn push_bits(out: &mut Vec<bool>, val: u32, count: usize) {
    for i in (0..count).rev() {
        out.push(((val >> i) & 1) != 0);
    }
}

fn place_finder(grid: &mut [bool], is_func: &mut [bool], n: usize, ox: usize, oy: usize) {
    for dy in -1isize..=7 {
        for dx in -1isize..=7 {
            let x = ox as isize + dx;
            let y = oy as isize + dy;
            if x < 0 || y < 0 || x >= n as isize || y >= n as isize {
                continue;
            }
            let dist = (dx - 3).abs().max((dy - 3).abs());
            let dark = dist != 2 && dist != 4;
            let idx = (y as usize) * n + (x as usize);
            grid[idx] = dark;
            is_func[idx] = true;
        }
    }
}

fn place_alignment(grid: &mut [bool], is_func: &mut [bool], n: usize, cx: usize, cy: usize) {
    for dy in -2isize..=2 {
        for dx in -2isize..=2 {
            let x = (cx as isize + dx) as usize;
            let y = (cy as isize + dy) as usize;
            let dist = dx.abs().max(dy.abs());
            let idx = y * n + x;
            grid[idx] = dist != 1;
            is_func[idx] = true;
        }
    }
}

fn reserve_format_areas(is_func: &mut [bool], n: usize) {
    for i in 0..=8 {
        is_func[8 * n + i] = true;
        is_func[i * n + 8] = true;
    }
    for i in 0..8 {
        is_func[8 * n + (n - 1 - i)] = true;
    }
    for i in 0..7 {
        is_func[(n - 1 - i) * n + 8] = true;
    }
}

fn format_bits_level_l(mask: u8) -> u16 {
    // ECC Level L = 01 (2 bits), mask = 3 bits
    let data5: u16 = (0b01 << 3) | (mask as u16 & 0x07);
    let mut rem = data5 << 10;
    for i in (0..5).rev() {
        if (rem & (1 << (i + 10))) != 0 {
            rem ^= 0x537 << i;
        }
    }
    ((data5 << 10) | rem) ^ 0x5412
}

fn write_format_bits(grid: &mut [bool], n: usize, mask: u8) {
    let bits = format_bits_level_l(mask);
    let bit = |k: u16| -> bool { ((bits >> k) & 1) != 0 };

    // Copy A（左上 Finder 周边：水平 14..7，垂直 6..0）
    let h_coords = [(0, 8), (1, 8), (2, 8), (3, 8), (4, 8), (5, 8), (7, 8), (8, 8)];
    for (idx, &(x, y)) in h_coords.iter().enumerate() {
        grid[y * n + x] = bit(14 - idx as u16);
    }
    let v_coords = [(8, 7), (8, 5), (8, 4), (8, 3), (8, 2), (8, 1), (8, 0)];
    for (idx, &(x, y)) in v_coords.iter().enumerate() {
        grid[y * n + x] = bit(6 - idx as u16);
    }

    // Copy B（左下 14..8，右上 7..0）
    for i in 0..7 {
        grid[(n - 1 - i) * n + 8] = bit(14 - i as u16);
    }
    for i in 0..8 {
        grid[8 * n + (n - 8 + i)] = bit(7 - i as u16);
    }
}

fn mask_bit(mask: u8, x: usize, y: usize) -> bool {
    match mask {
        0 => (x + y) % 2 == 0,
        1 => y % 2 == 0,
        2 => x % 3 == 0,
        3 => (x + y) % 3 == 0,
        4 => ((y / 2) + (x / 3)) % 2 == 0,
        5 => ((x * y) % 2) + ((x * y) % 3) == 0,
        6 => (((x * y) % 2) + ((x * y) % 3)) % 2 == 0,
        _ => (((x + y) % 2) + ((x * y) % 3)) % 2 == 0,
    }
}

fn evaluate_penalty(grid: &[bool], n: usize) -> u32 {
    let mut score = 0u32;
    // 规则 1：同行/同列连续 5+ 相同颜色块
    for y in 0..n {
        let mut run = 1u32;
        for x in 1..n {
            if grid[y * n + x] == grid[y * n + x - 1] {
                run += 1;
            } else {
                if run >= 5 {
                    score += run - 2;
                }
                run = 1;
            }
        }
        if run >= 5 {
            score += run - 2;
        }
    }
    for x in 0..n {
        let mut run = 1u32;
        for y in 1..n {
            if grid[y * n + x] == grid[(y - 1) * n + x] {
                run += 1;
            } else {
                if run >= 5 {
                    score += run - 2;
                }
                run = 1;
            }
        }
        if run >= 5 {
            score += run - 2;
        }
    }
    // 规则 2：2x2 同色块
    for y in 0..n - 1 {
        for x in 0..n - 1 {
            let c = grid[y * n + x];
            if grid[y * n + x + 1] == c && grid[(y + 1) * n + x] == c && grid[(y + 1) * n + x + 1] == c {
                score += 3;
            }
        }
    }
    // 规则 4：暗块比例偏离 50%
    let dark = grid.iter().filter(|&&b| b).count();
    let pct = (dark * 100) / (n * n);
    let diff = pct.abs_diff(50);
    score += ((diff / 5) * 10) as u32;
    score
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut res = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            res ^= a;
        }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi {
            a ^= 0x1D; // 0x11D 本原多项式
        }
        b >>= 1;
    }
    res
}

fn rs_generator(degree: usize) -> Vec<u8> {
    let mut poly = vec![1u8];
    let mut root = 1u8;
    for _ in 0..degree {
        let mut next = vec![0u8; poly.len() + 1];
        for i in 0..poly.len() {
            next[i] ^= poly[i];
            next[i + 1] ^= gf_mul(poly[i], root);
        }
        poly = next;
        root = gf_mul(root, 2);
    }
    poly
}

fn rs_remainder(data: &[u8], gen: &[u8]) -> Vec<u8> {
    let deg = gen.len() - 1;
    let mut rem = vec![0u8; deg];
    for &b in data {
        let factor = b ^ rem[0];
        rem.rotate_left(1);
        rem[deg - 1] = 0;
        for i in 0..deg {
            rem[i] ^= gf_mul(gen[i + 1], factor);
        }
    }
    rem
}
