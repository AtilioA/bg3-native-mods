//! A quick check that a page is intact, so the game does not have to build it just to find out.

use quick_xml::{
    NsReader,
    escape::resolve_predefined_entity,
    events::{BytesStart, Event},
    name::ResolveResult,
};

/// Root elements that UI mods use for pages. Anything else is left for the game to judge.
const PAGE_ROOTS: [&[u8]; 4] = [b"UIWidget", b"Page", b"UserControl", b"Grid"];

/// Root elements allowed when pre-parsing style dictionaries and state machines.
const STYLE_ROOTS: [&[u8]; 6] = [
    b"ResourceDictionary",
    b"StateMachine",
    b"UIWidget",
    b"Page",
    b"UserControl",
    b"Grid",
];

/// Whether `page` is certainly a complete page. `false` only means "let the game decide".
#[must_use]
pub fn is_intact_page(page: &[u8]) -> bool {
    validate_and_scan(page, &PAGE_ROOTS, None)
}

/// Validates a style dictionary or state machine XAML file and extracts any `<ResourceDictionary Source="..."/>` URIs.
#[must_use]
pub fn extract_dictionary_sources(xaml: &[u8]) -> Option<Vec<String>> {
    let mut sources = Vec::new();
    validate_and_scan(xaml, &STYLE_ROOTS, Some(&mut sources)).then_some(sources)
}

/// Resolves a `<ResourceDictionary Source="..."/>` URI relative to `base`.
#[must_use]
pub fn resolve_uri(base: &str, source: &str) -> Option<String> {
    let source = source.trim();
    let source = source.strip_prefix("pack://application:,,,").unwrap_or(source);
    // Any other scheme is left to the game: asking it for a file that does not exist shows an error message.
    if source.is_empty() || source.contains(':') {
        return None;
    }
    if source.starts_with('/') {
        return Some(source.to_owned());
    }
    // Preserve any `/Assembly;component/` prefix while resolving relative segments.
    let (prefix, base_path) = if let Some(idx) = base.find(";component/") {
        let split = idx.checked_add(";component/".len())?;
        (base.get(..split)?, base.get(split..)?)
    } else {
        ("", base)
    };
    let mut parts: Vec<&str> = match base_path.rfind('/') {
        Some(slash) => base_path.get(..slash)?.split('/').filter(|s| !s.is_empty()).collect(),
        None => Vec::new(),
    };
    for seg in source.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(seg),
        }
    }
    if parts.is_empty() {
        return None;
    }
    let joined = parts.join("/");
    Some(format!("{prefix}{joined}"))
}

fn validate_and_scan(page: &[u8], allowed_roots: &[&[u8]], mut sources: Option<&mut Vec<String>>) -> bool {
    let Ok(page) = str::from_utf8(page) else {
        return false;
    };
    let mut reader = NsReader::from_str(page.trim_start_matches('\u{feff}'));
    reader.config_mut().check_comments = true;
    let mut depth = 0_usize;
    let mut roots = 0_usize;
    loop {
        let Ok(event) = reader.read_event() else {
            return false;
        };
        let intact = match &event {
            Event::Start(tag) | Event::Empty(tag) => {
                if depth == 0 {
                    roots = roots.saturating_add(1);
                }
                let local = tag.local_name();
                let root_ok = depth > 0 || allowed_roots.contains(&local.as_ref());
                if matches!(event, Event::Start(_)) {
                    depth = depth.saturating_add(1);
                }
                let ok = root_ok && is_intact_element(&reader, tag);
                if ok
                    && let Some(out) = sources.as_deref_mut()
                    && local.as_ref() == b"ResourceDictionary"
                {
                    for attr in tag.attributes().flatten() {
                        if attr.key.local_name().as_ref() == b"Source"
                            && let Ok(val) = attr.unescape_value()
                        {
                            out.push(val.into_owned());
                        }
                    }
                }
                ok
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                true
            }
            Event::Text(text) => depth > 0 || text.iter().all(u8::is_ascii_whitespace),
            Event::GeneralRef(entity) => {
                depth > 0
                    && (entity.is_char_ref()
                        || str::from_utf8(entity).is_ok_and(|name| resolve_predefined_entity(name).is_some()))
            }
            Event::CData(_) => depth > 0,
            Event::Decl(_) | Event::Comment(_) => true,
            Event::Eof => return depth == 0 && roots == 1,
            Event::PI(_) | Event::DocType(_) => false,
        };
        if !intact {
            return false;
        }
    }
}

/// Known prefixes, quoted and unique attributes, no stray `<` or unknown entity.
fn is_intact_element(reader: &NsReader<&[u8]>, tag: &BytesStart<'_>) -> bool {
    let known = |namespace: &ResolveResult<'_>| !matches!(namespace, ResolveResult::Unknown(_));
    known(&reader.resolver().resolve_element(tag.name()).0)
        && tag.attributes().all(|attribute| {
            attribute.is_ok_and(|attribute| {
                known(&reader.resolver().resolve_attribute(attribute.key).0)
                    && !attribute.value.contains(&b'<')
                    && attribute.unescape_value().is_ok()
            })
        })
}

#[cfg(test)]
mod tests {
    use super::{extract_dictionary_sources, is_intact_page, resolve_uri};

    #[test]
    fn extracts_and_resolves_dictionary_sources() {
        let xaml = br#"<ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation">
            <ResourceDictionary.MergedDictionaries>
                <ResourceDictionary Source="DefaultTheme_c.Styles.xaml"/>
                <ResourceDictionary Source="/Core;component/Library/CCLib_c.xaml"/>
                <ResourceDictionary Source="../Theme/Controller.Fonts.xaml"/>
            </ResourceDictionary.MergedDictionaries>
        </ResourceDictionary>"#;
        let sources = extract_dictionary_sources(xaml).unwrap();
        assert_eq!(
            sources,
            vec![
                "DefaultTheme_c.Styles.xaml",
                "/Core;component/Library/CCLib_c.xaml",
                "../Theme/Controller.Fonts.xaml",
            ]
        );
        assert_eq!(
            resolve_uri("Theme/DefaultTheme_c.xaml", "DefaultTheme_c.Styles.xaml").as_deref(),
            Some("Theme/DefaultTheme_c.Styles.xaml")
        );
        assert_eq!(
            resolve_uri("Theme/DefaultTheme_c.xaml", "/Core;component/Library/CCLib_c.xaml").as_deref(),
            Some("/Core;component/Library/CCLib_c.xaml")
        );
        assert_eq!(
            resolve_uri("/Core;component/Library/Libs_Controller.xaml", "CCLib_c.xaml").as_deref(),
            Some("/Core;component/Library/CCLib_c.xaml")
        );
        assert_eq!(
            resolve_uri("Theme/Scaling/ScaledMedium_c.xaml", "../Controller.Fonts.xaml").as_deref(),
            Some("Theme/Controller.Fonts.xaml")
        );
        let base = "/Core;component/Library/Libs_Controller.xaml";
        assert_eq!(
            resolve_uri(base, "pack://application:,,,/Core;component/Library/Tooltips.xaml").as_deref(),
            Some("/Core;component/Library/Tooltips.xaml")
        );
        assert_eq!(resolve_uri(base, "file:///C:/Tooltips.xaml"), None);
    }

    #[test]
    fn accepts_pages() {
        for page in [
            "<ls:UIWidget xmlns:ls=\"a\"><Grid Margin=\"1,2\"><!-- x --></Grid></ls:UIWidget>",
            "\u{feff}<?xml version=\"1.0\"?>\r\n<Page Title=\"a &amp; b\"/>\r\n",
            "<UserControl><TextBlock>a &lt; b</TextBlock></UserControl>",
        ] {
            assert!(is_intact_page(page.as_bytes()), "{page}");
        }
    }

    #[test]
    fn leaves_everything_doubtful_to_the_game() {
        for page in [
            "",
            "plain text",
            "<Page>",
            "<Page></Pag>",
            "<Page><Grid></Page></Grid>",
            "<Page/><Page/>",
            "<Page/>trailing",
            "<Page A=\"1\" A=\"2\"/>",
            "<Page A=1/>",
            "<Page A=\"<\"/>",
            "<Page",
            "<Page></Page><Grid>",
            "<!DOCTYPE x><Page/>",
            "<UnknownControl/>",
            "<ls:Page/>",
            "<Page x:Name=\"a\"/>",
            "<Page>&nbsp;</Page>",
            "<Page A=\"&nbsp;\"/>",
        ] {
            assert!(!is_intact_page(page.as_bytes()), "{page}");
        }
    }

    #[test]
    fn truncation_is_never_accepted() {
        let page = "<ls:UIWidget xmlns:ls=\"a\"><Grid Margin=\"1\"><A.B><C/></A.B></Grid></ls:UIWidget>";
        for end in 0..page.len() {
            assert!(!is_intact_page(&page.as_bytes()[..end]), "cut at {end}");
        }
        assert!(is_intact_page(page.as_bytes()));
    }
}
