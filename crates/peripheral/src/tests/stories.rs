// SPDX-License-Identifier: GPL-3.0-or-later
//! A whole evening with the loops of the service: the same calls in the same order and with the same limits as in crates/host (lighting.rs,
//! peripheral.rs, keys.rs), but without its pauses.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use nocue_core::{
    color::Rgb,
    device::{DeviceError, DeviceResult, Family, Found, LightingDevice, Measured, MeterDevice},
    key::{KeyDevice, Press},
    limit::{Limit, Stop},
    option::{OptionValue, Options},
};
use nocue_fakes::World;

use super::{bench::*, radio::Radio};
use crate::{Pace, PeripheralFamily, model::all};

const GREEN: Rgb = Rgb::new(0, 200, 0);

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

struct Host {
    family: Arc<PeripheralFamily>,
    stop: Stop,
    /// Somebody is signed in, and the app is there.
    has_app: AtomicBool,
    options: Mutex<BTreeMap<String, Options>>,
    /// What the meters say.
    values: Mutex<BTreeMap<String, Vec<Measured>>>,
    /// What the app was told to press.
    pressed: Mutex<Vec<Press>>,
    problems: Mutex<Vec<String>>,
}

impl Host {
    fn start(world: &World, pace: Pace) -> (Arc<Self>, Vec<JoinHandle<()>>) {
        let host = Arc::new(Self {
            family: family(world, pace),
            stop: Stop::new(),
            has_app: AtomicBool::new(false),
            options: Mutex::default(),
            values: Mutex::default(),
            pressed: Mutex::default(),
            problems: Mutex::default(),
        });
        let loops: [fn(&Arc<Self>); 3] = [Self::lights, Self::keys, Self::meters];
        let threads = loops.map(|work| {
            let host = host.clone();
            thread::spawn(move || work(&host))
        });
        (host, threads.into())
    }

    fn options_of(&self, id: &str) -> Options {
        self.options.lock().unwrap().get(id).cloned().unwrap_or_default()
    }

    fn note(&self, what: &str, e: &DeviceError) {
        self.problems.lock().unwrap().push(format!("{what} {:?} - {e}", e.fault));
    }

    /// One thread for each device, which stays until the end.
    fn each(
        host: &Arc<Self>,
        find: impl Fn(&PeripheralFamily) -> Vec<Found>,
        work: fn(&Self, &Found) -> DeviceResult<()>,
        what: &'static str,
    ) {
        let mut threads = BTreeMap::new();
        while !host.stop.is_requested() {
            for found in find(&host.family) {
                threads.entry(found.id.clone()).or_insert_with(|| {
                    let host = host.clone();
                    thread::spawn(move || {
                        while !host.stop.is_requested() {
                            if let Err(e) = work(&host, &found)
                                && !host.stop.is_requested()
                            {
                                host.note(what, &e);
                            }
                            host.stop.wait(ms(20));
                        }
                    })
                });
            }
            host.stop.wait(ms(10));
        }
        threads.into_values().for_each(|thread| thread.join().unwrap());
    }

    fn lights(host: &Arc<Self>) {
        Self::each(host, |family| family.found_lights(), Self::shine, "lights");
    }

    fn shine(&self, found: &Found) -> DeviceResult<()> {
        let mut options = self.options_of(&found.id);
        let opened = Family::<dyn LightingDevice>::open(&*self.family, &found.id, &options, &Limit::new(ms(3000), &self.stop))?;
        let Some(device) = opened else { return Ok(()) };
        let mut n = 0u8;
        let result = (|| {
            while !self.stop.is_requested() {
                let wanted = self.options_of(&found.id);
                for (id, value) in wanted.iter().filter(|(id, value)| options.get(*id) != Some(value)) {
                    device.set_option(id, value, &Limit::new(ms(1000), &self.stop)).unwrap();
                }
                options = wanted;
                n = n.wrapping_add(1);
                let mut frame = vec![GREEN; device.led_count()];
                frame[0].r = n;
                device.show(&frame, &Limit::new(ms(500), &self.stop))?;
                self.stop.wait(ms(3));
            }
            Ok(())
        })();
        let _ = device.release(&Limit::time_only(ms(500)));
        device.close();
        result
    }

    fn keys(host: &Arc<Self>) {
        Self::each(host, |family| family.found_keys(), Self::listen, "keys");
    }

    fn listen(&self, found: &Found) -> DeviceResult<()> {
        let options = self.options_of(&found.id);
        let opened = Family::<dyn KeyDevice>::open(&*self.family, &found.id, &options, &Limit::new(ms(3000), &self.stop))?;
        let Some(device) = opened else { return Ok(()) };
        let result = (|| {
            let mut taken: Option<BTreeSet<String>> = None;
            while !self.stop.is_requested() {
                if !self.has_app.load(SeqCst) {
                    if taken.take().is_some() {
                        device.take_keys(&BTreeSet::new(), &Limit::new(ms(1000), &self.stop))?;
                    }
                    self.stop.wait(ms(10));
                    continue;
                }
                if taken.is_none() {
                    device.take_keys(&BTreeSet::new(), &Limit::new(ms(1000), &self.stop))?;
                    taken = Some(BTreeSet::new());
                }
                if let Some(event) = device.next_key(&Limit::new(ms(400), &self.stop))? {
                    self.pressed.lock().unwrap().extend(device.keys()[event.key].usual);
                }
            }
            Ok(())
        })();
        let _ = device.take_keys(&BTreeSet::new(), &Limit::time_only(ms(500)));
        device.close();
        result
    }

    /// One after the other, on one thread. This is what keeps the receivers open.
    fn meters(host: &Arc<Self>) {
        let mut meters: BTreeMap<String, (Found, Option<Arc<dyn MeterDevice>>)> = BTreeMap::new();
        while !host.stop.is_requested() {
            for found in host.family.found_meters() {
                meters.entry(found.id.clone()).or_insert((found, None));
            }
            for (id, (_, device)) in &mut meters {
                let result = (|| {
                    if device.is_none() {
                        *device =
                            Family::<dyn MeterDevice>::open(&*host.family, id, &host.options_of(id), &Limit::new(ms(2000), &host.stop))?;
                    }
                    device.as_ref().map(|device| device.read(&Limit::new(ms(1000), &host.stop))).transpose()
                })();
                match result {
                    Ok(Some(values)) => _ = host.values.lock().unwrap().insert(id.clone(), values),
                    Ok(None) => _ = host.values.lock().unwrap().remove(id),
                    Err(e) => {
                        if !host.stop.is_requested() {
                            host.note("meters", &e);
                        }
                        if let Some(device) = device.take() {
                            device.close();
                        }
                        host.values.lock().unwrap().remove(id);
                    }
                }
            }
            host.stop.wait(ms(10));
        }
        meters.into_values().filter_map(|(_, device)| device).for_each(|device| device.close());
    }

    fn battery(&self, id: &str) -> Option<f64> {
        self.values.lock().unwrap().get(id)?.iter().find(|one| one.id == "battery").map(|one| one.value)
    }
}

#[test]
fn an_evening() {
    let world = World::new();
    let model = |name: &str| all().find(|model| model.name == name).unwrap();
    let plug = |name: &str, serial: &str| Toy::plug_with(&world, model(name), serial, |_| {});
    let is_lit = |toy: &Toy| toy.mode() == 2 && toy.file(1).or(toy.file(0x22)).is_some() && toy.colors().iter().any(|color| color.g == 200);

    let mat = plug("MM700 RGB", "MAT001");
    let mut board = plug("K70 CORE RGB", "BOARD1");
    let radio = Radio::plug(&world, 0x1BDC, &[(1, "SCIMITAR RGB ELITE WIRELESS", "MOUSE1"), (2, "K57 RGB WIRELESS", "BOARD2")], 0b110);
    let (host, threads) = Host::start(&world, QUICK);

    // Nobody has signed in yet. The mat needs nobody. The other two keep their dial and their side buttons.
    eventually("the mat is lit", || is_lit(&mat));
    eventually("both batteries", || host.battery("mouse:MOUSE1").is_some() && host.battery("keyboard:BOARD2").is_some());
    assert_eq!((board.mode(), radio.mode(1), radio.mode(2)), (1, 1, 1));

    // The app comes.
    host.has_app.store(true, SeqCst);
    eventually("the keyboard is lit", || is_lit(&board));
    eventually("the mouse is lit", || radio.mode(1) == 2);
    board.turn(1);
    eventually("louder", || host.pressed.lock().unwrap().contains(&Press::VolumeUp));
    // Behind the receiver, the keyboard's battery and available settings belong to its meter.
    assert_eq!(radio.mode(2), 1);

    // The user sets something, once for all.
    let set = |id: &str, option: &str, value: OptionValue| {
        _ = host.options.lock().unwrap().entry(id.into()).or_default().insert(option.into(), value);
    };
    set("keyboard:BOARD1", "brightness", OptionValue::Number(70));
    eventually("70 %", || board.property(2) == 700u16.to_le_bytes());
    assert_eq!(board.kept_writes(), 1);

    // The app goes: everything back within the time that was promised.
    host.has_app.store(false, SeqCst);
    eventually("the dial is back", || board.mode() == 1 && radio.mode(1) == 1);
    assert!(is_lit(&mat));
    host.has_app.store(true, SeqCst);
    eventually("lit again", || is_lit(&board) && radio.mode(1) == 2);

    // Unplugged, and plugged in again somewhere else.
    for _ in 0..3 {
        board.unplug();
        eventually("let go", || board.is_let_go());
        board = plug("K70 CORE RGB", "BOARD1");
        eventually("lit after coming back", || is_lit(&board));
        // It had forgotten its brightness.
        assert_eq!(board.property(2), 700u16.to_le_bytes());
    }

    // The mouse goes to the cable, and back again.
    let cable = plug("SCIMITAR RGB ELITE WIRELESS", "MOUSE1");
    radio.online(0b100, true);
    eventually("lit by cable", || is_lit(&cable));
    cable.unplug();
    radio.online(0b110, true);
    eventually("lit by radio", || radio.mode(1) == 2 && radio.colors(1).iter().any(|color| color.g == 200));
    eventually("its battery", || host.battery("mouse:MOUSE1") == Some(75.0));

    // The receiver is pulled out, and with it everybody behind it.
    radio.unplug();
    eventually("the receiver is let go", || radio.is_let_go());
    let radio = Radio::plug(&world, 0x1BDC, &[(1, "SCIMITAR RGB ELITE WIRELESS", "MOUSE1")], 0b10);
    eventually("lit after coming back", || radio.mode(1) == 2);

    // The PC goes down.
    host.stop.request();
    threads.into_iter().for_each(|thread| thread.join().unwrap());
    assert!(mat.is_let_go() && board.is_let_go() && radio.is_let_go());
    assert_eq!([mat.mode(), board.mode(), radio.mode(0), radio.mode(1)], [1; 4]);
    // Nothing went wrong but what was pulled out.
    let problems = host.problems.lock().unwrap();
    assert!(problems.iter().all(|line| line.contains("ConnectionLost")), "{problems:#?}");
    assert!(problems.iter().all(|line| !line.contains("MOUSE1") && !line.contains("BOARD")), "{problems:#?}");
}
