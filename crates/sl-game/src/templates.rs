//! Role templates from data/roles.json: health, ragdoll prefabs, Hume Shield
//! controllers and subroutine order, as PlayerRoleLoader resolves them.
use crate::HashMap;
use crate::{roles::RoleTypeId, Holiday};
use serde::Deserialize;
use std::sync::OnceLock;

#[derive(Deserialize)]
pub(crate) struct Ragdoll {
    pub asset: u32,
    pub name: String,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

/// AnimationCurve keys `[time, value, inSlope, outSlope]`. Null slopes are infinite.
pub(crate) type Curve = Vec<Key>;
/// Time, value and the tangents, None where the curve steps.
type Key = (f32, f32, Option<f32>, Option<f32>);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Hume {
    pub cls: String,
    #[serde(default)]
    pub curve: Curve,
    #[serde(default)]
    pub regen: f32,
    #[serde(default)]
    pub cooldown: f32,
    #[serde(default)]
    pub break_sound: bool,
    #[serde(default)]
    pub penalty_threshold_time: f32,
    #[serde(default)]
    pub hume_penalty_drain_rate_percent: f32,
}

#[derive(Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub(crate) enum DamageSettings {
    Statue {
        armor: i32,
    },
    Skeleton {
        explosion: f32,
        disguised_shield: f32,
        disguised_health: f32,
    },
    Fox {
        disguised: f32,
        early: f32,
        regen_delay: f64,
    },
}

#[derive(Deserialize)]
pub(crate) struct Template {
    pub cls: String,
    pub health: Option<f32>,
    pub ragdoll: Option<Ragdoll>,
    pub hume: Option<Hume>,
    pub damage: Option<DamageSettings>,
    pub subroutines: Vec<String>,
    #[serde(default)]
    variants: HashMap<String, Template>,
}
impl Template {
    pub fn subroutine(&self, class: &str) -> Option<u8> {
        let index = self.subroutines.iter().position(|s| s == class)?;
        u8::try_from(index + 1).ok()
    }
}

fn templates() -> &'static HashMap<i8, Template> {
    static DATA: OnceLock<HashMap<i8, Template>> = OnceLock::new();
    DATA.get_or_init(|| serde_json::from_str(include_str!("../../../data/roles.json")).unwrap())
}

/// The loaded template, after VariantsModule.TryGetVariant for the active holiday. PlayerRoleLoader leaves out an IHolidayRole outside of its
/// TargetHolidays.
pub(crate) fn template(role: RoleTypeId, holiday: Holiday) -> Option<&'static Template> {
    use RoleTypeId::{AlphaFlamingo, ChaosFlamingo, Flamingo, NtfFlamingo, ZombieFlamingo};
    if matches!(role, Flamingo | AlphaFlamingo | ZombieFlamingo | NtfFlamingo | ChaosFlamingo) && !matches!(holiday, Holiday::Christmas) {
        return None;
    }
    let base = templates().get(&(role as i8))?;
    let key = holiday as u8;
    let variant = base.variants.iter().find(|(k, _)| k.parse() == Ok(key));
    Some(variant.map_or(base, |(_, t)| t))
}

/// Unity AnimationCurve.Evaluate with clamped wrap modes.
pub(crate) fn evaluate(keys: &[Key], t: f32) -> f32 {
    let (Some(first), Some(last)) = (keys.first(), keys.last()) else {
        return 0.;
    };
    if t <= first.0 {
        return first.1;
    }
    if t >= last.0 {
        return last.1;
    }
    let i = keys.partition_point(|k| k.0 <= t).clamp(1, keys.len() - 1);
    let (t0, v0, _, out) = keys[i - 1];
    let (t1, v1, incoming, _) = keys[i];
    let (Some(m0), Some(m1)) = (out, incoming) else {
        return v0;
    };
    // Unity evaluates a constant segment as a constant polynomial. Summing
    // both Hermite basis terms can round 3 down to 2.9999998 before FloorToInt.
    if v0 == v1 && m0 == 0. && m1 == 0. {
        return v0;
    }
    let span = t1 - t0;
    let s = (t - t0) / span;
    let (s2, s3) = (s * s, s * s * s);
    (2. * s3 - 3. * s2 + 1.) * v0
        + (s3 - 2. * s2 + s) * m0 * span
        + (s3 - s2) * m1 * span
        + (-2. * s3 + 3. * s2) * v1
}

#[cfg(test)]
mod tests {
    use super::*;
    use RoleTypeId as R;

    #[test]
    fn templates_follow_role_prefabs() {
        let d = template(R::ClassD, Holiday::None).unwrap();
        assert_eq!(d.cls, "HumanRole");
        assert_eq!(d.ragdoll.as_ref().unwrap().asset, 1548138668);
        let scp096 = template(R::Scp096, Holiday::None).unwrap();
        assert_eq!(scp096.health, Some(2500.));
        assert_eq!(scp096.ragdoll.as_ref().unwrap().asset, 149379640);
        assert_eq!(
            template(R::Scp096, Holiday::Halloween)
                .unwrap()
                .ragdoll
                .as_ref()
                .unwrap()
                .asset,
            4255002108
        );
        for (class, index) in [
            ("Scp096StateController", 1),
            ("Scp096ChargeAbility", 5),
            ("Scp096RageManager", 6),
            ("Scp096RageCycleAbility", 8),
        ] {
            assert_eq!(scp096.subroutine(class), Some(index));
        }
        let scp953 = template(R::Scp953, Holiday::None).unwrap();
        assert_eq!(scp953.subroutine("Scp953DisguiseController"), Some(10));
        assert!(template(R::Spectator, Holiday::None)
            .unwrap()
            .ragdoll
            .is_none());
    }

    #[test]
    fn stepped_hume_curves() {
        let hume = template(R::Scp106, Holiday::None)
            .unwrap()
            .hume
            .as_ref()
            .unwrap();
        assert_eq!(evaluate(&hume.curve, 1.), 350.);
        assert_eq!(evaluate(&hume.curve, 0.), 800.);
        assert_eq!(evaluate(&hume.curve, 0.15), 800.);
        assert_eq!(evaluate(&hume.curve, 0.25), 740.);
        let linear = vec![(0., 0., Some(1.), Some(1.)), (1., 1., Some(1.), Some(1.))];
        assert!((evaluate(&linear, 0.5) - 0.5).abs() < 1e-6);
    }
}
