//! CASSIE: CassieAnnouncementDispatcher, CassieTtsPayload and the server-side
//! duration of CassieTtsAnnouncer.ScheduleClips (the queue waits for it).
use crate::HashMap;
use crate::{
    roles::Faction,
    damage::{DamageHandler, Kind},
    roles::{RoleTypeId as Role, Team},
    World,
};
use sl_core::Server;
use sl_mirror::{message_id, NetworkWriter};
use sl_plugin::api::Player;
use std::sync::OnceLock;

pub(crate) const MESSAGE: &str = "Cassie.CassieTtsPayload";

/// Subtitles.SubtitleType values used by the server.
#[allow(dead_code)]
pub(crate) mod subtitle {
    pub const NTF_ENTRANCE: u8 = 0;
    pub const AWAIT_CONTAIN_PLURAL: u8 = 1;
    pub const AWAIT_CONTAIN_SINGLE: u8 = 2;
    pub const THREAT_REMAINS: u8 = 3;
    pub const TERMINATION_CAUSE_UNSPECIFIED: u8 = 4;
    pub const TERMINATED_BY_SCP: u8 = 5;
    pub const TERMINATED_BY_SECURITY_SYSTEM: u8 = 6;
    pub const TERMINATED_BY_WARHEAD: u8 = 7;
    pub const CONTAINED_BY_SCIENTIST: u8 = 8;
    pub const CONTAINED_BY_CLASS_D: u8 = 9;
    pub const CONTAINED_BY_CHAOS: u8 = 10;
    pub const SCP: u8 = 11;
    pub const CONTAIN_UNIT_UNKNOWN: u8 = 12;
    pub const CONTAIN_UNIT: u8 = 13;
    pub const LOST_IN_DECONTAMINATION: u8 = 14;
    pub const GENERATORS_ACTIVATED: u8 = 15;
    pub const ALL_GENERATORS_ENGAGED: u8 = 16;
    pub const OVERCHARGE_IN: u8 = 17;
    pub const OPERATIONAL_MODE: u8 = 18;
    pub const TERMINATED_BY_MARSHMALLOW_MAN: u8 = 27;
    pub const NTF_MINIWAVE_ENTRANCE: u8 = 28;
    pub const CHAOS_ENTRANCE: u8 = 29;
    pub const CHAOS_MINIWAVE_ENTRANCE: u8 = 30;
    pub const EMERGENCY_GENERATOR_START: u8 = 32;
    pub const EMERGENCY_GENERATOR_ENGAGED: u8 = 33;
    pub const CUSTOM: u8 = 254;
}

/// SubtitlePart: the type and its optional string arguments (`null` when empty).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Part {
    pub kind: u8,
    pub data: Vec<Option<String>>,
}
impl Part {
    pub fn new(kind: u8) -> Self {
        Self { kind, data: Vec::new() }
    }
    pub fn with(kind: u8, arg: impl Into<String>) -> Self {
        Self { kind, data: vec![Some(arg.into())] }
    }
}

/// SubtitleMessageExtensions.WriteSubtitleMessage.
pub(crate) fn write_subtitles(w: &mut NetworkWriter, parts: &[Part]) {
    w.write_u8(parts.len() as u8);
    for part in parts {
        w.write_u8(part.data.len() as u8);
        for arg in &part.data {
            w.write_string(arg.as_deref()).expect("subtitle argument");
        }
        w.write_u8(part.kind);
    }
}

/// CassieTtsPayload.SubtitleMode.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Subtitles {
    None,
    Automatic,
    Custom(Option<String>),
    FromTranslation(Vec<Part>),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Payload {
    pub content: String,
    pub subtitles: Subtitles,
    pub background: bool,
}
impl Payload {
    /// `new CassieTtsPayload(text, autoGenerateSubtitles, playBackground)`.
    pub fn text(content: impl Into<String>, auto_subtitles: bool, background: bool) -> Self {
        Self {
            content: content.into(),
            subtitles: if auto_subtitles { Subtitles::Automatic } else { Subtitles::None },
            background,
        }
    }
    /// `new CassieTtsPayload(text, customSubtitles, playBackground)`.
    pub fn custom(content: impl Into<String>, subtitle: Option<String>, background: bool) -> Self {
        Self { content: content.into(), subtitles: Subtitles::Custom(subtitle), background }
    }
    /// `new CassieTtsPayload(text, params SubtitlePart[])`.
    pub fn translated(content: impl Into<String>, parts: Vec<Part>) -> Self {
        Self { content: content.into(), subtitles: Subtitles::FromTranslation(parts), background: true }
    }
    /// CassieTtsPayload.WriteSelf, prefixed with the message id.
    pub fn message(&self) -> NetworkWriter {
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id(MESSAGE) });
        w.write_string(Some(&self.content)).expect("CASSIE text");
        let mode = match self.subtitles {
            Subtitles::None => 0,
            Subtitles::Automatic => 1,
            Subtitles::Custom(_) => 2,
            Subtitles::FromTranslation(_) => 3,
        };
        w.write_u8(mode + if self.background { 127 } else { 0 });
        match &self.subtitles {
            Subtitles::Custom(s) => w.write_string(s.as_deref()).expect("CASSIE subtitle"),
            Subtitles::FromTranslation(parts) => write_subtitles(&mut w, parts),
            _ => {}
        }
        w
    }
}

/// Termination victims are collected until the announcement starts.
#[derive(Clone, Debug)]
pub(crate) struct Termination {
    pub victims: Vec<Role>,
    pub tts: String,
    pub subtitles: Vec<Part>,
    pub remaining_wait: f32,
}

#[derive(Clone, Debug)]
pub(crate) enum Variant {
    Normal,
    Termination(Termination),
    /// CassieWaveAnnouncement.Wave: NTF, Chaos and their mini waves.
    Wave(usize),
    /// Cassie079RecontainAnnouncement: the remaining 3 s delay.
    Recontain079(f32),
}

#[derive(Clone, Debug)]
pub(crate) struct Announcement {
    pub payload: Payload,
    pub priority: f32,
    pub glitch_scale: f32,
    pub variant: Variant,
    /// Whether the plugins had their say about it.
    pub shown: bool,
}
impl Announcement {
    pub fn new(payload: Payload, priority: f32, glitch_scale: f32) -> Self {
        Self { payload, priority, glitch_scale, variant: Variant::Normal, shown: false }
    }
    /// CassieAnnouncement.PostAnnouncementCooldown.
    fn cooldown(&self) -> f32 {
        if self.payload.background { 3.1 } else { 1. }
    }
}

#[derive(Default)]
pub(crate) struct Dispatcher {
    pub queue: Vec<Announcement>,
    pub current: Option<Announcement>,
    pub finish_time: f64,
    pub next_time: f64,
}

// ---------------------------------------------------------------- line database

#[derive(Clone, Copy, Debug)]
pub(crate) struct Line {
    pub duration: f32,
}

pub(crate) fn database() -> &'static (Vec<String>, HashMap<String, Line>) {
    static DB: OnceLock<(Vec<String>, HashMap<String, Line>)> = OnceLock::new();
    DB.get_or_init(|| {
        let raw: Vec<(String, f32, u8)> =
            serde_json::from_str(include_str!("../../../data/cassie.json")).expect("cassie.json");
        let mut names = Vec::with_capacity(raw.len());
        let mut map = HashMap::with_capacity_and_hasher(raw.len(), Default::default());
        // The third column is CassieClipCategory (Word, Glitch, Other).
        for (name, duration, _category) in raw {
            names.push(name.clone());
            map.entry(name).or_insert(Line { duration });
        }
        (names, map)
    })
}
/// Whether the voice can say a word, in capital letters.
pub(crate) fn knows(word: &str) -> bool {
    line(word).is_some() || find_suffix(word).is_some() || parse_number(word).is_some()
}
fn line(word: &str) -> Option<Line> {
    database().1.get(word).copied()
}

/// CassiePlaybackModifiers (volume does not change timing).
#[derive(Clone, Copy, Default, Debug)]
struct Modifiers {
    pitch: Option<f32>,
    start_time: Option<f32>,
    max_duration: Option<f32>,
    sleep: Option<f32>,
    spacing: Option<f32>,
    /// CassieStutterSettings.DurationCost.
    stutter: Option<f64>,
}
impl Modifiers {
    fn time_until_next_word(&self, line: Line) -> f64 {
        if let Some(s) = self.spacing {
            return s.into();
        }
        let mut t = f64::from(line.duration);
        if let Some(p) = self.pitch {
            t /= f64::from(p);
        }
        if let Some(s) = self.start_time {
            t -= f64::from(s);
        }
        if let Some(m) = self.max_duration {
            t = t.min(m.into());
        }
        if let Some(s) = self.stutter {
            t += s;
        }
        if let Some(s) = self.sleep {
            t += f64::from(s);
        }
        t
    }
    fn reset_single_use(&mut self) {
        self.start_time = None;
        self.max_duration = None;
        self.spacing = None;
        self.stutter = None;
    }
}

/// .NET `float.TryParse(NumberStyles.Float, InvariantCulture)`.
pub(crate) fn parse_float(s: &str) -> Option<f32> {
    let t = s.trim();
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b)) {
        return None;
    }
    t.parse().ok()
}

/// .NET `double.TryParse(NumberStyles.Integer | AllowDecimalPoint, InvariantCulture)`.
fn parse_number(s: &str) -> Option<f64> {
    let t = s.trim();
    let body = t.strip_prefix(['-', '+']).unwrap_or(t);
    let digits = body.bytes().filter(u8::is_ascii_digit).count();
    let points = body.bytes().filter(|&b| b == b'.').count();
    if digits == 0 || points > 1 || digits + points != body.len() {
        return None;
    }
    let normalized = if body.starts_with('.') { format!("0{body}") } else { body.to_owned() };
    let normalized = normalized.strip_suffix('.').unwrap_or(&normalized).to_owned();
    let v: f64 = normalized.parse().ok()?;
    Some(if t.starts_with('-') { -v } else { v })
}

/// ModifierInterpreter.TryMatchPrefix: the parsed numeric parts, or None.
fn match_prefix(prefix: &str, min_parts: usize, word: &[char]) -> Option<Vec<f32>> {
    let prefix: Vec<char> = prefix.chars().collect();
    let mut parts = Vec::new();
    let mut prev: Option<usize> = None;
    let flush = |prev: Option<usize>, cur: usize, parts: &mut Vec<f32>| {
        if let Some(p) = prev {
            let s: String = word[p + 1..cur].iter().collect();
            if let Some(v) = parse_float(&s) {
                parts.push(v);
            }
        }
    };
    for i in 1..word.len() {
        if i <= prefix.len() && prefix[i - 1] != word[i] {
            return None;
        }
        if word[i] == '_' {
            flush(prev, i, &mut parts);
            prev = Some(i);
        }
    }
    flush(prev, word.len(), &mut parts);
    (parts.len() >= min_parts).then_some(parts)
}

fn parse_modifier(word: &str, m: &mut Modifiers) -> bool {
    let chars: Vec<char> = word.chars().collect();
    if chars.first() != Some(&'$') {
        return false;
    }
    if let Some(p) = match_prefix("PITCH", 1, &chars) {
        m.pitch = Some(p[0].clamp(0.01, 15.));
    } else if match_prefix("VOL", 1, &chars).is_some() {
        // Volume only changes loudness.
    } else if let Some(p) = match_prefix("STARTT", 1, &chars) {
        m.start_time = Some(p[0].max(0.));
    } else if let Some(p) = match_prefix("MAXDUR", 1, &chars) {
        m.max_duration = Some(p[0].max(0.));
    } else if let Some(p) = match_prefix("SLEEP", 1, &chars) {
        m.sleep = Some(p[0].max(0.));
    } else if let Some(p) = match_prefix("SPAC", 1, &chars) {
        m.spacing = Some(p[0].max(0.));
    } else if let Some(p) = match_prefix("STUTT", 3, &chars) {
        let repeated = p[1].max(0.);
        let repetitions = (p[2].round_ties_even() as i32).max(1);
        m.stutter = Some(f64::from(repeated * repetitions as f32));
    } else {
        return false;
    }
    true
}

fn strip(word: &str, n: usize) -> &str {
    &word[..word.len() - n]
}

/// SuffixInterpreterBase.TryFindLemma for each subclass, then the suffix line.
fn find_suffix(word: &str) -> Option<(Line, &'static str, f32, f32)> {
    let db = |w: &str| line(w).map(|l| (l, w.to_owned()));
    let len = word.chars().count();
    // PastTenseInterpreter.
    let past = || -> Option<(Line, String)> {
        if word.ends_with("ED") {
            if let Some(l) = db(strip(word, 2)) {
                return Some(l);
            }
            if len > 3 {
                if let Some(l) = db(strip(word, 3)) {
                    return Some(l);
                }
            }
        }
        if word.ends_with('D') {
            if let Some(l) = db(strip(word, 1)) {
                return Some(l);
            }
        }
        if word.ends_with("IED") {
            if let Some(l) = db(&format!("{}Y", strip(word, 3))) {
                return Some(l);
            }
        }
        None
    };
    if let Some((l, api)) = past() {
        let (suffix, space, cut) = if api.ends_with('T') || api.ends_with('D') {
            ("_SUFFIX_PAST_ID", -0.065, 0.075)
        } else if api.ends_with("SH") || api.ends_with("CH") || api.ends_with("SS") {
            ("_SUFFIX_PAST_T", 0., 0.)
        } else if !api.ends_with(['P', 'K', 'F', 'S', 'X']) {
            ("_SUFFIX_PAST_D", 0., 0.)
        } else {
            ("_SUFFIX_PAST_T", 0., 0.)
        };
        return Some((l, suffix, space, cut));
    }
    // ContinuousInterpreter.
    if len > 3 && word.ends_with("ING") {
        let stem = strip(word, 3);
        let found = db(stem)
            .or_else(|| {
                let b = stem.as_bytes();
                (b.len() >= 2 && b[b.len() - 1] == b[b.len() - 2])
                    .then(|| db(strip(stem, 1)))
                    .flatten()
            })
            .or_else(|| db(&format!("{stem}E")));
        if let Some((l, _)) = found {
            return Some((l, "_SUFFIX_ING", -0.08, 0.08));
        }
    }
    // PluralInterpreter (lowercase suffixes, as in the original).
    let plural = || -> Option<(Line, String)> {
        if word.ends_with("ies") {
            if let Some(l) = db(&format!("{}y", strip(word, 3))) {
                return Some(l);
            }
        }
        if word.ends_with("es") {
            if let Some(l) = db(strip(word, 2)) {
                return Some(l);
            }
        }
        if word.ends_with('s') {
            if let Some(l) = db(strip(word, 1)) {
                return Some(l);
            }
        }
        None
    };
    if let Some((l, api)) = plural() {
        let syllabic = api.ends_with(['s', 'x', 'z'])
            || ["ss", "sh", "ch", "ge", "ce", "dge"].iter().any(|s| api.ends_with(s));
        let suffix = if syllabic { "_suffix_plural_syllabic" } else { "_suffix_plural_regular" };
        return Some((l, suffix, 0., 0.));
    }
    // DegreeInterpreter.
    if len > 3 {
        for (suffix, y_suffix) in [("ER", "IER"), ("EST", "IEST")] {
            if !word.ends_with(suffix) {
                continue;
            }
            let mut found = None;
            if word.ends_with(y_suffix) && word.len() > y_suffix.len() {
                found = db(&format!("{}Y", strip(word, y_suffix.len())));
            }
            let stem = strip(word, suffix.len());
            if found.is_none() && stem.len() >= 2 {
                let b = stem.as_bytes();
                if b[b.len() - 1] == b[b.len() - 2] {
                    found = db(strip(stem, 1));
                }
            }
            if found.is_none() {
                found = db(strip(word, suffix.len() - 1));
            }
            if found.is_none() {
                found = db(stem);
            }
            if let Some((l, _)) = found {
                let name = if word.ends_with("EST") { "_SUFFIX_EST" } else { "_SUFFIX_ER" };
                return Some((l, name, -0.08, 0.06));
            }
            // TryFindLemmaForDegree returns false and the next suffix is tried.
        }
    }
    None
}

/// NumberInterpreter: the CASSIE lines spoken for one number token.
fn number_lines(word: &str, value: f64) -> Vec<String> {
    const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    const TEENS: [&str; 9] = ["11", "12", "13", "14", "15", "16", "17", "18", "19"];
    const TENS: [&str; 10] = ["", "10", "20", "30", "40", "50", "60", "70", "80", "90"];
    const SCALES: [&str; 5] = ["HUNDRED", "THOUSAND", "MILLION", "BILLION", "TRILLION"];
    let mut out: Vec<String> = Vec::new();
    let mut v = value;
    if v < 0. {
        out.push("NEGATIVE".into());
        v = -v;
    }
    let big = v > 999999999999.999;
    if !big {
        let mut n = v as i64;
        if n == 0 {
            out.push(DIGITS[0].into());
        } else {
            let mut groups = [0usize; 5];
            let mut count = 0;
            while n > 0 && count < groups.len() {
                groups[count] = (n % 1000) as usize;
                n /= 1000;
                count += 1;
            }
            for scale in (0..count).rev() {
                let g = groups[scale];
                if g == 0 {
                    continue;
                }
                let (h, r) = (g / 100, g % 100);
                if h > 0 {
                    out.push(DIGITS[h].into());
                    out.push(SCALES[0].into());
                }
                match r {
                    0 => {}
                    11..=19 => out.push(TEENS[r - 11].into()),
                    10 | 20.. => {
                        out.push(TENS[r / 10].into());
                        if r % 10 != 0 {
                            out.push(DIGITS[r % 10].into());
                        }
                    }
                    _ => out.push(DIGITS[r].into()),
                }
                if scale > 0 {
                    out.push(SCALES[scale].into());
                }
            }
        }
    }
    let mut point = false;
    for c in word.chars() {
        if c == '.' {
            point = true;
            out.push("POINT".into());
        } else if (point || big) && c.is_ascii_digit() {
            out.push(c.to_string());
        }
    }
    out
}

/// CassieTtsAnnouncer.TryPlay's `totalDuration` for already uppercased content.
pub(crate) fn duration(payload: &Payload) -> f64 {
    let mut total = if payload.background { 2.5 } else { 0. };
    let mut m = Modifiers::default();
    for word in payload.content.split(' ') {
        // LookupWordInterpreter.
        let mut found = line(word).map(|l| (l, false));
        if found.is_none() && word.ends_with(['.', ',']) {
            found = line(strip(word, 1)).map(|l| (l, true));
        }
        if let Some((l, period)) = found {
            total += m.time_until_next_word(l);
            m.reset_single_use();
            if period {
                if let Some(dot) = line(".") {
                    total += m.time_until_next_word(dot);
                }
            }
            continue;
        }
        if parse_modifier(word, &mut m) {
            continue;
        }
        if let Some(v) = parse_number(word) {
            for name in number_lines(word, v) {
                if let Some(l) = line(&name) {
                    total += m.time_until_next_word(l);
                }
            }
            m.reset_single_use();
            continue;
        }
        if let Some((lemma, suffix, space, cut)) = find_suffix(word) {
            let Some(suffix_line) = line(suffix) else { continue };
            let spacing = m.time_until_next_word(lemma) + f64::from(space);
            let _ = cut; // MaxDuration only clips the audio of the lemma.
            total += spacing as f32 as f64;
            total += m.time_until_next_word(suffix_line);
            m.reset_single_use();
        }
    }
    total
}

/// CassieGlitchifier.Glitchify with the shared Unity random stream.
pub(crate) fn glitchify(original: &str, scale: f32) -> String {
    if scale <= 0. {
        return original.to_owned();
    }
    let mut rng = crate::unity_random::stream();
    let glitch = rng.float(0.1, 0.14) * scale;
    let stutter = rng.float(0.07, 0.09) * scale;
    if glitch <= 0. || stutter <= 0. {
        return original.to_owned();
    }
    let words: Vec<&str> = original.split(' ').collect();
    let mut out = String::with_capacity(original.len() * 2);
    for (i, word) in words.iter().enumerate() {
        out.push_str(word);
        out.push(' ');
        if i < words.len() - 1 {
            if rng.value() < glitch {
                out.push_str(&format!(".G{} ", rng.int(1, 7)));
            }
            if rng.value() < stutter {
                let start = rng.value() * 0.7;
                let reps = rng.int(2, 6);
                out.push_str(&format!("$STUTTER_{start}_0.13_{reps} "));
            }
        }
    }
    out
}

/// CassieScpTerminationAnnouncement.ConvertSCP for a role name.
pub(crate) fn convert_scp(role_name: &str) -> (String, String) {
    let parts: Vec<&str> = role_name.split('-').collect();
    if parts.len() < 2 {
        return ("404".into(), "4 0 4".into());
    }
    let without = parts[1].to_owned();
    let with = without.chars().flat_map(|c| [c, ' ']).collect();
    (without, with)
}

/// NineTailedFoxNamingRule.TranslateToCassie.
pub(crate) fn translate_unit(name: Option<&str>) -> String {
    match name.and_then(|n| n.split_once('-')) {
        Some((nato, rest)) if !nato.is_empty() => {
            let number = rest.split('-').next().unwrap_or(rest);
            format!("NATO_{} {number}", &nato[..1])
        }
        _ => "ERROR".into(),
    }
}

/// NineTailedFoxNamingRule.PossibleCodes.
pub(crate) const NATO: [&str; 26] = [
    "ALPHA", "BRAVO", "CHARLIE", "DELTA", "ECHO", "FOXTROT", "GOLF", "HOTEL", "INDIA", "JULIETT",
    "KILO", "LIMA", "MIKE", "NOVEMBER", "OSCAR", "PAPA", "QUEBEC", "ROMEO", "SIERRA", "TANGO",
    "UNIFORM", "VICTOR", "WHISKEY", "XRAY", "YANKEE", "ZULU",
];

/// DamageHandlerBase.CassieAnnouncement.Default.
fn unspecified() -> (String, Vec<Part>) {
    (
        "SUCCESSFULLY TERMINATED . TERMINATION CAUSE UNSPECIFIED".into(),
        vec![Part::new(subtitle::TERMINATION_CAUSE_UNSPECIFIED)],
    )
}

impl World {
    /// CassieAnnouncementDispatcher.AddToQueue.
    pub(crate) fn cassie_queue(&mut self, announcement: Announcement) {
        self.cassie.queue.push(announcement);
    }

    /// CassieAnnouncementDispatcher.ClearAll.
    pub(crate) fn cassie_clear(&mut self, srv: &mut Server) {
        self.cassie.queue.clear();
        if self.cassie.current.take().is_some() {
            self.cassie.finish_time = 0.;
            self.cassie.next_time = 0.;
        }
        let clear = Payload::custom("", Some(String::new()), false);
        self.send_authenticated(srv, &clear.message());
    }

    /// Shows the plugins what is new in the queue. Deaths of SCPs have an event of their own.
    fn show_announcements(&mut self, srv: &mut Server) {
        let mut i = 0;
        while let Some(a) = self.cassie.queue.get_mut(i) {
            if std::mem::replace(&mut a.shown, true) {
                i += 1;
                continue;
            }
            let text = a.payload.content.clone();
            let subtitles = match &a.payload.subtitles {
                Subtitles::Custom(own) => own.clone(),
                _ => None,
            };
            // The end of SCP-079 waits for its announcement.
            let needed = matches!(a.variant, Variant::Recontain079(_));
            let asked = ask!(self, srv, CassieQueuing { text, subtitles: subtitles.clone() });
            let Some(a) = self.cassie.queue.get_mut(i) else { return };
            match asked {
                Some(asked) => {
                    a.payload.content = crate::plugins::fit(&asked.text).to_owned();
                    if asked.subtitles != subtitles {
                        a.payload.subtitles = Subtitles::Custom(asked.subtitles.map(|s| crate::plugins::fit(&s).to_owned()));
                    }
                    tell!(self, srv, CassieQueued { text: asked.text });
                }
                None if needed => a.payload = Payload::custom("", Some(String::new()), false),
                None => {
                    self.cassie.queue.remove(i);
                    continue;
                }
            }
            i += 1;
        }
    }

    /// CassieAnnouncementDispatcher.UpdateQueue, every frame.
    pub(crate) fn update_cassie(&mut self, srv: &mut Server, dt: f32) {
        self.show_announcements(srv);
        let now = srv.local_time();
        let mut best: Option<(usize, f32)> = None;
        for (i, a) in self.cassie.queue.iter_mut().enumerate() {
            match &mut a.variant {
                Variant::Termination(t) if t.remaining_wait > 0. => t.remaining_wait -= dt,
                Variant::Recontain079(delay) => *delay -= dt,
                _ => {}
            }
            // ReadyToPlay is not consulted by UpdateQueue.
            if best.is_none_or(|(_, p)| a.priority > p) {
                best = Some((i, a.priority));
            }
        }
        if now < self.cassie.next_time {
            if now >= self.cassie.finish_time {
                if let Some(finished) = self.cassie.current.take() {
                    self.cassie_finished(srv, finished);
                }
            }
        } else if let Some((i, _)) = best {
            let a = self.cassie.queue.remove(i);
            self.cassie_play(srv, a, now);
        }
    }

    /// HumanRole.UnitName of a footprint's UnitNameId.
    pub(crate) fn unit_name(&self, unit: u8) -> Option<String> {
        let [nato, number] = *self.waves.units().get(usize::from(unit))?;
        Some(format!("{}-{number:02}", NATO.get(usize::from(nato))?))
    }

    /// CassieAnnouncementDispatcher.PlayNewAnnouncement.
    fn cassie_play(&mut self, srv: &mut Server, mut a: Announcement, now: f64) {
        // CurrentAnnouncement is overwritten without OnFinishedPlaying, as in the
        // original, when a frame skips the whole post-announcement cooldown.
        // CassieScpTerminationAnnouncement.OnStartedPlaying builds the payload.
        if let Variant::Termination(t) = &a.variant {
            let mut text = String::new();
            let mut parts = Vec::new();
            for (i, &role) in t.victims.iter().enumerate() {
                let (without, with) = convert_scp(&crate::join::role_name(role));
                text.push_str(if i == 0 { "SCP " } else { ". SCP " });
                text.push_str(&with);
                parts.push(Part::with(subtitle::SCP, without));
            }
            text.push_str(&t.tts);
            parts.extend(t.subtitles.iter().cloned());
            a.payload = Payload::translated(text, parts);
        }
        // CassieAnnouncement.OnStartedPlaying.
        let scale = a.glitch_scale * if self.warhead.detonated { 2. } else { 1. };
        a.payload.content = crate::plugins::fit(&glitchify(&a.payload.content, scale).to_uppercase()).to_owned();
        let total = duration(&a.payload);
        self.cassie.finish_time = now + total;
        self.cassie.next_time = self.cassie.finish_time + f64::from(a.cooldown());
        self.send_authenticated(srv, &a.payload.message());
        let text = a.payload.content.clone();
        self.cassie.current = Some(a);
        tell!(self, srv, CassiePlaying { text });
    }

    fn cassie_finished(&mut self, srv: &mut Server, a: Announcement) {
        match a.variant {
            Variant::Wave(index) => {
                let ntf = index % 2 == 0;
                self.scp127_wave_announced(srv, if ntf { Faction::FoundationStaff } else { Faction::FoundationEnemy });
                if ntf {
                    self.foxes_ntf_announced(srv);
                }
            }
            Variant::Termination(t) => {
                if let Some(&victim) = t.victims.first() {
                    self.scp127_termination_announced(srv, victim);
                }
                self.foxes_termination_announced(srv);
            }
            Variant::Normal => {}
            Variant::Recontain079(_) => self.begin_overcharge(srv),
        }
        tell!(self, srv, CassieFinished {});
    }

    /// CassieCommand, CassieSilentCommand, CassieAdvancedCommand, CassieWordsCommand
    /// and CassieClear.
    pub(crate) fn cassie_command(
        &mut self,
        srv: &mut Server,
        canonical: &str,
        name: &str,
        args: &[&str],
    ) -> Result<String, String> {
        // RAUtils.FormatArguments keeps a trailing space after every argument.
        let format = |args: &[&str]| args.iter().map(|a| format!("{a} ")).collect::<String>();
        match canonical {
            "cassie" | "cassie_silent" => {
                if args.is_empty() {
                    return Err(format!(
                        "To execute this command provide at least 1 argument!\nUsage: {name} message"
                    ));
                }
                let text = format(args).to_uppercase();
                let silent = canonical == "cassie_silent";
                self.cassie_queue(Announcement::new(Payload::text(text, true, !silent), 0., 0.));
                Ok(if silent { "Silent announcement sent!" } else { "Announcement sent!" }.into())
            }
            "cassieadvanced" => {
                // Enum.TryParse<SubtitleMode>(ignoreCase) also accepts the numeric value.
                let mode = args.first().and_then(|a| {
                    let a = a.trim();
                    match a.to_ascii_lowercase().as_str() {
                        "none" => Some(0),
                        "automatic" => Some(1),
                        "custom" => Some(2),
                        _ => a.parse::<i32>().ok(),
                    }
                });
                let Some(mode @ 0..=2) = mode else {
                    return Err("First argument should specify one of the following subtitle modes: None, Automatic, Custom".into());
                };
                let background = match args.get(1).map(|a| a.trim().to_ascii_lowercase()) {
                    Some(b) if b == "true" => true,
                    Some(b) if b == "false" => false,
                    _ => return Err("Second argument should be a bool specifying if background noises should play.".into()),
                };
                if args.len() < 3 {
                    return Err("Announcement is empty".into());
                }
                if mode == 2 {
                    let Ok(count) = args[2].trim().parse::<i32>() else {
                        return Err("For custom subtitles, the third argument should represent the number of words to be used as the custom subtitle content.".into());
                    };
                    if args.len() < 4 {
                        return Err("Announcement is empty".into());
                    }
                    // ArraySegment.Slice throws for a count past the arguments.
                    let count = usize::try_from(count)
                        .ok()
                        .filter(|&c| 3 + c <= args.len())
                        .ok_or("Command execution failed! Error: System.ArgumentOutOfRangeException")?;
                    let subtitle = format(&args[3..3 + count]);
                    let text = format(&args[3 + count..]).to_uppercase();
                    self.cassie_queue(Announcement::new(Payload::custom(text, Some(subtitle), background), 0., 0.));
                } else {
                    let text = format(&args[2..]).to_uppercase();
                    self.cassie_queue(Announcement::new(Payload::text(text, mode == 1, background), 0., 0.));
                }
                Ok("Announcement sent!".into())
            }
            "cassiewords" => {
                let names = &database().0;
                let words: Vec<&str> = match args.first() {
                    Some(pattern) => {
                        let re = regex::RegexBuilder::new(pattern)
                            .case_insensitive(true)
                            .build()
                            .map_err(|e| format!("Command execution failed! Error: {e}"))?;
                        names.iter().filter(|n| re.is_match(n)).map(String::as_str).collect()
                    }
                    None => names.iter().map(String::as_str).collect(),
                };
                Ok(format!("CASSIE words: {}", words.join(" ")))
            }
            _ => {
                self.cassie_clear(srv);
                Ok("Cleared Cassie word queue!".into())
            }
        }
    }

    /// DamageHandlerBase.CassieDeathAnnouncement; `None` for a null/empty announcement.
    pub(crate) fn cassie_death_announcement(&self, h: &DamageHandler) -> Option<(String, Vec<Part>)> {
        use subtitle::*;
        let (text, parts) = match &h.kind {
            Kind::Warhead => ("SUCCESSFULLY TERMINATED BY ALPHA WARHEAD".into(), vec![Part::new(TERMINATED_BY_WARHEAD)]),
            Kind::Tesla { .. } => (
                "SUCCESSFULLY TERMINATED BY AUTOMATIC SECURITY SYSTEM".into(),
                vec![Part::new(TERMINATED_BY_SECURITY_SYSTEM)],
            ),
            Kind::Marshmallow => ("TERMINATED BY MARSHMALLOW MAN".into(), vec![Part::new(TERMINATED_BY_MARSHMALLOW_MAN)]),
            Kind::Universal(t) if *t == crate::damage::translations::DECONTAMINATION => (
                "LOST IN DECONTAMINATION SEQUENCE".into(),
                vec![Part::new(LOST_IN_DECONTAMINATION)],
            ),
            Kind::Universal(_) => unspecified(),
            // CustomReasonDamageHandler keeps an empty/null announcement; SCP-956 returns null.
            Kind::CustomReason(_) | Kind::Silent | Kind::Scp956 { .. } => return None,
            // ScpDamageHandler and its subclasses, and Scp3114DamageHandler, return an empty one.
            Kind::Scp(_) | Kind::Scp049(_) | Kind::Scp096(_) | Kind::Scp3114 { .. } => return None,
            _ => self.attacker_announcement(h),
        };
        (!text.is_empty()).then_some((text, parts))
    }

    /// AttackerDamageHandler.CassieDeathAnnouncement.
    fn attacker_announcement(&self, h: &DamageHandler) -> (String, Vec<Part>) {
        use subtitle::*;
        let a = &h.attacker;
        if !a.is_set || matches!(a.role, Role::None | Role::CustomRole) {
            return unspecified();
        }
        match a.role.team() {
            Team::ClassD => ("CONTAINEDSUCCESSFULLY BY CLASSD PERSONNEL".into(), vec![Part::new(CONTAINED_BY_CLASS_D)]),
            Team::ChaosInsurgency => ("CONTAINEDSUCCESSFULLY BY CHAOSINSURGENCY".into(), vec![Part::new(CONTAINED_BY_CHAOS)]),
            Team::Scientists => ("CONTAINEDSUCCESSFULLY BY SCIENCE PERSONNEL".into(), vec![Part::new(CONTAINED_BY_SCIENTIST)]),
            Team::FoundationForces => {
                let name = self.unit_name(a.unit);
                let text = translate_unit(name.as_deref());
                (
                    format!("CONTAINEDSUCCESSFULLY CONTAINMENTUNIT {text}"),
                    vec![Part { kind: CONTAIN_UNIT, data: vec![name] }],
                )
            }
            Team::Scps | Team::Flamingos => {
                let (without, with) = convert_scp(&crate::join::role_name(a.role));
                (format!("TERMINATED BY SCP {with}"), vec![Part::with(TERMINATED_BY_SCP, without)])
            }
            _ => unspecified(),
        }
    }

    /// CassieScpTerminationAnnouncement.AnnounceScpTermination (PlayerStats.OnAnyPlayerDied).
    pub(crate) fn cassie_scp_termination(&mut self, srv: &mut Server, id: u32, h: &DamageHandler) {
        let Some(role) = self.current_role(id).map(|r| r.role) else { return };
        let is_scp = role.team() == Team::Scps && !matches!(role, Role::Scp0492 | Role::ZombieFlamingo);
        let flamingo = |r: Role| match r.team() {
            Team::Flamingos => true,
            Team::FoundationForces => r == Role::NtfFlamingo,
            Team::ChaosInsurgency => r == Role::ChaosFlamingo,
            _ => false,
        };
        if !is_scp {
            let flamingos = self
                .hub_ids()
                .into_iter()
                .filter(|&h| self.current_role(h).is_some_and(|r| flamingo(r.role)))
                .count();
            if !flamingo(role) || flamingos > 1 {
                return;
            }
        }
        let Some((tts, subtitles)) = self.cassie_death_announcement(h) else { return };
        if !allowed!(self, srv, ScpTerminationAnnouncing { player: Player(id), role }) {
            return;
        }
        for a in &mut self.cassie.queue {
            if let Variant::Termination(t) = &mut a.variant {
                if t.tts == tts && t.subtitles == subtitles {
                    t.victims.push(role);
                    t.remaining_wait = 1.;
                    return;
                }
            }
        }
        self.cassie_queue(Announcement {
            payload: Payload::text("", true, true),
            priority: -1.,
            glitch_scale: 1.,
            variant: Variant::Termination(Termination { victims: vec![role], tts, subtitles, remaining_wait: 1. }),
            shown: true,
        });
    }

    /// WaveAnnouncementBase.PlayAnnouncement for wave `index`
    /// (0 NTF, 1 Chaos, 2 NTF miniwave, 3 Chaos miniwave).
    pub(crate) fn cassie_wave(&mut self, index: usize, spawned: usize, unit: Option<String>) {
        use subtitle::*;
        let scps = self
            .hub_ids()
            .into_iter()
            .filter(|&h| {
                self.current_role(h)
                    .is_some_and(|r| r.role.team() == Team::Scps && !matches!(r.role, Role::Scp0492 | Role::ZombieFlamingo))
            })
            .count();
        let remaining = |text: &mut String, parts: &mut Vec<Part>| {
            if scps == 0 {
                text.push_str("NOSCPSLEFT");
                parts.push(Part::new(THREAT_REMAINS));
            } else {
                text.push_str(&format!("AWAITINGRECONTAINMENT {scps}"));
                if scps == 1 {
                    text.push_str(" SCPSUBJECT");
                    parts.push(Part::new(AWAIT_CONTAIN_SINGLE));
                } else {
                    text.push_str(" SCPSUBJECTS");
                    parts.push(Part::with(AWAIT_CONTAIN_PLURAL, scps.to_string()));
                }
            }
        };
        let mut text = String::new();
        let mut parts = Vec::new();
        match index {
            0 => {
                // NtfWaveAnnouncement: without a generated name the rule still exists,
                // so LastGeneratedName may be null.
                let cassie = translate_unit(unit.as_deref());
                parts.push(Part { kind: NTF_ENTRANCE, data: vec![unit.clone()] });
                if matches!(self.holiday, crate::Holiday::Christmas) {
                    text = format!("XMAS_EPSILON11 {cassie} XMAS_HASENTERED {scps} XMAS_SCPSUBJECTS");
                } else {
                    text = format!("MTFUNIT EPSILON 11 DESIGNATED {cassie} HASENTERED ALLREMAINING ");
                    remaining(&mut text, &mut parts);
                }
            }
            1 => {
                text = format!("ATTENTIONALLPERSONNEL . DETECTED {spawned} CHAOSINSURGENCY FORCES AT GATE A . LETHALFORCEAUTHORIZED");
                parts.push(Part::with(CHAOS_ENTRANCE, spawned.to_string()));
            }
            2 => {
                text.push_str("NINETAILEDFOXBACKUPUNIT HASENTERED ");
                parts.push(Part::new(NTF_MINIWAVE_ENTRANCE));
                remaining(&mut text, &mut parts);
            }
            _ => {
                text = format!("ACQUIRED {spawned} ADDITIONAL HOSTILEFORCES AT GATE A . DEFENSEMODULEUPDATED");
                parts.push(Part::with(CHAOS_MINIWAVE_ENTRANCE, spawned.to_string()));
            }
        }
        self.cassie_queue(Announcement {
            payload: Payload::translated(text, parts),
            priority: 0.,
            glitch_scale: 1.,
            variant: Variant::Wave(index),
            shown: false,
        });
    }
}

#[cfg(test)]
mod tests;
