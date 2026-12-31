//! HintDisplay.Show with the TranslationHints the server uses.
use crate::{inventory::ItemType, World};
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, NetworkWriter};

const MESSAGE: &str = "Hints.HintMessage";

/// HintParameterReaderWriter.HintParameterType with its payload.
enum Parameter {
    Ammo(ItemType),
    Category(u8),
    Byte(u8),
    PackedULong(u64),
    Scp330(i32),
}
impl Parameter {
    fn write(&self, w: &mut NetworkWriter) {
        match *self {
            Parameter::Ammo(kind) => {
                w.write_u8(2);
                w.write_i32(kind as i32);
            }
            Parameter::Category(category) => {
                w.write_u8(4);
                w.write_i32(category.into());
            }
            Parameter::Byte(value) => {
                w.write_u8(5);
                w.write_u8(value);
            }
            Parameter::PackedULong(value) => {
                w.write_u8(16);
                w.write_u64(value);
            }
            Parameter::Scp330(entry) => {
                w.write_u8(17);
                w.write_i32(entry);
            }
        }
    }
}

/// The TranslationHints of the search completors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Hint {
    AmmoFilled(ItemType, u16),
    AmmoFull(ItemType, u16),
    CategoryFilled(u8, u8),
    CategoryFull(u8, u8),
    /// Scp330SearchCompletor.ShowOverloadHint with a bag.
    CandiesFull(u8),
    ItemsFull(u8),
}

/// AlphaCurveHintEffect over an AnimationCurve whose tangents and weights are zero.
fn alpha_curve(w: &mut NetworkWriter, start: f32, duration: f32, keys: &[(f32, f32)]) {
    w.write_u8(1);
    w.write_f32(duration);
    w.write_f32(start);
    w.write_u8((keys.len() - 2) as u8);
    // Two flags per key: tangents and weights.
    for _ in 0..keys.len().div_ceil(4) {
        w.write_u8(0);
    }
    for (time, value) in keys {
        w.write_f32(*time);
        w.write_f32(*value);
    }
}
/// HintEffectPresets.TrailingPulseAlpha(0.5, 1, 0.5, 2, 0, count).
fn trailing_pulse(w: &mut NetworkWriter, count: usize) {
    let n = count * 2 + 1;
    let step = 1. / n as f32;
    let mut time = 0.;
    let mut keys = Vec::with_capacity(n + 1);
    for i in 0..n {
        keys.push((time, if i % 2 == 0 { 0.5 } else { 1. }));
        time += step;
    }
    keys.push((2., 0.5));
    alpha_curve(w, 0., 1., &keys);
}

fn message(hint: Hint) -> NetworkWriter {
    use Parameter::{Ammo, Byte, Category, PackedULong, Scp330};
    // HintTranslations, the pulse count and the parameters.
    let (translation, pulses, parameters) = match hint {
        Hint::AmmoFilled(kind, max) => (1, None, vec![Ammo(kind), PackedULong(max.into())]),
        Hint::AmmoFull(kind, max) => (2, Some(2), vec![Ammo(kind), PackedULong(max.into())]),
        Hint::CategoryFilled(category, max) => (3, None, vec![Category(category), Byte(max)]),
        Hint::CategoryFull(category, max) => (4, Some(2), vec![Category(category), Byte(max)]),
        Hint::CandiesFull(max) => (4, Some(2), vec![Scp330(0), Byte(max)]),
        Hint::ItemsFull(max) => (5, Some(3), vec![Byte(max)]),
    };
    let mut w = NetworkWriter::new();
    w.write_u16(const { message_id(MESSAGE) });
    // HintMessageTypes.TranslationHint, then DisplayableObject.DurationScalar.
    w.write_u8(2);
    w.write_f32(if pulses.is_some() { 2. } else { 1.5 });
    if let Some(count) = pulses {
        w.write_i32(1);
        trailing_pulse(&mut w, count);
    } else {
        // HintEffectPresets.FadeInAndOut(0.25).
        const FADE: f32 = (1. - 0.25) / 2.;
        w.write_i32(2);
        alpha_curve(&mut w, 0., FADE, &[(0., 0.), (1., 1.)]);
        alpha_curve(&mut w, 1. - FADE, FADE, &[(0., 1.), (1., 0.)]);
    }
    w.write_i32(parameters.len() as i32);
    for parameter in &parameters {
        parameter.write(&mut w);
    }
    w.write_u8(translation);
    w
}

/// A TextHint, whose text goes through string.Format with its parameters.
fn text_message(text: &str, seconds: f32) -> NetworkWriter {
    let mut w = NetworkWriter::new();
    w.write_u16(const { message_id(MESSAGE) });
    // HintMessageTypes.TextHint.
    w.write_u8(1);
    w.write_f32(seconds);
    w.write_i32(0);
    // One empty StringHintParameter: without any the client skips the formatting.
    w.write_i32(1);
    w.write_u8(0);
    let _ = w.write_string(Some(""));
    let _ = w.write_string(Some(&text.replace('{', "{{").replace('}', "}}")));
    w
}

impl World {
    /// Shows a text in the lower half of a player's screen.
    pub(crate) fn show_text(&self, srv: &mut Server, id: u32, text: &str, seconds: f32) {
        if let Some(s) = self.sessions.get(&id) {
            srv.send_bytes(s.conn, text_message(text, seconds).as_slice(), RELIABLE);
        }
    }
    /// HintDisplay.Show.
    pub(crate) fn show_hint(&self, srv: &mut Server, id: u32, hint: Hint) {
        // HintDisplay.SuppressedReceivers, while the kept items are collected.
        if self.inventory.collecting == Some(id) {
            return;
        }
        if let Some(s) = self.sessions.get(&id) {
            srv.send_bytes(s.conn, message(hint).as_slice(), RELIABLE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_keep_their_braces() {
        let bytes = text_message("{0} a", 3.);
        let bytes = &bytes.as_slice()[2..];
        assert_eq!(bytes[..5], [1, 0, 0, 0x40, 0x40]);
        assert_eq!(bytes[5..14], [0, 0, 0, 0, 1, 0, 0, 0, 0]);
        assert_eq!(bytes[14..], [1, 0, 8, 0, b'{', b'{', b'0', b'}', b'}', b' ', b'a']);
    }

    #[test]
    fn hints_carry_effects_parameters_and_translation() {
        let bytes = message(Hint::ItemsFull(8));
        let bytes = &bytes.as_slice()[2..];
        // Type, duration, one effect of eight keys, one byte parameter.
        assert_eq!(bytes.len(), 1 + 4 + 4 + (1 + 8 + 1 + 2 + 8 * 8) + 4 + 2 + 1);
        assert_eq!(bytes[1..5], 2f32.to_le_bytes());
        assert_eq!(bytes[9..10], [1]);
        assert_eq!(bytes[18..21], [6, 0, 0]);
        assert_eq!(bytes[bytes.len() - 7..], [1, 0, 0, 0, 5, 8, 5]);
        let fade = message(Hint::AmmoFilled(ItemType::Ammo9x19, 170));
        let fade = &fade.as_slice()[2..];
        assert_eq!(fade[1..5], 1.5f32.to_le_bytes());
        assert_eq!(fade[5..9], [2, 0, 0, 0]);
        assert_eq!(fade[fade.len() - 1], 1);
        assert_eq!(fade[fade.len() - 10..fade.len() - 1], [16, 170, 0, 0, 0, 0, 0, 0, 0]);
    }
}
