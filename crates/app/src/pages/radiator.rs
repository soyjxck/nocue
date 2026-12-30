// SPDX-License-Identifier: GPL-3.0-or-later
//! "Which three of these are on the radiator?" No controller knows where its fans are, so the home page asks once, with a guess to say yes to.

use std::{collections::VecDeque, time::Duration};

use nocue_core::{
    config::{MAX_GROUP_FANS, channel_key},
    ipc::Request,
    state::{ChannelState, CoolingStatus, SystemState},
};
use nocue_window::{Density, FanTick, MainWindow, RadiatorData};
use slint::ComponentHandle;

use crate::{
    app::{Core, Cx},
    logic::{
        groups::{self, fans_on},
        hardware,
        origin::zone_key,
        session::Pace,
        units,
    },
    pages::scenery::Portraits,
    preview::Stills,
    rows::Rows,
};

/// The chosen fans flash one after the other: the service only knows one light at a time.
const EACH: Duration = Duration::from_secs(3);
/// How large the fans are, in the smallest window and in any other. As in `radiator.slint`.
const PICTURE: (f32, f32) = (62.0, 92.0);

#[derive(Default)]
pub struct RadiatorQuestion {
    layout: Option<Layout>,
    /// Its fans that are on the radiator, as far as the user has said, or as a guess.
    chosen: Vec<String>,
    /// The one that flashes now, and until when.
    flashing: Option<(String, Duration)>,
    /// One pass through the selected lights. Only the user can start another.
    pending: VecDeque<String>,
    previewed: bool,
    ticks: Vec<FanTick>,
    fans: Rows<FanTick>,
    portraits: Portraits,
}

/// The same controller can report a different set of ports after a change to the wiring.
#[derive(PartialEq)]
struct Layout {
    device: String,
    room: usize,
    ports: Vec<String>,
}

impl Layout {
    fn current(core: &Core) -> Option<(Self, &SystemState)> {
        let session = &core.session;
        // The last known hardware stays around while iCUE controls it or the service restarts.
        let state = session.state()?;
        if !session.can_change()
            || state.cooling != CoolingStatus::Normal
            || !state.alerts.is_empty()
            || !session.stored()?.groups.is_empty()
        {
            return None;
        }
        let (device, room, count) = groups::is_unclear(state, session.groups(), session.names())?;
        if count > MAX_GROUP_FANS || !state.devices.iter().any(|d| d.id == device && d.connected && !d.needs_consent) {
            return None;
        }
        let ports = fans_on(&device, state).into_iter().map(key).collect();
        Some((Self { device, room, ports }, state))
    }
}

fn key(channel: &ChannelState) -> String {
    channel_key(&channel.device_id, &channel.key)
}

fn light(hardware: &SystemState, channel: &ChannelState) -> Option<String> {
    hardware::light_in(hardware, channel).map(|zone| zone_key(&channel.device_id, &zone.id))
}

/// Up to twelve in letters, as in any text.
fn in_words(number: usize) -> String {
    const WORDS: [&str; 13] = ["none", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];
    WORDS.get(number).map_or_else(|| number.to_string(), |word| (*word).to_string())
}

impl RadiatorQuestion {
    /// An incoming report or an edit from another window may have overtaken the click.
    fn current<'a>(&self, core: &'a Core) -> Option<&'a SystemState> {
        let (layout, state) = Layout::current(core)?;
        (self.layout.as_ref()? == &layout).then_some(state)
    }

    /// `may_ask`: nothing more important is on the page.
    pub fn show(&mut self, core: &Core, stills: &mut Stills, window: &MainWindow, may_ask: bool) {
        let data = window.global::<RadiatorData>();
        let session = &core.session;
        let unclear = if may_ask { Layout::current(core) } else { None };
        data.set_asks(unclear.is_some());
        let Some((layout, hardware)) = unclear else {
            if self.layout.is_some() {
                // Intermittent readings must not keep restarting the lights.
                *self = Self { previewed: self.previewed, ..Self::default() };
                data.set_fans(Default::default());
                data.set_can_accept(false);
                data.set_can_flash(false);
            }
            return;
        };
        let (room, count) = (layout.room, layout.ports.len());
        let fans = fans_on(&layout.device, hardware);
        if self.layout.as_ref() != Some(&layout) {
            self.chosen = layout.ports.iter().take(room).cloned().collect();
            self.pending.clear();
            if !self.previewed {
                self.pending.extend(self.chosen.iter().cloned());
                self.previewed = true;
            }
            self.flashing = None;
            self.layout = Some(layout);
        }
        let is = if room == 1 { "is" } else { "are" };
        data.set_title(format!("Which {} of these {is} on the radiator?", in_words(room)).into());
        let has_lights = fans.iter().any(|fan| light(hardware, fan).is_some());
        let text = if has_lights {
            "We've guessed the first ports. Select the radiator fans and leave the case fans unchecked. The lights flash in turn. \
             Check the motor cables too, as the lights can use different ports."
        } else {
            "We've guessed the first ports. Check the fan cables, select the radiator fans and leave the case fans unchecked."
        };
        data.set_text(text.into());
        let chosen = self.chosen.len();
        let accept = match chosen {
            0 => "Select a fan".into(),
            _ if chosen == count => "All on radiator".into(),
            _ => format!("Confirm {}", in_words(chosen)),
        };
        data.set_accept(accept.into());
        data.set_can_accept(chosen > 0);

        let size = if window.global::<Density>().get_compact() { PICTURE.0 } else { PICTURE.1 };
        let pictures = self.portraits.draw(core, stills, hardware, &fans, size, window.window().scale_factor());
        let names = session.names();
        let flashing = self.flashing.as_ref().map(|(fan, _)| fan.as_str());
        let tick = |(fan, picture): (&&ChannelState, slint::Image)| {
            let (key, name) = (key(fan), names.channel(&fan.device_id, &fan.key));
            let is_on = self.chosen.contains(&key);
            FanTick {
                is_on,
                is_flashing: flashing == Some(key.as_str()),
                speed: fan.rpm.map(units::speed).unwrap_or_default().into(),
                spoken: format!("{name}, {}", if is_on { "on the radiator" } else { "in the case" }).into(),
                name: name.into(),
                key: key.into(),
                picture,
            }
        };
        self.ticks = fans.iter().zip(pictures).map(tick).collect();
        data.set_fans(self.fans.show(self.ticks.iter().cloned()));
    }

    pub fn tick(&mut self, core: &Core, place: Option<usize>) {
        let (Some(layout), Some(_)) = (&self.layout, self.current(core)) else { return };
        let Some(key) = place.and_then(|i| layout.ports.get(i)) else { return };
        match self.chosen.iter().position(|chosen| chosen == key) {
            Some(i) => {
                self.chosen.remove(i);
                self.pending.retain(|fan| fan != key);
            }
            None => self.chosen.push(key.clone()),
        }
        // In the order of their numbers, which is how they flash.
        self.chosen.sort_by_key(|key| layout.ports.iter().position(|one| one == key));
    }

    /// `is_answered`: with the fans that are chosen. Otherwise the user doesn't want to say now, and can do so later.
    pub fn answer(&mut self, cx: &mut Cx<'_>, is_answered: bool) {
        let (Some(layout), Some(hardware)) = (&self.layout, self.current(cx.core)) else { return };
        if is_answered && self.chosen.is_empty() {
            return;
        }
        let answer = groups::answered(&layout.device, hardware, is_answered.then_some(self.chosen.as_slice()));
        let now = cx.now();
        cx.core.session.change_groups(Pace::Click, now, |groups| *groups = answer);
        if !is_answered {
            cx.shell.tell("Set up your fan groups later in Devices.", now);
        }
    }

    pub fn replay(&mut self, core: &Core) {
        if self.flashing.is_none() && self.current(core).is_some() {
            self.pending = self.chosen.iter().cloned().collect();
        }
    }

    /// The next one flashes, once it is time. Says how soon the one after it is due.
    pub fn flash(&mut self, core: &Core, window: &MainWindow) -> Option<Duration> {
        self.layout.as_ref()?;
        let (hardware, now) = (self.current(core)?, core.now());
        if let Some((_, until)) = self.flashing.as_ref().filter(|(_, until)| *until > now) {
            return Some(*until - now);
        }
        let light_of = |fan: &String| {
            let (device, channel) = fan.split_once('/')?;
            light(hardware, hardware.channels.iter().find(|c| c.device_id == device && c.key == channel)?)
        };
        let data = window.global::<RadiatorData>();
        let next = std::iter::from_fn(|| self.pending.pop_front()).find_map(|fan| Some((light_of(&fan)?, fan)));
        data.set_can_flash(next.is_none() && self.chosen.iter().any(|fan| light_of(fan).is_some()));
        if next.is_none() && self.flashing.is_none() {
            return None;
        }
        self.flashing = next.map(|(zone, fan)| {
            let service = core.parts.service.clone();
            let flash = (fan, now + EACH);
            let sent = flash.clone();
            core.mail.run(
                move || service.call(Request::Identify { zone }, None).map(drop),
                move |app, answer| {
                    if let Err(reason) = answer {
                        app.home(|page, cx| {
                            if page.radiator.flashing.as_ref() == Some(&sent) {
                                page.radiator.pending.clear();
                                page.radiator.flashing = None;
                                cx.shell.complain(format!("Couldn't flash the fan lights. {reason}"));
                            }
                        });
                    }
                },
            );
            flash
        });
        for tick in &mut self.ticks {
            tick.is_flashing = self.flashing.as_ref().is_some_and(|(fan, _)| tick.key == fan.as_str());
        }
        data.set_fans(self.fans.show(self.ticks.iter().cloned()));
        self.flashing.as_ref().map(|_| EACH)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_numbers_are_words() {
        assert_eq!([0, 3, 12, 13].map(in_words), ["none", "three", "twelve", "13"]);
    }
}
