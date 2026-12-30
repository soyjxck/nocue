// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{attempt, lock, supervisor::Supervisor};
use nocue_core::{
    config::{NoCueConfig, ScreenConfig},
    ipc::{Handler, MAX_MEDIA_BYTES, Reply, Request, Response, ServiceInfo},
    key::{Hands, KeyJobs},
    scene::{Chosen, Scene},
    state::SystemState,
    store::{MediaLibrary, SettingsStore, is_media_id},
};
use std::{collections::BTreeMap, sync::Arc};

pub(crate) struct Api {
    pub host: Arc<Supervisor>,
    pub settings: Arc<dyn SettingsStore>,
    pub media: Arc<dyn MediaLibrary>,
    pub memory: fn() -> bool,
}

impl Api {
    fn update(&self, change: impl Fn(&mut NoCueConfig)) -> Result<Response, String> {
        let updated = self.settings.update(&change)?;
        self.host.refresh(&*self.settings);
        Ok(Response::Config((*updated.config).clone()))
    }

    fn dispatch(&self, request: Request, file: Option<Vec<u8>>) -> Result<Reply, String> {
        let hub = &self.host.hub;
        if file.is_some() && !matches!(request, Request::AddMedia { .. }) {
            return Err("Unexpected file.".into());
        }
        let reply = match request {
            Request::Info => {
                Response::Info(ServiceInfo { version: env!("CARGO_PKG_VERSION").into(), memory_driver_installed: (self.memory)() })
            }
            Request::Config => Response::Config((*self.config()).clone()),
            Request::SetCooling(c) => self.update(|v| v.cooling.clone_from(&c))?,
            Request::SetLighting(c) => self.update(|v| v.lighting.clone_from(&c))?,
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
            Request::ListMedia => Response::Media(self.media.list()?),
            Request::AddMedia { name } => {
                if name.trim().is_empty() || name.contains(['/', '\\', ':']) || name.chars().any(char::is_control) {
                    return Err("Choose a picture name without a path.".into());
                }
                let content = file.filter(|v| !v.is_empty() && v.len() <= MAX_MEDIA_BYTES).ok_or("Choose a picture up to 32 MB.")?;
                Response::Added(self.media.add(&name, content, &self.host.done)?)
            }
            Request::GetMedia { id } if is_media_id(&id) => return Ok((Response::File, Some(self.media.get(&id)?))),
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
            Request::Identify { zone }
                if !zone.is_empty()
                    && zone.len() <= 256
                    && hub.capture().devices.iter().any(|d| d.zones.iter().any(|z| zone == format!("{}/{}", d.id, z.id))) =>
            {
                *lock(&hub.flash) = Some((zone, hub.clock.now()));
                Response::Done
            }
            Request::CloseIcue => {
                if !self.host.close_icue() {
                    return Err("Could not finish closing iCUE safely. Check cooling and close iCUE in the tray.".into());
                }
                Response::Done
            }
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
        match attempt(|| self.dispatch(request, file)) {
            Some(Ok(reply)) => reply,
            // Store errors are written for the user by contract. Panics never cross the pipe.
            Some(Err(reason)) => (Response::Error(reason), None),
            None => (Response::Error("The service could not handle that request. Try again.".into()), None),
        }
    }
    fn state(&self) -> Arc<SystemState> {
        attempt(|| self.host.hub.capture()).unwrap_or_default()
    }
    fn lend(&self, hands: Arc<dyn Hands>, jobs: KeyJobs) {
        self.host.hub.desk.lend(hands, jobs);
    }
    fn cued(&self, app: Arc<dyn Hands>, scenes: Vec<String>) {
        let hub = &self.host.hub;
        hub.stage.ask(app, scenes, (hub.moment)().now);
        self.host.refresh(&*self.settings);
    }
    fn config(&self) -> Arc<NoCueConfig> {
        attempt(|| self.settings.current().config).unwrap_or_else(|| lock(&self.host.hub.settings).config.clone())
    }
}
