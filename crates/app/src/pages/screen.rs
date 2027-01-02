// SPDX-License-Identifier: GPL-3.0-or-later
//! What the round screen on the pump shows. With several of them, all together or each for itself.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use nocue_core::{
    color::Rgb,
    config::{ScreenConfig, ScreenFace},
    device::LedZone,
    ipc::{MAX_MEDIA_BYTES, MediaItem, Request, Response, ServiceClient},
    limit::Stop,
    screen::{Framing, MediaLoader},
    sensor::{SensorInfo, SensorKind},
    state::CoolingStatus,
};
use nocue_window::Image;
use nocue_window::{Choice, MainWindow, Page, Picture, ScreenData, Swatch};

use crate::{
    app::{Core, Cx},
    desktop::WindowId,
    logic::{
        colors::Hsv,
        hardware, names,
        session::{Pace, Session},
    },
    pages::{
        colors::{show_picker, swatch},
        scenery,
        sensors::{self, Reader},
    },
    preview::{portrait, thumbnail, to_image},
    rows::{Rows, choice, index},
    shell::Question,
    stage::{Kind, Part, Place, Stage},
};

/// Stands for what all screens share.
const ALL: &str = "*all";

const EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "webp", "gif"];
/// How wide a picture in the library is shown, in logical pixels.
const THUMBNAIL: f32 = 78.0;
/// How large the samples of the faces are, in logical pixels.
const FACE: f32 = 64.0;
const FRAME: Duration = Duration::from_millis(33);
const COLORS: [&str; 3] = ["Highlight", "Text", "Background"];

const FACES: [(ScreenFace, &str, &str); 6] = [
    (ScreenFace::Gauge, "gauge", "One reading"),
    (ScreenFace::Dual, "dual", "Two readings"),
    (ScreenFace::Clock, "clock", "Clock"),
    (ScreenFace::Image, "picture", "Picture"),
    (ScreenFace::Design, "design", "Own design"),
    (ScreenFace::Slides, "slides", "Slide show"),
];

/// Whether there is anything to choose. Nobody can make a design or a slide show here yet, but the settings may hold one.
fn is_there(face: ScreenFace, config: &ScreenConfig) -> bool {
    match face {
        ScreenFace::Design => config.face == face || !config.design.elements.is_empty(),
        ScreenFace::Slides => config.face == face || !config.slides.is_empty(),
        _ => true,
    }
}

/// A picture in the library.
struct Tile {
    item: MediaItem,
    /// `None` until it has been drawn, or for good when that didn't work. The name is there either way.
    image: Option<Image>,
    is_tried: bool,
}

/// What a face would look like, and what it was drawn for.
struct Sample {
    of: ScreenConfig,
    size: u32,
    has_readings: bool,
    image: Image,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Library {
    #[default]
    Unknown,
    Asked,
    Known,
}

/// "Picture" was clicked before it was known whether there are any.
struct Wish {
    /// Whose window the dialog would belong to.
    owner: Option<WindowId>,
    target: Destination,
}

/// The destination is fixed before opening a picker or starting a background upload.
#[derive(PartialEq, Eq)]
struct Destination {
    scene: Option<String>,
    device: Option<String>,
}

#[derive(Default)]
pub struct ScreenPage {
    /// The screen that is being changed. `None` for all together.
    target: Option<String>,
    targets: Rows<Choice>,
    library: Library,
    tiles: Vec<Tile>,
    wish: Option<Wish>,
    is_adding: bool,
    pub is_drop_target: bool,
    /// Which of the three colours is being edited.
    color: Option<usize>,
    picked: Hsv,
    /// Of the pump, in logical pixels.
    size: f32,
    /// The pump with its screen, and what it was made for: its size, the scale and the lights around it.
    pump: Stage,
    pump_of: (f32, f32, usize),
    faces: Rows<Choice>,
    samples: Vec<Option<Sample>>,
    face_pictures: Rows<Image>,
    first: Rows<Choice>,
    second: Rows<Choice>,
    clocks: Rows<Choice>,
    rotations: Rows<Choice>,
    colors: Rows<Swatch>,
    pictures: Rows<Picture>,
}

/// Every screen there is, and those that have settings although they are switched off or gone.
fn screens(session: &Session) -> Vec<String> {
    let mut all: Vec<String> = session.hardware().into_iter().flat_map(hardware::screens).map(|d| d.id.clone()).collect();
    for own in session.own_screens() {
        if !all.contains(own) {
            all.push(own.clone());
        }
    }
    all
}

impl ScreenPage {
    /// Whose settings are on show. With a single screen there is nothing to choose, so it is whatever that one really follows.
    fn target(&self, session: &Session) -> Option<String> {
        let screens = screens(session);
        match screens.as_slice() {
            [only] => session.own_screens().find(|own| *own == only).cloned(),
            all => self.target.clone().filter(|id| all.contains(id)),
        }
    }

    fn change(&self, cx: &mut Cx<'_>, pace: Pace, change: impl FnOnce(&mut ScreenConfig)) {
        let (now, target) = (cx.now(), self.target(&cx.core.session));
        cx.core.session.change_screen(target.as_deref(), pace, now, change);
    }

    fn destination(&self, session: &Session) -> Destination {
        Destination { scene: session.screen_scene().map(|scene| scene.id.clone()), device: self.target(session) }
    }

    /// Whether pictures are on their way into the library.
    pub fn is_adding(&self) -> bool {
        self.is_adding
    }

    // What the user does

    pub fn choose_target(&mut self, id: String) {
        self.target = Some(id.to_string()).filter(|id| id != ALL);
        self.color = None;
    }

    /// Chooses a screen from outside this page.
    pub fn choose_screen(&mut self, device: &str) {
        self.choose_target(device.into());
    }

    pub fn follow_others(&mut self, cx: &mut Cx<'_>) {
        let now = cx.now();
        if let Some(target) = self.target(&cx.core.session) {
            cx.core.session.forget_screen(&target, now);
        }
    }

    pub fn set_on(&mut self, cx: &mut Cx<'_>, on: bool) {
        self.change(cx, Pace::Click, |c| c.enabled = on);
    }

    pub fn set_brightness(&mut self, cx: &mut Cx<'_>, percent: i32) {
        self.change(cx, Pace::Drag, |c| c.brightness = u8::try_from(percent.clamp(0, 100)).unwrap_or(100));
    }

    pub fn choose_face(&mut self, cx: &mut Cx<'_>, id: &str, owner: Option<WindowId>) {
        let Some((face, ..)) = FACES.iter().find(|f| f.1 == id) else { return };
        self.wish = None;
        if *face == ScreenFace::Image && self.library != Library::Known {
            self.wish = Some(Wish { owner, target: self.destination(&cx.core.session) });
            return;
        }
        if *face == ScreenFace::Image && self.tiles.is_empty() {
            // Without a picture the pump would have nothing to show, so nothing changes until one has been added.
            if !self.is_adding {
                self.choose_files(cx, owner);
            }
            return;
        }
        // Choosing "Picture" shows one straight away.
        let first = self.tiles.first().map(|t| t.item.id.clone());
        let is_known = |id: &Option<String>| self.tiles.iter().any(|t| Some(&t.item.id) == id.as_ref());
        self.change(cx, Pace::Click, |c| {
            c.face = *face;
            if *face == ScreenFace::Image && !is_known(&c.media_id) {
                c.media_id = first;
            }
        });
    }

    pub fn choose_first(&mut self, cx: &mut Cx<'_>, id: String) {
        self.change(cx, Pace::Click, |c| c.primary_sensor_id = id);
    }

    pub fn choose_second(&mut self, cx: &mut Cx<'_>, id: String) {
        self.change(cx, Pace::Click, |c| c.secondary_sensor_id = id);
    }

    pub fn choose_clock(&mut self, cx: &mut Cx<'_>, id: &str) {
        self.change(cx, Pace::Click, |c| c.clock_24_hour = id == "24");
    }

    pub fn choose_rotation(&mut self, cx: &mut Cx<'_>, id: &str) {
        self.change(cx, Pace::Click, |c| c.rotation = id.parse().unwrap_or(0));
    }

    pub fn choose_picture(&mut self, cx: &mut Cx<'_>, id: String) {
        self.change(cx, Pace::Click, |c| {
            c.face = ScreenFace::Image;
            let id = Some(id);
            if c.media_id != id {
                // How the one before lay on the screen says nothing about this one.
                c.framing = Framing::default();
            }
            c.media_id = id;
        });
    }

    pub fn set_reading(&mut self, cx: &mut Cx<'_>, on: bool) {
        self.change(cx, Pace::Click, |c| c.show_reading = on);
    }

    pub fn choose_color(&mut self, place: Option<usize>) {
        self.color = if self.color == place { None } else { place };
    }

    pub fn pick(&mut self, cx: &mut Cx<'_>, pick: impl FnOnce(Hsv) -> Hsv) {
        let Some(place) = self.color else { return };
        self.picked = pick(self.picked);
        let color = self.picked.into();
        self.change(cx, Pace::Drag, |c| match place {
            0 => c.accent = color,
            1 => c.text = color,
            _ => c.background = color,
        });
    }

    /// Opens Windows' own dialog. The window stays alive behind it.
    pub fn choose_files(&mut self, cx: &mut Cx<'_>, owner: Option<WindowId>) {
        let desk = cx.core.desk.clone();
        let target = self.destination(&cx.core.session);
        cx.core.mail.run(
            move || desk.choose_pictures(owner),
            move |app, files| match files {
                Ok(files) => app.screen(|page, cx| page.add_for(cx, files, target)),
                Err(problem) => app.complain(problem),
            },
        );
    }

    pub fn add_files(&mut self, cx: &mut Cx<'_>, files: Vec<PathBuf>) {
        self.add_for(cx, files, self.destination(&cx.core.session));
    }

    fn add_for(&mut self, cx: &mut Cx<'_>, files: Vec<PathBuf>, target: Destination) {
        self.is_drop_target = false;
        if files.is_empty() || self.is_adding || !cx.core.session.can_change() {
            return;
        }
        self.is_adding = true;
        let (service, loader) = (cx.core.parts.service.clone(), cx.core.parts.media.clone());
        cx.core.mail.run(
            move || Ok(add(&*service, &*loader, &files)),
            move |app, added| {
                let added = added.unwrap_or_else(|problem| Added { last: None, problems: vec![problem] });
                app.screen(|page, cx| page.files_added(cx, target, added));
            },
        );
    }

    fn files_added(&mut self, cx: &mut Cx<'_>, target: Destination, Added { last, problems }: Added) {
        self.is_adding = false;
        self.forget_library();
        if let Some(added) = last {
            // Somebody who adds a picture wants to see it.
            let now = cx.now();
            cx.core.session.change_screen_for(target.scene.as_deref(), target.device.as_deref(), Pace::Click, now, |c| {
                c.face = ScreenFace::Image;
                c.media_id = Some(added);
                c.framing = Framing::default();
            });
        }
        match problems.as_slice() {
            [] => {}
            [problem] => cx.shell.complain(problem),
            [first, ..] => cx.shell.complain(format!("{} files weren't added. {first}", problems.len())),
        }
    }

    pub fn delete(&mut self, cx: &mut Cx<'_>) {
        let shown = cx.core.session.screen_of(self.target(&cx.core.session).as_deref()).and_then(|c| c.media_id.clone());
        let Some(tile) = self.tiles.iter().find(|t| Some(&t.item.id) == shown.as_ref()) else { return };
        let (id, next) = (tile.item.id.clone(), self.tiles.iter().map(|t| &t.item.id).find(|id| Some(*id) != shown.as_ref()).cloned());
        let text = "It's removed from noCUE. The file you added it from stays where it is.";
        cx.shell.ask(Question::new(format!("Delete {}?", short_name(&tile.item.name)), text, "Delete", move |app| {
            app.call(Request::DeleteMedia { id: id.clone() }, move |app, answer| match answer {
                Err(reason) => app.complain(format!("The picture couldn't be deleted. {reason}")),
                Ok(Response::Done) => {
                    let now = app.core.now();
                    app.core.session.replace_picture(&id, next, now);
                    app.screen(|page, _| page.forget_library());
                }
                Ok(_) => app.complain("The service didn't confirm that the picture was deleted."),
            });
        }));
    }

    // The library

    /// It is read again as soon as somebody looks at it.
    pub fn forget_library(&mut self) {
        self.library = Library::Unknown;
        self.wish = None;
    }

    /// Reads the library when it is needed and not known yet.
    pub fn keep_library(&mut self, cx: &mut Cx<'_>) {
        if cx.shell.page != Page::Screen || self.library != Library::Unknown || !cx.core.session.can_change() {
            return;
        }
        self.library = Library::Asked;
        let service = cx.core.parts.service.clone();
        cx.core.mail.run(
            move || service.call(Request::ListMedia, None),
            |app, answer| {
                app.screen(|page, cx| {
                    page.library = Library::Known;
                    match answer {
                        Ok((Response::Media(items), _)) => page.library_read(cx, items),
                        Ok(_) => {}
                        Err(reason) => cx.shell.complain(format!("The picture library couldn't be read. {reason}")),
                    }
                });
            },
        );
    }

    fn library_read(&mut self, cx: &mut Cx<'_>, items: Vec<MediaItem>) {
        let mut before = std::mem::take(&mut self.tiles);
        self.tiles = items
            .into_iter()
            .map(|item| match before.iter().position(|t| t.item == item) {
                Some(i) => before.swap_remove(i),
                None => Tile { item, image: None, is_tried: false },
            })
            .collect();
        self.draw_next_thumbnail(cx);
        if let Some(wish) = self.wish.take()
            && cx.shell.page == Page::Screen
            && self.destination(&cx.core.session) == wish.target
        {
            self.choose_face(cx, "picture", wish.owner);
        }
    }

    /// One at a time and in the background: large GIFs take a moment to open.
    fn draw_next_thumbnail(&mut self, cx: &mut Cx<'_>) {
        let Some(tile) = self.tiles.iter_mut().find(|t| !t.is_tried) else { return };
        tile.is_tried = true;
        let id = tile.item.id.clone();
        let (service, loader, new_renderer) =
            (cx.core.parts.service.clone(), cx.core.parts.media.clone(), cx.core.parts.new_screen_renderer);
        // Sharp on a screen at 200%, and small enough on any other.
        let size = (THUMBNAIL * 2.0) as u32;
        cx.core.mail.run(
            {
                let id = id.clone();
                move || {
                    let (_, file) = service.call(Request::GetMedia { id }, None)?;
                    thumbnail(&*loader, new_renderer, &file.unwrap_or_default(), size)
                }
            },
            move |app, pixels| {
                app.screen(|page, cx| {
                    if let (Ok(pixels), Some(tile)) = (pixels, page.tiles.iter_mut().find(|t| t.item.id == id)) {
                        tile.image = Some(to_image(&pixels, size));
                    }
                    page.draw_next_thumbnail(cx);
                });
            },
        );
    }

    // What to show

    pub fn show(&mut self, cx: &mut Cx<'_>, window: &MainWindow) {
        let data = window.global::<ScreenData>();
        let session = &cx.core.session;
        let usual = ScreenConfig::default();
        let target = self.target(session);
        let config = session.screen_of(target.as_deref()).unwrap_or(&usual);
        let state = session.state();
        self.show_targets(session, &data, target.as_deref());

        // While it's switched off the service doesn't report a screen, so then the switch itself is the answer.
        let is_meant = |id: &str| target.as_deref().is_none_or(|target| target == id);
        let is_connected = |s| hardware::screens(s).any(|d| d.connected && is_meant(&d.id));
        data.set_has_screen(!config.enabled || state.is_none_or(is_connected));
        data.set_no_screen(match &target {
            _ if state.is_some_and(|s| s.cooling == CoolingStatus::Blocked) => {
                "Another program is controlling the screen. The home page shows what to do.".into()
            }
            Some(id) if data.get_is_many() => {
                format!("{} isn't connected. Its settings wait for it here.", session.names().device(id))
            }
            #[cfg(target_os = "linux")]
            _ => "No pump screen found. noCUE can't control one on Linux yet.".into(),
            #[cfg(windows)]
            _ => "No pump screen found. If your cooler has one, check its USB cable.".into(),
        });
        data.set_is_on(config.enabled);
        data.set_brightness(config.brightness.into());
        data.set_can_undo(session.can_undo_screen());

        let face = FACES.iter().find(|f| f.0 == config.face).map_or("", |f| f.1);
        let faces = FACES.iter().filter(|f| is_there(f.0, config));
        data.set_faces(self.faces.choices(faces.map(|(_, id, name)| choice(*id, *name, "")), face));
        let is_picture = config.face == ScreenFace::Image;
        let has_second = config.face == ScreenFace::Dual;
        data.set_has_first(matches!(config.face, ScreenFace::Gauge | ScreenFace::Dual) || (is_picture && config.show_reading));
        data.set_has_second(has_second);
        data.set_first_label(if has_second { "Top" } else { "Reading" }.into());
        // A dial that says yes or no would be a strange thing.
        let is_number = |s: &SensorInfo| s.kind != SensorKind::Switch;
        let first = sensors::list(session, is_number, &config.primary_sensor_id, Reader::Other);
        let second = sensors::list(session, is_number, &config.secondary_sensor_id, Reader::Other);
        let spoken =
            |list: &[Choice], id: &str| list.iter().find(|c| c.id == id).map_or(String::new(), |c| format!("{}, {}", c.name, c.detail));
        let (top, bottom) = (spoken(&first, &config.primary_sensor_id), spoken(&second, &config.secondary_sensor_id));
        data.set_first(self.first.choices(first, &config.primary_sensor_id));
        data.set_second(self.second.choices(second, &config.secondary_sensor_id));
        data.set_is_clock(config.face == ScreenFace::Clock);
        let clocks = [choice("24", "24-hour", ""), choice("12", "12-hour", "")];
        data.set_clocks(self.clocks.choices(clocks, if config.clock_24_hour { "24" } else { "12" }));

        let shown = self.tiles.iter().position(|t| Some(&t.item.id) == config.media_id.as_ref());
        data.set_is_picture(is_picture);
        data.set_pictures(self.pictures.show(self.tiles.iter().map(|tile| Picture {
            id: tile.item.id.as_str().into(),
            name: short_name(&tile.item.name).into(),
            has_thumbnail: tile.image.is_some(),
            thumbnail: tile.image.clone().unwrap_or_default(),
            is_animated: tile.item.frame_count > 1,
        })));
        data.set_picture(index(shown));
        let nothing_chosen = match self.tiles.is_empty() {
            _ if !is_picture || config.media_id.is_some() => "",
            // Nobody knows yet.
            true if self.library != Library::Known => "",
            true => "No picture is chosen yet, so the pump screen has nothing to show. Add one, or drop a file anywhere on this page.",
            false => "No picture is chosen yet, so the pump screen has nothing to show. Click one above.",
        };
        data.set_nothing_chosen(nothing_chosen.into());
        data.set_picture_problem(cx.preview.problem().into());
        data.set_is_loading(cx.preview.is_loading());
        data.set_add_label(if self.is_adding { "Adding…" } else { "Add pictures" }.into());
        data.set_can_add(!self.is_adding);
        data.set_can_delete(shown.is_some());
        data.set_has_reading(config.show_reading);
        data.set_is_drop_target(self.is_drop_target);

        let colors = [config.accent, config.text, config.background];
        data.set_colors(self.colors.show(COLORS.iter().zip(colors).map(|(name, color)| swatch(color, name, &format!("{name} colour")))));
        data.set_color(index(self.color));
        if let Some(color) = self.color.and_then(|i| colors.get(i)) {
            self.picked = self.picked.moved_to(*color);
            show_picker(window, self.picked);
        }
        let turned = [("0", "Upright"), ("90", "90°"), ("180", "180°"), ("270", "270°")];
        let turned = turned.map(|(id, name)| choice(id, name, if id == "0" { "" } else { "Turned clockwise" }));
        data.set_rotations(self.rotations.choices(turned, &config.rotation.to_string()));

        // For screen readers
        data.set_preview_text(match (config.enabled, config.face) {
            (false, _) => "The screen is off".into(),
            (_, ScreenFace::Gauge) => format!("The screen shows {top}"),
            (_, ScreenFace::Dual) => format!("The screen shows {top} and {bottom}"),
            (_, ScreenFace::Clock) => "The screen shows a clock".into(),
            (_, ScreenFace::Image) => match shown.and_then(|i| self.tiles.get(i)) {
                Some(tile) => format!("The screen shows the picture {}", short_name(&tile.item.name)),
                None if config.media_id.is_none() => "The screen says that there is no picture yet".into(),
                None => "The screen shows its plain background".into(),
            },
            (_, ScreenFace::Design) if config.design.name.is_empty() => "The screen shows a design of its own".into(),
            (_, ScreenFace::Design) => format!("The screen shows the design {}", config.design.name),
            (_, ScreenFace::Slides) => format!("The screen shows {}, one after the other", names::count(config.slides.len(), "face")),
        });
    }

    fn show_targets(&self, session: &Session, data: &ScreenData, target: Option<&str>) {
        let (screens, names) = (screens(session), session.names());
        data.set_is_many(screens.len() > 1);
        let has_own = |id: &str| session.own_screens().any(|own| own == id);
        let own: Vec<String> = screens.iter().filter(|id| has_own(id)).map(|id| names.device(id)).collect();
        let all = if own.is_empty() { "All screens" } else { "All others" };
        let single =
            screens.iter().map(|id| choice(id.as_str(), names.device(id), if has_own(id) { "has settings of its own" } else { "" }));
        data.set_targets(self.targets.choices(std::iter::once(choice(ALL, all, "")).chain(single), target.unwrap_or(ALL)));
        let is_own = target.is_some_and(has_own);
        data.set_can_follow(is_own);
        data.set_note(match target.map(|id| names.device(id)) {
            None if own.is_empty() => "They all show this.".into(),
            None if own.len() == screens.len() => "Every screen has settings of its own, so nothing shows this now.".into(),
            None => format!("With settings of their own: {}.", names::list(&own)),
            Some(name) if is_own => format!("{name} has settings of its own."),
            Some(name) => format!("{name} shows the same as the others. Change something, and only this one changes."),
        });
    }

    pub fn resize(&mut self, size: f32) {
        self.size = size;
    }

    /// The ring of light around this screen, standing still. Dark where nobody knows of one.
    fn ring(&self, core: &Core, target: Option<&str>) -> Vec<Rgb> {
        let Some(hardware) = core.session.hardware() else { return Vec::new() };
        let screen = hardware::screens(hardware).find(|d| target.is_none_or(|id| id == d.id));
        // The lights may be on the screen itself, on what it hangs on, or on the only cooler there is.
        let ids = [screen.map(|d| d.id.as_str()), screen.and_then(|d| d.parent.as_deref()), hardware::only_controller(hardware)];
        let mut devices = ids.into_iter().flatten().filter_map(|id| hardware.devices.iter().find(|d| d.id == id));
        let ring = devices.find_map(|device| {
            let is_pump = |zone: &&LedZone| {
                Kind::of(zone, hardware::channel_with_light(hardware, &device.id, &zone.id).map(|c| c.kind)) == Kind::Pump
            };
            Some((device, device.zones.iter().find(is_pump)?))
        });
        let Some((device, zone)) = ring else { return Vec::new() };
        scenery::still_light(core, device).get(zone.offset..zone.offset + zone.count).unwrap_or_default().to_vec()
    }

    pub fn draw(&mut self, cx: &mut Cx<'_>, window: &MainWindow) -> Option<Duration> {
        let faces = self.draw_faces(cx.core, window);
        [self.draw_pump(cx, window), faces].into_iter().flatten().min()
    }

    /// The samples of the faces. At most one at a time, so that choosing a colour stays smooth.
    fn draw_faces(&mut self, core: &Core, window: &MainWindow) -> Option<Duration> {
        let config = core.session.screen_of(self.target(&core.session).as_deref())?;
        let size = (FACE * window.scale_factor()).round() as u32;
        let faces: Vec<ScreenFace> = FACES.iter().map(|f| f.0).filter(|face| is_there(*face, config)).collect();
        self.samples.resize_with(faces.len(), || None);
        // What has no influence on the picture must not make it be drawn again.
        let of = |face| ScreenConfig { face, enabled: true, brightness: 100, rotation: 0, ..config.clone() };
        // The first readings may come after the page has been opened. Later ones don't matter here.
        let has_readings = !core.session.readings().values.is_empty();
        let is_old = |(face, sample): (&ScreenFace, &Option<Sample>)| {
            let is_same = |s: &Sample| s.size == size && s.of == of(*face) && (s.has_readings || !has_readings);
            *face != ScreenFace::Image && !sample.as_ref().is_some_and(is_same)
        };
        let mut old = faces.iter().zip(&self.samples).map(is_old).enumerate().filter_map(|(i, is_old)| is_old.then_some(i));
        let (next, is_more) = (old.next(), old.next().is_some());
        if let Some(i) = next {
            let of = of(faces[i]);
            let image = portrait(core, &of, size);
            self.samples[i] = Some(Sample { of, size, has_readings, image });
        }
        let chosen = self.tiles.iter().find(|t| Some(&t.item.id) == config.media_id.as_ref()).or(self.tiles.first());
        let picture = chosen.and_then(|tile| tile.image.clone()).unwrap_or_default();
        let pictures = faces.iter().zip(&self.samples).map(|(face, sample)| match (face, sample) {
            (ScreenFace::Image, _) => picture.clone(),
            (_, Some(sample)) => sample.image.clone(),
            (_, None) => Image::default(),
        });
        window.global::<ScreenData>().set_face_pictures(self.face_pictures.show(pictures));
        is_more.then_some(FRAME)
    }

    fn draw_pump(&mut self, cx: &mut Cx<'_>, window: &MainWindow) -> Option<Duration> {
        let target = self.target(&cx.core.session);
        if self.size < 1.0 {
            return None;
        }
        let scale = window.scale_factor();
        let (kind, ring) = (Kind::Pump, self.ring(cx.core, target.as_deref()));
        if self.pump_of != (self.size, scale, ring.len()) {
            let place = Place { x: 0.0, y: 0.0, width: self.size, height: self.size };
            self.pump = Stage::new(&[Part { kind, place, leds: ring.len(), keys: &[] }], scale);
            self.pump_of = (self.size, scale, ring.len());
        }
        let is_on = cx.core.session.screen_of(target.as_deref())?.enabled;
        let next = self.pump.face_size(0).filter(|_| is_on).and_then(|size| cx.preview.draw(cx.core, target.as_deref(), size));
        let next = next.map(|(_, next)| next);
        let face = cx.preview.face().filter(|_| next.is_some());
        let faces: Vec<_> = face.map(|face| (0, face)).into_iter().collect();
        let picture = self.pump.draw(&[&ring], &faces).into_iter().next()?;
        // Only what is on the screen moves here.
        self.pump.let_go(1);
        window.global::<ScreenData>().set_preview(picture);
        next
    }
}

/// Without the extension: nobody needs to read ".png" under a picture.
fn short_name(name: &str) -> &str {
    Path::new(name).file_stem().and_then(|n| n.to_str()).unwrap_or(name)
}

pub struct Added {
    /// The id of the newest one.
    pub last: Option<String>,
    pub problems: Vec<String>,
}

/// Checks and adds files one after the other. Takes as long as it takes, so not for the window's thread.
pub fn add(service: &dyn ServiceClient, loader: &dyn MediaLoader, files: &[PathBuf]) -> Added {
    let mut added = Added { last: None, problems: Vec::new() };
    for path in files {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let answer = read(loader, path).and_then(|file| service.call(Request::AddMedia { name: name.clone() }, Some(file)));
        match answer {
            Ok((Response::Added(item), _)) => added.last = Some(item.id),
            Ok(_) => added.problems.push(format!("{name}: The noCUE service gave an answer that makes no sense.")),
            Err(reason) => added.problems.push(format!("{name}: {reason}")),
        }
    }
    added
}

/// Reads and checks a file here, so that a wrong one gets a clear answer without being sent anywhere.
fn read(loader: &dyn MediaLoader, path: &Path) -> Result<Vec<u8>, String> {
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
    if !EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(extension)) {
        return Err("Use a PNG, JPEG, WebP or GIF file.".into());
    }
    let cant_open = |_| "It couldn't be opened.".to_string();
    if std::fs::metadata(path).map_err(cant_open)?.len() > MAX_MEDIA_BYTES as u64 {
        return Err("It's larger than 32 MB. Use a smaller copy.".into());
    }
    let file = std::fs::read(path).map_err(cant_open)?;
    loader.inspect(&file, &Stop::new())?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        demo::{data, service::Case},
        logic::session::Whose,
        tests::scene,
    };

    #[test]
    fn finishing_an_upload_targets_the_original_scene_and_screen() {
        let demo = scene(Case::Normal);
        demo.service.set_config(|c| {
            c.scenes = data::scenes();
            c.scenes[0].screens.insert("hub".into(), ScreenConfig::default());
            c.scenes[0].screens.insert("block".into(), ScreenConfig::default());
        });
        demo.catch_up();
        let before = demo.service.config();
        demo.act(|app| {
            app.go_to(Page::Screen);
            app.core.session.set_whose(Whose::Scene("night".into()));
            app.screen(|page, cx| {
                page.choose_screen("hub");
                let target = page.destination(&cx.core.session);
                page.choose_screen("block");
                cx.core.session.set_whose(Whose::Now);
                let added = Added { last: Some(format!("{:032x}", 1)), problems: vec![] };
                page.files_added(cx, target, added);
            });
        });
        let after = demo.service.config();
        assert_eq!(after.screen, before.screen);
        assert_eq!(after.scenes[0].screens["hub"].face, ScreenFace::Image);
        assert_eq!(after.scenes[0].screens["block"], before.scenes[0].screens["block"]);
    }

    #[test]
    fn a_missing_upload_target_does_not_change_the_usual_screen() {
        let demo = scene(Case::Normal);
        let before = demo.service.config();
        demo.act(|app| {
            app.screen(|page, cx| {
                let target = Destination { scene: Some("gone".into()), device: None };
                page.files_added(cx, target, Added { last: Some(format!("{:032x}", 1)), problems: vec![] });
            })
        });
        assert_eq!(demo.service.config(), before);
    }
}
