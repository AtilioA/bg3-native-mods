//! Compression (FastLZ1/2, LZ4) and BC3 tile encode/decode/downsample kernels for 2D VT merging.

use super::{BORDER, PIXELS, TILE};

pub(super) const SIDE: usize = PIXELS as usize;
pub(super) const PAD_SIDE: usize = TILE as usize;
pub(super) const MIP_SIDE: usize = PAD_SIDE / 2;
pub(super) const BC_TILE: usize = PAD_SIDE * PAD_SIDE;
pub(super) const BC_MIP: usize = MIP_SIDE * MIP_SIDE;
pub(super) const TILE_RGBA_BYTES: usize = SIDE * SIDE * 4;

/// Supported tile chunk compression codecs in `.gtp` pages.
#[derive(Clone, Copy)]
pub(super) enum ChunkCompression {
    Raw,
    Lz4,
    FastLz,
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "LZ4 inner loop bounds-checks pos <= limit and len <= u16::MAX before indexing"
)]
pub(super) fn lz4_compress_with(data: &[u8], table: &mut [u16; 2048], out: &mut Vec<u8>) {
    #[inline]
    fn write_length(out: &mut Vec<u8>, mut length: usize) {
        while length >= 255 {
            out.push(255);
            length -= 255;
        }
        out.push(length as u8);
    }

    const MIN_MATCH: usize = 4;
    const LAST_LITERALS: usize = 5;
    const MFLIMIT: usize = 12;
    const ACCEL_SHIFT: u32 = 4;
    out.clear();
    table.fill(u16::MAX);
    let len = data.len();
    let mut anchor = 0_usize;
    let mut pos = 0_usize;
    let max_match_end = len.saturating_sub(LAST_LITERALS);
    let limit = len.saturating_sub(MFLIMIT).min(max_match_end.saturating_sub(MIN_MATCH));
    let mut miss_step = 1_usize << ACCEL_SHIFT;
    if len >= MFLIMIT && u16::try_from(len).is_ok() {
        while pos <= limit {
            let key = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
            let slot = (key.wrapping_mul(2_654_435_761) >> 21) as usize;
            let previous = table[slot];
            table[slot] = pos as u16;
            if previous != u16::MAX {
                let prev = usize::from(previous);
                if prev < pos {
                    let prev_key = u32::from_le_bytes([data[prev], data[prev + 1], data[prev + 2], data[prev + 3]]);
                    if prev_key == key {
                        let offset = pos - prev;
                        let mut match_len = MIN_MATCH;
                        while pos + match_len + 8 <= max_match_end {
                            let pa = prev + match_len;
                            let pb = pos + match_len;
                            let a = u64::from_le_bytes([
                                data[pa],
                                data[pa + 1],
                                data[pa + 2],
                                data[pa + 3],
                                data[pa + 4],
                                data[pa + 5],
                                data[pa + 6],
                                data[pa + 7],
                            ]);
                            let b = u64::from_le_bytes([
                                data[pb],
                                data[pb + 1],
                                data[pb + 2],
                                data[pb + 3],
                                data[pb + 4],
                                data[pb + 5],
                                data[pb + 6],
                                data[pb + 7],
                            ]);
                            let diff = a ^ b;
                            if diff == 0 {
                                match_len += 8;
                            } else {
                                match_len += (diff.trailing_zeros() / 8) as usize;
                                break;
                            }
                        }
                        while pos + match_len < max_match_end && data[prev + match_len] == data[pos + match_len] {
                            match_len += 1;
                        }
                        let literals = &data[anchor..pos];
                        let literal_code = literals.len().min(15);
                        let match_code = match_len - MIN_MATCH;
                        out.push(((literal_code as u8) << 4) | match_code.min(15) as u8);
                        if literals.len() >= 15 {
                            write_length(out, literals.len() - 15);
                        }
                        out.extend_from_slice(literals);
                        out.extend_from_slice(&(offset as u16).to_le_bytes());
                        if match_code >= 15 {
                            write_length(out, match_code - 15);
                        }
                        pos += match_len;
                        anchor = pos;
                        miss_step = 1_usize << ACCEL_SHIFT;
                        continue;
                    }
                }
            }
            pos += miss_step >> ACCEL_SHIFT;
            miss_step += 1;
        }
    }
    let literals = &data[anchor..];
    let literal_code = literals.len().min(15);
    out.push((literal_code as u8) << 4);
    if literals.len() >= 15 {
        write_length(out, literals.len() - 15);
    }
    out.extend_from_slice(literals);
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "callers verify ref_pos < out.len() and out.len() + len <= max_out"
)]
fn copy_match(out: &mut Vec<u8>, ref_pos: usize, len: usize) {
    let dist = out.len() - ref_pos;
    if dist >= len {
        out.extend_from_within(ref_pos..ref_pos + len);
    } else if dist == 1 {
        let byte = out[ref_pos];
        out.resize(out.len() + len, byte);
    } else {
        let mut remaining = len;
        while remaining > 0 {
            let step = (out.len() - ref_pos).min(remaining);
            out.extend_from_within(ref_pos..ref_pos + step);
            remaining -= step;
        }
    }
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "LZ4 decoder bounds-checks every read and output extension before indexing"
)]
pub(super) fn lz4_decompress_into(
    data: &[u8],
    max_out: usize,
    stop_at: usize,
    out: &mut Vec<u8>,
) -> std::result::Result<(), String> {
    let mut at = 0_usize;
    out.clear();
    if data.is_empty() {
        return Err("empty lz4 block".to_string());
    }
    loop {
        let token = *data.get(at).ok_or("truncated lz4 token")?;
        at += 1;
        let mut literal = usize::from(token >> 4);
        if literal == 15 {
            loop {
                let extra = usize::from(*data.get(at).ok_or("truncated lz4 literal length")?);
                at += 1;
                literal = literal.checked_add(extra).ok_or("lz4 literal overflow")?;
                if extra != 255 {
                    break;
                }
            }
        }
        let literal_end = at.checked_add(literal).ok_or("lz4 literal overflow")?;
        let literals = data.get(at..literal_end).ok_or("truncated lz4 literals")?;
        if out.len().checked_add(literals.len()).is_none_or(|len| len > max_out) {
            return Err("lz4 output too large".to_string());
        }
        out.extend_from_slice(literals);
        at = literal_end;
        if at >= data.len() || out.len() >= stop_at {
            break;
        }
        let low = data.get(at..at + 2).ok_or("truncated lz4 offset")?;
        let offset = usize::from(u16::from_le_bytes([low[0], low[1]]));
        at += 2;
        if offset == 0 || offset > out.len() {
            return Err("invalid lz4 match offset".to_string());
        }
        let mut match_len = usize::from(token & 0x0f) + 4;
        if token & 0x0f == 15 {
            loop {
                let extra = usize::from(*data.get(at).ok_or("truncated lz4 match length")?);
                at += 1;
                match_len = match_len.checked_add(extra).ok_or("lz4 match overflow")?;
                if extra != 255 {
                    break;
                }
            }
        }
        if out.len().checked_add(match_len).is_none_or(|len| len > max_out) {
            return Err("lz4 match output too large".to_string());
        }
        let ref_pos = out.len() - offset;
        copy_match(out, ref_pos, match_len);
        if out.len() >= stop_at {
            break;
        }
    }
    Ok(())
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "FastLZ1 decoder bounds-checks every input cursor and output length before indexing"
)]
fn fastlz1_decompress_into(
    data: &[u8],
    max_out: usize,
    stop_at: usize,
    out: &mut Vec<u8>,
) -> std::result::Result<(), String> {
    if data.len() < 2 {
        return Err("truncated fastlz1 block".to_string());
    }
    let ip_limit = data.len();
    let mut ip = 1_usize;
    let mut ctrl = u32::from(data[0] & 31);
    out.clear();
    loop {
        if ctrl >= 32 {
            let mut len = (ctrl >> 5) - 1;
            let ofs = (ctrl & 31) << 8;
            let base = out.len();
            let mut ref_pos = base
                .checked_sub(ofs as usize + 1)
                .ok_or("fastlz1 match before output")?;
            if len == 6 {
                if ip >= ip_limit {
                    return Err("truncated fastlz1 length".to_string());
                }
                len += u32::from(data[ip]);
                ip += 1;
            }
            if ip >= ip_limit {
                return Err("truncated fastlz1 offset".to_string());
            }
            let code = usize::from(data[ip]);
            ip += 1;
            ref_pos = ref_pos.checked_sub(code).ok_or("fastlz1 match before output")?;
            len += 3;
            let len = usize::try_from(len).map_err(|_| "fastlz1 length overflow")?;
            if out.len().checked_add(len).is_none_or(|end| end > max_out) {
                return Err("fastlz1 output too large".to_string());
            }
            if ref_pos >= base {
                return Err("fastlz1 invalid distance".to_string());
            }
            copy_match(out, ref_pos, len);
        } else {
            let count = ctrl as usize + 1;
            if ip.checked_add(count).is_none_or(|end| end > ip_limit) {
                return Err("truncated fastlz1 literals".to_string());
            }
            if out.len().checked_add(count).is_none_or(|end| end > max_out) {
                return Err("fastlz1 output too large".to_string());
            }
            out.extend_from_slice(&data[ip..ip + count]);
            ip += count;
        }
        if ip >= ip_limit || out.len() >= stop_at {
            break;
        }
        ctrl = u32::from(data[ip]);
        ip += 1;
    }
    Ok(())
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "FastLZ2 decoder bounds-checks every input cursor and output length before indexing"
)]
fn fastlz2_decompress_into(
    data: &[u8],
    max_out: usize,
    stop_at: usize,
    out: &mut Vec<u8>,
) -> std::result::Result<(), String> {
    if data.len() < 2 {
        return Err("truncated fastlz2 block".to_string());
    }
    let ip_limit = data.len();
    let mut ip = 1_usize;
    let mut ctrl = u32::from(data[0] & 31);
    out.clear();
    loop {
        if ctrl >= 32 {
            let mut len = (ctrl >> 5) - 1;
            let mut ofs = (ctrl & 31) << 8;
            let base = out.len();
            let mut ref_pos = base
                .checked_sub(ofs as usize + 1)
                .ok_or("fastlz2 match before output")?;
            let mut code: u8;
            if len == 6 {
                loop {
                    if ip >= ip_limit {
                        return Err("truncated fastlz2 length".to_string());
                    }
                    code = data[ip];
                    ip += 1;
                    len = len.checked_add(u32::from(code)).ok_or("fastlz2 length overflow")?;
                    if code != 255 {
                        break;
                    }
                }
            }
            if ip >= ip_limit {
                return Err("truncated fastlz2 offset".to_string());
            }
            code = data[ip];
            ip += 1;
            ref_pos = ref_pos
                .checked_sub(usize::from(code))
                .ok_or("fastlz2 match before output")?;
            len = len.checked_add(3).ok_or("fastlz2 length overflow")?;
            if code == 255 && ofs == (31 << 8) {
                if ip.checked_add(2).is_none_or(|end| end > ip_limit) {
                    return Err("truncated fastlz2 far offset".to_string());
                }
                ofs = (u32::from(data[ip]) << 8) + u32::from(data[ip + 1]);
                ip += 2;
                ref_pos = base
                    .checked_sub(ofs as usize + 8191 + 1)
                    .ok_or("fastlz2 far match before output")?;
            }
            let len = usize::try_from(len).map_err(|_| "fastlz2 length overflow")?;
            if out.len().checked_add(len).is_none_or(|end| end > max_out) {
                return Err("fastlz2 output too large".to_string());
            }
            if ref_pos >= base {
                return Err("fastlz2 invalid distance".to_string());
            }
            copy_match(out, ref_pos, len);
        } else {
            let count = ctrl as usize + 1;
            if ip.checked_add(count).is_none_or(|end| end > ip_limit) {
                return Err("truncated fastlz2 literals".to_string());
            }
            if out.len().checked_add(count).is_none_or(|end| end > max_out) {
                return Err("fastlz2 output too large".to_string());
            }
            out.extend_from_slice(&data[ip..ip + count]);
            ip += count;
        }
        if ip >= ip_limit || out.len() >= stop_at {
            break;
        }
        ctrl = u32::from(data[ip]);
        ip += 1;
    }
    Ok(())
}

pub(super) fn fastlz_decompress_into(
    data: &[u8],
    max_out: usize,
    stop_at: usize,
    out: &mut Vec<u8>,
) -> std::result::Result<(), String> {
    let first = *data.first().ok_or("empty fastlz block")?;
    match (first >> 5).saturating_add(1) {
        1 => fastlz1_decompress_into(data, max_out, stop_at, out),
        2 => fastlz2_decompress_into(data, max_out, stop_at, out),
        level => Err(format!("unsupported fastlz level {level}")),
    }
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "compile-time LUT over 0..32"
)]
const fn rgb5_table() -> [u8; 32] {
    let mut table = [0_u8; 32];
    let mut i = 0_u32;
    while i < 32 {
        table[i as usize] = ((i * 255 + 15) / 31) as u8;
        i += 1;
    }
    table
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "compile-time LUT over 0..64"
)]
const fn rgb6_table() -> [u8; 64] {
    let mut table = [0_u8; 64];
    let mut i = 0_u32;
    while i < 64 {
        table[i as usize] = ((i * 255 + 31) / 63) as u8;
        i += 1;
    }
    table
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "compile-time LUT over 0..256"
)]
const fn to5_table() -> [u16; 256] {
    let mut table = [0_u16; 256];
    let mut i = 0_u32;
    while i < 256 {
        table[i as usize] = ((i * 31 + 127) / 255) as u16;
        i += 1;
    }
    table
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "compile-time LUT over 0..256"
)]
const fn to6_table() -> [u16; 256] {
    let mut table = [0_u16; 256];
    let mut i = 0_u32;
    while i < 256 {
        table[i as usize] = ((i * 63 + 127) / 255) as u16;
        i += 1;
    }
    table
}

const RGB5_LUT: [u8; 32] = rgb5_table();
const RGB6_LUT: [u8; 64] = rgb6_table();
const TO5_LUT: [u16; 256] = to5_table();
const TO6_LUT: [u16; 256] = to6_table();

#[allow(clippy::indexing_slicing, reason = "masked 5/6-bit indices always fit LUT bounds")]
fn rgb565(pixel: u16) -> [u8; 3] {
    [
        RGB5_LUT[((pixel >> 11) & 31) as usize],
        RGB6_LUT[((pixel >> 5) & 63) as usize],
        RGB5_LUT[(pixel & 31) as usize],
    ]
}

#[allow(clippy::indexing_slicing, reason = "u8 indices always fit 256-entry LUTs")]
fn to_rgb565(rgb: [u8; 3]) -> u16 {
    (TO5_LUT[usize::from(rgb[0])] << 11) | (TO6_LUT[usize::from(rgb[1])] << 5) | TO5_LUT[usize::from(rgb[2])]
}

#[inline]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "exact fixed-point division for 3*255 max input"
)]
fn div3_u32(v: u32) -> u8 {
    ((v * 21_846) >> 16) as u8
}

#[inline]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "exact fixed-point division for 5*255 max input"
)]
fn div5_u32(v: u32) -> u8 {
    ((v * 13_108) >> 16) as u8
}

#[inline]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "exact fixed-point division for 7*255 max input"
)]
fn div7_u32(v: u32) -> u8 {
    ((v * 9_363) >> 16) as u8
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "BC3 4x4 block decoder operates on 16-byte blocks and caller-verified RGBA stride"
)]
pub(super) fn decode_bc3_block(block: &[u8; 16], out: &mut [u8], stride: usize, ox: usize, oy: usize) {
    let fits = ox.checked_add(4).is_some_and(|x_end| x_end <= stride)
        && oy
            .checked_add(4)
            .and_then(|y_end| y_end.checked_mul(stride))
            .and_then(|px| px.checked_mul(4))
            .is_some_and(|need| out.len() >= need);
    if !fits {
        return;
    }
    let a0 = u32::from(block[0]);
    let a1 = u32::from(block[1]);
    let c0 = u16::from_le_bytes([block[8], block[9]]);
    let c1 = u16::from_le_bytes([block[10], block[11]]);
    if a0 == a1 && c0 == c1 {
        let rgb = rgb565(c0);
        let px4 = [rgb[0], rgb[1], rgb[2], a0 as u8];
        for py in 0..4 {
            let row = ((oy + py) * stride + ox) * 4;
            let dst = &mut out[row..row + 16];
            dst[0..4].copy_from_slice(&px4);
            dst[4..8].copy_from_slice(&px4);
            dst[8..12].copy_from_slice(&px4);
            dst[12..16].copy_from_slice(&px4);
        }
        return;
    }
    let mut alpha = [a0 as u8; 8];
    let alpha_bits = if a0 == a1 {
        0
    } else {
        alpha[1] = a1 as u8;
        if a0 > a1 {
            alpha[2] = div7_u32(6 * a0 + a1);
            alpha[3] = div7_u32(5 * a0 + 2 * a1);
            alpha[4] = div7_u32(4 * a0 + 3 * a1);
            alpha[5] = div7_u32(3 * a0 + 4 * a1);
            alpha[6] = div7_u32(2 * a0 + 5 * a1);
            alpha[7] = div7_u32(a0 + 6 * a1);
        } else {
            alpha[2] = div5_u32(4 * a0 + a1);
            alpha[3] = div5_u32(3 * a0 + 2 * a1);
            alpha[4] = div5_u32(2 * a0 + 3 * a1);
            alpha[5] = div5_u32(a0 + 4 * a1);
            alpha[6] = 0;
            alpha[7] = 255;
        }
        u64::from(block[2])
            | (u64::from(block[3]) << 8)
            | (u64::from(block[4]) << 16)
            | (u64::from(block[5]) << 24)
            | (u64::from(block[6]) << 32)
            | (u64::from(block[7]) << 40)
    };
    let mut color = [[0_u8; 3]; 4];
    color[0] = rgb565(c0);
    if c0 == c1 {
        color[1] = color[0];
        color[2] = color[0];
        color[3] = color[0];
    } else {
        color[1] = rgb565(c1);
        // BC3 always interpolates four colours; the three-colour mode is BC1-only.
        for ch in 0..3 {
            let p0 = u32::from(color[0][ch]);
            let p1 = u32::from(color[1][ch]);
            color[2][ch] = div3_u32(2 * p0 + p1);
            color[3][ch] = div3_u32(p0 + 2 * p1);
        }
    }
    let color_bits = u32::from_le_bytes([block[12], block[13], block[14], block[15]]);
    for py in 0..4 {
        let row = ((oy + py) * stride + ox) * 4;
        let dst = &mut out[row..row + 16];
        for px in 0..4 {
            let pixel = px + py * 4;
            let ai = if a0 == a1 {
                0
            } else {
                ((alpha_bits >> (pixel * 3)) & 7) as usize
            };
            let ci = ((color_bits >> (pixel * 2)) & 3) as usize;
            let at = px * 4;
            dst[at..at + 3].copy_from_slice(&color[ci]);
            dst[at + 3] = alpha[ai];
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct TileEdges {
    top: [[u8; 4]; SIDE],
    bottom: [[u8; 4]; SIDE],
    left: [[u8; 4]; SIDE],
    right: [[u8; 4]; SIDE],
}

impl TileEdges {
    pub(super) fn new() -> Self {
        Self {
            top: [[0; 4]; SIDE],
            bottom: [[0; 4]; SIDE],
            left: [[0; 4]; SIDE],
            right: [[0; 4]; SIDE],
        }
    }

    pub(super) fn fill_uniform(&mut self, px: [u8; 4]) {
        self.top.fill(px);
        self.bottom.fill(px);
        self.left.fill(px);
        self.right.fill(px);
    }
}

#[inline]
fn pack_rgb_u64(rgb: [u8; 3]) -> u64 {
    u64::from(rgb[0]) | (u64::from(rgb[1]) << 16) | (u64::from(rgb[2]) << 32)
}

/// Decodes the inner `128x128` region of a `144x144` BC3 tile and directly writes its
/// 2x2 box-downsampled `64x64` output into quadrant `(dx, dy)` of `raw` (`128x128` RGBA).
/// Bit-for-bit identical to `decode_bc3_cropped` followed by `downsample`.
#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::too_many_lines,
    reason = "fused BC3 decode+downsample kernel over fixed 144x144 tile into 128x128 RGBA"
)]
pub(super) fn decode_bc3_quadrant_downsample(
    bc_tile: &[u8],
    raw: &mut [u8],
    dx: usize,
    dy: usize,
    mut edges: Option<&mut TileEdges>,
) {
    const BLOCKS: usize = PAD_SIDE / 4; // 36
    const SKIP: usize = BORDER as usize / 4; // 2
    const INNER: usize = SIDE / 4; // 32
    const HALF: usize = SIDE / 2; // 64
    const ROUND_RGB: u64 = 0x0002_0002_0002;
    if bc_tile.len() < BC_TILE || raw.len() < TILE_RGBA_BYTES || dx >= 2 || dy >= 2 {
        return;
    }
    let quad_col = dx * HALF;
    let quad_row = dy * HALF;
    for iy in 0..INNER {
        let block_y = iy + SKIP;
        let row_blocks = block_y * BLOCKS;
        let row_top = quad_row + iy * 2;
        let row_bot = row_top + 1;
        let is_edge_y = edges.is_some() && (iy == 0 || iy == INNER - 1);
        for ix in 0..INNER {
            let block_x = ix + SKIP;
            let at = (row_blocks + block_x) * 16;
            let block = &bc_tile[at..at + 16];
            let a0 = u32::from(block[0]);
            let a1 = u32::from(block[1]);
            let c0 = u16::from_le_bytes([block[8], block[9]]);
            let c1 = u16::from_le_bytes([block[10], block[11]]);
            let col_left = quad_col + ix * 2;
            let dst_top = (row_top * SIDE + col_left) * 4;
            let dst_bot = (row_bot * SIDE + col_left) * 4;
            if a0 == a1 && c0 == c1 {
                let rgb = rgb565(c0);
                let px = [rgb[0], rgb[1], rgb[2], a0 as u8];
                raw[dst_top..dst_top + 4].copy_from_slice(&px);
                raw[dst_top + 4..dst_top + 8].copy_from_slice(&px);
                raw[dst_bot..dst_bot + 4].copy_from_slice(&px);
                raw[dst_bot + 4..dst_bot + 8].copy_from_slice(&px);
                if let Some(e) = edges.as_deref_mut() {
                    if iy == 0 {
                        e.top[ix * 4..ix * 4 + 4].fill(px);
                    }
                    if iy == INNER - 1 {
                        e.bottom[ix * 4..ix * 4 + 4].fill(px);
                    }
                    if ix == 0 {
                        e.left[iy * 4..iy * 4 + 4].fill(px);
                    }
                    if ix == INNER - 1 {
                        e.right[iy * 4..iy * 4 + 4].fill(px);
                    }
                }
                continue;
            }
            let rgb0 = rgb565(c0);
            let mut color = [rgb0; 4];
            let mut color64 = [pack_rgb_u64(rgb0); 4];
            if c0 != c1 {
                let rgb1 = rgb565(c1);
                let rgb2 = [
                    div3_u32(2 * u32::from(rgb0[0]) + u32::from(rgb1[0])),
                    div3_u32(2 * u32::from(rgb0[1]) + u32::from(rgb1[1])),
                    div3_u32(2 * u32::from(rgb0[2]) + u32::from(rgb1[2])),
                ];
                let rgb3 = [
                    div3_u32(u32::from(rgb0[0]) + 2 * u32::from(rgb1[0])),
                    div3_u32(u32::from(rgb0[1]) + 2 * u32::from(rgb1[1])),
                    div3_u32(u32::from(rgb0[2]) + 2 * u32::from(rgb1[2])),
                ];
                color[1] = rgb1;
                color[2] = rgb2;
                color[3] = rgb3;
                color64[1] = pack_rgb_u64(rgb1);
                color64[2] = pack_rgb_u64(rgb2);
                color64[3] = pack_rgb_u64(rgb3);
            }
            let cb = u32::from_le_bytes([block[12], block[13], block[14], block[15]]) as usize;
            let q00 =
                color64[cb & 3] + color64[(cb >> 2) & 3] + color64[(cb >> 8) & 3] + color64[(cb >> 10) & 3] + ROUND_RGB;
            let q01 = color64[(cb >> 4) & 3]
                + color64[(cb >> 6) & 3]
                + color64[(cb >> 12) & 3]
                + color64[(cb >> 14) & 3]
                + ROUND_RGB;
            let q10 = color64[(cb >> 16) & 3]
                + color64[(cb >> 18) & 3]
                + color64[(cb >> 24) & 3]
                + color64[(cb >> 26) & 3]
                + ROUND_RGB;
            let q11 = color64[(cb >> 20) & 3]
                + color64[(cb >> 22) & 3]
                + color64[(cb >> 28) & 3]
                + color64[(cb >> 30) & 3]
                + ROUND_RGB;
            let (av00, av01, av10, av11, alpha_pal, alpha_bits) = if a0 == a1 {
                let a = a0 as u8;
                (a, a, a, a, [a; 8], 0_u64)
            } else {
                let mut alpha = [a0 as u8; 8];
                alpha[1] = a1 as u8;
                if a0 > a1 {
                    alpha[2] = div7_u32(6 * a0 + a1);
                    alpha[3] = div7_u32(5 * a0 + 2 * a1);
                    alpha[4] = div7_u32(4 * a0 + 3 * a1);
                    alpha[5] = div7_u32(3 * a0 + 4 * a1);
                    alpha[6] = div7_u32(2 * a0 + 5 * a1);
                    alpha[7] = div7_u32(a0 + 6 * a1);
                } else {
                    alpha[2] = div5_u32(4 * a0 + a1);
                    alpha[3] = div5_u32(3 * a0 + 2 * a1);
                    alpha[4] = div5_u32(2 * a0 + 3 * a1);
                    alpha[5] = div5_u32(a0 + 4 * a1);
                    alpha[6] = 0;
                    alpha[7] = 255;
                }
                let ab = u64::from(block[2])
                    | (u64::from(block[3]) << 8)
                    | (u64::from(block[4]) << 16)
                    | (u64::from(block[5]) << 24)
                    | (u64::from(block[6]) << 32)
                    | (u64::from(block[7]) << 40);
                let a_avg = |i0: u32, i1: u32, i2: u32, i3: u32| -> u8 {
                    ((2 + u32::from(alpha[((ab >> (i0 * 3)) & 7) as usize])
                        + u32::from(alpha[((ab >> (i1 * 3)) & 7) as usize])
                        + u32::from(alpha[((ab >> (i2 * 3)) & 7) as usize])
                        + u32::from(alpha[((ab >> (i3 * 3)) & 7) as usize]))
                        >> 2) as u8
                };
                (
                    a_avg(0, 1, 4, 5),
                    a_avg(2, 3, 6, 7),
                    a_avg(8, 9, 12, 13),
                    a_avg(10, 11, 14, 15),
                    alpha,
                    ab,
                )
            };
            raw[dst_top] = ((q00 >> 2) & 0xff) as u8;
            raw[dst_top + 1] = ((q00 >> 18) & 0xff) as u8;
            raw[dst_top + 2] = ((q00 >> 34) & 0xff) as u8;
            raw[dst_top + 3] = av00;
            raw[dst_top + 4] = ((q01 >> 2) & 0xff) as u8;
            raw[dst_top + 5] = ((q01 >> 18) & 0xff) as u8;
            raw[dst_top + 6] = ((q01 >> 34) & 0xff) as u8;
            raw[dst_top + 7] = av01;
            raw[dst_bot] = ((q10 >> 2) & 0xff) as u8;
            raw[dst_bot + 1] = ((q10 >> 18) & 0xff) as u8;
            raw[dst_bot + 2] = ((q10 >> 34) & 0xff) as u8;
            raw[dst_bot + 3] = av10;
            raw[dst_bot + 4] = ((q11 >> 2) & 0xff) as u8;
            raw[dst_bot + 5] = ((q11 >> 18) & 0xff) as u8;
            raw[dst_bot + 6] = ((q11 >> 34) & 0xff) as u8;
            raw[dst_bot + 7] = av11;

            if (is_edge_y || ix == 0 || ix == INNER - 1)
                && let Some(e) = edges.as_deref_mut()
            {
                let px_at = |i: usize| -> [u8; 4] {
                    let ci = (cb >> (i * 2)) & 3;
                    let ai = if a0 == a1 {
                        0
                    } else {
                        ((alpha_bits >> (i * 3)) & 7) as usize
                    };
                    [color[ci][0], color[ci][1], color[ci][2], alpha_pal[ai]]
                };
                if iy == 0 {
                    for k in 0..4 {
                        e.top[ix * 4 + k] = px_at(k);
                    }
                }
                if iy == INNER - 1 {
                    for k in 0..4 {
                        e.bottom[ix * 4 + k] = px_at(12 + k);
                    }
                }
                if ix == 0 {
                    for k in 0..4 {
                        e.left[iy * 4 + k] = px_at(k * 4);
                    }
                }
                if ix == INNER - 1 {
                    for k in 0..4 {
                        e.right[iy * 4 + k] = px_at(k * 4 + 3);
                    }
                }
            }
        }
    }
}

/// Decodes only the block rectangle `[bx0..bx1) x [by0..by1)` of a `144x144` BC3 tile
/// directly into `padded` (`144x144` RGBA) at pixel offset `(dst_ox, dst_oy)`.
#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "caller-validated block rectangle within a 144x144 tile"
)]
pub(super) fn decode_bc3_rect_into(
    bc_tile: &[u8],
    x_blocks: core::ops::Range<usize>,
    y_blocks: core::ops::Range<usize>,
    padded: &mut [u8],
    dst_origin: (usize, usize),
) {
    const BLOCKS: usize = PAD_SIDE / 4;
    let (dst_col, dst_row) = dst_origin;
    let rect_fits = padded.len() >= PAD_SIDE * PAD_SIDE * 4
        && x_blocks
            .len()
            .checked_mul(4)
            .and_then(|w| dst_col.checked_add(w))
            .is_some_and(|x_end| x_end <= PAD_SIDE)
        && y_blocks
            .len()
            .checked_mul(4)
            .and_then(|h| dst_row.checked_add(h))
            .is_some_and(|y_end| y_end <= PAD_SIDE);
    if !rect_fits {
        return;
    }
    let bx0 = x_blocks.start;
    let by0 = y_blocks.start;
    for by in y_blocks {
        let row_blocks = by * BLOCKS;
        let oy = dst_row + (by - by0) * 4;
        for bx in bx0..x_blocks.end {
            let at = (row_blocks + bx) * 16;
            if let Some(block) = bc_tile.get(at..).and_then(<[u8]>::first_chunk::<16>) {
                decode_bc3_block(block, padded, PAD_SIDE, dst_col + (bx - bx0) * 4, oy);
            }
        }
    }
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "compile-time LUT over 1..256"
)]
const fn alpha_inv_table() -> [u32; 256] {
    let mut table = [0_u32; 256];
    let mut i = 1_u32;
    while i < 256 {
        table[i as usize] = ((7 << 16) + i / 2) / i;
        i += 1;
    }
    table
}

const ALPHA_INV_LUT: [u32; 256] = alpha_inv_table();
const ALPHA_CODE_MAP: [u64; 8] = [0, 2, 3, 4, 5, 6, 7, 1];
const BC3_COLOR_MAP: [u32; 4] = [0, 2, 3, 1];

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines,
    reason = "O(16) BC3 4x4 block encoder over fixed 16-pixel array"
)]
fn encode_bc3_block(rgba: &[[u8; 4]; 16]) -> [u8; 16] {
    let mut out = [0_u8; 16];
    let mut amin = 255_u8;
    let mut amax = 0_u8;
    let mut rmin = 255_u8;
    let mut rmax = 0_u8;
    let mut gmin = 255_u8;
    let mut gmax = 0_u8;
    let mut bmin = 255_u8;
    let mut bmax = 0_u8;
    let mut sum_r = 0_i32;
    let mut sum_g = 0_i32;
    let mut sum_b = 0_i32;
    for pixel in rgba {
        let (r, g, b, a) = (pixel[0], pixel[1], pixel[2], pixel[3]);
        amin = amin.min(a);
        amax = amax.max(a);
        rmin = rmin.min(r);
        rmax = rmax.max(r);
        gmin = gmin.min(g);
        gmax = gmax.max(g);
        bmin = bmin.min(b);
        bmax = bmax.max(b);
        sum_r += i32::from(r);
        sum_g += i32::from(g);
        sum_b += i32::from(b);
    }
    out[0] = amax;
    out[1] = amin;
    if amax != amin {
        let range = usize::from(amax - amin);
        let inv = ALPHA_INV_LUT[range];
        let mut alpha_bits = 0_u64;
        for (i, pixel) in rgba.iter().enumerate() {
            let d = u32::from(amax - pixel[3]);
            let q = ((d * inv + (1 << 15)) >> 16).min(7) as usize;
            alpha_bits |= ALPHA_CODE_MAP[q] << (i * 3);
        }
        let bytes = alpha_bits.to_le_bytes();
        out[2..8].copy_from_slice(&bytes[0..6]);
    }

    if rmin == rmax && gmin == gmax && bmin == bmax {
        let c0 = to_rgb565([rmin, gmin, bmin]);
        out[8..10].copy_from_slice(&c0.to_le_bytes());
        out[10..12].copy_from_slice(&c0.to_le_bytes());
        return out;
    }

    // Sign-aligned bounding box (O(16)): align non-dominant channels by covariance sign
    // with the widest-range channel, so both anti-correlated edges and noise stay bounded.
    let span_r = rmax - rmin;
    let span_g = gmax - gmin;
    let span_b = bmax - bmin;
    let mean_r = (sum_r + 8) >> 4;
    let mean_g = (sum_g + 8) >> 4;
    let mean_b = (sum_b + 8) >> 4;
    let (e0, e1) = if span_r >= span_g && span_r >= span_b {
        let (mut green_cov, mut blue_cov) = (0_i32, 0_i32);
        for pixel in rgba {
            let diff_r = i32::from(pixel[0]) - mean_r;
            green_cov += diff_r * (i32::from(pixel[1]) - mean_g);
            blue_cov += diff_r * (i32::from(pixel[2]) - mean_b);
        }
        let (g0, g1) = if green_cov < 0 { (gmax, gmin) } else { (gmin, gmax) };
        let (b0, b1) = if blue_cov < 0 { (bmax, bmin) } else { (bmin, bmax) };
        ([rmin, g0, b0], [rmax, g1, b1])
    } else if span_g >= span_b {
        let (mut red_cov, mut blue_cov) = (0_i32, 0_i32);
        for pixel in rgba {
            let diff_g = i32::from(pixel[1]) - mean_g;
            red_cov += diff_g * (i32::from(pixel[0]) - mean_r);
            blue_cov += diff_g * (i32::from(pixel[2]) - mean_b);
        }
        let (r0, r1) = if red_cov < 0 { (rmax, rmin) } else { (rmin, rmax) };
        let (b0, b1) = if blue_cov < 0 { (bmax, bmin) } else { (bmin, bmax) };
        ([r0, gmin, b0], [r1, gmax, b1])
    } else {
        let (mut red_cov, mut green_cov) = (0_i32, 0_i32);
        for pixel in rgba {
            let diff_b = i32::from(pixel[2]) - mean_b;
            red_cov += diff_b * (i32::from(pixel[0]) - mean_r);
            green_cov += diff_b * (i32::from(pixel[1]) - mean_g);
        }
        let (r0, r1) = if red_cov < 0 { (rmax, rmin) } else { (rmin, rmax) };
        let (g0, g1) = if green_cov < 0 { (gmax, gmin) } else { (gmin, gmax) };
        ([r0, g0, bmin], [r1, g1, bmax])
    };
    let c0 = to_rgb565(e0);
    let c1 = to_rgb565(e1);
    out[8..10].copy_from_slice(&c0.to_le_bytes());
    out[10..12].copy_from_slice(&c1.to_le_bytes());
    if c0 == c1 {
        return out;
    }
    let base0 = rgb565(c0);
    let base1 = rgb565(c1);
    let dr = i32::from(base1[0]) - i32::from(base0[0]);
    let dg = i32::from(base1[1]) - i32::from(base0[1]);
    let db = i32::from(base1[2]) - i32::from(base0[2]);
    let m0 = i32::from(base0[0]) * dr + i32::from(base0[1]) * dg + i32::from(base0[2]) * db;
    let m1 = i32::from(base1[0]) * dr + i32::from(base1[1]) * dg + i32::from(base1[2]) * db;
    // BC3 always uses four collinear colours at t = 0, 1/3, 2/3, 1.
    // Midpoint thresholds at t = 1/6, 1/2, 5/6 (scaled by 6):
    let t0 = 5 * m0 + m1;
    let t1 = 3 * m0 + 3 * m1;
    let t2 = m0 + 5 * m1;
    let (dr6, dg6, db6) = (dr * 6, dg * 6, db * 6);
    let mut color_bits = 0_u32;
    for (i, pixel) in rgba.iter().enumerate() {
        let proj = i32::from(pixel[0]) * dr6 + i32::from(pixel[1]) * dg6 + i32::from(pixel[2]) * db6;
        let step = usize::from(proj >= t0) + usize::from(proj >= t1) + usize::from(proj >= t2);
        color_bits |= BC3_COLOR_MAP[step] << (i * 2);
    }
    out[12..16].copy_from_slice(&color_bits.to_le_bytes());
    out
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "upfront length check guarantees every 4x4 block slice is in bounds"
)]
pub(super) fn encode_bc3_into(pixels: &[u8], side: usize, out: &mut [u8]) {
    let blocks = side / 4;
    let Some(row_bytes) = side.checked_mul(4) else {
        return;
    };
    let fits = side.checked_mul(row_bytes).is_some_and(|need| pixels.len() >= need)
        && blocks
            .checked_mul(blocks)
            .and_then(|n| n.checked_mul(16))
            .is_some_and(|need| out.len() >= need);
    if !fits {
        return;
    }
    let mut out_at = 0;
    for by in 0..blocks {
        let r0 = by * 4 * row_bytes;
        let r1 = r0 + row_bytes;
        let r2 = r1 + row_bytes;
        let r3 = r2 + row_bytes;
        for bx in 0..blocks {
            let x = bx * 16;
            let mut s0 = [0_u8; 16];
            let mut s1 = [0_u8; 16];
            let mut s2 = [0_u8; 16];
            let mut s3 = [0_u8; 16];
            s0.copy_from_slice(&pixels[r0 + x..r0 + x + 16]);
            s1.copy_from_slice(&pixels[r1 + x..r1 + x + 16]);
            s2.copy_from_slice(&pixels[r2 + x..r2 + x + 16]);
            s3.copy_from_slice(&pixels[r3 + x..r3 + x + 16]);
            let p0 = u32::from_ne_bytes([s0[0], s0[1], s0[2], s0[3]]);
            let splat = u128::from(p0) | (u128::from(p0) << 32) | (u128::from(p0) << 64) | (u128::from(p0) << 96);
            if u128::from_ne_bytes(s0) == splat
                && u128::from_ne_bytes(s1) == splat
                && u128::from_ne_bytes(s2) == splat
                && u128::from_ne_bytes(s3) == splat
            {
                let c0 = to_rgb565([s0[0], s0[1], s0[2]]).to_le_bytes();
                let dst = &mut out[out_at..out_at + 16];
                dst.fill(0);
                dst[0] = s0[3];
                dst[1] = s0[3];
                dst[8] = c0[0];
                dst[9] = c0[1];
                dst[10] = c0[0];
                dst[11] = c0[1];
                out_at += 16;
                continue;
            }
            let block = [
                [s0[0], s0[1], s0[2], s0[3]],
                [s0[4], s0[5], s0[6], s0[7]],
                [s0[8], s0[9], s0[10], s0[11]],
                [s0[12], s0[13], s0[14], s0[15]],
                [s1[0], s1[1], s1[2], s1[3]],
                [s1[4], s1[5], s1[6], s1[7]],
                [s1[8], s1[9], s1[10], s1[11]],
                [s1[12], s1[13], s1[14], s1[15]],
                [s2[0], s2[1], s2[2], s2[3]],
                [s2[4], s2[5], s2[6], s2[7]],
                [s2[8], s2[9], s2[10], s2[11]],
                [s2[12], s2[13], s2[14], s2[15]],
                [s3[0], s3[1], s3[2], s3[3]],
                [s3[4], s3[5], s3[6], s3[7]],
                [s3[8], s3[9], s3[10], s3[11]],
                [s3[12], s3[13], s3[14], s3[15]],
            ];
            out[out_at..out_at + 16].copy_from_slice(&encode_bc3_block(&block));
            out_at += 16;
        }
    }
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "2x2 box filter checks src and out dimensions up front"
)]
pub(super) fn downsample_into(src: &[u8], width: usize, height: usize, out: &mut [u8]) {
    let (dw, dh) = (width / 2, height / 2);
    let (Some(src_stride), Some(dst_stride)) = (width.checked_mul(4), dw.checked_mul(4)) else {
        return;
    };
    let fits = height.checked_mul(src_stride).is_some_and(|need| src.len() >= need)
        && dh.checked_mul(dst_stride).is_some_and(|need| out.len() >= need);
    if !fits {
        return;
    }
    for y in 0..dh {
        let s0 = &src[y * 2 * src_stride..(y * 2 + 1) * src_stride];
        let s1 = &src[(y * 2 + 1) * src_stride..(y * 2 + 2) * src_stride];
        let d = &mut out[y * dst_stride..(y + 1) * dst_stride];
        for ((p0, p1), dst) in s0
            .as_chunks::<8>()
            .0
            .iter()
            .zip(s1.as_chunks::<8>().0.iter())
            .zip(d.as_chunks_mut::<4>().0.iter_mut())
        {
            dst[0] = ((2 + u32::from(p0[0]) + u32::from(p0[4]) + u32::from(p1[0]) + u32::from(p1[4])) >> 2) as u8;
            dst[1] = ((2 + u32::from(p0[1]) + u32::from(p0[5]) + u32::from(p1[1]) + u32::from(p1[5])) >> 2) as u8;
            dst[2] = ((2 + u32::from(p0[2]) + u32::from(p0[6]) + u32::from(p1[2]) + u32::from(p1[6])) >> 2) as u8;
            dst[3] = ((2 + u32::from(p0[3]) + u32::from(p0[7]) + u32::from(p1[3]) + u32::from(p1[7])) >> 2) as u8;
        }
    }
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "edge-extension fill over fixed 128x128 tile RGBA buffer"
)]
pub(super) fn fill_missing_quadrant(
    raw: &mut [u8],
    dx: usize,
    dy: usize,
    edges: &TileEdges,
    edge_x: bool,
    edge_y: bool,
) {
    const HALF: usize = SIDE / 2;
    const STRIDE: usize = SIDE * 4;
    if raw.len() < TILE_RGBA_BYTES || dx >= 2 || dy >= 2 {
        return;
    }
    let qx_bytes = dx * HALF * 4;
    let qy_base = dy * HALF;
    let avg2 = |a: [u8; 4], b: [u8; 4]| -> [u8; 4] {
        [
            ((1 + u32::from(a[0]) + u32::from(b[0])) >> 1) as u8,
            ((1 + u32::from(a[1]) + u32::from(b[1])) >> 1) as u8,
            ((1 + u32::from(a[2]) + u32::from(b[2])) >> 1) as u8,
            ((1 + u32::from(a[3]) + u32::from(b[3])) >> 1) as u8,
        ]
    };
    if edge_x && edge_y {
        let corner = match (dx, dy) {
            (0, 0) => edges.top[0],
            (1, 0) => edges.top[SIDE - 1],
            (0, 1) => edges.bottom[0],
            _ => edges.bottom[SIDE - 1],
        };
        for ty in 0..HALF {
            let dst_off = (qy_base + ty) * STRIDE + qx_bytes;
            for px in raw[dst_off..dst_off + HALF * 4].as_chunks_mut::<4>().0 {
                *px = corner;
            }
        }
    } else if edge_x {
        let col = if dx == 1 { &edges.right } else { &edges.left };
        for ty in 0..HALF {
            let px = avg2(col[ty * 2], col[ty * 2 + 1]);
            let dst_off = (qy_base + ty) * STRIDE + qx_bytes;
            for dst in raw[dst_off..dst_off + HALF * 4].as_chunks_mut::<4>().0 {
                *dst = px;
            }
        }
    } else {
        let row = if dy == 1 { &edges.bottom } else { &edges.top };
        let mut line = [0_u8; HALF * 4];
        for tx in 0..HALF {
            line[tx * 4..tx * 4 + 4].copy_from_slice(&avg2(row[tx * 2], row[tx * 2 + 1]));
        }
        for ty in 0..HALF {
            let dst_off = (qy_base + ty) * STRIDE + qx_bytes;
            raw[dst_off..dst_off + HALF * 4].copy_from_slice(&line);
        }
    }
}

/// Reusable per-worker scratch buffers for 2D mip generation and BC3/LZ4 encoding.
pub struct WorkerScratch {
    pub(super) padded: Vec<u8>,
    pub(super) mip: Vec<u8>,
    pub(super) bc: Vec<u8>,
    pub(super) decomp: Vec<u8>,
    pub(super) lz4_table: [u16; 2048],
    pub(super) lz4_out: Vec<u8>,
}

impl WorkerScratch {
    /// Allocates reusable scratch buffers for one worker thread.
    #[must_use]
    pub fn new() -> Self {
        Self {
            padded: Vec::new(),
            mip: Vec::new(),
            bc: Vec::new(),
            decomp: Vec::with_capacity(BC_TILE + BC_MIP),
            lz4_table: [u16::MAX; 2048],
            lz4_out: Vec::new(),
        }
    }

    pub(super) fn ensure_encode_bufs(&mut self) {
        if self.padded.is_empty() {
            self.padded.resize(PAD_SIDE * PAD_SIDE * 4, 0);
            self.mip.resize(MIP_SIDE * MIP_SIDE * 4, 0);
            self.bc.resize(BC_TILE + BC_MIP, 0);
            self.lz4_out.reserve(BC_TILE + BC_MIP + 256);
        }
    }
}

impl Default for WorkerScratch {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) enum PrevTile {
    None,
    Uniform([u8; 4]),
    Half { pixels: Vec<u8>, edges: Box<TileEdges> },
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "fixed-size 64x64 crop from 72x72 mip and 128-wide edges from 128x128 center"
)]
pub(super) fn extract_prev_tile(center: &[u8], mip: &[u8]) -> PrevTile {
    const HALF: usize = SIDE / 2;
    const HALF_ROW: usize = HALF * 4;
    const MIP_ROW: usize = MIP_SIDE * 4;
    const MIP_SKIP: usize = BORDER as usize / 2;
    const SRC_STRIDE: usize = SIDE * 4;
    if center.len() < TILE_RGBA_BYTES || mip.len() < MIP_SIDE * MIP_ROW {
        return PrevTile::None;
    }
    let mut pixels = vec![0_u8; HALF * HALF_ROW];
    for y in 0..HALF {
        let src = (y + MIP_SKIP) * MIP_ROW + MIP_SKIP * 4;
        pixels[y * HALF_ROW..(y + 1) * HALF_ROW].copy_from_slice(&mip[src..src + HALF_ROW]);
    }
    let mut edges = Box::new(TileEdges::new());
    for x in 0..SIDE {
        edges.top[x].copy_from_slice(&center[x * 4..x * 4 + 4]);
        let bot = (SIDE - 1) * SRC_STRIDE + x * 4;
        edges.bottom[x].copy_from_slice(&center[bot..bot + 4]);
    }
    for y in 0..SIDE {
        let row = y * SRC_STRIDE;
        edges.left[y].copy_from_slice(&center[row..row + 4]);
        edges.right[y].copy_from_slice(&center[row + (SIDE - 1) * 4..row + SIDE * 4]);
    }
    PrevTile::Half { pixels, edges }
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "fixed-size 64x64 quadrant copy into 128x128 tile RGBA buffer"
)]
pub(super) fn copy_half_quadrant(prev: &PrevTile, raw: &mut [u8], dx: usize, dy: usize, edges: Option<&mut TileEdges>) {
    const HALF: usize = SIDE / 2;
    const HALF_ROW: usize = HALF * 4;
    const STRIDE: usize = SIDE * 4;
    if raw.len() < TILE_RGBA_BYTES || dx >= 2 || dy >= 2 {
        return;
    }
    let qx_bytes = dx * HALF_ROW;
    let qy_base = dy * HALF;
    match prev {
        PrevTile::Uniform(px) => {
            for ty in 0..HALF {
                let dst_off = (qy_base + ty) * STRIDE + qx_bytes;
                for dst in raw[dst_off..dst_off + HALF_ROW].as_chunks_mut::<4>().0 {
                    *dst = *px;
                }
            }
            if let Some(e) = edges {
                e.fill_uniform(*px);
            }
        }
        PrevTile::Half {
            pixels,
            edges: src_edges,
        } => {
            if pixels.len() < HALF * HALF_ROW {
                return;
            }
            for ty in 0..HALF {
                let dst_off = (qy_base + ty) * STRIDE + qx_bytes;
                raw[dst_off..dst_off + HALF_ROW].copy_from_slice(&pixels[ty * HALF_ROW..(ty + 1) * HALF_ROW]);
            }
            if let Some(e) = edges {
                *e = **src_edges;
            }
        }
        PrevTile::None => {}
    }
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "fills a 64x64 quadrant in a 128x128 RGBA tile buffer"
)]
pub(super) fn fill_uniform_quadrant(raw: &mut [u8], dx: usize, dy: usize, px: [u8; 4], edges: Option<&mut TileEdges>) {
    const HALF: usize = SIDE / 2;
    const HALF_ROW: usize = HALF * 4;
    const STRIDE: usize = SIDE * 4;
    if raw.len() < TILE_RGBA_BYTES || dx >= 2 || dy >= 2 {
        return;
    }
    let qx_bytes = dx * HALF_ROW;
    let qy_base = dy * HALF;
    for ty in 0..HALF {
        let dst_off = (qy_base + ty) * STRIDE + qx_bytes;
        for dst in raw[dst_off..dst_off + HALF_ROW].as_chunks_mut::<4>().0 {
            *dst = px;
        }
    }
    if let Some(e) = edges {
        e.fill_uniform(px);
    }
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "copies 128x128 center into 144x144 padded buffer and clamps its 8-pixel edges"
)]
pub(super) fn init_padded_tile(center: &[u8], padded: &mut [u8]) {
    const CENTER_ROW: usize = SIDE * 4;
    const PAD_ROW: usize = PAD_SIDE * 4;
    const BORDER_PX: usize = BORDER as usize;
    if center.len() < TILE_RGBA_BYTES || padded.len() < PAD_SIDE * PAD_ROW {
        return;
    }
    for row in 0..SIDE {
        let src = row * CENTER_ROW;
        let dst = (row + BORDER_PX) * PAD_ROW + BORDER_PX * 4;
        padded[dst..dst + CENTER_ROW].copy_from_slice(&center[src..src + CENTER_ROW]);
    }
    let first_row = &center[..CENTER_ROW];
    let last_row = &center[(SIDE - 1) * CENTER_ROW..SIDE * CENTER_ROW];
    for row in 0..BORDER_PX {
        let top = row * PAD_ROW + BORDER_PX * 4;
        padded[top..top + CENTER_ROW].copy_from_slice(first_row);
        let bottom = (BORDER_PX + SIDE + row) * PAD_ROW + BORDER_PX * 4;
        padded[bottom..bottom + CENTER_ROW].copy_from_slice(last_row);
    }
    for row in 0..PAD_SIDE {
        let row_start = row * PAD_ROW;
        let left = row_start + BORDER_PX * 4;
        let left_pixel = [padded[left], padded[left + 1], padded[left + 2], padded[left + 3]];
        for dst in padded[row_start..left].as_chunks_mut::<4>().0 {
            *dst = left_pixel;
        }
        let right = row_start + (BORDER_PX + SIDE - 1) * 4;
        let right_pixel = [padded[right], padded[right + 1], padded[right + 2], padded[right + 3]];
        for dst in padded[row_start + (BORDER_PX + SIDE) * 4..row_start + PAD_ROW]
            .as_chunks_mut::<4>()
            .0
        {
            *dst = right_pixel;
        }
    }
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "copies a caller-bounded neighbor border strip between 128x128 and 144x144 RGBA buffers"
)]
pub(super) fn copy_neighbor_strip(
    pixels: &[u8],
    padded: &mut [u8],
    src_origin: (usize, usize),
    dst_origin: (usize, usize),
    extent: (usize, usize),
) {
    let (src_col, src_row) = src_origin;
    let (dst_col, dst_row) = dst_origin;
    let (width, height) = extent;
    let fits = pixels.len() >= TILE_RGBA_BYTES
        && padded.len() >= PAD_SIDE * PAD_SIDE * 4
        && src_col.checked_add(width).is_some_and(|end| end <= SIDE)
        && src_row.checked_add(height).is_some_and(|end| end <= SIDE)
        && dst_col.checked_add(width).is_some_and(|end| end <= PAD_SIDE)
        && dst_row.checked_add(height).is_some_and(|end| end <= PAD_SIDE);
    if !fits {
        return;
    }
    for py in 0..height {
        let src = ((src_row + py) * SIDE + src_col) * 4;
        let dst = ((dst_row + py) * PAD_SIDE + dst_col) * 4;
        padded[dst..dst + width * 4].copy_from_slice(&pixels[src..src + width * 4]);
    }
}

#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "fills a caller-bounded uniform neighbor border strip in a 144x144 RGBA buffer"
)]
pub(super) fn fill_uniform_strip(padded: &mut [u8], dst_origin: (usize, usize), extent: (usize, usize), px: [u8; 4]) {
    let (dst_col, dst_row) = dst_origin;
    let (width, height) = extent;
    let fits = padded.len() >= PAD_SIDE * PAD_SIDE * 4
        && dst_col.checked_add(width).is_some_and(|end| end <= PAD_SIDE)
        && dst_row.checked_add(height).is_some_and(|end| end <= PAD_SIDE);
    if !fits {
        return;
    }
    for py in 0..height {
        let dst = ((dst_row + py) * PAD_SIDE + dst_col) * 4;
        for out_px in padded[dst..dst + width * 4].as_chunks_mut::<4>().0 {
            *out_px = px;
        }
    }
}
