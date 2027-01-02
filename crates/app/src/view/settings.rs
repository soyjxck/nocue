// SPDX-License-Identifier: GPL-3.0-or-later
//! Only changes to service settings need a writable connection. Local tools,
//! transfers, updates and thermal actions each report their own availability.

use super::kit::*;
use crate::*;

pub(super) fn page(w: &MainWindow) -> Node {
    let d = w.global::<SettingsData>();
    col(vec![
        super::title(w, "Settings"),
        #[cfg(target_os = "linux")]
        card("Linux", vec![note("Hardware monitoring is read-only. Cooling, lighting and screen changes are available in the simulator.")]),
        appearance(&d, w.global::<System>().get_contrast()),
        general(&d, w.global::<ShellData>().get_can_change()),
        #[cfg(windows)]
        thermal(&d),
        #[cfg(windows)]
        updates(&d),
        #[cfg(windows)]
        connections(&d),
        #[cfg(windows)]
        companions(&d),
        history(&d),
        backups(&d),
        #[cfg(windows)]
        card(
            "Coming from iCUE",
            vec![row(vec![
                button(d.get_import_label(), d.get_can_import(), action(&d, SettingsData::invoke_import)),
                note("Review your curves and pictures before anything is copied. Nothing changes in iCUE."),
            ])],
        ),
        help(&d),
    ])
}

fn action(d: &SettingsData, call: fn(&SettingsData)) -> impl Fn() + use<> {
    let d = d.clone();
    move || call(&d)
}

fn edit<T: 'static>(d: &SettingsData, call: fn(&SettingsData, T)) -> impl Fn(T) + use<T> {
    let d = d.clone();
    move |value| call(&d, value)
}

fn tabs(d: &SettingsData, items: Choices, enabled: bool, select: fn(&SettingsData, String)) -> Node {
    row(items
        .items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let choose = d.clone();
            tab(item.name, items.current == i as i32, enabled, move || select(&choose, item.id.clone()))
        })
        .collect())
}

fn appearance(d: &SettingsData, contrast: bool) -> Node {
    let mut settings = vec![
        setting("Theme", "Choose how panels and controls look.", tabs(d, d.get_themes(), true, SettingsData::invoke_choose_theme), true),
        setting(
            "Colour mode",
            "System follows your desktop.",
            tabs(d, d.get_color_modes(), true, SettingsData::invoke_choose_color_mode),
            false,
        ),
    ];
    if contrast {
        settings.push(note("Your desktop contrast theme takes priority. Turn it off to see your choices."));
    }
    card("Appearance", settings)
}

fn general(d: &SettingsData, can_change: bool) -> Node {
    let choices = tabs(d, d.get_units(), can_change, SettingsData::invoke_choose_unit);
    let mut items = vec![
        setting("Temperatures", "Used in this app and on the pump screen.", choices, true),
        #[cfg(windows)]
        setting(
            "Start with Windows",
            "Show the icon by the clock when you sign in so noCUE can warn you. Cooling runs either way.",
            mini_switch("Start with Windows", d.get_starts_with_windows(), true, edit(d, SettingsData::invoke_set_starts_with_windows)),
            false,
        ),
        #[cfg(windows)]
        setting(
            "Warnings",
            "Windows shows a notification if the cooler has a problem while this window is in the background.",
            button("Show a test", d.get_can_test(), action(d, SettingsData::invoke_test_warning)),
            false,
        ),
    ];
    let result = d.get_test_result();
    if !result.is_empty() {
        items.push(label(result));
    }
    card("General", items)
}

#[cfg(windows)]
fn thermal(d: &SettingsData) -> Node {
    let editable = d.get_thermal_edit();
    let actions = if d.get_thermal_armed() {
        row(vec![button("Disarm", true, action(d, SettingsData::invoke_disarm_thermal))])
    } else {
        let ready = d.get_thermal_ready();
        row(vec![
            button("Choose app…", ready, action(d, |d| d.invoke_arm_thermal(false))),
            button("Arm shutdown…", ready, action(d, |d| d.invoke_arm_thermal(true))),
        ])
    };
    card(
        "High temperature actions",
        vec![
            row(vec![
                choices("Temperature to watch", d.get_thermal_sources(), editable, edit(d, SettingsData::invoke_choose_thermal_source)),
                number("Temperature limit", d.get_thermal_limit(), editable, edit(d, SettingsData::invoke_set_thermal_limit)),
            ]),
            label(d.get_thermal_reading()),
            note(
                "After 10 seconds at or above the limit, noCUE shows a 30-second countdown. You can cancel it. The warning must be in front when time runs out or the action is cancelled.",
            ),
            heading("One action until you quit"),
            label(d.get_thermal_status()),
            actions,
        ],
    )
}

#[cfg(windows)]
fn updates(d: &SettingsData) -> Node {
    let enabled = d.get_can_update();
    let mut items = vec![
        row(vec![
            label(format!("noCUE {}", d.get_version())),
            button("Check for updates", enabled, action(d, SettingsData::invoke_check_updates)),
        ]),
        label(d.get_update_text()),
    ];
    let block = d.get_install_block();
    if d.get_has_update() {
        items.push(row(vec![
            label("Update the app and service"),
            primary(d.get_update_action(), enabled && block.is_empty(), action(d, SettingsData::invoke_install_update)),
        ]));
        if block.is_empty() {
            items.push(note("Setup will ask for administrator approval. Your settings and pictures stay in place."));
        }
    }
    // A newer app can lose contact with an older service even on the latest release.
    if !block.is_empty() && (d.get_has_update() || enabled) {
        items.push(label(block));
    }
    items.extend([
        row(vec![
            choices("Automatic updates", d.get_update_modes(), enabled, edit(d, SettingsData::invoke_choose_update_mode)),
            note("Notify checks GitHub daily. Automatic also downloads the installer and opens it when you choose Quit."),
        ]),
        row(vec![
            toggle("Include previews", d.get_update_previews(), enabled, edit(d, SettingsData::invoke_set_update_previews)),
            note("Receive prereleases as well as stable versions."),
        ]),
    ]);
    card("Updates", items)
}

#[cfg(windows)]
fn connections(d: &SettingsData) -> Node {
    let enabled = d.get_can_connect();
    card(
        "Local connections",
        vec![
            row(vec![
                toggle("Dashboard and API", d.get_web_enabled(), enabled, edit(d, SettingsData::invoke_set_web_enabled)),
                note(
                    "Open http://127.0.0.1:6744 for the dashboard and lighting studio. Until you quit, local apps can read sensors and change profiles, scenes and lights.",
                ),
            ]),
            row(vec![
                toggle("OpenRGB", d.get_rgb_enabled(), enabled, edit(d, SettingsData::invoke_set_rgb_enabled)),
                note("Let a local app drive your lights at 127.0.0.1:6743 until you quit. Saved effects return when it disconnects."),
            ]),
            row(vec![
                label("Integration guides and tools"),
                button("Open guide", enabled, action(d, SettingsData::invoke_open_integrations)),
            ]),
            note("Set up MCP, the command line, Stream Deck and Home Assistant. Find all companion tools."),
        ],
    )
}

#[cfg(windows)]
fn companions(d: &SettingsData) -> Node {
    let enabled = d.get_can_connect();
    card(
        "Audio and onboard profiles",
        vec![
            row(vec![label("Headset EQ"), button("Edit EQ", enabled, action(d, SettingsData::invoke_open_presets))]),
            note("Compare presets with a local track and save your own ten-band EQ."),
            row(vec![label("Windows playback"), button("Open noCUE Audio", enabled, action(d, SettingsData::invoke_open_audio))]),
            note("Use Equalizer APO or a supported driver's EQ on one output, or play a filtered copy on another."),
            row(vec![label("Keyboard and mouse memory"), button("Edit profiles", enabled, action(d, SettingsData::invoke_open_onboard))]),
            note("Edit a slot backup or sample. The separate Python tool reads and saves device memory."),
        ],
    )
}

fn history(d: &SettingsData) -> Node {
    let mut items = vec![row(vec![
        toggle("Record to CSV", d.get_recording(), d.get_can_record(), edit(d, SettingsData::invoke_set_recording)),
        note("Save up to 200 readings every five seconds in Documents → noCUE. Recording resumes when noCUE starts."),
    ])];
    let status = d.get_record_status();
    if !status.is_empty() {
        items.push(label(status));
    }
    card("Sensor history", items)
}

fn backups(d: &SettingsData) -> Node {
    let enabled = d.get_can_backup();
    let mut items = vec![
        row(vec![
            label("Save settings, pictures and macros"),
            button("Save backup…", enabled, action(d, SettingsData::invoke_save_backup)),
        ]),
        note(d.get_backup_notice()),
        row(vec![label("Restore a noCUE backup"), button("Review backup…", enabled, action(d, SettingsData::invoke_restore_backup))]),
        note("Review a .nocue file, including one created by the migration tool. You choose whether to replace macros."),
    ];
    let status = d.get_backup_status();
    if !status.is_empty() {
        items.push(label(status));
    }
    card("Backups and migration", items)
}

fn help(d: &SettingsData) -> Node {
    card(
        "Help and about",
        vec![
            row(vec![label("Something not working?"), button("Copy diagnostics", true, action(d, SettingsData::invoke_copy_diagnostics))]),
            note("Copy a short summary for a bug report without serial numbers or names."),
            row(vec![label("Community hardware tests"), button("Copy readings", true, action(d, SettingsData::invoke_copy_observations))]),
            note("Copy device types, versions, light layouts and readings. Names and serial numbers stay out. Nothing is sent."),
            #[cfg(windows)]
            row(vec![
                label("Review a device"),
                button("Open reviewer", d.get_can_connect(), action(d, SettingsData::invoke_open_community)),
            ]),
            #[cfg(windows)]
            note("Paste the readings, choose one device and mark what worked. Save a report to share yourself."),
            row(vec![label("Quit the app"), button("Quit noCUE", true, action(d, SettingsData::invoke_quit))]),
            #[cfg(windows)]
            note("The noCUE service keeps cooling your PC, but you won't receive warnings if the cooler has a problem."),
            row(vec![
                label(format!("noCUE {}", d.get_version())),
                button("Read the licence", true, action(d, SettingsData::invoke_read_licence)),
            ]),
            note(
                "Free software under the GNU GPL, version 3 or later. Built on the protocol work of OpenLinkHub, OpenRGB and liquidctl. Not affiliated with Corsair.",
            ),
        ],
    )
}
