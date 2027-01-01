// SPDX-License-Identifier: GPL-3.0-or-later
//! Bluetooth pairing goes through Windows only after a scan, selection and confirmation.
use nocue_core::{
    ipc::ServiceEvent,
    pairing::{
        self, MODELS, Mode, Model,
        watch::{Progress, Target, Watch},
    },
};
use nocue_window::{Choice, Choices, DevicesData};
use std::{sync::Arc, time::Duration};

use crate::{
    app::{Core, Cx},
    desktop::bluetooth::{self, Candidate},
    rows::{Rows, choice},
    shell::Question,
};

#[cfg(windows)]
const NO_BLUETOOTH: &str = "Bluetooth pairing is unavailable in the demo.";
#[cfg(target_os = "linux")]
const NO_BLUETOOTH: &str = "noCUE can't pair Bluetooth devices on Linux. Use the Bluetooth settings of your desktop.";
#[cfg(windows)]
const NO_WATCH: &str = "Live verification is unavailable in the demo.";
#[cfg(target_os = "linux")]
const NO_WATCH: &str = "noCUE can't check a new pairing on Linux yet.";

#[derive(Default)]
pub struct Guide {
    pub open: bool,
    bluetooth: bool,
    selected: Vec<&'static Model>,
    modes: Rows<Choice>,
    models: [Rows<Choice>; 3],
    nearby: Rows<Choice>,
    scan: Option<Arc<()>>,
    scanning: bool,
    status: String,
    candidates: Vec<Candidate>,
    chosen: Option<usize>,
    watch: Option<Watch>,
    outcome: String,
}

impl Guide {
    pub fn mode(&mut self, id: &str) {
        if !self.open {
            return;
        }
        match id {
            "bluetooth" if !self.bluetooth => self.bluetooth = true,
            "receiver" if self.bluetooth => self.bluetooth = false,
            _ => return,
        }
        self.clear_scan();
        self.leave_watch();
        if self.bluetooth {
            self.selected.truncate(1);
        }
    }

    fn allows(&self, index: usize, model: &Model) -> bool {
        if index == 0 {
            return true;
        }
        !self.bluetooth
            && model.multipoint
            && self.selected.get(..index).is_some_and(|earlier| earlier.iter().all(|m| m.multipoint && m.kind != model.kind))
    }

    pub fn select(&mut self, index: i32, id: &str) {
        let Ok(index @ 0..=2) = usize::try_from(index) else { return };
        if !self.open || index > self.selected.len() {
            return;
        }
        if id == "none" {
            self.clear_scan();
            self.leave_watch();
            self.selected.truncate(index);
            return;
        }
        let Some(model) = u16::from_str_radix(id, 16).ok().and_then(pairing::model) else { return };
        if !self.allows(index, model) || self.selected.get(index) == Some(&model) {
            return;
        }
        self.clear_scan();
        self.leave_watch();
        // Never carry a previously selected extra device over to a new pairing.
        self.selected.truncate(index);
        self.selected.push(model);
    }

    fn choices(&self, index: usize) -> Choices {
        let Some(rows) = self.models.get(index) else { return Choices::default() };
        let mut models: Vec<_> = MODELS.iter().filter(|m| self.allows(index, m)).collect();
        if models.is_empty() {
            return Choices::default();
        }
        models.sort_by_key(|m| (m.name, m.pid));
        let active = self.selected.get(index).map_or_else(|| "none".into(), |m| format!("{:04X}", m.pid));
        let clear = choice("none", if index == 0 { "Choose a model" } else { "None" }, "");
        let list = models.into_iter().map(|m| choice(format!("{:04X}", m.pid), format!("{:04X} · {}", m.pid, m.name), ""));
        rows.choices(std::iter::once(clear).chain(list), &active)
    }

    fn instructions(&self, blocked: bool) -> (&'static str, String, Option<String>) {
        if blocked {
            return ("Pairing on hold", "Resolve the firmware update or recovery in Devices before changing a pairing.".into(), None);
        }
        if self.selected.is_empty() {
            return ("Find your model", "Choose a device above. Only models with reviewed instructions are listed.".into(), None);
        }
        if let Some(watch) = &self.watch {
            return match watch.progress() {
                Progress::Ready => (
                    "Pair with the keyboard shortcut",
                    "Check the model and original receiver. Keep a spare input device ready. Pairing can replace a previous link.\n\nLeave the receiver plugged in. Unplug the keyboard cable and select 2.4 GHz. If the keyboard does not reconnect, hold Fn + Delete for two seconds.\n\nKeep it awake. Stopping the watch cannot undo a pairing.".into(),
                    None,
                ),
                Progress::Observed => (
                    "Checking the new keyboard",
                    "Keep the keyboard awake and the receiver connected. Wait for another reading before testing typing.".into(),
                    None,
                ),
                _ => ("Checking the receiver", "Leave the receiver connected. Wait before pressing the pairing shortcut.".into(), None),
            };
        }
        let pids: Vec<_> = self.selected.iter().map(|m| m.pid).collect();
        let plan = pairing::plan(if self.bluetooth { Mode::Bluetooth } else { Mode::Receiver }, &pids);
        let title = match plan.action {
            "pair-bluetooth-guide" => "Pair over Bluetooth",
            "pair-multipoint-guide" => "Share a SLIPSTREAM receiver",
            "pair-keyboard-guide" => "Pair with the keyboard shortcut",
            "pair-headset-guide" => "Pair with the receiver button",
            "pair-icue-guide" => "Pair with iCUE",
            "pair-web-hub-guide" => "Pair with Corsair Web Hub",
            "pair-utility-guide" => "Pair with Corsair’s utility",
            _ => "Check compatibility",
        };
        let (links, steps): (Vec<_>, Vec<_>) = plan.steps.into_iter().partition(|line| line.starts_with("https://"));
        let text = steps.join("\n\n");
        let devices = self.selected.iter().map(|m| format!("{} ({:04X})", m.name, m.pid)).collect::<Vec<_>>().join(", ");
        let report = format!("{title} — {devices}\n\n{text}\n\n{}", links.join("\n"));
        (title, text, Some(report))
    }

    fn clear_scan(&mut self) {
        self.scan = None;
        self.scanning = false;
        self.candidates.clear();
        self.chosen = None;
        self.status.clear();
    }

    fn target(&self) -> Option<Target> {
        let [model] = self.selected.as_slice() else { return None };
        if !self.open || self.bluetooth {
            return None;
        }
        Target::new(model.pid)
    }

    pub fn leave_watch(&mut self) {
        self.watch = None;
        self.outcome.clear();
    }

    pub fn toggle_watch(&mut self, core: &Core) {
        if self.watch.take().is_some() {
            self.outcome = "Watch stopped. The keyboard can still finish pairing.".into();
        } else if let Some(target) = self.target()
            && crate::firmware::bluetooth_ready(core)
        {
            self.outcome.clear();
            self.watch = Some(Watch::new(target, core.now()));
        }
    }

    fn finish_watch(&mut self, progress: Progress) {
        self.outcome = match progress {
            Progress::Confirmed(slot) => format!("New pairing confirmed in slot {slot}. Test typing wirelessly."),
            Progress::Stopped(reason) => reason.into(),
            _ => return,
        };
        self.watch = None;
    }

    pub fn hear(&mut self, event: &ServiceEvent, received: Duration, now: Duration) {
        if let Some(watch) = &mut self.watch {
            let result = watch.hear(event, received, now);
            self.finish_watch(result);
        } else if matches!(event, ServiceEvent::Connected | ServiceEvent::Disconnected | ServiceEvent::VersionMismatch) {
            self.outcome.clear();
        }
    }

    pub fn poll(&mut self, core: &Core) {
        if !crate::firmware::bluetooth_ready(core) {
            self.leave_watch();
        } else if let Some(watch) = &mut self.watch {
            let progress = watch.poll(core.now());
            self.finish_watch(progress);
        }
    }

    pub fn next_wake(&self, now: Duration) -> Option<Duration> {
        self.watch.as_ref().map(|w| w.until().min(now.saturating_add(Duration::from_secs(1))))
    }

    fn watch_status(&self, core: &Core, ready: bool) -> String {
        if let Some(watch) = &self.watch {
            let seconds = watch.remaining(core.now()).as_secs_f64().ceil();
            return match watch.progress() {
                Progress::Ready => format!("Ready for the shortcut. {seconds} seconds left."),
                Progress::Observed => format!("New device seen. Waiting for confirmation. {seconds} seconds left."),
                _ => "Checking for a single receiver and a stable list of devices…".into(),
            };
        }
        if !core.firmware.enabled {
            NO_WATCH.into()
        } else if !ready {
            "Wait for the service, close competing tools and finish any update first.".into()
        } else if !self.outcome.is_empty() {
            self.outcome.clone()
        } else {
            "Check for a new pairing while you use the keyboard shortcut. Start with only the original receiver connected.".into()
        }
    }

    fn device(&self) -> Option<&'static Model> {
        let [model] = self.selected.as_slice() else { return None };
        (self.open && self.bluetooth && model.bluetooth).then_some(*model)
    }

    fn current(&self, token: &Arc<()>) -> bool {
        self.scan.as_ref().is_some_and(|scan| Arc::ptr_eq(scan, token))
    }

    #[cfg(test)]
    pub(crate) fn found_for_test(&mut self) {
        self.clear_scan();
        self.scan = Some(Arc::new(()));
        self.candidates.push(bluetooth::fake("K57 RGB"));
    }

    pub fn discover(&mut self, cx: &mut Cx<'_>) {
        let Some(device) = self.device() else { return };
        if self.scanning || !crate::firmware::bluetooth_ready(cx.core) {
            return;
        }
        self.clear_scan();
        self.scanning = true;
        let token = Arc::new(());
        self.scan = Some(token.clone());
        cx.core.mail.run(
            move || bluetooth::scan(device.pid),
            move |app, result| {
                app.devices(|page, cx| {
                    let guide = &mut page.pairing;
                    if !guide.current(&token) || !crate::firmware::bluetooth_ready(cx.core) {
                        return;
                    }
                    guide.scanning = false;
                    guide.status = match result {
                        Err(reason) => reason,
                        Ok(items) if items.is_empty() => "No matching devices found. Check pairing mode and scan again.".into(),
                        Ok(items) => {
                            guide.candidates = items;
                            "Check the name and connection. Keep other devices out of pairing mode.".into()
                        }
                    };
                });
            },
        );
    }

    pub fn pick(&mut self, id: &str) {
        self.chosen = id.parse::<usize>().ok().filter(|&i| i < self.candidates.len());
    }

    pub fn ask(&self, cx: &mut Cx<'_>) {
        let (Some(model), Some(i), Some(token)) = (self.device(), self.chosen, self.scan.clone()) else { return };
        let Some(item) = self.candidates.get(i) else { return };
        if self.scanning || !crate::firmware::bluetooth_ready(cx.core) {
            return;
        }
        let text = format!(
            "Selected model: {}.\nWindows found {} ({}).\n\nNames can be imitated. Check the device and any code Windows shows. A new pairing can replace a previous link.",
            model.name,
            item.name(),
            item.transport()
        );
        cx.shell.ask(Question::new("Pair this device in Windows?", text, "Pair", move |app| {
            app.devices(|page, cx| {
                let guide = &mut page.pairing;
                if !guide.current(&token)
                    || guide.device() != Some(model)
                    || guide.chosen != Some(i)
                    || !crate::firmware::bluetooth_ready(cx.core)
                {
                    cx.shell.complain("The selection or service changed. Check the device and scan again.");
                    return;
                }
                let Some(candidate) = guide.candidates.get(i).cloned() else { return };
                guide.clear_scan();
                cx.core.firmware.bluetooth_busy = true;
                cx.core.mail.run(
                    move || bluetooth::pair(model.pid, candidate),
                    |app, result| {
                        app.core.firmware.bluetooth_busy = false;
                        app.devices(|_, cx| match result {
                            Ok(message) => cx.shell.tell(message, cx.now()),
                            Err(reason) => cx.shell.complain(reason),
                        });
                    },
                );
            });
        }));
    }

    pub fn show(&mut self, data: &DevicesData, core: &Core) {
        self.poll(core);
        let blocked = crate::firmware::pairing_blocked(core);
        let ready = crate::firmware::bluetooth_ready(core);
        if !ready {
            self.clear_scan();
        }
        let visible = self.target().is_some() && !blocked;
        data.set_watch_visible(visible);
        data.set_watch_ready(ready && visible);
        data.set_watch_active(self.watch.is_some());
        data.set_watch_status(self.watch_status(core, ready));
        data.set_bt_visible(self.device().is_some() && !blocked);
        data.set_bt_ready(ready && !self.scanning);
        data.set_bt_status(
            if core.firmware.bluetooth_busy {
                "Waiting for Windows. Check for a pairing prompt."
            } else if !core.firmware.enabled {
                NO_BLUETOOTH
            } else if !ready {
                "Wait for the service, close other device tools and finish any update first."
            } else if self.scanning {
                "Looking for nearby devices…"
            } else if self.status.is_empty() {
                "Put only the chosen device in pairing mode. Scanning takes about ten seconds."
            } else {
                &self.status
            }
            .into(),
        );
        let selected = self.chosen.map_or_else(|| "none".into(), |i| i.to_string());
        let nearby =
            self.candidates.iter().enumerate().map(|(i, c)| choice(i.to_string(), format!("{} · {}", c.name(), c.transport()), ""));
        data.set_bt_candidates(self.nearby.choices(std::iter::once(choice("none", "Choose a device", "")).chain(nearby), &selected));
        let current = if self.bluetooth { "bluetooth" } else { "receiver" };
        data.set_pairing_modes(self.modes.choices([choice("receiver", "Receiver", ""), choice("bluetooth", "Bluetooth", "")], current));
        data.set_pairing_first(self.choices(0));
        data.set_pairing_second(self.choices(1));
        data.set_pairing_third(self.choices(2));
        let (title, steps, report) = self.instructions(blocked);
        data.set_pairing_heading(title.into());
        data.set_pairing_steps(steps);
        data.set_pairing_can_copy(report.is_some());
    }

    pub fn copy(&self, cx: &mut Cx<'_>) {
        if !self.open {
            return;
        }
        let Some(text) = self.instructions(crate::firmware::pairing_blocked(cx.core)).2 else { return };
        let desk = cx.core.desk.clone();
        cx.core.mail.run(
            move || Ok(desk.copy(&text)),
            |app, result| {
                app.devices(|_, cx| {
                    if result == Ok(true) {
                        let now = cx.now();
                        cx.shell.tell("Copied the pairing steps and Corsair links.", now);
                    } else {
                        cx.shell.complain("Could not copy the steps. Please try again.");
                    }
                });
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_rejects_invalid_slots_duplicate_roles_and_unsupported_devices() {
        let mut guide = Guide { open: true, ..Default::default() };
        for (index, id) in [(1, "1B6E"), (-1, "1B6E"), (0, "2B00"), (0, "not a PID")] {
            guide.select(index, id);
        }
        assert!(guide.selected.is_empty());
        guide.select(0, "1B6E");
        guide.select(1, "1BB6");
        guide.select(1, "2B02");
        assert_eq!(guide.selected.len(), 1);
        guide.select(1, "1B98");
        guide.select(2, "0A69");
        let (_, text, report) = guide.instructions(false);
        assert!(text.contains("headset") && !text.contains("https://"));
        let report = report.unwrap();
        assert!(["1B6E", "1B98", "0A69", "https://"].iter().all(|s| report.contains(s)));
        assert!(guide.instructions(true).2.is_none());
        guide.mode("bluetooth");
        guide.select(1, "1B98");
        assert_eq!(guide.selected.len(), 1);
        guide.mode("receiver");
        guide.select(1, "1B98");
        guide.select(0, "2B02");
        assert_eq!(guide.selected.len(), 1);
    }
}
