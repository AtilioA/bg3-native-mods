//! Runs the quick page check on real files: `cargo run --release --example check_pages -- FOLDER...`

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use FasterKeyboardAndControllerUISwitching::xaml::is_intact_page;

fn collect(folder: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            collect(&path, files)?;
        } else if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("xaml"))
        {
            files.push(path);
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let mut files = Vec::new();
    for folder in env::args_os().skip(1) {
        collect(Path::new(&folder), &mut files)?;
    }
    let (mut quick, mut bytes, mut time) = (0_usize, 0_usize, Duration::ZERO);
    for path in &files {
        let page = fs::read(path)?;
        let start = Instant::now();
        let intact = is_intact_page(&page);
        time = time.saturating_add(start.elapsed());
        bytes = bytes.saturating_add(page.len());
        if intact {
            quick = quick.saturating_add(1);
        } else {
            println!("left to the game: {}", path.display());
        }
    }
    println!("{quick} of {} files pass, {bytes} bytes in {time:?}", files.len());
    Ok(())
}
