//! SE-inspired 2D virtual texture shelf packing, mip pyramid generation, and GTP page writing.

mod codec;
#[cfg(test)]
mod tests;

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use super::{
    BORDER, CODEC, Codec, FLAT_TILE, HEADER, LAYERS, MAGIC, MAX_LEVELS, MAX_WIDTH, NO_TILE, OTHER_LEVEL, PAGE_FILE,
    PAGE_SIZE, PIXELS, Source, TILE, VERSION, Writer, at, count, parent, u32_at,
};
pub use codec::WorkerScratch;
use codec::{
    BC_MIP, BC_TILE, ChunkCompression, MIP_SIDE, PAD_SIDE, PrevTile, SIDE, TILE_RGBA_BYTES, TileEdges,
    copy_half_quadrant, copy_neighbor_strip, decode_bc3_quadrant_downsample, decode_bc3_rect_into, downsample_into,
    encode_bc3_into, extract_prev_tile, fastlz_decompress_into, fill_missing_quadrant, fill_uniform_quadrant,
    fill_uniform_strip, init_padded_tile, lz4_compress_with, lz4_decompress_into,
};

const GTP_HEADER: usize = 24;
const GTP_PAGE: usize = PAGE_SIZE as usize;
const GTP_MAGIC: u32 = 0x5041_5247;
const BC3_FOURCC: u32 = 0x2033_4342;
const BC_CHUNK_MAX: usize = BC_TILE + BC_MIP;
const BORDER_USIZE: usize = BORDER as usize;

const SLOT_W: u32 = 2048;
const SLOT_H: u32 = 1024;
const ROW_WORDS: usize = (SLOT_W / 64) as usize;

type ReadIntoFn<'a> = &'a mut dyn FnMut(&str, u64, &mut [u8]) -> Result<(), String>;
type LevelWork = (Vec<(u32, u32, u32)>, Vec<(usize, u16, u16, u16)>);

fn codecs_compatible(a: &[Codec], b: &[Codec]) -> bool {
    a.iter().all(|x| {
        b.iter()
            .all(|y| x.id != y.id || (x.kind == y.kind && x.settings == y.settings))
    })
}

fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    data.get(offset..)?.first_chunk::<2>().copied().map(u16::from_le_bytes)
}

fn tile_cell(layer: u32, x: u32, y: u32, lw: u32) -> Option<usize> {
    y.checked_mul(lw)?
        .checked_add(x)?
        .checked_mul(LAYERS)?
        .checked_add(layer)
        .and_then(|cell| usize::try_from(cell).ok())
}

struct Bin2D {
    rows: Vec<[u64; ROW_WORDS]>,
    names: HashSet<String>,
    codecs: Vec<Codec>,
    layers: Option<Vec<u8>>,
    pages: usize,
    members: Vec<(usize, u32, u32)>,
    max_x: u32,
    max_y: u32,
}

impl Bin2D {
    fn new() -> Self {
        Self {
            rows: vec![[0; ROW_WORDS]; SLOT_H as usize],
            names: HashSet::new(),
            codecs: Vec::new(),
            layers: None,
            pages: 1,
            members: Vec::new(),
            max_x: 0,
            max_y: 0,
        }
    }

    fn dimensions(&self) -> (u32, u32) {
        let height = self.max_y.next_power_of_two().max(1);
        let width = self.max_x.next_power_of_two().max(height);
        (width, height)
    }

    fn acceptable(&self, source: &Source) -> bool {
        self.pages
            .checked_add(source.page_files.len() / PAGE_FILE)
            .and_then(|pages| pages.checked_add(1))
            .is_some_and(|pages| u16::try_from(pages).is_ok())
            && self.layers.as_ref().is_none_or(|layers| *layers == source.layers)
            && !source.names().any(|name| {
                if name.is_ascii() {
                    self.names.contains(&name.to_ascii_lowercase())
                } else {
                    self.names.contains(&name.to_lowercase())
                }
            })
            && codecs_compatible(&self.codecs, &source.codecs)
    }

    fn row_free(row: &[u64; ROW_WORDS], x: u32, width: u32) -> bool {
        let Some(end) = x.checked_add(width) else {
            return false;
        };
        let mut pos = x;
        while pos < end {
            let word = (pos / 64) as usize;
            let bit = pos % 64;
            let take = 64_u32.saturating_sub(bit).min(end.saturating_sub(pos));
            let mask = if take == 64 {
                u64::MAX
            } else {
                1_u64.wrapping_shl(take).wrapping_sub(1).wrapping_shl(bit)
            };
            let Some(&bits) = row.get(word) else {
                return false;
            };
            if bits & mask != 0 {
                return false;
            }
            pos = pos.saturating_add(take);
        }
        true
    }

    fn row_set(&mut self, y: u32, x: u32, width: u32) {
        let Some(row) = self.rows.get_mut(y as usize) else {
            return;
        };
        let end = x.saturating_add(width);
        let mut pos = x;
        while pos < end {
            let word = (pos / 64) as usize;
            let bit = pos % 64;
            let take = 64_u32.saturating_sub(bit).min(end.saturating_sub(pos));
            let mask = if take == 64 {
                u64::MAX
            } else {
                1_u64.wrapping_shl(take).wrapping_sub(1).wrapping_shl(bit)
            };
            if let Some(bits) = row.get_mut(word) {
                *bits |= mask;
            }
            pos = pos.saturating_add(take);
        }
    }

    fn find(&self, width: u32, height: u32) -> Option<(u32, u32)> {
        if width == 0 || height == 0 || width > SLOT_W || height > SLOT_H {
            return None;
        }
        let step = height;
        let mut y = 0_u32;
        while y.checked_add(height).is_some_and(|y_end| y_end <= SLOT_H) {
            let y_end = y.saturating_add(height);
            let mut x = 0_u32;
            while x.checked_add(width).is_some_and(|x_end| x_end <= SLOT_W) {
                let fits = (y..y_end).all(|row| {
                    self.rows
                        .get(row as usize)
                        .is_some_and(|bits| Self::row_free(bits, x, width))
                });
                if fits {
                    return Some((x, y));
                }
                x = x.saturating_add(step);
            }
            y = y.saturating_add(step);
        }
        None
    }

    fn place(&mut self, source_index: usize, source: &Source, x: u32, y: u32) {
        for row in y..y.saturating_add(source.height) {
            self.row_set(row, x, source.width);
        }
        if self.layers.is_none() {
            self.layers = Some(source.layers.clone());
        }
        self.names.extend(source.names().map(str::to_lowercase));
        for codec in &source.codecs {
            if !self.codecs.contains(codec) {
                self.codecs.push(Codec {
                    id: codec.id,
                    kind: codec.kind,
                    settings: codec.settings.clone(),
                });
            }
        }
        self.pages = self.pages.saturating_add(source.page_files.len() / PAGE_FILE);
        self.members.push((source_index, x, y));
        self.max_x = self.max_x.max(x.saturating_add(source.width));
        self.max_y = self.max_y.max(y.saturating_add(source.height));
    }
}

fn pack_2d_indices(sources: &[Source], indices: &[usize], usable: Option<&[bool]>) -> Vec<Bin2D> {
    let mut bins: Vec<Bin2D> = Vec::new();
    for &position in indices {
        if usable.is_some_and(|flags| !flags.get(position).copied().unwrap_or(false)) {
            continue;
        }
        let Some(source) = sources.get(position) else {
            continue;
        };
        let mut placed = false;
        for bin in &mut bins {
            if !bin.acceptable(source) {
                continue;
            }
            if let Some((x, y)) = bin.find(source.width, source.height) {
                bin.place(position, source, x, y);
                placed = true;
                break;
            }
        }
        if !placed {
            let mut bin = Bin2D::new();
            if let Some((x, y)) = bin.find(source.width, source.height) {
                bin.place(position, source, x, y);
                bins.push(bin);
            }
        }
    }
    bins
}

/// One 2D merge placement.
pub struct Bin {
    /// Source index, tile column and tile row of each placed file.
    pub members: Vec<(usize, u32, u32)>,
    /// Merged tile-width.
    pub width: u32,
    /// Merged tile-height.
    pub height: u32,
}

/// The result of a 2D merge of one bin.
pub struct Output {
    /// The merged GTS file.
    pub gts: Vec<u8>,
    /// Name and bytes of the generated mip page file, when mip tiles were generated.
    pub generated_page: Option<(String, Vec<u8>)>,
    /// Number of generated mip tiles.
    pub generated_tiles: usize,
}

/// Returns the page file names that `source` uses, in source order.
#[must_use]
pub fn page_files(source: &Source) -> Vec<String> {
    source
        .page_files
        .as_chunks::<PAGE_FILE>()
        .0
        .iter()
        .filter_map(|entry| {
            let units: Vec<u16> = entry
                .get(..512)?
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&pair| u16::from_le_bytes(pair))
                .take_while(|&unit| unit != 0)
                .collect();
            Some(String::from_utf16_lossy(&units))
        })
        .collect()
}

/// Plans 2D bins for the sources whose `usable` flag is true.
#[must_use]
pub fn plan(sources: &[Source], usable: &[bool]) -> Vec<Bin> {
    let mut indices: Vec<usize> = (0..sources.len()).collect();
    indices.sort_by(|&a, &b| {
        let sa = sources.get(a);
        let sb = sources.get(b);
        sb.map(|s| s.height)
            .cmp(&sa.map(|s| s.height))
            .then_with(|| sb.map(|s| s.width).cmp(&sa.map(|s| s.width)))
            .then_with(|| a.cmp(&b))
    });
    pack_2d_indices(sources, &indices, Some(usable))
        .into_iter()
        .map(|bin| {
            let (width, height) = bin.dimensions();
            Bin {
                members: bin.members,
                width,
                height,
            }
        })
        .collect()
}

fn c_string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(bytes.get(..end).unwrap_or(bytes)).into_owned()
}

fn page_entry(name: &str, num_pages: u32, checksum: [u8; 16]) -> Result<Vec<u8>, String> {
    let units: Vec<u16> = name.encode_utf16().collect();
    if units.len() >= 256 {
        return Err("generated page name exceeds 255 UTF-16 units".to_string());
    }
    let mut entry = vec![0_u8; PAGE_FILE];
    let name_field = entry.get_mut(..512).ok_or("page entry too short")?;
    for (dst, unit) in name_field.as_chunks_mut::<2>().0.iter_mut().zip(units) {
        *dst = unit.to_le_bytes();
    }
    entry
        .get_mut(512..516)
        .ok_or("page entry too short")?
        .copy_from_slice(&num_pages.to_le_bytes());
    entry
        .get_mut(516..532)
        .ok_or("page entry too short")?
        .copy_from_slice(&checksum);
    entry
        .get_mut(532..536)
        .ok_or("page entry too short")?
        .copy_from_slice(&2_u32.to_le_bytes());
    Ok(entry)
}

struct GtpPage {
    chunks: Vec<u8>,
    offsets: Vec<u32>,
    budget: usize,
}

struct GtpWriter {
    guid: [u8; 16],
    pages: Vec<GtpPage>,
}

impl GtpWriter {
    fn new(seed: u64) -> Self {
        let mut state = seed ^ 0x9e37_79b9_7f4a_7c15;
        let mut guid = [0_u8; 16];
        for chunk in guid.as_chunks_mut::<8>().0 {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut value = state;
            value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            value ^= value >> 31;
            *chunk = value.to_le_bytes();
        }
        guid[0] |= 1;
        Self {
            guid,
            pages: Vec::new(),
        }
    }

    fn add(&mut self, codec: u32, parameter_block: u32, data: &[u8]) -> Result<(u16, u16), String> {
        let chunk_size = 16_usize
            .checked_add(data.len())
            .ok_or_else(|| "chunk size overflow".to_string())?;
        let need_new = self
            .pages
            .last()
            .is_none_or(|page| page.budget.saturating_add(chunk_size) > GTP_PAGE);
        if need_new {
            let budget = 4_usize.saturating_add(if self.pages.is_empty() { GTP_HEADER } else { 0 });
            if budget.saturating_add(chunk_size) > GTP_PAGE {
                return Err("chunk does not fit a page".to_string());
            }
            self.pages.push(GtpPage {
                chunks: Vec::with_capacity(256 * 1024),
                offsets: Vec::with_capacity(128),
                budget,
            });
        }
        let page_number = self.pages.len().checked_sub(1).ok_or("no page")?;
        let page_index = u16::try_from(page_number).map_err(|_| "too many pages")?;
        let page = self.pages.get_mut(page_number).ok_or("no page")?;
        let chunk_index = u16::try_from(page.offsets.len()).map_err(|_| "too many chunks")?;
        let offset = u32::try_from(page.chunks.len()).map_err(|_| "page too large")?;
        let size = u32::try_from(data.len()).map_err(|_| "chunk too large")?;
        page.offsets.push(offset);
        page.chunks.extend_from_slice(&codec.to_le_bytes());
        page.chunks.extend_from_slice(&parameter_block.to_le_bytes());
        page.chunks.extend_from_slice(&size.to_le_bytes());
        page.chunks.extend_from_slice(data);
        page.budget = page.budget.saturating_add(chunk_size);
        Ok((page_index, chunk_index))
    }

    fn write(&self) -> Result<Vec<u8>, String> {
        let total_bytes = self
            .pages
            .len()
            .checked_mul(GTP_PAGE)
            .ok_or("generated GTP size overflow")?;
        let mut out = vec![0_u8; total_bytes];
        for (buf, (page_index, page)) in out
            .as_chunks_mut::<GTP_PAGE>()
            .0
            .iter_mut()
            .zip(self.pages.iter().enumerate())
        {
            let mut offset = 0_usize;
            if page_index == 0 {
                buf.get_mut(0..4)
                    .ok_or("short GTP page")?
                    .copy_from_slice(&GTP_MAGIC.to_le_bytes());
                buf.get_mut(4..8)
                    .ok_or("short GTP page")?
                    .copy_from_slice(&4_u32.to_le_bytes());
                buf.get_mut(8..24).ok_or("short GTP page")?.copy_from_slice(&self.guid);
                offset = GTP_HEADER;
            }
            let num = u32::try_from(page.offsets.len()).map_err(|_| "too many chunks in page")?;
            let count_end = offset.checked_add(4).ok_or("page offset overflow")?;
            buf.get_mut(offset..count_end)
                .ok_or("short GTP page")?
                .copy_from_slice(&num.to_le_bytes());
            offset = count_end;
            let table_bytes = page.offsets.len().checked_mul(4).ok_or("chunk table overflow")?;
            let chunks_start = offset.checked_add(table_bytes).ok_or("chunk table overflow")?;
            let table_slice = buf.get_mut(offset..chunks_start).ok_or("chunk table exceeds page")?;
            for (dst, &rel) in table_slice.as_chunks_mut::<4>().0.iter_mut().zip(&page.offsets) {
                let rel_usize = usize::try_from(rel).map_err(|_| "chunk offset overflow")?;
                let position = chunks_start.checked_add(rel_usize).ok_or("chunk position overflow")?;
                let position_u32 = u32::try_from(position).map_err(|_| "chunk position overflow")?;
                *dst = position_u32.to_le_bytes();
            }
            let chunks_end = chunks_start
                .checked_add(page.chunks.len())
                .ok_or("chunk data overflow")?;
            buf.get_mut(chunks_start..chunks_end)
                .ok_or("chunk data exceeds page")?
                .copy_from_slice(&page.chunks);
        }
        Ok(out)
    }
}

fn lz4_bc_parameter(data_type: u8) -> Vec<u8> {
    let mut settings = Vec::with_capacity(56);
    settings.extend_from_slice(&0x238e_u16.to_le_bytes());
    settings.extend_from_slice(b"lz4\0");
    settings.extend_from_slice(&[0_u8; 12]);
    settings.extend_from_slice(b"lz40.1.0\0");
    settings.extend_from_slice(&[0_u8; 14]);
    settings.push(data_type);
    settings.extend_from_slice(&[0_u8; 2]);
    settings.extend_from_slice(&BC3_FOURCC.to_le_bytes());
    settings.push(0);
    settings.push(1);
    settings.extend_from_slice(&[0_u8; 6]);
    settings
}

fn uniform_parameter(data_type: u32) -> Vec<u8> {
    let mut settings = Vec::with_capacity(16);
    settings.extend_from_slice(&0x42_u16.to_le_bytes());
    settings.extend_from_slice(&[0_u8; 2]);
    settings.extend_from_slice(&4_u32.to_le_bytes());
    settings.extend_from_slice(&1_u32.to_le_bytes());
    settings.extend_from_slice(&data_type.to_le_bytes());
    settings
}

fn page_name(page_files: &[u8], index: u16) -> Option<String> {
    let start = usize::from(index).checked_mul(PAGE_FILE)?;
    let end = start.checked_add(PAGE_FILE)?;
    let entry = page_files.get(start..end)?;
    let units: Vec<u16> = entry
        .get(..512)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .take_while(|&unit| unit != 0)
        .collect();
    Some(String::from_utf16_lossy(&units))
}

fn next_codec_id(codecs: &[Codec]) -> Result<u32, String> {
    codecs
        .iter()
        .map(|codec| codec.id)
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| "codec id overflow".to_string())
}

fn ensure_lz4_bc_codec(codecs: &mut Vec<Codec>, data_type: u32) -> Result<u32, String> {
    let data_type_byte = u8::try_from(data_type).map_err(|_| "bad layer data type")?;
    for codec in codecs.iter() {
        if codec.kind == 9
            && u16_at(&codec.settings, 0) == Some(0x238e)
            && codec.settings.get(2..18).is_some_and(|s| c_string(s) == "lz4")
            && codec.settings.get(18..34).is_some_and(|s| c_string(s) == "lz40.1.0")
            && codec.settings.get(41).copied() == Some(data_type_byte)
            && u32_at(&codec.settings, 44) == Some(BC3_FOURCC)
            && codec.settings.get(48).copied() == Some(0)
            && codec.settings.get(49).copied() == Some(1)
        {
            return Ok(codec.id);
        }
    }
    let id = next_codec_id(codecs)?;
    codecs.push(Codec {
        id,
        kind: 9,
        settings: lz4_bc_parameter(data_type_byte),
    });
    Ok(id)
}

fn ensure_uniform_codec(codecs: &mut Vec<Codec>, data_type: u32) -> Result<u32, String> {
    let data_type_byte = u8::try_from(data_type).map_err(|_| "bad layer data type")?;
    for codec in codecs.iter() {
        if codec.kind == 0
            && u16_at(&codec.settings, 0) == Some(0x42)
            && u32_at(&codec.settings, 4) == Some(4)
            && u32_at(&codec.settings, 8) == Some(1)
            && u32_at(&codec.settings, 12) == Some(u32::from(data_type_byte))
        {
            return Ok(codec.id);
        }
    }
    let id = next_codec_id(codecs)?;
    codecs.push(Codec {
        id,
        kind: 0,
        settings: uniform_parameter(data_type),
    });
    Ok(id)
}

#[derive(Clone, Copy)]
struct RawChunkRef {
    codec: u32,
    parameter: u32,
    start: usize,
    len: usize,
}

struct RawChunkStore {
    arena: Vec<u8>,
    entries: Vec<(usize, RawChunkRef)>,
}

impl RawChunkStore {
    fn new() -> Self {
        Self {
            arena: Vec::new(),
            entries: Vec::new(),
        }
    }

    fn clear(&mut self) {
        self.arena.clear();
        self.entries.clear();
    }

    fn push(&mut self, flat_index: usize, codec: u32, parameter: u32, data: &[u8]) {
        let start = self.arena.len();
        self.arena.extend_from_slice(data);
        self.entries.push((
            flat_index,
            RawChunkRef {
                codec,
                parameter,
                start,
                len: data.len(),
            },
        ));
    }

    fn finish(&mut self) {
        self.entries.sort_unstable_by_key(|&(fi, _)| fi);
    }

    #[inline]
    fn get(&self, flat_index: usize) -> Option<(u32, u32, &[u8])> {
        let idx = self.entries.binary_search_by_key(&flat_index, |&(fi, _)| fi).ok()?;
        let r = self.entries.get(idx)?.1;
        let end = r.start.checked_add(r.len)?;
        Some((r.codec, r.parameter, self.arena.get(r.start..end)?))
    }
}

fn resolve_codec_methods(codecs: &[Codec]) -> HashMap<u32, ChunkCompression> {
    let mut map = HashMap::with_capacity(codecs.len());
    for codec in codecs {
        if codec.kind != 9 || u32_at(&codec.settings, 44) != Some(BC3_FOURCC) {
            continue;
        }
        let Some(bytes) = codec.settings.get(2..18) else {
            continue;
        };
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        let Some(name) = bytes.get(..end) else {
            continue;
        };
        let method = match name {
            b"raw" => Some(ChunkCompression::Raw),
            b"lz4" => Some(ChunkCompression::Lz4),
            b"lz77" | b"fastlz" => Some(ChunkCompression::FastLz),
            _ => None,
        };
        if let Some(method) = method {
            map.insert(codec.id, method);
        }
    }
    map
}

fn decompress_chunk_prefix<'a>(
    parameter: u32,
    data: &'a [u8],
    methods: &HashMap<u32, ChunkCompression>,
    stop_at: usize,
    decomp_buf: &'a mut Vec<u8>,
) -> Result<&'a [u8], String> {
    let method = methods
        .get(&parameter)
        .copied()
        .ok_or_else(|| "unknown or unsupported codec parameter block".to_string())?;
    let slice = match method {
        ChunkCompression::Raw => data.get(..stop_at).ok_or("raw tile is too short")?,
        ChunkCompression::Lz4 => {
            lz4_decompress_into(data, BC_CHUNK_MAX, stop_at, decomp_buf)?;
            decomp_buf.get(..stop_at).ok_or("decompressed tile is too short")?
        }
        ChunkCompression::FastLz => {
            fastlz_decompress_into(data, BC_CHUNK_MAX, stop_at, decomp_buf)?;
            decomp_buf.get(..stop_at).ok_or("decompressed tile is too short")?
        }
    };
    Ok(slice)
}

#[allow(
    clippy::too_many_arguments,
    reason = "downsample helper takes chunk fields, destination quadrant and scratch buffer"
)]
fn downsample_source_chunk_quadrant(
    codec: u32,
    parameter: u32,
    data: &[u8],
    methods: &HashMap<u32, ChunkCompression>,
    raw: &mut [u8],
    dx: usize,
    dy: usize,
    edges: Option<&mut TileEdges>,
    decomp_buf: &mut Vec<u8>,
) -> Result<(), String> {
    match codec {
        0 => {
            let px = *data
                .first_chunk::<4>()
                .filter(|_| data.len() == 4)
                .ok_or("uniform chunk is not four bytes")?;
            fill_uniform_quadrant(raw, dx, dy, px, edges);
            Ok(())
        }
        9 => {
            let bc = decompress_chunk_prefix(parameter, data, methods, BC_TILE, decomp_buf)?;
            decode_bc3_quadrant_downsample(bc, raw, dx, dy, edges);
            Ok(())
        }
        other => Err(format!("unsupported tile codec {other}")),
    }
}

/// One encoded mip tile produced by a [`LevelPass2`] worker.
pub struct EncodedTile {
    orig_i: usize,
    codec: u32,
    data: Vec<u8>,
    prev: PrevTile,
}

#[allow(
    clippy::too_many_arguments,
    reason = "neighbor border fill takes direction offsets, level tables, and scratch"
)]
fn fill_neighbor_border(
    x: u32,
    y: u32,
    layer: u32,
    lw: u32,
    lh: u32,
    level_grid: &[u32],
    curr_gen_idx: &[u32],
    curr_tiles: &[Vec<u8>],
    raw_chunks: &RawChunkStore,
    methods: &HashMap<u32, ChunkCompression>,
    scratch: &mut WorkerScratch,
) -> Result<(), String> {
    const SKIP: usize = BORDER_USIZE / 4;
    const BLOCKS: usize = PAD_SIDE / 4;
    const EDGE_SRC: usize = SIDE - BORDER_USIZE;
    const FAR_DST: usize = BORDER_USIZE + SIDE;
    for dy in -1_i32..=1 {
        let Some(ny) = y.checked_add_signed(dy).filter(|&ny| ny < lh) else {
            continue;
        };
        let src_offset_y = if dy < 0 { EDGE_SRC } else { 0 };
        let dst_offset_y = match dy.cmp(&0) {
            std::cmp::Ordering::Less => 0,
            std::cmp::Ordering::Equal => BORDER_USIZE,
            std::cmp::Ordering::Greater => FAR_DST,
        };
        let extent_y = if dy == 0 { SIDE } else { BORDER_USIZE };
        for dx in -1_i32..=1 {
            if dx == 0 && dy == 0 {
                continue;
            }
            let Some(nx) = x.checked_add_signed(dx).filter(|&nx| nx < lw) else {
                continue;
            };
            let src_offset_x = if dx < 0 { EDGE_SRC } else { 0 };
            let dst_offset_x = match dx.cmp(&0) {
                std::cmp::Ordering::Less => 0,
                std::cmp::Ordering::Equal => BORDER_USIZE,
                std::cmp::Ordering::Greater => FAR_DST,
            };
            let extent_x = if dx == 0 { SIDE } else { BORDER_USIZE };
            let n_cell = tile_cell(layer, nx, ny, lw).ok_or("neighbor cell overflow")?;
            let gen_slot = curr_gen_idx.get(n_cell).copied().unwrap_or(NO_TILE);
            if gen_slot != NO_TILE {
                let pixels = curr_tiles
                    .get(gen_slot as usize)
                    .map(Vec::as_slice)
                    .ok_or("missing neighbor generated tile")?;
                copy_neighbor_strip(
                    pixels,
                    &mut scratch.padded,
                    (src_offset_x, src_offset_y),
                    (dst_offset_x, dst_offset_y),
                    (extent_x, extent_y),
                );
                continue;
            }
            let index = level_grid.get(n_cell).copied().unwrap_or(NO_TILE);
            if index == NO_TILE || (index & OTHER_LEVEL) != 0 {
                continue;
            }
            let (codec, parameter, data) = raw_chunks.get(index as usize).ok_or("missing neighbor source chunk")?;
            match codec {
                0 => {
                    let px = *data
                        .first_chunk::<4>()
                        .filter(|_| data.len() == 4)
                        .ok_or("uniform chunk is not four bytes")?;
                    fill_uniform_strip(
                        &mut scratch.padded,
                        (dst_offset_x, dst_offset_y),
                        (extent_x, extent_y),
                        px,
                    );
                }
                9 => {
                    let bx0 = SKIP.saturating_add(src_offset_x / 4);
                    let bx1 = bx0.saturating_add(extent_x / 4);
                    let by0 = SKIP.saturating_add(src_offset_y / 4);
                    let by1 = by0.saturating_add(extent_y / 4);
                    let stop_at = by1.saturating_mul(BLOCKS).saturating_mul(16);
                    let bc = decompress_chunk_prefix(parameter, data, methods, stop_at, &mut scratch.decomp)?;
                    decode_bc3_rect_into(
                        bc,
                        bx0..bx1,
                        by0..by1,
                        &mut scratch.padded,
                        (dst_offset_x, dst_offset_y),
                    );
                }
                other => return Err(format!("unsupported tile codec {other}")),
            }
        }
    }
    Ok(())
}

#[allow(
    clippy::too_many_arguments,
    reason = "pad-and-encode helper takes immutable level tables and reusable worker scratch"
)]
fn pad_and_encode_tile(
    x: u32,
    y: u32,
    layer: u32,
    lw: u32,
    lh: u32,
    level_grid: &[u32],
    curr_gen_idx: &[u32],
    curr_tiles: &[Vec<u8>],
    raw_chunks: &RawChunkStore,
    methods: &HashMap<u32, ChunkCompression>,
    need_prev: bool,
    scratch: &mut WorkerScratch,
) -> Result<(u32, Vec<u8>, PrevTile), String> {
    let center_cell = tile_cell(layer, x, y, lw).ok_or("center cell overflow")?;
    let center_slot = curr_gen_idx.get(center_cell).copied().unwrap_or(NO_TILE);
    if center_slot == NO_TILE {
        return Err("generated tile has no centre".to_string());
    }
    let center = curr_tiles
        .get(center_slot as usize)
        .map(Vec::as_slice)
        .ok_or("generated tile center out of range")?;
    scratch.ensure_encode_bufs();
    init_padded_tile(center, &mut scratch.padded);
    fill_neighbor_border(
        x,
        y,
        layer,
        lw,
        lh,
        level_grid,
        curr_gen_idx,
        curr_tiles,
        raw_chunks,
        methods,
        scratch,
    )?;
    let padded_px = scratch.padded.as_chunks::<4>().0;
    if let Some(&first_px) = padded_px.first()
        && padded_px.iter().all(|&px| px == first_px)
    {
        let prev = if need_prev {
            PrevTile::Uniform(first_px)
        } else {
            PrevTile::None
        };
        return Ok((0, first_px.to_vec(), prev));
    }
    let (bc_tile, bc_mip) = scratch
        .bc
        .split_at_mut_checked(BC_TILE)
        .ok_or("BC scratch buffer too short")?;
    encode_bc3_into(&scratch.padded, PAD_SIDE, bc_tile);
    downsample_into(&scratch.padded, PAD_SIDE, PAD_SIDE, &mut scratch.mip);
    let prev = if need_prev {
        extract_prev_tile(center, &scratch.mip)
    } else {
        PrevTile::None
    };
    encode_bc3_into(&scratch.mip, MIP_SIDE, bc_mip);
    lz4_compress_with(&scratch.bc, &mut scratch.lz4_table, &mut scratch.lz4_out);
    Ok((9, scratch.lz4_out.clone(), prev))
}

struct CachedPage {
    entries_end: u32,
    offsets: Vec<u32>,
    next_offsets: Vec<u32>,
    prefix_start: u32,
    prefix: Vec<u8>,
}

struct GtpPageCache {
    pages: HashMap<(u16, u16), CachedPage>,
    io_buf: Vec<u8>,
    items_buf: Vec<(usize, u32, u32)>,
    exact_buf: Vec<u8>,
}

impl GtpPageCache {
    fn new() -> Self {
        Self {
            pages: HashMap::new(),
            io_buf: Vec::new(),
            items_buf: Vec::new(),
            exact_buf: Vec::new(),
        }
    }

    fn ensure_page(
        &mut self,
        page_file: u16,
        page_index: u16,
        name: &str,
        read_into: ReadIntoFn<'_>,
    ) -> Result<&CachedPage, String> {
        let key = (page_file, page_index);
        match self.pages.entry(key) {
            Entry::Occupied(entry) => Ok(entry.into_mut()),
            Entry::Vacant(slot) => {
                let page_start = u64::from(page_index)
                    .checked_mul(u64::from(PAGE_SIZE))
                    .ok_or("page offset overflow")?;
                let table_rel = if page_index == 0 {
                    u32::try_from(GTP_HEADER).map_err(|_| "header size overflow")?
                } else {
                    0
                };
                let table_offset = page_start
                    .checked_add(u64::from(table_rel))
                    .ok_or("page table overflow")?;
                let prefix_len = 4096_usize.min(GTP_PAGE.saturating_sub(table_rel as usize));
                let mut prefix = vec![0_u8; prefix_len];
                read_into(name, table_offset, &mut prefix)?;
                let num = usize::try_from(u32_at(&prefix, 0).ok_or("short page chunk table")?)
                    .map_err(|_| "chunk count overflow")?;
                let table_bytes = num
                    .checked_mul(4)
                    .and_then(|n| n.checked_add(4))
                    .ok_or("page table overflow")?;
                let entries_end = u64::from(table_rel)
                    .checked_add(u64::try_from(table_bytes).map_err(|_| "page table overflow")?)
                    .ok_or("page table overflow")?;
                if entries_end > u64::from(PAGE_SIZE) {
                    return Err("page chunk table exceeds page".to_string());
                }
                if table_bytes > prefix.len() {
                    let old_len = prefix.len();
                    prefix.resize(table_bytes, 0);
                    let tail_off = table_offset
                        .checked_add(u64::try_from(old_len).map_err(|_| "page table overflow")?)
                        .ok_or("page table overflow")?;
                    let tail = prefix.get_mut(old_len..).ok_or("short prefix buffer")?;
                    read_into(name, tail_off, tail)?;
                }
                let mut offsets = Vec::with_capacity(num);
                let mut strictly_inc = true;
                let mut prev = 0_u32;
                let offset_table = prefix.get(4..table_bytes).ok_or("short chunk offset table")?;
                for (i, &word) in offset_table.as_chunks::<4>().0.iter().enumerate() {
                    let off = u32::from_le_bytes(word);
                    if i > 0 && off <= prev {
                        strictly_inc = false;
                    }
                    prev = off;
                    offsets.push(off);
                }
                let mut next_offsets = vec![PAGE_SIZE; num];
                if strictly_inc {
                    for (dst, &next) in next_offsets.iter_mut().zip(offsets.iter().skip(1)) {
                        *dst = next;
                    }
                }
                let entries_end_u32 = u32::try_from(entries_end).map_err(|_| "page table overflow")?;
                Ok(slot.insert(CachedPage {
                    entries_end: entries_end_u32,
                    offsets,
                    next_offsets,
                    prefix_start: table_rel,
                    prefix,
                }))
            }
        }
    }

    fn collect_page_items(&mut self, pf: u16, pi: u16, group: &[(usize, u16, u16, u16)]) -> Result<(), String> {
        const MIP_U32: u32 = TILE / 2;
        const MAX_CHUNK_SPAN: u32 = 12 + TILE * TILE + MIP_U32 * MIP_U32;
        self.items_buf.clear();
        let page = self.pages.get(&(pf, pi)).ok_or("cached page missing")?;
        for &(flat_index, _, _, chunk_index) in group {
            let ci = usize::from(chunk_index);
            let rel = *page.offsets.get(ci).ok_or("page chunk index out of range")?;
            if rel < page.entries_end {
                return Err("chunk offset inside table".to_string());
            }
            if u64::from(rel)
                .checked_add(12)
                .is_none_or(|end| end > u64::from(PAGE_SIZE))
            {
                return Err("chunk header exceeds page".to_string());
            }
            let next_off = page.next_offsets.get(ci).copied().unwrap_or(PAGE_SIZE);
            let end_hint = next_off
                .min(rel.saturating_add(MAX_CHUNK_SPAN))
                .max(rel.saturating_add(12))
                .min(PAGE_SIZE);
            self.items_buf.push((flat_index, rel, end_hint));
        }
        self.items_buf.sort_unstable_by_key(|&(_, rel, _)| rel);
        Ok(())
    }

    fn read_page_group(
        &mut self,
        pf: u16,
        pi: u16,
        name: &str,
        group: &[(usize, u16, u16, u16)],
        read_into: ReadIntoFn<'_>,
        out: &mut RawChunkStore,
    ) -> Result<(), String> {
        const MAX_GAP: u32 = 32 * 1024;
        const MAX_SPAN: u32 = 256 * 1024;
        self.ensure_page(pf, pi, name, read_into)?;
        let page_start = u64::from(pi)
            .checked_mul(u64::from(PAGE_SIZE))
            .ok_or("page offset overflow")?;
        self.collect_page_items(pf, pi, group)?;
        let mut j = 0_usize;
        while let Some(&(_, span_start, initial_end)) = self.items_buf.get(j) {
            let mut span_end = initial_end;
            let mut k = j.saturating_add(1);
            while let Some(&(_, next_rel, next_end)) = self.items_buf.get(k) {
                let candidate_end = span_end.max(next_end);
                if next_rel <= span_end.saturating_add(MAX_GAP) && candidate_end.saturating_sub(span_start) <= MAX_SPAN
                {
                    span_end = candidate_end;
                    k = k.saturating_add(1);
                } else {
                    break;
                }
            }
            let span_len = usize::try_from(span_end.saturating_sub(span_start)).map_err(|_| "span overflow")?;
            let page = self.pages.get(&(pf, pi)).ok_or("cached page missing")?;
            let prefix_len_u32 = u32::try_from(page.prefix.len()).map_err(|_| "prefix length overflow")?;
            let prefix_end = page.prefix_start.saturating_add(prefix_len_u32);
            let in_prefix = span_start >= page.prefix_start && span_end <= prefix_end;
            if !in_prefix {
                self.io_buf.resize(span_len, 0);
                let io_off = page_start
                    .checked_add(u64::from(span_start))
                    .ok_or("page read offset overflow")?;
                read_into(name, io_off, &mut self.io_buf)?;
            }
            let buf: &[u8] = if in_prefix {
                let p_off = usize::try_from(span_start.saturating_sub(page.prefix_start))
                    .map_err(|_| "prefix offset overflow")?;
                let p_end = p_off.checked_add(span_len).ok_or("prefix end overflow")?;
                page.prefix.get(p_off..p_end).ok_or("short cached prefix")?
            } else {
                self.io_buf.get(..span_len).ok_or("short io buffer")?
            };
            let items = self.items_buf.get(j..k).ok_or("item span out of range")?;
            for &(flat_index, rel, _) in items {
                let off = usize::try_from(rel.saturating_sub(span_start)).map_err(|_| "chunk offset overflow")?;
                let codec = u32_at(buf, off).ok_or("short chunk header")?;
                let parameter =
                    u32_at(buf, off.checked_add(4).ok_or("header offset overflow")?).ok_or("short chunk header")?;
                let size = usize::try_from(
                    u32_at(buf, off.checked_add(8).ok_or("header offset overflow")?).ok_or("short chunk header")?,
                )
                .map_err(|_| "chunk size overflow")?;
                let data_end = u64::from(rel)
                    .checked_add(12)
                    .and_then(|v| v.checked_add(u64::try_from(size).ok()?))
                    .ok_or("chunk data overflow")?;
                if data_end > u64::from(PAGE_SIZE) {
                    return Err("chunk data exceeds page".to_string());
                }
                let data_start = off.checked_add(12).ok_or("chunk offset overflow")?;
                let data_slice = data_start.checked_add(size).and_then(|end| buf.get(data_start..end));
                if let Some(chunk_data) = data_slice {
                    out.push(flat_index, codec, parameter, chunk_data);
                } else {
                    self.exact_buf.resize(size, 0);
                    let read_off = page_start
                        .checked_add(u64::from(rel))
                        .and_then(|v| v.checked_add(12))
                        .ok_or("exact chunk read offset overflow")?;
                    read_into(name, read_off, &mut self.exact_buf)?;
                    out.push(flat_index, codec, parameter, &self.exact_buf);
                }
            }
            j = k;
        }
        Ok(())
    }

    fn read_batch(
        &mut self,
        requests: &mut [(usize, u16, u16, u16)],
        page_files: &[u8],
        page_names: &mut [Option<String>],
        read_into: ReadIntoFn<'_>,
        out: &mut RawChunkStore,
    ) -> Result<(), String> {
        requests.sort_unstable_by_key(|&(_, pf, pi, ci)| (pf, pi, ci));
        let mut idx = 0_usize;
        while let Some(&(_, pf, pi, _)) = requests.get(idx) {
            let mut end = idx.saturating_add(1);
            while requests
                .get(end)
                .is_some_and(|&(_, r_pf, r_pi, _)| r_pf == pf && r_pi == pi)
            {
                end = end.saturating_add(1);
            }
            let slot = page_names
                .get_mut(usize::from(pf))
                .ok_or("page file index out of range")?;
            if slot.is_none() {
                *slot = Some(page_name(page_files, pf).ok_or("page file index out of range")?);
            }
            let name = slot.as_deref().ok_or("page file index out of range")?;
            let group = requests.get(idx..end).ok_or("request slice out of range")?;
            self.read_page_group(pf, pi, name, group, read_into, out)?;
            idx = end;
        }
        out.finish();
        Ok(())
    }
}

struct Merged2D {
    gts: Vec<u8>,
    generated_tiles: usize,
    generated_pages: Vec<u8>,
    generated_page_name: Option<String>,
}

fn validate_flat_request(
    flat_index: usize,
    flat: &[u8],
    packed: &[u32],
    page_files: &[u8],
) -> Result<(usize, u16, u16, u16), String> {
    let flat_start = flat_index.checked_mul(FLAT_TILE).ok_or("flat tile index overflow")?;
    let flat_end = flat_start.checked_add(FLAT_TILE).ok_or("flat tile index overflow")?;
    let entry = flat.get(flat_start..flat_end).ok_or("flat tile index out of range")?;
    let page_file = u16_at(entry, 0).ok_or("short flat tile entry")?;
    let page_index = u16_at(entry, 2).ok_or("short flat tile entry")?;
    let chunk_index = u16_at(entry, 4).ok_or("short flat tile entry")?;
    let packed_index =
        usize::try_from(u32_at(entry, 8).ok_or("short flat tile entry")?).map_err(|_| "packed index overflow")?;
    let packed_id = *packed.get(packed_index).ok_or("packed tile index out of range")?;
    if packed_id & 0xf >= LAYERS || ((packed_id >> 4) & 0xf) >= MAX_LEVELS {
        return Err("packed tile id is invalid".to_string());
    }
    let page_start = usize::from(page_file)
        .checked_mul(PAGE_FILE)
        .ok_or("page file index overflow")?;
    let page_end = page_start.checked_add(PAGE_FILE).ok_or("page file index overflow")?;
    let entry_bytes = page_files
        .get(page_start..page_end)
        .ok_or("page file index out of range")?;
    let num_pages = u32_at(entry_bytes, 512).ok_or("short page file entry")?;
    if u32::from(page_index) >= num_pages {
        return Err("page index out of range".to_string());
    }
    Ok((flat_index, page_file, page_index, chunk_index))
}

#[derive(Clone, Copy)]
enum QuadSrc<'a> {
    Missing,
    Generated(&'a PrevTile),
    Chunk(u32, u32, &'a [u8]),
}

#[allow(
    clippy::too_many_arguments,
    reason = "tile generator writes directly into pre-allocated slab slice"
)]
fn generate_tile_raw_into(
    x: u32,
    y: u32,
    layer: u32,
    prev_w: u32,
    prev_h: u32,
    prev_grid: &[u32],
    prev_gen_idx: &[u32],
    prev_tiles: &[PrevTile],
    raw_chunks: &RawChunkStore,
    methods: &HashMap<u32, ChunkCompression>,
    decomp_buf: &mut Vec<u8>,
    raw: &mut [u8],
) -> Result<(), String> {
    let mut quads = [QuadSrc::Missing; 4];
    let mut present_count = 0_usize;
    let mut first_existing = 0_usize;
    for dy in 0..2_u32 {
        for dx in 0..2_u32 {
            let px = x.saturating_mul(2).saturating_add(dx);
            let py = y.saturating_mul(2).saturating_add(dy);
            let q = dy.saturating_mul(2).saturating_add(dx) as usize;
            if px >= prev_w || py >= prev_h {
                continue;
            }
            let cell = tile_cell(layer, px, py, prev_w).ok_or("quadrant cell overflow")?;
            let prev_slot = prev_gen_idx.get(cell).copied().unwrap_or(NO_TILE);
            let src = if prev_slot == NO_TILE {
                let prev_index = prev_grid.get(cell).copied().unwrap_or(NO_TILE);
                if prev_index == NO_TILE || (prev_index & OTHER_LEVEL) != 0 {
                    QuadSrc::Missing
                } else {
                    let (codec, param, data) = raw_chunks
                        .get(prev_index as usize)
                        .ok_or("missing source quadrant chunk")?;
                    QuadSrc::Chunk(codec, param, data)
                }
            } else {
                let prev_tile = prev_tiles
                    .get(prev_slot as usize)
                    .ok_or("missing previous generated tile")?;
                QuadSrc::Generated(prev_tile)
            };
            if !matches!(src, QuadSrc::Missing) {
                if present_count == 0 {
                    first_existing = q;
                }
                present_count = present_count.saturating_add(1);
            }
            if let Some(slot) = quads.get_mut(q) {
                *slot = src;
            }
        }
    }
    let mut edges_arr = if present_count < 4 {
        Some([TileEdges::new(), TileEdges::new(), TileEdges::new(), TileEdges::new()])
    } else {
        None
    };
    for dy in 0..2_usize {
        for dx in 0..2_usize {
            let q = dy.saturating_mul(2).saturating_add(dx);
            let edges = edges_arr.as_mut().and_then(|arr| arr.get_mut(q));
            match quads.get(q).copied().unwrap_or(QuadSrc::Missing) {
                QuadSrc::Missing => {}
                QuadSrc::Generated(prev_tile) => {
                    copy_half_quadrant(prev_tile, raw, dx, dy, edges);
                }
                QuadSrc::Chunk(codec, param, data) => {
                    downsample_source_chunk_quadrant(codec, param, data, methods, raw, dx, dy, edges, decomp_buf)?;
                }
            }
        }
    }
    if let Some(edges_arr) = &edges_arr {
        let sx = first_existing % 2;
        let sy = first_existing / 2;
        for dy in 0..2_usize {
            for dx in 0..2_usize {
                let q = dy.saturating_mul(2).saturating_add(dx);
                if !matches!(quads.get(q), Some(QuadSrc::Missing)) {
                    continue;
                }
                let want_x = usize::from(dx == 0);
                let want_y = usize::from(dy == 0);
                let cand_x = dy.saturating_mul(2).saturating_add(want_x);
                let cand_y = want_y.saturating_mul(2).saturating_add(dx);
                let (sdx, sdy) = if quads.get(cand_x).is_some_and(|s| !matches!(s, QuadSrc::Missing)) {
                    (want_x, dy)
                } else if quads.get(cand_y).is_some_and(|s| !matches!(s, QuadSrc::Missing)) {
                    (dx, want_y)
                } else {
                    (sx, sy)
                };
                let sq = sdy.saturating_mul(2).saturating_add(sdx);
                if let Some(src_edges) = edges_arr.get(sq) {
                    fill_missing_quadrant(raw, dx, dy, src_edges, dx != sdx, dy != sdy);
                }
            }
        }
    }
    Ok(())
}

fn extend_u32_le(file: &mut Vec<u8>, words: &[u32]) {
    let Some(bytes) = words.len().checked_mul(4) else {
        return;
    };
    let start = file.len();
    file.resize(start.saturating_add(bytes), 0);
    if let Some(tail) = file.get_mut(start..) {
        for (dst, &word) in tail.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *dst = word.to_le_bytes();
        }
    }
}

/// Read-only state for parallel Pass 1 (decode + downsample) of one mip level.
pub struct LevelPass1 {
    lw: u32,
    lh: u32,
    prev_w: u32,
    prev_h: u32,
    prev_grid: Vec<u32>,
    prev_gen_idx: Vec<u32>,
    prev_tiles: Vec<PrevTile>,
    raw_chunks: RawChunkStore,
    methods: HashMap<u32, ChunkCompression>,
    new_tiles: Vec<(u32, u32, u32)>,
    work_order: Vec<usize>,
    curr_gen_idx: Vec<u32>,
    thread_count: usize,
}

impl LevelPass1 {
    /// Number of tiles to generate at this level.
    #[must_use]
    pub fn tile_count(&self) -> usize {
        self.new_tiles.len()
    }

    /// Recommended parallelism for this level.
    #[must_use]
    pub fn thread_count(&self) -> usize {
        self.thread_count
    }

    /// Decodes and downsamples `work_order[start..end]` using `scratch`.
    ///
    /// # Errors
    ///
    /// Returns an error if the shard range is out of bounds or any source chunk fails to decode.
    pub fn run_shard(&self, start: usize, end: usize, scratch: &mut WorkerScratch) -> Result<Vec<Vec<u8>>, String> {
        let order_slice = self.work_order.get(start..end).ok_or("pass1 shard out of range")?;
        let mut local = Vec::with_capacity(order_slice.len());
        for &orig_i in order_slice {
            let &(layer, x, y) = self.new_tiles.get(orig_i).ok_or("tile index out of range")?;
            let mut raw = vec![0_u8; TILE_RGBA_BYTES];
            generate_tile_raw_into(
                x,
                y,
                layer,
                self.prev_w,
                self.prev_h,
                &self.prev_grid,
                &self.prev_gen_idx,
                &self.prev_tiles,
                &self.raw_chunks,
                &self.methods,
                &mut scratch.decomp,
                &mut raw,
            )?;
            local.push(raw);
        }
        Ok(local)
    }
}

/// Read-only state for parallel Pass 2 (pad + BC3 encode + LZ4 compress) of one mip level.
pub struct LevelPass2 {
    lw: u32,
    lh: u32,
    curr_grid: Vec<u32>,
    curr_gen_idx: Vec<u32>,
    curr_tiles: Vec<Vec<u8>>,
    raw_chunks: RawChunkStore,
    methods: HashMap<u32, ChunkCompression>,
    new_tiles: Vec<(u32, u32, u32)>,
    work_order: Vec<usize>,
    need_prev: bool,
}

impl LevelPass2 {
    /// Pads, BC3-encodes, and LZ4-compresses `work_order[start..end]` using `scratch`.
    ///
    /// # Errors
    ///
    /// Returns an error if the shard range is out of bounds or any neighbor chunk fails to decode.
    pub fn run_shard(&self, start: usize, end: usize, scratch: &mut WorkerScratch) -> Result<Vec<EncodedTile>, String> {
        let order_slice = self.work_order.get(start..end).ok_or("pass2 shard out of range")?;
        let mut local = Vec::with_capacity(order_slice.len());
        for &orig_i in order_slice {
            let &(layer, x, y) = self.new_tiles.get(orig_i).ok_or("tile index out of range")?;
            let (codec, data, prev) = pad_and_encode_tile(
                x,
                y,
                layer,
                self.lw,
                self.lh,
                &self.curr_grid,
                &self.curr_gen_idx,
                &self.curr_tiles,
                &self.raw_chunks,
                &self.methods,
                self.need_prev,
                scratch,
            )?;
            local.push(EncodedTile {
                orig_i,
                codec,
                data,
                prev,
            });
        }
        Ok(local)
    }
}

struct MergedTables {
    levels: Vec<Vec<u32>>,
    flat: Vec<u8>,
    packed: Vec<u32>,
    page_files: Vec<u8>,
    codecs: Vec<Codec>,
    textures: Vec<u8>,
}

fn copy_source_levels(
    levels: &mut [Vec<u32>],
    width: u32,
    source: &Source,
    x: u32,
    y: u32,
    flat_offset: u32,
) -> Result<(), String> {
    for (level, source_tiles) in source.levels.iter().enumerate() {
        let dst_grid = levels.get_mut(level).ok_or("source has too many levels")?;
        let shift = u32::try_from(level).map_err(|_| "level overflow")?;
        let sw = (source.width >> shift) as usize;
        let sh = (source.height >> shift) as usize;
        let dx = (x >> shift) as usize;
        let dy = (y >> shift) as usize;
        let dw = (width >> shift) as usize;
        let src_row_len = sw.checked_mul(LAYERS as usize).ok_or("row length overflow")?;
        let dst_row_len = dw.checked_mul(LAYERS as usize).ok_or("row length overflow")?;
        let dst_start_col = dx.checked_mul(LAYERS as usize).ok_or("column offset overflow")?;
        for yy in 0..sh {
            let src_base = yy.checked_mul(src_row_len).ok_or("source tile index overflow")?;
            let src_end = src_base.checked_add(src_row_len).ok_or("source tile index overflow")?;
            let src_row = source_tiles
                .get(src_base..src_end)
                .ok_or("source tile index out of range")?;
            let dst_base = dy
                .checked_add(yy)
                .and_then(|row| row.checked_mul(dst_row_len))
                .and_then(|row_off| row_off.checked_add(dst_start_col))
                .ok_or("destination tile index overflow")?;
            let dst_end = dst_base
                .checked_add(src_row_len)
                .ok_or("destination tile index overflow")?;
            let dst_row = dst_grid
                .get_mut(dst_base..dst_end)
                .ok_or("source tile index out of range")?;
            for (&from, slot) in src_row.iter().zip(dst_row.iter_mut()) {
                if from == NO_TILE {
                    continue;
                }
                if *slot != NO_TILE {
                    return Err("overlapping placement".to_string());
                }
                *slot = from.checked_add(flat_offset).ok_or("flat tile index overflow")?;
            }
        }
    }
    Ok(())
}

fn append_source_to_tables(
    tables: &mut MergedTables,
    first_layers: &[u8],
    width: u32,
    height: u32,
    source: &Source,
    x: u32,
    y: u32,
) -> Result<(), String> {
    if x.checked_add(source.width).is_none_or(|end| end > width)
        || y.checked_add(source.height).is_none_or(|end| end > height)
        || source.height == 0
        || x.checked_rem(source.height) != Some(0)
        || y.checked_rem(source.height) != Some(0)
    {
        return Err("invalid placement".to_string());
    }
    if first_layers != source.layers {
        return Err("layer layout mismatch".to_string());
    }
    let page_offset = u16::try_from(tables.page_files.len() / PAGE_FILE).map_err(|_| "too many source page files")?;
    tables.page_files.extend_from_slice(&source.page_files);
    let flat_offset = u32::try_from(tables.flat.len() / FLAT_TILE).map_err(|_| "too many flat tiles")?;
    if flat_offset >= OTHER_LEVEL {
        return Err("flat tile index exceeds 31 bits".to_string());
    }
    let packed_offset = u32::try_from(tables.packed.len()).map_err(|_| "too many packed tiles")?;
    let flat_start = tables.flat.len();
    tables.flat.extend_from_slice(&source.flat_tiles);
    let new_flat = tables
        .flat
        .get_mut(flat_start..)
        .ok_or("flat tile slice out of range")?;
    for dst in new_flat.as_chunks_mut::<FLAT_TILE>().0 {
        let page_file = u16_at(dst, 0)
            .and_then(|pf| pf.checked_add(page_offset))
            .ok_or("page file index overflow")?;
        dst.get_mut(0..2)
            .ok_or("short flat tile")?
            .copy_from_slice(&page_file.to_le_bytes());
        let packed_index = u32_at(dst, 8)
            .and_then(|pi| pi.checked_add(packed_offset))
            .ok_or("packed tile index overflow")?;
        dst.get_mut(8..12)
            .ok_or("short flat tile")?
            .copy_from_slice(&packed_index.to_le_bytes());
    }
    for &tile in &source.packed_tiles {
        let layer = tile & 0xf;
        let level = (tile >> 4) & 0xf;
        let sy = (tile >> 8) & 0xfff;
        let sx = tile >> 20;
        let nx = sx.checked_add(x >> level).ok_or("packed tile x overflow")?;
        let ny = sy.checked_add(y >> level).ok_or("packed tile y overflow")?;
        if nx >= 4096 || ny >= 4096 {
            return Err("packed tile outside grid".to_string());
        }
        tables.packed.push(layer | (level << 4) | (ny << 8) | (nx << 20));
    }
    let source_flat_count = u32::try_from(source.flat_tiles.len() / FLAT_TILE).map_err(|_| "too many flat tiles")?;
    if flat_offset
        .checked_add(source_flat_count)
        .is_none_or(|end| end >= OTHER_LEVEL)
    {
        return Err("flat tile index overflow".to_string());
    }
    copy_source_levels(&mut tables.levels, width, source, x, y, flat_offset)?;
    for codec in &source.codecs {
        if !tables.codecs.contains(codec) {
            tables.codecs.push(Codec {
                id: codec.id,
                kind: codec.kind,
                settings: codec.settings.clone(),
            });
        }
    }
    for texture in &source.textures {
        let start = tables.textures.len();
        tables.textures.extend_from_slice(&texture.node);
        let col_at = start
            .checked_add(texture.column)
            .ok_or("texture column offset overflow")?;
        let old_x = u32_at(&tables.textures, col_at).ok_or("texture column out of range")?;
        let col_end = col_at.checked_add(4).ok_or("texture column offset overflow")?;
        tables
            .textures
            .get_mut(col_at..col_end)
            .ok_or("texture column out of range")?
            .copy_from_slice(&old_x.wrapping_add(x.wrapping_mul(PIXELS)).to_le_bytes());
        let row_at = start.checked_add(texture.row).ok_or("texture row offset overflow")?;
        let old_y = u32_at(&tables.textures, row_at).ok_or("texture row out of range")?;
        let row_end = row_at.checked_add(4).ok_or("texture row offset overflow")?;
        tables
            .textures
            .get_mut(row_at..row_end)
            .ok_or("texture row out of range")?
            .copy_from_slice(&old_y.wrapping_add(y.wrapping_mul(PIXELS)).to_le_bytes());
    }
    Ok(())
}

/// Level-stepped 2D bin merger so callers can reuse one persistent thread pool across levels and bins.
pub struct BinMerger<'a> {
    first: &'a Source,
    width: u32,
    height: u32,
    level_count: usize,
    levels: Vec<Vec<u32>>,
    flat: Vec<u8>,
    packed: Vec<u32>,
    page_files: Vec<u8>,
    codecs: Vec<Codec>,
    textures: Vec<u8>,
    generated_page_index: u16,
    generated_page_name: String,
    gtp: GtpWriter,
    page_names: Vec<Option<String>>,
    methods: HashMap<u32, ChunkCompression>,
    layer_data_types: [u32; LAYERS as usize],
    cached_uniform_param: [Option<u32>; LAYERS as usize],
    cached_lz4_param: [Option<u32>; LAYERS as usize],
    max_threads: usize,
    prev_gen_idx: Vec<u32>,
    prev_tiles: Vec<PrevTile>,
    raw_chunks: RawChunkStore,
    page_cache: GtpPageCache,
    generated_tiles: usize,
}

impl<'a> BinMerger<'a> {
    /// Initializes a 2D bin merger from the placed sources.
    ///
    /// # Errors
    ///
    /// Returns an error if dimensions, placements, layer layouts, or tile counts are invalid.
    #[allow(
        clippy::too_many_arguments,
        reason = "2D bin initialization takes placement geometry and thread cap"
    )]
    pub fn new(
        sources: &'a [Source],
        placement: &[(usize, u32, u32)],
        width: u32,
        height: u32,
        merge_id: u64,
        max_threads: usize,
    ) -> Result<Self, String> {
        if placement.is_empty()
            || width < height
            || height == 0
            || width.checked_rem(height) != Some(0)
            || width > MAX_WIDTH
            || !height.is_power_of_two()
            || !width.is_power_of_two()
        {
            return Err("invalid merged dimensions".to_string());
        }
        let first_index = placement
            .first()
            .map(|entry| entry.0)
            .ok_or_else(|| "empty placement".to_string())?;
        let first = sources.get(first_index).ok_or("bad source index")?;
        let level_count = usize::try_from(height.trailing_zeros())
            .ok()
            .and_then(|n| n.checked_add(1))
            .ok_or("bad level count")?;
        if level_count > MAX_LEVELS as usize {
            return Err("too many levels".to_string());
        }
        let mut levels: Vec<Vec<u32>> = Vec::with_capacity(level_count);
        for level in 0..level_count {
            let shift = u32::try_from(level).map_err(|_| "level overflow")?;
            let cell_count = (width >> shift)
                .checked_mul(height >> shift)
                .and_then(|tiles| tiles.checked_mul(LAYERS))
                .and_then(|cells| usize::try_from(cells).ok())
                .ok_or("grid too large")?;
            levels.push(vec![NO_TILE; cell_count]);
        }
        let (mut flat_cap, mut packed_cap, mut page_cap, mut texture_cap) = (0_usize, 0_usize, 0_usize, 0_usize);
        for &(source_index, _, _) in placement {
            let source = sources.get(source_index).ok_or("bad source index")?;
            flat_cap = flat_cap.saturating_add(source.flat_tiles.len());
            packed_cap = packed_cap.saturating_add(source.packed_tiles.len());
            page_cap = page_cap.saturating_add(source.page_files.len());
            texture_cap = texture_cap.saturating_add(source.textures.iter().map(|t| t.node.len()).sum::<usize>());
        }
        let mip_headroom = 2048_usize;
        let mut tables = MergedTables {
            levels,
            flat: Vec::with_capacity(flat_cap.saturating_add(mip_headroom.saturating_mul(FLAT_TILE))),
            packed: Vec::with_capacity(packed_cap.saturating_add(mip_headroom)),
            page_files: Vec::with_capacity(page_cap.saturating_add(PAGE_FILE)),
            codecs: Vec::new(),
            textures: Vec::with_capacity(texture_cap),
        };
        for &(source_index, x, y) in placement {
            let source = sources.get(source_index).ok_or("bad source index")?;
            append_source_to_tables(&mut tables, &first.layers, width, height, source, x, y)?;
        }

        let num_page_files = tables.page_files.len() / PAGE_FILE;
        let generated_page_index = u16::try_from(num_page_files)
            .ok()
            .filter(|&index| index < u16::MAX)
            .ok_or("too many source page files for a generated page")?;
        let generated_page_name = format!("VTFL2D_{merge_id}_Mips.gtp");
        let gtp = GtpWriter::new(merge_id);
        let page_names = vec![None; num_page_files];
        let methods = resolve_codec_methods(&tables.codecs);
        let mut layer_data_types = [0_u32; LAYERS as usize];
        for (layer, slot) in layer_data_types.iter_mut().enumerate() {
            *slot = u32_at(&first.layers, layer.saturating_mul(8)).ok_or("layer data type out of range")?;
        }
        Ok(Self {
            first,
            width,
            height,
            level_count,
            levels: tables.levels,
            flat: tables.flat,
            packed: tables.packed,
            page_files: tables.page_files,
            codecs: tables.codecs,
            textures: tables.textures,
            generated_page_index,
            generated_page_name,
            gtp,
            page_names,
            methods,
            layer_data_types,
            cached_uniform_param: [None; LAYERS as usize],
            cached_lz4_param: [None; LAYERS as usize],
            max_threads: max_threads.max(1),
            prev_gen_idx: Vec::new(),
            prev_tiles: Vec::new(),
            raw_chunks: RawChunkStore::new(),
            page_cache: GtpPageCache::new(),
            generated_tiles: 0,
        })
    }

    /// Total mip levels in the merged grid (`1..level_count` are generated).
    #[must_use]
    pub fn level_count(&self) -> usize {
        self.level_count
    }

    fn scan_level_work(&self, level: usize, lw: u32, lh: u32, prev_w: u32, prev_h: u32) -> Result<LevelWork, String> {
        let prev_level = level.checked_sub(1).ok_or("invalid mip level")?;
        let curr_grid = self.levels.get(level).ok_or("level out of range")?;
        let prev_grid = self.levels.get(prev_level).ok_or("previous level out of range")?;
        let has_prev_gen = !self.prev_gen_idx.is_empty();
        let mut new_tiles: Vec<(u32, u32, u32)> = Vec::new();
        let mut needed_seen: HashSet<usize> = HashSet::new();
        let mut needed_requests: Vec<(usize, u16, u16, u16)> = Vec::new();

        for y in 0..lh {
            for x in 0..lw {
                for layer in 0..LAYERS {
                    let index = tile_cell(layer, x, y, lw).ok_or("grid cell overflow")?;
                    if curr_grid.get(index).copied().unwrap_or(NO_TILE) != NO_TILE {
                        continue;
                    }
                    let mut has_data = false;
                    for dy in 0..2_u32 {
                        for dx in 0..2_u32 {
                            let px = x.saturating_mul(2).saturating_add(dx);
                            let py = y.saturating_mul(2).saturating_add(dy);
                            if px >= prev_w || py >= prev_h {
                                continue;
                            }
                            let pcell = tile_cell(layer, px, py, prev_w).ok_or("previous cell overflow")?;
                            if has_prev_gen && self.prev_gen_idx.get(pcell).copied().unwrap_or(NO_TILE) != NO_TILE {
                                has_data = true;
                            } else {
                                let prev_index = prev_grid.get(pcell).copied().unwrap_or(NO_TILE);
                                if prev_index != NO_TILE && (prev_index & OTHER_LEVEL) == 0 {
                                    has_data = true;
                                    let fi = prev_index as usize;
                                    if needed_seen.insert(fi) {
                                        needed_requests.push(validate_flat_request(
                                            fi,
                                            &self.flat,
                                            &self.packed,
                                            &self.page_files,
                                        )?);
                                    }
                                }
                            }
                        }
                    }
                    if has_data {
                        new_tiles.push((layer, x, y));
                    }
                }
            }
        }
        for &(layer, x, y) in &new_tiles {
            for dy in -1_i32..=1 {
                let Some(ny) = y.checked_add_signed(dy).filter(|&ny| ny < lh) else {
                    continue;
                };
                for dx in -1_i32..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let Some(nx) = x.checked_add_signed(dx).filter(|&nx| nx < lw) else {
                        continue;
                    };
                    let idx = tile_cell(layer, nx, ny, lw).ok_or("neighbor cell overflow")?;
                    let flat_idx = curr_grid.get(idx).copied().unwrap_or(NO_TILE);
                    if flat_idx != NO_TILE && (flat_idx & OTHER_LEVEL) == 0 {
                        let fi = flat_idx as usize;
                        if needed_seen.insert(fi) {
                            needed_requests.push(validate_flat_request(
                                fi,
                                &self.flat,
                                &self.packed,
                                &self.page_files,
                            )?);
                        }
                    }
                }
            }
        }
        Ok((new_tiles, needed_requests))
    }

    /// Scans `level` and reads needed source chunks with coalesced range reads.
    ///
    /// # Errors
    ///
    /// Returns an error if `level` is out of range, a tile index is invalid, or a page read fails.
    pub fn prepare_level(&mut self, level: usize, read_into: ReadIntoFn<'_>) -> Result<Option<LevelPass1>, String> {
        if level == 0 || level >= self.level_count {
            return Err("mip level out of range".to_string());
        }
        let prev_level = level.checked_sub(1).ok_or("invalid mip level")?;
        let lw = self.width >> level;
        let lh = self.height >> level;
        let prev_w = self.width >> prev_level;
        let prev_h = self.height >> prev_level;

        let (new_tiles, mut needed_requests) = self.scan_level_work(level, lw, lh, prev_w, prev_h)?;
        if new_tiles.is_empty() {
            self.prev_gen_idx.clear();
            self.prev_tiles.clear();
            return Ok(None);
        }

        self.raw_chunks.clear();
        if !needed_requests.is_empty() {
            self.page_cache.read_batch(
                &mut needed_requests,
                &self.page_files,
                &mut self.page_names,
                read_into,
                &mut self.raw_chunks,
            )?;
        }

        let n = new_tiles.len();
        let thread_count = if n < 12 { 1 } else { self.max_threads.min(n.div_ceil(5)) };
        let mut work_order: Vec<usize> = Vec::with_capacity(n);
        if thread_count == 1 {
            work_order.extend(0..n);
        } else {
            for r in 0..thread_count {
                let mut i = r;
                while i < n {
                    work_order.push(i);
                    i = i.saturating_add(thread_count);
                }
            }
        }
        let curr_len = self.levels.get(level).ok_or("level out of range")?.len();
        let mut curr_gen_idx = vec![NO_TILE; curr_len];
        for (slot, &orig_i) in work_order.iter().enumerate() {
            let &(layer, x, y) = new_tiles.get(orig_i).ok_or("tile index out of range")?;
            let cell = tile_cell(layer, x, y, lw).ok_or("grid cell overflow")?;
            let slot_u32 = u32::try_from(slot).map_err(|_| "generated tile slot overflow")?;
            if let Some(entry) = curr_gen_idx.get_mut(cell) {
                *entry = slot_u32;
            }
        }
        let prev_grid = self
            .levels
            .get_mut(prev_level)
            .map(std::mem::take)
            .ok_or("previous level out of range")?;

        Ok(Some(LevelPass1 {
            lw,
            lh,
            prev_w,
            prev_h,
            prev_grid,
            prev_gen_idx: std::mem::take(&mut self.prev_gen_idx),
            prev_tiles: std::mem::take(&mut self.prev_tiles),
            raw_chunks: std::mem::replace(&mut self.raw_chunks, RawChunkStore::new()),
            methods: std::mem::take(&mut self.methods),
            new_tiles,
            work_order,
            curr_gen_idx,
            thread_count,
        }))
    }

    /// Transitions from Pass 1 to Pass 2, releasing `prev_tiles` before encoding.
    pub fn start_pass2(&mut self, level: usize, pass1: LevelPass1, curr_tiles: Vec<Vec<u8>>) -> LevelPass2 {
        if let Some(prev_slot) = level.checked_sub(1).and_then(|prev| self.levels.get_mut(prev)) {
            *prev_slot = pass1.prev_grid;
        }
        drop(pass1.prev_tiles);
        drop(pass1.prev_gen_idx);
        let curr_grid = self.levels.get_mut(level).map_or_else(Vec::new, std::mem::take);
        LevelPass2 {
            lw: pass1.lw,
            lh: pass1.lh,
            curr_grid,
            curr_gen_idx: pass1.curr_gen_idx,
            curr_tiles,
            raw_chunks: pass1.raw_chunks,
            methods: pass1.methods,
            new_tiles: pass1.new_tiles,
            work_order: pass1.work_order,
            need_prev: level.saturating_add(1) < self.level_count,
        }
    }

    /// Commits Pass 2 encoded batches in deterministic order into the generated GTP and grid.
    ///
    /// # Errors
    ///
    /// Returns an error if any tile is missing, codec/tile indices overflow, or the GTP writer fails.
    pub fn commit_level(
        &mut self,
        level: usize,
        pass2: LevelPass2,
        batches: Vec<Vec<EncodedTile>>,
    ) -> Result<(), String> {
        let level_slot = self.levels.get_mut(level).ok_or("level out of range")?;
        *level_slot = pass2.curr_grid;
        let curr_len = level_slot.len();
        self.raw_chunks = pass2.raw_chunks;
        self.methods = pass2.methods;
        // Release full 128x128 tiles immediately; retain only compact 64x64 half-tiles for level + 1.
        drop(pass2.curr_tiles);
        let n = pass2.new_tiles.len();
        let mut encoded_by_orig: Vec<Option<(u32, Vec<u8>)>> = vec![None; n];
        let mut next_prev_tiles: Vec<PrevTile> = if pass2.need_prev {
            (0..n).map(|_| PrevTile::None).collect()
        } else {
            Vec::new()
        };
        let mut next_prev_gen_idx: Vec<u32> = if pass2.need_prev {
            vec![NO_TILE; curr_len]
        } else {
            Vec::new()
        };
        for batch in batches {
            for item in batch {
                let slot = encoded_by_orig
                    .get_mut(item.orig_i)
                    .ok_or("encoded tile index out of range")?;
                *slot = Some((item.codec, item.data));
                if pass2.need_prev
                    && let Some(prev_slot) = next_prev_tiles.get_mut(item.orig_i)
                {
                    *prev_slot = item.prev;
                }
            }
        }
        let lw = pass2.lw;
        let level_u32 = u32::try_from(level).map_err(|_| "level overflow")?;
        for (orig_i, ((layer, x, y), item)) in pass2.new_tiles.into_iter().zip(encoded_by_orig).enumerate() {
            let (codec, data) = item.ok_or("missing encoded tile")?;
            let li = layer as usize;
            let data_type = *self.layer_data_types.get(li).ok_or("layer out of range")?;
            let parameter = if codec == 0 {
                if let Some(id) = self.cached_uniform_param.get(li).copied().flatten() {
                    id
                } else {
                    let id = ensure_uniform_codec(&mut self.codecs, data_type)?;
                    if let Some(cache) = self.cached_uniform_param.get_mut(li) {
                        *cache = Some(id);
                    }
                    id
                }
            } else if let Some(id) = self.cached_lz4_param.get(li).copied().flatten() {
                id
            } else {
                let id = ensure_lz4_bc_codec(&mut self.codecs, data_type)?;
                if let Some(cache) = self.cached_lz4_param.get_mut(li) {
                    *cache = Some(id);
                }
                id
            };
            let (page, chunk) = self.gtp.add(codec, parameter, &data)?;
            let packed_index = u32::try_from(self.packed.len()).map_err(|_| "too many packed tiles")?;
            self.packed.push(layer | (level_u32 << 4) | (y << 8) | (x << 20));
            let flat_index = u32::try_from(self.flat.len() / FLAT_TILE).map_err(|_| "too many flat tiles")?;
            if flat_index >= OTHER_LEVEL {
                return Err("flat tile index exceeds 31 bits".to_string());
            }
            self.flat.extend_from_slice(&self.generated_page_index.to_le_bytes());
            self.flat.extend_from_slice(&page.to_le_bytes());
            self.flat.extend_from_slice(&chunk.to_le_bytes());
            self.flat.extend_from_slice(&1_u16.to_le_bytes());
            self.flat.extend_from_slice(&packed_index.to_le_bytes());
            let tile_index = tile_cell(layer, x, y, lw).ok_or("tile cell overflow")?;
            let grid_slot = self
                .levels
                .get_mut(level)
                .and_then(|grid| grid.get_mut(tile_index))
                .ok_or("tile cell out of range")?;
            *grid_slot = flat_index;
            if pass2.need_prev
                && let Some(prev_idx_slot) = next_prev_gen_idx.get_mut(tile_index)
            {
                *prev_idx_slot = u32::try_from(orig_i).map_err(|_| "generated tile index overflow")?;
            }
            self.generated_tiles = self.generated_tiles.saturating_add(1);
        }
        self.prev_gen_idx = next_prev_gen_idx;
        self.prev_tiles = next_prev_tiles;
        Ok(())
    }

    /// Serializes the merged GTS and generated mip page file.
    ///
    /// # Errors
    ///
    /// Returns an error if GTS or GTP serialization fails.
    pub fn finish(self) -> Result<Output, String> {
        let merged = self.finish_raw()?;
        Ok(Output {
            gts: merged.gts,
            generated_page: merged.generated_page_name.map(|name| (name, merged.generated_pages)),
            generated_tiles: merged.generated_tiles,
        })
    }

    fn finish_raw(mut self) -> Result<Merged2D, String> {
        drop(self.prev_gen_idx);
        drop(self.prev_tiles);
        drop(self.raw_chunks);
        drop(self.page_cache);

        let generated_page_name = if self.gtp.pages.is_empty() {
            None
        } else {
            let bytes = self.gtp.write()?;
            let page_count = u32::try_from(self.gtp.pages.len()).map_err(|_| "too many generated pages")?;
            let entry = page_entry(&self.generated_page_name, page_count, self.gtp.guid)?;
            self.page_files.extend_from_slice(&entry);
            Some((self.generated_page_name, bytes))
        };
        drop(self.gtp);
        let (generated_page_name, generated_pages) = match generated_page_name {
            Some((name, bytes)) => (Some(name), bytes),
            None => (None, Vec::new()),
        };
        let txts = parent(*b"TXTS", &self.textures).map_err(str::to_owned)?;
        let atlas = parent(*b"ATLS", &txts).map_err(str::to_owned)?;
        drop(self.textures);
        let meta = parent(*b"META", &[atlas, self.first.about.clone()].concat()).map_err(str::to_owned)?;
        let gts = write_merged(
            &self.first.layers,
            self.width,
            self.height,
            &self.levels,
            &self.codecs,
            &self.page_files,
            &meta,
            &self.packed,
            &self.flat,
            &self.first.guid,
        )?;
        Ok(Merged2D {
            gts,
            generated_tiles: self.generated_tiles,
            generated_pages,
            generated_page_name,
        })
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "decode/write helpers take one argument per format field"
)]
fn write_merged(
    layers: &[u8],
    width: u32,
    height: u32,
    levels: &[Vec<u32>],
    codecs: &[Codec],
    page_files: &[u8],
    meta: &[u8],
    packed: &[u32],
    flat: &[u8],
    guid: &[u8],
) -> Result<Vec<u8>, String> {
    let level_bytes: usize = levels
        .iter()
        .fold(0_usize, |acc, t| acc.saturating_add(t.len().saturating_mul(4)));
    let codec_settings_bytes: usize = codecs
        .iter()
        .fold(0_usize, |acc, c| acc.saturating_add(c.settings.len()));
    let total_size = HEADER
        .saturating_add(layers.len())
        .saturating_add(level_bytes)
        .saturating_add(levels.len().saturating_mul(16))
        .saturating_add(codec_settings_bytes)
        .saturating_add(codecs.len().saturating_mul(CODEC))
        .saturating_add(page_files.len())
        .saturating_add(meta.len())
        .saturating_add(12)
        .saturating_add(packed.len().saturating_mul(4))
        .saturating_add(flat.len());
    let mut file = Vec::with_capacity(total_size);
    file.resize(HEADER, 0);
    let mut out = Writer { file };
    let tile = [TILE.to_le_bytes(), TILE.to_le_bytes(), BORDER.to_le_bytes()].concat();
    let magic = [MAGIC.to_le_bytes(), VERSION.to_le_bytes()].concat();
    let page_size = PAGE_SIZE.to_le_bytes();
    out.set(0, &magic).map_err(str::to_owned)?;
    out.set(at::GUID, guid).map_err(str::to_owned)?;
    out.set(at::TILE_SIZE, &tile).map_err(str::to_owned)?;
    out.set(at::PAGE_SIZE, &page_size).map_err(str::to_owned)?;
    out.list(at::LAYERS, 8, layers).map_err(str::to_owned)?;
    let mut level_table = Vec::with_capacity(levels.len().saturating_mul(16));
    for (level, tiles) in levels.iter().enumerate() {
        let shift = u32::try_from(level).map_err(|_| "level overflow")?;
        let offset = out.file.len() as u64;
        extend_u32_le(&mut out.file, tiles);
        level_table.extend_from_slice(&(width >> shift).to_le_bytes());
        level_table.extend_from_slice(&(height >> shift).to_le_bytes());
        level_table.extend_from_slice(&offset.to_le_bytes());
    }
    out.list(at::LEVELS, 16, &level_table).map_err(str::to_owned)?;
    let mut codec_table = Vec::with_capacity(codecs.len().saturating_mul(CODEC));
    for codec in codecs {
        let offset = out.file.len() as u64;
        out.file.extend_from_slice(&codec.settings);
        let settings_len = count(codec.settings.len()).map_err(str::to_owned)?;
        codec_table.extend_from_slice(&codec.id.to_le_bytes());
        codec_table.extend_from_slice(&codec.kind.to_le_bytes());
        codec_table.extend_from_slice(&settings_len.to_le_bytes());
        codec_table.extend_from_slice(&offset.to_le_bytes());
    }
    out.list(at::CODECS, CODEC, &codec_table).map_err(str::to_owned)?;
    out.list(at::PAGE_FILES, PAGE_FILE, page_files).map_err(str::to_owned)?;
    out.list(at::META, 1, meta).map_err(str::to_owned)?;
    let thumbnails = out.append([0; 12]);
    out.set(at::THUMBNAILS, &thumbnails.to_le_bytes())
        .map_err(str::to_owned)?;
    let packed_entries = count(packed.len()).map_err(str::to_owned)?;
    let packed_offset = out.file.len() as u64;
    extend_u32_le(&mut out.file, packed);
    out.set(at::PACKED_TILES, &packed_entries.to_le_bytes())
        .map_err(str::to_owned)?;
    out.set(at::PACKED_TILES.saturating_add(4), &packed_offset.to_le_bytes())
        .map_err(str::to_owned)?;
    out.list(at::FLAT_TILES, FLAT_TILE, flat).map_err(str::to_owned)?;
    Ok(out.file)
}
