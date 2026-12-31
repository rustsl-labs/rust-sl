//! FpcVisibilityController flags and the separate GetVisibleRole decision.
use super::{Motor, Role, Scp096State, World};
use crate::layout;

pub(crate) fn flamingo(r: Role) -> bool {
    matches!(
        r,
        Role::Flamingo
            | Role::AlphaFlamingo
            | Role::ZombieFlamingo
            | Role::NtfFlamingo
            | Role::ChaosFlamingo
    )
}

// SCP-079 observers measure from Scp079Role.CameraPosition through
// World::camera_position in validate_visibility.
#[derive(Clone, Copy, Default)]
pub struct VisibilityLinks {
    pub camera_distance_squared: Option<f32>,
    pub outline: bool,
    pub global_voice: bool,
    pub radio: bool,
    pub landline: bool,
    pub rage_target: bool,
    pub sinkhole_visible: bool,
    pub sound_range: f32,
    pub last_footstep: Option<f32>,
    pub last_shot: Option<f32>,
    pub detonated: bool,
}
impl World {
    pub fn visibility_links(&mut self, observer: u32, target: u32) -> &mut VisibilityLinks {
        self.movement.views.links(observer, target)
    }
}

/// How far one sees, squared: usually, and as far as the height allows on the surface.
pub(super) const NORMAL: f32 = 1300.;
pub(super) const SURFACE: f32 = 10000.;
/// Whether somebody is near enough to be seen.
#[inline(always)]
pub(super) fn near(distance: f32, height: f32, surface: bool, normal: f32, far: f32) -> bool {
    (distance < normal) | (surface & (distance < far) & (height < normal))
}
/// From how far on the role of an invisible human is not told.
pub(super) const HIDE_FROM_SCP: f32 = 110.;
pub(super) const HIDE_FROM_HUMAN: f32 = 50.;

pub(super) struct Query {
    pub viewer: Role,
    pub target: Role,
    pub distance: f32,
    pub height: f32,
    pub surface: bool,
    pub gameplay: bool,
    pub last_human: bool,
    pub now: f32,
}
impl Query {
    pub fn visible(
        &self,
        viewer: Option<&Motor>,
        viewer_stamina: f32,
        target: &Motor,
        links: VisibilityLinks,
        heard: &mut Option<f32>,
    ) -> bool {
        use Role::*;
        let Some(viewer) = viewer else { return true };
        if self.viewer == Scp0492 && self.target == Scp049 {
            return true;
        }
        if flamingo(self.viewer)
            && flamingo(self.target)
            && layout::settings(self.viewer).unwrap().team
                == layout::settings(self.target).unwrap().team
        {
            return true;
        }
        let rage = self.viewer == Scp096
            && matches!(
                viewer.modifiers.scp096,
                Scp096State::Distressed
                    | Scp096State::Enraged
                    | Scp096State::Charging
                    | Scp096State::PryingGate
            );
        if rage && !links.rage_target {
            return false;
        }
        let enemy = !super::scp(self.viewer) || !super::scp(self.target);
        if self.target == Scp106
            && target.modifiers.sinkhole_hidden
            && enemy
            && !links.sinkhole_visible
        {
            return false;
        }
        if !rage && !viewer.modifiers.scp1344 {
            let audio = if self.target == Scp096 {
                let state = match target.modifiers.scp096 {
                    Scp096State::Calm | Scp096State::TryingNotToCry => 0,
                    Scp096State::Distressed => 1,
                    Scp096State::Calming => 3,
                    _ => 2,
                };
                (layout::audio_distance(state) + 10.)
                    .powi(2)
                    .round_ties_even()
            } else {
                0.
            };
            let normal = if flamingo(self.target) {
                SURFACE
            } else {
                NORMAL.max(audio)
            };
            let in_range = near(self.distance, self.height, self.surface, normal, SURFACE.max(audio));
            if target.modifiers.invisible || (!links.outline && !in_range) {
                return false;
            }
        }
        if self.viewer != Scp939 || !enemy || links.detonated || self.last_human {
            return true;
        }
        let h = layout::hearing();
        let recent =
            |time: Option<f32>| time.is_some_and(|t| self.now - t < h.recent_footstep_time);
        let mut range = h.default_range
            * (1. + h.focus_multiplier * viewer.modifiers.focus)
            * (h.exhaustion_multiplier + (1. - h.exhaustion_multiplier) * viewer_stamina);
        if recent(links.last_footstep) {
            range *= h.recent_footstep_range_multiplier;
        }
        if target.state == 3 || target.jumping() || recent(links.last_shot) {
            range = 8.;
        }
        range = range.max(links.sound_range) + viewer.speed() * h.ping_tolerance;
        if self.distance <= range * range {
            *heard = Some(self.now);
            true
        } else {
            heard.is_some_and(|t| self.now - t < h.sustain)
        }
    }
    pub fn hide_role(&self, visible: bool, links: VisibilityLinks) -> bool {
        let distance = if self.viewer == Role::Scp079 {
            links.camera_distance_squared.unwrap_or(self.distance)
        } else {
            self.distance
        };
        let range = if super::scp(self.viewer) { HIDE_FROM_SCP } else { HIDE_FROM_HUMAN };
        !visible
            && !self.gameplay
            && self.viewer != Role::Spectator
            && !super::scp(self.target)
            && !links.global_voice
            && !links.radio
            && !links.landline
            && distance > range * range
    }
}

#[test]
fn observer_controllers_and_role_exceptions() {
    use Role::*;
    let motor = |role| Motor::new(layout::settings(role).unwrap(), role, Default::default());
    let mut q = Query {
        viewer: ClassD,
        target: Scientist,
        distance: 60f32.powi(2),
        height: 0.,
        surface: false,
        gameplay: false,
        last_human: false,
        now: 0.,
    };
    let mut seen = Option::None;
    let mut links = VisibilityLinks::default();
    let mut human = motor(Scientist);
    assert!(q.visible(Option::None, 1., &human, links, &mut seen));
    assert!(!q.visible(Some(&human), 1., &human, links, &mut seen));
    assert!(q.hide_role(false, links));
    links.radio = true;
    assert!(!q.hide_role(false, links));
    q.surface = true;
    assert!(q.visible(Some(&human), 1., &human, links, &mut seen));
    q.height = 1600.;
    assert!(!q.visible(Some(&human), 1., &human, links, &mut seen));
    q.viewer = Scp0492;
    q.target = Scp049;
    assert!(q.visible(Some(&motor(Scp0492)), 1., &motor(Scp049), links, &mut seen));
    q.viewer = Flamingo;
    q.target = AlphaFlamingo;
    q.distance = 20000.;
    assert!(q.visible(
        Some(&motor(Flamingo)),
        1.,
        &motor(AlphaFlamingo),
        links,
        &mut seen
    ));
    q.viewer = Scp096;
    q.target = Scientist;
    let mut rage = motor(Scp096);
    rage.modifiers.scp096 = Scp096State::Enraged;
    assert!(!q.visible(Some(&rage), 1., &human, links, &mut seen));
    links.rage_target = true;
    assert!(q.visible(Some(&rage), 1., &human, links, &mut seen));
    q.viewer = Scp939;
    q.distance = 49.;
    let dog = motor(Scp939);
    assert!(!q.visible(Some(&dog), 1., &human, links, &mut seen));
    human.state = 3;
    assert!(q.visible(Some(&dog), 1., &human, links, &mut seen));
    human.state = 2;
    q.now = 1.;
    assert!(q.visible(Some(&dog), 1., &human, links, &mut seen));
    q.now = 2.;
    assert!(!q.visible(Some(&dog), 1., &human, links, &mut seen));
}
