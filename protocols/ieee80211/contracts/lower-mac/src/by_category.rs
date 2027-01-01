//! A value for each access category, each under its category's name.
//!
//! The map is total: a category reaches its value through a total match,
//! with no index and no answer that it is absent. What a holder keeps for
//! the four queues (their rights, their places, their chains' buffers, a
//! lifetime each) is one of these, never an array whose order a reader
//! must know.

use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;

/// A `V` for each access category, by name.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ByCategory<V> {
    /// The best-effort category's.
    pub best_effort: V,
    /// The background category's.
    pub background: V,
    /// The video category's.
    pub video: V,
    /// The voice category's.
    pub voice: V,
}

impl<V> ByCategory<V> {
    /// The categories from the highest priority down: the order
    /// [`each`](Self::each) and [`map`](Self::map) visit them in.
    pub const ORDER: [WmmAccessCategory; 4] = [
        WmmAccessCategory::Voice,
        WmmAccessCategory::Video,
        WmmAccessCategory::BestEffort,
        WmmAccessCategory::Background,
    ];

    /// A map whose every value `make` gives for its category, made from
    /// the highest priority down.
    pub fn from_fn(mut make: impl FnMut(WmmAccessCategory) -> V) -> Self {
        let voice = make(WmmAccessCategory::Voice);
        let video = make(WmmAccessCategory::Video);
        let best_effort = make(WmmAccessCategory::BestEffort);
        let background = make(WmmAccessCategory::Background);
        Self {
            best_effort,
            background,
            video,
            voice,
        }
    }

    /// A map whose every value is `value`.
    pub const fn of_each(value: V) -> Self
    where
        V: Copy,
    {
        Self {
            best_effort: value,
            background: value,
            video: value,
            voice: value,
        }
    }

    /// The value of `category`.
    #[optimize(speed)] pub const fn at(&self, category: WmmAccessCategory) -> &V {
        match category {
            WmmAccessCategory::BestEffort => &self.best_effort,
            WmmAccessCategory::Background => &self.background,
            WmmAccessCategory::Video => &self.video,
            WmmAccessCategory::Voice => &self.voice,
        }
    }

    /// The same, lent.
    #[optimize(speed)] pub const fn at_mut(&mut self, category: WmmAccessCategory) -> &mut V {
        match category {
            WmmAccessCategory::BestEffort => &mut self.best_effort,
            WmmAccessCategory::Background => &mut self.background,
            WmmAccessCategory::Video => &mut self.video,
            WmmAccessCategory::Voice => &mut self.voice,
        }
    }

    /// Each value with its category, from the highest priority down.
    pub fn each(&self) -> impl Iterator<Item = (WmmAccessCategory, &V)> {
        [
            (WmmAccessCategory::Voice, &self.voice),
            (WmmAccessCategory::Video, &self.video),
            (WmmAccessCategory::BestEffort, &self.best_effort),
            (WmmAccessCategory::Background, &self.background),
        ]
        .into_iter()
    }

    /// The same, each value lent.
    pub fn each_mut(&mut self) -> impl Iterator<Item = (WmmAccessCategory, &mut V)> {
        [
            (WmmAccessCategory::Voice, &mut self.voice),
            (WmmAccessCategory::Video, &mut self.video),
            (WmmAccessCategory::BestEffort, &mut self.best_effort),
            (WmmAccessCategory::Background, &mut self.background),
        ]
        .into_iter()
    }

    /// The map of what `change` makes of each value with its category,
    /// from the highest priority down.
    pub fn map<W>(self, mut change: impl FnMut(WmmAccessCategory, V) -> W) -> ByCategory<W> {
        let Self {
            best_effort,
            background,
            video,
            voice,
        } = self;
        let voice = change(WmmAccessCategory::Voice, voice);
        let video = change(WmmAccessCategory::Video, video);
        let best_effort = change(WmmAccessCategory::BestEffort, best_effort);
        let background = change(WmmAccessCategory::Background, background);
        ByCategory {
            best_effort,
            background,
            video,
            voice,
        }
    }

    /// The map of each value lent.
    pub const fn as_ref(&self) -> ByCategory<&V> {
        ByCategory {
            best_effort: &self.best_effort,
            background: &self.background,
            video: &self.video,
            voice: &self.voice,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A category reaches its own value, read and lent, and the order of a
    /// walk is from the highest priority down.
    #[test]
    fn each_category_reaches_its_own_value() {
        let mut map = ByCategory::from_fn(|category| category as u8);
        for category in WmmAccessCategory::ALL {
            assert_eq!(*map.at(category), category as u8);
            *map.at_mut(category) += 10;
        }
        assert_eq!(
            map,
            ByCategory {
                best_effort: 10,
                background: 11,
                video: 12,
                voice: 13
            }
        );
        let walked: std::vec::Vec<_> = map
            .each()
            .map(|(category, value)| (category, *value))
            .collect();
        assert_eq!(
            walked,
            [
                (WmmAccessCategory::Voice, 13),
                (WmmAccessCategory::Video, 12),
                (WmmAccessCategory::BestEffort, 10),
                (WmmAccessCategory::Background, 11),
            ]
        );
        let order: std::vec::Vec<_> = map.each().map(|(category, _)| category).collect();
        assert_eq!(order, ByCategory::<u8>::ORDER);
        for (category, value) in map.each_mut() {
            *value = category as u8;
        }
        assert_eq!(
            map.as_ref().map(|_, value| *value),
            ByCategory::from_fn(|c| c as u8)
        );
    }

    /// `from_fn` and `map` call their maker from the highest priority down.
    #[test]
    fn makers_run_from_the_highest_priority_down() {
        let mut seen = std::vec::Vec::new();
        let map = ByCategory::from_fn(|category| {
            seen.push(category);
            seen.len()
        });
        assert_eq!(seen, ByCategory::<u8>::ORDER);
        assert_eq!(map.voice, 1);
        assert_eq!(map.background, 4);
        let mut mapped = std::vec::Vec::new();
        let _ = map.map(|category, value| mapped.push((category, value)));
        assert_eq!(
            mapped,
            [
                (WmmAccessCategory::Voice, 1),
                (WmmAccessCategory::Video, 2),
                (WmmAccessCategory::BestEffort, 3),
                (WmmAccessCategory::Background, 4),
            ]
        );
    }
}
