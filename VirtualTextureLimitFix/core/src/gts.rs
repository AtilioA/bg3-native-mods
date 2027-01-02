//! Merges virtual texture files (`.gts`) into larger ones. The pixels stay in the `.gtp` files of the mods.
//!
//! The game expects as many levels as the smaller side of a file allows. So files of the same height go side by side:
//! the merged file is wider, has the same number of levels, and needs no new pixels.

use std::collections::HashSet;

const MAGIC: u32 = 0x4750_5247;
const VERSION: u32 = 5;
const HEADER: usize = 0xc0;
const LAYERS: u32 = 3;
/// Bytes for the layers of one tile in a level.
const CELL: usize = 12;
/// Width and height of a tile, its border, and the pixels between the borders.
const TILE: u32 = 0x90;
const BORDER: u32 = 8;
const PIXELS: u32 = TILE - 2 * BORDER;
const PAGE_SIZE: u32 = 1024 * 1024;
/// The shaders have 11 bits for the column of a tile.
const MAX_WIDTH: u32 = 0x800;
const MAX_LEVELS: u32 = 11;
/// No part of a real file comes near this. It keeps a damaged file from using all memory.
const MAX_PART: usize = 256 * 1024 * 1024;

const NO_TILE: u32 = u32::MAX;
/// Marks an index that stands for the tile of another level.
const OTHER_LEVEL: u32 = 0x8000_0000;

const PAGE_FILE: usize = 536;
const PAGE_FILE_NAME: usize = 256;
const FLAT_TILE: usize = 12;
const CODEC: usize = 20;

/// Offsets in the header.
mod at {
    pub(super) const GUID: usize = 12;
    pub(super) const LAYERS: usize = 28;
    pub(super) const LEVELS: usize = 40;
    pub(super) const TILE_SIZE: usize = 52;
    pub(super) const FLAT_TILES: usize = 68;
    pub(super) const PACKED_TILES: usize = 88;
    pub(super) const PAGE_SIZE: usize = 128;
    pub(super) const PAGE_FILES: usize = 132;
    pub(super) const META: usize = 144;
    pub(super) const CODECS: usize = 156;
    pub(super) const THUMBNAILS: usize = 168;
}

type Result<T> = core::result::Result<T, &'static str>;
const DAMAGED: &str = "the file is damaged";

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn words(bytes: &[u8]) -> Vec<u32> {
    let (words, _) = bytes.as_chunks();
    words.iter().map(|word| u32::from_le_bytes(*word)).collect()
}

fn index(value: u32) -> usize {
    value as usize
}

fn count(length: usize) -> Result<u32> {
    u32::try_from(length).map_err(|_| "too much data")
}

fn add(a: u32, b: u32) -> Result<u32> {
    a.checked_add(b).ok_or(DAMAGED)
}

/// The game reads the bytes of a PAK as they are. So a compressed file starts as Zlib, Zstandard or LZ4 data does.
/// LZ4 keeps the first bytes, after one that counts them.
fn compressed(header: &[u8]) -> bool {
    header.starts_with(&[0x78])
        || header.starts_with(&[0x28, 0xb5, 0x2f, 0xfd])
        || header
            .get(1..)
            .is_some_and(|rest| rest.starts_with(&MAGIC.to_le_bytes()))
}

/// A node of the file's description: a tag, a type and a value.
struct Node<'a> {
    tag: [u8; 4],
    /// The node with its header.
    whole: &'a [u8],
    value: &'a [u8],
}

/// Splits a list of nodes. Each starts at a multiple of 4.
fn nodes(mut list: &[u8]) -> Result<Vec<Node<'_>>> {
    let mut found = Vec::new();
    while let Some(&[a, b, c, d, _, extended, low, high]) = list.first_chunk() {
        let mut length = usize::from(u16::from_le_bytes([low, high]));
        let mut start = 8_usize;
        if extended == 1 {
            let more = u32_at(list, 8).and_then(|more| more.checked_mul(0x1_0000));
            length |= index(more.ok_or(DAMAGED)?);
            start = 12;
        }
        let end = start.checked_add(length).ok_or(DAMAGED)?;
        found.push(Node {
            tag: [a, b, c, d],
            whole: list.get(..end).ok_or(DAMAGED)?,
            value: list.get(start..end).ok_or(DAMAGED)?,
        });
        list = list.get(end.next_multiple_of(4)..).unwrap_or_default();
    }
    Ok(found)
}

fn child(list: &[u8], tag: [u8; 4]) -> Result<&[u8]> {
    let node = nodes(list)?.into_iter().find(|node| node.tag == tag);
    Ok(node.ok_or(DAMAGED)?.value)
}

fn pad(out: &mut Vec<u8>) {
    out.resize(out.len().next_multiple_of(4), 0);
}

/// Appends a node that contains the nodes in `value`.
fn parent(tag: [u8; 4], value: &[u8]) -> Result<Vec<u8>> {
    let [a, b, c, d] = count(value.len())?.to_le_bytes();
    Ok([&tag[..], &[1, 1, a, b, c, d, 0, 0], value].concat())
}

struct Texture {
    name: String,
    node: Vec<u8>,
    /// Where `node` has the column of the texture's first pixel.
    column: usize,
    /// Where `node` has the row of the texture's first pixel.
    #[allow(dead_code, reason = "kept to mirror the texture XXXX/YYYY layout when copying nodes")]
    row: usize,
}

impl Texture {
    /// Reads a texture of a file with `width` x `height` pixels.
    fn read(node: &Node<'_>, width: u32, height: u32) -> Result<Self> {
        if node.tag != *b"TXTR" {
            return Err("it has something other than plain textures");
        }
        let mut copy = node.whole.to_vec();
        let place = |part: &[u8]| (part.as_ptr() as usize).wrapping_sub(node.whole.as_ptr() as usize);
        let (mut name, mut column, mut row) = (None, None, None);
        for part in nodes(node.value)? {
            match &part.tag {
                b"NAME" => {
                    let (units, _) = part.value.as_chunks();
                    let units = units.iter().map(|unit| u16::from_le_bytes(*unit));
                    let units: Vec<_> = units.take_while(|unit| *unit != 0).collect();
                    name = Some(String::from_utf16_lossy(&units));
                }
                b"XXXX" if part.value.len() == 4 => column = Some(place(part.value)),
                b"YYYY" if part.value.len() == 4 => row = Some(place(part.value)),
                // The merged file has no thumbnails.
                b"THMB" => {
                    let at = place(part.value);
                    let end = at.checked_add(part.value.len()).ok_or(DAMAGED)?;
                    copy.get_mut(at..end).ok_or(DAMAGED)?.fill(0);
                }
                _ => {}
            }
        }
        // Outside the file, it would show the textures of another mod after the merge.
        for (start, size, limit) in [(*b"XXXX", *b"WDTH", width), (*b"YYYY", *b"HGHT", height)] {
            let field = |tag| u32_at(child(node.value, tag)?, 0).ok_or(DAMAGED);
            if add(field(start)?, field(size)?)? > limit {
                return Err(DAMAGED);
            }
        }
        pad(&mut copy);
        Ok(Self {
            name: name.ok_or(DAMAGED)?,
            node: copy,
            column: column.ok_or(DAMAGED)?,
            row: row.ok_or(DAMAGED)?,
        })
    }
}

#[derive(PartialEq, Eq)]
struct Codec {
    id: u32,
    kind: u32,
    settings: Vec<u8>,
}

/// The contents of a file, checked so that it can be merged.
pub struct Source {
    guid: Vec<u8>,
    layers: Vec<u8>,
    width: u32,
    height: u32,
    /// The tiles of each level: three layers for each tile, row by row.
    levels: Vec<Vec<u32>>,
    flat_tiles: Vec<u8>,
    packed_tiles: Vec<u32>,
    /// With names relative to the folder of the merged file.
    page_files: Vec<u8>,
    codecs: Vec<Codec>,
    textures: Vec<Texture>,
    /// The parts of the description that do not belong to one texture.
    about: Vec<u8>,
}

impl Source {
    /// The names of the textures, in the order of the file.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.textures.iter().map(|texture| texture.name.as_str())
    }

    /// Reads a file with `read(offset, size)`. `folder` leads from the merged file to this one and ends with a slash.
    /// # Errors
    /// If the file is damaged or has a format that this module does not know.
    pub fn read(folder: &str, mut read: impl FnMut(u64, usize) -> Option<Vec<u8>>) -> Result<Self> {
        let header = read(0, HEADER).ok_or("cannot read it")?;
        let field = |at| u32_at(&header, at).ok_or(DAMAGED);
        if compressed(&header) {
            return Err("it is compressed in its PAK, ask the author to pack it without compression");
        }
        if field(0)? != MAGIC || field(4)? != VERSION {
            return Err("unknown format");
        }
        let tile = [0, 4, 8].map(|offset| u32_at(&header, at::TILE_SIZE.wrapping_add(offset)));
        if tile != [Some(TILE), Some(TILE), Some(BORDER)]
            || field(at::PAGE_SIZE)? != PAGE_SIZE
            || field(at::LAYERS)? != LAYERS
            || !(1..=MAX_LEVELS).contains(&field(at::LEVELS)?)
        {
            return Err("unusual tile format");
        }
        let mut part = |source: &[u8], offset_at: usize, size: Option<usize>| {
            let offset = source.get(offset_at..).and_then(|rest| rest.first_chunk());
            let size = size.filter(|size| *size <= MAX_PART).ok_or(DAMAGED)?;
            read(u64::from_le_bytes(*offset.ok_or(DAMAGED)?), size).ok_or(DAMAGED)
        };
        // Each part has its number of entries, followed by its offset.
        let mut list = |at: usize, size: usize| {
            let entries = u32_at(&header, at).ok_or(DAMAGED)?;
            part(&header, at.wrapping_add(4), index(entries).checked_mul(size))
        };
        let layers = list(at::LAYERS, 8)?;
        let sizes = list(at::LEVELS, 16)?;
        let flat_tiles = list(at::FLAT_TILES, FLAT_TILE)?;
        let packed_tiles = words(&list(at::PACKED_TILES, 4)?);
        let page_files = list(at::PAGE_FILES, PAGE_FILE)?;
        let meta = list(at::META, 1)?;
        let codecs = list(at::CODECS, CODEC)?;

        let height = 1_u32.checked_shl(field(at::LEVELS)?.wrapping_sub(1)).ok_or(DAMAGED)?;
        let width = u32_at(&sizes, 0).ok_or(DAMAGED)?;
        if width > MAX_WIDTH || width < height || !width.is_multiple_of(height) {
            return Err("unusual size");
        }
        let mut levels = Vec::new();
        for (level, size) in (0_u32..).zip(sizes.as_chunks::<16>().0) {
            let (columns, rows) = (width >> level, height >> level);
            if u32_at(size, 0) != Some(columns) || u32_at(size, 4) != Some(rows) {
                return Err("unusual size");
            }
            let tiles = index(columns).checked_mul(index(rows));
            levels.push(words(&part(size, 8, tiles.and_then(|tiles| tiles.checked_mul(CELL)))?));
        }
        let codecs = codecs.as_chunks::<CODEC>().0.iter().map(|codec| {
            let field = |at| u32_at(codec, at).ok_or(DAMAGED);
            Ok(Codec {
                id: field(0)?,
                kind: field(4)?,
                settings: part(codec, 12, Some(index(field(8)?)))?,
            })
        });
        let codecs = codecs.collect::<Result<_>>()?;
        let meta = child(&meta, *b"META")?;
        let atlas = child(meta, *b"ATLS")?;
        let mut about = Vec::new();
        for node in nodes(meta)?.iter().filter(|node| node.tag != *b"ATLS") {
            about.extend(node.whole);
            pad(&mut about);
        }
        let source = Self {
            guid: header.get(at::GUID..at::LAYERS).ok_or(DAMAGED)?.to_vec(),
            layers,
            width,
            height,
            levels,
            page_files: rename(folder, page_files)?,
            flat_tiles,
            packed_tiles,
            codecs,
            textures: nodes(child(atlas, *b"TXTS")?)?
                .iter()
                .map(|node| Texture::read(node, width.wrapping_mul(PIXELS), height.wrapping_mul(PIXELS)))
                .collect::<Result<_>>()?,
            about,
        };
        source.check()?;
        Ok(source)
    }

    /// Rejects numbers that point outside the file. In a merged file, they would hit the tiles of another mod.
    fn check(&self) -> Result<()> {
        let flat = count(self.flat_tiles.len() / FLAT_TILE)?;
        let packed = count(self.packed_tiles.len())?;
        let pages = count(self.page_files.len() / PAGE_FILE)?;
        let tiles_exist = self
            .levels
            .iter()
            .flatten()
            .all(|tile| *tile == NO_TILE || tile & !OTHER_LEVEL < flat);
        let flat_exist = self.flat_tiles.as_chunks::<FLAT_TILE>().0.iter().all(|tile| {
            let &[low, high, ..] = tile;
            u32::from(u16::from_le_bytes([low, high])) < pages && u32_at(tile, 8).is_some_and(|tile| tile < packed)
        });
        let packed_exist = self.packed_tiles.iter().all(|tile| {
            let level = tile >> 4 & 0xf;
            tile & 0xf < LAYERS
                && index(level) < self.levels.len()
                && tile >> 20 < self.width >> level
                && tile >> 8 & 0xfff < self.height >> level
        });
        (tiles_exist && flat_exist && packed_exist).then_some(()).ok_or(DAMAGED)
    }
}

/// Puts `folder` in front of the names of the page files.
fn rename(folder: &str, mut page_files: Vec<u8>) -> Result<Vec<u8>> {
    let folder: Vec<u16> = folder.encode_utf16().collect();
    for file in page_files.as_chunks_mut::<PAGE_FILE>().0 {
        let field = file.get_mut(..PAGE_FILE_NAME * 2).ok_or(DAMAGED)?;
        let (units, _) = field.as_chunks_mut::<2>();
        let old = units
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .take_while(|unit| *unit != 0);
        let name: Vec<u16> = folder.iter().copied().chain(old).collect();
        if name.len() >= PAGE_FILE_NAME {
            return Err("its folder name is too long");
        }
        for (unit, new) in units.iter_mut().zip(name.into_iter().chain(core::iter::repeat(0))) {
            *unit = new.to_le_bytes();
        }
    }
    Ok(page_files)
}

/// Files that fit into one merged file.
#[derive(Default)]
struct Group {
    width: u32,
    pages: usize,
    /// In lower case.
    names: HashSet<String>,
    members: Vec<usize>,
}

impl Group {
    fn accepts(&self, source: &Source, sources: &[Source]) -> bool {
        let Some(first) = self.members.first().and_then(|first| sources.get(*first)) else {
            return true;
        };
        let mut codecs = self
            .members
            .iter()
            .filter_map(|i| sources.get(*i))
            .flat_map(|other| &other.codecs);
        first.height == source.height
            && first.layers == source.layers
            && self.width.saturating_add(source.width) <= MAX_WIDTH
            && self.pages.saturating_add(source.page_files.len()) <= usize::from(u16::MAX) * PAGE_FILE
            // The game finds a texture by its name in the file.
            && !source.names().any(|name| self.names.contains(&name.to_lowercase()))
            // The page files name their codec by its number.
            && codecs.all(|a| source.codecs.iter().all(|b| a.id != b.id || a == b))
    }

    fn insert(&mut self, position: usize, source: &Source) {
        self.width = self.width.saturating_add(source.width);
        self.pages = self.pages.saturating_add(source.page_files.len());
        self.names.extend(source.names().map(str::to_lowercase));
        self.members.push(position);
    }
}

/// Divides `sources` into as few merged files as possible. Returns their positions in `sources`.
#[must_use]
pub fn groups(sources: &[Source]) -> Vec<Vec<usize>> {
    let mut groups: Vec<Group> = Vec::new();
    for (position, source) in sources.iter().enumerate() {
        if let Some(group) = groups.iter_mut().find(|group| group.accepts(source, sources)) {
            group.insert(position, source);
        } else {
            let mut group = Group::default();
            group.insert(position, source);
            groups.push(group);
        }
    }
    groups.into_iter().map(|group| group.members).collect()
}

/// Copies the tiles of one level to `column`. `offset` is the number of flat tiles before those of this file.
fn copy_level(from: &[u32], columns: u32, to: &mut [u32], total: u32, column: u32, offset: u32) -> Result<()> {
    let row = |columns: u32| index(columns).wrapping_mul(index(LAYERS));
    let start = row(column);
    let end = start.wrapping_add(row(columns));
    for (from, to) in from.chunks_exact(row(columns)).zip(to.chunks_exact_mut(row(total))) {
        for (from, to) in from.iter().zip(to.get_mut(start..end).ok_or(DAMAGED)?) {
            *to = if *from == NO_TILE { NO_TILE } else { add(*from, offset)? };
        }
    }
    Ok(())
}

/// The new file, with a list of offsets to fill in.
struct Writer {
    file: Vec<u8>,
}

impl Writer {
    fn set(&mut self, at: usize, bytes: &[u8]) -> Result<()> {
        let end = at.checked_add(bytes.len()).ok_or(DAMAGED)?;
        self.file.get_mut(at..end).ok_or(DAMAGED)?.copy_from_slice(bytes);
        Ok(())
    }

    /// Appends a part and returns its offset.
    fn append(&mut self, bytes: impl IntoIterator<Item = u8>) -> u64 {
        let offset = self.file.len() as u64;
        self.file.extend(bytes);
        offset
    }

    /// Appends a part and writes its number of entries and its offset to the header.
    fn list(&mut self, at: usize, entry: usize, bytes: &[u8]) -> Result<()> {
        let entries = count(bytes.len().checked_div(entry).ok_or(DAMAGED)?)?;
        let offset = self.append(bytes.iter().copied());
        self.set(at, &entries.to_le_bytes())?;
        self.set(at.wrapping_add(4), &offset.to_le_bytes())
    }
}

fn bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// Builds the merged file of one group.
///
/// # Errors
/// If the result would be too large, or `sources` is empty.
pub fn merge(sources: &[&Source]) -> Result<Vec<u8>> {
    let first = *sources.first().ok_or("no file")?;
    let mut width = 0_u32;
    for source in sources {
        width = add(width, source.width)?;
    }
    let width = width.next_power_of_two();
    let empty = |level| {
        let tiles = index(width >> level).wrapping_mul(index(first.height >> level));
        vec![NO_TILE; tiles.wrapping_mul(index(LAYERS))]
    };
    let mut levels: Vec<_> = (0..first.levels.len()).map(empty).collect();
    let (mut flat_tiles, mut packed_tiles, mut page_files, mut textures) = (vec![], vec![], vec![], vec![]);
    let mut codecs: Vec<&Codec> = Vec::new();
    let mut column = 0;
    for source in sources {
        let flat = count(flat_tiles.len() / FLAT_TILE)?;
        let packed = count(packed_tiles.len())?;
        let pages = u16::try_from(page_files.len() / PAGE_FILE).map_err(|_| "too much data")?;
        for ((level, from), to) in (0_u32..).zip(&source.levels).zip(&mut levels) {
            copy_level(from, source.width >> level, to, width >> level, column >> level, flat)?;
        }
        for tile in source.flat_tiles.as_chunks::<FLAT_TILE>().0 {
            let &[a, b, ref middle @ .., _, _, _, _] = tile;
            let page = u16::from_le_bytes([a, b]).checked_add(pages).ok_or(DAMAGED)?;
            flat_tiles.extend(page.to_le_bytes());
            flat_tiles.extend(middle);
            flat_tiles.extend(add(u32_at(tile, 8).ok_or(DAMAGED)?, packed)?.to_le_bytes());
        }
        for tile in &source.packed_tiles {
            packed_tiles.push(add(*tile, (column >> (tile >> 4 & 0xf)) << 20)?);
        }
        page_files.extend(&source.page_files);
        for texture in &source.textures {
            let mut node = texture.node.clone();
            let place = node.get_mut(texture.column..).and_then(|rest| rest.first_chunk_mut());
            let place: &mut [u8; 4] = place.ok_or(DAMAGED)?;
            *place = add(u32::from_le_bytes(*place), column.wrapping_mul(PIXELS))?.to_le_bytes();
            textures.extend(node);
        }
        for codec in &source.codecs {
            if !codecs.contains(&codec) {
                codecs.push(codec);
            }
        }
        column = add(column, source.width)?;
    }

    let mut out = Writer { file: vec![0; HEADER] };
    let tile = bytes(&[TILE, TILE, BORDER]);
    for (at, value) in [
        (0, &bytes(&[MAGIC, VERSION])),
        (at::GUID, &first.guid),
        (at::TILE_SIZE, &tile),
        (at::PAGE_SIZE, &PAGE_SIZE.to_le_bytes().to_vec()),
    ] {
        out.set(at, value)?;
    }
    out.list(at::LAYERS, 8, &first.layers)?;
    let mut sizes = Vec::new();
    for (level, tiles) in levels.iter().enumerate() {
        let offset = out.append(bytes(tiles));
        sizes.extend(bytes(&[width >> level, first.height >> level]));
        sizes.extend(offset.to_le_bytes());
    }
    out.list(at::LEVELS, 16, &sizes)?;
    let mut table = Vec::new();
    for codec in codecs {
        let offset = out.append(codec.settings.iter().copied());
        table.extend(bytes(&[codec.id, codec.kind, count(codec.settings.len())?]));
        table.extend(offset.to_le_bytes());
    }
    out.list(at::CODECS, CODEC, &table)?;
    out.list(at::PAGE_FILES, PAGE_FILE, &page_files)?;
    let atlas = parent(*b"ATLS", &parent(*b"TXTS", &textures)?)?;
    let meta = parent(*b"META", &[atlas, first.about.clone()].concat())?;
    out.list(at::META, 1, &meta)?;
    let thumbnails = out.append([0; 12]);
    out.set(at::THUMBNAILS, &thumbnails.to_le_bytes())?;
    out.list(at::PACKED_TILES, 4, &bytes(&packed_tiles))?;
    out.list(at::FLAT_TILES, FLAT_TILE, &flat_tiles)?;
    Ok(out.file)
}

#[cfg(test)]
#[expect(clippy::arithmetic_side_effects, reason = "a wrong number must fail the test")]
mod tests {
    use super::*;

    fn node(tag: [u8; 4], kind: u8, value: &[u8]) -> Vec<u8> {
        let [low, high] = u16::try_from(value.len()).unwrap().to_le_bytes();
        let mut node = [&tag[..], &[kind, 0, low, high], value].concat();
        pad(&mut node);
        node
    }

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
    }

    /// A file of `width` x `height` tiles with one texture. Every tile has its own place in the page file.
    fn sample(name: &str, width: u32, height: u32, codec: u8) -> Vec<u8> {
        let (mut flat, mut packed, mut sizes) = (vec![], vec![], vec![]);
        let mut out = Writer { file: vec![0; HEADER] };
        for level in 0..=height.ilog2() {
            let mut tiles = Vec::new();
            for y in 0..height >> level {
                for x in 0..width >> level {
                    for layer in 0..LAYERS {
                        let tile = u32::try_from(packed.len()).unwrap();
                        // One tile is missing and one stands for another level.
                        tiles.push(match (level, x, layer) {
                            (0, 0, 2) => NO_TILE,
                            (0, 1, _) => tile | OTHER_LEVEL,
                            _ => tile,
                        });
                        packed.push(layer | level << 4 | y << 8 | x << 20);
                        flat.extend([0, 0]);
                        flat.extend(u16::try_from(tile).unwrap().to_le_bytes());
                        flat.extend([7, 0, 1, 0]);
                        flat.extend(tile.to_le_bytes());
                    }
                }
            }
            let offset = out.append(bytes(&tiles));
            sizes.extend(bytes(&[width >> level, height >> level]));
            sizes.extend(offset.to_le_bytes());
        }
        let settings = out.append([codec; 5]);
        let mut page = utf16(&format!("{name}.gtp"));
        page.resize(PAGE_FILE, 9);
        page[name.len() * 2 + 10..PAGE_FILE_NAME * 2].fill(0);
        let texture = [
            node(*b"NAME", 2, &utf16(name)),
            node(*b"WDTH", 3, &(width * PIXELS - 64).to_le_bytes()),
            node(*b"HGHT", 3, &(height * PIXELS).to_le_bytes()),
            node(*b"XXXX", 3, &64_u32.to_le_bytes()),
            node(*b"YYYY", 3, &0_u32.to_le_bytes()),
            node(*b"THMB", 13, &[5; 16]),
        ];
        let textures = parent(*b"TXTS", &parent(*b"TXTR", &texture.concat()).unwrap()).unwrap();
        let atlas = parent(*b"ATLS", &textures).unwrap();
        let meta = parent(*b"META", &[atlas, node(*b"PROJ", 2, &utf16(""))].concat()).unwrap();
        let codecs = [bytes(&[1, 9, 5]), settings.to_le_bytes().to_vec()].concat();
        out.set(0, &bytes(&[MAGIC, VERSION])).unwrap();
        out.set(at::TILE_SIZE, &bytes(&[TILE, TILE, BORDER])).unwrap();
        out.set(at::PAGE_SIZE, &PAGE_SIZE.to_le_bytes()).unwrap();
        out.list(at::LAYERS, 8, &[1; 24]).unwrap();
        out.list(at::LEVELS, 16, &sizes).unwrap();
        out.list(at::FLAT_TILES, FLAT_TILE, &flat).unwrap();
        out.list(at::PACKED_TILES, 4, &bytes(&packed)).unwrap();
        out.list(at::PAGE_FILES, PAGE_FILE, &page).unwrap();
        out.list(at::META, 1, &meta).unwrap();
        out.list(at::CODECS, CODEC, &codecs).unwrap();
        out.file
    }

    fn open(folder: &str, file: &[u8]) -> Result<Source> {
        Source::read(folder, |offset, size| {
            let start = usize::try_from(offset).ok()?;
            Some(file.get(start..start.checked_add(size)?)?.to_vec())
        })
    }

    /// What the game finds for a tile: the place in a page file, and the tile's own layer, level, row and column.
    fn tile(source: &Source, level: u32, x: u32, y: u32, layer: u32) -> Option<(Vec<u8>, Vec<u8>, u32, bool)> {
        let row = index(source.width >> level) * index(y);
        let tile = source.levels[index(level)][(row + index(x)) * index(LAYERS) + index(layer)];
        if tile == NO_TILE {
            return None;
        }
        let flat = &source.flat_tiles.as_chunks::<FLAT_TILE>().0[index(tile & !OTHER_LEVEL)];
        let page = usize::from(u16::from_le_bytes([flat[0], flat[1]]));
        let page = source.page_files.as_chunks::<PAGE_FILE>().0[page].to_vec();
        let packed = source.packed_tiles[index(u32_at(flat, 8).unwrap())];
        Some((page, flat[2..8].to_vec(), packed, tile & OTHER_LEVEL != 0))
    }

    /// Compares every tile, texture and codec of `merged` with the files it came from.
    fn assert_same(sources: &[&Source], merged: &Source) {
        let mut column = 0;
        let mut textures = merged.textures.iter();
        for source in sources {
            assert_eq!(
                (merged.height, merged.levels.len()),
                (source.height, source.levels.len())
            );
            for level in 0..u32::try_from(source.levels.len()).unwrap() {
                for y in 0..source.height >> level {
                    for x in 0..source.width >> level {
                        for layer in 0..LAYERS {
                            let mut expected = tile(source, level, x, y, layer);
                            if let Some((_, _, packed, _)) = &mut expected {
                                *packed += column >> (*packed >> 4 & 0xf) << 20;
                            }
                            let new = tile(merged, level, x + (column >> level), y, layer);
                            assert_eq!(new, expected);
                        }
                    }
                }
            }
            for old in &source.textures {
                let new = textures.next().unwrap();
                let mut node = old.node.clone();
                let x = u32_at(&node, old.column).unwrap() + column * PIXELS;
                node[old.column..old.column + 4].copy_from_slice(&x.to_le_bytes());
                assert!(new.name == old.name && new.node == node);
            }
            assert!(source.codecs.iter().all(|codec| merged.codecs.contains(codec)));
            column += source.width;
        }
        assert!(textures.next().is_none());
    }

    #[test]
    fn merged_files_keep_every_tile_and_texture() {
        let files = [sample("a", 4, 4, 1), sample("b", 8, 4, 1), sample("c", 8, 4, 1)];
        let sources: Vec<_> = files.iter().map(|file| open("Mod/", file).unwrap()).collect();
        assert_eq!(groups(&sources), [[0, 1, 2]]);
        let sources: Vec<_> = sources.iter().collect();
        let merged = open("", &merge(&sources).unwrap()).unwrap();
        assert_same(&sources, &merged);
        assert_eq!(merged.width, 32);
        assert!(merged.page_files.starts_with(&utf16("Mod/a.gtp")));
        assert!(merged.about.starts_with(b"PROJ"));
        // The thumbnails are gone.
        assert!(!merged.textures[0].node.windows(16).any(|part| part == [5; 16]));
        // The files are 20 tiles wide. The rest is empty.
        assert!(tile(&merged, 1, 10, 1, 0).is_none());
    }

    #[test]
    fn hundreds_of_files_share_a_group() {
        let files: Vec<_> = (0..200).map(|i| sample(&format!("{i}"), 1, 1, 1)).collect();
        let sources: Vec<_> = files.iter().map(|file| open("", file).unwrap()).collect();
        assert_eq!(groups(&sources).len(), 1);
    }

    #[test]
    fn files_that_would_disturb_each_other_stay_apart() {
        let files = [
            sample("a", 4, 4, 1),
            sample("A", 4, 4, 1), // the same texture name
            sample("É", 8, 8, 1),
            sample("é", 8, 8, 1),    // the same texture name
            sample("b", 4, 4, 2),    // the same codec number for another codec
            sample("c", 8, 8, 1),    // more levels
            sample("d", 2048, 1, 1), // as wide as the game allows
            sample("e", 1, 1, 1),
            sample("f", 1, 1, 1),
        ];
        let sources: Vec<_> = files.iter().map(|file| open("", file).unwrap()).collect();
        assert_eq!(
            groups(&sources),
            [vec![0], vec![1], vec![2, 5], vec![3], vec![4], vec![6], vec![7, 8]]
        );
    }

    /// Random valid files, checked against the rules of the game. The seed is fixed, so a failure repeats.
    #[test]
    fn random_files_share_a_group_exactly_when_the_game_allows_it() {
        const NAMES: [&str; 12] = ["a", "A", "é", "É", "b", "c", "d", "e", "f", "g", "h", "i"];
        let mut state = 0x9e37_79b9_u32;
        let mut random = |below: u32| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state % below
        };
        let mut full = 0;
        for round in 0..90 {
            // A few wide files fill a group exactly.
            let wide = round % 3 == 0;
            let files: Vec<_> = (0..2 + random(7))
                .map(|_| {
                    let name = NAMES[index(random(12))];
                    let height = if wide { 1 } else { 1 << random(4) };
                    let width = if wide { 512 } else { height } << random(2);
                    let codec = if random(6) == 0 { 2 } else { 1 };
                    (
                        name.to_lowercase(),
                        width,
                        height,
                        codec,
                        sample(name, width, height, codec),
                    )
                })
                .collect();
            let fits = |group: &[usize], new: usize| {
                let (name, width, height, codec, _) = &files[new];
                let others = || group.iter().map(|&i| &files[i]);
                others().all(|other| other.0 != *name && other.2 == *height && other.3 == *codec)
                    && others().map(|other| other.1).sum::<u32>() + width <= 2048
            };
            let sources: Vec<_> = files.iter().map(|file| open("Mod/", &file.4).unwrap()).collect();
            let groups = groups(&sources);

            let mut all = groups.concat();
            all.sort_unstable();
            assert!(all.into_iter().eq(0..files.len()), "round {round}: {groups:?}");
            for (number, group) in groups.iter().enumerate() {
                for (position, &file) in group.iter().enumerate() {
                    assert!(fits(&group[..position], file), "round {round}: {groups:?}");
                    for earlier in &groups[..number] {
                        let before: Vec<_> = earlier.iter().copied().filter(|&other| other < file).collect();
                        assert!(!fits(&before, file), "round {round}: {file} wastes a slot, {groups:?}");
                    }
                }
                let members: Vec<_> = group.iter().map(|&i| &sources[i]).collect();
                let merged = open("", &merge(&members).unwrap()).unwrap();
                assert_same(&members, &merged);
                full += usize::from(group.len() > 1 && members.iter().map(|source| source.width).sum::<u32>() == 2048);
            }
        }
        assert!(full > 10, "only {full} groups were exactly full");
    }

    #[test]
    fn a_file_compressed_in_its_pak_is_named() {
        // The start of a real mod's file, compressed with LZ4.
        let mut file = vec![0x62, 0x47, 0x52, 0x50, 0x47, 5, 0, 1, 0, 0xf2, 6];
        file.resize(HEADER, 0);
        let error = open("", &file).err().unwrap();
        assert!(error.contains("compressed"), "{error}");
    }

    #[test]
    fn damaged_files_are_rejected() {
        let good = sample("a", 4, 4, 1);
        let [sizes, flat, packed] =
            [at::LEVELS, at::FLAT_TILES, at::PACKED_TILES].map(|list| index(u32_at(&good, list + 4).unwrap()));
        let first_tile = index(u32_at(&good, sizes + 8).unwrap());
        let tiles = u32_at(&good, at::FLAT_TILES).unwrap();
        let field = |tag: &[u8]| good.windows(4).position(|part| part == tag).unwrap() + 8;
        assert!(open("", &good).is_ok());
        assert!(open("", &good[..good.len() - 1]).is_err());
        for (at, value) in [
            (0, 0),
            (at::LEVELS, 2),
            (at::LEVELS, 12),
            (at::TILE_SIZE, 128),
            (at::PAGE_SIZE, 1),
            (at::LAYERS, 2),
            (at::FLAT_TILES, u32::MAX),
            (sizes + 16, 3),     // wrong width of a level
            (sizes + 20, 3),     // wrong height of a level
            (first_tile, tiles), // tile that does not exist
            (flat, 1),           // page file that does not exist
            (flat + 8, tiles),   // packed tile that does not exist
            (packed, 3),         // layer that does not exist
            (packed, 3 << 4),    // level that does not exist
            (packed, 4 << 8),    // row that does not exist
            (packed, 4 << 20),   // column that does not exist
            (packed, 1 << 4 | 2 << 8),
            (packed, 1 << 4 | 2 << 20),
            (field(b"XXXX"), 65), // texture that ends outside the file
            (field(b"YYYY"), u32::MAX),
        ] {
            let mut bad = good.clone();
            bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
            assert!(open("", &bad).is_err(), "{at} = {value}");
        }
        for (width, height) in [(4096, 1), (6, 4)] {
            assert!(open("", &sample("a", width, height, 1)).is_err(), "{width} x {height}");
        }
        let long = "long".repeat(60);
        let named = open(&long, &good).unwrap();
        assert!(named.page_files.starts_with(&utf16(&format!("{long}a.gtp"))));
        assert!(open(&"long".repeat(64), &good).is_err());
    }

    /// The DLL's tests need a file too.
    #[test]
    fn small_file_is_current() {
        assert_eq!(sample("a", 1, 1, 1), include_bytes!("../tests/small.gts"));
    }

    /// Merges every `.gts` file in the folder `GTS_FILES` and compares the result with the originals.
    #[test]
    #[ignore = "needs GTS_FILES set to a folder with .gts files"]
    fn merges_real_files() {
        let folder = std::env::var_os("GTS_FILES").expect("set GTS_FILES");
        let mut paths: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        paths.sort();
        let mut sources = Vec::new();
        for path in paths.iter().filter(|path| path.extension().is_some_and(|e| e == "gts")) {
            match open("Mod/", &std::fs::read(path).unwrap()) {
                Ok(source) => sources.push(source),
                Err(error) => println!("not merged, {error}: {}", path.display()),
            }
        }
        let groups = groups(&sources);
        println!("{} files, {} groups", sources.len(), groups.len());
        for (number, group) in groups.iter().enumerate() {
            let members: Vec<_> = group.iter().map(|&i| &sources[i]).collect();
            let file = merge(&members).unwrap();
            let merged = open("", &file).unwrap();
            assert_same(&members, &merged);
            println!(
                "{}: {} files, {} x {}",
                number,
                members.len(),
                merged.width,
                merged.height
            );
            if let Some(out) = std::env::var_os("GTS_OUT") {
                std::fs::write(std::path::Path::new(&out).join(format!("{number}.gts")), file).unwrap();
            }
        }
    }
}

/// SE-style 2D merge: places files in a power-of-two grid and generates missing mip levels.
pub mod se2d {
    #![allow(
        dead_code,
        clippy::all,
        clippy::pedantic,
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects,
        reason = "SE-style 2D merge module keeps its verified format arithmetic in one place"
    )]
    use super::*;
    use std::collections::HashMap;
    use std::rc::Rc;

    type TilePixels = Rc<Vec<u8>>;

    fn node(tag: [u8; 4], kind: u8, value: &[u8]) -> Vec<u8> {
        let low = u16::try_from(value.len()).unwrap().to_le_bytes();
        let [a, b] = low;
        let mut node = [&tag[..], &[kind, 0, a, b], value].concat();
        pad(&mut node);
        node
    }

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
    }

    fn open_bytes(file: &[u8]) -> Result<Source> {
        Source::read("", |offset, size| {
            let start = usize::try_from(offset).ok()?;
            let end = start.checked_add(size)?;
            file.get(start..end).map(<[u8]>::to_vec)
        })
    }

    fn open_dir(dir: &std::path::Path, limit: Option<usize>) -> Vec<Source> {
        let mut paths: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|e| e == "gts"))
            .collect();
        paths.sort();
        if let Some(limit) = limit {
            paths.truncate(limit);
        }
        let mut sources = Vec::new();
        for path in paths {
            match open_bytes(&std::fs::read(&path).unwrap()) {
                Ok(source) => sources.push(source),
                Err(error) => println!("skip {}: {error}", path.display()),
            }
        }
        sources
    }

    const SLOT_W: u32 = 2048;
    const SLOT_H: u32 = 1024;
    const ROW_WORDS: usize = (SLOT_W / 64) as usize;

    fn codecs_compatible(a: &[Codec], b: &[Codec]) -> bool {
        a.iter().all(|x| {
            b.iter()
                .all(|y| x.id != y.id || (x.kind == y.kind && x.settings == y.settings))
        })
    }

    struct Bin2D {
        rows: Vec<[u64; ROW_WORDS]>,
        names: std::collections::HashSet<String>,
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
                names: std::collections::HashSet::new(),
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
                .is_some_and(|pages| pages <= usize::from(u16::MAX))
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
            let end = x + width;
            let mut pos = x;
            while pos < end {
                let word = (pos / 64) as usize;
                let bit = pos % 64;
                let take = (64 - bit).min(end - pos);
                let mask = if take == 64 {
                    u64::MAX
                } else {
                    ((1_u64 << take) - 1) << bit
                };
                if row[word] & mask != 0 {
                    return false;
                }
                pos += take;
            }
            true
        }

        fn row_set(&mut self, y: u32, x: u32, width: u32) {
            let row = &mut self.rows[y as usize];
            let end = x + width;
            let mut pos = x;
            while pos < end {
                let word = (pos / 64) as usize;
                let bit = pos % 64;
                let take = (64 - bit).min(end - pos);
                let mask = if take == 64 {
                    u64::MAX
                } else {
                    ((1_u64 << take) - 1) << bit
                };
                row[word] |= mask;
                pos += take;
            }
        }

        fn find(&self, width: u32, height: u32) -> Option<(u32, u32)> {
            if width > SLOT_W || height > SLOT_H {
                return None;
            }
            let step = height;
            let mut y = 0;
            while y + height <= SLOT_H {
                let mut x = 0;
                while x + width <= SLOT_W {
                    if (y..y + height).all(|row| Self::row_free(&self.rows[row as usize], x, width)) {
                        return Some((x, y));
                    }
                    x += step;
                }
                y += step;
            }
            None
        }

        fn place(&mut self, source_index: usize, source: &Source, x: u32, y: u32) {
            for row in y..y + source.height {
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
            self.pages += source.page_files.len() / PAGE_FILE;
            self.members.push((source_index, x, y));
            self.max_x = self.max_x.max(x + source.width);
            self.max_y = self.max_y.max(y + source.height);
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Order2D {
        AreaDesc,
        HeightDesc,
        WidthDesc,
        Input,
    }

    impl Order2D {
        fn name(self) -> &'static str {
            match self {
                Order2D::AreaDesc => "area-desc",
                Order2D::HeightDesc => "height-desc",
                Order2D::WidthDesc => "width-desc",
                Order2D::Input => "input",
            }
        }
    }

    fn pack_2d(sources: &[Source], order: Order2D, usable: Option<&[bool]>) -> Vec<Bin2D> {
        let mut indices: Vec<usize> = (0..sources.len()).collect();
        match order {
            Order2D::AreaDesc => indices.sort_by(|&a, &b| {
                let aa = u64::from(sources[a].width) * u64::from(sources[a].height);
                let ab = u64::from(sources[b].width) * u64::from(sources[b].height);
                ab.cmp(&aa)
                    .then_with(|| sources[b].height.cmp(&sources[a].height))
                    .then_with(|| sources[b].width.cmp(&sources[a].width))
                    .then_with(|| a.cmp(&b))
            }),
            Order2D::HeightDesc => indices.sort_by(|&a, &b| {
                sources[b]
                    .height
                    .cmp(&sources[a].height)
                    .then_with(|| sources[b].width.cmp(&sources[a].width))
                    .then_with(|| a.cmp(&b))
            }),
            Order2D::WidthDesc => indices.sort_by(|&a, &b| {
                sources[b]
                    .width
                    .cmp(&sources[a].width)
                    .then_with(|| sources[b].height.cmp(&sources[a].height))
                    .then_with(|| a.cmp(&b))
            }),
            Order2D::Input => {}
        }
        let mut bins: Vec<Bin2D> = Vec::new();
        for position in indices {
            if usable.is_some_and(|usable| !usable.get(position).copied().unwrap_or(false)) {
                continue;
            }
            let source = &sources[position];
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
                } else {
                    // Files that cannot fit the maximum slot are reported separately.
                    eprintln!("2D cannot fit {}x{}", source.width, source.height);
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

    /// Returns the page file names and byte sizes that `source` uses, in source order.
    pub fn page_files(source: &Source) -> Vec<(String, usize)> {
        source
            .page_files
            .chunks_exact(PAGE_FILE)
            .filter_map(|entry| {
                let units: Vec<u16> = entry[..512]
                    .chunks_exact(2)
                    .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                    .take_while(|&unit| unit != 0)
                    .collect();
                let name = String::from_utf16_lossy(&units);
                let pages = u32::from_le_bytes(entry.get(512..516)?.try_into().ok()?) as usize;
                let size = pages.checked_mul(PAGE_SIZE as usize)?;
                Some((name, size))
            })
            .collect()
    }

    /// Plans 2D bins for the sources whose `usable` flag is true.
    pub fn plan(sources: &[Source], usable: &[bool]) -> Vec<Bin> {
        pack_2d(sources, Order2D::HeightDesc, Some(usable))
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

    /// Returns true when the 1D grouping needs more slots than are free for mod files.
    pub fn should_merge_2d(one_d_slots: usize, free_mod_slots: usize) -> bool {
        one_d_slots > free_mod_slots
    }

    #[cfg(test)]
    #[test]
    #[ignore = "SE-style 2D packing experiment; run with --ignored --nocapture"]
    fn packing_eval_2d() {
        let root = std::path::PathBuf::from(std::env::var_os("VTLF_EVAL_TESTBED").expect("set VTLF_EVAL_TESTBED"));
        let mut cases = vec![
            ("real-41", root.join("d/corpus"), None),
            ("realistic-100", root.join("c/gts/realistic"), Some(100)),
            ("realistic-250", root.join("c/gts/realistic"), Some(250)),
            ("realistic-391", root.join("c/gts/realistic"), Some(391)),
            ("realistic-500", root.join("c/gts/realistic"), Some(500)),
            ("realistic-1000", root.join("c/gts/realistic"), Some(1000)),
            ("realistic-2000", root.join("c/gts/realistic"), Some(2000)),
            ("realistic-3000", root.join("c/gts/realistic"), Some(3000)),
            ("realistic-5000", root.join("c/gts/realistic"), Some(5000)),
        ];
        if let Some(actual) = std::env::var_os("VTLF_EVAL_ACTUAL") {
            cases.push(("actual-97", std::path::PathBuf::from(actual), None));
        }
        for (label, dir, limit) in cases {
            if let Some(only) = std::env::var_os("VTLF_EVAL_ONLY") {
                if only != label {
                    continue;
                }
            }
            let sources = open_dir(&dir, limit);
            println!("2D CASE {label} files={}", sources.len());
            for order in [
                Order2D::AreaDesc,
                Order2D::HeightDesc,
                Order2D::WidthDesc,
                Order2D::Input,
            ] {
                let start = std::time::Instant::now();
                let bins = pack_2d(&sources, order, None);
                let elapsed = start.elapsed().as_secs_f64() * 1000.0;
                let assigned: usize = bins.iter().map(|bin| bin.members.len()).sum();
                assert_eq!(assigned, sources.len(), "{label} lost files");
                let full = bins
                    .iter()
                    .filter(|bin| {
                        let area: u64 = bin
                            .members
                            .iter()
                            .map(|&(i, _, _)| u64::from(sources[i].width) * u64::from(sources[i].height))
                            .sum();
                        area == u64::from(SLOT_W) * u64::from(SLOT_H)
                    })
                    .count();
                println!("2D {},{},{},{:.3} ms", order.name(), bins.len(), full, elapsed);
            }
        }
    }

    const SIDE: usize = PIXELS as usize;
    const PAD_SIDE: usize = TILE as usize;
    const MIP_SIDE: usize = PAD_SIDE / 2;
    const BC_TILE: usize = PAD_SIDE * PAD_SIDE;
    const BC_MIP: usize = MIP_SIDE * MIP_SIDE;
    const GTP_HEADER: usize = 24;
    const GTP_PAGE: usize = PAGE_SIZE as usize;
    const MIPS_NAME: &str = "VTFL2D_Mips.gtp";
    const GTP_MAGIC: u32 = 0x5041_5247;

    fn read_u32(data: &[u8], at: usize) -> Option<u32> {
        data.get(at..at + 4)
            .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()))
    }

    fn read_u16(data: &[u8], at: usize) -> Option<u16> {
        data.get(at..at + 2)
            .map(|bytes| u16::from_le_bytes(bytes.try_into().unwrap()))
    }

    fn c_string(bytes: &[u8]) -> String {
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end]).into_owned()
    }

    fn page_file_names(page_files: &[u8]) -> Vec<String> {
        page_files
            .chunks_exact(PAGE_FILE)
            .map(|entry| {
                let units: Vec<u16> = entry[..512]
                    .chunks_exact(2)
                    .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                    .take_while(|&unit| unit != 0)
                    .collect();
                String::from_utf16_lossy(&units)
            })
            .collect()
    }

    fn page_entry(name: &str, num_pages: u32, checksum: [u8; 16]) -> Vec<u8> {
        let mut entry = vec![0_u8; PAGE_FILE];
        let units: Vec<u16> = name.encode_utf16().collect();
        assert!(units.len() < 256);
        for (i, unit) in units.iter().enumerate() {
            entry[i * 2..i * 2 + 2].copy_from_slice(&unit.to_le_bytes());
        }
        entry[512..516].copy_from_slice(&num_pages.to_le_bytes());
        entry[516..532].copy_from_slice(&checksum);
        entry[532..536].copy_from_slice(&2_u32.to_le_bytes());
        entry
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
            for chunk in guid.chunks_exact_mut(8) {
                state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut value = state;
                value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                value ^= value >> 31;
                chunk.copy_from_slice(&value.to_le_bytes());
            }
            guid[0] |= 1;
            Self {
                guid,
                pages: Vec::new(),
            }
        }

        fn add(&mut self, codec: u32, parameter_block: u32, data: &[u8]) -> std::result::Result<(u16, u16), String> {
            let chunk_size = 4_usize
                .checked_add(12)
                .and_then(|size| size.checked_add(data.len()))
                .ok_or_else(|| "chunk size overflow".to_string())?;
            let need_new = self
                .pages
                .last()
                .is_none_or(|page| page.budget.saturating_add(chunk_size) > GTP_PAGE);
            if need_new {
                let budget = 4 + if self.pages.is_empty() { GTP_HEADER } else { 0 };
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

        fn write(&self) -> Vec<u8> {
            let mut out = vec![0_u8; self.pages.len() * GTP_PAGE];
            for (page_index, page) in self.pages.iter().enumerate() {
                let buf = &mut out[page_index * GTP_PAGE..(page_index + 1) * GTP_PAGE];
                let mut at = 0;
                if page_index == 0 {
                    buf[0..4].copy_from_slice(&GTP_MAGIC.to_le_bytes());
                    buf[4..8].copy_from_slice(&4_u32.to_le_bytes());
                    buf[8..24].copy_from_slice(&self.guid);
                    at = GTP_HEADER;
                }
                let num = page.offsets.len() as u32;
                buf[at..at + 4].copy_from_slice(&num.to_le_bytes());
                at += 4;
                let chunks_start = at + 4 * page.offsets.len();
                for (number, offset) in page.offsets.iter().enumerate() {
                    let position = chunks_start + *offset as usize;
                    buf[at + number * 4..at + number * 4 + 4]
                        .copy_from_slice(&u32::try_from(position).unwrap().to_le_bytes());
                }
                buf[chunks_start..chunks_start + page.chunks.len()].copy_from_slice(&page.chunks);
            }
            out
        }
    }

    fn read_gtp_chunk(file: &[u8], page_index: u16, chunk_index: u16) -> Option<(u32, u32, Vec<u8>)> {
        let page_start = usize::from(page_index) * GTP_PAGE;
        let table = page_start + if page_index == 0 { GTP_HEADER } else { 0 };
        let num = read_u32(file, table)? as usize;
        if usize::from(chunk_index) >= num {
            return None;
        }
        let position = page_start + read_u32(file, table + 4 + usize::from(chunk_index) * 4)? as usize;
        let codec = read_u32(file, position)?;
        let parameter = read_u32(file, position + 4)?;
        let size = read_u32(file, position + 8)? as usize;
        let data = file.get(position + 12..position + 12 + size)?.to_vec();
        Some((codec, parameter, data))
    }

    /// Reads one GTP chunk through a byte-range reader, validating all page offsets.
    pub fn read_gtp_chunk_with(
        page_index: u16,
        chunk_index: u16,
        read: &mut dyn FnMut(u64, usize) -> Option<Vec<u8>>,
    ) -> std::result::Result<(u32, u32, Vec<u8>), String> {
        let page_start = u64::from(page_index)
            .checked_mul(GTP_PAGE as u64)
            .ok_or("page offset overflow")?;
        let table_rel = if page_index == 0 { GTP_HEADER as u64 } else { 0 };
        let table = page_start.checked_add(table_rel).ok_or("page table overflow")?;
        let num_bytes = read(table, 4).ok_or("missing page chunk table")?;
        let num = read_u32(&num_bytes, 0).ok_or("short page chunk table")?;
        let entries_end = table_rel
            .checked_add(4)
            .and_then(|value| {
                u64::from(num)
                    .checked_mul(4)
                    .and_then(|table_size| value.checked_add(table_size))
            })
            .ok_or("page table overflow")?;
        if entries_end > GTP_PAGE as u64 {
            return Err("page chunk table exceeds page".to_string());
        }
        if u64::from(chunk_index) >= u64::from(num) {
            return Err("page chunk index out of range".to_string());
        }
        let offset_at = table_rel
            .checked_add(4)
            .and_then(|value| {
                u64::from(chunk_index)
                    .checked_mul(4)
                    .and_then(|size| value.checked_add(size))
            })
            .ok_or("chunk offset table overflow")?;
        let offset_bytes =
            read(page_start.checked_add(offset_at).ok_or("chunk offset overflow")?, 4).ok_or("missing chunk offset")?;
        let relative = u64::from(read_u32(&offset_bytes, 0).ok_or("short chunk offset")?);
        if relative < entries_end {
            return Err("chunk offset inside table".to_string());
        }
        let header_at = page_start.checked_add(relative).ok_or("chunk header overflow")?;
        let header = read(header_at, 12).ok_or("missing chunk header")?;
        let codec = read_u32(&header, 0).ok_or("short chunk header")?;
        let parameter = read_u32(&header, 4).ok_or("short chunk header")?;
        let size = u64::from(read_u32(&header, 8).ok_or("short chunk header")?);
        let data_at = relative.checked_add(12).ok_or("chunk data overflow")?;
        let end = data_at.checked_add(size).ok_or("chunk data overflow")?;
        if end > GTP_PAGE as u64 {
            return Err("chunk data exceeds page".to_string());
        }
        let data = read(
            page_start.checked_add(data_at).ok_or("chunk data overflow")?,
            usize::try_from(size).map_err(|_| "chunk size overflow")?,
        )
        .ok_or("missing chunk data")?;
        if data.len() != usize::try_from(size).map_err(|_| "chunk size overflow")? {
            return Err("short chunk data".to_string());
        }
        Ok((codec, parameter, data))
    }

    fn lz4_compress_with(data: &[u8], table: &mut [u16; 2048], out: &mut Vec<u8>) {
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
        if len <= usize::from(u16::MAX) {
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
                                let a = u64::from_le_bytes(
                                    data[prev + match_len..prev + match_len + 8].try_into().unwrap(),
                                );
                                let b =
                                    u64::from_le_bytes(data[pos + match_len..pos + match_len + 8].try_into().unwrap());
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

    fn lz4_compress(data: &[u8]) -> Vec<u8> {
        let mut table = [u16::MAX; 2048];
        let mut out = Vec::with_capacity(data.len() + data.len() / 255 + 16);
        lz4_compress_with(data, &mut table, &mut out);
        out
    }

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

    fn lz4_decompress_into(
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

    fn lz4_decompress(data: &[u8], max_out: usize) -> std::result::Result<Vec<u8>, String> {
        let mut out = Vec::with_capacity(max_out);
        lz4_decompress_into(data, max_out, max_out, &mut out)?;
        Ok(out)
    }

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
        let ip_bound = ip_limit - 2;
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
                    if ip > ip_bound {
                        return Err("truncated fastlz1 length".to_string());
                    }
                    len += u32::from(data[ip]);
                    ip += 1;
                }
                if ip > ip_bound {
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
            if ip > ip_bound || out.len() >= stop_at {
                break;
            }
            ctrl = u32::from(data[ip]);
            ip += 1;
        }
        Ok(())
    }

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
        let ip_bound = ip_limit - 2;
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
                        if ip > ip_bound {
                            return Err("truncated fastlz2 length".to_string());
                        }
                        code = data[ip];
                        ip += 1;
                        len += u32::from(code);
                        if code != 255 {
                            break;
                        }
                    }
                }
                if ip > ip_bound {
                    return Err("truncated fastlz2 offset".to_string());
                }
                code = data[ip];
                ip += 1;
                ref_pos = ref_pos
                    .checked_sub(usize::from(code))
                    .ok_or("fastlz2 match before output")?;
                len += 3;
                if code == 255 && ofs == (31 << 8) {
                    if ip >= ip_bound {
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

    fn fastlz_decompress_into(
        data: &[u8],
        max_out: usize,
        stop_at: usize,
        out: &mut Vec<u8>,
    ) -> std::result::Result<(), String> {
        let first = *data.first().ok_or("empty fastlz block")?;
        match (first >> 5) + 1 {
            1 => fastlz1_decompress_into(data, max_out, stop_at, out),
            2 => fastlz2_decompress_into(data, max_out, stop_at, out),
            level => Err(format!("unsupported fastlz level {level}")),
        }
    }

    fn fastlz_decompress(data: &[u8], max_out: usize) -> std::result::Result<Vec<u8>, String> {
        let mut out = Vec::with_capacity(max_out);
        fastlz_decompress_into(data, max_out, max_out, &mut out)?;
        Ok(out)
    }

    const fn rgb5_table() -> [u8; 32] {
        let mut table = [0_u8; 32];
        let mut i = 0_u32;
        while i < 32 {
            table[i as usize] = ((i * 255 + 15) / 31) as u8;
            i += 1;
        }
        table
    }

    const fn rgb6_table() -> [u8; 64] {
        let mut table = [0_u8; 64];
        let mut i = 0_u32;
        while i < 64 {
            table[i as usize] = ((i * 255 + 31) / 63) as u8;
            i += 1;
        }
        table
    }

    const fn to5_table() -> [u16; 256] {
        let mut table = [0_u16; 256];
        let mut i = 0_u32;
        while i < 256 {
            table[i as usize] = ((i * 31 + 127) / 255) as u16;
            i += 1;
        }
        table
    }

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

    fn rgb565(pixel: u16) -> [u8; 3] {
        [
            RGB5_LUT[((pixel >> 11) & 31) as usize],
            RGB6_LUT[((pixel >> 5) & 63) as usize],
            RGB5_LUT[(pixel & 31) as usize],
        ]
    }

    fn to_rgb565(rgb: [u8; 3]) -> u16 {
        (TO5_LUT[usize::from(rgb[0])] << 11) | (TO6_LUT[usize::from(rgb[1])] << 5) | TO5_LUT[usize::from(rgb[2])]
    }

    #[inline]
    fn div3_u32(v: u32) -> u8 {
        ((v * 21_846) >> 16) as u8
    }

    #[inline]
    fn div5_u32(v: u32) -> u8 {
        ((v * 13_108) >> 16) as u8
    }

    #[inline]
    fn div7_u32(v: u32) -> u8 {
        ((v * 9_363) >> 16) as u8
    }

    fn decode_bc3_block(block: &[u8], out: &mut [u8], stride: usize, ox: usize, oy: usize) {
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
        let alpha_bits = if a0 != a1 {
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
        } else {
            0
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
    struct TileEdges {
        top: [[u8; 4]; SIDE],
        bottom: [[u8; 4]; SIDE],
        left: [[u8; 4]; SIDE],
        right: [[u8; 4]; SIDE],
    }

    impl TileEdges {
        fn new() -> Self {
            Self {
                top: [[0; 4]; SIDE],
                bottom: [[0; 4]; SIDE],
                left: [[0; 4]; SIDE],
                right: [[0; 4]; SIDE],
            }
        }

        fn fill_uniform(&mut self, px: [u8; 4]) {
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
    fn decode_bc3_quadrant_downsample(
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
        let qx_base = dx * HALF;
        let qy_base = dy * HALF;
        for iy in 0..INNER {
            let by = iy + SKIP;
            let row_blocks = by * BLOCKS;
            let out_y0 = qy_base + iy * 2;
            let out_y1 = out_y0 + 1;
            let is_edge_y = edges.is_some() && (iy == 0 || iy == INNER - 1);
            for ix in 0..INNER {
                let bx = ix + SKIP;
                let at = (row_blocks + bx) * 16;
                let block = &bc_tile[at..at + 16];
                let a0 = u32::from(block[0]);
                let a1 = u32::from(block[1]);
                let c0 = u16::from_le_bytes([block[8], block[9]]);
                let c1 = u16::from_le_bytes([block[10], block[11]]);
                let out_x0 = qx_base + ix * 2;
                let dst00 = (out_y0 * SIDE + out_x0) * 4;
                let dst10 = (out_y1 * SIDE + out_x0) * 4;
                if a0 == a1 && c0 == c1 {
                    let rgb = rgb565(c0);
                    let px = [rgb[0], rgb[1], rgb[2], a0 as u8];
                    raw[dst00..dst00 + 4].copy_from_slice(&px);
                    raw[dst00 + 4..dst00 + 8].copy_from_slice(&px);
                    raw[dst10..dst10 + 4].copy_from_slice(&px);
                    raw[dst10 + 4..dst10 + 8].copy_from_slice(&px);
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
                let q00 = color64[cb & 3]
                    + color64[(cb >> 2) & 3]
                    + color64[(cb >> 8) & 3]
                    + color64[(cb >> 10) & 3]
                    + ROUND_RGB;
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
                raw[dst00] = ((q00 >> 2) & 0xff) as u8;
                raw[dst00 + 1] = ((q00 >> 18) & 0xff) as u8;
                raw[dst00 + 2] = ((q00 >> 34) & 0xff) as u8;
                raw[dst00 + 3] = av00;
                raw[dst00 + 4] = ((q01 >> 2) & 0xff) as u8;
                raw[dst00 + 5] = ((q01 >> 18) & 0xff) as u8;
                raw[dst00 + 6] = ((q01 >> 34) & 0xff) as u8;
                raw[dst00 + 7] = av01;
                raw[dst10] = ((q10 >> 2) & 0xff) as u8;
                raw[dst10 + 1] = ((q10 >> 18) & 0xff) as u8;
                raw[dst10 + 2] = ((q10 >> 34) & 0xff) as u8;
                raw[dst10 + 3] = av10;
                raw[dst10 + 4] = ((q11 >> 2) & 0xff) as u8;
                raw[dst10 + 5] = ((q11 >> 18) & 0xff) as u8;
                raw[dst10 + 6] = ((q11 >> 34) & 0xff) as u8;
                raw[dst10 + 7] = av11;

                if is_edge_y || (edges.is_some() && (ix == 0 || ix == INNER - 1)) {
                    let e = edges.as_deref_mut().unwrap();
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
    fn decode_bc3_rect_into(
        bc_tile: &[u8],
        bx0: usize,
        bx1: usize,
        by0: usize,
        by1: usize,
        padded: &mut [u8],
        dst_ox: usize,
        dst_oy: usize,
    ) {
        const BLOCKS: usize = PAD_SIDE / 4;
        for by in by0..by1 {
            let row_blocks = by * BLOCKS;
            let oy = dst_oy + (by - by0) * 4;
            for bx in bx0..bx1 {
                let at = (row_blocks + bx) * 16;
                decode_bc3_block(&bc_tile[at..at + 16], padded, PAD_SIDE, dst_ox + (bx - bx0) * 4, oy);
            }
        }
    }

    fn decode_bc3(bytes: &[u8], side: usize) -> Vec<u8> {
        let mut out = vec![0_u8; side * side * 4];
        let blocks = side / 4;
        for by in 0..blocks {
            for bx in 0..blocks {
                let at = (bx + by * blocks) * 16;
                decode_bc3_block(&bytes[at..at + 16], &mut out, side, bx * 4, by * 4);
            }
        }
        out
    }

    fn decode_bc3_cropped(bytes: &[u8], side: usize, border: usize) -> Vec<u8> {
        let raw_side = side - border * 2;
        let mut out = vec![0_u8; raw_side * raw_side * 4];
        let blocks = side / 4;
        let skip = border / 4;
        for by in skip..blocks - skip {
            for bx in skip..blocks - skip {
                let at = (bx + by * blocks) * 16;
                decode_bc3_block(
                    &bytes[at..at + 16],
                    &mut out,
                    raw_side,
                    (bx - skip) * 4,
                    (by - skip) * 4,
                );
            }
        }
        out
    }

    fn crop_tile(padded: &[u8]) -> Vec<u8> {
        let mut out = vec![0_u8; SIDE * SIDE * 4];
        for y in 0..SIDE {
            let src = ((y + BORDER as usize) * PAD_SIDE + BORDER as usize) * 4;
            out[y * SIDE * 4..(y + 1) * SIDE * 4].copy_from_slice(&padded[src..src + SIDE * 4]);
        }
        out
    }

    fn nearest_color(palette: &[[u8; 3]; 4], rgb: [u8; 3], count: usize) -> (usize, i32) {
        let mut best = (0, i32::MAX);
        for (i, entry) in palette.iter().take(count).enumerate() {
            let dr = i32::from(rgb[0]) - i32::from(entry[0]);
            let dg = i32::from(rgb[1]) - i32::from(entry[1]);
            let db = i32::from(rgb[2]) - i32::from(entry[2]);
            let error = dr * dr + dg * dg + db * db;
            if error < best.1 {
                best = (i, error);
            }
        }
        best
    }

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
        let dr_box = rmax - rmin;
        let dg_box = gmax - gmin;
        let db_box = bmax - bmin;
        let mr = (sum_r + 8) >> 4;
        let mg = (sum_g + 8) >> 4;
        let mb = (sum_b + 8) >> 4;
        let (e0, e1) = if dr_box >= dg_box && dr_box >= db_box {
            let (mut cov_rg, mut cov_rb) = (0_i32, 0_i32);
            for pixel in rgba {
                let dr = i32::from(pixel[0]) - mr;
                cov_rg += dr * (i32::from(pixel[1]) - mg);
                cov_rb += dr * (i32::from(pixel[2]) - mb);
            }
            let (g0, g1) = if cov_rg < 0 { (gmax, gmin) } else { (gmin, gmax) };
            let (b0, b1) = if cov_rb < 0 { (bmax, bmin) } else { (bmin, bmax) };
            ([rmin, g0, b0], [rmax, g1, b1])
        } else if dg_box >= db_box {
            let (mut cov_gr, mut cov_gb) = (0_i32, 0_i32);
            for pixel in rgba {
                let dg = i32::from(pixel[1]) - mg;
                cov_gr += dg * (i32::from(pixel[0]) - mr);
                cov_gb += dg * (i32::from(pixel[2]) - mb);
            }
            let (r0, r1) = if cov_gr < 0 { (rmax, rmin) } else { (rmin, rmax) };
            let (b0, b1) = if cov_gb < 0 { (bmax, bmin) } else { (bmin, bmax) };
            ([r0, gmin, b0], [r1, gmax, b1])
        } else {
            let (mut cov_br, mut cov_bg) = (0_i32, 0_i32);
            for pixel in rgba {
                let db = i32::from(pixel[2]) - mb;
                cov_br += db * (i32::from(pixel[0]) - mr);
                cov_bg += db * (i32::from(pixel[1]) - mg);
            }
            let (r0, r1) = if cov_br < 0 { (rmax, rmin) } else { (rmin, rmax) };
            let (g0, g1) = if cov_bg < 0 { (gmax, gmin) } else { (gmin, gmax) };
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
        const COLOR_MAP: [u32; 4] = [0, 2, 3, 1];
        let t0 = 5 * m0 + m1;
        let t1 = 3 * m0 + 3 * m1;
        let t2 = m0 + 5 * m1;
        let (dr6, dg6, db6) = (dr * 6, dg * 6, db * 6);
        let mut color_bits = 0_u32;
        for (i, pixel) in rgba.iter().enumerate() {
            let proj = i32::from(pixel[0]) * dr6 + i32::from(pixel[1]) * dg6 + i32::from(pixel[2]) * db6;
            let step = usize::from(proj >= t0) + usize::from(proj >= t1) + usize::from(proj >= t2);
            color_bits |= COLOR_MAP[step] << (i * 2);
        }
        out[12..16].copy_from_slice(&color_bits.to_le_bytes());
        out
    }

    fn encode_bc3_into(pixels: &[u8], side: usize, out: &mut [u8]) {
        let blocks = side / 4;
        let row_bytes = side * 4;
        if pixels.len() < side * row_bytes || out.len() < blocks * blocks * 16 {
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

    fn encode_bc3(pixels: &[u8], side: usize) -> Vec<u8> {
        let mut out = vec![0_u8; side * side];
        encode_bc3_into(pixels, side, &mut out);
        out
    }

    fn downsample_into(src: &[u8], width: usize, height: usize, out: &mut [u8]) {
        let (dw, dh) = (width / 2, height / 2);
        let src_stride = width * 4;
        let dst_stride = dw * 4;
        for y in 0..dh {
            let s0 = &src[y * 2 * src_stride..(y * 2 + 1) * src_stride];
            let s1 = &src[(y * 2 + 1) * src_stride..(y * 2 + 2) * src_stride];
            let d = &mut out[y * dst_stride..(y + 1) * dst_stride];
            for ((p0, p1), dst) in s0.chunks_exact(8).zip(s1.chunks_exact(8)).zip(d.chunks_exact_mut(4)) {
                dst[0] = ((2 + u32::from(p0[0]) + u32::from(p0[4]) + u32::from(p1[0]) + u32::from(p1[4])) >> 2) as u8;
                dst[1] = ((2 + u32::from(p0[1]) + u32::from(p0[5]) + u32::from(p1[1]) + u32::from(p1[5])) >> 2) as u8;
                dst[2] = ((2 + u32::from(p0[2]) + u32::from(p0[6]) + u32::from(p1[2]) + u32::from(p1[6])) >> 2) as u8;
                dst[3] = ((2 + u32::from(p0[3]) + u32::from(p0[7]) + u32::from(p1[3]) + u32::from(p1[7])) >> 2) as u8;
            }
        }
    }

    fn fill_missing_quadrant(raw: &mut [u8], dx: usize, dy: usize, edges: &TileEdges, edge_x: bool, edge_y: bool) {
        const HALF: usize = SIDE / 2;
        const STRIDE: usize = SIDE * 4;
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
                for px in raw[dst_off..dst_off + HALF * 4].chunks_exact_mut(4) {
                    px.copy_from_slice(&corner);
                }
            }
        } else if edge_x {
            let col = if dx == 1 { &edges.right } else { &edges.left };
            for ty in 0..HALF {
                let px = avg2(col[ty * 2], col[ty * 2 + 1]);
                let dst_off = (qy_base + ty) * STRIDE + qx_bytes;
                for dst in raw[dst_off..dst_off + HALF * 4].chunks_exact_mut(4) {
                    dst.copy_from_slice(&px);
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

    fn downsample(src: &[u8], width: usize, height: usize) -> Vec<u8> {
        let mut out = vec![0_u8; (width / 2) * (height / 2) * 4];
        downsample_into(src, width, height, &mut out);
        out
    }

    fn lz4_bc_parameter(data_type: u32) -> Vec<u8> {
        let mut settings = vec![0_u8; 56];
        settings[0..2].copy_from_slice(&0x238e_u16.to_le_bytes());
        settings[2..6].copy_from_slice(b"lz4\0");
        settings[18..27].copy_from_slice(b"lz40.1.0\0");
        settings[41] = data_type as u8;
        settings[44..48].copy_from_slice(&0x2033_4342_u32.to_le_bytes());
        settings[49] = 1;
        settings
    }

    fn uniform_parameter() -> Vec<u8> {
        let mut settings = vec![0_u8; 16];
        settings[0..2].copy_from_slice(&0x42_u16.to_le_bytes());
        settings[4..8].copy_from_slice(&4_u32.to_le_bytes());
        settings[8..12].copy_from_slice(&1_u32.to_le_bytes());
        settings[12..16].copy_from_slice(&8_u32.to_le_bytes());
        settings
    }

    fn codec_settings<'a>(codecs: &'a [Codec], id: u32) -> Option<&'a [u8]> {
        codecs
            .iter()
            .find(|codec| codec.id == id)
            .map(|codec| codec.settings.as_slice())
    }

    fn decode_chunk_tile(
        codec: u32,
        parameter: u32,
        data: &[u8],
        codecs: &[Codec],
    ) -> std::result::Result<Vec<u8>, String> {
        match codec {
            0 => {
                if data.len() != 4 {
                    return Err("uniform chunk is not four bytes".to_string());
                }
                let mut out = vec![0_u8; SIDE * SIDE * 4];
                for pixel in out.chunks_exact_mut(4) {
                    pixel.copy_from_slice(data);
                }
                Ok(out)
            }
            9 => {
                let settings = codec_settings(codecs, parameter).ok_or("unknown codec parameter block")?;
                let method = c_string(settings.get(2..18).ok_or("short codec parameter block")?);
                let bc = match method.as_str() {
                    "raw" => data.to_vec(),
                    "lz4" => lz4_decompress(data, BC_TILE + BC_MIP)?,
                    "lz77" | "fastlz" => fastlz_decompress(data, BC_TILE + BC_MIP)?,
                    other => return Err(format!("unsupported tile compression '{other}'")),
                };
                if bc.len() < BC_TILE {
                    return Err("decompressed tile is too short".to_string());
                }
                Ok(decode_bc3_cropped(&bc[..BC_TILE], PAD_SIDE, BORDER as usize))
            }
            other => Err(format!("unsupported tile codec {other}")),
        }
    }

    #[cfg(test)]
    struct Fixture {
        gts: Vec<u8>,
        pages: HashMap<String, Vec<u8>>,
    }

    #[cfg(test)]
    fn make_fixture(index: usize, width: u32, height: u32, name: &str) -> Fixture {
        assert!(width >= height && width % height == 0);
        let levels = height.trailing_zeros() + 1;
        let mut gtp = GtpWriter::new(index as u64 + 1);
        let mut flat = Vec::new();
        let mut packed = Vec::new();
        let mut level_tiles: Vec<Vec<u32>> = Vec::new();
        for level in 0..levels {
            let lw = width >> level;
            let lh = height >> level;
            let mut indices = vec![NO_TILE; (lw * lh * LAYERS) as usize];
            for y in 0..lh {
                for x in 0..lw {
                    for layer in 0..LAYERS {
                        let seed = (index as u32)
                            .wrapping_mul(0x9e37_79b9)
                            .wrapping_add(level.wrapping_mul(0x85eb_ca6b))
                            .wrapping_add(x.wrapping_mul(0xc2b2_ae35))
                            .wrapping_add(y.wrapping_mul(0x27d4_eb2f))
                            .wrapping_add(layer.wrapping_mul(0x1656_67b1));
                        let color = [
                            (seed & 0xff) as u8,
                            ((seed >> 8) & 0xff) as u8,
                            ((seed >> 16) & 0xff) as u8,
                            255,
                        ];
                        let (page, chunk) = gtp.add(0, 1, &color).unwrap();
                        let flat_index = (flat.len() / FLAT_TILE) as u32;
                        let packed_index = packed.len() as u32;
                        let at = (layer + (x + y * lw) * LAYERS) as usize;
                        indices[at] = flat_index;
                        flat.extend_from_slice(&0_u16.to_le_bytes());
                        flat.extend_from_slice(&page.to_le_bytes());
                        flat.extend_from_slice(&chunk.to_le_bytes());
                        flat.extend_from_slice(&1_u16.to_le_bytes());
                        flat.extend_from_slice(&packed_index.to_le_bytes());
                        let packed_id = layer | (level << 4) | (y << 8) | (x << 20);
                        packed.push(packed_id);
                    }
                }
            }
            level_tiles.push(indices);
        }

        let page_bytes = gtp.write();
        let page_name = format!("fixture_{index}.gtp");
        let mut pages = HashMap::new();
        pages.insert(page_name.clone(), page_bytes);
        let page_files = page_entry(&page_name, 1, gtp.guid);
        let layers = [1_u32, 8, 8]
            .into_iter()
            .flat_map(|kind| {
                let mut bytes = kind.to_le_bytes().to_vec();
                bytes.extend_from_slice(&0xffff_ffff_u32.to_le_bytes());
                bytes
            })
            .collect::<Vec<_>>();
        let codecs = vec![Codec {
            id: 1,
            kind: 0,
            settings: uniform_parameter(),
        }];
        let texture = [
            node(*b"NAME", 2, &utf16(name)),
            node(
                *b"WDTH",
                3,
                &(width.wrapping_mul(PIXELS).wrapping_sub(64)).to_le_bytes(),
            ),
            node(*b"HGHT", 3, &(height.wrapping_mul(PIXELS)).to_le_bytes()),
            node(*b"XXXX", 3, &64_u32.to_le_bytes()),
            node(*b"YYYY", 3, &0_u32.to_le_bytes()),
            node(*b"THMB", 13, &[5_u8; 16]),
        ]
        .concat();
        let textures = parent(*b"TXTR", &texture).unwrap();
        let atlas = parent(*b"ATLS", &parent(*b"TXTS", &textures).unwrap()).unwrap();
        let meta = parent(*b"META", &[atlas, node(*b"PROJ", 2, &utf16(""))].concat()).unwrap();
        let gts = write_merged(
            &layers,
            width,
            height,
            &level_tiles,
            &codecs,
            &page_files,
            &meta,
            &packed,
            &flat,
            &first_guid(index),
        )
        .unwrap();
        Fixture { gts, pages }
    }

    fn first_guid(index: usize) -> Vec<u8> {
        let mut guid = vec![0_u8; 12];
        guid[..8].copy_from_slice(&(index as u64 + 1).to_le_bytes());
        guid
    }

    fn page_name(page_files: &[u8], index: u16) -> Option<String> {
        let start = usize::from(index) * PAGE_FILE;
        let entry = page_files.get(start..start + PAGE_FILE)?;
        let units: Vec<u16> = entry[..512]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .take_while(|&unit| unit != 0)
            .collect();
        Some(String::from_utf16_lossy(&units))
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "decode/write helpers take one argument per format field"
    )]
    fn decode_flat_tile_chunk(
        flat_index: usize,
        flat: &[u8],
        packed: &[u32],
        page_files: &[u8],
        codecs: &[Codec],
        read_chunk: &mut dyn FnMut(&str, u16, u16) -> std::result::Result<(u32, u32, Vec<u8>), String>,
        cache: &mut HashMap<usize, TilePixels>,
    ) -> std::result::Result<TilePixels, String> {
        if let Some(pixels) = cache.get(&flat_index) {
            return Ok(Rc::clone(pixels));
        }
        let entry = flat
            .get(flat_index * FLAT_TILE..flat_index * FLAT_TILE + FLAT_TILE)
            .ok_or("flat tile index out of range")?;
        let page_file = read_u16(entry, 0).ok_or("short flat tile entry")?;
        let page_index = read_u16(entry, 2).ok_or("short flat tile entry")?;
        let chunk_index = read_u16(entry, 4).ok_or("short flat tile entry")?;
        let packed_index =
            usize::try_from(read_u32(entry, 8).ok_or("short flat tile entry")?).map_err(|_| "packed index overflow")?;
        let packed_id = *packed.get(packed_index).ok_or("packed tile index out of range")?;
        if packed_id & 0xf >= LAYERS || ((packed_id >> 4) & 0xf) >= MAX_LEVELS {
            return Err("packed tile id is invalid".to_string());
        }
        let page_entry = page_files
            .get(usize::from(page_file) * PAGE_FILE..usize::from(page_file) * PAGE_FILE + PAGE_FILE)
            .ok_or("page file index out of range")?;
        let num_pages = read_u32(page_entry, 512).ok_or("short page file entry")?;
        if u32::from(page_index) >= num_pages {
            return Err("page index out of range".to_string());
        }
        let name = page_name(page_files, page_file).ok_or("page file index out of range")?;
        let (codec, parameter, data) = read_chunk(&name, page_index, chunk_index)?;
        let pixels = Rc::new(decode_chunk_tile(codec, parameter, &data, codecs)?);
        cache.insert(flat_index, Rc::clone(&pixels));
        Ok(pixels)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "decode/write helpers take one argument per format field"
    )]
    fn decode_flat_tile(
        flat_index: usize,
        flat: &[u8],
        packed: &[u32],
        page_files: &[u8],
        codecs: &[Codec],
        pages: &HashMap<String, Vec<u8>>,
        cache: &mut HashMap<usize, TilePixels>,
    ) -> std::result::Result<TilePixels, String> {
        let mut read_chunk = |name: &str, page: u16, chunk: u16| {
            let file = pages.get(name).ok_or_else(|| format!("missing page file '{name}'"))?;
            read_gtp_chunk(file, page, chunk).ok_or_else(|| "page chunk index out of range".to_string())
        };
        decode_flat_tile_chunk(flat_index, flat, packed, page_files, codecs, &mut read_chunk, cache)
    }

    fn next_codec_id(codecs: &[Codec]) -> std::result::Result<u32, String> {
        codecs
            .iter()
            .map(|codec| codec.id)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| "codec id overflow".to_string())
    }

    fn ensure_lz4_bc_codec(codecs: &mut Vec<Codec>, data_type: u32) -> std::result::Result<u32, String> {
        for codec in codecs.iter() {
            if codec.kind == 9 && codec.settings.len() >= 50 {
                if c_string(&codec.settings[2..18]) == "lz4"
                    && c_string(&codec.settings[18..34]) == "lz40.1.0"
                    && codec.settings[41] == data_type as u8
                    && codec.settings[49] == 1
                {
                    return Ok(codec.id);
                }
            }
        }
        let id = next_codec_id(codecs)?;
        codecs.push(Codec {
            id,
            kind: 9,
            settings: lz4_bc_parameter(data_type),
        });
        Ok(id)
    }

    fn ensure_uniform_codec(codecs: &mut Vec<Codec>, data_type: u32) -> std::result::Result<u32, String> {
        let data_type_byte = u8::try_from(data_type).map_err(|_| "bad layer data type")?;
        for codec in codecs.iter() {
            if codec.kind == 0 && codec.settings.len() >= 16 {
                let version = u16::from_le_bytes([codec.settings[0], codec.settings[1]]);
                let datatype = u32::from_le_bytes([
                    codec.settings[12],
                    codec.settings[13],
                    codec.settings[14],
                    codec.settings[15],
                ]);
                if version == 0x42 && datatype == u32::from(data_type_byte) {
                    return Ok(codec.id);
                }
            }
        }
        let id = next_codec_id(codecs)?;
        let mut settings = uniform_parameter();
        settings[12..16].copy_from_slice(&data_type.to_le_bytes());
        codecs.push(Codec { id, kind: 0, settings });
        Ok(id)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "decode/write helpers take one argument per format field"
    )]
    fn build_padded_tile(
        level: usize,
        x: u32,
        y: u32,
        layer: u32,
        width: u32,
        height: u32,
        levels: &[Vec<u32>],
        flat: &[u8],
        packed: &[u32],
        page_files: &[u8],
        codecs: &[Codec],
        read_chunk: &mut dyn FnMut(&str, u16, u16) -> std::result::Result<(u32, u32, Vec<u8>), String>,
        decoded: &mut HashMap<usize, TilePixels>,
        generated: &HashMap<(usize, u32, u32, u32), TilePixels>,
    ) -> std::result::Result<Vec<u8>, String> {
        let lw = width >> level;
        let lh = height >> level;
        let center = if let Some(pixels) = generated.get(&(level, x, y, layer)) {
            pixels.clone()
        } else {
            let index = *levels
                .get(level)
                .and_then(|grid| grid.get((layer + (x + y * lw) * LAYERS) as usize))
                .ok_or("tile index out of range")?;
            if index == NO_TILE || (index & 0x8000_0000) != 0 {
                return Err("generated tile has no centre".to_string());
            }
            decode_flat_tile_chunk(index as usize, flat, packed, page_files, codecs, read_chunk, decoded)?
        };
        let mut padded = vec![0_u8; PAD_SIDE * PAD_SIDE * 4];
        let border = BORDER as usize;
        for row in 0..SIDE {
            let src = row * SIDE * 4;
            let dst = ((row + border) * PAD_SIDE + border) * 4;
            padded[dst..dst + SIDE * 4].copy_from_slice(&center[src..src + SIDE * 4]);
        }
        for row in 0..border {
            let top = (row * PAD_SIDE + border) * 4;
            padded[top..top + SIDE * 4].copy_from_slice(&center[..SIDE * 4]);
            let bottom = ((border + SIDE + row) * PAD_SIDE + border) * 4;
            padded[bottom..bottom + SIDE * 4].copy_from_slice(&center[(SIDE - 1) * SIDE * 4..SIDE * SIDE * 4]);
        }
        for row in 0..PAD_SIDE {
            let left = (row * PAD_SIDE + border) * 4;
            let left_pixel = [padded[left], padded[left + 1], padded[left + 2], padded[left + 3]];
            for col in 0..border {
                let dst = (row * PAD_SIDE + col) * 4;
                padded[dst..dst + 4].copy_from_slice(&left_pixel);
            }
            let right = (row * PAD_SIDE + border + SIDE - 1) * 4;
            let right_pixel = [padded[right], padded[right + 1], padded[right + 2], padded[right + 3]];
            for col in border + SIDE..PAD_SIDE {
                let dst = (row * PAD_SIDE + col) * 4;
                padded[dst..dst + 4].copy_from_slice(&right_pixel);
            }
        }
        for dy in -1_i32..=1 {
            for dx in -1_i32..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                if nx < 0 || ny < 0 || nx >= lw as i32 || ny >= lh as i32 {
                    continue;
                }
                let pixels = if let Some(pixels) = generated.get(&(level, nx as u32, ny as u32, layer)) {
                    Some(pixels.clone())
                } else {
                    let index = levels[level][(layer + (nx as u32 + ny as u32 * lw) * LAYERS) as usize];
                    if index == NO_TILE || (index & 0x8000_0000) != 0 {
                        None
                    } else {
                        Some(decode_flat_tile_chunk(
                            index as usize,
                            flat,
                            packed,
                            page_files,
                            codecs,
                            read_chunk,
                            decoded,
                        )?)
                    }
                };
                let Some(pixels) = pixels else { continue };
                let src_offset_x = if dx < 0 { SIDE - BORDER as usize } else { 0 };
                let src_offset_y = if dy < 0 { SIDE - BORDER as usize } else { 0 };
                let dst_offset_x = if dx < 0 {
                    0
                } else if dx == 0 {
                    BORDER as usize
                } else {
                    BORDER as usize + SIDE
                };
                let dst_offset_y = if dy < 0 {
                    0
                } else if dy == 0 {
                    BORDER as usize
                } else {
                    BORDER as usize + SIDE
                };
                let extent_x = if dx == 0 { SIDE } else { BORDER as usize };
                let extent_y = if dy == 0 { SIDE } else { BORDER as usize };
                for py in 0..extent_y {
                    let src = ((src_offset_y + py) * SIDE + src_offset_x) * 4;
                    let dst = ((dst_offset_y + py) * PAD_SIDE + dst_offset_x) * 4;
                    padded[dst..dst + extent_x * 4].copy_from_slice(&pixels[src..src + extent_x * 4]);
                }
            }
        }
        Ok(padded)
    }

    #[derive(Clone, Copy)]
    enum ChunkCompression {
        Raw,
        Lz4,
        FastLz,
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
            let r = self.entries[idx].1;
            Some((r.codec, r.parameter, &self.arena[r.start..r.start + r.len]))
        }
    }

    fn resolve_codec_methods(codecs: &[Codec]) -> HashMap<u32, ChunkCompression> {
        let mut map = HashMap::with_capacity(codecs.len());
        for codec in codecs {
            if codec.kind == 9 && codec.settings.len() >= 18 {
                let bytes = &codec.settings[2..18];
                let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
                let method = match &bytes[..end] {
                    b"raw" => Some(ChunkCompression::Raw),
                    b"lz4" => Some(ChunkCompression::Lz4),
                    b"lz77" | b"fastlz" => Some(ChunkCompression::FastLz),
                    _ => None,
                };
                if let Some(method) = method {
                    map.insert(codec.id, method);
                }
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
    ) -> std::result::Result<&'a [u8], String> {
        let method = methods
            .get(&parameter)
            .copied()
            .ok_or_else(|| "unknown or unsupported codec parameter block".to_string())?;
        let slice = match method {
            ChunkCompression::Raw => {
                if data.len() < stop_at {
                    return Err("raw tile is too short".to_string());
                }
                &data[..stop_at]
            }
            ChunkCompression::Lz4 => {
                lz4_decompress_into(data, BC_TILE + BC_MIP, stop_at, decomp_buf)?;
                if decomp_buf.len() < stop_at {
                    return Err("decompressed tile is too short".to_string());
                }
                &decomp_buf[..stop_at]
            }
            ChunkCompression::FastLz => {
                fastlz_decompress_into(data, BC_TILE + BC_MIP, stop_at, decomp_buf)?;
                if decomp_buf.len() < stop_at {
                    return Err("decompressed tile is too short".to_string());
                }
                &decomp_buf[..stop_at]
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
    ) -> std::result::Result<(), String> {
        match codec {
            0 => {
                if data.len() != 4 {
                    return Err("uniform chunk is not four bytes".to_string());
                }
                let px = [data[0], data[1], data[2], data[3]];
                const HALF: usize = SIDE / 2;
                const STRIDE: usize = SIDE * 4;
                let qx_bytes = dx * HALF * 4;
                let qy_base = dy * HALF;
                for ty in 0..HALF {
                    let dst_off = (qy_base + ty) * STRIDE + qx_bytes;
                    for dst in raw[dst_off..dst_off + HALF * 4].chunks_exact_mut(4) {
                        dst.copy_from_slice(&px);
                    }
                }
                if let Some(e) = edges {
                    e.fill_uniform(px);
                }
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

    /// Reusable per-worker scratch buffers for 2D mip generation and BC3/LZ4 encoding.
    pub struct WorkerScratch {
        padded: Vec<u8>,
        mip: Vec<u8>,
        bc: Vec<u8>,
        decomp: Vec<u8>,
        lz4_table: [u16; 2048],
        lz4_out: Vec<u8>,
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

        fn ensure_encode_bufs(&mut self) {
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

    const TILE_RGBA_BYTES: usize = SIDE * SIDE * 4;

    /// Compact half-resolution (64x64) representation of a generated tile retained for the next mip level.
    enum PrevTile {
        None,
        Uniform([u8; 4]),
        Half { pixels: Vec<u8>, edges: Box<TileEdges> },
    }

    /// One encoded tile returned by a Pass 2 worker shard.
    pub struct EncodedTile {
        orig_i: usize,
        codec: u32,
        data: Vec<u8>,
        prev: PrevTile,
    }

    fn extract_prev_tile(center: &[u8], mip: &[u8]) -> PrevTile {
        const HALF: usize = SIDE / 2;
        const HALF_ROW: usize = HALF * 4;
        const MIP_ROW: usize = MIP_SIDE * 4;
        const MIP_SKIP: usize = BORDER as usize / 2;
        const SRC_STRIDE: usize = SIDE * 4;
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

    fn copy_half_quadrant(prev: &PrevTile, raw: &mut [u8], dx: usize, dy: usize, edges: Option<&mut TileEdges>) {
        const HALF: usize = SIDE / 2;
        const HALF_ROW: usize = HALF * 4;
        const STRIDE: usize = SIDE * 4;
        let qx_bytes = dx * HALF_ROW;
        let qy_base = dy * HALF;
        match prev {
            PrevTile::Uniform(px) => {
                for ty in 0..HALF {
                    let dst_off = (qy_base + ty) * STRIDE + qx_bytes;
                    for dst in raw[dst_off..dst_off + HALF_ROW].chunks_exact_mut(4) {
                        dst.copy_from_slice(px);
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
    ) -> std::result::Result<(u32, Vec<u8>, PrevTile), String> {
        let center_slot = curr_gen_idx[(layer + (x + y * lw) * LAYERS) as usize];
        if center_slot == NO_TILE {
            return Err("generated tile has no centre".to_string());
        }
        let center = curr_tiles[center_slot as usize].as_slice();
        scratch.ensure_encode_bufs();
        let padded = &mut scratch.padded;
        let border = BORDER as usize;
        const CENTER_ROW: usize = SIDE * 4;
        const PAD_ROW: usize = PAD_SIDE * 4;
        for row in 0..SIDE {
            let src = row * CENTER_ROW;
            let dst = (row + border) * PAD_ROW + border * 4;
            padded[dst..dst + CENTER_ROW].copy_from_slice(&center[src..src + CENTER_ROW]);
        }
        let first_row = &center[..CENTER_ROW];
        let last_row = &center[(SIDE - 1) * CENTER_ROW..SIDE * CENTER_ROW];
        for row in 0..border {
            let top = row * PAD_ROW + border * 4;
            padded[top..top + CENTER_ROW].copy_from_slice(first_row);
            let bottom = (border + SIDE + row) * PAD_ROW + border * 4;
            padded[bottom..bottom + CENTER_ROW].copy_from_slice(last_row);
        }
        for row in 0..PAD_SIDE {
            let row_start = row * PAD_ROW;
            let left = row_start + border * 4;
            let left_pixel = [padded[left], padded[left + 1], padded[left + 2], padded[left + 3]];
            for dst in padded[row_start..left].chunks_exact_mut(4) {
                dst.copy_from_slice(&left_pixel);
            }
            let right = row_start + (border + SIDE - 1) * 4;
            let right_pixel = [padded[right], padded[right + 1], padded[right + 2], padded[right + 3]];
            for dst in padded[row_start + (border + SIDE) * 4..row_start + PAD_ROW].chunks_exact_mut(4) {
                dst.copy_from_slice(&right_pixel);
            }
        }
        for dy in -1_i32..=1 {
            for dx in -1_i32..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                if nx < 0 || ny < 0 || nx >= lw as i32 || ny >= lh as i32 {
                    continue;
                }
                let (nx, ny) = (nx as u32, ny as u32);
                let src_offset_x = if dx < 0 { SIDE - border } else { 0 };
                let src_offset_y = if dy < 0 { SIDE - border } else { 0 };
                let dst_offset_x = if dx < 0 {
                    0
                } else if dx == 0 {
                    border
                } else {
                    border + SIDE
                };
                let dst_offset_y = if dy < 0 {
                    0
                } else if dy == 0 {
                    border
                } else {
                    border + SIDE
                };
                let extent_x = if dx == 0 { SIDE } else { border };
                let extent_y = if dy == 0 { SIDE } else { border };
                let n_cell = (layer + (nx + ny * lw) * LAYERS) as usize;
                let gen_slot = curr_gen_idx[n_cell];
                if gen_slot != NO_TILE {
                    let pixels = curr_tiles[gen_slot as usize].as_slice();
                    for py in 0..extent_y {
                        let src = ((src_offset_y + py) * SIDE + src_offset_x) * 4;
                        let dst = ((dst_offset_y + py) * PAD_SIDE + dst_offset_x) * 4;
                        padded[dst..dst + extent_x * 4].copy_from_slice(&pixels[src..src + extent_x * 4]);
                    }
                } else {
                    let index = level_grid[n_cell];
                    if index == NO_TILE || (index & OTHER_LEVEL) != 0 {
                        continue;
                    }
                    let (codec, parameter, data) =
                        raw_chunks.get(index as usize).ok_or("missing neighbor source chunk")?;
                    match codec {
                        0 => {
                            if data.len() != 4 {
                                return Err("uniform chunk is not four bytes".to_string());
                            }
                            let px = [data[0], data[1], data[2], data[3]];
                            for py in 0..extent_y {
                                let dst = ((dst_offset_y + py) * PAD_SIDE + dst_offset_x) * 4;
                                for out_px in padded[dst..dst + extent_x * 4].chunks_exact_mut(4) {
                                    out_px.copy_from_slice(&px);
                                }
                            }
                        }
                        9 => {
                            const SKIP: usize = BORDER as usize / 4;
                            const BLOCKS: usize = PAD_SIDE / 4;
                            let bx0 = SKIP + src_offset_x / 4;
                            let bx1 = bx0 + extent_x / 4;
                            let by0 = SKIP + src_offset_y / 4;
                            let by1 = by0 + extent_y / 4;
                            let stop_at = by1 * BLOCKS * 16;
                            let bc = decompress_chunk_prefix(parameter, data, methods, stop_at, &mut scratch.decomp)?;
                            decode_bc3_rect_into(bc, bx0, bx1, by0, by1, padded, dst_offset_x, dst_offset_y);
                        }
                        other => return Err(format!("unsupported tile codec {other}")),
                    }
                }
            }
        }
        let first_word = u32::from_ne_bytes([padded[0], padded[1], padded[2], padded[3]]);
        if padded
            .chunks_exact(4)
            .all(|pixel| u32::from_ne_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]) == first_word)
        {
            let px = [padded[0], padded[1], padded[2], padded[3]];
            let prev = if need_prev {
                PrevTile::Uniform(px)
            } else {
                PrevTile::None
            };
            return Ok((0, px.to_vec(), prev));
        }
        encode_bc3_into(padded, PAD_SIDE, &mut scratch.bc[..BC_TILE]);
        downsample_into(padded, PAD_SIDE, PAD_SIDE, &mut scratch.mip);
        let prev = if need_prev {
            extract_prev_tile(center, &scratch.mip)
        } else {
            PrevTile::None
        };
        encode_bc3_into(&scratch.mip, MIP_SIDE, &mut scratch.bc[BC_TILE..]);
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
            read_into: &mut dyn FnMut(&str, u64, &mut [u8]) -> std::result::Result<(), String>,
        ) -> std::result::Result<&CachedPage, String> {
            let key = (page_file, page_index);
            if !self.pages.contains_key(&key) {
                let page_start = u64::from(page_index)
                    .checked_mul(GTP_PAGE as u64)
                    .ok_or("page offset overflow")?;
                let table_rel: u32 = if page_index == 0 { GTP_HEADER as u32 } else { 0 };
                let table_offset = page_start
                    .checked_add(u64::from(table_rel))
                    .ok_or("page table overflow")?;
                let prefix_len = 4096_usize.min(GTP_PAGE - table_rel as usize);
                let mut prefix = vec![0_u8; prefix_len];
                read_into(name, table_offset, &mut prefix)?;
                let num = read_u32(&prefix, 0).ok_or("short page chunk table")? as usize;
                let table_bytes = num
                    .checked_mul(4)
                    .and_then(|n| n.checked_add(4))
                    .ok_or("page table overflow")?;
                let entries_end = u64::from(table_rel)
                    .checked_add(table_bytes as u64)
                    .ok_or("page table overflow")?;
                if entries_end > GTP_PAGE as u64 {
                    return Err("page chunk table exceeds page".to_string());
                }
                if table_bytes > prefix.len() {
                    let old_len = prefix.len();
                    prefix.resize(table_bytes, 0);
                    read_into(name, table_offset + old_len as u64, &mut prefix[old_len..])?;
                }
                let mut offsets = Vec::with_capacity(num);
                let mut strictly_inc = true;
                let mut prev = 0_u32;
                for i in 0..num {
                    let off = read_u32(&prefix, 4 + i * 4).ok_or("short chunk offset")?;
                    if i > 0 && off <= prev {
                        strictly_inc = false;
                    }
                    prev = off;
                    offsets.push(off);
                }
                let mut next_offsets = vec![GTP_PAGE as u32; num];
                if strictly_inc {
                    for i in 0..num.saturating_sub(1) {
                        next_offsets[i] = offsets[i + 1];
                    }
                }
                self.pages.insert(
                    key,
                    CachedPage {
                        entries_end: entries_end as u32,
                        offsets,
                        next_offsets,
                        prefix_start: table_rel,
                        prefix,
                    },
                );
            }
            self.pages.get(&key).ok_or_else(|| "cached page missing".to_string())
        }

        fn read_batch(
            &mut self,
            requests: &mut [(usize, u16, u16, u16)],
            page_files: &[u8],
            page_names: &mut [Option<String>],
            read_into: &mut dyn FnMut(&str, u64, &mut [u8]) -> std::result::Result<(), String>,
            out: &mut RawChunkStore,
        ) -> std::result::Result<(), String> {
            requests.sort_unstable_by_key(|&(_, pf, pi, ci)| (pf, pi, ci));
            let mut idx = 0;
            while idx < requests.len() {
                let (_, pf, pi, _) = requests[idx];
                let mut end = idx + 1;
                while end < requests.len() && requests[end].1 == pf && requests[end].2 == pi {
                    end += 1;
                }
                let slot = page_names
                    .get_mut(usize::from(pf))
                    .ok_or("page file index out of range")?;
                if slot.is_none() {
                    *slot = Some(page_name(page_files, pf).ok_or("page file index out of range")?);
                }
                let name = slot.as_deref().ok_or("page file index out of range")?;
                self.ensure_page(pf, pi, name, read_into)?;
                let page_start = u64::from(pi) * GTP_PAGE as u64;
                self.items_buf.clear();
                {
                    let page = self.pages.get(&(pf, pi)).ok_or("cached page missing")?;
                    for &(flat_index, _, _, chunk_index) in &requests[idx..end] {
                        let ci = usize::from(chunk_index);
                        let rel = *page.offsets.get(ci).ok_or("page chunk index out of range")?;
                        if rel < page.entries_end {
                            return Err("chunk offset inside table".to_string());
                        }
                        if u64::from(rel) + 12 > GTP_PAGE as u64 {
                            return Err("chunk header exceeds page".to_string());
                        }
                        let max_chunk_span = (12 + BC_TILE + BC_MIP) as u32;
                        let end_hint = page.next_offsets[ci]
                            .min(rel.saturating_add(max_chunk_span))
                            .max(rel + 12)
                            .min(GTP_PAGE as u32);
                        self.items_buf.push((flat_index, rel, end_hint));
                    }
                }
                self.items_buf.sort_unstable_by_key(|&(_, rel, _)| rel);
                const MAX_GAP: u32 = 32 * 1024;
                const MAX_SPAN: u32 = 256 * 1024;
                let mut j = 0;
                while j < self.items_buf.len() {
                    let span_start = self.items_buf[j].1;
                    let mut span_end = self.items_buf[j].2;
                    let mut k = j + 1;
                    while k < self.items_buf.len() {
                        let (_, next_rel, next_end) = self.items_buf[k];
                        let candidate_end = span_end.max(next_end);
                        if next_rel <= span_end.saturating_add(MAX_GAP)
                            && candidate_end.saturating_sub(span_start) <= MAX_SPAN
                        {
                            span_end = candidate_end;
                            k += 1;
                        } else {
                            break;
                        }
                    }
                    let span_len = (span_end - span_start) as usize;
                    let page = self.pages.get(&(pf, pi)).ok_or("cached page missing")?;
                    let prefix_end = page.prefix_start + page.prefix.len() as u32;
                    let in_prefix = span_start >= page.prefix_start && span_end <= prefix_end;
                    if !in_prefix {
                        self.io_buf.resize(span_len, 0);
                        read_into(name, page_start + u64::from(span_start), &mut self.io_buf)?;
                    }
                    for &(flat_index, rel, _) in &self.items_buf[j..k] {
                        let off = (rel - span_start) as usize;
                        let buf: &[u8] = if in_prefix {
                            let p_off = (span_start - page.prefix_start) as usize;
                            &page.prefix[p_off..p_off + span_len]
                        } else {
                            &self.io_buf[..span_len]
                        };
                        let codec = read_u32(buf, off).ok_or("short chunk header")?;
                        let parameter = read_u32(buf, off + 4).ok_or("short chunk header")?;
                        let size = read_u32(buf, off + 8).ok_or("short chunk header")? as usize;
                        let data_end = u64::from(rel)
                            .checked_add(12)
                            .and_then(|v| v.checked_add(size as u64))
                            .ok_or("chunk data overflow")?;
                        if data_end > GTP_PAGE as u64 {
                            return Err("chunk data exceeds page".to_string());
                        }
                        if off + 12 + size <= buf.len() {
                            out.push(flat_index, codec, parameter, &buf[off + 12..off + 12 + size]);
                        } else {
                            self.exact_buf.resize(size, 0);
                            read_into(name, page_start + u64::from(rel) + 12, &mut self.exact_buf)?;
                            out.push(flat_index, codec, parameter, &self.exact_buf);
                        }
                    }
                    j = k;
                }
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

    enum ChunkSource<'a> {
        PerChunk(&'a mut dyn FnMut(&str, u16, u16) -> std::result::Result<(u32, u32, Vec<u8>), String>),
        Ranges {
            read_into: &'a mut dyn FnMut(&str, u64, &mut [u8]) -> std::result::Result<(), String>,
            cache: GtpPageCache,
        },
    }

    impl ChunkSource<'_> {
        fn read_batch(
            &mut self,
            requests: &mut [(usize, u16, u16, u16)],
            page_files: &[u8],
            page_names: &mut [Option<String>],
            out: &mut RawChunkStore,
        ) -> std::result::Result<(), String> {
            match self {
                ChunkSource::PerChunk(read_chunk) => {
                    requests.sort_unstable_by_key(|&(_, pf, pi, ci)| (pf, pi, ci));
                    for &(flat_index, pf, pi, ci) in requests.iter() {
                        let slot = page_names
                            .get_mut(usize::from(pf))
                            .ok_or("page file index out of range")?;
                        if slot.is_none() {
                            *slot = Some(page_name(page_files, pf).ok_or("page file index out of range")?);
                        }
                        let name = slot.as_deref().ok_or("page file index out of range")?;
                        let (codec, parameter, data) = read_chunk(name, pi, ci)?;
                        out.push(flat_index, codec, parameter, &data);
                    }
                    out.finish();
                    Ok(())
                }
                ChunkSource::Ranges { read_into, cache } => {
                    cache.read_batch(requests, page_files, page_names, *read_into, out)
                }
            }
        }

        fn clear_cache(&mut self) {
            if let ChunkSource::Ranges { cache, .. } = self {
                cache.pages.clear();
                cache.pages.shrink_to_fit();
                cache.io_buf = Vec::new();
                cache.items_buf = Vec::new();
                cache.exact_buf = Vec::new();
            }
        }
    }

    fn validate_flat_request(
        flat_index: usize,
        flat: &[u8],
        packed: &[u32],
        page_files: &[u8],
    ) -> std::result::Result<(usize, u16, u16, u16), String> {
        let entry = flat
            .get(flat_index * FLAT_TILE..flat_index * FLAT_TILE + FLAT_TILE)
            .ok_or("flat tile index out of range")?;
        let page_file = read_u16(entry, 0).ok_or("short flat tile entry")?;
        let page_index = read_u16(entry, 2).ok_or("short flat tile entry")?;
        let chunk_index = read_u16(entry, 4).ok_or("short flat tile entry")?;
        let packed_index =
            usize::try_from(read_u32(entry, 8).ok_or("short flat tile entry")?).map_err(|_| "packed index overflow")?;
        let packed_id = *packed.get(packed_index).ok_or("packed tile index out of range")?;
        if packed_id & 0xf >= LAYERS || ((packed_id >> 4) & 0xf) >= MAX_LEVELS {
            return Err("packed tile id is invalid".to_string());
        }
        let page_entry = page_files
            .get(usize::from(page_file) * PAGE_FILE..usize::from(page_file) * PAGE_FILE + PAGE_FILE)
            .ok_or("page file index out of range")?;
        let num_pages = read_u32(page_entry, 512).ok_or("short page file entry")?;
        if u32::from(page_index) >= num_pages {
            return Err("page index out of range".to_string());
        }
        Ok((flat_index, page_file, page_index, chunk_index))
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
    ) -> std::result::Result<(), String> {
        #[derive(Clone, Copy)]
        enum QuadSrc<'a> {
            Missing,
            Generated(&'a PrevTile),
            Chunk(u32, u32, &'a [u8]),
        }
        let mut quads = [QuadSrc::Missing; 4];
        let mut present_count = 0_usize;
        let mut first_existing = 0_usize;
        for dy in 0..2_u32 {
            for dx in 0..2_u32 {
                let px = x * 2 + dx;
                let py = y * 2 + dy;
                let q = (dy * 2 + dx) as usize;
                if px >= prev_w || py >= prev_h {
                    continue;
                }
                let cell = (layer + (px + py * prev_w) * LAYERS) as usize;
                let prev_slot = prev_gen_idx.get(cell).copied().unwrap_or(NO_TILE);
                let src = if prev_slot != NO_TILE {
                    QuadSrc::Generated(&prev_tiles[prev_slot as usize])
                } else {
                    let prev_index = prev_grid[cell];
                    if prev_index == NO_TILE || (prev_index & OTHER_LEVEL) != 0 {
                        QuadSrc::Missing
                    } else {
                        let (codec, param, data) = raw_chunks
                            .get(prev_index as usize)
                            .ok_or("missing source quadrant chunk")?;
                        QuadSrc::Chunk(codec, param, data)
                    }
                };
                if !matches!(src, QuadSrc::Missing) {
                    if present_count == 0 {
                        first_existing = q;
                    }
                    present_count += 1;
                }
                quads[q] = src;
            }
        }
        let need_edges = present_count < 4;
        let mut edges_arr = if need_edges {
            Some([TileEdges::new(), TileEdges::new(), TileEdges::new(), TileEdges::new()])
        } else {
            None
        };
        for dy in 0..2_usize {
            for dx in 0..2_usize {
                let q = dy * 2 + dx;
                let edges = edges_arr.as_mut().map(|arr| &mut arr[q]);
                match quads[q] {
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
            for dy in 0..2_u32 {
                for dx in 0..2_u32 {
                    let q = (dy * 2 + dx) as usize;
                    if !matches!(quads[q], QuadSrc::Missing) {
                        continue;
                    }
                    let sx = first_existing as u32 % 2;
                    let sy = first_existing as u32 / 2;
                    let want_x = if dx == 0 { 1 } else { 0 };
                    let want_y = if dy == 0 { 1 } else { 0 };
                    let (sdx, sdy) = if !matches!(quads[(sy * 2 + want_x) as usize], QuadSrc::Missing) {
                        (want_x, sy)
                    } else if !matches!(quads[(want_y * 2 + sx) as usize], QuadSrc::Missing) {
                        (sx, want_y)
                    } else {
                        (sx, sy)
                    };
                    let sq = (sdy * 2 + sdx) as usize;
                    fill_missing_quadrant(raw, dx as usize, dy as usize, &edges_arr[sq], dx != sdx, dy != sdy);
                }
            }
        }
        Ok(())
    }

    fn extend_u32_le(file: &mut Vec<u8>, words: &[u32]) {
        let start = file.len();
        file.resize(start + words.len() * 4, 0);
        for (dst, &word) in file[start..].chunks_exact_mut(4).zip(words) {
            dst.copy_from_slice(&word.to_le_bytes());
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
        pub fn run_shard(
            &self,
            start: usize,
            end: usize,
            scratch: &mut WorkerScratch,
        ) -> std::result::Result<Vec<Vec<u8>>, String> {
            let order_slice = &self.work_order[start..end];
            let mut local = Vec::with_capacity(order_slice.len());
            for &orig_i in order_slice {
                let (layer, x, y) = self.new_tiles[orig_i];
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
        thread_count: usize,
        need_prev: bool,
    }

    impl LevelPass2 {
        /// Number of tiles to encode at this level.
        #[must_use]
        pub fn tile_count(&self) -> usize {
            self.new_tiles.len()
        }

        /// Recommended parallelism for this level.
        #[must_use]
        pub fn thread_count(&self) -> usize {
            self.thread_count
        }

        /// Pads, BC3-encodes, and LZ4-compresses `work_order[start..end]` using `scratch`.
        pub fn run_shard(
            &self,
            start: usize,
            end: usize,
            scratch: &mut WorkerScratch,
        ) -> std::result::Result<Vec<EncodedTile>, String> {
            let order_slice = &self.work_order[start..end];
            let mut local = Vec::with_capacity(order_slice.len());
            for &orig_i in order_slice {
                let (layer, x, y) = self.new_tiles[orig_i];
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
        ) -> std::result::Result<Self, String> {
            if placement.is_empty()
                || width < height
                || width % height != 0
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
                .and_then(|count| count.checked_add(1))
                .ok_or("bad level count")?;
            if level_count > MAX_LEVELS as usize {
                return Err("too many levels".to_string());
            }
            let mut levels: Vec<Vec<u32>> = Vec::with_capacity(level_count);
            for level in 0..level_count {
                let shift = u32::try_from(level).map_err(|_| "level overflow")?;
                let count = (width >> shift)
                    .checked_mul(height >> shift)
                    .and_then(|tiles| tiles.checked_mul(LAYERS))
                    .and_then(|cells| usize::try_from(cells).ok())
                    .ok_or("grid too large")?;
                levels.push(vec![NO_TILE; count]);
            }
            let (mut flat_capacity, mut packed_capacity, mut page_capacity, mut texture_capacity) =
                (0_usize, 0_usize, 0_usize, 0_usize);
            for &(source_index, _, _) in placement {
                let source = sources.get(source_index).ok_or("bad source index")?;
                flat_capacity = flat_capacity.saturating_add(source.flat_tiles.len());
                packed_capacity = packed_capacity.saturating_add(source.packed_tiles.len());
                page_capacity = page_capacity.saturating_add(source.page_files.len());
                texture_capacity = texture_capacity
                    .saturating_add(source.textures.iter().map(|texture| texture.node.len()).sum::<usize>());
            }
            let mip_headroom = 2048_usize;
            let mut flat: Vec<u8> = Vec::with_capacity(flat_capacity.saturating_add(mip_headroom * FLAT_TILE));
            let mut packed: Vec<u32> = Vec::with_capacity(packed_capacity.saturating_add(mip_headroom));
            let mut page_files: Vec<u8> = Vec::with_capacity(page_capacity.saturating_add(PAGE_FILE));
            let mut codecs: Vec<Codec> = Vec::new();
            let mut textures: Vec<u8> = Vec::with_capacity(texture_capacity);

            for &(source_index, x, y) in placement {
                let source = sources.get(source_index).ok_or("bad source index")?;
                if x.checked_add(source.width).is_none_or(|end| end > width)
                    || y.checked_add(source.height).is_none_or(|end| end > height)
                    || source.height == 0
                    || x % source.height != 0
                    || y % source.height != 0
                {
                    return Err("invalid placement".to_string());
                }
                if first.layers != source.layers {
                    return Err("layer layout mismatch".to_string());
                }
                let page_offset =
                    u16::try_from(page_files.len() / PAGE_FILE).map_err(|_| "too many source page files")?;
                page_files.extend_from_slice(&source.page_files);
                let flat_offset = u32::try_from(flat.len() / FLAT_TILE).map_err(|_| "too many flat tiles")?;
                if flat_offset >= OTHER_LEVEL {
                    return Err("flat tile index exceeds 31 bits".to_string());
                }
                let packed_offset = u32::try_from(packed.len()).map_err(|_| "too many packed tiles")?;
                let flat_start = flat.len();
                flat.extend_from_slice(&source.flat_tiles);
                for dst in flat[flat_start..].chunks_exact_mut(FLAT_TILE) {
                    let page_file = u16::from_le_bytes([dst[0], dst[1]])
                        .checked_add(page_offset)
                        .ok_or("page file index overflow")?;
                    dst[0..2].copy_from_slice(&page_file.to_le_bytes());
                    let packed_index = u32::from_le_bytes([dst[8], dst[9], dst[10], dst[11]])
                        .checked_add(packed_offset)
                        .ok_or("packed tile index overflow")?;
                    dst[8..12].copy_from_slice(&packed_index.to_le_bytes());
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
                    packed.push(layer | (level << 4) | (ny << 8) | (nx << 20));
                }
                let source_flat_count =
                    u32::try_from(source.flat_tiles.len() / FLAT_TILE).map_err(|_| "too many flat tiles")?;
                if flat_offset
                    .checked_add(source_flat_count)
                    .is_none_or(|end| end >= OTHER_LEVEL)
                {
                    return Err("flat tile index overflow".to_string());
                }
                for (level, source_tiles) in source.levels.iter().enumerate() {
                    if level >= level_count {
                        return Err("source has too many levels".to_string());
                    }
                    let shift = u32::try_from(level).map_err(|_| "level overflow")?;
                    let sw = (source.width >> shift) as usize;
                    let sh = (source.height >> shift) as usize;
                    let dx = (x >> shift) as usize;
                    let dy = (y >> shift) as usize;
                    let dw = (width >> shift) as usize;
                    let src_row_len = sw * LAYERS as usize;
                    let dst_row_len = dw * LAYERS as usize;
                    let dst_start_col = dx * LAYERS as usize;
                    let dst_grid = levels.get_mut(level).ok_or("level out of range")?;
                    if source_tiles.len() < sh * src_row_len || (dy + sh) * dst_row_len > dst_grid.len() {
                        return Err("source tile index out of range".to_string());
                    }
                    for yy in 0..sh {
                        let src_row = &source_tiles[yy * src_row_len..(yy + 1) * src_row_len];
                        let dst_base = (dy + yy) * dst_row_len + dst_start_col;
                        let dst_row = &mut dst_grid[dst_base..dst_base + src_row_len];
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
                for codec in &source.codecs {
                    if !codecs.contains(codec) {
                        codecs.push(Codec {
                            id: codec.id,
                            kind: codec.kind,
                            settings: codec.settings.clone(),
                        });
                    }
                }
                for texture in &source.textures {
                    let start = textures.len();
                    textures.extend_from_slice(&texture.node);
                    let col_at = start + texture.column;
                    let old_x = u32::from_le_bytes(textures[col_at..col_at + 4].try_into().unwrap());
                    textures[col_at..col_at + 4]
                        .copy_from_slice(&old_x.wrapping_add(x.wrapping_mul(PIXELS)).to_le_bytes());
                    let row_at = start + texture.row;
                    let old_y = u32::from_le_bytes(textures[row_at..row_at + 4].try_into().unwrap());
                    textures[row_at..row_at + 4]
                        .copy_from_slice(&old_y.wrapping_add(y.wrapping_mul(PIXELS)).to_le_bytes());
                }
            }

            let num_page_files = page_files.len() / PAGE_FILE;
            let generated_page_index = u16::try_from(num_page_files)
                .ok()
                .filter(|&index| index < u16::MAX)
                .ok_or("too many source page files for a generated page")?;
            let generated_page_name = format!("VTFL2D_{merge_id}_Mips.gtp");
            let gtp = GtpWriter::new(merge_id);
            let page_names = vec![None; num_page_files];
            let methods = resolve_codec_methods(&codecs);
            let mut layer_data_types = [0_u32; LAYERS as usize];
            for layer in 0..LAYERS as usize {
                layer_data_types[layer] = u32::from_le_bytes(
                    first
                        .layers
                        .get(layer * 8..layer * 8 + 4)
                        .ok_or("layer data type out of range")?
                        .try_into()
                        .map_err(|_| "layer data type size")?,
                );
            }
            Ok(Self {
                first,
                width,
                height,
                level_count,
                levels,
                flat,
                packed,
                page_files,
                codecs,
                textures,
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

        /// Scans `level` and reads needed source chunks with coalesced range reads.
        pub fn prepare_level(
            &mut self,
            level: usize,
            read_into: &mut dyn FnMut(&str, u64, &mut [u8]) -> std::result::Result<(), String>,
        ) -> std::result::Result<Option<LevelPass1>, String> {
            let page_cache = std::mem::replace(&mut self.page_cache, GtpPageCache::new());
            let mut source = ChunkSource::Ranges {
                read_into,
                cache: page_cache,
            };
            let res = self.prepare_level_with_source(level, &mut source);
            if let ChunkSource::Ranges { cache, .. } = source {
                self.page_cache = cache;
            }
            res
        }

        fn prepare_level_with_source(
            &mut self,
            level: usize,
            chunk_source: &mut ChunkSource<'_>,
        ) -> std::result::Result<Option<LevelPass1>, String> {
            let lw = self.width >> level;
            let lh = self.height >> level;
            let prev_w = self.width >> (level - 1);
            let prev_h = self.height >> (level - 1);
            let mut new_tiles: Vec<(u32, u32, u32)> = Vec::new();
            let mut needed_seen: HashSet<usize> = HashSet::new();
            let mut needed_requests: Vec<(usize, u16, u16, u16)> = Vec::new();

            {
                let curr_grid = &self.levels[level];
                let prev_grid = &self.levels[level - 1];
                let has_prev_gen = !self.prev_gen_idx.is_empty();
                for y in 0..lh {
                    for x in 0..lw {
                        for layer in 0..LAYERS {
                            let index = (layer + (x + y * lw) * LAYERS) as usize;
                            if curr_grid[index] != NO_TILE {
                                continue;
                            }
                            let mut has_data = false;
                            for dy in 0..2_u32 {
                                for dx in 0..2_u32 {
                                    let px = x * 2 + dx;
                                    let py = y * 2 + dy;
                                    if px >= prev_w || py >= prev_h {
                                        continue;
                                    }
                                    let pcell = (layer + (px + py * prev_w) * LAYERS) as usize;
                                    if has_prev_gen && self.prev_gen_idx[pcell] != NO_TILE {
                                        has_data = true;
                                    } else {
                                        let prev_index = prev_grid[pcell];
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
                        for dx in -1_i32..=1 {
                            if dx == 0 && dy == 0 {
                                continue;
                            }
                            let nx = x as i32 + dx;
                            let ny = y as i32 + dy;
                            if nx < 0 || ny < 0 || nx >= lw as i32 || ny >= lh as i32 {
                                continue;
                            }
                            let idx = (layer + (nx as u32 + ny as u32 * lw) * LAYERS) as usize;
                            let flat_idx = curr_grid[idx];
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
            }

            if new_tiles.is_empty() {
                self.prev_gen_idx.clear();
                self.prev_tiles.clear();
                return Ok(None);
            }

            self.raw_chunks.clear();
            if !needed_requests.is_empty() {
                chunk_source.read_batch(
                    &mut needed_requests,
                    &self.page_files,
                    &mut self.page_names,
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
                        i += thread_count;
                    }
                }
            }
            let mut curr_gen_idx = vec![NO_TILE; self.levels[level].len()];
            for (slot, &orig_i) in work_order.iter().enumerate() {
                let (layer, x, y) = new_tiles[orig_i];
                curr_gen_idx[(layer + (x + y * lw) * LAYERS) as usize] = slot as u32;
            }

            Ok(Some(LevelPass1 {
                lw,
                lh,
                prev_w,
                prev_h,
                prev_grid: std::mem::take(&mut self.levels[level - 1]),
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
            self.levels[level - 1] = pass1.prev_grid;
            drop(pass1.prev_tiles);
            drop(pass1.prev_gen_idx);
            LevelPass2 {
                lw: pass1.lw,
                lh: pass1.lh,
                curr_grid: std::mem::take(&mut self.levels[level]),
                curr_gen_idx: pass1.curr_gen_idx,
                curr_tiles,
                raw_chunks: pass1.raw_chunks,
                methods: pass1.methods,
                new_tiles: pass1.new_tiles,
                work_order: pass1.work_order,
                thread_count: pass1.thread_count,
                need_prev: level + 1 < self.level_count,
            }
        }

        /// Commits Pass 2 encoded batches in deterministic order into the generated GTP and grid.
        pub fn commit_level(
            &mut self,
            level: usize,
            pass2: LevelPass2,
            batches: Vec<Vec<EncodedTile>>,
        ) -> std::result::Result<(), String> {
            self.levels[level] = pass2.curr_grid;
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
                vec![NO_TILE; self.levels[level].len()]
            } else {
                Vec::new()
            };
            for batch in batches {
                for item in batch {
                    encoded_by_orig[item.orig_i] = Some((item.codec, item.data));
                    if pass2.need_prev {
                        next_prev_tiles[item.orig_i] = item.prev;
                    }
                }
            }
            let lw = pass2.lw;
            for (orig_i, ((layer, x, y), item)) in pass2.new_tiles.into_iter().zip(encoded_by_orig).enumerate() {
                let (codec, data) = item.ok_or("missing encoded tile")?;
                let li = layer as usize;
                let data_type = self.layer_data_types[li];
                let parameter = if codec == 0 {
                    if let Some(id) = self.cached_uniform_param[li] {
                        id
                    } else {
                        let id = ensure_uniform_codec(&mut self.codecs, data_type)?;
                        self.cached_uniform_param[li] = Some(id);
                        id
                    }
                } else if let Some(id) = self.cached_lz4_param[li] {
                    id
                } else {
                    let id = ensure_lz4_bc_codec(&mut self.codecs, data_type)?;
                    self.cached_lz4_param[li] = Some(id);
                    id
                };
                let (page, chunk) = self.gtp.add(codec, parameter, &data)?;
                let packed_index = u32::try_from(self.packed.len()).map_err(|_| "too many packed tiles")?;
                self.packed
                    .push(layer | (u32::try_from(level).map_err(|_| "level overflow")? << 4) | (y << 8) | (x << 20));
                let flat_index = u32::try_from(self.flat.len() / FLAT_TILE).map_err(|_| "too many flat tiles")?;
                if flat_index >= OTHER_LEVEL {
                    return Err("flat tile index exceeds 31 bits".to_string());
                }
                self.flat.extend_from_slice(&self.generated_page_index.to_le_bytes());
                self.flat.extend_from_slice(&page.to_le_bytes());
                self.flat.extend_from_slice(&chunk.to_le_bytes());
                self.flat.extend_from_slice(&1_u16.to_le_bytes());
                self.flat.extend_from_slice(&packed_index.to_le_bytes());
                let tile_index = (layer + (x + y * lw) * LAYERS) as usize;
                self.levels[level][tile_index] = flat_index;
                if pass2.need_prev {
                    next_prev_gen_idx[tile_index] = orig_i as u32;
                }
                self.generated_tiles += 1;
            }
            self.prev_gen_idx = next_prev_gen_idx;
            self.prev_tiles = next_prev_tiles;
            Ok(())
        }

        /// Serializes the merged GTS and generated mip page file.
        pub fn finish(self) -> std::result::Result<Output, String> {
            let merged = self.finish_raw()?;
            Ok(Output {
                gts: merged.gts,
                generated_page: merged.generated_page_name.map(|name| (name, merged.generated_pages)),
                generated_tiles: merged.generated_tiles,
            })
        }

        fn finish_raw(mut self) -> std::result::Result<Merged2D, String> {
            drop(self.prev_gen_idx);
            drop(self.prev_tiles);
            drop(self.raw_chunks);
            drop(self.page_cache);

            let generated_page_name = if self.gtp.pages.is_empty() {
                None
            } else {
                let bytes = self.gtp.write();
                let page_count = u32::try_from(self.gtp.pages.len()).map_err(|_| "too many generated pages")?;
                self.page_files
                    .extend_from_slice(&page_entry(&self.generated_page_name, page_count, self.gtp.guid));
                Some((self.generated_page_name, bytes))
            };
            drop(self.gtp);
            let (generated_page_name, generated_pages) = match generated_page_name {
                Some((name, bytes)) => (Some(name), bytes),
                None => (None, Vec::new()),
            };
            let atlas =
                parent(*b"ATLS", &parent(*b"TXTS", &self.textures).unwrap()).map_err(|error| error.to_string())?;
            drop(self.textures);
            let meta =
                parent(*b"META", &[atlas, self.first.about.clone()].concat()).map_err(|error| error.to_string())?;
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
    fn merge_2d_with_source(
        sources: &[Source],
        placement: &[(usize, u32, u32)],
        width: u32,
        height: u32,
        merge_id: u64,
        chunk_source: &mut ChunkSource<'_>,
    ) -> std::result::Result<Merged2D, String> {
        let max_threads = std::thread::available_parallelism()
            .map(std::num::NonZeroUsize::get)
            .unwrap_or(1)
            .min(12);
        let mut merger = BinMerger::new(sources, placement, width, height, merge_id, max_threads)?;
        let mut scratches: Vec<WorkerScratch> = Vec::new();
        for level in 1..merger.level_count() {
            let Some(pass1) = merger.prepare_level_with_source(level, chunk_source)? else {
                continue;
            };
            let n = pass1.tile_count();
            let thread_count = pass1.thread_count();
            while scratches.len() < thread_count {
                scratches.push(WorkerScratch::new());
            }
            let curr_tiles = if thread_count == 1 {
                pass1.run_shard(0, n, &mut scratches[0])?
            } else {
                let chunk_tiles = n.div_ceil(thread_count);
                let pass1_ref = &pass1;
                std::thread::scope(|scope| {
                    let (first_scratch, rest_scratches) = scratches[..thread_count].split_first_mut().unwrap();
                    let mut handles = Vec::with_capacity(rest_scratches.len());
                    for (idx, scratch) in rest_scratches.iter_mut().enumerate() {
                        let start = (idx + 1) * chunk_tiles;
                        if start >= n {
                            break;
                        }
                        let end = (start + chunk_tiles).min(n);
                        handles.push(scope.spawn(move || pass1_ref.run_shard(start, end, scratch)));
                    }
                    let mut all = Vec::with_capacity(n);
                    all.extend(pass1_ref.run_shard(0, chunk_tiles.min(n), first_scratch)?);
                    for handle in handles {
                        all.extend(handle.join().expect("tile generator panicked")?);
                    }
                    Ok::<_, String>(all)
                })?
            };
            let pass2 = merger.start_pass2(level, pass1, curr_tiles);
            let batches = if thread_count == 1 {
                vec![pass2.run_shard(0, n, &mut scratches[0])?]
            } else {
                let chunk_tiles = n.div_ceil(thread_count);
                let pass2_ref = &pass2;
                std::thread::scope(|scope| {
                    let (first_scratch, rest_scratches) = scratches[..thread_count].split_first_mut().unwrap();
                    let mut handles = Vec::with_capacity(rest_scratches.len());
                    for (idx, scratch) in rest_scratches.iter_mut().enumerate() {
                        let start = (idx + 1) * chunk_tiles;
                        if start >= n {
                            break;
                        }
                        let end = (start + chunk_tiles).min(n);
                        handles.push(scope.spawn(move || pass2_ref.run_shard(start, end, scratch)));
                    }
                    let mut all = Vec::with_capacity(handles.len() + 1);
                    all.push(pass2_ref.run_shard(0, chunk_tiles.min(n), first_scratch)?);
                    for handle in handles {
                        all.push(handle.join().expect("tile encoder panicked")?);
                    }
                    Ok::<_, String>(all)
                })?
            };
            merger.commit_level(level, pass2, batches)?;
        }
        drop(scratches);
        chunk_source.clear_cache();
        merger.finish_raw()
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "decode/write helpers take one argument per format field"
    )]
    fn merge_2d_reader(
        sources: &[Source],
        placement: &[(usize, u32, u32)],
        width: u32,
        height: u32,
        merge_id: u64,
        read_chunk: &mut dyn FnMut(&str, u16, u16) -> std::result::Result<(u32, u32, Vec<u8>), String>,
    ) -> std::result::Result<Merged2D, String> {
        let mut source = ChunkSource::PerChunk(read_chunk);
        merge_2d_with_source(sources, placement, width, height, merge_id, &mut source)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "2D merge helpers take one argument per placement field"
    )]
    fn merge_2d(
        sources: &[Source],
        placement: &[(usize, u32, u32)],
        width: u32,
        height: u32,
        merge_id: u64,
        input_pages: &HashMap<String, Vec<u8>>,
    ) -> std::result::Result<Merged2D, String> {
        let mut read_chunk = |name: &str, page: u16, chunk: u16| {
            let file = input_pages
                .get(name)
                .ok_or_else(|| format!("missing page file '{name}'"))?;
            read_gtp_chunk(file, page, chunk).ok_or_else(|| "page chunk index out of range".to_string())
        };
        merge_2d_reader(sources, placement, width, height, merge_id, &mut read_chunk)
    }

    /// Merges one planned bin, reading only needed page chunks on demand.
    #[allow(
        clippy::too_many_arguments,
        reason = "2D merge helpers take one argument per placement field"
    )]
    pub fn merge_bin(
        sources: &[Source],
        members: &[(usize, u32, u32)],
        width: u32,
        height: u32,
        merge_id: u64,
        mut read_chunk: impl FnMut(&str, u16, u16) -> std::result::Result<(u32, u32, Vec<u8>), String>,
    ) -> std::result::Result<Output, String> {
        let mut reader = |name: &str, page: u16, chunk: u16| read_chunk(name, page, chunk);
        let merged = merge_2d_reader(sources, members, width, height, merge_id, &mut reader)?;
        Ok(Output {
            gts: merged.gts,
            generated_page: merged.generated_page_name.map(|name| (name, merged.generated_pages)),
            generated_tiles: merged.generated_tiles,
        })
    }

    /// Merges one planned bin using cached GTP page tables and coalesced byte-range reads.
    #[allow(
        clippy::too_many_arguments,
        reason = "2D merge helpers take one argument per placement field"
    )]
    pub fn merge_bin_ranges(
        sources: &[Source],
        members: &[(usize, u32, u32)],
        width: u32,
        height: u32,
        merge_id: u64,
        mut read_into: impl FnMut(&str, u64, &mut [u8]) -> std::result::Result<(), String>,
    ) -> std::result::Result<Output, String> {
        let mut reader = |name: &str, offset: u64, buf: &mut [u8]| read_into(name, offset, buf);
        let mut source = ChunkSource::Ranges {
            read_into: &mut reader,
            cache: GtpPageCache::new(),
        };
        let merged = merge_2d_with_source(sources, members, width, height, merge_id, &mut source)?;
        Ok(Output {
            gts: merged.gts,
            generated_page: merged.generated_page_name.map(|name| (name, merged.generated_pages)),
            generated_tiles: merged.generated_tiles,
        })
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
        guid: &Vec<u8>,
    ) -> std::result::Result<Vec<u8>, String> {
        let level_bytes: usize = levels.iter().map(|t| t.len() * 4).sum();
        let codec_settings_bytes: usize = codecs.iter().map(|c| c.settings.len()).sum();
        let total_size = HEADER
            + layers.len()
            + level_bytes
            + levels.len() * 16
            + codec_settings_bytes
            + codecs.len() * CODEC
            + page_files.len()
            + meta.len()
            + 12
            + packed.len() * 4
            + flat.len();
        let mut file = Vec::with_capacity(total_size);
        file.resize(HEADER, 0);
        let mut out = Writer { file };
        let tile = [TILE.to_le_bytes(), TILE.to_le_bytes(), BORDER.to_le_bytes()].concat();
        let magic = [MAGIC.to_le_bytes(), VERSION.to_le_bytes()].concat();
        let page_size = PAGE_SIZE.to_le_bytes();
        out.set(0, &magic).map_err(|error| error.to_string())?;
        out.set(at::GUID, guid).map_err(|error| error.to_string())?;
        out.set(at::TILE_SIZE, &tile).map_err(|error| error.to_string())?;
        out.set(at::PAGE_SIZE, &page_size).map_err(|error| error.to_string())?;
        out.list(at::LAYERS, 8, layers).map_err(|error| error.to_string())?;
        let mut level_table = Vec::with_capacity(levels.len() * 16);
        for (level, tiles) in levels.iter().enumerate() {
            let shift = u32::try_from(level).map_err(|_| "level overflow")?;
            let offset = out.file.len() as u64;
            extend_u32_le(&mut out.file, tiles);
            level_table.extend_from_slice(&(width >> shift).to_le_bytes());
            level_table.extend_from_slice(&(height >> shift).to_le_bytes());
            level_table.extend_from_slice(&offset.to_le_bytes());
        }
        out.list(at::LEVELS, 16, &level_table)
            .map_err(|error| error.to_string())?;
        let mut codec_table = Vec::with_capacity(codecs.len() * CODEC);
        for codec in codecs {
            let offset = out.file.len() as u64;
            out.file.extend_from_slice(&codec.settings);
            let settings_len = count(codec.settings.len()).map_err(|error| error.to_string())?;
            codec_table.extend_from_slice(&codec.id.to_le_bytes());
            codec_table.extend_from_slice(&codec.kind.to_le_bytes());
            codec_table.extend_from_slice(&settings_len.to_le_bytes());
            codec_table.extend_from_slice(&offset.to_le_bytes());
        }
        out.list(at::CODECS, CODEC, &codec_table)
            .map_err(|error| error.to_string())?;
        out.list(at::PAGE_FILES, PAGE_FILE, page_files)
            .map_err(|error| error.to_string())?;
        out.list(at::META, 1, meta).map_err(|error| error.to_string())?;
        let thumbnails = out.append([0; 12]);
        out.set(at::THUMBNAILS, &thumbnails.to_le_bytes())
            .map_err(|error| error.to_string())?;
        let packed_entries = count(packed.len()).map_err(|error| error.to_string())?;
        let packed_offset = out.file.len() as u64;
        extend_u32_le(&mut out.file, packed);
        out.set(at::PACKED_TILES, &packed_entries.to_le_bytes())
            .map_err(|error| error.to_string())?;
        out.set(at::PACKED_TILES + 4, &packed_offset.to_le_bytes())
            .map_err(|error| error.to_string())?;
        out.list(at::FLAT_TILES, FLAT_TILE, flat)
            .map_err(|error| error.to_string())?;
        Ok(out.file)
    }

    #[cfg(test)]
    #[test]
    #[ignore = "SE-style 2D merge prototype; run with --ignored --nocapture"]
    fn se2d_fixture_roundtrip() {
        let mut sample_pixels = vec![0_u8; PAD_SIDE * PAD_SIDE * 4];
        for y in 0..PAD_SIDE {
            for x in 0..PAD_SIDE {
                let at = (y * PAD_SIDE + x) * 4;
                sample_pixels[at] = (x * 2) as u8;
                sample_pixels[at + 1] = (y * 2) as u8;
                sample_pixels[at + 2] = ((x + y) % 255) as u8;
                sample_pixels[at + 3] = 255;
            }
        }
        let roundtrip = decode_bc3(&encode_bc3(&sample_pixels, PAD_SIDE), PAD_SIDE);
        let rt_mse: f64 = sample_pixels
            .iter()
            .zip(&roundtrip)
            .map(|(a, b)| f64::from(a.abs_diff(*b)))
            .sum::<f64>()
            / sample_pixels.len() as f64;
        println!("BC3 roundtrip mean abs diff={rt_mse:.3}");
        let fixtures = vec![
            make_fixture(0, 32, 16, "a"),
            make_fixture(1, 16, 8, "b"),
            make_fixture(2, 32, 8, "c"),
            make_fixture(3, 32, 16, "d"),
        ];
        let mut source_pages: Vec<HashMap<String, Vec<u8>>> = Vec::new();
        let mut input_pages: HashMap<String, Vec<u8>> = HashMap::new();
        let mut sources = Vec::new();
        for fixture in &fixtures {
            sources.push(open_bytes(&fixture.gts).unwrap());
            source_pages.push(fixture.pages.clone());
            for (name, bytes) in &fixture.pages {
                input_pages.insert(name.clone(), bytes.clone());
            }
        }
        assert_eq!(sources.len(), 4);
        let placement = [(0_usize, 0_u32, 0_u32), (1, 32, 0), (2, 32, 8), (3, 0, 16)];
        let merged = merge_2d(&sources, &placement, 64, 32, 1, &input_pages).unwrap();
        let mut merged_pages = input_pages.clone();
        let generated_name = merged
            .generated_page_name
            .clone()
            .unwrap_or_else(|| MIPS_NAME.to_string());
        merged_pages.insert(generated_name, merged.generated_pages.clone());
        println!(
            "merged gts={} bytes generated_tiles={} generated_pages={} bytes",
            merged.gts.len(),
            merged.generated_tiles,
            merged.generated_pages.len()
        );
        assert!(merged.generated_tiles > 0);
        assert!(!merged.generated_pages.is_empty());

        let parsed = open_bytes(&merged.gts).unwrap();
        assert_eq!((parsed.width, parsed.height), (64, 32));
        assert_eq!(parsed.levels.len(), 6);
        assert_eq!(parsed.names().count(), 4);
        if let Some(name) = &merged.generated_page_name {
            let entry_index = parsed.page_files.len() / PAGE_FILE - 1;
            let entry = &parsed.page_files[entry_index * PAGE_FILE..entry_index * PAGE_FILE + PAGE_FILE];
            assert_eq!(&entry[516..532], &merged.generated_pages[8..24]);
            let other = merge_2d(&sources, &placement, 64, 32, 2, &input_pages).unwrap();
            assert_ne!(other.generated_page_name.as_deref(), Some(name.as_str()));
            assert_ne!(&other.generated_pages[8..24], &merged.generated_pages[8..24]);
        }

        let mut merged_cache: HashMap<usize, TilePixels> = HashMap::new();
        let mut orig_caches: Vec<HashMap<usize, TilePixels>> = (0..sources.len()).map(|_| HashMap::new()).collect();

        // Every original tile must remain pixel-identical at its placed position.
        for &(source_index, x, y) in &placement {
            let source = &sources[source_index];
            for (level, source_tiles) in source.levels.iter().enumerate() {
                let sw = source.width >> level;
                let sh = source.height >> level;
                let dx = x >> level;
                let dy = y >> level;
                let dw = 64 >> level;
                for yy in 0..sh {
                    for xx in 0..sw {
                        for layer in 0..LAYERS {
                            let from = source_tiles[(layer + (xx + yy * sw) * LAYERS) as usize];
                            if from == NO_TILE {
                                continue;
                            }
                            let original = decode_flat_tile(
                                from as usize,
                                &source.flat_tiles,
                                &source.packed_tiles,
                                &source.page_files,
                                &source.codecs,
                                &source_pages[source_index],
                                &mut orig_caches[source_index],
                            )
                            .unwrap();
                            let merged_index =
                                parsed.levels[level][(layer + ((dx + xx) + (dy + yy) * dw) * LAYERS) as usize];
                            let kept = decode_flat_tile(
                                merged_index as usize,
                                &parsed.flat_tiles,
                                &parsed.packed_tiles,
                                &parsed.page_files,
                                &parsed.codecs,
                                &merged_pages,
                                &mut merged_cache,
                            )
                            .unwrap();
                            assert_eq!(original, kept, "original tile changed at level {level}");
                        }
                    }
                }
            }
        }

        // Every non-empty tile's flat entry must point at its own packed tile ID.
        for level in 0..parsed.levels.len() {
            let lw = parsed.width >> level;
            let lh = parsed.height >> level;
            for y in 0..lh {
                for x in 0..lw {
                    for layer in 0..LAYERS {
                        let flat_index = parsed.levels[level][(layer + (x + y * lw) * LAYERS) as usize];
                        if flat_index == NO_TILE || (flat_index & 0x8000_0000) != 0 {
                            continue;
                        }
                        let entry = &parsed.flat_tiles
                            [flat_index as usize * FLAT_TILE..flat_index as usize * FLAT_TILE + FLAT_TILE];
                        let packed_index = read_u32(entry, 8).unwrap() as usize;
                        let packed_id = *parsed.packed_tiles.get(packed_index).unwrap();
                        let expected = layer | (u32::try_from(level).unwrap() << 4) | (y << 8) | (x << 20);
                        assert_eq!(
                            packed_id, expected,
                            "packed id mismatch at level {level} ({x},{y}) layer {layer}"
                        );
                    }
                }
            }
        }

        // Generated tiles must match an independent downsample of the previous merged level.
        let generated_page_index = (parsed.page_files.len() / PAGE_FILE - 1) as u16;
        let mut checked = 0_usize;
        let mut worst_mean = 0.0_f64;
        let mut worst_max = 0_u8;
        let mut rows = Vec::new();
        let mut expected_records: Vec<Vec<u8>> = Vec::new();
        for level in 1..parsed.levels.len() {
            let lw = parsed.width >> level;
            let lh = parsed.height >> level;
            for y in 0..lh {
                for x in 0..lw {
                    for layer in 0..LAYERS {
                        let index = (layer + (x + y * lw) * LAYERS) as usize;
                        let flat_index = parsed.levels[level][index];
                        if flat_index == NO_TILE || (flat_index & 0x8000_0000) != 0 {
                            continue;
                        }
                        let entry = &parsed.flat_tiles
                            [flat_index as usize * FLAT_TILE..flat_index as usize * FLAT_TILE + FLAT_TILE];
                        if read_u16(entry, 0).unwrap() != generated_page_index {
                            continue;
                        }
                        checked += 1;
                        rows.push(format!(
                            "{level},{x},{y},{layer},{},{}",
                            read_u16(entry, 2).unwrap(),
                            read_u16(entry, 4).unwrap()
                        ));
                        let mut src = vec![0_u8; SIDE * 2 * SIDE * 2 * 4];
                        let mut quadrants: [Option<TilePixels>; 4] = [None, None, None, None];
                        for dy in 0..2_u32 {
                            for dx in 0..2_u32 {
                                let px = x * 2 + dx;
                                let py = y * 2 + dy;
                                let prev_lw = parsed.width >> (level - 1);
                                let prev_index =
                                    parsed.levels[level - 1][(layer + (px + py * prev_lw) * LAYERS) as usize];
                                if prev_index == NO_TILE || (prev_index & 0x8000_0000) != 0 {
                                    continue;
                                }
                                let pixels = decode_flat_tile(
                                    prev_index as usize,
                                    &parsed.flat_tiles,
                                    &parsed.packed_tiles,
                                    &parsed.page_files,
                                    &parsed.codecs,
                                    &merged_pages,
                                    &mut merged_cache,
                                )
                                .unwrap();
                                quadrants[(dy * 2 + dx) as usize] = Some(pixels);
                            }
                        }
                        let first_existing = quadrants.iter().position(Option::is_some).unwrap();
                        for dy in 0..2_u32 {
                            for dx in 0..2_u32 {
                                let quadrant = (dy * 2 + dx) as usize;
                                let (source_quadrant, edge_x, edge_y) = if quadrants[quadrant].is_some() {
                                    (quadrant, false, false)
                                } else {
                                    let sx = first_existing as u32 % 2;
                                    let sy = first_existing as u32 / 2;
                                    let want_x = if dx == 0 { 1 } else { 0 };
                                    let want_y = if dy == 0 { 1 } else { 0 };
                                    let (sdx, sdy) = if quadrants[(sy * 2 + want_x) as usize].is_some() {
                                        (want_x, sy)
                                    } else if quadrants[(want_y * 2 + sx) as usize].is_some() {
                                        (sx, want_y)
                                    } else {
                                        (sx, sy)
                                    };
                                    ((sdy * 2 + sdx) as usize, dx != sdx, dy != sdy)
                                };
                                let pixels = quadrants[source_quadrant].as_ref().unwrap();
                                for row in 0..SIDE {
                                    let sy = if edge_y {
                                        if dy == 1 { SIDE - 1 } else { 0 }
                                    } else {
                                        row
                                    };
                                    for col in 0..SIDE {
                                        let sx = if edge_x {
                                            if dx == 1 { SIDE - 1 } else { 0 }
                                        } else {
                                            col
                                        };
                                        let from = (sy * SIDE + sx) * 4;
                                        let to =
                                            (((dy as usize * SIDE + row) * SIDE * 2) + dx as usize * SIDE + col) * 4;
                                        src[to..to + 4].copy_from_slice(&pixels[from..from + 4]);
                                    }
                                }
                            }
                        }
                        let expected = downsample(&src, SIDE * 2, SIDE * 2);
                        {
                            let mut record = Vec::new();
                            for value in [
                                u32::try_from(level).unwrap(),
                                x,
                                y,
                                layer,
                                u32::from(read_u16(entry, 2).unwrap()),
                                u32::from(read_u16(entry, 4).unwrap()),
                                u32::try_from(expected.len()).unwrap(),
                            ] {
                                record.extend_from_slice(&value.to_le_bytes());
                            }
                            record.extend_from_slice(&expected);
                            expected_records.push(record);
                        }
                        let actual = decode_flat_tile(
                            flat_index as usize,
                            &parsed.flat_tiles,
                            &parsed.packed_tiles,
                            &parsed.page_files,
                            &parsed.codecs,
                            &merged_pages,
                            &mut merged_cache,
                        )
                        .unwrap();
                        let mut sum = 0_u64;
                        let mut max = 0_u8;
                        for (a, b) in expected.iter().zip(actual.iter()) {
                            let diff = a.abs_diff(*b);
                            sum += u64::from(diff);
                            max = max.max(diff);
                        }
                        let mean = sum as f64 / expected.len() as f64;
                        worst_mean = worst_mean.max(mean);
                        worst_max = worst_max.max(max);
                        assert!(
                            mean < 12.0,
                            "bad generated mip: mean {mean} at level {level} ({x},{y}) layer {layer}"
                        );
                        assert!(
                            max < 96,
                            "bad generated mip: max {max} at level {level} ({x},{y}) layer {layer}"
                        );
                    }
                }
            }
        }
        println!("generated tiles checked={checked}, worst mean abs diff={worst_mean:.3}, worst max diff={worst_max}");
        assert!(checked > 0);
        assert_eq!(checked, merged.generated_tiles);

        let out_base = std::env::var_os("VTLF_SE2D_OUT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("vtlf-se2d-oracle"));
        let out_dir = out_base.join(format!(
            "run-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&out_dir).unwrap();
        std::fs::write(out_dir.join("merged.gts"), &merged.gts).unwrap();
        for (name, bytes) in &merged_pages {
            let file_name = name.rsplit('/').next().unwrap_or(name);
            std::fs::write(out_dir.join(file_name), bytes).unwrap();
        }
        std::fs::write(out_dir.join("generated-tiles.txt"), rows.join("\n")).unwrap();
        let mut expected_blob = Vec::new();
        expected_blob.extend_from_slice(&u32::try_from(expected_records.len()).unwrap().to_le_bytes());
        for record in &expected_records {
            expected_blob.extend_from_slice(record);
        }
        std::fs::write(out_dir.join("generated-expected.bin"), expected_blob).unwrap();
        println!("oracle output: {}", out_dir.display());
    }

    #[cfg(test)]
    fn benchmark_shapes(label: &str, shapes: &[(u32, u32)], order: Order2D) {
        let mut fixtures = Vec::new();
        let mut sources = Vec::new();
        let mut input_pages: HashMap<String, Vec<u8>> = HashMap::new();
        for (index, &(width, height)) in shapes.iter().enumerate() {
            let fixture = make_fixture(index, width, height, &format!("{label}_{index}"));
            sources.push(open_bytes(&fixture.gts).unwrap());
            for (name, bytes) in &fixture.pages {
                input_pages.insert(name.clone(), bytes.clone());
            }
            fixtures.push(fixture);
        }

        let baseline_groups = groups(&sources);
        let started = std::time::Instant::now();
        let mut baseline_outputs: Vec<Vec<u8>> = Vec::new();
        let mut baseline_bytes = 0_usize;
        for group in &baseline_groups {
            if group.len() == 1 {
                baseline_outputs.push(fixtures[group[0]].gts.clone());
                baseline_bytes += fixtures[group[0]].gts.len();
            } else {
                let members: Vec<_> = group.iter().map(|&i| &sources[i]).collect();
                let merged = merge(&members).unwrap();
                baseline_bytes += merged.len();
                baseline_outputs.push(merged);
            }
        }
        let baseline_ms = started.elapsed().as_secs_f64() * 1000.0;
        drop(baseline_outputs);

        let bins = pack_2d(&sources, order, None);
        let started = std::time::Instant::now();
        let mut merged_outputs = Vec::new();
        for (bin_index, bin) in bins.iter().enumerate() {
            let placement: Vec<(usize, u32, u32)> = bin.members.clone();
            let (width, height) = bin.dimensions();
            merged_outputs.push(
                merge_2d(
                    &sources,
                    &placement,
                    width,
                    height,
                    u64::try_from(bin_index).unwrap() + 1,
                    &input_pages,
                )
                .unwrap(),
            );
        }
        let merged_ms = started.elapsed().as_secs_f64() * 1000.0;
        let gts_bytes: usize = merged_outputs.iter().map(|m| m.gts.len()).sum();
        let page_bytes: usize = merged_outputs.iter().map(|m| m.generated_pages.len()).sum();
        let generated_tiles: usize = merged_outputs.iter().map(|m| m.generated_tiles).sum();
        println!(
            "BENCH {label} files={} baseline_slots={} 2d_slots={} baseline_ms={baseline_ms:.2} 2d_ms={merged_ms:.2} baseline_gts_bytes={baseline_bytes} 2d_gts_bytes={gts_bytes} 2d_mip_pages_bytes={page_bytes} 2d_generated_tiles={generated_tiles} 2d_generated_bc_bytes={}",
            shapes.len(),
            baseline_groups.len(),
            bins.len(),
            generated_tiles * (BC_TILE + BC_MIP)
        );
        drop(merged_outputs);
        drop(baseline_groups);
        drop(fixtures);
        drop(sources);
    }

    #[cfg(test)]
    #[test]
    #[ignore = "SE-style 2D merge benchmark; run with --ignored --nocapture"]
    fn se2d_benchmark() {
        let actual: Vec<(u32, u32)> = if let Some(actual) = std::env::var_os("VTLF_EVAL_ACTUAL") {
            let mut those: Vec<_> = std::fs::read_dir(&actual)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.extension().is_some_and(|e| e == "gts"))
                .collect();
            those.sort();
            those
                .iter()
                .map(|path| {
                    let source = open_bytes(&std::fs::read(path).unwrap()).unwrap();
                    (source.width, source.height)
                })
                .collect()
        } else {
            Vec::new()
        };
        if !actual.is_empty() {
            benchmark_shapes("actual97-shapes", &actual, Order2D::Input);
        }
        let root = std::path::PathBuf::from(std::env::var_os("VTLF_EVAL_TESTBED").expect("set VTLF_EVAL_TESTBED"));
        for (label, n) in [("realistic-100", 100_usize), ("realistic-500", 500)] {
            let parsed = open_dir(&root.join("c/gts/realistic"), Some(n));
            let shapes: Vec<(u32, u32)> = parsed.iter().map(|s| (s.width, s.height)).collect();
            benchmark_shapes(label, &shapes, Order2D::Input);
        }
    }

    #[cfg(test)]
    fn load_real_mod(dir: &std::path::Path) -> Option<(Source, HashMap<String, Vec<u8>>)> {
        let mut gts = None;
        let mut pages = HashMap::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(folder) = pending.pop() {
            for entry in std::fs::read_dir(&folder).ok()? {
                let path = entry.ok()?.path();
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                match path.extension().and_then(|ext| ext.to_str()) {
                    Some("gts") if gts.is_none() => {
                        gts = Some(std::fs::read(&path).ok()?);
                    }
                    Some("gtp") => {
                        let name = path.file_name()?.to_string_lossy().into_owned();
                        pages.insert(name, std::fs::read(&path).ok()?);
                    }
                    _ => {}
                }
            }
        }
        let gts = open_bytes(&gts?).ok()?;
        Some((gts, pages))
    }

    #[test]
    fn se2d_decode_failure_falls_back_to_1d() {
        let high = make_fixture(0, 8, 8, "high");
        let low = make_fixture(1, 4, 4, "low");
        let mut pages = HashMap::new();
        for (name, bytes) in &high.pages {
            pages.insert(name.clone(), bytes.clone());
        }
        for (name, bytes) in &low.pages {
            pages.insert(name.clone(), bytes.clone());
        }
        let sources = vec![open_bytes(&high.gts).unwrap(), open_bytes(&low.gts).unwrap()];
        let placement = [(0_usize, 0_u32, 0_u32), (1, 8, 4)];
        let good = merge_2d(&sources, &placement, 16, 8, 1, &pages);
        if let Err(error) = &good {
            panic!("valid fixture should merge: {error}");
        }

        pages.remove("fixture_1.gtp");
        let failed = merge_2d(&sources, &placement, 16, 8, 1, &pages);
        let error = failed.err().expect("missing page must fail 2D merge");
        assert!(error.contains("missing page file"), "unexpected error: {error}");

        // Caller fallback: use the unchanged 1D grouping and keep every file.
        let fallback = groups(&sources);
        assert_eq!(fallback.len(), 2);
        let mut assigned = fallback.concat();
        assigned.sort_unstable();
        assert_eq!(assigned, vec![0, 1]);
        let members: Vec<_> = fallback[0].iter().map(|&i| &sources[i]).collect();
        let merged = merge(&members).unwrap();
        assert!(open_bytes(&merged).is_ok());
    }

    #[test]
    fn se2d_adaptive_trigger_skips_lists_that_fit() {
        assert!(!should_merge_2d(8, 47));
        assert!(!should_merge_2d(11, 47));
        assert!(!should_merge_2d(47, 47));
        assert!(should_merge_2d(48, 47));
        assert!(should_merge_2d(77, 47));
    }

    #[test]
    fn se2d_public_plan_and_merge_bin_load_pages() {
        let high = make_fixture(0, 8, 8, "high");
        let low = make_fixture(1, 4, 4, "low");
        let mut pages = high.pages;
        pages.extend(low.pages);
        let sources = vec![open_bytes(&high.gts).unwrap(), open_bytes(&low.gts).unwrap()];
        let listed = page_files(&sources[0]);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].0, "fixture_0.gtp");
        assert_eq!(listed[0].1, GTP_PAGE);
        let bins = plan(&sources, &[true, true]);
        assert_eq!(bins.len(), 1);
        assert_eq!(bins[0].members.len(), 2);
        let file = pages.get("fixture_0.gtp").unwrap();
        let mut range_reads = 0;
        let mut range = |offset: u64, size: usize| {
            range_reads += 1;
            let start = usize::try_from(offset).ok()?;
            let end = start.checked_add(size)?;
            Some(file.get(start..end)?.to_vec())
        };
        let (codec, parameter, data) = read_gtp_chunk_with(0, 0, &mut range).unwrap();
        let (expected_codec, expected_parameter, expected_data) = read_gtp_chunk(file, 0, 0).unwrap();
        assert_eq!(
            (codec, parameter, data),
            (expected_codec, expected_parameter, expected_data)
        );
        assert!(read_gtp_chunk_with(0, u16::MAX, &mut range).is_err());
        assert!(range_reads >= 4);
        let mut reads = 0;
        let output = merge_bin(
            &sources,
            &bins[0].members,
            bins[0].width,
            bins[0].height,
            7,
            |name, page, chunk| {
                reads += 1;
                let bytes = pages.get(name).ok_or_else(|| format!("missing page file '{name}'"))?;
                read_gtp_chunk(bytes, page, chunk).ok_or_else(|| "page chunk index out of range".to_string())
            },
        )
        .unwrap();
        assert!(reads > 0);
        assert!(output.generated_tiles > 0);
        assert!(output.generated_page.is_some());
        let parsed = open_bytes(&output.gts).unwrap();
        assert_eq!(parsed.names().count(), 2);

        let mut range_calls = 0;
        let ranged = merge_bin_ranges(
            &sources,
            &bins[0].members,
            bins[0].width,
            bins[0].height,
            7,
            |name, offset, buf| {
                range_calls += 1;
                let bytes = pages.get(name).ok_or_else(|| format!("missing page file '{name}'"))?;
                let start = usize::try_from(offset).map_err(|_| "offset overflow".to_string())?;
                let end = start
                    .checked_add(buf.len())
                    .ok_or_else(|| "range overflow".to_string())?;
                let slice = bytes
                    .get(start..end)
                    .ok_or_else(|| "short read on page file".to_string())?;
                buf.copy_from_slice(slice);
                Ok(())
            },
        )
        .unwrap();
        assert!(range_calls > 0);
        assert_eq!(ranged.gts, output.gts);
        assert_eq!(ranged.generated_page, output.generated_page);
        assert_eq!(ranged.generated_tiles, output.generated_tiles);

        let range_missing = merge_bin_ranges(
            &sources,
            &bins[0].members,
            bins[0].width,
            bins[0].height,
            8,
            |_, _, _| Err("missing page file".to_string()),
        );
        assert!(
            range_missing
                .err()
                .expect("merge_bin_ranges must reject missing pages")
                .contains("missing page file")
        );

        let missing = merge_bin(
            &sources,
            &bins[0].members,
            bins[0].width,
            bins[0].height,
            8,
            |_, _, _| Err("missing page file".to_string()),
        );
        let error = missing.err().expect("merge_bin must reject a missing page");
        assert!(error.contains("missing page file"), "{error}");
        let excluded = plan(&sources, &[false, true]);
        assert_eq!(excluded.len(), 1);
        assert_eq!(excluded[0].members.len(), 1);
    }

    #[test]
    fn se2d_bc3_color_mode_and_quality() {
        // BC3 color blocks always interpolate four colours, even when c0 <= c1.
        let mut block = [0_u8; 16];
        block[0] = 255;
        block[1] = 255;
        let c0 = 0x001f_u16; // blue
        let c1 = 0xf800_u16; // red, so c0 < c1
        block[8..10].copy_from_slice(&c0.to_le_bytes());
        block[10..12].copy_from_slice(&c1.to_le_bytes());
        let indices: u32 = 2 | (3 << 2); // pixel0 = colour 2, pixel1 = colour 3
        block[12..16].copy_from_slice(&indices.to_le_bytes());
        let mut pixels = vec![0_u8; 4 * 4 * 4];
        decode_bc3_block(&block, &mut pixels, 4, 0, 0);
        assert!(pixels[0] > 80 && pixels[0] < 90, "c0<c1 colour 2 red={}", pixels[0]);
        assert!(pixels[2] > 160 && pixels[2] < 180, "c0<c1 colour 2 blue={}", pixels[2]);
        assert!(pixels[4] > 160 && pixels[4] < 180, "c0<c1 colour 3 red={}", pixels[4]);
        assert!(pixels[6] > 80 && pixels[6] < 90, "c0<c1 colour 3 blue={}", pixels[6]);

        let side = 144_usize;
        let mut patterns: Vec<(&str, Vec<u8>)> = Vec::new();
        let mut gradient = vec![0_u8; side * side * 4];
        let mut normal = vec![0_u8; side * side * 4];
        let mut alpha = vec![0_u8; side * side * 4];
        let mut noise = vec![0_u8; side * side * 4];
        let mut state = 0x1234_5678_u32;
        for y in 0..side {
            for x in 0..side {
                let at = (y * side + x) * 4;
                gradient[at] = (x * 255 / (side - 1)) as u8;
                gradient[at + 1] = (y * 255 / (side - 1)) as u8;
                gradient[at + 2] = ((x + y) * 255 / (2 * (side - 1))) as u8;
                gradient[at + 3] = 255;
                normal[at] = (x * 255 / (side - 1)) as u8;
                normal[at + 1] = (y * 255 / (side - 1)) as u8;
                normal[at + 2] = 160;
                normal[at + 3] = 255;
                alpha[at] = 80;
                alpha[at + 1] = 160;
                alpha[at + 2] = 200;
                alpha[at + 3] = (x * 255 / (side - 1)) as u8;
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                noise[at] = (state >> 24) as u8;
                noise[at + 1] = (state >> 16) as u8;
                noise[at + 2] = (state >> 8) as u8;
                noise[at + 3] = (state & 0xff) as u8;
            }
        }
        patterns.push(("gradient", gradient));
        patterns.push(("normal", normal));
        patterns.push(("alpha", alpha));
        patterns.push(("noise", noise));
        let out_base = std::env::var_os("VTLF_SE2D_BC3_OUT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("vtlf-se2d-bc3-oracle"));
        let out_dir = out_base.join(format!(
            "run-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&out_dir).unwrap();
        let mut oracle_blob = vec![0_u8; 4];
        let mut oracle_count = 0_u32;
        for (name, source) in patterns {
            let encoded = encode_bc3(&source, side);
            let decoded = decode_bc3(&encoded, side);
            let mut sum = 0_u64;
            let mut max = 0_u8;
            for (a, b) in source.chunks_exact(4).zip(decoded.chunks_exact(4)) {
                for channel in 0..4 {
                    let diff = a[channel].abs_diff(b[channel]);
                    sum += u64::from(diff);
                    max = max.max(diff);
                }
            }
            let mean = sum as f64 / source.len() as f64;
            println!("BC3 quality {name}: mean={mean:.3} max={max}");
            let mean_limit = if name == "noise" { 45.0 } else { 12.0 };
            let max_limit = if name == "noise" { 230 } else { 48 };
            assert!(mean < mean_limit, "BC3 {name} mean error {mean}");
            assert!(max < max_limit, "BC3 {name} max error {max}");
            oracle_blob.extend_from_slice(&u32::try_from(name.len()).unwrap().to_le_bytes());
            oracle_blob.extend_from_slice(name.as_bytes());
            oracle_blob.extend_from_slice(&u32::try_from(side).unwrap().to_le_bytes());
            oracle_blob.extend_from_slice(&u32::try_from(source.len()).unwrap().to_le_bytes());
            oracle_blob.extend_from_slice(&source);
            oracle_blob.extend_from_slice(&u32::try_from(encoded.len()).unwrap().to_le_bytes());
            oracle_blob.extend_from_slice(&encoded);
            oracle_count += 1;
        }
        oracle_blob[0..4].copy_from_slice(&oracle_count.to_le_bytes());
        std::fs::write(out_dir.join("bc3-quality.bin"), oracle_blob).unwrap();
        println!("BC3 oracle output: {}", out_dir.display());
    }

    #[test]
    #[ignore = "needs VTLF_REAL_MODS pointing at extracted real mod folders"]
    fn se2d_real_mods_roundtrip() {
        let root = std::path::PathBuf::from(std::env::var_os("VTLF_REAL_MODS").expect("set VTLF_REAL_MODS"));
        let mut dirs: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_dir())
            .collect();
        dirs.sort();
        let mut sources = Vec::new();
        let mut input_pages = HashMap::new();
        for dir in &dirs {
            let Some((source, pages)) = load_real_mod(dir) else {
                println!("skip {}", dir.display());
                continue;
            };
            println!(
                "real mod {}: {}x{} levels={} pages={} names={}",
                dir.file_name().unwrap().to_string_lossy(),
                source.width,
                source.height,
                source.levels.len(),
                source.page_files.len() / PAGE_FILE,
                source.textures.len()
            );
            for (name, bytes) in pages {
                input_pages.insert(name, bytes);
            }
            sources.push(source);
        }
        assert!(!sources.is_empty(), "no real mods loaded");
        let usable = vec![true; sources.len()];
        let bins = plan(&sources, &usable);
        println!("real mods={} 2d_bins={}", sources.len(), bins.len());
        let baseline_groups = groups(&sources);
        let baseline_started = std::time::Instant::now();
        let mut baseline_outputs = Vec::new();
        for group in &baseline_groups {
            if group.len() > 1 {
                let members: Vec<_> = group.iter().map(|&i| &sources[i]).collect();
                baseline_outputs.push(merge(&members).unwrap());
            }
        }
        let baseline_ms = baseline_started.elapsed().as_secs_f64() * 1000.0;
        println!(
            "REAL BENCH baseline groups={} merged_groups={} ms={baseline_ms:.3}",
            baseline_groups.len(),
            baseline_outputs.len()
        );
        drop(baseline_outputs);
        let out_base = std::env::var_os("VTLF_SE2D_OUT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("vtlf-se2d-real-oracle"));
        let out_dir = out_base.join(format!(
            "run-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&out_dir).unwrap();
        let mut total_generated = 0_usize;
        let mut total_tiles = 0_usize;
        for (bin_index, bin) in bins.iter().enumerate() {
            let placement: Vec<(usize, u32, u32)> = bin.members.clone();
            let (width, height) = (bin.width, bin.height);
            let merge_started = std::time::Instant::now();
            let merge_result = merge_2d(
                &sources,
                &placement,
                width,
                height,
                u64::try_from(bin_index).unwrap() + 1,
                &input_pages,
            );
            let merge_ms = merge_started.elapsed().as_secs_f64() * 1000.0;
            let merged = match merge_result {
                Ok(merged) => merged,
                Err(error) => {
                    println!("REAL 2D bin {bin_index} fallback to 1D after {merge_ms:.3} ms: {error}");
                    continue;
                }
            };
            println!(
                "REAL 2D bin {bin_index}: {}x{} ms={merge_ms:.3} gts_bytes={} page_bytes={}",
                width,
                height,
                merged.gts.len(),
                merged.generated_pages.len()
            );
            let parsed = open_bytes(&merged.gts).unwrap();
            let generated_page_index = if let Some(name) = &merged.generated_page_name {
                input_pages.insert(name.clone(), merged.generated_pages.clone());
                Some(u16::try_from(parsed.page_files.len() / PAGE_FILE - 1).unwrap())
            } else {
                None
            };
            let mut cache = HashMap::new();
            let mut generated_rows = Vec::new();
            let mut generated_expected = Vec::new();
            let mut sampled_originals = 0_usize;
            for level in 0..parsed.levels.len() {
                let lw = parsed.width >> level;
                let lh = parsed.height >> level;
                for y in 0..lh {
                    for x in 0..lw {
                        for layer in 0..LAYERS {
                            let flat_index = parsed.levels[level][(layer + (x + y * lw) * LAYERS) as usize];
                            if flat_index == NO_TILE || (flat_index & 0x8000_0000) != 0 {
                                continue;
                            }
                            let entry = &parsed.flat_tiles
                                [flat_index as usize * FLAT_TILE..flat_index as usize * FLAT_TILE + FLAT_TILE];
                            let is_generated =
                                generated_page_index.is_some_and(|index| read_u16(entry, 0).unwrap() == index);
                            if !is_generated && sampled_originals >= 2000 {
                                continue;
                            }
                            let pixels = decode_flat_tile(
                                    flat_index as usize,
                                    &parsed.flat_tiles,
                                    &parsed.packed_tiles,
                                    &parsed.page_files,
                                    &parsed.codecs,
                                    &input_pages,
                                    &mut cache,
                                )
                                .unwrap_or_else(|error| {
                                    panic!(
                                        "real bin {bin_index} decode failed at level {level} ({x},{y}) layer {layer}: {error}"
                                    )
                                });
                            assert_eq!(pixels.len(), SIDE * SIDE * 4);
                            total_tiles += 1;
                            if is_generated {
                                let page_index = read_u16(entry, 2).unwrap();
                                let chunk_index = read_u16(entry, 4).unwrap();
                                generated_rows.push(format!("{level},{x},{y},{layer},{page_index},{chunk_index}"));
                                let mut src = vec![0_u8; SIDE * 2 * SIDE * 2 * 4];
                                let mut quadrants: [Option<TilePixels>; 4] = [None, None, None, None];
                                for dy in 0..2_u32 {
                                    for dx in 0..2_u32 {
                                        let px = x * 2 + dx;
                                        let py = y * 2 + dy;
                                        let prev_lw = parsed.width >> (level - 1);
                                        let prev_index =
                                            parsed.levels[level - 1][(layer + (px + py * prev_lw) * LAYERS) as usize];
                                        if prev_index == NO_TILE || (prev_index & 0x8000_0000) != 0 {
                                            continue;
                                        }
                                        let quad = decode_flat_tile(
                                            prev_index as usize,
                                            &parsed.flat_tiles,
                                            &parsed.packed_tiles,
                                            &parsed.page_files,
                                            &parsed.codecs,
                                            &input_pages,
                                            &mut cache,
                                        )
                                        .unwrap();
                                        quadrants[(dy * 2 + dx) as usize] = Some(quad);
                                    }
                                }
                                let first_existing = quadrants.iter().position(Option::is_some).unwrap();
                                for dy in 0..2_u32 {
                                    for dx in 0..2_u32 {
                                        let quadrant = (dy * 2 + dx) as usize;
                                        let (source_quadrant, edge_x, edge_y) = if quadrants[quadrant].is_some() {
                                            (quadrant, false, false)
                                        } else {
                                            let sx = first_existing as u32 % 2;
                                            let sy = first_existing as u32 / 2;
                                            let want_x = if dx == 0 { 1 } else { 0 };
                                            let want_y = if dy == 0 { 1 } else { 0 };
                                            let (sdx, sdy) = if quadrants[(sy * 2 + want_x) as usize].is_some() {
                                                (want_x, sy)
                                            } else if quadrants[(want_y * 2 + sx) as usize].is_some() {
                                                (sx, want_y)
                                            } else {
                                                (sx, sy)
                                            };
                                            ((sdy * 2 + sdx) as usize, dx != sdx, dy != sdy)
                                        };
                                        let quad = quadrants[source_quadrant].as_ref().unwrap();
                                        for row in 0..SIDE {
                                            let sy = if edge_y {
                                                if dy == 1 { SIDE - 1 } else { 0 }
                                            } else {
                                                row
                                            };
                                            for col in 0..SIDE {
                                                let sx = if edge_x {
                                                    if dx == 1 { SIDE - 1 } else { 0 }
                                                } else {
                                                    col
                                                };
                                                let from = (sy * SIDE + sx) * 4;
                                                let to = (((dy as usize * SIDE + row) * SIDE * 2)
                                                    + dx as usize * SIDE
                                                    + col)
                                                    * 4;
                                                src[to..to + 4].copy_from_slice(&quad[from..from + 4]);
                                            }
                                        }
                                    }
                                }
                                let expected = downsample(&src, SIDE * 2, SIDE * 2);
                                let mut record = Vec::new();
                                for value in [
                                    u32::try_from(level).unwrap(),
                                    x,
                                    y,
                                    layer,
                                    u32::from(page_index),
                                    u32::from(chunk_index),
                                    u32::try_from(expected.len()).unwrap(),
                                ] {
                                    record.extend_from_slice(&value.to_le_bytes());
                                }
                                record.extend_from_slice(&expected);
                                generated_expected.push(record);
                            } else {
                                sampled_originals += 1;
                            }
                            cache.clear();
                        }
                    }
                }
            }
            total_generated += generated_rows.len();
            println!(
                "real bin {bin_index}: {}x{} tiles={} generated={} fallback=false",
                width,
                height,
                parsed.levels.iter().map(|level| level.len() / 3).sum::<usize>(),
                generated_rows.len()
            );
            let bin_dir = out_dir.join(format!("bin-{bin_index}"));
            std::fs::create_dir_all(&bin_dir).unwrap();
            std::fs::write(bin_dir.join("merged.gts"), &merged.gts).unwrap();
            std::fs::write(bin_dir.join("generated-tiles.txt"), generated_rows.join("\n")).unwrap();
            let mut expected_blob = Vec::new();
            expected_blob.extend_from_slice(&u32::try_from(generated_expected.len()).unwrap().to_le_bytes());
            for record in &generated_expected {
                expected_blob.extend_from_slice(record);
            }
            std::fs::write(bin_dir.join("generated-expected.bin"), expected_blob).unwrap();
            for page_entry in parsed.page_files.chunks_exact(PAGE_FILE) {
                let units: Vec<u16> = page_entry[..512]
                    .chunks_exact(2)
                    .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                    .take_while(|&unit| unit != 0)
                    .collect();
                let name = String::from_utf16_lossy(&units);
                let file_name = name.rsplit('/').next().unwrap_or(&name);
                let Some(bytes) = input_pages.get(&name) else {
                    continue;
                };
                std::fs::write(bin_dir.join(file_name), bytes).unwrap();
            }
        }
        println!(
            "real mods validated tiles={total_tiles} generated={total_generated} oracle={}",
            out_dir.display()
        );
        assert!(total_tiles > 0);
        assert!(total_generated > 0, "real test generated no mip tiles");
    }
}
