//! Weaver SyncVar order and serialized defaults from resources.assets, Player 6898.
use crate::world::Behaviour;
use sl_mirror::{
    sync::{self, ListOp},
    NetworkWriter, Result, WireWrite,
};

pub(crate) struct PlayerId(pub i32);
impl WireWrite for PlayerId {
    fn write_to(&self, w: &mut NetworkWriter) -> Result<()> {
        let mut n = self.0;
        while n >= 255 {
            w.write_u8(255);
            n -= 255;
        }
        w.write_u8(n as u8);
        Ok(())
    }
}
pub(crate) struct Item(pub i32, pub u16);
impl WireWrite for Item {
    fn write_to(&self, w: &mut NetworkWriter) -> Result<()> {
        w.write_i32(self.0);
        w.write_u16(self.1);
        Ok(())
    }
}

pub(crate) struct Text(pub Option<String>);
impl WireWrite for Text {
    fn write_to(&self, w: &mut NetworkWriter) -> Result<()> {
        w.write_string(self.0.as_deref())
    }
}
fn empty() -> Text {
    Text(Some(String::new()))
}

macro_rules! vars {
    ($(#[$meta:meta])* $name:ident { $($i:literal => $field:ident : $ty:ty = $default:expr),+ $(,)? }) => {
        $(#[$meta])*
        pub(crate) struct $name { $(pub $field: $ty),+ }
        impl Default for $name {
            fn default()->Self { Self { $($field:$default),+ } }
        }
        impl Behaviour for $name {
            fn serialize(&self,w:&mut NetworkWriter,initial:bool,dirty:u64)->Result<()>{
                sync::write_sync_vars(w,initial,0 $(| (1 << $i))+,dirty,|i,w|match i {
                    $($i=>self.$field.write_to(w),)+
                    _=>unreachable!(),
                })
            }
        }
    }
}
vars!(RoundStart {0=>timer:i16=-2,1=>timestamp:f64=0.});
vars!(Summary {0=>extra:i32=0,1=>targets:i32=0});
vars!(Decontamination {0=>text:Text=Text(None),1=>status:u8=0});
vars!(SqueakSpawner {0=>mouse:u8=0});
vars!(Warhead {0=>info:WarheadInfo=WarheadInfo::default(),1=>cooldown:f64=0.});
vars!(Alarm {0=>enabled:bool=false});
vars!(WarheadPanel {0=>enabled:bool=false});
vars!(Scp914Controller {0=>knob:u8=0});
vars!(BlastDoor {0=>open:bool=true});
vars!(Generator {0=>activation:f32=0.,1=>deactivation:f32=0.,2=>flags:u8=0,3=>remaining:i16=0});
vars!(Workstation {0=>status:u8=0});
vars!(Scp559Cake {0=>slices:u8=0,1=>spawned:bool=false,2=>pedestal:bool=false,3=>position:[f32;3]=[0.;3]});
vars!(#[derive(Clone, Copy)] Scp956Pinata {0=>spawned:bool=false,1=>position:[f32;3]=[0.;3],2=>rotation:f32=0.,3=>flying:bool=false,4=>carpincho:u8=0});
vars!(Snowpile {0=>position:[f32;3]=[0.;3],1=>rotation:[f32;4]=[0.;4],2=>uses:i32=0});
vars!(RoomLight {0=>enabled:bool=true,1=>color:[f32;4]=[0.;4],2=>intensity:f32=1.});
/// BaseLocker and the additional PedestalScpLocker SyncVar block.
#[derive(Default)]
pub(crate) struct LockerState {
    pub opened: u16,
    pub drawer: Option<bool>,
}
impl Behaviour for LockerState {
    fn serialize(&self, w: &mut NetworkWriter, initial: bool, dirty: u64) -> Result<()> {
        sync::write_sync_vars(w, initial, 1, dirty, |_, w| self.opened.write_to(w))?;
        if let Some(drawer) = self.drawer {
            sync::write_sync_vars(w, initial, 2, dirty, |_, w| drawer.write_to(w))?;
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct WarheadInfo {
    pub start: f64,
    pub scenario: u8,
    pub kind: crate::warhead::Scenario,
}
impl WireWrite for WarheadInfo {
    fn write_to(&self, w: &mut NetworkWriter) -> Result<()> {
        w.write_f64(self.start);
        if self.start != 0. {
            w.write_u8(self.scenario);
            w.write_u8(self.kind as u8);
        }
        Ok(())
    }
}
vars!(LastHuman {0=>position:TargetPosition=TargetPosition(None),1=>target:u32=0});
pub(crate) struct TargetPosition(Option<[f32; 3]>);
impl WireWrite for TargetPosition {
    fn write_to(&self, w: &mut NetworkWriter) -> Result<()> {
        w.write_bool(self.0.is_some());
        if let Some(pos) = self.0 {
            w.write_vector3(pos);
        }
        Ok(())
    }
}
vars!(ServerRoles {
    0=>text:Text=Text(None), 1=>color:Text=Text(None),
    2=>badge:Text=empty(), 3=>signature:Text=empty(), 4=>hidden:bool=false,
});
vars!(CharacterClassManager {
    0=>pastebin:Text=empty(), 1=>max_players:u16=0, 2=>started:bool=false,
});
vars!(NicknameSync {
    0=>range:f32=10., 1=>custom:Text=Text(None), 2=>areas:i32=-1,
    3=>nick:Text=Text(None), 4=>display:Text=Text(None),
});
vars!(PlayerAuthenticationManager {0=>user_id:Text=empty()});
vars!(EncryptedChannelManager {0=>random:Text=empty()});
vars!(QueryProcessor {0=>password:bool=false});
vars!(ServerTime {0=>seconds:i32=0});
vars!(ReferenceHub {0=>id:PlayerId=PlayerId(0)});
vars!(AspectRatioSync {0=>edge:f32=35.});
vars!(Inventory {
    0=>item:Item=Item(-1,0), 1=>stamina:f32=0., 2=>limit:f32=0.,
    3=>movement:f32=0., 4=>sprint:f32=0.,
});
vars!(SearchCoordinator {0=>distance:f32=3.});


/// StatusEffectBase components outside the IHolidayEffects, in Awake order.
pub(crate) const BASE_EFFECTS: usize = 61;
/// The IHolidayEffect components, numbered from BASE_EFFECTS in Awake order:
/// the base effect they follow, then whether TargetHolidays holds Christmas
/// and Halloween.
const HOLIDAY_EFFECTS: [(usize, bool, bool); 17] = [
    (38, true, true),   // MarshmallowEffect
    (42, true, false),  // BecomingFlamingo
    (45, true, false),  // Scp559Effect
    (45, true, false),  // Scp956Target
    (45, true, false),  // Snowed
    (49, false, true),  // SugarRush
    (49, false, true),  // Spicy
    (49, false, true),  // Prismatic
    (49, false, true),  // Metal
    (49, false, true),  // SugarHigh
    (49, true, true),   // SugarCrave
    (49, false, true),  // OrangeCandy
    (49, false, true),  // OrangeWitness
    (49, false, true),  // TraumatizedByEvil
    (49, false, true),  // WhiteCandy
    (49, false, true),  // SlowMetabolism
    (49, false, true),  // TemporaryBypass
];
/// IHolidayEffect.IsAvailable.
pub(crate) fn effect_available(index: usize, holiday: crate::Holiday) -> bool {
    let Some(&(_, christmas, halloween)) = index.checked_sub(BASE_EFFECTS).and_then(|i| HOLIDAY_EFFECTS.get(i)) else {
        return index < BASE_EFFECTS;
    };
    match holiday {
        crate::Holiday::None => false,
        crate::Holiday::Christmas => christmas,
        crate::Holiday::Halloween => halloween,
    }
}
/// Effects whose AllowEnabling only looks at SpawnProtected.
const PROTECTED_EFFECTS: [usize; 10] = [12, 15, 17, 24, 32, 33, 37, 38, 42, 43];
/// Negative effects with the default AllowEnabling: neither SpawnProtected nor Vitality.
const NEGATIVE_EFFECTS: [usize; 26] = [
    1, 2, 3, 5, 6, 7, 8, 9, 14, 16, 18, 19, 21, 25, 54, 56, 57, 58, 61, 62, 65, 71, 73, 74, 76, 77,
];
const VITALITY: usize = 31;
const SPAWN_PROTECTED: usize = 35;
/// Position of an available effect in PlayerEffectsController.AllEffects.
pub(crate) fn effect_position(index: usize, holiday: crate::Holiday) -> usize {
    let available = |i: &usize| effect_available(BASE_EFFECTS + i, holiday);
    if index >= BASE_EFFECTS {
        let i = index - BASE_EFFECTS;
        HOLIDAY_EFFECTS[i].0 + 1 + (0..i).filter(available).count()
    } else {
        index + (0..HOLIDAY_EFFECTS.len()).filter(|&i| HOLIDAY_EFFECTS[i].0 < index).filter(available).count()
    }
}

pub(crate) struct PlayerEffectsController {
    /// Intensities: the base effects, then every IHolidayEffect.
    pub(crate) values: Vec<u8>,
    pub(crate) holiday: crate::Holiday,
    pub(crate) strangle_limit: f32,
    /// SpawnProtected.IsProtectionEnabled.
    pub(crate) protection: bool,
    changes: Vec<ListOp<u8>>,
    /// Running timers: effect index, TimeLeft and Duration.
    timed: Vec<(usize, f32, f32)>,
}
impl PlayerEffectsController {
    /// StatusEffectBase.AllowEnabling, asked by the Intensity setter before a raise.
    fn allow_enabling(&self, index: usize) -> bool {
        let negative = NEGATIVE_EFFECTS.contains(&index);
        let protected = self.protection && self.values[SPAWN_PROTECTED] != 0;
        !(protected && (negative || PROTECTED_EFFECTS.contains(&index)) || negative && self.values[VITALITY] != 0)
    }
    /// The Intensity setter.
    fn raise(&mut self, index: usize, intensity: u8) {
        if intensity <= self.values[index] || self.allow_enabling(index) {
            self.store(index, intensity);
        }
    }
    /// Writes an intensity and its SyncList operation.
    fn store(&mut self, index: usize, intensity: u8) {
        // MaxIntensity of Scp1853 and FogControl.
        let intensity = intensity.min(match index {
            0 => 20,
            41 => 13,
            _ => u8::MAX,
        });
        if self.values[index] != intensity && effect_available(index, self.holiday) {
            self.values[index] = intensity;
            self.changes.push(ListOp::Set(effect_position(index, self.holiday) as u32, intensity));
        }
    }
    pub(crate) fn timed_state(&mut self, index:usize, intensity:u8, duration:f32) {
        if !effect_available(index, self.holiday) {
            return;
        }
        let intensity = if duration < 0. { 0 } else { intensity };
        self.change(index,intensity);
        if duration > 0. && self.values[index] != 0 {
            self.timed.push((index,duration,duration));
        }
    }
    pub(crate) fn tick_durations(&mut self, dt:f32)->bool {
        let mut ended = Vec::new();
        self.timed.retain_mut(|(index,remaining,_)|{
            *remaining -= dt;
            if *remaining <= 0. {
                ended.push(*index);
            }
            *remaining > 0.
        });
        for &index in &ended {
            self.store(index, 0);
        }
        !ended.is_empty()
    }

    /// StatusEffectBase.ServerSetState with addDuration: extends a running timer.
    /// ServerChangeDuration adds to Duration (the last total), not TimeLeft.
    pub(crate) fn add_duration(&mut self, index: usize, intensity: u8, duration: f32) {
        let total = self.duration(index);
        let running = self.values[index] != 0;
        self.timed_state(index, intensity, if running && duration > 0. { total + duration } else { duration });
    }
    /// StatusEffectBase.TimeLeft; 0 while untimed.
    pub(crate) fn time_left(&self, index: usize) -> f32 {
        self.timed.iter().find(|t| t.0 == index).map_or(0., |t| t.1)
    }
    pub(crate) fn scale_time_left(&mut self, index: usize, factor: f32) {
        if let Some(timer) = self.timed.iter_mut().find(|t| t.0 == index) {
            timer.1 *= factor;
        }
    }
    /// StatusEffectBase.ForceIntensity: a running timer survives a disabled effect.
    pub(crate) fn force_intensity(&mut self, index: usize, intensity: u8) {
        self.store(index, intensity);
    }
    /// StatusEffectBase.Duration; 0 while untimed.
    pub(crate) fn duration(&self, index: usize) -> f32 {
        self.timed.iter().find(|t| t.0 == index).map_or(0., |t| t.2)
    }
    /// StatusEffectBase.Intensity setter: keeps a running timer unless disabled.
    pub(crate) fn set_intensity(&mut self, index: usize, intensity: u8) {
        if intensity == 0 {
            self.timed.retain(|&(i,_,_)|i != index);
        }
        self.raise(index, intensity);
    }
    pub(crate) fn change(&mut self, index: usize, intensity: u8) {
        self.timed.retain(|&(i,_,_)|i != index);
        self.raise(index, intensity);
    }
}
impl Default for PlayerEffectsController {
    fn default() -> Self {
        // Awake: 78 StatusEffectBase descendants minus 17 unavailable IHolidayEffects.
        Self {
            values: vec![0; BASE_EFFECTS + HOLIDAY_EFFECTS.len()],
            holiday: Default::default(),
            strangle_limit: 0.,
            protection: true,
            changes: Vec::new(),
            timed: Vec::new(),
        }
    }
}
impl Behaviour for PlayerEffectsController {
    fn serialize_objects(&self, w: &mut NetworkWriter, initial: bool) -> Result<()> {
        sync::write_sync_objects(
            w,
            initial,
            1,
            u64::from(!self.changes.is_empty()),
            |_, w| {
                if initial {
                    let mut list: Vec<(usize, u8)> = (0..self.values.len())
                        .filter(|&i| effect_available(i, self.holiday))
                        .map(|i| (effect_position(i, self.holiday), self.values[i]))
                        .collect();
                    list.sort_unstable();
                    let values: Vec<u8> = list.into_iter().map(|(_, v)| v).collect();
                    sync::write_snapshot(w, &values, self.changes.len() as u32)
                } else {
                    sync::write_delta(w, &self.changes)
                }
            },
        )
    }
    fn clear(&mut self) {
        self.changes.clear()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{player, World};
    use sl_core::EntityStore;

    #[test]
    fn initial_player_payloads() {
        let mut world = World::new(
            sl_config::GameConfig::from_yaml(&Default::default(), &Default::default(), 0),
            Default::default(),
            Default::default(),
        );
        let mut id = player::identity();
        id.net_id = 32;
        world.on_spawned(&id);
        let meta: Vec<_> = id
            .components
            .iter()
            .map(|c| sync::Component {
                owner_only: c.owner_only,
                ..Default::default()
            })
            .collect();
        let (mut owner, mut observers) = (NetworkWriter::new(), NetworkWriter::new());
        sync::serialize_server(true, &meta, &mut owner, &mut observers, |i, w| {
            world.serialize(32, i, w, true)
        })
        .unwrap();
        // Hand-encoded OnSerialize bodies with their leading safety bytes.
        let mut bytes = vec![
            250, 255, 255, 255, 9, 0, 0, 0, 0, 1, 0, 1, 0, 0, 5, 1, 0, 0, 0, 0, 69, 61, 0, 0, 0,
        ];
        bytes.extend([0; 65]); // intensities and changesAhead
        bytes.extend([
            14, 0, 0, 32, 65, 0, 0, 255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 2, 1, 0, 2, 1, 0, 1,
            0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 1, 1,
        ]);
        let edge = bytes.len();
        bytes.extend([4, 0, 0, 12, 66, 0, 22, 255, 255, 255, 255]);
        bytes.extend([0; 18]); // item serial and four modifier floats
        bytes.extend([4, 0, 0, 64, 64, 0, 0, 0]);
        assert_eq!(owner.as_slice(), bytes);
        bytes[3] = 253;
        bytes.drain(edge..edge + 5);
        assert_eq!(observers.as_slice(), bytes);
    }

    #[test]
    fn holiday_effects_take_their_prefab_positions() {
        use crate::Holiday::*;
        for (holiday, count) in [(None, 61), (Christmas, 67), (Halloween, 74)] {
            let mut order: Vec<usize> = (0..BASE_EFFECTS + HOLIDAY_EFFECTS.len())
                .filter(|&i| effect_available(i, holiday))
                .map(|i| effect_position(i, holiday))
                .collect();
            order.sort_unstable();
            assert_eq!(order, (0..count).collect::<Vec<_>>());
        }
        // Ghostly follows Strangled and MarshmallowEffect, AntiScp207 follows them all.
        assert_eq!([39, 59].map(|i| effect_position(i, None)), [39, 59]);
        assert_eq!([39, 59].map(|i| effect_position(i, Halloween)), [40, 72]);
        let mut fx = PlayerEffectsController { holiday: Halloween, ..Default::default() };
        fx.change(59, 1);
        assert!(matches!(fx.changes[..], [ListOp::Set(72, 1)]));
        // SugarRush does not exist outside Halloween.
        let mut fx = PlayerEffectsController::default();
        fx.timed_state(66, 1, 5.);
        assert!(fx.changes.is_empty() && fx.values[66] == 0);
    }

    #[test]
    fn protection_and_vitality_block_negative_effects() {
        const HEXED: usize = 56;
        const SCP207: usize = 22;
        let mut fx = PlayerEffectsController::default();
        fx.change(SPAWN_PROTECTED, 1);
        fx.timed_state(HEXED, 1, 5.);
        fx.set_intensity(32, 1);
        fx.change(SCP207, 1);
        fx.change(10, 1);
        assert_eq!([HEXED, 32, SCP207, 10].map(|i| fx.values[i]), [0, 0, 1, 1]);
        assert_eq!(fx.time_left(HEXED), 0.);
        // ForceIntensity and spawn_protect_enabled: false skip the check.
        fx.force_intensity(HEXED, 1);
        fx.protection = false;
        fx.change(32, 1);
        assert_eq!([HEXED, 32].map(|i| fx.values[i]), [1, 1]);
        // Vitality stops the default negative effects only, and never a decrease.
        fx.change(HEXED, 3);
        fx.change(32, 0);
        fx.change(VITALITY, 1);
        fx.change(HEXED, 5);
        fx.change(32, 1);
        assert_eq!([HEXED, 32].map(|i| fx.values[i]), [3, 1]);
        fx.change(HEXED, 2);
        assert_eq!(fx.values[HEXED], 2);
    }

    #[test]
    fn dirty_vars_follow_sync_objects() {
        let mut w = NetworkWriter::new();
        let nick = NicknameSync {
            nick: Text(Some("Jo".into())),
            ..Default::default()
        };
        nick.serialize_objects(&mut w, false).unwrap();
        nick.serialize(&mut w, false, 8).unwrap();
        assert_eq!(
            w.as_slice(),
            [0, 0, 0, 0, 0, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 3, 0, 74, 111]
        );
        let mut w = NetworkWriter::new();
        let mut fx = PlayerEffectsController::default();
        fx.changes.push(ListOp::Set(3, 99));
        fx.serialize_objects(&mut w, false).unwrap();
        assert_eq!(
            w.as_slice(),
            [1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 4, 3, 0, 0, 0, 99]
        );
        fx.clear();
        assert!(fx.changes.is_empty());
    }
}
