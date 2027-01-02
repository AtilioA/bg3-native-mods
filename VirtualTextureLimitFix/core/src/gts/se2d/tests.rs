#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::pedantic,
    reason = "test fixtures, oracle writers, and benchmarks use direct indexing and assertions"
)]

use std::collections::HashMap;
use std::rc::Rc;

use super::codec::{
    BC_MIP, BC_TILE, PAD_SIDE, SIDE, decode_bc3_block, downsample_into, encode_bc3_into, fastlz_decompress_into,
    lz4_compress_with, lz4_decompress_into,
};
use super::*;
use crate::gts::{
    Codec, FLAT_TILE, LAYERS, NO_TILE, PAGE_FILE, PIXELS, Result as GtsResult, Source, groups, merge, pad, parent,
};

type TilePixels = Rc<[u8]>;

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
    pack_2d_indices(sources, &indices, usable)
}

fn read_u32(data: &[u8], offset: usize) -> Option<u32> {
    u32_at(data, offset)
}

fn read_u16(data: &[u8], offset: usize) -> Option<u16> {
    u16_at(data, offset)
}

fn decode_flat_tile(
    flat_index: usize,
    flat: &[u8],
    packed: &[u32],
    page_files: &[u8],
    codecs: &[Codec],
    pages: &HashMap<String, Vec<u8>>,
    cache: &mut HashMap<usize, TilePixels>,
) -> std::result::Result<TilePixels, String> {
    if let Some(pixels) = cache.get(&flat_index) {
        return Ok(Rc::clone(pixels));
    }
    let (_, page_file, page_index, chunk_index) = validate_flat_request(flat_index, flat, packed, page_files)?;
    let name = page_name(page_files, page_file).ok_or("page file index out of range")?;
    let bytes = pages.get(&name).ok_or_else(|| format!("missing page file '{name}'"))?;
    let (codec, parameter, data) = read_gtp_chunk(bytes, page_index, chunk_index).ok_or("chunk out of range")?;
    let decoded: TilePixels = decode_chunk_tile(codec, parameter, &data, codecs)?.into();
    cache.insert(flat_index, Rc::clone(&decoded));
    Ok(decoded)
}

fn lz4_decompress(data: &[u8], max_out: usize) -> std::result::Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(max_out);
    lz4_decompress_into(data, max_out, max_out, &mut out)?;
    Ok(out)
}

fn fastlz_decompress(data: &[u8], max_out: usize) -> std::result::Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(max_out);
    fastlz_decompress_into(data, max_out, max_out, &mut out)?;
    Ok(out)
}

fn decode_bc3(bytes: &[u8], side: usize) -> Vec<u8> {
    let blocks = side / 4;
    let mut out = vec![0_u8; side * side * 4];
    for by in 0..blocks {
        for bx in 0..blocks {
            let block: &[u8; 16] = bytes[(by * blocks + bx) * 16..(by * blocks + bx + 1) * 16]
                .try_into()
                .unwrap();
            decode_bc3_block(block, &mut out, side, bx * 4, by * 4);
        }
    }
    out
}

fn decode_bc3_cropped(bytes: &[u8], side: usize, border: usize) -> Vec<u8> {
    let full = decode_bc3(bytes, side);
    let inner = side - 2 * border;
    let mut out = vec![0_u8; inner * inner * 4];
    for y in 0..inner {
        let src = ((y + border) * side + border) * 4;
        out[y * inner * 4..(y + 1) * inner * 4].copy_from_slice(&full[src..src + inner * 4]);
    }
    out
}

fn encode_bc3(pixels: &[u8], side: usize) -> Vec<u8> {
    let mut out = vec![0_u8; side * side];
    encode_bc3_into(pixels, side, &mut out);
    out
}

fn downsample(src: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0_u8; (width / 2) * (height / 2) * 4];
    downsample_into(src, width, height, &mut out);
    out
}

fn merge_2d_with_ranges(
    sources: &[Source],
    placement: &[(usize, u32, u32)],
    width: u32,
    height: u32,
    merge_id: u64,
    mut read_into: impl FnMut(&str, u64, &mut [u8]) -> std::result::Result<(), String>,
) -> std::result::Result<Merged2D, String> {
    let max_threads = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
        .min(12);
    let mut merger = BinMerger::new(sources, placement, width, height, merge_id, max_threads)?;
    let mut scratches: Vec<WorkerScratch> = Vec::new();
    for level in 1..merger.level_count() {
        let Some(pass1) = merger.prepare_level(level, &mut read_into)? else {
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
    merger.finish_raw()
}

fn merge_2d(
    sources: &[Source],
    placement: &[(usize, u32, u32)],
    width: u32,
    height: u32,
    merge_id: u64,
    input_pages: &HashMap<String, Vec<u8>>,
) -> std::result::Result<Merged2D, String> {
    merge_2d_with_ranges(sources, placement, width, height, merge_id, |name, offset, buf| {
        let file = input_pages
            .get(name)
            .ok_or_else(|| format!("missing page file '{name}'"))?;
        let start = usize::try_from(offset).map_err(|_| "page offset overflow")?;
        let end = start.checked_add(buf.len()).ok_or("page end overflow")?;
        let slice = file.get(start..end).ok_or("short page read")?;
        buf.copy_from_slice(slice);
        Ok(())
    })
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
            for pixel in out.as_chunks_mut::<4>().0 {
                pixel.copy_from_slice(data);
            }
            Ok(out)
        }
        9 => {
            let settings = codecs
                .iter()
                .find(|c| c.id == parameter)
                .map(|c| c.settings.as_slice())
                .ok_or("unknown codec parameter block")?;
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

fn open_bytes(file: &[u8]) -> GtsResult<Source> {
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
        if let Some(only) = std::env::var_os("VTLF_EVAL_ONLY")
            && only != label
        {
            continue;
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

struct Fixture {
    gts: Vec<u8>,
    pages: HashMap<String, Vec<u8>>,
}

fn make_fixture(index: usize, width: u32, height: u32, name: &str) -> Fixture {
    assert!(width >= height && width.is_multiple_of(height));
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

    let page_bytes = gtp.write().unwrap();
    let page_name = format!("fixture_{index}.gtp");
    let mut pages = HashMap::new();
    pages.insert(page_name.clone(), page_bytes);
    let page_files = page_entry(&page_name, 1, gtp.guid).unwrap();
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
        settings: uniform_parameter(8),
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
        .expect("fixture merge must emit a generated mip page");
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
                            let prev_index = parsed.levels[level - 1][(layer + (px + py * prev_lw) * LAYERS) as usize];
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
                                let (sdx, sdy) = if quadrants[(dy * 2 + want_x) as usize].is_some() {
                                    (want_x, dy)
                                } else if quadrants[(want_y * 2 + dx) as usize].is_some() {
                                    (dx, want_y)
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
                                    let to = (((dy as usize * SIDE + row) * SIDE * 2) + dx as usize * SIDE + col) * 4;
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
fn se2d_public_plan_and_merger_load_pages() {
    let high = make_fixture(0, 8, 8, "high");
    let low = make_fixture(1, 4, 4, "low");
    let mut pages = high.pages;
    pages.extend(low.pages);
    let sources = vec![open_bytes(&high.gts).unwrap(), open_bytes(&low.gts).unwrap()];
    let listed = page_files(&sources[0]);
    assert_eq!(listed, vec!["fixture_0.gtp"]);
    let bins = plan(&sources, &[true, true]);
    assert_eq!(bins.len(), 1);
    assert_eq!(bins[0].members.len(), 2);

    let mut range_calls = 0_usize;
    let mut merger = BinMerger::new(&sources, &bins[0].members, bins[0].width, bins[0].height, 7, 1).unwrap();
    let mut scratch = WorkerScratch::new();
    for level in 1..merger.level_count() {
        let Some(pass1) = merger
            .prepare_level(level, &mut |name, offset, buf| {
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
            })
            .unwrap()
        else {
            continue;
        };
        let n = pass1.tile_count();
        let curr_tiles = pass1.run_shard(0, n, &mut scratch).unwrap();
        let pass2 = merger.start_pass2(level, pass1, curr_tiles);
        let batch = pass2.run_shard(0, n, &mut scratch).unwrap();
        merger.commit_level(level, pass2, vec![batch]).unwrap();
    }
    let output = merger.finish().unwrap();
    assert!(range_calls > 0);
    assert!(output.generated_tiles > 0);
    assert!(output.generated_page.is_some());
    let parsed = open_bytes(&output.gts).unwrap();
    assert_eq!(parsed.names().count(), 2);

    let mut missing_merger = BinMerger::new(&sources, &bins[0].members, bins[0].width, bins[0].height, 8, 1).unwrap();
    let missing_err = (1..missing_merger.level_count())
        .find_map(|level| {
            missing_merger
                .prepare_level(level, &mut |_, _, _| Err("missing page file".to_string()))
                .err()
        })
        .expect("BinMerger must reject missing pages");
    assert!(missing_err.contains("missing page file"), "{missing_err}");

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
    let mut oracle_blob = vec![0_u8; 4];
    let mut oracle_count = 0_u32;
    for (name, source) in patterns {
        let encoded = encode_bc3(&source, side);
        let decoded = decode_bc3(&encoded, side);
        let mut sum = 0_u64;
        let mut max = 0_u8;
        for (a, b) in source.as_chunks::<4>().0.iter().zip(decoded.as_chunks::<4>().0.iter()) {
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
    if let Some(out_base) = std::env::var_os("VTLF_SE2D_BC3_OUT").map(std::path::PathBuf::from) {
        let out_dir = out_base.join(format!(
            "run-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&out_dir).unwrap();
        oracle_blob[0..4].copy_from_slice(&oracle_count.to_le_bytes());
        std::fs::write(out_dir.join("bc3-quality.bin"), oracle_blob).unwrap();
        println!("BC3 oracle output: {}", out_dir.display());
    }
}

#[test]
fn se2d_lz4_short_inputs_and_fastlz_edge_cases() {
    let mut table = [u16::MAX; 2048];
    let mut compressed = Vec::new();
    for len in 0..=16_usize {
        let input: Vec<u8> = (0..len).map(|i| (i * 7 + 3) as u8).collect();
        lz4_compress_with(&input, &mut table, &mut compressed);
        let roundtrip = lz4_decompress(&compressed, len + 16).unwrap();
        assert_eq!(roundtrip, input, "lz4 roundtrip failed for len={len}");
    }

    // FastLZ1 stream ending in a match ("ABABA").
    let flz1 = [0x01_u8, b'A', b'B', 0x20, 0x01];
    assert_eq!(fastlz_decompress(&flz1, 16).unwrap(), b"ABABA");
    assert!(fastlz_decompress(&[0x01, b'A', b'B', 0x20], 16).is_err());

    // FastLZ2 stream ending in a short match ("ABABA").
    let flz2 = [0x21_u8, b'A', b'B', 0x20, 0x01];
    assert_eq!(fastlz_decompress(&flz2, 16).unwrap(), b"ABABA");

    // FastLZ2 stream ending in a far-offset match (8192+ bytes back, 2-byte offset at end of stream).
    let mut flz2_far = vec![0x20_u8 | 31];
    flz2_far.extend(std::iter::repeat_n(b'X', 32));
    for _ in 0..260 {
        flz2_far.push(31);
        flz2_far.extend(std::iter::repeat_n(b'Y', 32));
    }
    // 32 + 260*32 = 8352 bytes; ref_pos = 8352 - (8192 + 160) = 0 -> 'X'x3.
    flz2_far.extend_from_slice(&[0x3f, 0xff, 0x00, 0xa0]);
    let decoded = fastlz_decompress(&flz2_far, 9000).unwrap();
    assert_eq!(decoded.len(), 8355);
    assert_eq!(&decoded[8352..8355], b"XXX");
    assert!(fastlz_decompress(&flz2_far[..flz2_far.len() - 1], 9000).is_err());
}

#[test]
fn se2d_rejects_non_bc3_codec() {
    let mut bc7_settings = lz4_bc_parameter(1);
    bc7_settings[44..48].copy_from_slice(b"BC7 ");
    let mut codecs = vec![Codec {
        id: 1,
        kind: 9,
        settings: bc7_settings,
    }];
    assert!(resolve_codec_methods(&codecs).is_empty());
    let new_id = ensure_lz4_bc_codec(&mut codecs, 1).unwrap();
    assert_eq!(new_id, 2, "must not reuse a non-BC3 codec id");
    assert_eq!(resolve_codec_methods(&codecs).len(), 1);
}

#[test]
fn se2d_missing_quadrant_extends_adjacent_neighbor() {
    // Three quadrants present: (0,0)=red, (1,0)=green, (0,1)=blue; (1,1) is missing.
    // (1,1) must extend its horizontal neighbor (0,1)=blue, NOT diagonal (0,0)=red.
    let prev_tiles = vec![
        PrevTile::Uniform([255, 0, 0, 255]),
        PrevTile::Uniform([0, 255, 0, 255]),
        PrevTile::Uniform([0, 0, 255, 255]),
    ];
    let prev_grid = vec![NO_TILE; 4 * LAYERS as usize];
    let mut prev_gen_idx = vec![NO_TILE; 4 * LAYERS as usize];
    prev_gen_idx[0] = 0; // (0,0)
    prev_gen_idx[LAYERS as usize] = 1; // (1,0)
    prev_gen_idx[2 * LAYERS as usize] = 2; // (0,1)
    let raw_chunks = RawChunkStore::new();
    let methods = HashMap::new();
    let mut decomp = Vec::new();
    let mut raw = vec![0_u8; TILE_RGBA_BYTES];
    generate_tile_raw_into(
        0,
        0,
        0,
        2,
        2,
        &prev_grid,
        &prev_gen_idx,
        &prev_tiles,
        &raw_chunks,
        &methods,
        &mut decomp,
        &mut raw,
    )
    .unwrap();
    let q3_offset = ((SIDE / 2) * SIDE + (SIDE / 2)) * 4;
    assert_eq!(&raw[q3_offset..q3_offset + 4], &[0, 0, 255, 255]);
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
                                        let (sdx, sdy) = if quadrants[(dy * 2 + want_x) as usize].is_some() {
                                            (want_x, dy)
                                        } else if quadrants[(want_y * 2 + dx) as usize].is_some() {
                                            (dx, want_y)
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
                                            let to =
                                                (((dy as usize * SIDE + row) * SIDE * 2) + dx as usize * SIDE + col)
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
        for page_entry in parsed.page_files.as_chunks::<PAGE_FILE>().0 {
            let units: Vec<u16> = page_entry[..512]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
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
