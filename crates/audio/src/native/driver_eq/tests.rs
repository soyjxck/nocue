// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};

use super::*;

const RANGE: Range = Range { min: -12 * DB, max: 12 * DB, step: DB / 2 };
const GAINS: [f64; 10] = [-2.0; 10];

struct Fake {
    state: RefCell<State>,
    writes: RefCell<Vec<(usize, Vec<i32>)>>,
    fail_before: Option<usize>,
    fail_after: Option<usize>,
    clamp: Option<usize>,
    external_edit_after_restore: bool,
    disconnected: Cell<bool>,
}

impl Fake {
    fn new(uniform: bool) -> Self {
        let range = StereoRange::new([RANGE; 2]).unwrap();
        Self {
            state: RefCell::new(State { hz: vec![32, 500, 8_000], levels: [vec![-DB; 3], vec![-DB; 3]], range, uniform }),
            writes: RefCell::new(vec![]),
            fail_before: None,
            fail_after: None,
            clamp: None,
            external_edit_after_restore: false,
            disconnected: Cell::new(false),
        }
    }
}

impl Driver for Fake {
    fn read(&self, _last_channel: usize) -> Result<State, String> {
        if self.disconnected.get() {
            return Err("Disconnected".into());
        }
        let snapshot = self.state.borrow().clone();
        if self.external_edit_after_restore && self.writes.borrow().len() == 3 {
            self.state.borrow_mut().levels[1][0] = 0;
        }
        Ok(snapshot)
    }

    fn write(&self, channel: usize, levels: &[i32]) -> Result<(), String> {
        let mut state = self.state.borrow_mut();
        assert!(!self.disconnected.get());
        assert_eq!(state.hz.len(), levels.len());
        assert!(levels.iter().all(|&level| level <= 0 && state.range.accepts(level)));
        let mut writes = self.writes.borrow_mut();
        writes.push((channel, levels.to_vec()));
        let step = Some(writes.len());
        if self.fail_before == step {
            return Err("SET failed".into());
        }
        let actual = if self.clamp == step { vec![-3 * DB; 3] } else { levels.to_vec() };
        if state.uniform {
            assert_eq!(channel, 0);
            state.levels.fill(actual);
        } else {
            state.levels[channel] = actual;
        }
        if self.fail_after == step {
            return Err("SET returned an error after writing".into());
        }
        Ok(())
    }
}

#[test]
fn confirmed_windows_session_end_stops_the_audition_and_restores_both_channels() {
    use super::super::{WM_ENDSESSION, WM_QUERYENDSESSION, WPARAM, session_message};
    let fake = Fake::new(false);
    let original = fake.read(0).unwrap();
    let interrupted = Cell::new(false);
    let end = || interrupted.set(true);
    let changed = audition(
        &fake,
        GAINS,
        |_| Ok(true),
        || {
            assert_ne!(fake.read(0)?, original);
            assert_eq!(session_message(WM_QUERYENDSESSION, WPARAM(0), end).unwrap().0, 1);
            assert_eq!(session_message(WM_ENDSESSION, WPARAM(0), end).unwrap().0, 0);
            assert!(!interrupted.get());
            assert_eq!(session_message(WM_ENDSESSION, WPARAM(1), end).unwrap().0, 0);
            assert!(interrupted.get());
            Ok(())
        },
    );
    assert_eq!(changed, Ok(true));
    assert_eq!(fake.read(0).unwrap(), original);
    assert_eq!(fake.writes.borrow().len(), 4);
}

#[test]
fn curve_uses_log_frequency_actual_centres_and_downward_steps() {
    let range = StereoRange::new([RANGE; 2]).unwrap();
    let mut gains = [-4.0; 10];
    gains[0] = -8.0;
    gains[9] = -1.3;
    assert_eq!(
        curve(gains, &[20, 32, 45, 64, 16_000, 20_000], range).unwrap(),
        [-8 * DB, -8 * DB, -13 * DB / 2, -4 * DB, -3 * DB / 2, -3 * DB / 2]
    );
    assert_eq!(curve([0.; 10], &FREQUENCIES, range).unwrap(), [0; 10]);
    for invalid in [0.01, -12.01, -37.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(curve([invalid; 10], &FREQUENCIES, range).is_err());
    }
    assert!(StereoRange::new([RANGE, Range { step: 0, ..RANGE }]).is_err());
    assert!(Range { min: i32::MIN, max: i32::MAX, step: 1 }.accepts(i32::MAX));
}

#[test]
fn independent_steps_use_the_next_shared_cut_and_restore_both_channels() {
    let right = Range { min: -33 * DB / 4, max: 3 * DB, step: 3 * DB / 4 };
    let range = StereoRange::new([RANGE, right]).unwrap();
    assert_eq!(range.step, 3 * DB / 2);
    assert_eq!(range.limits(), "Both channels can use -7.50 to 0 dB in 1.50 dB steps.");
    assert_eq!(curve([-7.5; 10], &FREQUENCIES, range).unwrap(), [-15 * DB / 2; 10]);
    let fake = Fake::new(false);
    fake.state.borrow_mut().range = range;
    // -1 dB is only supported on the left, so it cannot safely be restored.
    assert!(audition(&fake, GAINS, |_| panic!(), || panic!()).is_err());
    fake.state.borrow_mut().levels.fill(vec![-3 * DB / 2; 3]);
    let before = fake.read(0).unwrap();
    let error = audition(&fake, [-8.; 10], |_| panic!(), || panic!()).unwrap_err();
    assert!(error.contains("-7.50 to 0 dB"));
    assert!(fake.writes.borrow().is_empty());
    assert_eq!(
        audition(
            &fake,
            GAINS,
            |preview| {
                assert!(preview.contains("1.50 dB steps"));
                assert!(preview.contains("32 Hz -3.00 dB"));
                Ok(true)
            },
            || {
                assert_eq!(fake.read(0)?.levels, [vec![-3 * DB; 3], vec![-3 * DB; 3]]);
                Ok(())
            }
        ),
        Ok(true)
    );
    assert_eq!(fake.read(0).unwrap(), before);
}

#[test]
fn changed_channel_limits_invalidate_confirmation_even_with_an_unchanged_intersection() {
    let fake = Fake::new(false);
    let wider = StereoRange::new([RANGE, Range { min: -15 * DB, ..RANGE }]).unwrap();
    let change = || {
        assert_eq!(fake.state.borrow().range.limits(), wider.limits());
        fake.state.borrow_mut().range = wider;
    };
    assert!(
        audition(
            &fake,
            GAINS,
            |_| {
                change();
                Ok(true)
            },
            || panic!()
        )
        .is_err()
    );
    assert!(fake.writes.borrow().is_empty());
    fake.state.borrow_mut().range = StereoRange::new([RANGE; 2]).unwrap();
    assert!(
        audition(
            &fake,
            GAINS,
            |_| Ok(true),
            || {
                change();
                Ok(())
            }
        )
        .is_err()
    );
    assert_eq!(fake.writes.borrow().len(), 2);
}

#[test]
fn invalid_or_incompatible_steps_fail_without_overflow() {
    let single_cut = |step: i32| Range { min: -step, max: 0, step };
    assert!(StereoRange::new([single_cut(2 * DB), single_cut(3 * DB)]).is_err());
    assert!(StereoRange::new([single_cut(i32::MAX), single_cut(i32::MAX - 1)]).is_err());
    for invalid in [Range { min: -1, ..RANGE }, Range { max: 1, ..RANGE }, Range { step: i32::MIN, ..RANGE }] {
        assert!(StereoRange::new([invalid, RANGE]).is_err());
    }
    let fine = StereoRange::new([Range { min: i32::MIN, max: i32::MAX, step: 1 }; 2]).unwrap();
    assert_eq!(fine.limits(), "Both channels can use -36.00 to 0 dB in 0.00002 dB steps.");
    assert_eq!(display(&[32, 64], &[-1, -2]), "32 Hz -0.00002 dB, 64 Hz -0.00003 dB");
}

#[test]
fn shared_step_matches_the_first_level_found_by_trying_both_ranges() {
    for a in 1..=16 {
        for b in 1..=16 {
            let left = Range { min: -8 * a, max: 0, step: a };
            let right = Range { min: -6 * b, max: 0, step: b };
            let first = (1..=128).find(|&cut| left.accepts(-cut) && right.accepts(-cut));
            assert_eq!(StereoRange::new([left, right]).ok().map(|r| r.step), first);
        }
    }
}

#[test]
fn confirmation_is_required_and_bound_to_snapshot() {
    let fake = Fake::new(false);
    assert_eq!(
        audition(
            &fake,
            GAINS,
            |preview| {
                assert!(preview.contains("32 Hz -1.00 dB"));
                assert!(preview.contains("8000 Hz -2.00 dB"));
                Ok(false)
            },
            || panic!()
        ),
        Ok(false)
    );
    assert!(audition(&fake, GAINS, |_| Err("Terminal closed".into()), || panic!()).is_err());
    assert!(
        audition(
            &fake,
            GAINS,
            |_| {
                fake.state.borrow_mut().levels[0][1] = 0;
                Ok(true)
            },
            || panic!()
        )
        .is_err()
    );
    assert!(fake.writes.borrow().is_empty());
}

#[test]
fn mismatched_boosted_unrestorable_or_identical_snapshots_never_prompt() {
    let fake = Fake::new(false);
    fake.state.borrow_mut().levels[1][0] = 0;
    assert!(audition(&fake, GAINS, |_| panic!(), || panic!()).is_err());
    for invalid in [DB, i32::MIN, -1, -13 * DB, -2 * DB] {
        fake.state.borrow_mut().levels.fill(vec![invalid; 3]);
        assert!(audition(&fake, GAINS, |_| panic!(), || panic!()).is_err());
    }
    assert!(fake.writes.borrow().is_empty());
}

#[test]
fn stereo_and_linked_controls_restore_exact_nonflat_levels() {
    for linked in [false, true] {
        let fake = Fake::new(linked);
        let before = fake.read(0).unwrap();
        assert_eq!(
            audition(
                &fake,
                GAINS,
                |_| Ok(true),
                || {
                    assert_eq!(fake.read(0)?.levels, [vec![-2 * DB; 3], vec![-2 * DB; 3]]);
                    Ok(())
                }
            ),
            Ok(true)
        );
        assert_eq!(fake.read(0).unwrap(), before);
        let channels: Vec<_> = fake.writes.borrow().iter().map(|(ch, _)| *ch).collect();
        assert_eq!(channels, if linked { vec![0, 0] } else { vec![0, 1, 1, 0] });
    }
}

#[test]
fn partial_failure_before_or_after_set_and_wait_failure_restore() {
    for (before, after) in [(Some(1), None), (Some(2), None), (None, Some(1)), (None, Some(2)), (None, None)] {
        let fake = Fake { fail_before: before, fail_after: after, ..Fake::new(false) };
        let original = fake.read(0).unwrap();
        assert!(
            audition(
                &fake,
                GAINS,
                |_| Ok(true),
                || {
                    assert_eq!((before, after), (None, None));
                    Err("Terminal closed".into())
                }
            )
            .is_err()
        );
        assert_eq!(fake.read(0).unwrap(), original);
    }
}

#[test]
fn silent_clamp_does_not_start_audition_or_overwrite_an_unknown_value() {
    let fake = Fake { clamp: Some(2), ..Fake::new(false) };
    let error = audition(&fake, GAINS, |_| Ok(true), || panic!()).unwrap_err();
    assert!(error.contains("restoration"));
    assert_eq!(fake.read(0).unwrap().levels, [vec![-DB; 3], vec![-3 * DB; 3]]);
    assert_eq!(fake.writes.borrow().len(), 3);
}

#[test]
fn another_clients_edit_is_preserved_on_exit() {
    for linked in [true, false] {
        let fake = Fake::new(linked);
        let result = audition(
            &fake,
            GAINS,
            |_| Ok(true),
            || {
                fake.state.borrow_mut().levels[0][0] = 0;
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(fake.read(0).unwrap().levels[0], [0, -2 * DB, -2 * DB]);
        if linked {
            assert_eq!(fake.writes.borrow().len(), 1);
        } else {
            assert_eq!(fake.read(0).unwrap().levels[1], [-DB; 3]);
        }
    }
}

#[test]
fn path_or_band_changes_block_restoration() {
    for disconnect in [true, false] {
        let fake = Fake::new(false);
        assert!(
            audition(
                &fake,
                GAINS,
                |_| Ok(true),
                || {
                    if disconnect {
                        fake.disconnected.set(true);
                    } else {
                        fake.state.borrow_mut().hz[1] = 600;
                    }
                    Ok(())
                }
            )
            .is_err()
        );
        assert_eq!(fake.writes.borrow().len(), 2);
    }
}

#[test]
fn late_edit_to_the_first_restored_channel_is_preserved_and_reported() {
    let fake = Fake { external_edit_after_restore: true, ..Fake::new(false) };
    assert!(audition(&fake, GAINS, |_| Ok(true), || Ok(())).is_err());
    assert_eq!(fake.read(0).unwrap().levels, [vec![-DB; 3], vec![0, -DB, -DB]]);
    assert_eq!(fake.writes.borrow().len(), 4);
}

#[test]
fn failed_restore_is_reported_and_other_channel_still_restored() {
    let fake = Fake { fail_before: Some(3), ..Fake::new(false) };
    assert!(audition(&fake, GAINS, |_| Ok(true), || Ok(())).unwrap_err().contains("restoration"));
    assert_eq!(fake.read(0).unwrap().levels, [vec![-DB; 3], vec![-2 * DB; 3]]);
}
