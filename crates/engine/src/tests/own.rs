// SPDX-License-Identifier: GPL-3.0-or-later
//! Rules for coolers that go on with them when nobody is there any more.
use std::time::Duration;

use nocue_core::{
    config::{ChannelRule, CoolingConfig, CurvePoint, MAX_POINTS, RuleKind},
    cooling::{Controlled, CoolingController, OwnRule, OwnRules, ProfileCatalog},
    device::{Abilities, ChannelKind, CoolingChannel, MIN_PUMP_PERCENT},
    sensor::{SensorSnapshot, ids},
    state::CoolingStatus,
};

use super::{
    Any, DEVICE, NOTHING, Readings, Rig, channel, controlled, controller_random::channels, coolant, cooler, curve, drawn, fixed,
    simulation::a_second_later, telling_temperatures, with, with_fans,
};
use crate::{
    Catalog, Controller,
    controller::BROKEN,
    own::{self, NO_COOLANT, Steps},
    rules,
};

/// As many as a Hydro Platinum has room for.
const ROOM: usize = 7;

fn with_room(most_points: usize) -> Abilities {
    Abilities { most_points, ..Default::default() }
}

fn own_rules(config: &CoolingConfig) -> OwnRules {
    Controller::new().rules(config, controlled(&cooler()), &SensorSnapshot::default(), &with_room(ROOM))
}

fn plain(points: &[CurvePoint]) -> Vec<(f64, u8)> {
    points.iter().map(|point| (point.temperature, point.percent)).collect()
}

/// What the cooler does by itself at this temperature.
fn speed(rule: &OwnRule, temperature: f64) -> f64 {
    match rule {
        OwnRule::Fixed(percent) => f64::from(*percent),
        OwnRule::Curve(points) => drawn(&plain(points), temperature),
    }
}

fn points(rules: &OwnRules, channel: u8) -> Vec<(f64, u8)> {
    match &rules.rules[&channel] {
        OwnRule::Curve(points) => plain(points),
        fixed => panic!("{fixed:?} is no curve"),
    }
}

/// The limits of the driver, which would refuse everything else.
#[track_caller]
fn assert_safe_for_ever(rule: &OwnRule, kind: ChannelKind, limit: f64, room: usize) {
    let OwnRule::Curve(points) = rule else {
        assert_eq!(*rule, OwnRule::Fixed(100), "a fixed speed goes on when the coolant is critical");
        return;
    };
    assert!((2..=room).contains(&points.len()), "{} points, and there is room for {room}", points.len());
    assert!(points.windows(2).all(|pair| pair[0].temperature < pair[1].temperature && pair[0].percent <= pair[1].percent), "{points:?}");
    assert!(points.iter().all(|point| point.temperature.fract() == 0.0 && point.temperature >= 0.0), "{points:?}");
    let (first, last) = (points[0], points[points.len() - 1]);
    assert!(last.percent == 100 && last.temperature <= limit.min(60.0), "{points:?} with a limit of {limit}");
    assert!(kind == ChannelKind::Fan || first.percent >= MIN_PUMP_PERCENT, "{points:?}");
}

/// Any settings, any channels, any room: never below the profile, and no cooler has to refuse it.
fn any_profile_is_safe_for_ever(seed: u64) {
    let mut any = Any(seed);
    let mut controller = Controller::new();
    let (mut curves, mut replaced, mut rpm) = (0, 0, 0);
    for round in 0..1500 {
        let (config, channels) = (any.cooling(), channels(&mut any));
        let room = any.one(&[ROOM, ROOM, ROOM, 0, 1, 2, 3, 6, 20]);
        let own = controller.rules(&config, controlled(&channels), &SensorSnapshot::default(), &with_room(room));
        assert_ne!(own.reason, BROKEN, "round {round}");
        assert_eq!(own.rules.len(), channels.iter().map(|channel| channel.index).collect::<std::collections::BTreeSet<_>>().len());
        let profile = Catalog.resolve(&rules::cooling(config.clone()));
        let limit = if config.critical_coolant.is_finite() { config.critical_coolant.clamp(45.0, 55.0) } else { 52.0 };
        let mut is_replaced = false;
        for channel in &channels {
            let (rule, given) = (profile.rule(DEVICE, channel), &own.rules[&channel.index]);
            assert_safe_for_ever(given, channel.kind, limit, room);
            // What the profile wants there, worked out here again. A curve over anything else becomes the Balanced one, because a profile of the
            // user's own has no other character, and those of noCUE only follow the coolant.
            let least = if channel.kind == ChannelKind::Pump { 50.0 } else { 0.0 };
            let (wanted, least) = match rule.kind {
                RuleKind::Fixed => (vec![(0.0, rule.fixed_percent)], least),
                RuleKind::Curve if rule.sensor_id == ids::COOLANT => (plain(&rule.points), least),
                RuleKind::Rpm | RuleKind::Curve => {
                    is_replaced = true;
                    rpm += usize::from(rule.kind == RuleKind::Rpm);
                    let balanced = &Catalog.built_in()[1];
                    let usual = if channel.kind == ChannelKind::Pump { &balanced.pump } else { &balanced.fans };
                    let slowest = rule.points.iter().map(|point| f64::from(point.percent)).fold(100.0, f64::min);
                    (plain(&usual.points), if rule.kind == RuleKind::Rpm { least } else { slowest.max(least) })
                }
            };
            let wanted = |temperature: f64| if temperature >= limit { 100.0 } else { drawn(&wanted, temperature).max(least) };
            let is_single = channels.iter().filter(|other| other.index == channel.index).count() == 1;
            for temperature in telling_temperatures(&if let OwnRule::Curve(points) = given { plain(points) } else { Vec::new() }) {
                let (is, goal) = (speed(given, temperature), wanted(temperature));
                assert!(is >= goal - 1e-6, "round {round}: {is} instead of {goal} at {temperature} °C, {rule:?} became {given:?}");
                // With room for all points it is at most a degree early, and rounded up. Only the step up to full speed takes the last degree.
                let early = if temperature > limit.floor() - 1.0 { 100.0 } else { wanted(temperature + 1.0) + 1.0 };
                assert!(room < 20 || !is_single || is <= early, "round {round}: {is} at {temperature} °C, {rule:?} became {given:?}");
            }
            curves += usize::from(matches!(given, OwnRule::Curve(_)));
        }
        assert_eq!(own.reason.is_empty(), !is_replaced, "round {round}: {own:?}");
        replaced += usize::from(is_replaced);
        // The same question has the same answer, whoever is asked, and whatever was asked before.
        assert_eq!(
            Controller::new().rules(&config, controlled(&channels), &SensorSnapshot::default(), &with_room(room)),
            own,
            "round {round}"
        );
    }
    assert!(curves > 2000 && replaced > 100 && rpm > 0, "{curves} curves, {replaced} replaced, {rpm} RPM targets");
}

macro_rules! seeds {
    ($($name:ident: $seed:expr),*) => {$(
        #[test]
        fn $name() {
            any_profile_is_safe_for_ever($seed);
        }
    )*};
}

seeds!(any_profile_is_safe_for_ever_1: 1, any_profile_is_safe_for_ever_2: 20_261_230, any_profile_is_safe_for_ever_3: 424_242);

#[test]
fn a_profile_goes_into_the_cooler_as_it_is() {
    for profile in Catalog.built_in() {
        let own = own_rules(&CoolingConfig { active_profile_id: profile.id.clone(), ..Default::default() });
        assert_eq!(own.reason, "", "{}", profile.name);
        for channel in cooler() {
            let rule = profile.rule(DEVICE, &channel);
            let same = if rule.kind == RuleKind::Fixed { OwnRule::Fixed(100) } else { OwnRule::Curve(rule.points.clone()) };
            assert_eq!(own.rules[&channel.index], same, "{} {channel:?}", profile.name);
        }
    }
}

#[test]
fn everything_is_at_full_speed_from_the_critical_temperature_on() {
    let quiet = CoolingConfig { active_profile_id: "quiet".into(), critical_coolant: 45.0, ..Default::default() };
    assert_eq!(points(&own_rules(&quiet), 1), [(30.0, 25), (36.0, 30), (41.0, 50), (44.0, 68), (45.0, 100)]);
    // Also what never changes otherwise, and what would only begin later.
    let own = own_rules(&with(fixed(40), curve(ids::COOLANT, &[(70.0, 60), (90.0, 100)]), &[(2, fixed(100)), (3, fixed(0))]));
    assert_eq!(points(&own, 0), [(51.0, 60), (52.0, 100)]);
    assert_eq!(points(&own, 1), [(51.0, 40), (52.0, 100)]);
    assert_eq!(own.rules[&2], OwnRule::Fixed(100));
    assert_eq!(points(&own, 3), [(51.0, 0), (52.0, 100)]);
    // Half a degree counts as the one below it.
    let config = CoolingConfig { critical_coolant: 48.5, ..with_fans(curve(ids::COOLANT, &[(30.5, 40), (40.0, 60), (47.9, 80)])) };
    assert_eq!(points(&own_rules(&config), 1), [(30.0, 40), (40.0, 60), (47.0, 80), (48.0, 100)]);
    // The settings stop at 55 °C. If they ever go further, the coolers do not: their drivers refuse everything above 60.
    let own = own::rules(&with_fans(fixed(40)).profiles[0], 75.0, controlled(&cooler()), &with_room(ROOM), &mut Steps::default());
    assert_eq!(points(&own, 1), [(59.0, 40), (60.0, 100)]);
}

#[test]
fn a_pump_never_goes_below_its_minimum() {
    let slow = curve(ids::COOLANT, &[(20.0, 0), (40.0, 100)]);
    let own = own_rules(&with(slow.clone(), ChannelRule::default(), &[]));
    assert_eq!(points(&own, 1), [(20.0, 0), (40.0, 100)]);
    // A rule for a single channel does not know that it is a pump, so there the curve still begins at 0.
    let mut config = with_fans(fixed(50));
    config.profiles[0].overrides.insert(format!("{DEVICE}/0"), slow);
    assert_eq!(points(&own_rules(&config), 0), [(30.0, 50), (40.0, 100)]);
}

#[test]
fn rules_for_a_device_and_for_a_channel_count_as_always() {
    let mut config = with_fans(fixed(30));
    let overrides = &mut config.profiles[0].overrides;
    overrides.insert(DEVICE.into(), fixed(40));
    overrides.insert(format!("{DEVICE}/2"), fixed(50));
    overrides.insert("3".into(), fixed(60));
    overrides.insert("other:DEVICE/4".into(), fixed(70));
    let own = own_rules(&config);
    assert_eq!([1, 2, 3, 4].map(|channel| speed(&own.rules[&channel], 30.0)), [40.0, 50.0, 60.0, 40.0]);
}

/// Sixteen points that somebody drew by hand, in a cooler with room for seven.
#[test]
fn a_curve_with_too_many_points_stays_close_and_is_never_slower() {
    let drawn_by_hand = [
        (20.0, 20),
        (24.0, 22),
        (27.0, 25),
        (29.0, 25),
        (31.0, 28),
        (33.0, 34),
        (35.0, 38),
        (37.0, 45),
        (38.0, 46),
        (40.0, 55),
        (42.0, 61),
        (43.0, 70),
        (45.0, 78),
        (47.0, 85),
        (49.0, 96),
        (50.0, 100),
    ];
    assert_eq!(drawn_by_hand.len(), MAX_POINTS);
    let own = own_rules(&with_fans(curve(ids::COOLANT, &drawn_by_hand)));
    let above = |temperature: f64| speed(&own.rules[&1], temperature) - drawn(&drawn_by_hand, temperature);
    let above: Vec<_> = (0..=600).map(|tenth| above(f64::from(tenth) / 10.0)).collect();
    assert_eq!(points(&own, 1).len(), ROOM);
    // The last bit of a number may be wrong.
    assert!(above.iter().all(|above| (-1e-9..3.0 + 1e-9).contains(above)), "{:?}: {above:?}", points(&own, 1));
}

/// These are wilder than what people draw. How close the best curve would come takes far too long to work out here, see `thin_out`.
#[test]
fn shorter_curves_stay_close_on_average() {
    let mut any = Any(7);
    let mut sum = 0.0;
    for _ in 0..400 {
        let mut speeds: Vec<_> = (0..12).map(|_| 20 + any.below(80) as u8).collect();
        speeds.sort_unstable();
        let mut temperatures: Vec<_> = (20..50).map(f64::from).collect();
        while temperatures.len() > speeds.len() {
            temperatures.remove(any.below(temperatures.len()));
        }
        let given: Vec<_> = temperatures.into_iter().zip(speeds).chain([(51.0, 100)]).collect();
        let own = own_rules(&with_fans(curve(ids::COOLANT, &given)));
        sum += (0..51).map(f64::from).map(|t| speed(&own.rules[&1], t) - drawn(&given, t)).sum::<f64>() / 51.0;
    }
    let average = sum / 400.0;
    assert!((0.0..0.6).contains(&average), "{average} points of speed above the curves");
}

#[test]
fn what_the_cooler_cannot_measure_is_replaced_by_the_balanced_curve() {
    let balanced = plain(&Catalog.built_in()[1].fans.points);
    let by = |sensor: &str| own_rules(&with_fans(curve(sensor, &[(40.0, 0), (80.0, 100)])));
    let text = |what: &str| format!("This cooler can only follow its own coolant, so it uses the Balanced curve where you chose {what}.");
    for (sensor, name) in [
        (ids::CPU_TEMPERATURE, "the CPU temperature"),
        (ids::GPU_LOAD, "the GPU load"),
        (ids::GPU_HOTSPOT, "the GPU hot spot"),
        (ids::COOLER_PROBE, "the probe"),
        ("other:DEVICE/probe2", "the probe"),
        ("other:DEVICE/coolant", "the coolant of another cooler"),
        ("gone", "another sensor"),
    ] {
        let own = by(sensor);
        assert_eq!(points(&own, 1), balanced, "{sensor}");
        assert_eq!(own.reason, text(name));
    }
    // Its own coolant has two names.
    for sensor in [ids::COOLANT.to_owned(), format!("{DEVICE}/coolant")] {
        let own = by(&sensor);
        assert_eq!((points(&own, 1), own.reason.as_str()), (vec![(40.0, 0), (51.0, 28), (52.0, 100)], ""), "{sensor}");
    }
    // The pump has a curve of its own, and nothing gets slower than the user ever wanted it.
    let config = with(curve(ids::CPU_LOAD, &[(0.0, 45), (100.0, 90)]), curve(ids::CPU_TEMPERATURE, &[(30.0, 80), (70.0, 100)]), &[]);
    let own = own_rules(&config);
    assert_eq!(points(&own, 0), [(36.0, 80), (40.0, 85), (48.0, 100)]);
    assert_eq!(points(&own, 1), [(35.0, 45), (40.0, 65), (45.0, 90), (48.0, 100)]);
    assert_eq!(own.reason, text("the CPU load and the CPU temperature"));
}

#[test]
fn a_cooler_without_coolant_or_with_a_channel_twice_gets_full_speed() {
    let channels = cooler();
    let own = Controller::new().rules(
        &with_fans(fixed(40)),
        Controlled { has_coolant: false, ..controlled(&channels) },
        &SensorSnapshot::default(),
        &with_room(ROOM),
    );
    assert_eq!(own.reason, NO_COOLANT);
    assert!(own.rules.len() == 7 && own.rules.values().all(|rule| *rule == OwnRule::Fixed(100)));

    let twice = [channel(1, ChannelKind::Fan), channel(1, ChannelKind::Pump), channel(2, ChannelKind::Fan), channel(2, ChannelKind::Fan)];
    let own = Controller::new().rules(&with(fixed(40), fixed(70), &[]), controlled(&twice), &SensorSnapshot::default(), &with_room(ROOM));
    assert_eq!(own.rules[&1], OwnRule::Fixed(100));
    assert_eq!(points(&own, 2), [(51.0, 40), (52.0, 100)]);
}

#[test]
fn a_mistake_ends_at_full_speed() {
    let mut controller = Controller::new();
    controller.break_down = true;
    let own = controller.rules(&CoolingConfig::default(), controlled(&cooler()), &SensorSnapshot::default(), &with_room(ROOM));
    assert_eq!(own.reason, BROKEN);
    assert!(own.rules.len() == 7 && own.rules.values().all(|rule| *rule == OwnRule::Fixed(100)));
}

/// It is asked every second as well, for the alarms, and must not notice.
#[test]
fn decisions_stay_the_same_whether_somebody_asks_for_the_rules_or_not() {
    let mut any = Any(3);
    let configs = [CoolingConfig::default(), with_fans(curve(ids::CPU_TEMPERATURE, &[(40.0, 20), (90.0, 100)])), any.cooling()];
    let (mut asked, mut left_alone) = (Rig::new(configs[0].clone()), Rig::new(configs[0].clone()));
    for pass in 0..600 {
        let config = configs[pass / 40 % 3].clone();
        (asked.config, left_alone.config) = (config.clone(), config);
        let mut readings = coolant(any.between(25.0, 54.0)).cpu(any.between(30.0, 95.0));
        if any.chance(0.2) {
            readings.coolant = None;
        }
        let channels = cooler();
        let own =
            asked.controller.rules(&configs[any.below(3)], controlled(&channels), &SensorSnapshot::default(), &with_room(any.below(9)));
        assert_eq!(own.rules.len(), 7);
        assert_eq!(asked.pass(readings), left_alone.pass(readings), "pass {pass}");
    }
    assert_eq!(asked.now, left_alone.now + Duration::ZERO);
}

// A pump that only knows a few speeds

/// The three speeds that the maker of the Hydro Platinum has given its pump: Quiet, Balanced and Extreme.
const SPEEDS: [u8; 3] = [50, 67, 100];

fn three_speeds() -> Abilities {
    Abilities { most_points: ROOM, steps: [(0, SPEEDS.to_vec())].into() }
}

/// Such a cooler, asked once a second as the loop does it.
struct Platinum {
    controller: Controller,
    config: CoolingConfig,
    now: Duration,
    /// The pump and one fan.
    channels: Vec<CoolingChannel>,
}

impl Platinum {
    fn new(config: CoolingConfig) -> Self {
        let channels = vec![channel(0, ChannelKind::Pump), channel(1, ChannelKind::Fan)];
        Self { controller: Controller::new(), config, now: Duration::from_secs(100), channels }
    }

    fn pump(rule: ChannelRule) -> Self {
        Self::new(with(fixed(40), rule, &[]))
    }

    /// The speed of the pump, and what the first fan does by itself.
    fn ask(&mut self, readings: Readings) -> (u8, OwnRule) {
        self.now += Duration::from_secs(1);
        let own = self.controller.rules(&self.config, controlled(&self.channels), &readings.snapshot(self.now), &three_speeds());
        let OwnRule::Fixed(duty) = own.rules[&0] else { panic!("{own:?}") };
        assert!(SPEEDS.contains(&duty), "{duty}");
        (duty, own.rules[&1].clone())
    }

    fn at(&mut self, temperature: f64) -> u8 {
        self.ask(coolant(temperature)).0
    }

    /// How it goes on at this temperature: every speed, and for how many seconds.
    fn stay(&mut self, temperature: f64, seconds: usize) -> Vec<(u8, usize)> {
        let mut all: Vec<(u8, usize)> = Vec::new();
        for _ in 0..seconds {
            let duty = self.at(temperature);
            match all.last_mut() {
                Some((last, count)) if *last == duty => *count += 1,
                _ => all.push((duty, 1)),
            }
        }
        all
    }

    /// A whole pass of the loop, which only asks for rules when the decision is a normal one.
    fn pass(&mut self, readings: Readings) -> u8 {
        let snapshot = readings.snapshot(self.now + Duration::from_secs(1));
        let decision = self.controller.decide(&self.config, controlled(&self.channels), &snapshot);
        if decision.status == CoolingStatus::Normal {
            return self.ask(readings).0;
        }
        self.now = snapshot.at;
        decision.duties[&0]
    }
}

/// From 50% at 30 °C to 100% at 40 °C, so the borders are at 30 and 33.4 °C.
fn steep() -> ChannelRule {
    curve(ids::COOLANT, &[(30.0, 50), (40.0, 100)])
}

#[test]
fn a_pump_with_three_speeds_takes_the_next_one_up() {
    let built_in = |id: &str| CoolingConfig { active_profile_id: id.into(), ..Default::default() };
    let pump = |rule| with(fixed(40), rule, &[]);
    for (config, coolant, duty) in [
        (built_in("quiet"), 25.0, 67),
        (built_in("quiet"), 34.6, 67),
        (built_in("quiet"), 34.7, 100),
        // Its curve begins at 70%.
        (built_in("balanced"), 25.0, 100),
        (built_in("performance"), 25.0, 100),
        (built_in("max"), 25.0, 100),
        (pump(fixed(0)), 30.0, 50),
        (pump(fixed(50)), 30.0, 50),
        (pump(fixed(51)), 30.0, 67),
        (pump(fixed(67)), 30.0, 67),
        (pump(fixed(68)), 30.0, 100),
        (pump(steep()), 30.0, 50),
        (pump(steep()), 33.4, 67),
        (pump(steep()), 33.5, 100),
        // Five degrees below the limit nothing but the highest one will do, whatever the profile says.
        (pump(fixed(50)), 46.9, 50),
        (pump(fixed(50)), 47.0, 100),
        (CoolingConfig { critical_coolant: 45.0, ..pump(fixed(50)) }, 40.0, 100),
        // The processor is nothing that the cooler could follow, so it is the Balanced curve, and at least the lowest speed of this one.
        (pump(curve(ids::CPU_TEMPERATURE, &[(30.0, 50), (90.0, 60)])), 20.0, 100),
    ] {
        let mut cooler = Platinum::new(config.clone());
        assert_eq!(cooler.at(coolant), duty, "{coolant} °C, {:?}", Catalog.resolve(&config).pump);
    }
    // The fans have curves of their own all the same.
    let (_, fan) = Platinum::new(built_in("quiet")).ask(coolant(30.0));
    assert_eq!(fan, OwnRule::Curve(Catalog.built_in()[0].fans.points.clone()));
}

#[test]
fn it_goes_up_at_once_and_down_slowly_and_one_after_the_other() {
    let mut cooler = Platinum::pump(steep());
    assert_eq!([30.0, 31.0, 36.0].map(|temperature| cooler.at(temperature)), [50, 67, 100]);
    assert_eq!(cooler.stay(20.0, 300), [(100, 60), (67, 61), (50, 179)]);
    // A lower one has to be enough for coolant that is two degrees warmer, and for the whole minute.
    cooler.at(36.0);
    assert_eq!(cooler.stay(31.5, 600), [(100, 600)]);
    assert_eq!(cooler.stay(31.3, 50), [(100, 50)]);
    assert_eq!(cooler.at(31.5), 100);
    assert_eq!(cooler.stay(31.3, 600), [(100, 60), (67, 540)]);
}

/// With the coolant right at a border the sensor alone could make it go up and down every second.
#[test]
fn it_does_not_go_to_and_fro_at_a_border() {
    let mut any = Any(11);
    for border in [30.0, 33.4] {
        for (swing, period) in [(0.0, 60.0), (0.9, 300.0), (0.9, 1800.0)] {
            let mut cooler = Platinum::pump(steep());
            let duties: Vec<_> = (0..7200)
                .map(|second| {
                    let wave = swing * (f64::from(second) / period * std::f64::consts::TAU).sin();
                    cooler.at(((border + wave + any.between(-0.1, 0.1)) * 10.0).round() / 10.0)
                })
                .collect();
            let changes = duties.windows(2).filter(|pair| pair[0] != pair[1]).count();
            assert!(changes <= 1, "{changes} changes in two hours around {border} °C, {swing} °C up and down in {period} s");
        }
    }
}

/// The pump has a say in how warm the coolant gets, so it could talk itself into going up and down for ever. At no load it does.
fn settles_at_every_load(config: &CoolingConfig, expected: &[u8]) {
    let mut speeds = std::collections::BTreeSet::new();
    for watts in (40..=260).step_by(10) {
        let mut cooler = Platinum::new(config.clone());
        let (mut coolant_now, mut fan, mut pump) = (27.5, 40.0, 67);
        let duties: Vec<_> = (0..3600)
            .map(|_| {
                coolant_now = a_second_later(coolant_now, f64::from(watts), fan, f64::from(pump), 24.0);
                let (duty, rule) = cooler.ask(coolant((coolant_now * 10.0).round() / 10.0));
                (pump, fan) = (duty, speed(&rule, coolant_now));
                duty
            })
            .collect();
        let changes = |duties: &[u8]| duties.windows(2).filter(|pair| pair[0] != pair[1]).count();
        assert!(changes(&duties) <= 2 && changes(&duties[1500..]) == 0, "{watts} W: {} changes in an hour", changes(&duties));
        speeds.insert(pump);
    }
    assert_eq!(speeds.into_iter().collect::<Vec<_>>(), expected, "the loads reach all of them");
}

#[test]
fn at_every_load_it_settles_with_quiet() {
    settles_at_every_load(&CoolingConfig { active_profile_id: "quiet".into(), ..Default::default() }, &[67, 100]);
}

#[test]
fn at_every_load_it_settles_with_all_three_speeds() {
    settles_at_every_load(&with(fixed(40), steep(), &[]), &SPEEDS);
}

#[test]
fn a_missing_reading_changes_nothing_for_two_passes_and_then_it_is_the_highest_speed() {
    let mut cooler = Platinum::pump(steep());
    assert_eq!(cooler.at(25.0), 50);
    for _ in 0..5 {
        assert_eq!([NOTHING, NOTHING, coolant(25.0)].map(|readings| cooler.ask(readings).0), [50; 3]);
    }
    assert_eq!([(); 4].map(|()| cooler.ask(NOTHING).0), [50, 50, 100, 100]);
    assert_eq!(cooler.stay(25.0, 200), [(100, 60), (67, 61), (50, 79)]);
    // Nobody has ever heard from it.
    assert_eq!(Platinum::pump(steep()).ask(NOTHING).0, 100);
}

/// The loop does not ask here while everything runs at full speed for safety, and the pump must not drop as soon as that is over.
#[test]
fn after_full_speed_for_safety_it_comes_down_slowly_too() {
    let cold = coolant(25.0);
    // The sensor comes and goes.
    let mut cooler = Platinum::pump(steep());
    assert_eq!(cooler.pass(cold), 50);
    assert_eq!([NOTHING, NOTHING, NOTHING, cold, cold].map(|readings| cooler.pass(readings)), [50, 50, 100, 100, 100]);
    let duties: Vec<_> = (0..200).map(|_| cooler.pass(cold)).collect();
    assert_eq!((duties[..58].iter().all(|duty| *duty == 100), duties[58], duties[199]), (true, 67, 50), "{duties:?}");
    // The same at the start. Without a failure it goes straight to its speed.
    let mut cooler = Platinum::pump(steep());
    assert_eq!([NOTHING, cold, cold].map(|readings| cooler.pass(readings)), [100; 3]);
    cooler.controller.reset();
    assert_eq!(cooler.pass(cold), 50);
    // Critical: up in good time, and down again a minute after it is over.
    let mut cooler = Platinum::pump(fixed(50));
    let duties = [46.0, 47.0, 53.0, 50.0, 47.0, 46.0, 44.0].map(|temperature| cooler.pass(coolant(temperature)));
    assert_eq!(duties, [50, 100, 100, 100, 100, 100, 100]);
    assert_eq!(cooler.stay(44.0, 200)[1..], [(67, 61), (50, 80)]);
}

#[test]
fn another_speed_for_the_pump_is_heard_at_once_and_one_for_the_fans_changes_nothing() {
    let mut cooler = Platinum::pump(fixed(100));
    assert_eq!(cooler.at(25.0), 100);
    cooler.config = with(fixed(40), fixed(60), &[]);
    assert_eq!(cooler.at(25.0), 67);
    cooler.config = with(fixed(40), steep(), &[]);
    assert_eq!([25.0, 36.0, 25.0].map(|temperature| cooler.at(temperature)), [50, 100, 100]);
    cooler.config = with(fixed(90), steep(), &[]);
    assert_eq!(cooler.stay(25.0, 70), [(100, 59), (67, 11)], "the minute goes on");
}

/// What it does has to be right for any steps, any channel and any settings, whatever was asked in between.
#[test]
fn any_channel_with_steps_gets_one_that_is_enough_and_never_goes_down_twice_in_a_minute() {
    let mut any = Any(20_261_230);
    let (mut up, mut down, mut rpm) = (0, 0, 0);
    for _ in 0..300 {
        let mut steps: Vec<u8> = (0..1 + any.below(4)).map(|_| 50 + any.below(51) as u8).collect();
        steps.sort_unstable();
        steps.dedup();
        let highest = *steps.last().unwrap();
        let abilities = Abilities { most_points: ROOM, steps: [(0, steps.clone()), (3, steps.clone())].into() };
        // Clean already, or a NaN in them would have them cleaned again for every question.
        let config = rules::cooling(any.cooling());
        let channels = [channel(0, ChannelKind::Pump), channel(3, ChannelKind::Fan)];
        let (profile, limit) = (Catalog.resolve(&config), config.critical_coolant);
        let mut controller = Controller::new();
        let (mut before, mut last_down) = ([0, 0], [None::<u64>; 2]);
        let mut temperature = any.between(20.0, 45.0);
        for second in 0..600_u64 {
            temperature = (temperature + any.between(-0.6, 0.6)).clamp(18.0, 50.0);
            let snapshot = coolant(temperature).snapshot(Duration::from_secs(second));
            let own = controller.rules(&config, controlled(&channels), &snapshot, &abilities);
            for (at, channel) in channels.iter().enumerate() {
                let OwnRule::Fixed(duty) = own.rules[&channel.index] else { panic!("{own:?}") };
                assert!(steps.contains(&duty));
                // What the profile wants, worked out here again.
                let (rule, kind) = (profile.rule(DEVICE, channel), channel.kind);
                let least = if kind == ChannelKind::Pump { 50.0 } else { 0.0 };
                let balanced = &Catalog.built_in()[1];
                let wanted = match rule.kind {
                    RuleKind::Fixed => f64::from(rule.fixed_percent),
                    RuleKind::Curve if rule.sensor_id == ids::COOLANT => drawn(&plain(&rule.points), temperature),
                    RuleKind::Rpm | RuleKind::Curve => {
                        rpm += usize::from(rule.kind == RuleKind::Rpm);
                        let usual = if kind == ChannelKind::Pump { &balanced.pump } else { &balanced.fans };
                        let slowest = rule.points.iter().map(|point| f64::from(point.percent)).fold(100.0, f64::min);
                        drawn(&plain(&usual.points), temperature).max(if rule.kind == RuleKind::Rpm { least } else { slowest })
                    }
                };
                let wanted = if temperature >= limit - 5.0 { 100.0 } else { wanted.max(least) };
                assert!(f64::from(duty) >= wanted.min(f64::from(highest)) - 1e-6, "{duty} instead of {wanted} of {steps:?}, {rule:?}");
                if second > 0 && duty < before[at] {
                    assert!(last_down[at].is_none_or(|last| second - last > 60), "twice in {} s", second - last_down[at].unwrap());
                    let next = steps.iter().rev().find(|step| **step < before[at]);
                    assert_eq!(Some(&duty), next, "one after the other");
                    (last_down[at], down) = (Some(second), down + 1);
                }
                up += usize::from(second > 0 && duty > before[at]);
                before[at] = duty;
            }
        }
    }
    assert!(up > 100 && down > 50 && rpm > 0, "{up} up, {down} down, {rpm} passes with RPM targets");
}

/// Both are asked in every pass, one after the other.
#[test]
fn neither_question_changes_the_answer_to_the_other() {
    let mut any = Any(5);
    let configs = [CoolingConfig { active_profile_id: "quiet".into(), ..Default::default() }, with(steep(), steep(), &[]), any.cooling()];
    let channels = cooler();
    let mut both = Controller::new();
    let (mut only_decides, mut only_rules) = (Controller::new(), Controller::new());
    let mut temperature = 30.0;
    for second in 0..3000_u64 {
        let config = &configs[second as usize / 700 % 3];
        temperature = (temperature + any.between(-0.4, 0.4)).clamp(20.0, 44.0);
        // Never critical and never missing for long, because full speed for safety is what the one has to know from the other.
        let readings = if any.chance(0.1) && second % 3 == 0 { NOTHING } else { coolant(temperature) };
        let snapshot = readings.snapshot(Duration::from_secs(second));
        let (decided, ruled) =
            (both.decide(config, controlled(&channels), &snapshot), both.rules(config, controlled(&channels), &snapshot, &three_speeds()));
        assert_eq!(decided, only_decides.decide(config, controlled(&channels), &snapshot), "{second}");
        assert_eq!(ruled, only_rules.rules(config, controlled(&channels), &snapshot, &three_speeds()), "{second}");
    }
}
