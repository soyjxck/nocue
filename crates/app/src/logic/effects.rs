// SPDX-License-Identifier: GPL-3.0-or-later
//! What happens to the colours when somebody goes from one effect to another. Which effects there are and what each of them needs is in
//! `EffectKind`.

use nocue_core::{
    color::Rgb,
    config::{EffectKind, EffectSettings},
};

const BLUE: Rgb = Rgb::new(0, 0x78, 0xFF);
const PURPLE: Rgb = Rgb::new(0x9B, 0x2C, 0xFF);
const PINK: Rgb = Rgb::new(0xFF, 0x2D, 0x87);
const GREEN: Rgb = Rgb::new(0x22, 0xD8, 0x5A);
const AMBER: Rgb = Rgb::new(0xFF, 0xB4, 0);

/// The colours this effect really uses. The others are kept for when the user goes back to one that uses more.
pub fn used(effect: &EffectSettings) -> &[Rgb] {
    let count = (*effect.kind.colors().end()).min(effect.colors.len());
    effect.colors.get(..count).unwrap_or_default()
}

/// The same settings with another effect. Colours that somebody has chosen stay, and those that came with an effect go with it.
pub fn dress(effect: &EffectSettings, kind: EffectKind) -> EffectSettings {
    let mut dressed = EffectSettings { kind, ..effect.clone() };
    if effect.kind == kind {
        return dressed;
    }
    let usual = EffectSettings::usual(kind).colors;
    let is_untouched = effect.colors == EffectSettings::usual(effect.kind).colors || effect.colors == EffectSettings::default().colors;
    // Red for hot and blue for cold means more than whatever colours were there.
    let means_something = matches!(kind, EffectKind::Temperature | EffectKind::Storm);
    if means_something || is_untouched {
        dressed.colors = usual;
    } else if effect.colors.len() < *kind.colors().start() {
        dressed.colors.extend(usual.iter().filter(|c| !effect.colors.contains(c)));
    }
    dressed
}

/// A colour to add that isn't there yet.
pub fn another(used: &[Rgb]) -> Rgb {
    [BLUE, PURPLE, PINK, GREEN, AMBER].into_iter().find(|c| !used.contains(c)).unwrap_or(Rgb::WHITE)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINE: [Rgb; 2] = [Rgb::new(1, 2, 3), Rgb::new(4, 5, 6)];

    fn effect(kind: EffectKind, colors: &[Rgb]) -> EffectSettings {
        EffectSettings { kind, colors: colors.to_vec(), ..Default::default() }
    }

    #[test]
    fn every_effect_can_be_chosen_from_every_other() {
        for from in EffectKind::ALL {
            for to in EffectKind::ALL {
                // The one that is there already stays as it is.
                let before = [EffectSettings::usual(from), effect(from, &MINE[..1])];
                for before in before.into_iter().take(if from == to { 1 } else { 2 }) {
                    let dressed = dress(&before, to);
                    assert_eq!(dressed.kind, to);
                    let count = used(&dressed).len();
                    assert!(to.colors().contains(&count), "{} to {}: {count}", from.name(), to.name());
                }
            }
        }
    }

    #[test]
    fn colours_that_somebody_chose_stay() {
        let wave = effect(EffectKind::ColorWave, &MINE);
        assert_eq!(dress(&wave, EffectKind::Spinner).colors, MINE);
        // One colour is shown, but the second one is not lost.
        let one = dress(&wave, EffectKind::Static);
        assert_eq!((used(&one), one.colors.len()), (&MINE[..1], 2));
        assert_eq!(dress(&dress(&wave, EffectKind::RainbowWave), EffectKind::Arc).colors, MINE, "also by way of one without colours");
        assert_eq!(
            dress(&wave, EffectKind::Temperature).colors,
            EffectSettings::usual(EffectKind::Temperature).colors,
            "they mean something"
        );
        let topped_up = dress(&effect(EffectKind::Static, &MINE[..1]), EffectKind::ColorWave);
        assert!(topped_up.colors.starts_with(&MINE[..1]) && topped_up.colors.len() > 1);
    }

    #[test]
    fn colours_that_came_with_an_effect_go_with_it() {
        let usual = |kind| EffectSettings::usual(kind).colors;
        assert_eq!(dress(&EffectSettings::usual(EffectKind::Breathing), EffectKind::Nebula).colors, usual(EffectKind::Nebula));
        assert_eq!(dress(&EffectSettings::default(), EffectKind::Marquee).colors, usual(EffectKind::Marquee));
        let by_way_of_the_rainbow = dress(&EffectSettings::usual(EffectKind::Breathing), EffectKind::RainbowWave);
        assert_eq!(dress(&by_way_of_the_rainbow, EffectKind::Arc).colors, usual(EffectKind::Arc));
    }

    #[test]
    fn added_colours_differ_from_the_ones_there() {
        assert_eq!(another(&[BLUE, PINK]), PURPLE);
        assert_eq!(another(&[BLUE, PURPLE, PINK, GREEN, AMBER]), Rgb::WHITE);
    }
}
