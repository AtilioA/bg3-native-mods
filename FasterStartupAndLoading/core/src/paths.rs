//! What the paths of the game's files say about them.

/// Whether the path ends with `.pak`, in any case.
#[must_use]
pub fn is_pak(path: &[u16]) -> bool {
    path.last_chunk::<4>().is_some_and(|end| {
        end.iter()
            .zip(b".pak")
            .all(|(&c, &wanted)| u8::try_from(c).is_ok_and(|c| c.eq_ignore_ascii_case(&wanted)))
    })
}

/// A name in lower case, if Windows can only mean exactly this name: plain ASCII, no short `~1` form, no pattern, and
/// no dot or space at the end, which Windows ignores.
#[must_use]
pub fn plain(name: &[u16]) -> Option<String> {
    let name = String::from_utf16(name).ok()?;
    let simple = |c: char| c.is_ascii_alphanumeric() || "._- ()[]+,&'!#$%@{}".contains(c);
    (name.chars().all(simple) && !name.is_empty() && !name.ends_with(['.', ' '])).then(|| name.to_ascii_lowercase())
}

/// Windows takes both.
#[must_use]
pub fn is_separator(c: u16) -> bool {
    c == u16::from(b'\\') || c == u16::from(b'/')
}

/// Where the path inside `Data` starts, if this is one of the game's data folders, which it only reads. In others it
/// could write a file and look for it right away.
#[must_use]
pub fn inside_data(folder: &[u16]) -> Option<usize> {
    const DATA: &[u8] = b"data";
    let is = |part: &[u16], name: &[u8]| {
        part.len() == name.len()
            && part
                .iter()
                .zip(name)
                .all(|(&c, &n)| u8::try_from(c).is_ok_and(|c| c.eq_ignore_ascii_case(&n)))
    };
    let mut end = folder.len();
    // From the last part to the first: the part, and where the one after it starts.
    let parts = folder.rsplit(|&c| is_separator(c)).map(|part| {
        let after = end.saturating_add(1);
        end = end.saturating_sub(part.len().saturating_add(1));
        (part, after)
    });
    let start = parts.skip(1).find(|(part, _)| is(part, DATA))?.1;
    let mut parts = folder.get(start..)?.split(|&c| is_separator(c));
    let first = parts.next()?;
    let known: [&[u8]; 4] = [b"public", b"mods", b"generated", b"localization"];
    (known.iter().any(|name| is(first, name)) && !parts.any(|part| is(part, b".."))).then_some(start)
}

/// The folders above this one that can belong to a whole mod: `Public/<Mod>`, `Generated/Public/<Mod>`.
pub fn mods_above(folder: &[u16]) -> impl Iterator<Item = &[u16]> {
    let start = inside_data(folder).filter(|&start| {
        // Windows ignores these at the end of a name, so it can mean another one.
        let unusual = |part: &[u16]| matches!(part.last(), None | Some(0x20 | 0x2e));
        !folder
            .get(start..)
            .is_none_or(|inside| inside.split(|&c| is_separator(c)).any(unusual))
    });
    start.into_iter().flat_map(move |start| {
        let separators = folder.iter().enumerate().skip(start).filter(|&(_, &c)| is_separator(c));
        separators.skip(1).take(2).filter_map(|(end, _)| folder.get(..end))
    })
}

/// The path in one form: lower case, only backslashes, without `\\?\`.
pub fn normal(path: &[u16]) -> impl Iterator<Item = u16> {
    const LONG: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    path.strip_prefix(&LONG)
        .unwrap_or(path)
        .iter()
        .map(|&c| match u8::try_from(c) {
            Ok(b'/') => b'\\'.into(),
            Ok(c) => c.to_ascii_lowercase().into(),
            Err(_) => c,
        })
}

/// Whether the path means the same file whatever the current folder is.
#[must_use]
pub fn absolute(path: &[u16]) -> bool {
    let is = |at: usize, c: u8| path.get(at) == Some(&c.into());
    (is(0, b'\\') && is(1, b'\\')) || (is(1, b':') && (is(2, b'\\') || is(2, b'/')))
}

/// The part of a path that decides: two folders after the start, such as `Public/<Mod>`, or three in `Generated`. If
/// the path is shorter, nothing is gained.
#[must_use]
pub fn mod_folder<'a>(path: &'a [u8], roots: &[Box<[u8]>]) -> Option<&'a [u8]> {
    let inside = roots.iter().find_map(|root| {
        let start = root.len();
        (path.starts_with(root) && path.get(start) == Some(&b'/')).then_some(start)
    })?;
    let rest = path.get(inside.checked_add(1)?..)?;
    let skipped = usize::from(rest.starts_with(b"Generated/"));
    let mut slashes = rest.iter().enumerate().filter(|&(_, &c)| c == b'/').map(|(at, _)| at);
    slashes.nth(skipped)?;
    let end = slashes.next().unwrap_or(rest.len());
    path.get(..inside.checked_add(1)?.checked_add(end)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_folders_of_whole_mods() {
        let wide = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        let above = |text: &str| -> Vec<String> { mods_above(&wide(text)).map(String::from_utf16_lossy).collect() };
        assert_eq!(
            above(r"C:\Data\x\..\Data/Public/M/a/b"),
            [r"C:\Data\x\..\Data/Public/M", r"C:\Data\x\..\Data/Public/M/a"]
        );
        assert_eq!(
            above(r"C:\data\Generated\Public\M\a"),
            [r"C:\data\Generated\Public", r"C:\data\Generated\Public\M"]
        );
        for none in [
            r"C:\Data\Public\M",
            r"C:\Data\Other\M\a",
            r"C:\Data\Public\M\..\a",
            r"C:\Data\Public\M.\a",
            r"C:\x\Public\M\a",
        ] {
            assert_eq!(above(none), [""; 0], "{none}");
        }
    }

    #[test]
    fn asks_windows_about_unusual_names() {
        let wide = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        assert_eq!(plain(&wide("Ab_1.LSF")).as_deref(), Some("ab_1.lsf"));
        for name in ["", "a.", "a ", "progra~1", "a*", "\u{e9}", "a:b"] {
            assert_eq!(plain(&wide(name)), None, "{name}");
        }
    }

    #[test]
    fn keeps_only_absolute_paths() {
        let absolute = |path: &str| absolute(&path.encode_utf16().collect::<Vec<_>>());
        assert!([r"C:\x.pak", "C:/x.pak", r"\\?\C:\x.pak"].into_iter().all(absolute));
        assert!(
            !["x.pak", r"C:x.pak", r"\x.pak", r"Data\x.pak"]
                .into_iter()
                .any(absolute)
        );
    }

    #[test]
    fn cuts_paths_after_the_mod() {
        const ROOT: &str = "C:/Game/Data";
        let roots = [Box::from(ROOT.as_bytes())];
        let cut = |path: &'static str| {
            let path = format!("{ROOT}{path}");
            mod_folder(path.as_bytes(), &roots).map(|found| String::from_utf8_lossy(&found[ROOT.len()..]).into_owned())
        };
        assert_eq!(cut("/Public/A/Races/Races.lsx").as_deref(), Some("/Public/A"));
        assert_eq!(cut("/Public/A/").as_deref(), Some("/Public/A"));
        assert_eq!(cut("/Public/A").as_deref(), Some("/Public/A"));
        assert_eq!(cut("/Generated/Public/A/x").as_deref(), Some("/Generated/Public/A"));
        assert_eq!(cut("/Generated/Public"), None);
        assert_eq!(cut("/Public"), None);
        assert_eq!(cut("/"), None);
        assert_eq!(cut(""), None);
        assert_eq!(cut("2/Public/A/x"), None, "another folder that starts alike");
        assert_eq!(mod_folder(b"Public/A/x", &roots), None);
    }
}
