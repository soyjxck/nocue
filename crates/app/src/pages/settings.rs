// SPDX-License-Identifier: GPL-3.0-or-later
pub(crate) mod backup;

use nocue_core::{
    config::{CoolingProfile, MAX_PROFILES},
    import::{IcueImage, IcueImport, default_icue_folder},
    ipc::{Request, Response},
};
use nocue_window::{Choice, MainWindow, SettingsData};

use crate::{
    app::{App, Core, Cx},
    desktop,
    logic::{
        advice::Notifications,
        names, profiles,
        session::{Link, Pace},
        units,
    },
    parts::{AppParts, Companion},
    rows::{Rows, choice},
    shell::{Body, ImportPlan, Question, Tick},
    troubles,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Default)]
pub struct SettingsPage {
    recording_busy: bool,
    /// Asked once per window. Windows doesn't say when it changes.
    starts_with_windows: Option<bool>,
    test: Option<Test>,
    is_importing: bool,
    import: Option<Import>,
    themes: Rows<Choice>,
    color_modes: Rows<Choice>,
    units: Rows<Choice>,
    update_modes: Rows<Choice>,
    thermal_sources: Rows<Choice>,
}

/// How far the test warning has come.
#[derive(Clone, Copy, PartialEq)]
enum Test {
    Asked,
    Out(Notifications),
    CameBack,
}

/// An import on its way. The profiles go through the settings like any other change, and the pictures one by one beside that.
struct Import {
    ids: Vec<String>,
    /// How many were added and how many weren't. `None` while that is still going on.
    pictures: Option<(usize, usize)>,
}

impl SettingsPage {
    pub fn record(&mut self, cx: &mut Cx<'_>, on: bool) {
        let Some(user) = cx.core.keys.user.clone() else { return };
        if self.recording_busy {
            return;
        }
        let sensors = if on {
            let Some(state) = cx.core.session.state() else { return };
            state
                .sensors
                .iter()
                .take(nocue_user::MAX_COLUMNS)
                .map(|s| nocue_user::Column { sensor_id: s.id.clone(), name: s.name.clone(), kind: s.kind })
                .collect()
        } else {
            Vec::new()
        };
        self.recording_busy = true;
        cx.core.mail.run(
            move || {
                let recording = if on {
                    let folder = nocue_user::recordings_folder().ok_or("Couldn't find your Documents folder.")?;
                    Some(nocue_user::Recording { sensors, every: 5, folder })
                } else {
                    None
                };
                user.record(recording)
            },
            |app, result| {
                app.settings(|page, cx| {
                    page.recording_busy = false;
                    if let Err(error) = result {
                        cx.shell.complain(error);
                    }
                })
            },
        );
    }

    pub fn choose_unit(&mut self, cx: &mut Cx<'_>, id: &str) {
        let now = cx.now();
        cx.core.session.change_general(Pace::Click, now, |general| general.fahrenheit = id == "f");
    }

    pub fn connect(&mut self, cx: &mut Cx<'_>, kind: crate::integrations::Kind, on: bool) {
        if let Err(error) = cx.core.integrations.set(kind, on, cx.core.parts.service.clone()) {
            cx.shell.complain(error);
        }
    }

    pub fn set_starts_with_windows(&mut self, cx: &mut Cx<'_>, on: bool) {
        if !cx.core.desk.set_starts_with_windows(on) {
            cx.shell.complain("Windows didn't allow that change. You can turn noCUE on or off in Task Manager, under Startup apps.");
        }
        self.starts_with_windows = Some(cx.core.desk.starts_with_windows());
    }

    // Warnings

    pub fn test_warning(&mut self, cx: &mut Cx<'_>) {
        if self.test != Some(Test::Asked) {
            self.test = Some(Test::Asked);
            cx.core.test_warning();
        }
    }

    pub fn test_is_out(&mut self, outcome: Notifications) {
        // Somebody may be quick with the mouse.
        if self.test == Some(Test::Asked) {
            self.test = Some(Test::Out(outcome));
        }
    }

    /// The user clicked it. The window may be another one than the one it was asked for in.
    pub fn test_came_back(&mut self) {
        self.test = Some(Test::CameBack);
    }

    // iCUE

    pub fn import(&mut self, cx: &mut Cx<'_>) {
        if self.is_importing || cx.core.backups.busy() || !cx.core.session.can_change() {
            return;
        }
        self.is_importing = true;
        let importer = cx.core.parts.importer.clone();
        cx.core.mail.run(
            move || Ok(default_icue_folder().map(|folder| importer.read(&folder)).unwrap_or_default()),
            |app, found| {
                app.settings(|page, cx| match found {
                    Ok(found) => page.ask_about(cx, found),
                    Err(_) => {
                        page.is_importing = false;
                        cx.shell.complain("iCUE's settings couldn't be read. Close iCUE and try again.");
                    }
                });
            },
        );
    }

    fn ask_about(&mut self, cx: &mut Cx<'_>, found: IcueImport) {
        if found.profiles.is_empty() && found.images.is_empty() {
            self.is_importing = false;
            let now = cx.now();
            cx.shell.tell(found.notes.first().map_or("There was nothing to bring over from iCUE.", String::as_str), now);
            return;
        }
        let plan = plan(found, cx.core.session.cooling().map_or(&[], |c| &c.profiles));
        cx.shell.ask(Question {
            title: "Bring these over from iCUE?".into(),
            text: "Nothing changes in iCUE, and noCUE keeps using the profile it has now.".into(),
            accept: "Import",
            body: Body::Import(Box::new(plan)),
            then: Box::new(|app: &mut App, body| {
                if let Body::Import(plan) = body {
                    app.settings(|page, cx| page.carry_out(cx, *plan));
                }
            }),
        });
    }

    /// The user said no.
    pub fn import_is_over(&mut self) {
        self.is_importing = false;
    }

    fn carry_out(&mut self, cx: &mut Cx<'_>, plan: ImportPlan) {
        fn ticked<T>(items: Vec<T>, ticks: &[Tick]) -> Vec<T> {
            items.into_iter().zip(ticks).filter(|(_, tick)| tick.on).map(|(item, _)| item).collect()
        }
        let profiles = ticked(plan.found.profiles, &plan.profiles);
        let pictures = ticked(plan.found.images, &plan.pictures);
        let mut ids = Vec::new();
        if !profiles.is_empty() {
            let (now, catalog) = (cx.now(), cx.core.parts.profiles.clone());
            cx.core.session.change_cooling(Pace::Click, now, |config| {
                for profile in profiles {
                    let (id, name) = (profiles::free_id(config), profiles::free_name(&*catalog, config, &profile.name));
                    if config.profiles.len() < MAX_PROFILES {
                        config.profiles.push(CoolingProfile { id: id.clone(), name, built_in: false, ..profile });
                    }
                    ids.push(id);
                }
            });
        }
        self.import = Some(Import { ids, pictures: pictures.is_empty().then_some((0, 0)) });
        if !pictures.is_empty() {
            let (parts, all) = (cx.core.parts.clone(), pictures.len());
            cx.core.mail.run(
                move || Ok(add_pictures(&parts, &pictures)),
                move |app, result| {
                    app.settings(|page, _| {
                        if let Some(import) = &mut page.import {
                            import.pictures = Some(result.unwrap_or((0, all)));
                        }
                    });
                    app.screen(|page, _| page.forget_library());
                },
            );
        }
    }

    /// Says how the import went once everything about it has been answered.
    pub fn follow_import(&mut self, cx: &mut Cx<'_>) {
        let Some((pictures, failed)) = self.import.as_ref().and_then(|i| i.pictures).filter(|_| cx.core.session.is_cooling_settled())
        else {
            return;
        };
        let ids = self.import.take().map(|i| i.ids).unwrap_or_default();
        self.is_importing = false;
        // Only counts what the service really stored.
        let stored = cx.core.session.stored().map_or(0, |c| c.cooling.profiles.iter().filter(|p| ids.contains(&p.id)).count());
        let missing = ids.len() - stored.min(ids.len());
        let both = |profiles, pictures| {
            let some = [(profiles, "profile"), (pictures, "picture")].into_iter().filter(|(count, _)| *count > 0);
            some.map(|(count, what)| names::count(count, what)).collect::<Vec<_>>().join(" and ")
        };
        let (done, not_done) = (both(stored, pictures), both(missing, failed));
        if !not_done.is_empty() {
            let done = if done.is_empty() { "Nothing" } else { &done };
            cx.shell.complain(format!("{done} brought over. {not_done} couldn't be added."));
        } else if !done.is_empty() {
            let place = match (stored > 0, pictures > 0) {
                (true, true) => "profiles under Cooling and pictures under Screen",
                (true, false) => "profiles under Cooling",
                _ => "pictures under Screen",
            };
            let now = cx.now();
            cx.shell.tell(format!("{done} brought over. You'll find {place}."), now);
        }
    }

    // Help

    pub fn copy_observations(&mut self, cx: &mut Cx<'_>) {
        let Some(state) = cx.core.session.state().filter(|_| cx.core.session.link() == Link::Connected) else {
            cx.shell.complain("Connect to the service before copying readings.");
            return;
        };
        // Only a live session has a User. Linux has no local integrations even with real readings.
        let simulated = cx.core.keys.user.is_none() || (cfg!(debug_assertions) && std::env::var("NOCUE_PIPE").is_ok());
        let Ok(text) = nocue_engine::public::community::capture(state, simulated) else {
            cx.shell.complain("No connected device with a supported report. Check Devices and try again.");
            return;
        };
        let desk = cx.core.desk.clone();
        cx.core.mail.run(
            move || Ok(desk.copy(&text)),
            |app, copied| {
                app.settings(|_, cx| {
                    if copied == Ok(true) {
                        let now = cx.now();
                        cx.shell.tell("Copied readings. Paste them into the community reviewer before sharing.", now);
                    } else {
                        cx.shell.complain("The clipboard is in use by another program. Please try again.");
                    }
                });
            },
        );
    }

    pub fn copy_diagnostics(&mut self, cx: &mut Cx<'_>) {
        let (service, desk) = (cx.core.parts.service.clone(), cx.core.desk.clone());
        let link = cx.core.session.link();
        cx.core.mail.run(
            move || {
                let service = match link {
                    Link::Connected => match service.call(Request::Diagnostics, None) {
                        Ok((Response::Text(text), _)) => text,
                        Ok(_) => "The service gave no report.".into(),
                        Err(reason) => reason,
                    },
                    _ => "The service isn't answering.".into(),
                };
                Ok(desk.copy(&report(&service, link, desk.notifications())))
            },
            |app, is_copied| {
                app.settings(|_, cx| {
                    let now = cx.now();
                    if is_copied == Ok(true) {
                        cx.shell.tell("Copied. Paste it into your bug report. It holds no serial numbers or names.", now);
                    } else {
                        cx.shell.complain("The clipboard is in use by another program. Please try again.");
                    }
                });
            },
        );
    }

    pub fn open_companion(&mut self, cx: &mut Cx<'_>, tool: Companion) {
        if !cx.core.integrations.available {
            return;
        }
        let desk = cx.core.desk.clone();
        cx.core.mail.run(
            move || Ok(desk.open_companion(tool)),
            move |app, opened| {
                if opened != Ok(true) {
                    app.complain(format!("Could not open the tool. Check for {} in your noCUE folder.", tool.file()));
                }
            },
        );
    }

    pub fn read_licence(&mut self, cx: &mut Cx<'_>) {
        let desk = cx.core.desk.clone();
        cx.core.mail.run(
            move || Ok(desk.open_licence()),
            |app, is_open| {
                if is_open != Ok(true) {
                    app.complain(
                        "The licence couldn't be opened. It's the GNU General Public License, version 3, at gnu.org/licenses/gpl-3.0.",
                    );
                }
            },
        );
    }

    pub fn show(&mut self, core: &Core, window: &MainWindow) {
        let data = window.global::<SettingsData>();
        let themes = [choice("glass", "Liquid Glass", ""), choice("classic", "Classic", "")];
        let modes = [choice("system", "System", ""), choice("light", "Light", ""), choice("dark", "Dark", "")];
        data.set_themes(self.themes.choices(themes, core.appearance.theme()));
        data.set_color_modes(self.color_modes.choices(modes, core.appearance.mode()));
        crate::thermal_actions::show(core, &data, &mut self.thermal_sources);
        let updates = &core.updates;
        data.set_can_update(updates.enabled() && !core.backups.writing());
        data.set_install_block(crate::firmware::install_block(core).unwrap_or_default().into());
        data.set_update_previews(updates.previews());
        data.set_update_text(
            if core.integrations.available { updates.message.as_str() } else { "Update checks are off in the demo." }.into(),
        );
        data.set_update_action(updates.action());
        let modes = [
            choice("manual", "Manual", "Check only when asked"),
            choice("notify", "Notify", "Check daily and notify me"),
            choice("auto", "Automatic", "Download and open Setup on Quit"),
        ];
        data.set_update_modes(self.update_modes.choices(modes, updates.mode()));
        data.set_can_connect(core.integrations.available);
        let recording = core.keys.user.as_ref().map(|user| user.recording()).unwrap_or_default();
        let active = recording.recording.is_some();
        data.set_recording(active);
        data.set_can_record(
            !self.recording_busy && core.keys.user.is_some() && (active || core.session.state().is_some_and(|s| !s.sensors.is_empty())),
        );
        data.set_record_status(
            recording.problem.unwrap_or_else(|| if active { format!("{} rows in this file", recording.lines) } else { String::new() }),
        );
        data.set_web_enabled(core.integrations.on(crate::integrations::Kind::Web));
        data.set_rgb_enabled(core.integrations.on(crate::integrations::Kind::Rgb));
        let session = &core.session;
        let units = [choice("c", "°C", "Celsius"), choice("f", "°F", "Fahrenheit")];
        data.set_units(self.units.choices(units, if session.fahrenheit() { "f" } else { "c" }));
        data.set_starts_with_windows(*self.starts_with_windows.get_or_insert_with(|| core.desk.starts_with_windows()));
        data.set_can_test(self.test != Some(Test::Asked));
        data.set_test_result(
            match self.test {
                None => "",
                Some(Test::Asked) => "Asking Windows…",
                Some(Test::Out(outcome)) => outcome.about_test(),
                Some(Test::CameBack) => "Your click led back here, so warnings reach you.",
            }
            .into(),
        );
        backup::show(core, self.is_importing, &data);
        data.set_can_import(session.can_change() && !self.is_importing && !core.backups.busy());
        data.set_import_label(if self.is_importing { "Working…" } else { "Import from iCUE…" }.into());
        data.set_version(match session.info() {
            Some(service) if service.version != VERSION => format!("Version {VERSION}, service {}", service.version),
            _ => format!("Version {VERSION}"),
        });
    }
}

/// Everything is ticked, except for profiles that are already here.
fn plan(found: IcueImport, have: &[CoolingProfile]) -> ImportPlan {
    let tick = |name: &str, detail: String, on| Tick { name: name.into(), detail, on };
    let is_known = |name: &str| have.iter().any(|p| p.name.to_lowercase() == name.to_lowercase());
    ImportPlan {
        profiles: found
            .profiles
            .iter()
            .map(|p| if is_known(&p.name) { tick(&p.name, "already here".into(), false) } else { tick(&p.name, String::new(), true) })
            .collect(),
        pictures: found.images.iter().map(|i| tick(&i.name, megabytes(i.bytes), true)).collect(),
        found,
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{} MB", units::number((bytes as f64 / 1_048_576.0).max(0.1), 1))
}

/// How many were added and how many weren't. Takes a while, so not for the window's thread.
fn add_pictures(parts: &AppParts, pictures: &[IcueImage]) -> (usize, usize) {
    let add = |picture: &IcueImage| {
        let file = std::fs::read(&picture.path).ok()?;
        parts.service.call(Request::AddMedia { name: picture.name.clone() }, Some(file)).ok()
    };
    let added = pictures.iter().filter(|p| add(p).is_some()).count();
    (added, pictures.len() - added)
}

fn report(service: &str, link: Link, notifications: Notifications) -> String {
    let (service, system) = (service.trim_end(), desktop::system());
    let app = format!("App {VERSION}, link {link:?}\n{system}\nNotifications {}", notifications.brief());
    format!("{service}\n\n{app}\n{}", troubles::report()).trim_end().to_string()
}
