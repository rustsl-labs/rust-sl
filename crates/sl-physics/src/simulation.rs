//! Rigidbody simulation with the PhysicsManager settings of the game.
//! Dynamic bodies are addressed by the caller's id. Their state stays owned by
//! the caller, which pushes its edits before a step and pulls the result after.
use super::*;
use std::ffi::c_void;

/// PhysicsManager.m_Gravity, m_BounceThreshold, m_DefaultContactOffset,
/// m_DefaultMaxAngularSpeed, m_DefaultMaxDepenetrationVelocity and
/// m_SleepThreshold. Solver iterations keep the PhysX defaults raised to 6/1.
const GRAVITY: f32 = -9.81;
const BOUNCE_THRESHOLD: f32 = 2.;
const CONTACT_OFFSET: f32 = 0.01;
const MAX_ANGULAR_SPEED: f32 = 7.;
const MAX_DEPENETRATION: f32 = 10.;
const SLEEP_THRESHOLD: f32 = 0.005;
const SOLVER_ITERATIONS: (u32, u32) = (6, 1);

/// PhysicsMaterial, with Unity's PhysicsMaterialCombine values.
#[derive(Clone, Copy, Debug)]
pub struct Material {
    pub dynamic_friction: f32,
    pub static_friction: f32,
    pub bounciness: f32,
    pub friction_combine: u8,
    pub bounce_combine: u8,
}
/// Average, Multiply, Minimum, Maximum.
fn combine(mode: u8) -> PxCombineMode::Enum {
    match mode {
        1 => PxCombineMode::eMULTIPLY,
        2 => PxCombineMode::eMIN,
        3 => PxCombineMode::eMAX,
        _ => PxCombineMode::eAVERAGE,
    }
}
/// The collision category of a shape: its layer bit and the layers it meets.
#[derive(Clone, Copy, Debug)]
pub struct Surface {
    pub layer: u32,
    pub collides: u32,
    pub material: Material,
}
/// One collider of a Rigidbody in body space.
#[derive(Clone)]
pub struct Part {
    pub local: Isometry<f32>,
    pub shape: SharedShape,
    pub surface: Surface,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    pub position: Vector<f32>,
    pub rotation: Rotation<f32>,
    pub velocity: Vector<f32>,
    pub angular: Vector<f32>,
    pub mass: f32,
    pub sleeping: bool,
    /// Rigidbody.isKinematic.
    pub kinematic: bool,
    /// RigidbodyConstraints.FreezeRotationX and FreezeRotationZ.
    pub upright: bool,
}
/// CharacterJoint. Limits are in radians, a zero swing locks its axis.
#[derive(Clone, Copy, Debug)]
pub struct Joint {
    /// The joint frame in the connected body and in the jointed one: X is the
    /// twist axis and Y the swing axis.
    pub parent: Isometry<f32>,
    pub child: Isometry<f32>,
    pub twist: [f32; 2],
    pub swing: [f32; 2],
    /// SoftJointLimitSpring: spring and damper. A zero spring is a hard limit.
    pub twist_spring: [f32; 2],
    pub swing_spring: [f32; 2],
    pub preprocessing: bool,
}
#[derive(Clone, Copy, Debug)]
pub enum Other {
    Static(ColliderHandle),
    Body(u32),
}
/// OnCollisionEnter as seen by `body`.
#[derive(Clone, Copy, Debug)]
pub struct Impact {
    pub body: u32,
    pub other: Other,
    /// Collision.relativeVelocity, from the velocities before the solver.
    pub velocity: Vector<f32>,
    pub point: Vector<f32>,
}

struct Raw {
    actors: [*mut PxRigidActor; 2],
    velocity: Vector<f32>,
    point: Vector<f32>,
}
struct Dynamic {
    actor: *mut PxRigidDynamic,
    /// State at the last push or pull. Differences are the caller's edits.
    last: State,
}

pub struct Simulation {
    scene: *mut PxScene,
    callback: *mut PxSimulationEventCallback,
    // Boxed: the callback keeps its address.
    raw: Box<std::cell::UnsafeCell<Vec<Raw>>>,
    statics: HashMap<ColliderHandle, (*mut PxRigidActor, Isometry<f32>)>,
    bodies: HashMap<u32, Dynamic>,
    owners: HashMap<*mut PxRigidActor, Other>,
    /// Joints with the ids of their two bodies.
    joints: Vec<([u32; 2], *mut PxJoint)>,
    impacts: Vec<Impact>,
    /// A removed actor may have left sleeping bodies to wake in the next step.
    disturbed: bool,
}
// SAFETY: as for `super::Scene`, everything native moves together, and the
// zero-thread dispatcher runs every task and callback on the calling thread.
unsafe impl Send for Simulation {}

fn from(v: PxVec3) -> Vector<f32> {
    vector![v.x, v.y, v.z]
}
unsafe extern "C" fn layers(info: *mut FilterShaderCallbackInfo) -> u16 {
    let info = &mut *info;
    if info.filterData0.word0 & info.filterData1.word1 == 0 {
        return PxFilterFlag::eSUPPRESS as u16;
    }
    (*info.pairFlags).mBits = (PxPairFlag::eCONTACT_DEFAULT
        | PxPairFlag::eNOTIFY_TOUCH_FOUND
        | PxPairFlag::eNOTIFY_CONTACT_POINTS
        | PxPairFlag::ePRE_SOLVER_VELOCITY) as u16;
    PxFilterFlag::eDEFAULT as u16
}
unsafe extern "C" fn touched(
    raw: *mut c_void,
    header: *const PxContactPairHeader,
    pairs: *const PxContactPair,
    count: u32,
) {
    let (raw, header) = (&mut *raw.cast::<Vec<Raw>>(), &*header);
    if header.flags.mBits != 0 {
        return;
    }
    let mut velocity = Vector::zeros();
    let mut extra = PxContactPairExtraDataIterator_new(
        header.extraDataStream,
        header.extraDataStreamSize.into(),
    );
    if PxContactPairExtraDataIterator_nextItemSet_mut(&mut extra)
        && !extra.preSolverVelocity.is_null()
    {
        let v = std::ptr::read_unaligned(extra.preSolverVelocity).linearVelocity;
        velocity = from(v[1]) - from(v[0]);
    }
    for pair in std::slice::from_raw_parts(pairs, count as usize) {
        if u32::from(pair.events.mBits) & PxPairFlag::eNOTIFY_TOUCH_FOUND == 0 {
            continue;
        }
        let mut point = std::mem::zeroed::<PxContactPairPoint>();
        if PxContactPair_extractContacts(pair, &mut point, 1) == 0 {
            continue;
        }
        raw.push(Raw {
            actors: header.actors,
            velocity,
            point: from(point.position),
        });
    }
}

impl Default for Simulation {
    fn default() -> Self {
        let raw = Box::new(std::cell::UnsafeCell::new(Vec::new()));
        let sdk = sdk();
        unsafe {
            let callback = checked(create_simulation_event_callbacks(
                &SimulationEventCallbackInfo {
                    collision_callback: Some(touched),
                    collision_user_data: raw.get().cast(),
                    ..Default::default()
                },
            ));
            let mut desc = PxSceneDesc_new(PxPhysics_getTolerancesScale(sdk.physics));
            desc.gravity.y = GRAVITY;
            desc.bounceThresholdVelocity = BOUNCE_THRESHOLD;
            desc.cpuDispatcher = sdk.dispatcher.cast();
            desc.simulationEventCallback = callback;
            enable_custom_filter_shader(&mut desc, layers, 0);
            Self {
                scene: checked(PxPhysics_createScene_mut(sdk.physics, &desc)),
                callback,
                raw,
                statics: HashMap::default(),
                bodies: HashMap::default(),
                owners: HashMap::default(),
                joints: Vec::new(),
                impacts: Vec::new(),
                disturbed: false,
            }
        }
    }
}
impl Drop for Simulation {
    fn drop(&mut self) {
        unsafe {
            for (_, joint) in self.joints.drain(..) {
                PxJoint_release_mut(joint);
            }
            for &a in self.owners.keys() {
                PxActor_release_mut(a.cast());
            }
            PxScene_release_mut(self.scene);
            destroy_simulation_event_callbacks(self.callback);
        }
    }
}

impl Simulation {
    /// Adds a static collider. Unavailable shapes are remembered as absent.
    pub fn insert(&mut self, h: ColliderHandle, c: &Collider, surface: &Surface) -> bool {
        if self.statics.contains_key(&h) {
            return true;
        }
        let mut sdk = sdk();
        let mut at = *c.position();
        unsafe {
            let actor = checked(PxPhysics_createRigidStatic_mut(sdk.physics, &pose(at)));
            if !sdk.attach(actor.cast(), c.shared_shape(), &mut at, surface, true) {
                PxActor_release_mut(actor.cast());
                return false;
            }
            PxRigidActor_setGlobalPose_mut(actor.cast(), &pose(at), false);
            PxScene_addActor_mut(self.scene, actor.cast(), null_mut());
            self.statics.insert(h, (actor.cast(), c.position().inverse() * at));
            self.owners.insert(actor.cast(), Other::Static(h));
        }
        true
    }
    /// Moves a static collider. As in PhysX, sleeping bodies stay asleep and
    /// awake ones are pushed out by the next step.
    pub fn relocate(&mut self, h: ColliderHandle, c: &Collider) {
        if let Some(&(actor, axis)) = self.statics.get(&h) {
            unsafe { PxRigidActor_setGlobalPose_mut(actor, &pose(c.position() * axis), false) }
        }
    }
    /// Collider removal wakes the bodies that were touching it, visible after
    /// the next step.
    pub fn evict(&mut self, h: ColliderHandle) {
        if let Some((actor, _)) = self.statics.remove(&h) {
            self.release(actor);
        }
    }
    fn release(&mut self, actor: *mut PxRigidActor) {
        self.owners.remove(&actor);
        self.disturbed = true;
        unsafe {
            PxScene_removeActor_mut(self.scene, actor.cast(), true);
            PxActor_release_mut(actor.cast());
        }
    }
    pub fn contains(&self, id: u32) -> bool {
        self.bodies.contains_key(&id)
    }
    /// Whether every body in it still exists.
    pub fn all(&self, exists: impl Fn(u32) -> bool) -> bool {
        self.bodies.keys().all(|&id| exists(id))
    }
    /// Destroys the bodies that no longer exist.
    pub fn retain(&mut self, keep: impl Fn(u32) -> bool) {
        let gone: Vec<u32> = self.bodies.keys().copied().filter(|&id| !keep(id)).collect();
        if !gone.is_empty() {
            self.joints.retain(|&(ids, joint)| {
                let kept = !ids.iter().any(|id| gone.contains(id));
                if !kept {
                    unsafe { PxJoint_release_mut(joint) }
                }
                kept
            });
        }
        for id in gone {
            let body = self.bodies.remove(&id).unwrap();
            self.release(body.actor.cast());
        }
    }
    /// Connects two bodies whose poses already match the joint frames.
    pub fn link(&mut self, parent: u32, child: u32, joint: &Joint) {
        let (Some(a), Some(b)) = (self.bodies.get(&child), self.bodies.get(&parent)) else {
            return;
        };
        let sdk = sdk();
        let spring = |[stiffness, damping]: [f32; 2]| PxSpring { stiffness, damping };
        // PhysX rejects an empty cone; locked axes ignore their half of it.
        let cone = joint.swing.map(|v| v.clamp(1e-3, std::f32::consts::PI - 1e-3));
        unsafe {
            // The jointed body comes first: only then do the twist limits of
            // the prefabs bend knees and hips the way they are rigged.
            let native = checked(phys_PxD6JointCreate(
                sdk.physics,
                a.actor.cast(),
                &pose(joint.child),
                b.actor.cast(),
                &pose(joint.parent),
            ));
            let [low, high] = joint.twist;
            let twist = match joint.twist_spring {
                [0., _] => PxJointAngularLimitPair_new(low, high, -1.),
                soft => PxJointAngularLimitPair_new_1(low, high, &spring(soft)),
            };
            let swing = match joint.swing_spring {
                [0., _] => PxJointLimitCone_new(cone[0], cone[1], -1.),
                soft => PxJointLimitCone_new_1(cone[0], cone[1], &spring(soft)),
            };
            PxD6Joint_setMotion_mut(native, PxD6Axis::eTWIST, PxD6Motion::eLIMITED);
            for (axis, limit) in [(PxD6Axis::eSWING1, joint.swing[0]), (PxD6Axis::eSWING2, joint.swing[1])] {
                let motion = if limit > 0. { PxD6Motion::eLIMITED } else { PxD6Motion::eLOCKED };
                PxD6Joint_setMotion_mut(native, axis, motion);
            }
            PxD6Joint_setTwistLimit_mut(native, &twist);
            PxD6Joint_setSwingLimit_mut(native, &swing);
            PxJoint_setConstraintFlag_mut(native.cast(), PxConstraintFlag::eDISABLE_PREPROCESSING, !joint.preprocessing);
            self.joints.push(([parent, child], native.cast()));
        }
    }
    /// A Rigidbody with CollisionDetectionMode.ContinuousSpeculative, or
    /// Discrete without `speculative`.
    pub fn add(
        &mut self,
        id: u32,
        parts: &[Part],
        [drag, angular_drag]: [f32; 2],
        state: State,
        speculative: bool,
    ) {
        let mut sdk = sdk();
        unsafe {
            let at = pose(Isometry::from_parts(state.position.into(), state.rotation));
            let actor = checked(PxPhysics_createRigidDynamic_mut(sdk.physics, &at));
            for part in parts {
                let mut local = part.local;
                sdk.attach(actor.cast(), &part.shape, &mut local, &part.surface, false);
            }
            let body: *mut PxRigidBody = actor.cast();
            PxRigidBodyExt_setMassAndUpdateInertia_mut_1(body, state.mass, null(), false);
            PxRigidBody_setLinearDamping_mut(body, drag);
            PxRigidBody_setAngularDamping_mut(body, angular_drag);
            PxRigidBody_setMaxAngularVelocity_mut(body, MAX_ANGULAR_SPEED);
            PxRigidBody_setMaxDepenetrationVelocity_mut(body, MAX_DEPENETRATION);
            PxRigidBody_setRigidBodyFlag_mut(body, PxRigidBodyFlag::eENABLE_SPECULATIVE_CCD, speculative);
            PxRigidDynamic_setSleepThreshold_mut(actor, SLEEP_THRESHOLD);
            let (position, velocity) = SOLVER_ITERATIONS;
            PxRigidDynamic_setSolverIterationCounts_mut(actor, position, velocity);
            PxScene_addActor_mut(self.scene, actor.cast(), null_mut());
            self.owners.insert(actor.cast(), Other::Body(id));
            let last = State {
                velocity: Vector::zeros(),
                angular: Vector::zeros(),
                sleeping: false,
                kinematic: false,
                upright: false,
                ..state
            };
            self.bodies.insert(id, Dynamic { actor, last });
        }
        self.push(id, state);
    }
    /// Applies the caller's edits since the last push or pull.
    pub fn push(&mut self, id: u32, state: State) {
        let Some(Dynamic { actor, last }) = self.bodies.get_mut(&id) else {
            return;
        };
        if *last == state {
            return;
        }
        let actor = *actor;
        let body: *mut PxRigidBody = actor.cast();
        unsafe {
            if state.kinematic != last.kinematic {
                PxRigidBody_setRigidBodyFlag_mut(body, PxRigidBodyFlag::eKINEMATIC, state.kinematic);
            }
            if state.upright != last.upright {
                for axis in [PxRigidDynamicLockFlag::eLOCK_ANGULAR_X, PxRigidDynamicLockFlag::eLOCK_ANGULAR_Z] {
                    PxRigidDynamic_setRigidDynamicLockFlag_mut(actor, axis, state.upright);
                }
            }
            if state.mass != last.mass {
                PxRigidBodyExt_setMassAndUpdateInertia_mut_1(body, state.mass, null(), false);
            }
            if state.position != last.position || state.rotation != last.rotation {
                let at = Isometry::from_parts(state.position.into(), state.rotation);
                PxRigidActor_setGlobalPose_mut(actor.cast(), &pose(at), false);
            }
            if !state.kinematic {
                PxRigidBody_setLinearVelocity_mut(body, &vec3(state.velocity), false);
                PxRigidBody_setAngularVelocity_mut(body, &vec3(state.angular), false);
                if state.sleeping {
                    PxRigidDynamic_putToSleep_mut(actor);
                } else {
                    PxRigidDynamic_wakeUp_mut(actor);
                }
            }
        }
        *last = state;
    }
    /// The body after a step, or None while it is asleep and unchanged.
    pub fn pull(&mut self, id: u32) -> Option<State> {
        let Dynamic { actor, last } = self.bodies.get_mut(&id)?;
        unsafe {
            let sleeping = PxRigidDynamic_isSleeping(*actor);
            if last.kinematic || (sleeping && last.sleeping) {
                return None;
            }
            let at = PxRigidActor_getGlobalPose((*actor).cast());
            let q = rapier3d::na::Quaternion::new(at.q.w, at.q.x, at.q.y, at.q.z);
            let body: *const PxRigidBody = (*actor).cast();
            *last = State {
                position: from(at.p),
                rotation: Rotation::new_normalize(q),
                velocity: from(PxRigidBody_getLinearVelocity(body)),
                angular: from(PxRigidBody_getAngularVelocity(body)),
                sleeping,
                ..*last
            };
        }
        Some(*last)
    }
    /// Whether an actor was removed since the last step.
    pub fn disturbed(&self) -> bool {
        self.disturbed
    }
    /// One fixed step. Returns every OnCollisionEnter it raised.
    pub fn step(&mut self, dt: f32) -> &[Impact] {
        self.impacts.clear();
        self.disturbed = false;
        unsafe {
            PxScene_simulate_mut(self.scene, dt, null_mut(), null_mut(), 0, true);
            PxScene_fetchResults_mut(self.scene, true, null_mut());
        }
        for raw in self.raw.get_mut().drain(..) {
            let [Some(&a), Some(&b)] = raw.actors.map(|actor| self.owners.get(&actor)) else {
                continue;
            };
            for (this, other, velocity) in [(a, b, raw.velocity), (b, a, -raw.velocity)] {
                if let Other::Body(body) = this {
                    self.impacts.push(Impact { body, other, velocity, point: raw.point });
                }
            }
        }
        &self.impacts
    }
}

impl Sdk {
    unsafe fn physics_material(&mut self, m: &Material) -> *mut PxMaterial {
        let key = (
            [m.dynamic_friction, m.static_friction, m.bounciness].map(f32::to_bits),
            m.friction_combine,
            m.bounce_combine,
        );
        let physics = self.physics;
        *self.materials.entry(key).or_insert_with(|| {
            let native = checked(PxPhysics_createMaterial_mut(
                physics,
                m.static_friction,
                m.dynamic_friction,
                m.bounciness,
            ));
            PxMaterial_setFrictionCombineMode_mut(native, combine(m.friction_combine));
            PxMaterial_setRestitutionCombineMode_mut(native, combine(m.bounce_combine));
            native
        })
    }
    /// Attaches a simulation shape. For a static actor `at` is its world pose,
    /// updated with the shape's own axis; a body keeps it as the local pose.
    unsafe fn attach(
        &mut self,
        actor: *mut PxRigidActor,
        shape: &SharedShape,
        at: &mut Isometry<f32>,
        surface: &Surface,
        fixed: bool,
    ) -> bool {
        let native = self.convert(shape, at);
        if native.is_null() {
            return false;
        }
        // Bodies cannot collide as a triangle mesh.
        if !fixed && PxShape_getGeometryType(native) == PxGeometryType::eTRIANGLEMESH {
            PxShape_release_mut(native);
            return false;
        }
        let material = self.physics_material(&surface.material);
        PxShape_setMaterials_mut(native, &material, 1);
        PxShape_setFlag_mut(native, PxShapeFlag::eSCENE_QUERY_SHAPE, false);
        PxShape_setFlag_mut(native, PxShapeFlag::eSIMULATION_SHAPE, true);
        PxShape_setContactOffset_mut(native, CONTACT_OFFSET);
        let mut data = filter(surface.layer);
        data.word1 = surface.collides;
        PxShape_setSimulationFilterData_mut(native, &data);
        if !fixed {
            PxShape_setLocalPose_mut(native, &pose(*at));
        }
        let attached = PxRigidActor_attachShape_mut(actor, native);
        PxShape_release_mut(native);
        attached
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT: Material = Material {
        dynamic_friction: 0.6,
        static_friction: 0.6,
        bounciness: 0.,
        friction_combine: 0,
        bounce_combine: 0,
    };

    fn drop_ball(material: Material, state: State) -> (Simulation, ColliderHandle) {
        let mut sim = Simulation::default();
        let mut set = ColliderSet::new();
        let floor = set.insert(ColliderBuilder::cuboid(50., 0.5, 50.).translation(vector![0., -0.5, 0.]));
        let surface = |material| Surface { layer: 1, collides: 1, material };
        assert!(sim.insert(floor, &set[floor], &surface(DEFAULT)));
        let part = Part {
            local: Isometry::identity(),
            shape: SharedShape::ball(0.1),
            surface: surface(material),
        };
        sim.add(7, &[part], [0., 0.05], state, true);
        (sim, floor)
    }

    const REST: State = State {
        position: vector![0., 1.1, 0.],
        rotation: Rotation::new_unchecked(rapier3d::na::Quaternion::new(1., 0., 0., 0.)),
        velocity: vector![0., 0., 0.],
        angular: vector![0., 0., 0.],
        mass: 0.5,
        sleeping: false,
        kinematic: false,
        upright: false,
    };

    #[test]
    fn bodies_bounce_by_combined_material_sleep_and_wake_with_their_support() {
        // Grenade averages with the default floor, 018 takes the maximum.
        for (bounciness, bounce_combine, expected) in [(0.6, 0, 0.3), (0.98, 3, 0.98), (0.6, 1, 0.)] {
            let material = Material { bounciness, bounce_combine, ..DEFAULT };
            let (mut sim, floor) = drop_ball(material, State { velocity: vector![0., -60., 0.], ..REST });
            let hits = sim.step(0.02).to_vec();
            assert_eq!(hits.len(), 1);
            assert!(matches!(hits[0].other, Other::Static(h) if h == floor));
            assert!((hits[0].velocity.y.abs() - 60.).abs() < 0.3, "{hits:?}");
            let state = sim.pull(7).unwrap();
            assert!((state.velocity.y - 60. * expected).abs() < 0.3 || expected == 0., "{state:?}");
            assert!(state.position.y > 0.05);
        }
        let (mut sim, floor) = drop_ball(DEFAULT, REST);
        let mut last = REST;
        for _ in 0..100 {
            sim.step(0.02);
            last = sim.pull(7).unwrap_or(last);
        }
        assert!(last.sleeping && (last.position.y - 0.1).abs() < 0.01, "{last:?}");
        assert!(sim.pull(7).is_none() && !sim.disturbed());
        sim.evict(floor);
        assert!(sim.disturbed());
        sim.step(0.02);
        sim.step(0.02);
        assert!(sim.pull(7).unwrap().velocity.y < 0.);
    }

    #[test]
    fn friction_slides_a_box_for_the_coulomb_distance_and_drag_slows_it() {
        let shape = SharedShape::cuboid(0.2, 0.05, 0.2);
        let slide = |drag| {
            let (mut sim, _) = drop_ball(DEFAULT, REST);
            let surface = Surface { layer: 1, collides: 1, material: DEFAULT };
            let part = Part { local: Isometry::identity(), shape: shape.clone(), surface };
            let state = State { position: vector![5., 0.05, 0.], velocity: vector![3., 0., 0.], ..REST };
            sim.add(8, &[part], [drag, 0.05], state, true);
            for _ in 0..100 {
                sim.step(0.02);
            }
            let end = sim.pull(8).unwrap();
            assert!(end.sleeping, "{end:?}");
            end.position.x - 5.
        };
        // v^2 / (2 mu g) = 0.76 m. PhysicsManager.m_ImprovedPatchFriction is off,
        // so each of the two friction anchors applies the full coefficient.
        let distance = slide(0.);
        assert!((distance - 0.38).abs() < 0.05, "{distance}");
        assert!(slide(3.) < distance - 0.05);
    }

    #[test]
    fn an_upright_body_only_turns_around_the_vertical_axis() {
        for upright in [true, false] {
            let mut sim = Simulation::default();
            let surface = Surface { layer: 1, collides: 1, material: DEFAULT };
            let part = Part { local: Isometry::identity(), shape: SharedShape::cuboid(0.2, 0.05, 0.1), surface };
            sim.add(8, &[part], [0., 0.], State { angular: vector![2., 2., 2.], upright, ..REST }, true);
            for _ in 0..10 {
                sim.step(0.02);
            }
            let up = sim.pull(8).unwrap().rotation * Vector::y();
            assert_eq!(up.y > 0.9999, upright, "{up:?}");
        }
    }

    #[test]
    fn layers_that_do_not_collide_pass_through_and_bodies_hit_each_other() {
        let (mut sim, _) = drop_ball(DEFAULT, REST);
        let part = |layer, collides| Part {
            local: Isometry::identity(),
            shape: SharedShape::ball(0.1),
            surface: Surface { layer, collides, material: DEFAULT },
        };
        let at = |y| State { position: vector![0., y, 0.], ..REST };
        sim.add(8, &[part(2, 2)], [0., 0.], State { position: vector![3., 0.5, 0.], ..REST }, true);
        sim.add(9, &[part(1, 1)], [0., 0.], at(1.4), true);
        let mut pair = false;
        for _ in 0..60 {
            pair |= sim.step(0.02).iter().any(|i| i.body == 9 && matches!(i.other, Other::Body(7)));
        }
        assert!(pair);
        assert!(sim.pull(8).unwrap().position.y < -2.);
    }
}
