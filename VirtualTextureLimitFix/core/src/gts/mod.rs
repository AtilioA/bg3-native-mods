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
        assert_eq!(sample("a", 1, 1, 1), include_bytes!("../../tests/small.gts"));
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
pub mod se2d;
