//! Which style dictionaries are kept, and when they may be used again.

/// `GameUI` value for the gamepad interface; keyboard and mouse is 0.
pub const GAMEPAD: i32 = 1;

/// Settings that decide which dictionaries the game loads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    /// Keyboard (0) or gamepad (1) interface.
    pub mode: i32,
    /// UI scaling option.
    pub scaling: u8,
    /// Colour-blind option.
    pub colour_blind: u8,
}

/// Kept dictionaries, one per interface mode. `T` is a handle that the caller holds a reference to.
#[derive(Debug)]
pub struct StyleCache<T> {
    kept: Vec<(Key, T)>,
}

impl<T: Copy + PartialEq> StyleCache<T> {
    /// An empty cache.
    #[must_use]
    pub const fn new() -> Self {
        Self { kept: Vec::new() }
    }

    /// Number of interface modes currently cached.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.kept.len()
    }

    /// The settings of the only set that is kept, if there is exactly one.
    #[must_use]
    pub fn only_key(&self) -> Option<Key> {
        match self.kept[..] {
            [(key, _)] => Some(key),
            _ => None,
        }
    }

    /// Whether no styles are currently cached.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.kept.is_empty()
    }

    /// The styles kept for `key`.
    #[must_use]
    pub fn get(&self, key: Key) -> Option<T> {
        self.kept
            .iter()
            .find_map(|&(kept, styles)| (kept == key).then_some(styles))
    }

    /// Keeps `styles` for `key`. The caller must release what comes back.
    #[must_use = "dropped styles must be released"]
    pub fn insert(&mut self, key: Key, styles: T) -> Vec<T> {
        let dropped = self.drop_where(|kept, _| kept.mode == key.mode);
        self.kept.push((key, styles));
        dropped
    }

    /// Drops sets loaded with other settings than `key`. The caller must release what comes back.
    #[must_use = "dropped styles must be released"]
    pub fn drop_other_settings(&mut self, key: Key) -> Vec<T> {
        self.drop_where(|kept, _| (kept.scaling, kept.colour_blind) != (key.scaling, key.colour_blind))
    }

    /// Drops every set except `live`. The caller must release what comes back.
    #[must_use = "dropped styles must be released"]
    pub fn drop_except(&mut self, live: Option<T>) -> Vec<T> {
        self.drop_where(|_, styles| Some(styles) != live)
    }

    fn drop_where(&mut self, mut unwanted: impl FnMut(Key, T) -> bool) -> Vec<T> {
        self.kept
            .extract_if(.., |&mut (key, styles)| unwanted(key, styles))
            .map(|(_, styles)| styles)
            .collect()
    }
}

impl<T: Copy + PartialEq> Default for StyleCache<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KBM: Key = Key {
        mode: 0,
        scaling: 0,
        colour_blind: 0,
    };
    const PAD: Key = Key { mode: GAMEPAD, ..KBM };

    const NONE: [u32; 0] = [];

    fn both() -> StyleCache<u32> {
        let mut cache = StyleCache::new();
        assert_eq!(cache.insert(KBM, 10), NONE);
        assert_eq!(cache.insert(PAD, 20), NONE);
        cache
    }

    #[test]
    fn keeps_one_set_per_mode() {
        let mut cache = both();
        assert_eq!(cache.get(KBM), Some(10));
        assert_eq!(cache.get(PAD), Some(20));
        assert_eq!(cache.insert(PAD, 21), [20]);
        assert_eq!(cache.get(PAD), Some(21));
    }

    #[test]
    fn other_settings_never_match() {
        let mut cache = both();
        let scaled = Key { scaling: 1, ..PAD };
        assert_eq!(cache.get(scaled), None);
        let filtered = Key { colour_blind: 2, ..KBM };
        assert_eq!(cache.get(filtered), None);
        assert_eq!(cache.drop_other_settings(scaled), [10, 20]);
        assert_eq!(cache.get(PAD), None);
    }

    #[test]
    fn matching_settings_survive() {
        let mut cache = both();
        assert_eq!(cache.drop_other_settings(PAD), NONE);
        assert_eq!(cache.get(KBM), Some(10));
    }

    #[test]
    fn mod_change_keeps_only_the_live_set() {
        let mut cache = both();
        assert_eq!(cache.only_key(), None);
        assert_eq!(cache.drop_except(Some(10)), [20]);
        assert_eq!(cache.only_key(), Some(KBM));
        assert_eq!(cache.get(KBM), Some(10));
        assert_eq!(cache.drop_except(None), [10]);
        assert_eq!(cache.get(KBM), None);
    }
}
