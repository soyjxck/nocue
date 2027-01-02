// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{attempt, lock, supervisor::Supervisor};
use nocue_core::{
    config::{NoCueConfig, ScreenConfig},
    firmware::{FirmwareControl, FirmwareTarget},
    ipc::{Handler, MAX_MEDIA_BYTES, Reply, Request, Response, ServiceInfo},
    key::{Hands, KeyJobs},
    scene::{Chosen, Scene},
    state::SystemState,
    store::{MediaLibrary, Settings, SettingsStore, is_media_id},
};
use std::{collections::BTreeMap, sync::Arc};

const READING: &str = "noCUE is still reading its settings. Try again in a moment.";

pub(crate) struct Api {
    pub host: Arc<Supervisor>,
    pub settings: Arc<dyn SettingsStore>,
    pub media: Arc<dyn MediaLibrary>,
    pub memory: fn() -> bool,
    pub firmware: Option<Arc<dyn FirmwareControl>>,
}

#[derive(PartialEq, Eq)]
enum Handoff {
    Pause,
    Resume,
    Clear,
}

impl Api {
    fn handoff(&self, session: Option<u32>, target: FirmwareTarget, action: Handoff) -> Result<Response, String> {
        const UNAVAILABLE: &str = "Quit iCUE from its tray icon and wait for the noCUE service to be ready, then try again.";
        let Some(driver) = self.firmware.as_ref().filter(|_| target.valid()) else {
            return Err("This device cannot be released for a firmware update.".into());
        };
        let here = || session.is_some_and(|s| s != 0 && s != u32::MAX && s == (self.host.hub.session)());
        if !here() {
            return Err("Use noCUE on the PC connected to the device.".into());
        }
        let _change = self.host.firmware_change.try_lock().map_err(|_| "A firmware request is already in progress.")?;
        let state = driver.status();
        if action == Handoff::Pause && (state.problem.is_some() || state.paused.is_some() || !state.targets.contains(&target)) {
            return Err("The device is no longer available. Check Devices and try again.".into());
        }
        if action != Handoff::Pause && state.paused.as_ref() != Some(&target) {
            return Err("This device is not paused. Check Devices and try again.".into());
        }
        if action == Handoff::Clear && !state.can_clear {
            return Err("noCUE cannot confirm that the device has been removed.".into());
        }
        let run = self.host.active().filter(|run| self.host.can_handoff(run) && here()).ok_or(UNAVAILABLE)?;
        if action == Handoff::Pause {
            driver.pause(&target)?;
            // A late iCUE start or a new service run must never grant permission to open the browser.
            // Leave the durable pause in place until the owner resumes.
            let ready = self.host.can_handoff(&run) && here() && {
                let state = driver.status();
                state.paused.as_ref() == Some(&target) && state.problem.is_none()
            };
            if !ready {
                return Err("The handoff could not be confirmed. Quit iCUE from its tray icon and resume the device in Devices.".into());
            }
            Ok(Response::Done)
        } else if action == Handoff::Resume {
            driver.resume(&target).map(Response::Text)
        } else {
            driver.clear(&target)?;
            Ok(Response::Done)
        }
    }

    fn loaded(&self) -> Result<Settings, &'static str> {
        let settings = self.settings.current();
        (!settings.loading()).then_some(settings).ok_or(READING)
    }

    fn update(&self, change: impl Fn(&mut NoCueConfig)) -> Result<Response, String> {
        let prepare = self.host.hub.consent.before_save(self.loaded()?);
        let updated = self.settings.update(&|config| {
            prepare(config);
            change(config);
        })?;
        self.host.refresh(&*self.settings);
        Ok(Response::Config((*updated.config).clone()))
    }

    fn dispatch(&self, session: Option<u32>, request: Request, file: Option<Vec<u8>>) -> Result<Reply, String> {
        let hub = &self.host.hub;
        if file.is_some() && !matches!(request, Request::AddMedia { .. } | Request::RestoreIfUnchanged(_)) {
            return Err("Unexpected file.".into());
        }
        if matches!(request, Request::DeleteMedia { .. } | Request::DiscardMedia { .. } | Request::Adjust(_) | Request::ChooseScene(_)) {
            self.loaded()?;
        }
        let reply = match request {
            Request::Info => Response::Info(ServiceInfo {
                version: env!("CARGO_PKG_VERSION").into(),
                memory_driver_installed: (self.memory)(),
                read_only: hub.read_only.load(std::sync::atomic::Ordering::SeqCst),
            }),
            Request::Config => Response::Config((*self.ready_config().ok_or(READING)?).clone()),
            Request::SetCooling(c) => self.update(|v| v.cooling.clone_from(&c))?,
            Request::CalibrateFan { fan } => {
                if fan.is_some() && self.host.active().is_none() {
                    return Err("Wait for noCUE to control the fans before calibrating.".into());
                }
                hub.calibrate(session, fan)?;
                Response::Done
            }
            Request::SetLighting(c) => self.update(|v| v.lighting.clone_from(&c))?,
            Request::Adjust(change) => {
                if !change.valid(&self.config()) {
                    return Err("Choose a saved cooling profile or a brightness from 0 to 100.".into());
                }
                self.update(|config| change.apply(config))?
            }
            Request::SetScreen(c) if is_known(&c) => self.update(|v| v.screen.clone_from(&c))?,
            Request::SetScreenOf { device_id, config } if config.as_ref().is_none_or(is_known) => self.update(|v| match &config {
                Some(c) => _ = v.screens.insert(device_id.clone(), c.clone()),
                None => _ = v.screens.remove(&device_id),
            })?,
            Request::SetDevice { device_id, config } => self.update(|v| match &config {
                Some(c) => _ = v.devices.insert(device_id.clone(), c.clone()),
                None => _ = v.devices.remove(&device_id),
            })?,
            Request::SetGeneral(c) => self.update(|v| v.general.clone_from(&c))?,
            Request::SetGroups(groups) => self.update(|v| v.groups.clone_from(&groups))?,
            Request::SetScenes(scenes) if scenes.iter().flat_map(screens_of).all(is_known) => {
                self.update(|v| v.scenes.clone_from(&scenes))?
            }
            Request::ChooseScene(id) => {
                let at = (hub.moment)().now;
                let is_there = |id: &String| self.config().scenes.iter().any(|scene| scene.id == *id);
                if !id.as_ref().is_none_or(is_there) {
                    return Err("This scene is not there any more. Choose another one.".into());
                }
                self.update(|v| v.scene = Chosen { id: id.clone(), at })?
            }
            Request::Restore(config) if every_screen(&config).all(is_known) => self.update(|v| restore(v, &config))?,
            Request::RestoreIfUnchanged(config) if every_screen(&config).all(is_known) => {
                let expected = file
                    .as_deref()
                    .filter(|v| (1..=nocue_core::ipc::MAX_MESSAGE_BYTES).contains(&v.len()))
                    .ok_or("The settings to compare are missing or too large.")?;
                let prepare = hub.consent.before_save(self.loaded()?);
                let updated = self.settings.update_if_unchanged(expected, &prepare, &|v| restore(v, &config))?;
                self.host.refresh(&*self.settings);
                Response::Config((*updated.config).clone())
            }
            Request::ListMedia => Response::Media(self.media.list()?),
            Request::AddMedia { name } => {
                if name.trim().is_empty() || name.contains(['/', '\\', ':']) || name.chars().any(char::is_control) {
                    return Err("Choose a picture name without a path.".into());
                }
                let content = file.filter(|v| !v.is_empty() && v.len() <= MAX_MEDIA_BYTES).ok_or("Choose a picture up to 32 MB.")?;
                Response::Added(self.media.add(&name, content, &self.host.done)?)
            }
            Request::GetMedia { id } if is_media_id(&id) => return Ok((Response::File, Some(self.media.get(&id)?))),
            Request::DiscardMedia { id } if is_media_id(&id) => {
                if !every_screen(&self.settings.current().config).any(|screen| pictures(screen).contains(&&id)) {
                    self.media.remove(&id)?;
                }
                Response::Done
            }
            Request::DeleteMedia { id } if is_media_id(&id) => {
                self.media.remove(&id)?;
                if every_screen(&self.config()).any(|screen| pictures(screen).contains(&&id)) {
                    self.update(|v| {
                        let of_scenes = v.scenes.iter_mut().flat_map(|scene| scene.screens.values_mut().chain(&mut scene.screen));
                        v.screens.values_mut().chain([&mut v.screen]).chain(of_scenes).for_each(|screen| take_down(screen, &id));
                    })?;
                }
                Response::Done
            }
            Request::StreamZone { device_id, zone, pixels } => {
                let lamps = lock(&hub.lamps);
                if device_id.len() > 256
                    || zone.len() > 256
                    || !(1..=4096).contains(&pixels.len())
                    || !lamps
                        .get(&device_id)
                        .is_some_and(|d| d.connected && d.zones.iter().any(|z| z.id == zone && z.count == pixels.len()))
                    || !lock(&hub.stream).push(device_id, zone, pixels, hub.clock.now())
                {
                    return Err("Choose a connected lighting zone and send one colour per LED.".into());
                }
                Response::Done
            }
            Request::Identify { zone }
                if !zone.is_empty()
                    && zone.len() <= 256
                    && hub.capture().devices.iter().any(|d| d.zones.iter().any(|z| zone == format!("{}/{}", d.id, z.id))) =>
            {
                *lock(&hub.flash) = Some((zone, hub.clock.now()));
                Response::Done
            }
            // Older clients can still send this. Only iCUE can give back coolers we may not touch.
            Request::CloseIcue => {
                return Err("Right-click the iCUE tray icon and choose Quit so iCUE can return control to your devices.".into());
            }
            Request::ForgetAbsent(id) => {
                if !session.is_some_and(|s| s != 0 && s != u32::MAX && s == (hub.session)()) {
                    return Err("Use noCUE on the PC connected to the cooler.".into());
                }
                if id.is_empty() || !self.host.forget_absent(&id) {
                    return Err("Could not confirm that this cooler has been removed. Check Devices and try again.".into());
                }
                Response::Done
            }
            Request::PauseFirmware(target) => self.handoff(session, target, Handoff::Pause)?,
            Request::ResumeFirmware(target) => self.handoff(session, target, Handoff::Resume)?,
            Request::ClearFirmwarePause(target) => self.handoff(session, target, Handoff::Clear)?,
            Request::Diagnostics => {
                let state = hub.capture();
                let codes = state.alerts.iter().map(|a| a.code.as_str()).collect::<Vec<_>>().join(", ");
                let history = hub.log.recent();
                Response::Text(format!(
                    "noCUE {}\nCooling {:?}, channels {}, devices {}\nMemory driver installed {}\nAlerts {codes}\n\nRecent service log (UTC)\n{history}",
                    env!("CARGO_PKG_VERSION"),
                    state.cooling,
                    state.channels.len(),
                    state.devices.len(),
                    (self.memory)()
                ))
            }
            _ => return Err("Check the picture or lighting zone and try again.".into()),
        };
        Ok((reply, None))
    }
}
fn screens_of(scene: &Scene) -> impl Iterator<Item = &ScreenConfig> {
    scene.screens.values().chain(&scene.screen)
}

fn every_screen(config: &NoCueConfig) -> impl Iterator<Item = &ScreenConfig> {
    config.screens.values().chain([&config.screen]).chain(config.scenes.iter().flat_map(screens_of))
}

/// Everything but the answers to whether noCUE may control a cooler: a file cannot say yes for the user, and it can come from another PC.
fn restore(now: &mut NoCueConfig, backup: &NoCueConfig) {
    let mut answers: BTreeMap<_, _> = now.devices.iter().filter_map(|(id, device)| Some((id.clone(), device.control?))).collect();
    now.clone_from(backup);
    for (id, device) in &mut now.devices {
        device.control = answers.remove(id).or(device.control.filter(|may| !may));
    }
    for (id, may) in answers {
        now.devices.entry(id).or_default().control = Some(may);
    }
}

/// Every picture that these settings name.
fn pictures(screen: &ScreenConfig) -> Vec<&String> {
    let own = [&screen.media_id, &screen.design.background.media_id].into_iter().flatten();
    own.chain(screen.slides.iter().flat_map(|slide| pictures(&slide.screen))).collect()
}

fn is_known(screen: &ScreenConfig) -> bool {
    pictures(screen).into_iter().all(|id| is_media_id(id))
}

fn take_down(screen: &mut ScreenConfig, id: &String) {
    for media_id in [&mut screen.media_id, &mut screen.design.background.media_id] {
        if media_id.as_ref() == Some(id) {
            *media_id = None;
        }
    }
    screen.slides.iter_mut().for_each(|slide| take_down(&mut slide.screen, id));
}

impl Handler for Api {
    fn handle(&self, request: Request, file: Option<Vec<u8>>) -> Reply {
        self.handle_from(None, request, file)
    }
    fn handle_from(&self, session: Option<u32>, request: Request, file: Option<Vec<u8>>) -> Reply {
        match attempt(|| self.dispatch(session, request, file)) {
            Some(Ok(reply)) => reply,
            // Store errors are written for the user by contract. Panics never cross the pipe.
            Some(Err(reason)) => (Response::Error(reason), None),
            None => (Response::Error("The service could not handle that request. Try again.".into()), None),
        }
    }
    fn state(&self) -> Arc<SystemState> {
        let mut state = attempt(|| self.host.hub.capture()).unwrap_or_default();
        if let Some(firmware) = &self.firmware {
            let mut status = attempt(|| firmware.status()).unwrap_or_else(|| nocue_core::firmware::FirmwareState {
                problem: Some("Cannot check the firmware handoff. Restart noCUE after closing the updater.".into()),
                ..Default::default()
            });
            if status.paused.is_some() || status.problem.is_some() || self.host.active().is_none() {
                status.targets.clear();
            }
            Arc::make_mut(&mut state).firmware = status;
        }
        state
    }
    fn lend(&self, hands: Arc<dyn Hands>, jobs: KeyJobs) {
        self.host.hub.desk.lend(hands, jobs);
    }
    fn cued(&self, app: Arc<dyn Hands>, scenes: Vec<String>) {
        let hub = &self.host.hub;
        hub.stage.ask(app, scenes, (hub.moment)().now);
        self.host.refresh(&*self.settings);
    }
    fn cued_since(&self, app: Arc<dyn Hands>, scenes: Vec<nocue_core::scene::Cued>) {
        let hub = &self.host.hub;
        hub.stage.ask_since(app, scenes, (hub.moment)().now);
        self.host.refresh(&*self.settings);
    }
    fn config(&self) -> Arc<NoCueConfig> {
        self.ready_config().unwrap_or_else(|| lock(&self.host.hub.settings).config.clone())
    }
    fn ready_config(&self) -> Option<Arc<NoCueConfig>> {
        attempt(|| self.loaded().map(|settings| self.host.hub.with_answers(settings).config).ok()).flatten()
    }
}
