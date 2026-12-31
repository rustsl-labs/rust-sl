//! UserSettings.ServerSpecific: the settings tab the server defines, and the
//! example implementations SSSExampleCommand activates.
use crate::{HashMap, HashSet};
use crate::{
    damage::{translations, DamageHandler},
    inventory::{effects::index::MOVEMENT_BOOST, ItemType},
    join::require,
    layout::geometry::{HITREG, INTERACTABLE, MOVEMENT},
    plugins::fit,
    roles::{is_enemy, RoleTypeId as Role},
    toys::Spawnable,
    SettingValue, World,
};
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, stable_hash, NetworkWriter};
use sl_plugin::{
    api::Player,
    events::PlayerChangedSetting,
    settings::{Setting, SettingAnswer, SettingKind},
};

type Reply = Result<String, String>;
type Label = std::borrow::Cow<'static, str>;

/// ServerSpecificSettingsSync.Version.
const VERSION: i32 = 1;
const ENTRIES_PACK: &str = "UserSettings.ServerSpecific.SSSEntriesPack";
const UPDATE: &str = "UserSettings.ServerSpecific.SSSUpdateMessage";
/// CollectionId of a setting that is not shared between servers.
const UNSHARED: u8 = u8::MAX;
/// PlayerPermissions.FacilityManagement and PermissionsManagement.
const FACILITY_MANAGEMENT: usize = 13;
const PERMISSIONS_MANAGEMENT: usize = 15;

/// The classes derived from ServerSpecificSettingBase, in
/// AllSettingConstructors order.
#[derive(Clone, Debug, PartialEq)]
enum Entry {
    GroupHeader { reduced: bool },
    /// Suggested KeyCode. Every definition blocks GUI use and allows spectators.
    Keybind(i32),
    /// Options and DropdownEntryType.
    Dropdown(Vec<String>, u8),
    TwoButtons { a: Label, b: Label, default_b: bool },
    Slider { default: f32, min: f32, max: f32, integer: bool, format: &'static str, shown: &'static str },
    /// Character limit of a standard input field with the "..." placeholder.
    Plaintext(u16),
    Button { text: Label, hold: f32 },
    /// FoldoutMode. The hint is the collapsed text.
    TextArea(u8),
}
impl Entry {
    /// ServerSpecificSettingsSync.GetCodeFromType.
    fn code(&self) -> u8 {
        match self {
            Self::GroupHeader { .. } => 0,
            Self::Keybind(_) => 1,
            Self::Dropdown(..) => 2,
            Self::TwoButtons { .. } => 3,
            Self::Slider { .. } => 4,
            Self::Plaintext(_) => 5,
            Self::Button { .. } => 6,
            Self::TextArea(_) => 7,
        }
    }
}
/// ServerSpecificSettingBase.
#[derive(Clone, Debug, PartialEq)]
struct Definition {
    id: i32,
    label: String,
    hint: Option<String>,
    collection: u8,
    server_only: bool,
    entry: Entry,
}
impl Definition {
    /// SetId without an id hashes the label.
    fn new(label: &str, entry: Entry) -> Self {
        Self { id: stable_hash(label), label: label.into(), hint: None, collection: UNSHARED, server_only: false, entry }
    }
    fn id(self, id: i32) -> Self {
        Self { id, ..self }
    }
    fn hint(self, hint: &str) -> Self {
        Self { hint: Some(hint.into()), ..self }
    }
    fn shared(self) -> Self {
        Self { collection: 0, ..self }
    }
    fn server_only(self) -> Self {
        Self { server_only: true, ..self }
    }
    /// The SerializeEntry overrides.
    fn write(&self, w: &mut NetworkWriter) {
        let text = |w: &mut NetworkWriter, s: Option<&str>| w.write_string(s).expect("setting text");
        w.write_u8(self.entry.code());
        w.write_i32(self.id);
        text(w, Some(&self.label));
        text(w, self.hint.as_deref());
        w.write_u8(self.collection);
        w.write_bool(self.server_only);
        match &self.entry {
            Entry::GroupHeader { reduced } => w.write_bool(*reduced),
            Entry::Keybind(suggested) => {
                w.write_bool(true);
                w.write_bool(true);
                w.write_i32(*suggested);
            }
            Entry::Dropdown(options, kind) => {
                w.write_u8(0);
                w.write_u8(*kind);
                w.write_u8(options.len() as u8);
                options.iter().for_each(|o| text(w, Some(o)));
            }
            Entry::TwoButtons { a, b, default_b } => {
                text(w, Some(a));
                text(w, Some(b));
                w.write_bool(*default_b);
            }
            Entry::Slider { default, min, max, integer, format, shown } => {
                [default, min, max].into_iter().for_each(|&v| w.write_f32(v));
                w.write_bool(*integer);
                text(w, Some(format));
                text(w, Some(shown));
            }
            Entry::Plaintext(limit) => {
                text(w, None);
                text(w, Some("..."));
                w.write_u16(*limit);
                w.write_u8(0);
            }
            Entry::Button { text: label, hold } => {
                w.write_f32(*hold);
                text(w, Some(label));
            }
            Entry::TextArea(foldout) => {
                w.write_u8(*foldout);
                // TextAlignmentOptions.TopLeft.
                w.write_i32(257);
            }
        }
    }
}
fn header(label: &str) -> Definition {
    Definition::new(label, Entry::GroupHeader { reduced: false })
}
fn area(text: &str) -> Definition {
    Definition::new(text, Entry::TextArea(0))
}
fn foldout(text: &str, mode: u8) -> Definition {
    Definition::new(text, Entry::TextArea(mode))
}
fn buttons(label: &str, a: &'static str, b: &'static str) -> Definition {
    Definition::new(label, Entry::TwoButtons { a: a.into(), b: b.into(), default_b: false })
}
fn slider(label: &str) -> Definition {
    let entry = Entry::Slider { default: 0., min: 0., max: 1., integer: false, format: "0.##", shown: "{0}" };
    Definition::new(label, entry)
}
fn plaintext(label: &str) -> Definition {
    Definition::new(label, Entry::Plaintext(64))
}
fn keybind(label: &str, key: i32) -> Definition {
    Definition::new(label, Entry::Keybind(key))
}
fn dropdown(label: &str, options: &[&str], kind: u8) -> Definition {
    Definition::new(label, Entry::Dropdown(options.iter().map(|&s| s.into()).collect(), kind))
}
fn button(label: &str, text: &'static str) -> Definition {
    Definition::new(label, Entry::Button { text: text.into(), hold: 0. })
}
/// DropdownEntryType and FoldoutMode values.
const REGULAR: u8 = 0;
const SCROLLABLE: u8 = 1;
const HYBRID_LOOP: u8 = 4;
const COLLAPSE_ON_ENTRY: u8 = 1;
const EXTEND_ON_ENTRY: u8 = 2;
const COLLAPSED_BY_DEFAULT: u8 = 3;
const EXTENDED_BY_DEFAULT: u8 = 4;

/// Whether the settings of plugins fit in one message.
fn sendable(srv: &Server, settings: &[Definition]) -> bool {
    let fits = entries_pack(settings).position() <= srv.max_message_size(RELIABLE);
    if !fits {
        tracing::error!("The plugins define more settings than fit in one message. Players keep the old ones.");
    }
    fits
}
fn entries_pack(settings: &[Definition]) -> NetworkWriter {
    let mut w = NetworkWriter::new();
    w.write_u16(const { message_id(ENTRIES_PACK) });
    w.write_i32(VERSION);
    w.write_u8(settings.len() as u8);
    settings.iter().for_each(|s| s.write(&mut w));
    w
}
/// SSSUpdateMessage of SendLabelUpdate.
fn label_update(setting: &Definition, label: &str) -> NetworkWriter {
    let mut payload = NetworkWriter::new();
    payload.write_bool(true);
    payload.write_string(Some(label)).expect("setting text");
    payload.write_string(setting.hint.as_deref()).expect("setting text");
    let mut w = NetworkWriter::new();
    w.write_u16(const { message_id(UPDATE) });
    w.write_i32(setting.id);
    w.write_u8(setting.entry.code());
    w.write_i32(payload.position() as i32);
    w.write_bytes(payload.as_slice());
    w
}

/// SSExampleImplementationBase.AllExamples.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Example {
    Fields,
    Abilities,
    TextAreas,
    Pages,
    Primitives,
    Lights,
}
const EXAMPLES: [(Example, &str); 6] = [
    (Example::Fields, "All fields demo (no functionality)"),
    (Example::Abilities, "Abilities Extension"),
    (Example::TextAreas, "Different types of Text Areas"),
    (Example::Pages, "Multiple pages demo"),
    (Example::Primitives, "Primitive Spawner"),
    (Example::Lights, "Light Spawner"),
];

/// ServerSpecificSettingsSync and the active example.
#[derive(Default)]
pub(crate) struct Specific {
    /// DefinedSettings.
    defined: Vec<Definition>,
    active: Option<usize>,
    /// SSAbilitiesExample._activeSpeedBoosts.
    boosts: HashSet<u32>,
    /// SSPagesExample._lastSentPages.
    pages: HashMap<u32, usize>,
    /// The spawner examples' _anySpawned.
    any_spawned: bool,
}
impl Specific {
    /// The menu of the plugins stays for the next round.
    pub(crate) fn carry(self) -> Self {
        let defined = if self.active.is_none() { self.defined } else { Vec::new() };
        Self { defined, ..Default::default() }
    }
    fn example(&self) -> Option<Example> {
        self.active.map(|i| EXAMPLES[i].0)
    }
}

const OPTIONS: [&str; 4] = ["Option 1", "Option 2", "Option 3", "Option 4"];
fn fields() -> Vec<Definition> {
    vec![
        header("GroupHeader"),
        buttons("TwoButtonsSetting", "Option A", "Option B"),
        area("TextArea"),
        foldout("Multiline collapsable TextArea.\nLorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua.", EXTENDED_BY_DEFAULT),
        slider("SliderSetting"),
        plaintext("Plaintext"),
        keybind("KeybindSetting", 0),
        dropdown("DropdownSetting", &OPTIONS, REGULAR),
        dropdown("Scrollable DropdownSetting", &OPTIONS, SCROLLABLE),
        button("Button", "Press me!"),
        header("Hints").hint("Group headers are used to separate settings into subcategories."),
        buttons("Another TwoButtonsSetting", "Option A", "Option B").hint("Two Buttons are used to store Boolean values."),
        slider("Another SliderSetting").hint("Sliders store a numeric value within a defined range."),
        plaintext("Another Plaintext").hint("Plaintext fields store any provided text."),
        keybind("Another KeybindSetting", 0).hint("Allows checking if the player is currently holding the action key."),
        dropdown("Another DropdownSetting", &OPTIONS, REGULAR).hint("Stores an integer value between 0 and the length of options minus 1."),
        dropdown("Another Scrollable DropdownSetting", &OPTIONS, SCROLLABLE).hint("Alternative to dropdown. API is the same as in regular dropdown, but the client-side entry behaves differently."),
        button("Another Button", "Press me! (again)").hint("Triggers an event whenever it is pressed."),
        header("Collections"),
        area("Settings assigned with the same CollectionId are shared between servers with the same IP"),
        buttons("Shared TwoButtonsSetting", "Option A", "Option B").shared(),
        slider("Shared SliderSetting").shared(),
        plaintext("Shared Plaintext").shared(),
        keybind("Shared KeybindSetting", 0).shared(),
        dropdown("Shared DropdownSetting", &OPTIONS, REGULAR).shared(),
        dropdown("Shared Scrollable DropdownSetting", &OPTIONS, SCROLLABLE).shared(),
    ]
}

/// SSAbilitiesExample.ExampleId.
const SPEED_BOOST_KEY: i32 = 0;
const SPEED_BOOST_TOGGLE: i32 = 1;
const HEAL_ALLY: i32 = 2;
fn abilities() -> Vec<Definition> {
    vec![
        header("Abilities"),
        keybind("Heal Ally", 104).id(HEAL_ALLY).hint("Press this key while holding a medkit to instantly heal a stationary ally for 50 HP."),
        keybind("Speed Boost (Human-only)", 121).id(SPEED_BOOST_KEY).hint("Increase your speed by draining your health."),
        buttons("Speed Boost - Activation Mode", "Hold", "Toggle").id(SPEED_BOOST_TOGGLE),
    ]
}

const SCAN_BUTTON: &str = "Scan for players";
const SCAN_RESPONSE: &str = "Not scanned yet";
fn text_areas() -> Vec<Definition> {
    vec![
        header("Different Text Area Types"),
        area("This is a single-line text area."),
        area("<color=green>This</color> <size=30>text</size> <color=red>area</color> <u>supports</u> <i>Rich</i> <b>Text</b> <rotate=\"25\">Tags</rotate>."),
        foldout("This is a multi-line text area which is collapsed by default. It can be expanded, retaining its previous state when toggling this tab on and off. As you probably noticed, it also features a custom text while collapsed.\n\nYou can use the newline symbol (or \"<noparse><br></noparse>\") to create\nnew\nlines\nwithout\nrestrictions. \n\nRich Text Tags are still supported, but due to technical limitations, links only work on non-collapsable text areas.\n\nDifferent writing systems are also supported:\nA B C D А Б В Г Α Β Γ Δ أ ب ت ث א ב ג ד 山 水 火 木 あ い う え 가 나 다 라", COLLAPSED_BY_DEFAULT).hint("Expand me!"),
        foldout("This is another multi-line text area, but this one features auto-generated preview text when collapsed, with ellipses appearing when the text no longer fits. It also has an option enabled to collapse automatically when you switch off this settings tab. In other words, you will need to re-expand this text area each time you visit this tab.", COLLAPSE_ON_ENTRY),
        foldout("This multi-line text area is expanded by default but can be collapsed if needed. It will retain its previous state when toggling this tab on and off.", EXTENDED_BY_DEFAULT),
        foldout("This multi-line text area is similar to the one above, but it will re-expand itself after collapsing each time you visit this tab.", EXTEND_ON_ENTRY),
        area("This multi-line text area cannot be collapsed.\nIt remains fully expanded at all times, but supports URL links.\nExample link: <link=\"https://www.youtube.com/watch?v=dQw4w9WgXcQ\"><mark=#5865f215>[Click]</mark></link>"),
        header("Human Scanner").hint("Generates a list of alive humans with their distances to you. The size is automatically adjusted based on the number of results."),
        area(SCAN_RESPONSE),
        button(SCAN_BUTTON, "Scan"),
    ]
}

const PAGE_SELECTOR: &str = "Page";
const PAGES: [&str; 3] = ["Page A", "Page B", "Page C"];
/// SSPagesExample._pinnedSection.
fn pinned() -> Vec<Definition> {
    let names: Vec<_> = PAGES.iter().enumerate().map(|(i, p)| format!("{p} ({} out of {})", i + 1, PAGES.len())).collect();
    vec![
        Definition::new(PAGE_SELECTOR, Entry::Dropdown(names, HYBRID_LOOP)),
        button("Another Pinned Element", "Do Nothing")
            .hint("This button doesn't do anything, but it shows you can \"pin\" multiple elements."),
    ]
}
/// SettingsPage.OwnEntries.
fn page(index: usize) -> Vec<Definition> {
    match index {
        0 => vec![
            keybind("Keybind at Page A", 0),
            plaintext("Plaintext Input Field at Page A"),
            area("Just a generic text area for page A!"),
            slider("Example slider at page A"),
        ],
        1 => vec![
            buttons("Which page is your favorite?", "Page B", "Also Page B"),
            dropdown("Please rate this page", &["10/10", "5/5", "B", "★★★★★"], REGULAR),
            button("\"B\", as in \"Button\"", "BBBB"),
            area("Page B stands for <color=red><b><i>BESTEST PAGE</i></b></color>"),
        ],
        _ => vec![
            slider("Slider C1"),
            slider("Slider C2"),
            slider("Slider C3"),
            buttons("Two buttons", "C1", "C2"),
            Definition::new("Subcategory", Entry::GroupHeader { reduced: true })
                .hint("You can still make additional subcategories using group headers."),
            dropdown("Dropdown C", &["C1", "C2", "C3"], SCROLLABLE),
        ],
    }
}

/// The ColorPreset list of both spawners.
const PRESETS: [(&str, [f32; 3]); 9] = [
    ("White", [1., 1., 1.]),
    ("Black", [0., 0., 0.]),
    ("Gray", [0.5, 0.5, 0.5]),
    ("Red", [1., 0., 0.]),
    ("Green", [0., 1., 0.]),
    ("Blue", [0., 0., 1.]),
    ("Yellow", [1., 0.921_568_63, 0.015_686_275]),
    ("Cyan", [0., 1., 1.]),
    ("Magenta", [1., 0., 1.]),
];
/// The ids of a spawner example's settings.
struct Spawner {
    kind: Spawnable,
    noun: &'static str,
    confirm: i32,
    destroy_all: i32,
    preset: i32,
    custom: i32,
    /// SSPrimitiveSpawnerExample.ExampleId.ColorAlphaSlider.
    alpha: Option<i32>,
    info: i32,
}
const PRIMITIVES: Spawner = Spawner {
    kind: Spawnable::Primitive,
    noun: "Primitive",
    confirm: 0,
    destroy_all: 1,
    preset: 3,
    custom: 4,
    alpha: Some(5),
    info: 8,
};
const LIGHTS: Spawner =
    Spawner { kind: Spawnable::Light, noun: "Light", confirm: 11, destroy_all: 12, preset: 2, custom: 3, alpha: None, info: 4 };
/// EnumUtils.Values of LightShadows, LightType and LightShape.
const LIGHT_SHADOWS: [&str; 3] = ["None", "Hard", "Soft"];
const LIGHT_TYPES: [&str; 9] =
    ["Spot", "Directional", "Point", "Rectangle", "Rectangle", "Disc", "Pyramid", "Box", "Tube"];
const LIGHT_SHAPES: [&str; 3] = ["Cone", "Pyramid", "Box"];

/// GenerateNewSettings.
fn spawner(kind: Spawnable) -> Vec<Definition> {
    let number = |id, label, max, default, integer, format, shown| {
        Definition::new(label, Entry::Slider { default, min: 0., max, integer, format, shown }).id(id).server_only()
    };
    let list = |id, label, options: &[&str]| dropdown(label, options, REGULAR).id(id).server_only();
    let presets = PRESETS.map(|p| p.0);
    let custom = |id, limit| {
        let entry = Definition::new("Custom Color (R G B)", Entry::Plaintext(limit));
        entry.id(id).hint("Leave empty to use a preset.").server_only()
    };
    let scaled = |id, label, max, default| number(id, label, max, default, false, "0.00", "x{0}");
    let confirm = |id| button("Confirm Spawning", "Spawn").id(id);
    let toggle = |id, label, a, b| {
        Definition::new(label, Entry::TwoButtons { a: Label::Borrowed(a), b: Label::Borrowed(b), default_b: true }).id(id).server_only()
    };
    match kind {
        Spawnable::Primitive => vec![
            header("Primitive Spawner"),
            list(2, "Type", &crate::toys::PRIMITIVES),
            list(3, "Color (preset)", &presets),
            number(5, "Opacity", 100., 100., true, "0.##", "{0}%"),
            custom(4, 11),
            area("Selected color: None").id(8),
            toggle(6, "Collisions", "Disabled", "Enabled"),
            toggle(7, "Renderer", "Invisible", "Visible").hint("Invisible primitives can still receive collisions."),
            scaled(9, "Scale (X)", 25., 1.),
            scaled(10, "Scale (Y)", 25., 1.),
            scaled(11, "Scale (Z)", 25., 1.),
            confirm(0),
        ],
        Spawnable::Light => vec![
            header("Light Spawner"),
            scaled(0, "Intensity", 100., 1.),
            scaled(1, "Range", 100., 10.),
            list(2, "Color (preset)", &presets),
            custom(3, 10),
            area("Selected color: None").id(4),
            list(5, "Shadow Type", &LIGHT_SHADOWS),
            scaled(6, "Shadow Strength", 100., 0.),
            list(7, "Light Type", &LIGHT_TYPES),
            list(8, "Light Shape", &LIGHT_SHAPES),
            scaled(9, "Spot Angle", 100., 30.),
            scaled(10, "Inner Spot Angle", 100., 0.),
            confirm(11),
        ],
    }
}

/// Color.ToString.
fn color_text([r, g, b, a]: [f32; 4]) -> String {
    format!("RGBA({r:.3}, {g:.3}, {b:.3}, {a:.3})")
}
/// Vector3.ToString.
fn vector_text([x, y, z]: [f32; 3]) -> String {
    format!("({x:.2}, {y:.2}, {z:.2})")
}
/// Single.ToString: seven significant digits.
pub(crate) fn single_text(v: f32) -> String {
    if v == 0. || !v.is_finite() {
        return v.to_string();
    }
    let rounded: f64 = format!("{v:.6e}").parse().unwrap();
    rounded.to_string()
}

/// The entries of a plugin. A pack has room for 255.
fn from_plugin(entries: Vec<Setting>) -> Vec<Definition> {
    let owned = |text: String| -> Label { fit(&text).to_owned().into() };
    let convert = |s: Setting| {
        let entry = match s.kind {
            SettingKind::Header => Entry::GroupHeader { reduced: false },
            SettingKind::Keybind { key } => Entry::Keybind(key),
            SettingKind::Dropdown { options } => {
                Entry::Dropdown(options.iter().take(255).map(|o| fit(o).to_owned()).collect(), REGULAR)
            }
            SettingKind::Buttons { a, b } => Entry::TwoButtons { a: owned(a), b: owned(b), default_b: false },
            SettingKind::Slider { default, min, max, integer } => {
                Entry::Slider { default, min, max, integer, format: "0.##", shown: "{0}" }
            }
            SettingKind::Input { limit } => Entry::Plaintext(limit),
            SettingKind::Button { text, hold } => Entry::Button { text: owned(text), hold },
            SettingKind::Text => Entry::TextArea(0),
        };
        let text = matches!(entry, Entry::GroupHeader { .. } | Entry::TextArea(_));
        let mut definition = Definition::new(fit(&s.label), entry);
        if !text {
            definition.id = s.id;
        }
        definition.hint = s.hint.map(|h| fit(&h).to_owned());
        definition
    };
    entries.into_iter().take(255).map(convert).collect()
}

impl World {
    /// The menu of the plugins, instead of what is there.
    pub(crate) fn define_plugin_settings(&mut self, srv: &mut Server, entries: Vec<Setting>) {
        let settings = from_plugin(entries);
        if !sendable(srv, &settings) {
            return;
        }
        self.specific = Specific::default();
        self.set_definitions(settings);
        self.send_all_settings(srv);
    }
    /// Shows one player other settings. The server still only takes answers to the defined ones.
    pub(crate) fn send_plugin_settings(&self, srv: &mut Server, id: u32, entries: Vec<Setting>) {
        let settings = from_plugin(entries);
        if sendable(srv, &settings) {
            self.send_settings(srv, &entries_pack(&settings), |other, _| other == id);
        }
    }
    fn setting_answer(&self, id: u32, code: u8, setting: i32) -> Option<SettingAnswer> {
        Some(match self.setting(id, code, setting)? {
            SettingValue::Keybind(down) => SettingAnswer::Keybind(*down),
            SettingValue::Dropdown(index) => SettingAnswer::Dropdown((*index).into()),
            SettingValue::TwoButtons(second) => SettingAnswer::Buttons(*second),
            SettingValue::Slider(value, dragging) => SettingAnswer::Slider(*value, *dragging),
            SettingValue::Text(text) => SettingAnswer::Input(String::from_utf16_lossy(text)),
            SettingValue::Button(_) => SettingAnswer::Pressed,
        })
    }

    /// The DefinedSettings setter, with the types and character limits that
    /// ServerPrevalidateClientResponse checks.
    fn set_definitions(&mut self, settings: Vec<Definition>) {
        self.defined_settings.clear();
        for s in &settings {
            let limit = if let Entry::Plaintext(limit) = s.entry { limit.into() } else { 0 };
            self.defined_settings.insert((s.entry.code(), s.id), limit);
        }
        self.specific.defined = settings;
    }
    /// SendToHubsConditionally.
    fn send_settings(&self, srv: &mut Server, message: &NetworkWriter, to: impl Fn(u32, &crate::join::Session) -> bool) {
        for (_, session) in self.sessions.iter().filter(|(&id, s)| to(id, s)) {
            srv.send_bytes(session.conn, message.as_slice(), RELIABLE);
        }
    }
    /// SendToAll: SendToAuthenticated of the current definitions.
    fn send_all_settings(&self, srv: &mut Server) {
        self.send_settings(srv, &entries_pack(&self.specific.defined), |_, s| s.user.is_some());
    }
    /// ServerSpecificSettingsSync's OnInstanceModeChanged handler.
    pub(crate) fn settings_joined(&self, srv: &mut Server, id: u32) {
        // SendOnJoinFilter of the spawner examples.
        if !matches!(self.specific.example(), Some(Example::Primitives | Example::Lights)) {
            self.send_settings(srv, &entries_pack(&self.specific.defined), |other, _| other == id);
        }
    }
    /// The examples' OnPlayerRemoved handlers.
    pub(crate) fn settings_left(&mut self, id: u32) {
        self.specific.boosts.remove(&id);
        self.specific.pages.remove(&id);
    }

    /// SSSExampleCommand.
    pub(crate) fn settings_example_command(&mut self, srv: &mut Server, bits: u64, args: &[&str]) -> Reply {
        require(bits, &[PERMISSIONS_MANAGEMENT]).map_err(|_| "You are not authorized to run this command")?;
        let Some(&arg) = args.first() else {
            let list = EXAMPLES.iter().enumerate().map(|(i, e)| format!("\n - ('{i}') - {}", e.1)).collect::<String>();
            return Ok(format!(
                "Example implementations of server-specific setting:{list}\n\nUse 'stop' as argument to deactivate current implementation example."
            ));
        };
        if arg.eq_ignore_ascii_case("stop") {
            let index = self.specific.active.take().ok_or("No example implementation active.")?;
            self.specific.boosts.clear();
            self.set_definitions(Vec::new());
            self.send_all_settings(srv);
            return Ok(format!("{} successfully deactivated.", EXAMPLES[index].1));
        }
        let index: i32 = arg.trim().parse().map_err(|_| "Invalid argument. Provide a number or 'stop' to deactivate current implementation example. Provide no arguments to list available examples.")?;
        let Some((position, &(example, name))) =
            usize::try_from(index).ok().and_then(|i| Some((i, EXAMPLES.get(i)?)))
        else {
            return Err(format!("Index {index} out of range."));
        };
        match self.specific.active {
            Some(i) if i == position => {
                return Err("This example is already active. Use the 'stop' argument to deactivate.".into())
            }
            Some(_) => return Err("Another example is already active. Use the 'stop' argument to deactivate.".into()),
            None => {}
        }
        self.specific = Specific { active: Some(position), ..Default::default() };
        match example {
            Example::Fields => self.set_definitions(fields()),
            Example::Abilities => self.set_definitions(abilities()),
            Example::TextAreas => self.set_definitions(text_areas()),
            Example::Pages => self.set_definitions(pinned().into_iter().chain((0..PAGES.len()).flat_map(page)).collect()),
            Example::Primitives => self.resend_spawner(srv, &PRIMITIVES, spawner(Spawnable::Primitive)),
            Example::Lights => self.resend_spawner(srv, &LIGHTS, spawner(Spawnable::Light)),
        }
        if !matches!(example, Example::Primitives | Example::Lights) {
            self.send_all_settings(srv);
        }
        Ok(format!("{name} activated."))
    }

    /// ServerProcessClientResponseMsg and ServerOnSettingValueReceived.
    pub(crate) fn setting_received(&mut self, srv: &mut Server, id: u32, code: u8, setting: i32, payload: &[u8]) -> sl_mirror::Result<()> {
        if !self.defined_settings.contains_key(&(code, setting)) {
            return Ok(());
        }
        let session = self.sessions.get_mut(&id).unwrap();
        session.settings.response(code, setting, payload, &self.defined_settings)?;
        if self.specific.active.is_none() && self.wants::<PlayerChangedSetting>() {
            if let Some(answer) = self.setting_answer(id, code, setting) {
                self.emit(srv, &mut PlayerChangedSetting { player: Player(id), id: setting, answer });
            }
        }
        match self.specific.example() {
            Some(Example::Abilities) => self.ability_input(srv, id, code, setting),
            Some(Example::TextAreas) if setting == stable_hash(SCAN_BUTTON) => self.scan_humans(srv, id),
            Some(Example::Pages) if (code, setting) == (2, stable_hash(PAGE_SELECTOR)) => {
                let index = self.dropdown_of(id, setting);
                if self.specific.pages.insert(id, index) != Some(index) {
                    let shown: Vec<_> = pinned().into_iter().chain([header(PAGES[index])]).chain(page(index)).collect();
                    self.send_settings(srv, &entries_pack(&shown), |other, _| other == id);
                }
            }
            Some(Example::Primitives) => self.spawner_input(srv, &PRIMITIVES, id, code, setting),
            Some(Example::Lights) => self.spawner_input(srv, &LIGHTS, id, code, setting),
            _ => {}
        }
        Ok(())
    }

    /// GetSettingOfUser with the defaults of a parameterless instance.
    fn dropdown_of(&self, id: u32, setting: i32) -> usize {
        let raw = match self.setting(id, 2, setting) {
            Some(&SettingValue::Dropdown(i)) => i.into(),
            _ => 0,
        };
        // SyncSelectionIndexValidated.
        let options = self.specific.defined.iter().find_map(|d| match &d.entry {
            Entry::Dropdown(options, _) if d.id == setting => Some(options.len()),
            _ => None,
        });
        options.map_or(0, |n| raw.min(n.saturating_sub(1)))
    }
    fn slider_of(&self, id: u32, setting: i32) -> f32 {
        match self.setting(id, 4, setting) {
            Some(&SettingValue::Slider(v, _)) => v,
            _ => 0.,
        }
    }
    fn is_b(&self, id: u32, setting: i32) -> bool {
        self.setting(id, 3, setting) == Some(&SettingValue::TwoButtons(true))
    }

    /// SSAbilitiesExample.ProcessUserInput.
    fn ability_input(&mut self, srv: &mut Server, id: u32, code: u8, setting: i32) {
        let pressed = (code == 1).then(|| self.setting(id, 1, setting) == Some(&SettingValue::Keybind(true)));
        match (setting, pressed) {
            (HEAL_ALLY, Some(true)) => self.heal_ally(srv, id),
            (SPEED_BOOST_KEY, Some(pressed)) => {
                if !self.is_b(id, SPEED_BOOST_TOGGLE) {
                    self.set_speed_boost(id, pressed);
                } else if pressed {
                    self.set_speed_boost(id, !self.specific.boosts.contains(&id));
                }
            }
            (SPEED_BOOST_TOGGLE, _) => self.set_speed_boost(id, false),
            _ => {}
        }
    }
    fn heal_ally(&mut self, srv: &mut Server, id: u32) {
        const RANGE: f32 = 3.5;
        const HP: f32 = 50.;
        let Some((ItemType::Medkit, serial)) = self.held_item(id) else {
            return;
        };
        let Some((camera, look)) = self.camera_pose(srv, id) else {
            return;
        };
        let forward = look * rapier3d::prelude::Vector::z();
        // The ray restarts behind every hitbox of the player.
        let others = self.sessions.keys().filter(|&&other| other != id).filter_map(|&other| {
            let position = srv.identity(other)?.position.into();
            let (distance, _) = self.hitboxes(other, position)?.raycast(camera, forward, RANGE)?;
            Some((distance, other))
        });
        let Some((distance, target)) = others.min_by(|a, b| a.0.total_cmp(&b.0)) else {
            return;
        };
        let wall = self.layout.scene.raycast_hit(camera.into(), forward * distance, HITREG | MOVEMENT | INTERACTABLE);
        let team = |id| self.current_role(id).map(|r| r.role.team());
        let enemies = team(target).zip(team(id)).is_none_or(|(target, own)| is_enemy(target, own));
        if wall.is_none() && !enemies {
            self.stats_mut(target).heal(HP);
            self.server_remove_item(srv, id, serial);
        }
    }
    fn set_speed_boost(&mut self, id: u32, state: bool) {
        const INTENSITY: u8 = 60;
        if state && self.current_role(id).is_some_and(|r| r.role.is_human()) {
            self.set_timed_effect(id, MOVEMENT_BOOST, INTENSITY, 0.);
            self.specific.boosts.insert(id);
        } else {
            self.set_timed_effect(id, MOVEMENT_BOOST, 0, 0.);
            self.specific.boosts.remove(&id);
        }
    }
    /// SSAbilitiesExample.OnRoleChanged.
    pub(crate) fn settings_role_changed(&mut self, id: u32) {
        if self.specific.example() == Some(Example::Abilities) {
            self.set_speed_boost(id, false);
        }
    }
    /// SSAbilitiesExample.OnUpdate.
    pub(crate) fn update_setting_abilities(&mut self, srv: &mut Server, dt: f32) {
        const DRAIN: f32 = 5.;
        let mut ids: Vec<u32> = self.specific.boosts.iter().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let [x, _, z] = self.velocity(id);
            if x != 0. || z != 0. {
                self.deal_damage(srv, id, DamageHandler::universal(dt * DRAIN, translations::SCP207));
            }
        }
    }

    /// SSTextAreaExample.OnScannerButtonPressed.
    fn scan_humans(&mut self, srv: &mut Server, id: u32) {
        let role = |id| self.current_role(id).map_or(Role::None, |r| r.role);
        let at = |id| srv.identity(id).map(|i| rapier3d::na::Vector3::from(i.position)).unwrap_or_default();
        let text = if self.movement.active(id) {
            let mut ids: Vec<u32> = self.sessions.keys().copied().filter(|&o| o != id && role(o).is_human()).collect();
            ids.sort_unstable();
            let line = |&other: &u32| {
                let distance = single_text((at(other) - at(id)).norm());
                let name = self.ra_nick(other).shown();
                format!("\n-{name} ({}) - {distance} m", crate::movement::colored_name(role(other)))
            };
            let lines: String = ids.iter().map(line).collect();
            if lines.is_empty() { "No humans detected.".into() } else { format!("Detected humans: {lines}") }
        } else {
            "Your current role is not supported.".to_owned()
        };
        self.send_settings(srv, &label_update(&area(SCAN_RESPONSE), &text), |other, _| other == id);
    }

    /// ProcessUserInput of the spawner examples.
    fn spawner_input(&mut self, srv: &mut Server, spawner: &Spawner, id: u32, code: u8, setting: i32) {
        let allowed = self.sessions[&id].permissions & (1 << FACILITY_MANAGEMENT) != 0;
        if !allowed || (code == 6 && self.destroy_spawned(srv, spawner, setting)) {
            return;
        }
        let recolored = match spawner.kind {
            Spawnable::Primitive => [Some(spawner.preset), Some(spawner.custom), spawner.alpha].contains(&Some(setting)),
            Spawnable::Light => setting == spawner.preset,
        };
        if recolored {
            self.send_color_info(srv, spawner, id, spawner.kind == Spawnable::Light);
        } else if setting == spawner.destroy_all {
            self.destroy_all_spawned(srv, spawner);
        } else if setting == spawner.confirm {
            self.spawn_configured(srv, spawner, id);
        }
    }
    /// GetColorForUser.
    fn color_of(&self, spawner: &Spawner, id: u32) -> [f32; 4] {
        let custom = match self.setting(id, 5, spawner.custom) {
            Some(SettingValue::Text(units)) => String::from_utf16_lossy(units),
            _ => String::new(),
        };
        let mut parts = custom.split(' ');
        let [r, g, b] = PRESETS[self.dropdown_of(id, spawner.preset)]
            .1
            .map(|preset| parts.next().and_then(crate::cassie::parse_float).map_or(preset, |v| v / 255.));
        [r, g, b, spawner.alpha.map_or(1., |alpha| self.slider_of(id, alpha) / 100.)]
    }
    /// SendTextUpdate(GetColorInfoForUser) of `_selectedColorTextArea`.
    fn send_color_info(&mut self, srv: &mut Server, spawner: &Spawner, id: u32, keep: bool) {
        let hex: String =
            self.color_of(spawner, id).iter().map(|v| format!("{:02X}", (v.clamp(0., 1.) * 255.).round_ties_even() as u8)).collect();
        let text = format!("Selected color: <color=#{hex}>███████████</color>");
        let Some(info) = self.specific.defined.iter_mut().find(|d| (d.entry.code(), d.id) == (7, spawner.info)) else {
            return;
        };
        let message = label_update(info, &text);
        if keep {
            info.label = text;
        }
        self.send_settings(srv, &message, |_, s| s.user.is_some());
    }
    /// ResendSettings.
    fn resend_spawner(&mut self, srv: &mut Server, spawner: &Spawner, settings: Vec<Definition>) {
        self.set_definitions(settings);
        let mut allowed: Vec<u32> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.permissions & (1 << FACILITY_MANAGEMENT) != 0)
            .map(|(&id, _)| id)
            .collect();
        allowed.sort_unstable();
        self.send_settings(srv, &entries_pack(&self.specific.defined), |id, _| allowed.contains(&id));
        for id in allowed {
            self.send_color_info(srv, spawner, id, true);
        }
    }
    /// SpawnPrimitive and SpawnLight.
    fn spawn_configured(&mut self, srv: &mut Server, spawner: &Spawner, id: u32) {
        let color = self.color_of(spawner, id);
        let slider = |setting| self.slider_of(id, setting);
        let (spawned, details) = match spawner.kind {
            Spawnable::Primitive => {
                let shape = self.dropdown_of(id, 2);
                let scale = [9, 10, 11].map(slider);
                let flags = u8::from(self.is_b(id, 6)) | u8::from(self.is_b(id, 7)) << 1;
                let net = self.spawn_primitive(srv, id, shape as i32, color, flags, scale);
                let kind = crate::toys::PRIMITIVES[shape];
                (net, format!("{kind} Color: {} Size: {}", color_text(color), vector_text(scale)))
            }
            Spawnable::Light => {
                let light = crate::toys::LightVars {
                    intensity: slider(0),
                    range: slider(1),
                    color,
                    shadows: self.dropdown_of(id, 5) as i32,
                    strength: slider(6),
                    kind: self.dropdown_of(id, 7) as i32,
                    shape: self.dropdown_of(id, 8) as i32,
                    spot: slider(9),
                    inner: slider(10),
                };
                // The dropdown index is cast to LightType, whose value 3 has two names.
                let names = ["Spot", "Directional", "Point", "Rectangle", "Disc", "Pyramid", "Box", "Tube", "8"];
                let name = names[light.kind as usize];
                (self.spawn_light(srv, id, light), format!("{name} Color: {}", color_text(color)))
            }
        };
        let Some(net) = spawned else {
            return;
        };
        let mut settings = std::mem::take(&mut self.specific.defined);
        let noun = spawner.noun;
        let hold = |label: &str, id, text: &'static str, hold| {
            Definition::new(label, Entry::Button { text: text.into(), hold }).id(id)
        };
        if !self.specific.any_spawned {
            settings.push(header(&format!("Destroy Spawned {noun}s")));
            settings.push(hold(&format!("All {noun}s"), spawner.destroy_all, "Destroy All (HOLD)", 2.));
            self.specific.any_spawned = true;
        }
        let position = srv.identity(net).map(|i| i.position).unwrap_or_default();
        let ms = (self.round_length(srv) * 1000.) as u64;
        let time = format!("{:02}:{:02}:{:02}.{:03}", ms / 3_600_000 % 24, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
        let hint = format!(
            "{details} SpawnPosition: {}\nSpawned by {} at round time {time}",
            vector_text(position),
            self.logged_name(id)
        );
        settings.push(hold(&format!("{noun} NetID#{net}"), net as i32, "Destroy (HOLD)", 0.4).hint(&hint));
        self.resend_spawner(srv, spawner, settings);
    }
    /// DestroyAll.
    fn destroy_all_spawned(&mut self, srv: &mut Server, spawner: &Spawner) {
        if !self.specific.any_spawned {
            return;
        }
        for i in (1..self.specific.defined.len()).rev() {
            let Some(setting) = self.specific.defined.get(i).filter(|d| d.entry.code() == 6).map(|d| d.id) else {
                break;
            };
            self.destroy_spawned(srv, spawner, setting);
        }
    }
    /// TryDestroy.
    fn destroy_spawned(&mut self, srv: &mut Server, spawner: &Spawner, setting: i32) -> bool {
        let net = setting as u32;
        if !self.toy_is(net, spawner.kind) {
            return false;
        }
        let mut settings = std::mem::take(&mut self.specific.defined);
        let is_button = |d: &Definition, id| d.entry.code() == 6 && d.id == id;
        if let Some(i) = settings.iter().position(|d| is_button(d, setting)) {
            settings.remove(i);
        }
        if settings.last().is_some_and(|d| is_button(d, spawner.destroy_all)) {
            self.specific.any_spawned = false;
            settings = self::spawner(spawner.kind);
        }
        srv.destroy(net, self);
        self.resend_spawner(srv, spawner, settings);
        true
    }
}

#[cfg(test)]
mod tests;
