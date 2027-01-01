// SPDX-License-Identifier: GPL-3.0-or-later
//! Every row of the tables, from plugging in to unplugging.
use std::{sync::Arc, thread, time::Duration};

use nocue_core::{
    color::Rgb,
    device::{Fault, LedZone, LightingDevice},
    limit::{Limit, Stop},
    option::{OptionKind, OptionValue},
    state::DeviceKind,
};
use nocue_fakes::{Fault as Trouble, World};

use super::bench::*;
use crate::{
    Pace,
    model::{Model, all},
    settings::DPI_LIGHT,
};

fn ready() -> impl Iterator<Item = &'static Model> {
    all().filter(|model| model.waits_for.is_none())
}

/// Several rows at once, so that nobody has to wait long.
fn for_every_model(check: impl Fn(&'static Model) + Sync) {
    let models: Vec<_> = ready().collect();
    thread::scope(|scope| {
        for part in 0..4 {
            let (models, check) = (&models, &check);
            scope.spawn(move || models.iter().skip(part).step_by(4).for_each(|model| check(model)));
        }
    });
}

/// Another colour for each light.
fn pattern(count: usize) -> Vec<Rgb> {
    (0..count).map(|n| Rgb::new((n % 250) as u8 + 1, 255 - (n % 200) as u8, (n * 7 % 256) as u8)).collect()
}

/// The colours of a frame, in the order of the device.
fn placed(model: &Model, zones: &[LedZone], frame: &[Rgb]) -> Vec<Rgb> {
    let face = crate::face::Face::new(model, Default::default());
    assert_eq!(zones, face.zones, "{}", model.name);
    let mut colors = vec![Rgb::BLACK; model.paint.lights.into()];
    for (light, color) in face.lights.iter().zip(frame) {
        colors[usize::from(*light)] = *color;
    }
    colors
}

#[test]
fn every_model_is_found_lit_and_let_go() {
    for_every_model(|model| {
        let name = model.name;
        let world = World::new();
        let toy = Toy::plug(&world, model);
        let family = family(&world, CALM);
        // Finding sends nothing and opens nothing.
        let found = family.found_lights();
        assert_eq!((found.len(), &*found[0].name, &found[0].parent, found[0].is_tested), (1, name, &None, false));
        assert_eq!(family.found_meters().len(), usize::from(model.has_battery), "{name}");
        assert_eq!(family.found_keys().len(), usize::from(model.kind() != DeviceKind::Accessory), "{name}");
        assert!(toy.main.reports().is_empty() && toy.is_let_go());

        // Opening it changes nothing.
        let id = found[0].id.clone();
        let lights = family.lights(&id);
        assert_eq!((&lights.identity().id, &*lights.identity().name), (&id, name));
        assert_eq!((lights.identity().firmware.as_deref(), lights.kind()), (Some("2.0.19"), Some(model.kind())));
        assert_eq!((toy.mode(), toy.kept_writes(), toy.file(2)), (1, 0, None), "{name}");

        let keys = model.has_keys().then(|| family.keys(&id));
        let hands = keys.as_ref().filter(|keys| keys.needs_hands()).map(Hands::on);
        if model.mouse().is_some() {
            lights.set_option(DPI_LIGHT, &switch(false), &soon()).unwrap();
        }
        let frame = pattern(lights.led_count());
        eventually("lit", || {
            lights.show(&frame, &soon()).unwrap();
            toy.file(1).or(toy.file(0x22)).is_some()
        });
        assert_eq!(toy.colors(), placed(model, lights.zones(), &frame), "{name}");
        assert_eq!((toy.mode(), toy.kept_writes()), (2, 0), "{name}");
        assert_eq!(toy.file(2), crate::keys::map(model, &Default::default()), "{name}");

        // Everything back as it was.
        lights.release(&soon()).unwrap();
        assert_eq!(toy.mode(), 1, "{name}");
        lights.close();
        assert!(lights.show(&frame, &soon()).unwrap_err().is_lost(), "{name}");
        drop(hands);
        if let Some(keys) = keys {
            assert!(!toy.is_let_go(), "{name}");
            keys.close();
            assert!(keys.next_key(&soon()).unwrap_err().is_lost(), "{name}");
        }
        eventually("closed", || toy.is_let_go());
        assert_eq!((toy.mode(), toy.kept_writes()), (1, 0), "{name}");
    });
}

/// Many keyboards take more in one report than the 64 bytes of everybody else, and answer with as much.
#[test]
fn reports_of_every_size() {
    for_every_model(|model| {
        for len in [65, 129, 257, 513, 1025] {
            let world = World::new();
            let toy = Toy::plug_sized(&world, model, infos_of(model.products[0], "ABC123", len), |_| {});
            let family = family(&world, CALM);
            let id = family.found_lights()[0].id.clone();
            let (lights, keys) = (family.lights(&id), model.has_keys().then(|| family.keys(&id)));
            if let Some(keys) = &keys {
                keys.next_key(&Limit::time_only(Duration::from_millis(1))).unwrap();
            }
            lights
                .set_option(DPI_LIGHT, &switch(false), &soon())
                .or_else(|e| if model.mouse().is_some() { Err(e) } else { Ok(()) })
                .unwrap();
            let frame = pattern(lights.led_count());
            lights.show(&frame, &soon()).unwrap();
            assert_eq!(toy.colors(), placed(model, lights.zones(), &frame), "{} {len}", model.name);
            assert_eq!(toy.file(2), crate::keys::map(model, &Default::default()), "{} {len}", model.name);
        }
    });
}

/// A device whose reports are too small, or have no size at all because somebody else keeps it, is refused and not lit.
#[test]
fn reports_without_a_sensible_size() {
    for len in [0, 1, 7, 2000] {
        let world = World::new();
        let model = ready().next().unwrap();
        let toy = Toy::plug_sized(&world, model, infos_of(model.products[0], "ABC123", len), |_| {});
        let family = family(&world, CALM);
        let open = nocue_core::device::Family::<dyn LightingDevice>::open(&*family, "mat:ABC123", &Default::default(), &soon());
        assert_eq!(open.err().map(|e| e.fault), Some(Fault::BadReply), "{len}");
        assert!(toy.main.reports().is_empty() && toy.is_let_go(), "{len}");
    }
}

fn values(kind: &OptionKind) -> (Vec<OptionValue>, Vec<OptionValue>) {
    let color = OptionValue::Color(Rgb::new(1, 2, 3));
    match kind {
        OptionKind::Switch => (vec![switch(true), switch(false)], vec![choice("on"), OptionValue::Number(1), color]),
        OptionKind::Choice(choices) => (choices.iter().map(|one| choice(&one.id)).collect(), vec![choice("?"), switch(true)]),
        OptionKind::Text { max } => (vec![choice(""), choice(&"a".repeat(*max))], vec![choice("\n"), switch(true)]),
        OptionKind::Number { min, max, step, .. } => {
            let middle = min + (max - min) / 2 / step * step;
            let wrong = [min - 1, max + 1, max + step, i32::MIN, i32::MAX].map(OptionValue::Number);
            ([*min, middle, *max].map(OptionValue::Number).into(), wrong.into_iter().chain([switch(true)]).collect())
        }
        OptionKind::Color => (vec![color, OptionValue::Color(Rgb::WHITE)], vec![switch(true), OptionValue::Number(0)]),
    }
}

/// Every option takes what fits and nothing else, and what the device keeps is written once.
#[test]
fn every_option_of_every_model() {
    for_every_model(|model| {
        let world = World::new();
        let toy = Toy::plug(&world, model);
        let family = family(&world, CALM);
        let lights = family.lights(&family.found_lights()[0].id);
        let options = lights.options();
        assert!(options.iter().any(|option| option.id == "brightness"), "{}", model.name);
        for option in &options {
            let what = format!("{} {}", model.name, option.id);
            assert_eq!(option.value, option.usual, "{what}");
            assert!(option.kind.fits(&option.value) && !option.name.is_empty() && !option.group.is_empty(), "{what}");
            let now = || lights.options().iter().find(|other| other.id == option.id).unwrap().value.clone();
            let (right, wrong) = values(&option.kind);
            for value in right {
                let before = toy.kept_writes();
                lights.set_option(&option.id, &value, &soon()).unwrap();
                assert_eq!(now(), value, "{what}");
                let after = toy.kept_writes();
                assert!(option.is_kept || before == after, "{what}");
                // Once more, and nothing is written.
                lights.set_option(&option.id, &value, &soon()).unwrap();
                assert_eq!(toy.kept_writes(), after, "{what}");
                let others = lights.options();
                let changed: Vec<_> = others.iter().zip(&options).filter(|(a, b)| a.id != option.id && a.value != b.value).collect();
                assert!(changed.is_empty(), "{what}: {changed:?}");
            }
            let before = (now(), toy.main.reports().len());
            for value in wrong {
                assert_eq!(lights.set_option(&option.id, &value, &soon()).unwrap_err().fault, Fault::NotAllowed, "{what} {value:?}");
            }
            assert_eq!((now(), toy.main.reports().len()), before, "{what}");
            lights.set_option(&option.id, &option.usual, &soon()).unwrap();
        }
        assert_eq!(lights.set_option("nothing", &switch(true), &soon()).unwrap_err().fault, Fault::NotAllowed);
        assert_eq!((toy.mode(), lights.options()), (1, options));
    });
}

/// Everything that somebody does with a device, for as long as it works.
fn live(family: &Arc<crate::PeripheralFamily>, model: &'static Model, stop: &Stop) -> Result<(), Fault> {
    use nocue_core::{
        device::{Family, MeterDevice},
        key::KeyDevice,
        option::Options,
    };
    let limit = || Limit::new(Duration::from_secs(3), stop);
    let fault = |e: nocue_core::device::DeviceError| {
        assert!(!e.message.is_empty() && !e.message.contains("ABC123") && !e.message.contains("test-"), "{}", e.message);
        e.fault
    };
    let key = if model.is_nameless { format!("{:04X}", model.products[0]) } else { "ABC123".into() };
    let id = format!("{}:{key}", crate::prefix(model.kind()));
    assert!(family.found_lights().iter().all(|found| found.id == id));
    let options: Options =
        [("dpi.step".into(), choice("2")), ("brightness".into(), OptionValue::Number(60)), ("angle.snapping".into(), switch(true))].into();
    let mut opened: Vec<Box<dyn Fn()>> = Vec::new();
    let result = (|| {
        let lost = || Fault::ConnectionLost;
        let lights = Family::<dyn LightingDevice>::open(&**family, &id, &options, &limit()).map_err(fault)?.ok_or_else(lost)?;
        let device = lights.clone();
        opened.push(Box::new(move || {
            let _ = device.release(&Limit::time_only(Duration::from_millis(500)));
            device.close();
        }));
        let keys = if model.has_keys() {
            let keys = Family::<dyn KeyDevice>::open(&**family, &id, &options, &limit()).map_err(fault)?.ok_or_else(lost)?;
            let device = keys.clone();
            opened.push(Box::new(move || device.close()));
            keys.next_key(&limit().at_most(Duration::from_millis(1))).map_err(fault)?;
            Some(keys)
        } else {
            None
        };
        let frame = pattern(lights.led_count());
        lights.show(&frame, &limit()).map_err(fault)?;
        if let Some(keys) = &keys {
            let taken = keys.keys().last().map(|key| key.id.clone());
            keys.take_keys(&taken.into_iter().collect(), &limit()).map_err(fault)?;
        }
        lights
            .set_option("brightness", &OptionValue::Number(40), &limit())
            .or_else(|e| if e.fault == Fault::NotAllowed { Ok(()) } else { Err(fault(e)) })?;
        if model.has_battery {
            let meter = Family::<dyn MeterDevice>::open(&**family, &id, &options, &limit()).map_err(fault)?.ok_or_else(lost)?;
            let device = meter.clone();
            opened.push(Box::new(move || device.close()));
            meter.read(&limit()).map_err(fault)?;
        }
        lights.show(&vec![Rgb::WHITE; frame.len()], &limit()).map_err(fault)?;
        lights.release(&limit()).map_err(fault)
    })();
    opened.iter().for_each(|close| close());
    result
}

/// The plug is pulled after each single answer.
#[test]
fn every_model_unplugged_at_any_moment() {
    for_every_model(|model| {
        for after in 0.. {
            let world = World::new();
            let toy = Toy::plug(&world, model);
            let family = family(&world, CALM);
            (0..after).for_each(|_| toy.main.fault(Trouble::Pass));
            toy.main.fault(Trouble::Unplug);
            let result = live(&family, model, &Stop::new());
            eventually("closed", || toy.is_let_go());
            if result.is_ok() {
                assert!(after > 10, "{} {after}", model.name);
                break;
            }
            assert_eq!(result, Err(Fault::ConnectionLost), "{} {after}", model.name);
        }
    });
}

/// An answer that is late, too short, wrong, there twice or missing, each at every place. Whatever becomes of that, at the end the device looks after
/// itself again.
#[test]
fn every_model_with_every_kind_of_trouble() {
    let second = Duration::from_secs(1);
    let troubles = [
        Trouble::Late(second),
        Trouble::Short(3),
        Trouble::Short(0),
        Trouble::Wrong { at: 1, byte: 5 },
        Trouble::Wrong { at: 2, byte: 0x7F },
        Trouble::Wrong { at: 3, byte: 9 },
        Trouble::Wrong { at: 4, byte: 0xFF },
        Trouble::Wrong { at: 6, byte: 0xFF },
        Trouble::Double,
        Trouble::Silent,
    ];
    for_every_model(|model| {
        for (n, trouble) in troubles.into_iter().enumerate() {
            // Each kind of trouble at a few places for each model, and at all of them for all models together.
            for after in (n..90).step_by(7) {
                let world = World::new();
                let toy = Toy::plug(&world, model);
                let family = family(&world, CALM);
                (0..after).for_each(|_| toy.main.fault(Trouble::Pass));
                toy.main.fault(trouble);
                let result = live(&family, model, &Stop::new());
                world.advance(second);
                assert_ne!(result, Err(Fault::ConnectionLost), "{} {trouble:?} {after}", model.name);
                eventually("closed", || toy.is_let_go());
                assert_eq!(toy.mode(), 1, "{} {trouble:?} {after}: {result:?}", model.name);
            }
        }
    });
}

/// A device that asks everybody to stop when it has heard so many reports.
struct Impatient {
    inner: nocue_fakes::Bragi,
    left: usize,
    stop: Stop,
}

impl nocue_fakes::Firmware for Impatient {
    fn report(&mut self, bytes: &[u8], now: Duration) -> Vec<Vec<u8>> {
        if self.left == 0 {
            self.stop.request();
        }
        self.left = self.left.saturating_sub(1);
        self.inner.report(bytes, now)
    }
}

#[test]
fn a_stop_at_any_moment() {
    for_every_model(|model| {
        for left in 0.. {
            let world = World::new();
            let mut firmware = nocue_fakes::Bragi::new(format(model), 65);
            fill(firmware.main(), model);
            let stop = Stop::new();
            let [main, events] = infos(model.products[0], "ABC123");
            let main = world.plug(main, Impatient { inner: firmware, left, stop: stop.clone() });
            let events = world.plug(events, nocue_fakes::Bragi::new(format(model), 65));
            let result = live(&family(&world, CALM), model, &stop);
            eventually("closed", || main.open_count() + events.open_count() == 0);
            // Only the goodbye still gets through.
            assert_eq!(main.firmware.lock().unwrap().inner.main().mode, 1, "{} {left}", model.name);
            if result.is_ok() {
                assert!(left > 10, "{} {left}", model.name);
                break;
            }
            assert_eq!(result, Err(Fault::Stopped), "{} {left}", model.name);
        }
    });
}

/// Three jobs of one device, each on a thread of its own, opened and closed at random.
#[test]
fn several_threads_at_once() {
    for name in ["SCIMITAR RGB ELITE WIRELESS", "K70 PRO MINI WIRELESS", "K70 CORE TKL WIRELESS", "NIGHTSWORD V2 WIRELESS"] {
        let model = all().find(|model| model.name == name).unwrap();
        let world = World::new();
        let toy = Toy::plug(&world, model);
        let family = family(&world, Pace { hands: Duration::from_millis(5), ..QUICK });
        let id = family.found_lights()[0].id.clone();
        thread::scope(|scope| {
            for seed in 0..2 {
                let (family, id) = (&family, &id);
                scope.spawn(move || {
                    for round in 0..15 {
                        let lights = family.lights(id);
                        for n in 0..10 {
                            lights.show(&vec![Rgb::new(n, seed, round); lights.led_count()], &soon()).unwrap();
                            let _ = lights.set_option("lock.alttab", &switch(n % 2 == 0), &soon());
                        }
                        if round % 2 == 0 {
                            lights.release(&soon()).unwrap();
                        }
                        lights.close();
                    }
                });
                scope.spawn(move || {
                    for _ in 0..15 {
                        let keys = family.keys(id);
                        for n in 0..10 {
                            keys.take_keys(&keys.keys().iter().skip(n).map(|key| key.id.clone()).collect(), &soon()).unwrap();
                            keys.next_key(&Limit::time_only(Duration::from_millis(2))).unwrap();
                        }
                        keys.close();
                    }
                });
                scope.spawn(move || {
                    for _ in 0..15 {
                        let meter = family.meter(id);
                        for _ in 0..10 {
                            meter.read(&soon()).unwrap();
                            thread::sleep(Duration::from_millis(1));
                        }
                        meter.close();
                    }
                });
            }
        });
        eventually("closed", || toy.is_let_go());
        assert_eq!(toy.mode(), 1, "{name}");
    }
}
