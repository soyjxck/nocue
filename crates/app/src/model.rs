// SPDX-License-Identifier: GPL-3.0-or-later
// Typed data and actions shared by the views and the app controllers.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mood {
    #[default]
    Busy,
    Good,
    Notice,
    Warning,
    Critical,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MessageCard {
    pub mood: Mood,
    pub word: String,
    pub title: String,
    pub text: String,
    pub fix: String,
    pub or: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    pub id: String,
    pub name: String,
    pub detail: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choices {
    pub items: ModelRc<Choice>,
    pub current: i32,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Number {
    pub value: i32,
    pub least: i32,
    pub most: i32,
    pub step: i32,
    pub unit: String,
    pub is_clock: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Swatch {
    pub color: Color,
    pub spoken: String,
    pub label: String,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Home,
    Cooling,
    Lighting,
    Screen,
    Scenes,
    Devices,
    Sensors,
    Settings,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TickRow {
    pub name: String,
    pub detail: String,
    pub ticked: bool,
}

section! {
ShellData, ShellDataState {
    page: Page = Default::default() => get_page, set_page;
    attention: bool = Default::default() => get_attention, set_attention;
    attention_mood: Mood = Mood::Notice => get_attention_mood, set_attention_mood;
    has_banner: bool = Default::default() => get_has_banner, set_has_banner;
    banner: MessageCard = Default::default() => get_banner, set_banner;
    notice: String = Default::default() => get_notice, set_notice;
    notice_is_problem: bool = Default::default() => get_notice_is_problem, set_notice_is_problem;
    can_change: bool = Default::default() => get_can_change, set_can_change;
    coolant: String = Default::default() => get_coolant, set_coolant;
    coolant_mood: Mood = Mood::Good => get_coolant_mood, set_coolant_mood;
    coolant_with_unit: String = Default::default() => get_coolant_with_unit, set_coolant_with_unit;
} actions {
    open(page: Page) => on_open, invoke_open;
    dismiss_notice() => on_dismiss_notice, invoke_dismiss_notice;
    undo() => on_undo, invoke_undo;
}
}

section! {
QuestionData, QuestionDataState {
    open: bool = Default::default() => get_open, set_open;
    asked: u32 = 0 => get_asked, set_asked;
    title: String = Default::default() => get_title, set_title;
    text: String = Default::default() => get_text, set_text;
    accept: String = Default::default() => get_accept, set_accept;
    cancel: String = Default::default() => get_cancel, set_cancel;
    can_accept: bool = Default::default() => get_can_accept, set_can_accept;
    has_entry: bool = Default::default() => get_has_entry, set_has_entry;
    entry_label: String = Default::default() => get_entry_label, set_entry_label;
    entry: String = Default::default() => get_entry, set_entry;
    entry_problem: String = Default::default() => get_entry_problem, set_entry_problem;
    profiles: ModelRc<TickRow> = Default::default() => get_profiles, set_profiles;
    pictures: ModelRc<TickRow> = Default::default() => get_pictures, set_pictures;
    notes: ModelRc<String> = Default::default() => get_notes, set_notes;
    can_restore_keys: bool = Default::default() => get_can_restore_keys, set_can_restore_keys;
    restore_keys: bool = Default::default() => get_restore_keys, set_restore_keys;
} actions {
    tick_restore_keys(on: bool) => on_tick_restore_keys, invoke_tick_restore_keys;
    entry_edited(text: String) => on_entry_edited, invoke_entry_edited;
    tick_profile(index: i32, on: bool) => on_tick_profile, invoke_tick_profile;
    tick_picture(index: i32, on: bool) => on_tick_picture, invoke_tick_picture;
    accepted() => on_accepted, invoke_accepted;
    refused() => on_refused, invoke_refused;
}
}

section! {
Numbers, NumbersState {
} actions {
    read(text: String, number: Number) -> i32 => on_read, invoke_read;
    clock(minutes: i32) -> String => on_clock, invoke_clock;
}
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeviceLook {
    #[default]
    Cooler,
    Lights,
    Screen,
    Power,
    Keyboard,
    Mouse,
    Headset,
    Other,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Temperature {
    pub name: String,
    pub value: String,
    pub unit: String,
    pub detail: String,
    pub mood: Mood,
    pub line: String,
    pub area: String,
    pub has_line: bool,
    pub dot: f32,
    pub limit: f32,
    pub limit_text: String,
    pub spare: String,
    pub spoken: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chip {
    pub id: String,
    pub look: DeviceLook,
    pub name: String,
    pub value: String,
    pub needs_attention: bool,
    pub spoken: String,
}

section! {
HomeData, HomeDataState {
    status: MessageCard = Default::default() => get_status, set_status;
    others: ModelRc<MessageCard> = Default::default() => get_others, set_others;
    temperatures: ModelRc<Temperature> = Default::default() => get_temperatures, set_temperatures;
    profiles: Choices = Default::default() => get_profiles, set_profiles;
    profile_of: String = Default::default() => get_profile_of, set_profile_of;
    chips: ModelRc<Chip> = Default::default() => get_chips, set_chips;
} actions {
    fix_status(other: bool) => on_fix_status, invoke_fix_status;
    fix_other(index: i32, other: bool) => on_fix_other, invoke_fix_other;
    choose_profile(id: String) => on_choose_profile, invoke_choose_profile;
    open_group(key: String) => on_open_group, invoke_open_group;
    open_device(id: String) => on_open_device, invoke_open_device;
}
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StagePart {
    pub key: String,
    pub name: String,
    pub spoken: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub is_round: bool,
    pub is_pump: bool,
    pub value: String,
    pub is_stuck: bool,
    pub has_own_effect: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StageGroup {
    pub key: String,
    pub name: String,
    pub detail: String,
    pub spoken: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub has_own_effect: bool,
    pub middle: f32,
    pub words_x: f32,
    pub words_width: f32,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StageBody {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StageHoses {
    pub path: String,
    pub thick: f32,
}

section! {
StageData, StageDataState {
    groups: ModelRc<StageGroup> = Default::default() => get_groups, set_groups;
    bodies: ModelRc<StageBody> = Default::default() => get_bodies, set_bodies;
    hoses: ModelRc<StageHoses> = Default::default() => get_hoses, set_hoses;
    parts: ModelRc<StagePart> = Default::default() => get_parts, set_parts;
    pictures: ModelRc<Image> = Default::default() => get_pictures, set_pictures;
} actions {
    resized(width: f32, height: f32) => on_resized, invoke_resized;
}
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpeedRow {
    pub id: String,
    pub name: String,
    pub speed: String,
    pub percent: String,
    pub is_head: bool,
    pub has_own: bool,
    pub is_stuck: bool,
    pub can_choose: bool,
    pub spoken: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TurningPart {
    pub picture: Image,
    pub speed: String,
    pub is_pump: bool,
    pub is_stuck: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpeedGroup {
    pub id: String,
    pub name: String,
    pub spoken: String,
    pub parts: ModelRc<TurningPart>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FanResponse {
    pub id: String,
    pub can_measure: bool,
    pub name: String,
    pub measured: String,
    pub estimate: String,
}

section! {
CoolingData, CoolingDataState {
    fan_responses: ModelRc<FanResponse> = Default::default() => get_fan_responses, set_fan_responses;
    calibration_note: String = Default::default() => get_calibration_note, set_calibration_note;
    calibrating_fan: String = Default::default() => get_calibrating_fan, set_calibrating_fan;
    profiles: Choices = Default::default() => get_profiles, set_profiles;
    name: String = Default::default() => get_name, set_name;
    is_built_in: bool = Default::default() => get_is_built_in, set_is_built_in;
    can_undo: bool = Default::default() => get_can_undo, set_can_undo;
    groups: ModelRc<SpeedGroup> = Default::default() => get_groups, set_groups;
    group: i32 = -1 => get_group, set_group;
    single_fans: ModelRc<Choice> = Default::default() => get_single_fans, set_single_fans;
    is_many: bool = Default::default() => get_is_many, set_is_many;
    rows: ModelRc<SpeedRow> = Default::default() => get_rows, set_rows;
    row: i32 = -1 => get_row, set_row;
    title: String = Default::default() => get_title, set_title;
    source: String = Default::default() => get_source, set_source;
    decides: String = Default::default() => get_decides, set_decides;
    can_follow: bool = Default::default() => get_can_follow, set_can_follow;
    follow_label: String = Default::default() => get_follow_label, set_follow_label;
    absent: String = Default::default() => get_absent, set_absent;
    part_name: String = Default::default() => get_part_name, set_part_name;
    runs_at: String = Default::default() => get_runs_at, set_runs_at;
    kinds: Choices = Default::default() => get_kinds, set_kinds;
    is_curve: bool = Default::default() => get_is_curve, set_is_curve;
    sensors: Choices = Default::default() => get_sensors, set_sensors;
    fixed: Number = Default::default() => get_fixed, set_fixed;
    fixed_note: String = Default::default() => get_fixed_note, set_fixed_note;
    has_coolant: bool = false => get_has_coolant, set_has_coolant;
    limit: Number = Default::default() => get_limit, set_limit;
} actions {
    reset_calibration() => on_reset_calibration, invoke_reset_calibration;
    calibrate_fan(arg0: String) => on_calibrate_fan, invoke_calibrate_fan;
    choose_profile(id: String) => on_choose_profile, invoke_choose_profile;
    new() => on_new, invoke_new;
    copy() => on_copy, invoke_copy;
    rename() => on_rename, invoke_rename;
    delete() => on_delete, invoke_delete;
    undo() => on_undo, invoke_undo;
    choose_part(id: String) => on_choose_part, invoke_choose_part;
    add_single_fan(id: String) => on_add_single_fan, invoke_add_single_fan;
    follow_others() => on_follow_others, invoke_follow_others;
    forget_absent() => on_forget_absent, invoke_forget_absent;
    choose_kind(id: String) => on_choose_kind, invoke_choose_kind;
    choose_sensor(id: String) => on_choose_sensor, invoke_choose_sensor;
    set_fixed(percent: i32) => on_set_fixed, invoke_set_fixed;
    set_limit(degrees: i32) => on_set_limit, invoke_set_limit;
}
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CurvePoint {
    pub x: f32,
    pub y: f32,
    pub spoken: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AxisTick {
    pub at: f32,
    pub label: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bubble {
    pub shown: bool,
    pub x: f32,
    pub y: f32,
    pub text: String,
    pub strong: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OtherCurve {
    pub line: String,
    pub name: String,
    pub y: f32,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spot {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CurveKey {
    #[default]
    Left,
    Right,
    Up,
    Down,
    Next,
    Previous,
    First,
    Last,
    Add,
    Remove,
}

section! {
CurveData, CurveDataState {
    points: ModelRc<CurvePoint> = Default::default() => get_points, set_points;
    line: String = Default::default() => get_line, set_line;
    area: String = Default::default() => get_area, set_area;
    others: ModelRc<OtherCurve> = Default::default() => get_others, set_others;
    selected: i32 = -1 => get_selected, set_selected;
    read_only: bool = Default::default() => get_read_only, set_read_only;
    least: f32 = Default::default() => get_least, set_least;
    least_text: String = Default::default() => get_least_text, set_least_text;
    limit: f32 = 1.0 => get_limit, set_limit;
    limit_text: String = Default::default() => get_limit_text, set_limit_text;
    now: Bubble = Default::default() => get_now, set_now;
    chosen: Bubble = Default::default() => get_chosen, set_chosen;
    chosen_degrees: String = Default::default() => get_chosen_degrees, set_chosen_degrees;
    chosen_percent: String = Default::default() => get_chosen_percent, set_chosen_percent;
    ghost: CurvePoint = Default::default() => get_ghost, set_ghost;
    has_ghost: bool = Default::default() => get_has_ghost, set_has_ghost;
    hot: i32 = -1 => get_hot, set_hot;
    axis_from: f32 = 20.0 => get_axis_from, set_axis_from;
    axis_to: f32 = 60.0 => get_axis_to, set_axis_to;
    revision: i32 = Default::default() => get_revision, set_revision;
    point_title: String = Default::default() => get_point_title, set_point_title;
    has_point: bool = Default::default() => get_has_point, set_has_point;
    can_remove: bool = Default::default() => get_can_remove, set_can_remove;
    point_degrees: Number = Default::default() => get_point_degrees, set_point_degrees;
    point_percent: Number = Default::default() => get_point_percent, set_point_percent;
    hint: String = Default::default() => get_hint, set_hint;
} actions {
    ticks(width: f32, from: f32, to: f32) -> ModelRc<AxisTick> => on_ticks, invoke_ticks;
    place(second: bool, now_width: f32, chosen_width: f32, height: f32, limit_width: f32, plot_width: f32, plot_height: f32, revision: i32) -> Spot => on_place, invoke_place;
    press(at: Spot) => on_press, invoke_press;
    r#move(at: Spot, pressed: bool) => on_move, invoke_move;
    release() => on_release, invoke_release;
    leave() => on_leave, invoke_leave;
    right_press(at: Spot) -> bool => on_right_press, invoke_right_press;
    focus(on: bool) => on_focus, invoke_focus;
    key(what: CurveKey, big: bool) => on_key, invoke_key;
    select(index: i32) => on_select, invoke_select;
    remove() => on_remove, invoke_remove;
    set_degrees(degrees: i32) => on_set_degrees, invoke_set_degrees;
    set_percent(percent: i32) => on_set_percent, invoke_set_percent;
}
}

section! {
ColorData, ColorDataState {
    now: Color = Default::default() => get_now, set_now;
    pure_hue: Color = Default::default() => get_pure_hue, set_pure_hue;
    hue: f32 = Default::default() => get_hue, set_hue;
    strength: f32 = Default::default() => get_strength, set_strength;
    brightness: f32 = Default::default() => get_brightness, set_brightness;
    code: String = Default::default() => get_code, set_code;
    spoken: String = Default::default() => get_spoken, set_spoken;
    presets: ModelRc<Swatch> = Default::default() => get_presets, set_presets;
} actions {
    preset(index: i32) => on_preset, invoke_preset;
    set_hue(hue: f32) => on_set_hue, invoke_set_hue;
    set_square(strength: f32, brightness: f32) => on_set_square, invoke_set_square;
    set_code(text: String) => on_set_code, invoke_set_code;
}
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Effect {
    pub id: String,
    pub name: String,
    pub sample: Image,
}

section! {
LightingData, LightingDataState {
    is_on: bool = Default::default() => get_is_on, set_is_on;
    brightness: i32 = Default::default() => get_brightness, set_brightness;
    can_undo: bool = Default::default() => get_can_undo, set_can_undo;
    has_lights: bool = Default::default() => get_has_lights, set_has_lights;
    no_lights: String = Default::default() => get_no_lights, set_no_lights;
    devices: Choices = Default::default() => get_devices, set_devices;
    selected_part: i32 = -1 => get_selected_part, set_selected_part;
    shows_devices: bool = Default::default() => get_shows_devices, set_shows_devices;
    targets: Choices = Default::default() => get_targets, set_targets;
    note: String = Default::default() => get_note, set_note;
    can_follow: bool = Default::default() => get_can_follow, set_can_follow;
    follow_label: String = Default::default() => get_follow_label, set_follow_label;
    has_light: bool = Default::default() => get_has_light, set_has_light;
    can_identify: bool = Default::default() => get_can_identify, set_can_identify;
    identify_label: String = Default::default() => get_identify_label, set_identify_label;
    effects: ModelRc<Effect> = Default::default() => get_effects, set_effects;
    effect: i32 = -1 => get_effect, set_effect;
    has_colors: bool = Default::default() => get_has_colors, set_has_colors;
    colors_title: String = Default::default() => get_colors_title, set_colors_title;
    colors: ModelRc<Swatch> = Default::default() => get_colors, set_colors;
    color: i32 = -1 => get_color, set_color;
    can_add_color: bool = Default::default() => get_can_add_color, set_can_add_color;
    colors_note: String = Default::default() => get_colors_note, set_colors_note;
    can_remove_color: bool = Default::default() => get_can_remove_color, set_can_remove_color;
    is_temperature: bool = Default::default() => get_is_temperature, set_is_temperature;
    sensors: Choices = Default::default() => get_sensors, set_sensors;
    cold: Number = Default::default() => get_cold, set_cold;
    hot: Number = Default::default() => get_hot, set_hot;
    has_speed: bool = Default::default() => get_has_speed, set_has_speed;
    speed: i32 = Default::default() => get_speed, set_speed;
    has_direction: bool = Default::default() => get_has_direction, set_has_direction;
    is_backwards: bool = Default::default() => get_is_backwards, set_is_backwards;
    has_nothing: bool = Default::default() => get_has_nothing, set_has_nothing;
} actions {
    set_on(on: bool) => on_set_on, invoke_set_on;
    set_brightness(percent: i32) => on_set_brightness, invoke_set_brightness;
    undo() => on_undo, invoke_undo;
    choose_part(key: String) => on_choose_part, invoke_choose_part;
    follow_others() => on_follow_others, invoke_follow_others;
    identify() => on_identify, invoke_identify;
    choose_effect(id: String) => on_choose_effect, invoke_choose_effect;
    hover_effect(index: i32) => on_hover_effect, invoke_hover_effect;
    choose_color(index: i32) => on_choose_color, invoke_choose_color;
    add_color() => on_add_color, invoke_add_color;
    remove_color(index: i32) => on_remove_color, invoke_remove_color;
    choose_sensor(id: String) => on_choose_sensor, invoke_choose_sensor;
    set_cold(degrees: i32) => on_set_cold, invoke_set_cold;
    set_hot(degrees: i32) => on_set_hot, invoke_set_hot;
    set_speed(speed: i32) => on_set_speed, invoke_set_speed;
    set_backwards(on: bool) => on_set_backwards, invoke_set_backwards;
}
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture {
    pub id: String,
    pub name: String,
    pub thumbnail: Image,
    pub has_thumbnail: bool,
    pub is_animated: bool,
}

section! {
ScreenData, ScreenDataState {
    is_many: bool = Default::default() => get_is_many, set_is_many;
    targets: Choices = Default::default() => get_targets, set_targets;
    note: String = Default::default() => get_note, set_note;
    can_follow: bool = Default::default() => get_can_follow, set_can_follow;
    has_screen: bool = Default::default() => get_has_screen, set_has_screen;
    no_screen: String = Default::default() => get_no_screen, set_no_screen;
    is_on: bool = Default::default() => get_is_on, set_is_on;
    brightness: i32 = Default::default() => get_brightness, set_brightness;
    can_undo: bool = Default::default() => get_can_undo, set_can_undo;
    preview: Image = Default::default() => get_preview, set_preview;
    preview_text: String = Default::default() => get_preview_text, set_preview_text;
    is_loading: bool = Default::default() => get_is_loading, set_is_loading;
    faces: Choices = Default::default() => get_faces, set_faces;
    face_pictures: ModelRc<Image> = Default::default() => get_face_pictures, set_face_pictures;
    has_first: bool = Default::default() => get_has_first, set_has_first;
    has_second: bool = Default::default() => get_has_second, set_has_second;
    first_label: String = Default::default() => get_first_label, set_first_label;
    first: Choices = Default::default() => get_first, set_first;
    second: Choices = Default::default() => get_second, set_second;
    is_clock: bool = Default::default() => get_is_clock, set_is_clock;
    clocks: Choices = Default::default() => get_clocks, set_clocks;
    is_picture: bool = Default::default() => get_is_picture, set_is_picture;
    pictures: ModelRc<Picture> = Default::default() => get_pictures, set_pictures;
    picture: i32 = -1 => get_picture, set_picture;
    nothing_chosen: String = Default::default() => get_nothing_chosen, set_nothing_chosen;
    picture_problem: String = Default::default() => get_picture_problem, set_picture_problem;
    add_label: String = Default::default() => get_add_label, set_add_label;
    can_add: bool = Default::default() => get_can_add, set_can_add;
    can_delete: bool = Default::default() => get_can_delete, set_can_delete;
    has_reading: bool = Default::default() => get_has_reading, set_has_reading;
    colors: ModelRc<Swatch> = Default::default() => get_colors, set_colors;
    color: i32 = -1 => get_color, set_color;
    rotations: Choices = Default::default() => get_rotations, set_rotations;
    is_drop_target: bool = Default::default() => get_is_drop_target, set_is_drop_target;
} actions {
    set_on(on: bool) => on_set_on, invoke_set_on;
    set_brightness(percent: i32) => on_set_brightness, invoke_set_brightness;
    undo() => on_undo, invoke_undo;
    choose_target(id: String) => on_choose_target, invoke_choose_target;
    follow_others() => on_follow_others, invoke_follow_others;
    resized(size: f32) => on_resized, invoke_resized;
    choose_face(id: String) => on_choose_face, invoke_choose_face;
    choose_first(id: String) => on_choose_first, invoke_choose_first;
    choose_second(id: String) => on_choose_second, invoke_choose_second;
    choose_clock(id: String) => on_choose_clock, invoke_choose_clock;
    choose_picture(id: String) => on_choose_picture, invoke_choose_picture;
    add() => on_add, invoke_add;
    delete() => on_delete, invoke_delete;
    set_reading(on: bool) => on_set_reading, invoke_set_reading;
    choose_color(index: i32) => on_choose_color, invoke_choose_color;
    choose_rotation(id: String) => on_choose_rotation, invoke_choose_rotation;
}
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceRow {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub look: DeviceLook,
    pub has_picture: bool,
    pub needs_attention: bool,
    pub is_absent: bool,
    pub battery: String,
    pub battery_level: i32,
    pub is_nearly_empty: bool,
    pub spoken: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    pub name: String,
    pub value: String,
    pub spoken: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PowerSummary {
    pub controls: String,
    pub linked: String,
    pub output: String,
    pub rating: String,
    pub load: String,
    pub fraction: f32,
    pub estimates: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RailReading {
    pub name: String,
    pub voltage: String,
    pub current: String,
    pub power: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PartRow {
    pub name: String,
    pub detail: String,
    pub can_flash: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OptionLook {
    #[default]
    Toggle,
    List,
    Number,
    Shade,
    Label,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OptionRow {
    pub id: String,
    pub group: String,
    pub name: String,
    pub note: String,
    pub look: OptionLook,
    pub caption: String,
    pub on: bool,
    pub choices: Choices,
    pub number: Number,
    pub swatch: Swatch,
    pub is_picking: bool,
    pub is_changed: bool,
    pub usual: String,
}

section! {
DevicesData, DevicesDataState {
    firmware_title: String = Default::default() => get_firmware_title, set_firmware_title;
    firmware_note: String = Default::default() => get_firmware_note, set_firmware_note;
    firmware_status: String = Default::default() => get_firmware_status, set_firmware_status;
    firmware_paused: bool = Default::default() => get_firmware_paused, set_firmware_paused;
    firmware_action: bool = Default::default() => get_firmware_action, set_firmware_action;
    can_firmware: bool = Default::default() => get_can_firmware, set_can_firmware;
    can_copy_firmware: bool = Default::default() => get_can_copy_firmware, set_can_copy_firmware;
    can_clear_pause: bool = Default::default() => get_can_clear_pause, set_can_clear_pause;
    has_fans: bool = Default::default() => get_has_fans, set_has_fans;
    grouping: bool = Default::default() => get_grouping, set_grouping;
    pairing: bool = Default::default() => get_pairing, set_pairing;
    pairing_modes: Choices = Default::default() => get_pairing_modes, set_pairing_modes;
    pairing_first: Choices = Default::default() => get_pairing_first, set_pairing_first;
    pairing_second: Choices = Default::default() => get_pairing_second, set_pairing_second;
    pairing_third: Choices = Default::default() => get_pairing_third, set_pairing_third;
    pairing_heading: String = Default::default() => get_pairing_heading, set_pairing_heading;
    pairing_steps: String = Default::default() => get_pairing_steps, set_pairing_steps;
    pairing_can_copy: bool = Default::default() => get_pairing_can_copy, set_pairing_can_copy;
    watch_visible: bool = Default::default() => get_watch_visible, set_watch_visible;
    watch_ready: bool = Default::default() => get_watch_ready, set_watch_ready;
    watch_active: bool = Default::default() => get_watch_active, set_watch_active;
    watch_status: String = Default::default() => get_watch_status, set_watch_status;
    bt_visible: bool = Default::default() => get_bt_visible, set_bt_visible;
    bt_ready: bool = Default::default() => get_bt_ready, set_bt_ready;
    bt_status: String = Default::default() => get_bt_status, set_bt_status;
    bt_candidates: Choices = Default::default() => get_bt_candidates, set_bt_candidates;
    devices: ModelRc<DeviceRow> = Default::default() => get_devices, set_devices;
    nothing: String = Default::default() => get_nothing, set_nothing;
    strangers: String = Default::default() => get_strangers, set_strangers;
    can_undo: bool = Default::default() => get_can_undo, set_can_undo;
    is_open: bool = Default::default() => get_is_open, set_is_open;
    last: String = Default::default() => get_last, set_last;
    name: String = Default::default() => get_name, set_name;
    look: DeviceLook = Default::default() => get_look, set_look;
    facts: String = Default::default() => get_facts, set_facts;
    is_absent: bool = Default::default() => get_is_absent, set_is_absent;
    has_picture: bool = Default::default() => get_has_picture, set_has_picture;
    messages: ModelRc<MessageCard> = Default::default() => get_messages, set_messages;
    is_untested: bool = Default::default() => get_is_untested, set_is_untested;
    has_control: bool = Default::default() => get_has_control, set_has_control;
    is_controlled: bool = Default::default() => get_is_controlled, set_is_controlled;
    has_cooling: bool = Default::default() => get_has_cooling, set_has_cooling;
    has_lights: bool = Default::default() => get_has_lights, set_has_lights;
    has_screen: bool = Default::default() => get_has_screen, set_has_screen;
    readings: ModelRc<Reading> = Default::default() => get_readings, set_readings;
    receiver: bool = Default::default() => get_receiver, set_receiver;
    supply: PowerSummary = Default::default() => get_supply, set_supply;
    rails: ModelRc<RailReading> = Default::default() => get_rails, set_rails;
    case_help: String = Default::default() => get_case_help, set_case_help;
    case_options: ModelRc<OptionRow> = Default::default() => get_case_options, set_case_options;
    keys: Choices = Default::default() => get_keys, set_keys;
    assignments: Choices = Default::default() => get_assignments, set_assignments;
    can_assign: bool = Default::default() => get_can_assign, set_can_assign;
    key_help: String = Default::default() => get_key_help, set_key_help;
    key_detail: String = Default::default() => get_key_detail, set_key_detail;
    parts: ModelRc<PartRow> = Default::default() => get_parts, set_parts;
    is_single_light: bool = Default::default() => get_is_single_light, set_is_single_light;
    can_flash: bool = Default::default() => get_can_flash, set_can_flash;
    options: ModelRc<OptionRow> = Default::default() => get_options, set_options;
} actions {
    check_firmware() => on_check_firmware, invoke_check_firmware;
    copy_firmware() => on_copy_firmware, invoke_copy_firmware;
    resume_firmware() => on_resume_firmware, invoke_resume_firmware;
    clear_pause() => on_clear_pause, invoke_clear_pause;
    edit_groups() => on_edit_groups, invoke_edit_groups;
    watch_toggle() => on_watch_toggle, invoke_watch_toggle;
    bt_scan() => on_bt_scan, invoke_bt_scan;
    bt_pick(arg0: String) => on_bt_pick, invoke_bt_pick;
    bt_pair() => on_bt_pair, invoke_bt_pair;
    pairing_guide() => on_pairing_guide, invoke_pairing_guide;
    pairing_copy() => on_pairing_copy, invoke_pairing_copy;
    pairing_mode(arg0: String) => on_pairing_mode, invoke_pairing_mode;
    pairing_model(arg0: i32, arg1: String) => on_pairing_model, invoke_pairing_model;
    select_key(key: String) => on_select_key, invoke_select_key;
    assign(action: String) => on_assign, invoke_assign;
    open(id: String) => on_open, invoke_open;
    back() => on_back, invoke_back;
    undo() => on_undo, invoke_undo;
    rename() => on_rename, invoke_rename;
    rename_part(index: i32) => on_rename_part, invoke_rename_part;
    flash(index: i32) => on_flash, invoke_flash;
    fix(index: i32, other: bool) => on_fix, invoke_fix;
    copy_report() => on_copy_report, invoke_copy_report;
    permit(on: bool) => on_permit, invoke_permit;
    forget() => on_forget, invoke_forget;
    open_cooling() => on_open_cooling, invoke_open_cooling;
    open_lighting() => on_open_lighting, invoke_open_lighting;
    open_screen() => on_open_screen, invoke_open_screen;
    turn(option: String, on: bool) => on_turn, invoke_turn;
    choose(option: String, id: String) => on_choose, invoke_choose;
    edit_label(option: String, value: String) => on_edit_label, invoke_edit_label;
    set_number(option: String, value: i32, held: bool) => on_set_number, invoke_set_number;
    let_go() => on_let_go, invoke_let_go;
    choose_color(option: String) => on_choose_color, invoke_choose_color;
    back_to_usual(option: String) => on_back_to_usual, invoke_back_to_usual;
}
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FanTick {
    pub key: String,
    pub name: String,
    pub picture: Image,
    pub speed: String,
    pub is_on: bool,
    pub is_flashing: bool,
    pub spoken: String,
}

section! {
RadiatorData, RadiatorDataState {
    can_flash: bool = Default::default() => get_can_flash, set_can_flash;
    asks: bool = Default::default() => get_asks, set_asks;
    title: String = Default::default() => get_title, set_title;
    text: String = Default::default() => get_text, set_text;
    fans: ModelRc<FanTick> = Default::default() => get_fans, set_fans;
    accept: String = Default::default() => get_accept, set_accept;
    can_accept: bool = Default::default() => get_can_accept, set_can_accept;
} actions {
    flash() => on_flash, invoke_flash;
    tick(index: i32) => on_tick, invoke_tick;
    accepted() => on_accepted, invoke_accepted;
    skipped() => on_skipped, invoke_skipped;
}
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupFan {
    pub key: String,
    pub name: String,
    pub detail: String,
    pub member: bool,
    pub can_flash: bool,
    pub can_move_up: bool,
    pub can_move_down: bool,
}

section! {
FanGroupsData, FanGroupsDataState {
    profile_hint: String = Default::default() => get_profile_hint, set_profile_hint;
    can_build_profile: bool = Default::default() => get_can_build_profile, set_can_build_profile;
    groups: Choices = Default::default() => get_groups, set_groups;
    locations: Choices = Default::default() => get_locations, set_locations;
    fans: ModelRc<GroupFan> = Default::default() => get_fans, set_fans;
    can_add: bool = Default::default() => get_can_add, set_can_add;
    can_undo: bool = Default::default() => get_can_undo, set_can_undo;
    full: bool = Default::default() => get_full, set_full;
} actions {
    build_profile() => on_build_profile, invoke_build_profile;
    select(id: String) => on_select, invoke_select;
    create() => on_create, invoke_create;
    rename() => on_rename, invoke_rename;
    remove() => on_remove, invoke_remove;
    mount(device: String) => on_mount, invoke_mount;
    assign(key: String, member: bool) => on_assign, invoke_assign;
    move_fan(key: String, direction: i32) => on_move_fan, invoke_move_fan;
    flash(key: String) => on_flash, invoke_flash;
}
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneRow {
    pub id: String,
    pub name: String,
    pub what: String,
    pub when: String,
    pub is_on: bool,
    pub spoken: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CueRow {
    pub text: String,
    pub is_daily: bool,
    pub days: i32,
    pub is_sensor: bool,
    pub sensor: i32,
    pub above: bool,
    pub threshold: Number,
    pub margin: Number,
    pub is_alert: bool,
    pub critical: bool,
    pub from: Number,
    pub until: Number,
    pub is_program: bool,
    pub is_front: bool,
}

section! {
SceneData, SceneDataState {
    scenes: ModelRc<SceneRow> = Default::default() => get_scenes, set_scenes;
    brief: Choices = Default::default() => get_brief, set_brief;
    has_any: bool = Default::default() => get_has_any, set_has_any;
    can_undo: bool = Default::default() => get_can_undo, set_can_undo;
    why: String = Default::default() => get_why, set_why;
    is_open: bool = Default::default() => get_is_open, set_is_open;
    last: String = Default::default() => get_last, set_last;
    name: String = Default::default() => get_name, set_name;
    is_on: bool = Default::default() => get_is_on, set_is_on;
    when: String = Default::default() => get_when, set_when;
    profiles: Choices = Default::default() => get_profiles, set_profiles;
    has_lights: bool = Default::default() => get_has_lights, set_has_lights;
    lights: String = Default::default() => get_lights, set_lights;
    has_screen: bool = Default::default() => get_has_screen, set_has_screen;
    screen: String = Default::default() => get_screen, set_screen;
    options: String = Default::default() => get_options, set_options;
    available_options: Choices = Default::default() => get_available_options, set_available_options;
    settings: ModelRc<OptionRow> = Default::default() => get_settings, set_settings;
    cues: ModelRc<CueRow> = Default::default() => get_cues, set_cues;
    sensors: ModelRc<Choice> = Default::default() => get_sensors, set_sensors;
    require_all: bool = Default::default() => get_require_all, set_require_all;
    can_add: bool = Default::default() => get_can_add, set_can_add;
    order: String = Default::default() => get_order, set_order;
    can_lower: bool = Default::default() => get_can_lower, set_can_lower;
    can_raise: bool = Default::default() => get_can_raise, set_can_raise;
} actions {
    choose(id: String) => on_choose, invoke_choose;
    new() => on_new, invoke_new;
    add_idea(id: String) => on_add_idea, invoke_add_idea;
    open(id: String) => on_open, invoke_open;
    back() => on_back, invoke_back;
    rename() => on_rename, invoke_rename;
    copy() => on_copy, invoke_copy;
    delete() => on_delete, invoke_delete;
    undo() => on_undo, invoke_undo;
    choose_profile(id: String) => on_choose_profile, invoke_choose_profile;
    edit(page: Page) => on_edit, invoke_edit;
    leave(page: Page) => on_leave, invoke_leave;
    forget_options() => on_forget_options, invoke_forget_options;
    add_option(id: String) => on_add_option, invoke_add_option;
    option_switch(id: String, on: bool) => on_option_switch, invoke_option_switch;
    option_number(id: String, value: i32) => on_option_number, invoke_option_number;
    option_choice(id: String, value: String) => on_option_choice, invoke_option_choice;
    remove_option(id: String) => on_remove_option, invoke_remove_option;
    add_time() => on_add_time, invoke_add_time;
    add_program() => on_add_program, invoke_add_program;
    add_locked() => on_add_locked, invoke_add_locked;
    add_dark() => on_add_dark, invoke_add_dark;
    add_sensor() => on_add_sensor, invoke_add_sensor;
    add_alert() => on_add_alert, invoke_add_alert;
    require_matches(all: bool) => on_require_matches, invoke_require_matches;
    toggle_day(index: i32, bit: i32) => on_toggle_day, invoke_toggle_day;
    choose_sensor(index: i32, id: String) => on_choose_sensor, invoke_choose_sensor;
    set_above(index: i32, above: bool) => on_set_above, invoke_set_above;
    set_threshold(index: i32, value: i32, margin: bool) => on_set_threshold, invoke_set_threshold;
    set_critical(index: i32, critical: bool) => on_set_critical, invoke_set_critical;
    remove_cue(index: i32) => on_remove_cue, invoke_remove_cue;
    set_from(index: i32, minutes: i32) => on_set_from, invoke_set_from;
    set_until(index: i32, minutes: i32) => on_set_until, invoke_set_until;
    set_front(index: i32, front: bool) => on_set_front, invoke_set_front;
    move_by(by: i32) => on_move_by, invoke_move_by;
}
}

section! {
WhoseData, WhoseDataState {
    is_needed: bool = Default::default() => get_is_needed, set_is_needed;
    is_scene: bool = Default::default() => get_is_scene, set_is_scene;
    name: String = Default::default() => get_name, set_name;
    text: String = Default::default() => get_text, set_text;
    choices: Choices = Default::default() => get_choices, set_choices;
    can_follow: bool = Default::default() => get_can_follow, set_can_follow;
    other_label: String = Default::default() => get_other_label, set_other_label;
    other: String = Default::default() => get_other, set_other;
} actions {
    choose(id: String) => on_choose, invoke_choose;
    follow() => on_follow, invoke_follow;
}
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SensorRow {
    pub name: String,
    pub value: String,
    pub lowest: String,
    pub highest: String,
    pub line: String,
    pub dot: f32,
    pub spoken: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SensorGroup {
    pub name: String,
    pub rows: ModelRc<SensorRow>,
}

section! {
SensorsData, SensorsDataState {
    left: ModelRc<SensorGroup> = Default::default() => get_left, set_left;
    right: ModelRc<SensorGroup> = Default::default() => get_right, set_right;
    nothing: String = Default::default() => get_nothing, set_nothing;
    waiting: bool = Default::default() => get_waiting, set_waiting;
} actions {
}
}

section! {
SettingsData, SettingsDataState {
    themes: Choices = Default::default() => get_themes, set_themes;
    color_modes: Choices = Default::default() => get_color_modes, set_color_modes;
    thermal_sources: Choices = Default::default() => get_thermal_sources, set_thermal_sources;
    thermal_limit: Number = Default::default() => get_thermal_limit, set_thermal_limit;
    thermal_reading: String = Default::default() => get_thermal_reading, set_thermal_reading;
    thermal_status: String = Default::default() => get_thermal_status, set_thermal_status;
    thermal_armed: bool = Default::default() => get_thermal_armed, set_thermal_armed;
    thermal_edit: bool = Default::default() => get_thermal_edit, set_thermal_edit;
    thermal_ready: bool = Default::default() => get_thermal_ready, set_thermal_ready;
    can_backup: bool = Default::default() => get_can_backup, set_can_backup;
    backup_notice: String = Default::default() => get_backup_notice, set_backup_notice;
    backup_status: String = Default::default() => get_backup_status, set_backup_status;
    install_block: String = Default::default() => get_install_block, set_install_block;
    can_update: bool = Default::default() => get_can_update, set_can_update;
    has_update: bool = Default::default() => get_has_update, set_has_update;
    update_previews: bool = Default::default() => get_update_previews, set_update_previews;
    update_text: String = Default::default() => get_update_text, set_update_text;
    update_action: String = Default::default() => get_update_action, set_update_action;
    update_modes: Choices = Default::default() => get_update_modes, set_update_modes;
    can_connect: bool = Default::default() => get_can_connect, set_can_connect;
    web_enabled: bool = Default::default() => get_web_enabled, set_web_enabled;
    rgb_enabled: bool = Default::default() => get_rgb_enabled, set_rgb_enabled;
    recording: bool = Default::default() => get_recording, set_recording;
    can_record: bool = Default::default() => get_can_record, set_can_record;
    record_status: String = Default::default() => get_record_status, set_record_status;
    units: Choices = Default::default() => get_units, set_units;
    starts_with_windows: bool = Default::default() => get_starts_with_windows, set_starts_with_windows;
    can_test: bool = Default::default() => get_can_test, set_can_test;
    test_result: String = Default::default() => get_test_result, set_test_result;
    can_import: bool = Default::default() => get_can_import, set_can_import;
    import_label: String = Default::default() => get_import_label, set_import_label;
    version: String = Default::default() => get_version, set_version;
} actions {
    choose_theme(id: String) => on_choose_theme, invoke_choose_theme;
    choose_color_mode(id: String) => on_choose_color_mode, invoke_choose_color_mode;
    choose_thermal_source(id: String) => on_choose_thermal_source, invoke_choose_thermal_source;
    set_thermal_limit(degrees: i32) => on_set_thermal_limit, invoke_set_thermal_limit;
    arm_thermal(shutdown: bool) => on_arm_thermal, invoke_arm_thermal;
    disarm_thermal() => on_disarm_thermal, invoke_disarm_thermal;
    save_backup() => on_save_backup, invoke_save_backup;
    restore_backup() => on_restore_backup, invoke_restore_backup;
    choose_update_mode(id: String) => on_choose_update_mode, invoke_choose_update_mode;
    set_update_previews(on: bool) => on_set_update_previews, invoke_set_update_previews;
    check_updates() => on_check_updates, invoke_check_updates;
    install_update() => on_install_update, invoke_install_update;
    set_recording(on: bool) => on_set_recording, invoke_set_recording;
    set_web_enabled(on: bool) => on_set_web_enabled, invoke_set_web_enabled;
    open_integrations() => on_open_integrations, invoke_open_integrations;
    open_audio() => on_open_audio, invoke_open_audio;
    open_presets() => on_open_presets, invoke_open_presets;
    open_onboard() => on_open_onboard, invoke_open_onboard;
    set_rgb_enabled(on: bool) => on_set_rgb_enabled, invoke_set_rgb_enabled;
    choose_unit(id: String) => on_choose_unit, invoke_choose_unit;
    set_starts_with_windows(on: bool) => on_set_starts_with_windows, invoke_set_starts_with_windows;
    test_warning() => on_test_warning, invoke_test_warning;
    import() => on_import, invoke_import;
    copy_diagnostics() => on_copy_diagnostics, invoke_copy_diagnostics;
    copy_observations() => on_copy_observations, invoke_copy_observations;
    open_community() => on_open_community, invoke_open_community;
    quit() => on_quit, invoke_quit;
    read_licence() => on_read_licence, invoke_read_licence;
}
}

section! {
System, SystemState {
    glass: bool = true => get_glass, set_glass;
    dark: bool = true => get_dark, set_dark;
    contrast: bool = false => get_contrast, set_contrast;
    window: Color = Color::hex(0x000000) => get_window, set_window;
    window_text: Color = Color::hex(0xffffff) => get_window_text, set_window_text;
    button: Color = Color::hex(0x000000) => get_button, set_button;
    button_text: Color = Color::hex(0xffee32) => get_button_text, set_button_text;
    highlight: Color = Color::hex(0xd6b4fd) => get_highlight, set_highlight;
    highlight_text: Color = Color::hex(0x2b2b2b) => get_highlight_text, set_highlight_text;
    gray_text: Color = Color::hex(0xa6a6a6) => get_gray_text, set_gray_text;
} actions {
}
}

section! {
Density, DensityState {
    compact: bool = false => get_compact, set_compact;
    wide: bool = false => get_wide, set_wide;
} actions {
}
}
sections! {
    shell_data: ShellData,
    question_data: QuestionData,
    numbers: Numbers,
    home_data: HomeData,
    stage_data: StageData,
    cooling_data: CoolingData,
    curve_data: CurveData,
    color_data: ColorData,
    lighting_data: LightingData,
    screen_data: ScreenData,
    devices_data: DevicesData,
    radiator_data: RadiatorData,
    fan_groups_data: FanGroupsData,
    scene_data: SceneData,
    whose_data: WhoseData,
    sensors_data: SensorsData,
    settings_data: SettingsData,
    system: System,
    density: Density,
}
