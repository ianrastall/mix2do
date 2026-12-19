//! The beats and bars of a playlist entry: the ones import found in the song, or a steady tempo,
//! as the user set them.

use super::project::Frames;

pub const BPM_RANGE: std::ops::RangeInclusive<f64> = 20.0..=400.0;
pub const BAR_RANGE: std::ops::RangeInclusive<i32> = 1..=16;
/// How often the found tempo may be doubled or halved.
pub const SCALE_RANGE: std::ops::RangeInclusive<i32> = -2..=2;

/// How an entry's beats are laid out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BeatSettings {
    /// A steady tempo; 0 follows the beats found in the song.
    pub bpm: f64,
    /// The found tempo is doubled this often, or halved when below 0.
    pub scale: i32,
    /// A bar starts here, in the track's own time. None: on the first beat found.
    pub anchor: Option<Frames>,
    /// Beats in a bar.
    pub bar: i32,
}

impl Default for BeatSettings {
    fn default() -> Self {
        Self { bpm: 0.0, scale: 0, anchor: None, bar: 4 }
    }
}

impl BeatSettings {
    pub fn valid(&self, length: Frames) -> bool {
        (self.bpm == 0.0 || BPM_RANGE.contains(&self.bpm))
            && SCALE_RANGE.contains(&self.scale)
            && BAR_RANGE.contains(&self.bar)
            && self.anchor.is_none_or(|a| (0..=length).contains(&a))
    }
}

/// An entry's beats over its whole track.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Beats {
    /// Track-local, in order.
    pub places: Vec<Frames>,
    /// The first of them that starts a bar.
    pub first_bar: usize,
    /// The usual tempo; 0 without beats.
    pub bpm: f64,
}

fn middle(mut gaps: Vec<f64>) -> f64 {
    if gaps.is_empty() {
        return 0.0;
    }
    let at = gaps.len() / 2;
    *gaps.select_nth_unstable_by(at, f64::total_cmp).1
}

fn gaps(places: &[f64]) -> Vec<f64> {
    places.windows(2).map(|w| w[1] - w[0]).collect()
}

fn nearest(places: &[f64], at: f64) -> usize {
    let after = places.partition_point(|p| *p < at);
    match after {
        0 => 0,
        n if n == places.len() || at - places[n - 1] <= places[n] - at => n - 1,
        n => n,
    }
}

/// The beats of a track of `length`, given the ones `found` in it. Empty when none were found and
/// no tempo is set.
pub fn lay_out(settings: &BeatSettings, found: &[Frames], length: Frames) -> Beats {
    let end = length as f64;
    // `bar` is the index of a beat that starts a bar.
    let (mut places, mut bar): (Vec<f64>, i64) = if settings.bpm > 0.0 {
        let start = settings.anchor.or(found.first().copied()).unwrap_or(0);
        (vec![start as f64, start as f64 + 60.0 * 96_000.0 / settings.bpm], 0)
    } else {
        if found.len() < 2 {
            return Beats::default();
        }
        let mut places: Vec<f64> = found.iter().map(|f| *f as f64).collect();
        let bar_at = settings.anchor.map_or(places[0], |a| a as f64);
        for _ in 0..settings.scale {
            let last = places[places.len() - 1];
            places = places.windows(2).flat_map(|w| [w[0], (w[0] + w[1]) / 2.0]).collect();
            places.push(last);
        }
        for _ in settings.scale..0 {
            let odd = nearest(&places, bar_at) % 2;
            if places.len() < 4 {
                break;
            }
            places = places.into_iter().skip(odd).step_by(2).collect();
        }
        let bar = nearest(&places, bar_at);
        let shift = bar_at - places[bar];
        for p in &mut places {
            *p += shift;
        }
        (places, bar as i64)
    };

    // On to both ends of the track at the tempo of the nearest eight beats.
    let few = places.len().min(9);
    let before = middle(gaps(&places[..few]));
    let after = middle(gaps(&places[places.len() - few..]));
    let first = places[0];
    let lead = (first / before).floor().max(0.0) as i64;
    let mut all: Vec<f64> = (1..=lead).rev().map(|i| first - i as f64 * before).collect();
    all.append(&mut places);
    bar += lead;
    let last = all[all.len() - 1];
    let known = all.len();
    all.extend((1..).map(|i| last + f64::from(i) * after).take_while(|p| *p <= end));
    let added = (all.len() - known) as i64;

    let bpm = if settings.bpm > 0.0 {
        settings.bpm
    } else {
        // A song played to a click has one tempo, and the mean tells it exactly.
        let usual = middle(gaps(&all));
        let mean = (last - first) / (all.len() as i64 - 1 - lead - added) as f64;
        60.0 * 96_000.0 / if (mean / usual - 1.0).abs() < 0.005 { mean } else { usual }
    };
    let outside = all.iter().take_while(|p| **p < 0.0).count();
    bar -= outside as i64;
    let places: Vec<Frames> = all[outside..].iter().take_while(|p| **p <= end).map(|p| p.round() as Frames).collect();
    if places.is_empty() {
        return Beats::default();
    }
    Beats { places, first_bar: bar.rem_euclid(i64::from(settings.bar.max(1))) as usize, bpm }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: i64 = 96_000;

    fn found() -> Vec<Frames> {
        (0..20).map(|i| 3 * S + i * S / 2).collect() // 120 BPM from 3 s to 12.5 s
    }

    #[test]
    fn found_beats_go_on_to_both_ends() {
        let b = lay_out(&BeatSettings::default(), &found(), 20 * S);
        assert_eq!(b.places, (0..=40).map(|i| i * S / 2).collect::<Vec<_>>());
        assert_eq!(b.first_bar, 2); // 3 s is the seventh beat, so bars start on the third
        assert!((b.bpm - 120.0).abs() < 1e-9);
        assert_eq!(lay_out(&BeatSettings::default(), &[], 20 * S), Beats::default());
    }

    #[test]
    fn a_bar_can_be_made_to_start_anywhere() {
        let settings = BeatSettings { anchor: Some(5 * S + 1000), bar: 3, ..BeatSettings::default() };
        let b = lay_out(&settings, &found(), 20 * S);
        let at = b.places.iter().position(|p| *p == 5 * S + 1000).unwrap();
        assert_eq!(at % 3, b.first_bar);
        assert!(b.places.windows(2).all(|w| w[1] - w[0] == S / 2));
    }

    #[test]
    fn the_found_tempo_can_be_doubled_and_halved() {
        let double = lay_out(&BeatSettings { scale: 1, ..BeatSettings::default() }, &found(), 20 * S);
        assert!((double.bpm - 240.0).abs() < 1e-9);
        assert!(double.places.contains(&(3 * S + S / 4)));
        let settings = BeatSettings { scale: -1, anchor: Some(3 * S + S / 2), ..BeatSettings::default() };
        let half = lay_out(&settings, &found(), 20 * S);
        assert!((half.bpm - 60.0).abs() < 1e-9);
        assert!(half.places.contains(&(3 * S + S / 2)) && !half.places.contains(&(3 * S)));
    }

    #[test]
    fn a_steady_tempo_needs_no_found_beats_and_does_not_drift() {
        let b = lay_out(&BeatSettings { bpm: 133.0, ..BeatSettings::default() }, &[], 601 * S);
        assert_eq!((b.places[0], b.first_bar), (0, 0));
        assert_eq!(b.places[1330], 600 * S);
        let after = BeatSettings { bpm: 60.0, anchor: Some(S / 4 + 5 * S), ..BeatSettings::default() };
        assert_eq!(lay_out(&after, &found(), 8 * S).places[0], S / 4);
        assert_eq!(lay_out(&after, &found(), 8 * S).first_bar, 1);
    }

    #[test]
    fn settings_have_limits() {
        let ok = BeatSettings::default();
        assert!(ok.valid(S));
        assert!(!BeatSettings { bpm: 5.0, ..ok }.valid(S));
        assert!(!BeatSettings { bpm: f64::NAN, ..ok }.valid(S));
        assert!(!BeatSettings { scale: 3, ..ok }.valid(S));
        assert!(!BeatSettings { bar: 0, ..ok }.valid(S));
        assert!(!BeatSettings { anchor: Some(S + 1), ..ok }.valid(S));
    }
}
