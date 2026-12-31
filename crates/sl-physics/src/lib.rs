//! Safe boundary around PhysX 4.1 scene queries and the capsule CCT.
//! A scene is owned by one world. Static actors are populated on demand
//! from the facility broad phase, and evicted when a door or chamber moves.
mod simulation;
pub use simulation::{Impact, Joint, Material, Other, Part, Simulation, State, Surface};
use physx_sys::*;
use rapier3d::prelude::*;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::{
    collections::hash_map::Entry,
    ptr::{null, null_mut},
    sync::{Mutex, OnceLock},
};

/// Friction and bounce bits with the two combine modes.
type MaterialKey = ([u32; 3], u8, u8);
struct Sdk {
    physics: *mut PxPhysics,
    kitchen: Kitchen,
    dispatcher: *mut PxDefaultCpuDispatcher,
    material: *mut PxMaterial,
    materials: HashMap<MaterialKey, *mut PxMaterial>,
    /// Cooked meshes of the shapes several colliders share, by the address of the shape.
    meshes: HashMap<*const (), (SharedShape, Mesh)>,
    /// The shapes `share` knows the asset of, with their scales.
    scaled: HashMap<*const (), (SharedShape, Asset, Vector<f32>)>,
    /// Cooked assets, by where their vertices are and whether they are convex.
    assets: HashMap<(*const u8, bool), Option<Mesh>>,
}
/// A mesh of the game before any scaling: little-endian floats and indices, three to an element.
#[derive(Clone, Copy)]
pub struct Asset {
    pub vertices: &'static [u8],
    pub triangles: &'static [u8],
    pub convex: bool,
}
impl Asset {
    fn key(&self) -> (*const u8, bool) {
        (self.vertices.as_ptr(), self.convex)
    }
}
/// What it takes to cook. PhysX lets several threads do that at a time.
#[derive(Clone, Copy)]
struct Kitchen {
    cooking: *mut PxCooking,
    insertion: *mut PxPhysicsInsertionCallback,
}
impl Kitchen {
    unsafe fn triangles(self, vertices: &[Point<f32>], faces: &[[u32; 3]]) -> Option<Mesh> {
        // Nothing is left of an object with a scale of zero. PhysX prints an error for it.
        let is_face = |f: &[u32; 3]| {
            let [a, b, c] = f.map(|i| vertices[i as usize]);
            (a - b).cross(&(a - c)).norm_squared() != 0.
        };
        if !faces.iter().any(is_face) {
            return None;
        }
        let mut desc = PxTriangleMeshDesc_new();
        set_data(&mut desc.points, vertices);
        set_data(&mut desc.triangles, faces);
        let mesh = PxCooking_createTriangleMesh(
            self.cooking,
            &desc,
            self.insertion,
            null_mut(),
        );
        (!mesh.is_null()).then_some(Mesh::Triangles(mesh))
    }
    /// A TerrainCollider. As a triangle mesh the surface takes ten seconds to cook.
    unsafe fn heights(self, field: &HeightField) -> Option<Mesh> {
        // Unity's heights span 0 to 1 in steps of an i16. Rows follow the X
        // axis here and columns do in parry, both stored one after the other.
        let flat = PxBitAndByte { mData: 0 };
        let samples: Vec<_> = field
            .heights()
            .iter()
            .map(|h| PxHeightFieldSample {
                height: (h * f32::from(i16::MAX)).round() as i16,
                materialIndex0: flat,
                materialIndex1: flat,
            })
            .collect();
        let mut desc = PxHeightFieldDesc_new();
        (desc.nbRows, desc.nbColumns) = (field.heights().ncols() as u32, field.heights().nrows() as u32);
        desc.samples.data = samples.as_ptr().cast();
        desc.samples.stride = std::mem::size_of::<PxHeightFieldSample>() as u32;
        let native = PxCooking_createHeightField(self.cooking, &desc, self.insertion);
        let size = field.scale();
        let scales = [
            size.y / f32::from(i16::MAX),
            size.x / (desc.nbRows - 1) as f32,
            size.z / (desc.nbColumns - 1) as f32,
        ];
        (!native.is_null()).then_some(Mesh::Heights(native, scales))
    }
    unsafe fn convex(self, vertices: &[Point<f32>]) -> Option<Mesh> {
        let mut desc = PxConvexMeshDesc_new();
        set_data(&mut desc.points, vertices);
        desc.flags.mBits = PxConvexFlag::eCOMPUTE_CONVEX as u16;
        let mesh = PxCooking_createConvexMesh(
            self.cooking,
            &desc,
            self.insertion,
            null_mut(),
        );
        (!mesh.is_null()).then_some(Mesh::Convex(mesh))
    }
    unsafe fn asset(self, asset: Asset) -> Option<Mesh> {
        fn triples<T>(data: &[u8], read: fn([u8; 4]) -> T) -> Vec<[T; 3]> {
            data.chunks_exact(12)
                .map(|of| std::array::from_fn(|i| read(of[i * 4..][..4].try_into().unwrap())))
                .collect()
        }
        let vertices: Vec<_> = triples(asset.vertices, f32::from_le_bytes).into_iter().map(Point::from).collect();
        if asset.convex {
            self.convex(&vertices)
        } else {
            let triangles = triples(asset.triangles, u32::from_le_bytes);
            self.triangles(&vertices, &triangles)
        }
    }
    unsafe fn shape(self, shape: &SharedShape) -> Option<Mesh> {
        if let Some(mesh) = shape.as_trimesh() {
            self.triangles(mesh.vertices(), mesh.indices())
        } else if let Some(field) = shape.as_heightfield() {
            self.heights(field)
        } else {
            let hull = shape.as_convex_polyhedron()?;
            self.convex(hull.points()).or_else(|| {
                // The hull of a flat mesh has no volume to start from. Its faces do.
                let (v, i) = hull.to_trimesh();
                self.triangles(&v, &i)
            })
        }
    }
}
#[derive(Clone, Copy)]
enum Mesh {
    Triangles(*mut PxTriangleMesh),
    Convex(*mut PxConvexMesh),
    /// The samples with the height, row and column scales.
    Heights(*mut PxHeightField, [f32; 3]),
}
impl Mesh {
    unsafe fn release(self) {
        match self {
            Mesh::Triangles(mesh) => PxTriangleMesh_release_mut(mesh),
            Mesh::Convex(mesh) => PxConvexMesh_release_mut(mesh),
            Mesh::Heights(field, _) => PxHeightField_release_mut(field),
        }
    }
}
/// What PhysX has to say goes to the log. Internal errors are no news: a flat hull is tried as a solid first, for example.
unsafe extern "C" fn report(code: PxErrorCode::Enum, message: *const i8, _file: *const i8, _line: u32, _: *const std::ffi::c_void) {
    let text = std::ffi::CStr::from_ptr(message.cast()).to_string_lossy();
    if code == PxErrorCode::eINTERNAL_ERROR {
        tracing::debug!("PhysX: {text}");
    } else {
        tracing::warn!("PhysX: {text}");
    }
}
// SAFETY: process-lifetime SDK handles, accessed only under the mutex.
// PhysX requires a single foundation even across independent test worlds.
unsafe impl Send for Sdk {}
fn sdk() -> std::sync::MutexGuard<'static, Sdk> {
    static SDK: OnceLock<Mutex<Sdk>> = OnceLock::new();
    SDK.get_or_init(|| unsafe {
        let foundation = checked(phys_PxCreateFoundation(0x04010100, get_default_allocator().cast(), create_error_callback(report, null_mut())));
        let physics = checked(physx_create_physics(foundation));
        // Like Unity. It decides the order of the triangles, and with it which side of an edge
        // stops a CharacterController.
        let mut params = PxCookingParams_new(PxPhysics_getTolerancesScale(physics));
        PxMidphaseDesc_setToDefault_mut(&mut params.midphaseDesc, PxMeshMidPhase::eBVH34);
        // Nobody asks which triangle of the original it was.
        params.suppressTriangleMeshRemapTable = true;
        // Some assets are in centimeters or less until they are scaled, and PhysX warns about their size.
        PxFoundation_setErrorLevel_mut(foundation, !PxErrorCode::eDEBUG_WARNING);
        let cooking = checked(phys_PxCreateCooking(0x04010100, foundation, &params));
        Mutex::new(Sdk {
            physics,
            kitchen: Kitchen { cooking, insertion: checked(PxPhysics_getPhysicsInsertionCallback_mut(physics)) },
            dispatcher: checked(phys_PxDefaultCpuDispatcherCreate(0, null_mut())),
            material: checked(PxPhysics_createMaterial_mut(physics, 0.6, 0.6, 0.)),
            materials: HashMap::default(),
            meshes: HashMap::default(),
            scaled: HashMap::default(),
            assets: HashMap::default(),
        })
    })
    .lock()
    .unwrap_or_else(|e| e.into_inner())
}

/// Makes PhysX cook `asset` and scale it, as Unity does, for the colliders with this shape. The
/// order of the triangles depends on where they are, so a mesh cooked with the scale in it slides
/// and climbs differently along its edges.
pub fn share(shape: &SharedShape, asset: Asset, scale: Vector<f32>) {
    // PhysX does not mirror convex meshes.
    if !asset.convex || scale.min() > 0. {
        sdk().scaled.insert(address(shape), (shape.clone(), asset, scale));
    }
}
fn address(shape: &SharedShape) -> *const () {
    std::sync::Arc::as_ptr(&shape.0).cast()
}

/// Cooks the mesh of a shape several colliders share ahead of its first use, without holding up anyone who needs PhysX in the
/// meantime. Returns whether PhysX takes the shape.
pub fn prepare(shape: &SharedShape) -> bool {
    if shape.as_cuboid().is_some() || shape.as_ball().is_some() || shape.as_capsule().is_some() {
        return true;
    }
    let key = address(shape);
    let (kitchen, asset, cooked) = {
        let sdk = sdk();
        let asset = sdk.scaled.get(&key).map(|&(_, asset, _)| asset);
        (sdk.kitchen, asset, asset.and_then(|a| sdk.assets.get(&a.key()).copied()))
    };
    // SAFETY: the kitchen lasts as long as the process. A mesh somebody else has cooked by now stays.
    unsafe {
        if let Some(asset) = asset {
            let usable = match cooked {
                Some(mesh) => mesh.is_some(),
                None => {
                    let mesh = kitchen.asset(asset);
                    match sdk().assets.entry(asset.key()) {
                        Entry::Vacant(e) => _ = e.insert(mesh),
                        Entry::Occupied(_) => mesh.into_iter().for_each(|m| m.release()),
                    }
                    mesh.is_some()
                }
            };
            if usable {
                return true;
            }
        }
        if sdk().meshes.contains_key(&key) {
            return true;
        }
        let mesh = kitchen.shape(shape);
        if let Some(mesh) = mesh {
            sdk().keep(shape, mesh);
        }
        mesh.is_some()
    }
}

fn checked<T>(p: *mut T) -> *mut T {
    assert!(
        !p.is_null(),
        "PhysX could not create {}",
        std::any::type_name::<T>()
    );
    p
}
fn vec3(v: Vector<f32>) -> PxVec3 {
    PxVec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}
fn pose(at: Isometry<f32>) -> PxTransform {
    let q = at.rotation.quaternion();
    PxTransform {
        p: vec3(at.translation.vector),
        q: PxQuat {
            x: q.i,
            y: q.j,
            z: q.k,
            w: q.w,
        },
    }
}
/// A collider's handle as the user data of its actor.
fn tag(h: ColliderHandle) -> *mut std::ffi::c_void {
    let (index, generation) = h.into_raw_parts();
    std::ptr::without_provenance_mut((u64::from(generation) << 32 | u64::from(index)) as usize)
}
fn untag(data: *mut std::ffi::c_void) -> ColliderHandle {
    let bits = data.addr() as u64;
    ColliderHandle::from_raw_parts(bits as u32, (bits >> 32) as u32)
}
fn filter(mask: u32) -> PxFilterData {
    PxFilterData {
        word0: mask,
        word1: 0,
        word2: 0,
        word3: 0,
    }
}

extern "C" {
    // These are in CctCharacterController.cpp.
    fn rustsl_set_literal(literal: bool);
    fn rustsl_drop_actor(controller: *mut PxController);
    fn rustsl_scene_changed(controller: *mut PxController, changed: *const PxBounds3, count: u32);
    fn rustsl_sphere_cast(
        controller: *mut PxController,
        start: *const PxVec3,
        radius: f32,
        dir: *const PxVec3,
        distance: f32,
        mask: u32,
        same: bool,
        out_distance: *mut f32,
        out_normal: *mut PxVec3,
    ) -> i32;
}
/// In place of a number of changes: who knows where.
const ANYWHERE: u32 = u32::MAX;

/// How far results are from those by the book, by powers of ten from a tenth of a micrometer on.
#[cfg(feature = "literal")]
#[derive(Default)]
struct Differences {
    counts: [u64; 9],
    /// Those that are of another kind, like a move that touched the ground and one that did not.
    others: u64,
}
#[cfg(feature = "literal")]
impl Differences {
    fn add(&mut self, distance: f32, other: bool) {
        let class = if distance < 1e-7 { 0 } else { (distance.log10() + 8.).floor().clamp(1., 8.) as usize };
        self.counts[class] += 1;
        self.others += u64::from(other);
    }
}
/// With `CHECK`, every move and probe is compared with one by the book.
#[cfg(feature = "literal")]
#[derive(Default)]
struct Check {
    moves: [Differences; 2],
    probes: [Differences; 2],
    /// Of the clear differences: moves that go like mine from a neighboring position and those that do not, and the same for
    /// probes.
    edges: [u64; 4],
}
#[cfg(feature = "literal")]
impl Drop for Check {
    fn drop(&mut self) {
        println!("under 1e-7, 1e-6, 1e-5, 1e-4, 1e-3, 1e-2, 1e-1, 1, more; of another kind");
        let all = self.moves.iter().chain(&self.probes);
        for (name, d) in ["moves", "moves from 1e-5 beside", "probe distances", "probe normals"].into_iter().zip(all) {
            let total = d.counts.iter().sum::<u64>().max(1) as f64;
            let shares: Vec<String> = d.counts.iter().map(|&c| format!("{c}")).collect();
            println!("{name:>24}: {} of {total}; {} ({:.4}%)", shares.join(" "), d.others, d.others as f64 / total * 100.);
        }
        let [moves, odd_moves, probes, odd_probes] = self.edges;
        println!("clear differences: moves {moves} on an edge, {odd_moves} not; probes {probes} on an edge, {odd_probes} not");
    }
}

/// The CharacterController of one player. Each has its own manager, because the
/// controllers of a manager collide with each other.
struct Controller {
    manager: *mut PxControllerManager,
    controller: *mut PxController,
    /// Radius, inner height, slope and skin the controller was made with.
    size: [f32; 4],
    mask: u32,
    /// `Scene::moves` when it last moved.
    used: u64,
    /// How many of all `Changes` it knows.
    seen: u64,
}
impl Drop for Controller {
    fn drop(&mut self) {
        unsafe { PxControllerManager_release_mut(self.manager) }
    }
}
/// Controllers idle for this many moves belong to players that left or died.
const EXPIRY: u64 = 1 << 14;

/// Where shapes came, went or moved. PhysX only counts that something changed, which costs every controller what it knows
/// about its surroundings, and in a round some door is always moving.
#[derive(Default)]
struct Changes {
    boxes: Vec<PxBounds3>,
    /// How many older ones are gone.
    gone: u64,
    /// The queries don't know the last ones yet.
    pending: bool,
}
impl Changes {
    const MOST: usize = 4096;
    unsafe fn add(&mut self, actor: *mut PxActor) {
        if self.boxes.len() == Self::MOST {
            self.boxes.drain(..Self::MOST / 2);
            self.gone += Self::MOST as u64 / 2;
        }
        let mut b = PxActor_getWorldBounds(actor, 1.);
        for (lo, hi) in [(&mut b.minimum.x, &mut b.maximum.x), (&mut b.minimum.y, &mut b.maximum.y), (&mut b.minimum.z, &mut b.maximum.z)] {
            *lo -= CHANGE_MARGIN;
            *hi += CHANGE_MARGIN;
        }
        self.boxes.push(b);
        self.pending = true;
    }
}
/// More than bounds are ever off, in meters.
const CHANGE_MARGIN: f32 = 0.02;

pub struct Scene {
    scene: *mut PxScene,
    controllers: HashMap<u64, Controller>,
    changes: Changes,
    /// Leaves it to PhysX when a controller looks at its surroundings again. The result is the same up to the last digits,
    /// so only runs that compare those with the original need it.
    literal: bool,
    #[cfg(feature = "literal")]
    check: Option<Box<Check>>,
    moves: u64,
    actors: HashMap<ColliderHandle, (*mut PxActor, Isometry<f32>)>,
    /// Colliders with a shape that PhysX does not take, such as a mesh without area. As in
    /// Unity, nothing is there.
    refused: HashSet<ColliderHandle>,
    ray: *mut PxRaycastCallback,
    sweep: *mut PxSweepCallback,
    overlap: *mut PxOverlapCallback,
}
// SAFETY: ownership transfers all actors, buffers and manager together.
// No native pointers escape. Each query requires exclusive access.
unsafe impl Send for Scene {}
impl Drop for Scene {
    fn drop(&mut self) {
        self.controllers.clear();
        unsafe {
            for a in self.actors.values() {
                PxActor_release_mut(a.0);
            }
            PxScene_release_mut(self.scene);
            delete_raycast_callback(self.ray);
            delete_sweep_callback(self.sweep);
            delete_overlap_callback(self.overlap);
        }
    }
}
impl Default for Scene {
    fn default() -> Self {
        let sdk = sdk();
        unsafe {
            let literal = cfg!(feature = "literal") && std::env::var_os("LITERAL").is_some();
            rustsl_set_literal(literal);
            let mut desc = PxSceneDesc_new(PxPhysics_getTolerancesScale(sdk.physics));
            desc.cpuDispatcher = sdk.dispatcher.cast();
            desc.filterShader = get_default_simulation_filter_shader();
            let scene = checked(PxPhysics_createScene_mut(sdk.physics, &desc));
            Self {
                scene,
                controllers: HashMap::default(),
                changes: Changes::default(),
                literal,
                #[cfg(feature = "literal")]
                check: std::env::var_os("CHECK").map(|_| Default::default()),
                moves: 0,
                actors: HashMap::default(),
                refused: HashSet::default(),
                ray: checked(create_raycast_buffer()),
                sweep: checked(create_sweep_buffer()),
                overlap: checked(create_overlap_buffer()),
            }
        }
    }
}

pub struct CapsuleMove {
    pub center: Vector<f32>,
    pub motion: Vector<f32>,
    pub height: f32,
    pub radius: f32,
    pub slope: f32,
    pub step: f32,
    pub skin: f32,
    pub min_move: f32,
    pub dt: f32,
}
#[derive(Clone, Copy)]
pub struct Contact {
    pub distance: f32,
    pub normal: Vector<f32>,
}
/// One collider touched by `Scene::sphere_cast_all`.
#[derive(Clone, Copy, Debug)]
pub struct Touch {
    pub collider: ColliderHandle,
    /// Zero when the cast starts inside the collider, with `point` unset.
    pub distance: f32,
    pub point: Vector<f32>,
}
unsafe extern "C" fn more_touches(_: *const PxSweepHit, _: u32, _: *mut std::ffi::c_void) -> bool {
    false
}
unsafe extern "C" fn query_done(_: *mut std::ffi::c_void) {}

fn set_data<T>(dst: &mut PxBoundedData, src: &[T]) {
    dst.count = src.len().try_into().unwrap();
    dst.data = src.as_ptr().cast();
    dst.stride = std::mem::size_of::<T>() as u32;
}

impl Sdk {
    // The geometry structs all have a PxGeometry base at offset zero.
    // createShape copies it and retains a reference to any cooked mesh.
    unsafe fn shape(&self, g: *const PxGeometry) -> *mut PxShape {
        PxPhysics_createShape_mut(
            self.physics,
            g,
            self.material,
            true,
            PxShapeFlags {
                mBits: PxShapeFlag::eSCENE_QUERY_SHAPE as u8,
            },
        )
    }
    /// The cooked mesh of `asset`, if PhysX takes it.
    unsafe fn asset(&mut self, asset: Asset) -> Option<Mesh> {
        let kitchen = self.kitchen;
        *self.assets.entry(asset.key()).or_insert_with(|| kitchen.asset(asset))
    }
    /// Holds on to the `mesh` of a shape for as long as others use the shape.
    unsafe fn keep(&mut self, shape: &SharedShape, mesh: Mesh) {
        if self.meshes.len().is_power_of_two() {
            self.meshes.retain(|_, (shape, mesh)| {
                let used = std::sync::Arc::strong_count(&shape.0) > 1;
                if !used {
                    mesh.release();
                }
                used
            });
        }
        if let Entry::Vacant(e) = self.meshes.entry(address(shape)) {
            e.insert((shape.clone(), mesh));
        } else {
            mesh.release();
        }
    }
    /// The new shape keeps its own reference to the mesh.
    unsafe fn mesh_shape(&self, mesh: Mesh, scale: Vector<f32>) -> *mut PxShape {
        let scale = PxMeshScale_new_2(&vec3(scale));
        match mesh {
            Mesh::Triangles(mesh) => {
                let g = PxTriangleMeshGeometry_new_1(mesh, &scale, PxMeshGeometryFlags { mBits: 0 });
                self.shape((&raw const g).cast())
            }
            Mesh::Convex(mesh) => {
                let g = PxConvexMeshGeometry_new_1(mesh, &scale, PxConvexMeshGeometryFlags { mBits: 0 });
                self.shape((&raw const g).cast())
            }
            Mesh::Heights(field, [height, row, column]) => {
                let flags = PxMeshGeometryFlags { mBits: 0 };
                let g = PxHeightFieldGeometry_new_1(field, flags, height, row, column);
                self.shape((&raw const g).cast())
            }
        }
    }
    unsafe fn convert(&mut self, shape: &SharedShape, at: &mut Isometry<f32>) -> *mut PxShape {
        if let Some(b) = shape.as_cuboid() {
            // PhysX requires positive extents even for zero-thickness panels.
            let g = PxBoxGeometry_new_2(vec3(b.half_extents.map(|v| v.max(0.00001))));
            self.shape((&raw const g).cast())
        } else if let Some(b) = shape.as_ball() {
            let g = PxSphereGeometry_new_1(b.radius);
            self.shape((&raw const g).cast())
        } else if let Some(b) = shape.as_capsule() {
            let axis = b.segment.b - b.segment.a;
            if axis.norm_squared() < 1e-12 {
                let g = PxSphereGeometry_new_1(b.radius);
                return self.shape((&raw const g).cast());
            }
            if let Some(rot) = Rotation::rotation_between(&Vector::x(), &axis) {
                at.rotation *= rot;
            }
            let g = PxCapsuleGeometry_new_1(b.radius, axis.norm() * 0.5);
            self.shape((&raw const g).cast())
        } else {
            if let Some(field) = shape.as_heightfield() {
                // PhysX starts at the first sample, parry is centered.
                let size = field.scale();
                *at *= Translation::new(size.x * -0.5, 0., size.z * -0.5);
            }
            let key = address(shape);
            if let Some(&(_, asset, scale)) = self.scaled.get(&key) {
                if let Some(mesh) = self.asset(asset) {
                    return self.mesh_shape(mesh, scale);
                }
            }
            let one = Vector::repeat(1.);
            if let Some(&(_, mesh)) = self.meshes.get(&key) {
                return self.mesh_shape(mesh, one);
            }
            let Some(mesh) = self.kitchen.shape(shape) else {
                return null_mut();
            };
            let native = self.mesh_shape(mesh, one);
            // The library of prefab shapes holds on to its own. Shapes of a
            // single collider, such as rescaled ones, disappear with it.
            if std::sync::Arc::strong_count(&shape.0) > 1 {
                self.keep(shape, mesh);
            } else {
                mesh.release();
            }
            native
        }
    }
}

impl Scene {
    pub fn evict(&mut self, h: ColliderHandle) {
        self.refused.remove(&h);
        if let Some((actor, _)) = self.actors.remove(&h) {
            unsafe {
                self.changes.add(actor);
                PxActor_release_mut(actor)
            }
        }
    }
    /// Follows a moved collider without recreating its actor. Returns whether it has one.
    pub fn relocate(&mut self, h: ColliderHandle, c: &Collider) -> bool {
        let Some(&(actor, axis)) = self.actors.get(&h) else {
            return false;
        };
        unsafe {
            self.changes.add(actor);
            PxRigidActor_setGlobalPose_mut(actor.cast(), &pose(c.position() * axis), false);
            self.changes.add(actor);
        }
        true
    }
    pub fn insert(&mut self, h: ColliderHandle, c: &Collider, mask: u32) -> bool {
        if self.actors.contains_key(&h) || self.refused.contains(&h) {
            return true;
        }
        let mut sdk = sdk();
        let mut at = *c.position();
        unsafe {
            let shape = sdk.convert(c.shared_shape(), &mut at);
            if shape.is_null() {
                self.refused.insert(h);
                return true;
            }
            PxShape_setQueryFilterData_mut(shape, &filter(mask));
            if c.contact_skin() > 0. {
                PxShape_setContactOffset_mut(shape, c.contact_skin());
            }
            let actor = checked(PxPhysics_createRigidStatic_mut(sdk.physics, &pose(at)));
            let attached = PxRigidActor_attachShape_mut(actor.cast(), shape);
            PxShape_release_mut(shape);
            if !attached {
                PxActor_release_mut(actor.cast());
                return false;
            }
            (*actor.cast::<PxActor>()).userData = tag(h);
            PxScene_addActor_mut(self.scene, actor.cast(), null_mut());
            self.changes.add(actor.cast());
            self.actors.insert(h, (actor.cast(), c.position().inverse() * at));
        }
        true
    }
    /// The controller of `owner` at the start of a move. It keeps the triangles
    /// around it until the static scene changes, like the original's.
    unsafe fn controller(&mut self, owner: u64, m: &CapsuleMove, mask: u32) -> Option<*mut PxController> {
        self.moves += 1;
        if self.moves.is_multiple_of(EXPIRY) {
            let oldest = self.moves - EXPIRY;
            self.controllers.retain(|_, c| c.used > oldest);
        }
        let height = (m.height - 2. * m.radius).max(0.0001);
        let size = [m.radius, height, m.slope, m.skin];
        let position = PxExtendedVec3 { x: m.center.x.into(), y: m.center.y.into(), z: m.center.z.into() };
        let step = m.step.min(m.height);
        self.tell(owner);
        if let Some(c) = self.controllers.get_mut(&owner) {
            if [c.size[0], c.size[2], c.size[3]] == [size[0], size[2], size[3]] {
                if c.size[1] != height {
                    PxCapsuleController_setHeight_mut(c.controller.cast(), height);
                    c.size[1] = height;
                }
                let last = PxController_getPosition(c.controller);
                let jump = m.center - vector![(*last).x as f32, (*last).y as f32, (*last).z as f32];
                // The triangles around another place would come in another order.
                if c.mask != mask || jump.norm_squared() > 1e-6 {
                    PxController_invalidateCache_mut(c.controller);
                    c.mask = mask;
                }
                PxController_setStepOffset_mut(c.controller, step);
                PxController_setPosition_mut(c.controller, &position);
                c.used = self.moves;
                return Some(c.controller);
            }
            self.controllers.remove(&owner);
        }
        let material = sdk().material;
        let manager = checked(phys_PxCreateControllerManager(self.scene, false));
        PxControllerManager_setOverlapRecoveryModule_mut(manager, true);
        PxControllerManager_setPreciseSweeps_mut(manager, true);
        let d = checked(PxCapsuleControllerDesc_new_alloc());
        (*d).material = material;
        (*d).position = position;
        (*d).radius = m.radius;
        (*d).height = height;
        (*d).slopeLimit = m.slope.to_radians().cos().max(0.);
        (*d).stepOffset = step;
        (*d).contactOffset = m.skin;
        // Like Unity: the round bottom of the capsule does not climb what is above the step offset.
        (*d).climbingMode = PxCapsuleClimbingMode::eCONSTRAINED;
        let controller = PxControllerManager_createController_mut(manager, d.cast());
        PxCapsuleControllerDesc_delete(d);
        if controller.is_null() {
            PxControllerManager_release_mut(manager);
            return None;
        }
        // Nothing here looks for it: players don't collide with each other, and every query is for static shapes.
        rustsl_drop_actor(controller);
        self.controllers.insert(owner, Controller { manager, controller, size, mask, used: self.moves, seen: u64::MAX });
        Some(controller)
    }
    /// Tells the controller of `owner` where the scene changed.
    fn tell(&mut self, owner: u64) {
        let (changes, scene) = (&mut self.changes, self.scene);
        let Some(c) = self.controllers.get_mut(&owner) else {
            return;
        };
        unsafe {
            if !self.literal && std::mem::take(&mut changes.pending) {
                PxScene_flushQueryUpdates_mut(scene);
            }
            let total = changes.gone + changes.boxes.len() as u64;
            if c.seen == total {
                return;
            }
            let new = c.seen.checked_sub(changes.gone).and_then(|i| changes.boxes.get(i as usize..));
            match new {
                Some(new) => rustsl_scene_changed(c.controller, new.as_ptr(), new.len() as u32),
                None => rustsl_scene_changed(c.controller, null(), ANYWHERE),
            }
            c.seen = total;
        }
    }
    /// CharacterController.Move of `owner`.
    pub fn move_capsule(&mut self, owner: u64, m: &CapsuleMove, mask: u32) -> Option<(Vector<f32>, u8)> {
        #[cfg(feature = "literal")]
        if self.check.is_some() {
            return self.checked_move(owner, m, mask);
        }
        self.unchecked_move(owner, m, mask)
    }
    fn unchecked_move(&mut self, owner: u64, m: &CapsuleMove, mask: u32) -> Option<(Vector<f32>, u8)> {
        if !m
            .center
            .iter()
            .chain(m.motion.iter())
            .all(|v| v.is_finite())
            || m.dt <= 0.
            || m.radius <= 0.
            || m.skin <= 0.
        {
            return None;
        }
        unsafe {
            let controller = self.controller(owner, m, mask)?;
            let data = filter(mask);
            let mut filters = PxControllerFilters_new(&data, null_mut(), null_mut());
            filters.mFilterFlags.mBits = PxQueryFlag::eSTATIC as u16;
            let flags = PxController_move_mut(
                controller,
                &vec3(m.motion),
                m.min_move,
                m.dt,
                &filters,
                null(),
            );
            let p = *PxController_getPosition(controller);
            Some((vector![p.x as f32, p.y as f32, p.z as f32], flags.mBits))
        }
    }
    pub fn raycast(&mut self, origin: Vector<f32>, motion: Vector<f32>, mask: u32) -> bool {
        let Some(dir) = motion.try_normalize(1e-6) else {
            return false;
        };
        unsafe {
            let f = PxQueryFilterData_new_1(
                &filter(mask),
                PxQueryFlags {
                    mBits: PxQueryFlag::eSTATIC as u16,
                },
            );
            PxScene_raycast(
                self.scene,
                &vec3(origin),
                &vec3(dir),
                motion.norm(),
                self.ray,
                PxHitFlags {
                    mBits: PxHitFlag::eDEFAULT as u16,
                },
                &f,
                null_mut(),
                null(),
            ) && (*self.ray).hasBlock
                && (*self.ray).block.distance > 0.
        }
    }
    /// Physics.Raycast: the nearest collider, ignoring those around the origin.
    pub fn raycast_hit(&mut self, origin: Vector<f32>, motion: Vector<f32>, mask: u32) -> Option<Touch> {
        if !self.raycast(origin, motion, mask) {
            return None;
        }
        let hit = unsafe { (*self.ray).block };
        let collider = unsafe { untag((*hit.actor.cast::<PxActor>()).userData) };
        let point = vector![hit.position.x, hit.position.y, hit.position.z];
        Some(Touch { collider, distance: hit.distance, point })
    }
    pub fn overlap(&mut self, center: Vector<f32>, radius: f32, mask: u32) -> bool {
        unsafe {
            let f = PxQueryFilterData_new_1(
                &filter(mask),
                PxQueryFlags {
                    mBits: (PxQueryFlag::eSTATIC | PxQueryFlag::eANY_HIT) as u16,
                },
            );
            let g = PxSphereGeometry_new_1(radius);
            PxScene_overlap(
                self.scene,
                (&raw const g).cast(),
                &PxTransform_new_1(&vec3(center)),
                self.overlap,
                &f,
                null_mut(),
            )
        }
    }
    /// Physics.SphereCastNonAlloc with a 32 hit buffer, in no defined order.
    pub fn sphere_cast_all(
        &mut self,
        start: Vector<f32>,
        radius: f32,
        motion: Vector<f32>,
        mask: u32,
    ) -> Vec<Touch> {
        let Some(dir) = motion.try_normalize(1e-6) else {
            return Vec::new();
        };
        unsafe {
            let f = PxQueryFilterData_new_1(
                &filter(mask),
                PxQueryFlags {
                    mBits: (PxQueryFlag::eSTATIC | PxQueryFlag::eNO_BLOCK) as u16,
                },
            );
            let g = PxSphereGeometry_new_1(radius);
            let mut buffer = [std::mem::zeroed::<PxSweepHit>(); 32];
            let callback = checked(create_sweep_callback(
                more_touches,
                query_done,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                null_mut(),
            ));
            PxScene_sweep(
                self.scene,
                (&raw const g).cast(),
                &PxTransform_new_1(&vec3(start)),
                &vec3(dir),
                motion.norm(),
                callback,
                PxHitFlags {
                    mBits: PxHitFlag::eDEFAULT as u16,
                },
                &f,
                null_mut(),
                null(),
                0.,
            );
            let count = ((*callback).nbTouches as usize).min(buffer.len());
            delete_sweep_callback(callback);
            buffer[..count]
                .iter()
                .map(|h| {
                    let point = vector![h.position.x, h.position.y, h.position.z];
                    Touch {
                        collider: untag((*h.actor.cast::<PxActor>()).userData),
                        distance: h.distance.max(0.),
                        point: if h.distance > 0. { point } else { Vector::zeros() },
                    }
                })
                .collect()
        }
    }
    /// The same move by the book, and once more from a hundredth of a millimeter beside, to see what a difference in the last
    /// digits does. Both have controllers of their own. Where the results differ, moves by the book from the neighboring
    /// representable positions tell whether the place decides between the two on its last digit.
    #[cfg(feature = "literal")]
    fn checked_move(&mut self, owner: u64, m: &CapsuleMove, mask: u32) -> Option<(Vector<f32>, u8)> {
        let by_the_book = |scene: &mut Self, copy: u64, aside: Vector<f32>| {
            unsafe { rustsl_set_literal(true) };
            let literal = std::mem::replace(&mut scene.literal, true);
            let moved = scene.unchecked_move(owner | copy << 60, &CapsuleMove { center: m.center + aside, ..*m }, mask);
            unsafe { rustsl_set_literal(literal) };
            scene.literal = literal;
            moved.map(|(center, flags)| (center - aside, flags & 7))
        };
        let expected = by_the_book(self, 1, Vector::zeros());
        let beside = by_the_book(self, 2, vector![1e-5, 0., -1e-5]);
        let moved = self.unchecked_move(owner, m, mask);
        let (Some(a), Some(b), Some(c)) = (expected, moved, beside) else {
            return moved;
        };
        let differ = |x: &(Vector<f32>, u8), y: &(Vector<f32>, u8)| (x.0 - y.0).norm() > 1e-3 || x.1 & 7 != y.1 & 7;
        if differ(&a, &b) {
            let digit = m.center.map(|v| (v.abs() * f32::EPSILON).max(1e-6));
            let near = (0..27).map(|i| digit.component_mul(&vector![(i % 3) as f32 - 1., (i / 3 % 3) as f32 - 1., (i / 9) as f32 - 1.]));
            let same = near.filter_map(|aside| by_the_book(self, 3, aside)).filter(|r| !differ(r, &b)).count();
            self.check.as_mut().unwrap().edges[usize::from(same == 0)] += 1;
            if same == 0 {
                println!("MOVE owner {owner} at {:?} motion {:?} step {} mask {mask:x}: by the book {:?} {}, mine {:?} {}",
                    m.center, m.motion, m.step, a.0 - m.center, a.1, b.0 - m.center, b.1);
            }
        }
        let check = self.check.as_mut().unwrap();
        check.moves[0].add((a.0 - b.0).norm(), a.1 & 7 != b.1 & 7);
        check.moves[1].add((a.0 - c.0).norm(), a.1 & 7 != c.1 & 7);
        moved
    }
    /// `sphere_cast` right where the player `owner` is, who asks the same again and again. If the player moves with the mask
    /// `same`, that stands for the same shapes.
    pub fn sphere_cast_near(&mut self, owner: u64, start: Vector<f32>, radius: f32, motion: Vector<f32>, [mask, same]: [u32; 2]) -> Option<Contact> {
        self.tell(owner);
        if let Some(c) = self.controllers.get(&owner) {
            let dir = motion.try_normalize(1e-6)?;
            let (mut distance, mut normal) = (0., vec3(Vector::zeros()));
            // SAFETY: the controller lives as long as its entry and knows of every shape that is gone.
            let found = unsafe {
                rustsl_sphere_cast(c.controller, &vec3(start), radius, &vec3(dir), motion.norm(), mask, c.mask == same, &mut distance, &mut normal)
            };
            #[cfg(feature = "literal")]
            if let Some(mut check) = self.check.take() {
                let scene = self.sphere_cast(start, radius, motion, mask);
                let normal = vector![normal.x, normal.y, normal.z];
                if let (Some(s), 1) = (scene, found) {
                    check.probes[0].add((s.distance - distance).abs(), false);
                    check.probes[1].add((s.normal - normal).norm(), false);
                    let differ = |s: &Contact| (s.distance - distance).abs() > 1e-3 || (s.normal - normal).norm() > 0.02;
                    if differ(&s) {
                        let digit = start.map(|v| (v.abs() * f32::EPSILON).max(1e-6));
                        let near = (0..27).map(|i| digit.component_mul(&vector![(i % 3) as f32 - 1., (i / 3 % 3) as f32 - 1., (i / 9) as f32 - 1.]));
                        let same = near.filter_map(|aside| self.sphere_cast(start + aside, radius, motion, mask)).filter(|r| !differ(r)).count();
                        check.edges[2 + usize::from(same == 0)] += 1;
                        if same == 0 {
                            println!("PROBE owner {owner} at {start:?} radius {radius} motion {motion:?}: scene {} {:?}, mine {distance} {normal:?}", s.distance, s.normal);
                        }
                    }
                } else if found >= 0 {
                    check.probes[0].add(0., scene.is_some());
                }
                self.check = Some(check);
            }
            match found {
                0 => return None,
                1 => return Some(Contact { distance, normal: vector![normal.x, normal.y, normal.z] }),
                _ => {}
            }
        }
        self.sphere_cast(start, radius, motion, mask)
    }
    pub fn sphere_cast(
        &mut self,
        start: Vector<f32>,
        radius: f32,
        motion: Vector<f32>,
        mask: u32,
    ) -> Option<Contact> {
        let dir = motion.try_normalize(1e-6)?;
        unsafe {
            let f = PxQueryFilterData_new_1(
                &filter(mask),
                PxQueryFlags {
                    mBits: PxQueryFlag::eSTATIC as u16,
                },
            );
            let g = PxSphereGeometry_new_1(radius);
            if !PxScene_sweep(
                self.scene,
                (&raw const g).cast(),
                &PxTransform_new_1(&vec3(start)),
                &vec3(dir),
                motion.norm(),
                self.sweep,
                PxHitFlags {
                    mBits: (PxHitFlag::eDEFAULT | PxHitFlag::eMTD) as u16,
                },
                &f,
                null_mut(),
                null(),
                0.,
            ) || !(*self.sweep).hasBlock
            {
                return None;
            }
            let h = (*self.sweep).block;
            Some(Contact {
                distance: h.distance,
                normal: vector![h.normal.x, h.normal.y, h.normal.z],
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_controller_climbs_steps_but_not_with_its_round_bottom() {
        // How high somebody ends up after walking against a block of this height.
        let walk = |top: f32| {
            let (mut set, mut scene) = (ColliderSet::new(), Scene::default());
            for (at, half) in [([0., -0.5, 0.], [5., 0.5, 5.]), ([3., top * 0.5, 0.], [2., top * 0.5, 2.])] {
                let h = set.insert(ColliderBuilder::cuboid(half[0], half[1], half[2]).translation(at.into()));
                assert!(scene.insert(h, &set[h], 1));
            }
            let mut center = vector![0., 0.96, 0.];
            for _ in 0..60 {
                let m = CapsuleMove {
                    center, motion: vector![0.05, -0.167, 0.013],
                    height: 1.8, radius: 0.36, slope: 45., step: 0.22, skin: 0.06, min_move: 0.001, dt: 1. / 60.,
                };
                center = scene.move_capsule(1, &m, 1).unwrap().0;
            }
            center.y - 0.96
        };
        assert!((walk(0.25) - 0.25).abs() < 0.01, "{}", walk(0.25));
        // Above the step offset and the skin, but still within reach of the round bottom.
        for top in [0.3, 0.35] {
            assert!(walk(top).abs() < 0.01, "{top}: {}", walk(top));
        }
    }

    #[test]
    fn a_terrain_is_where_its_triangles_are() {
        const SOLID: u32 = 1;
        // Different on both axes, so that swapped or mirrored ones do not match.
        let heights = DMatrix::from_fn(9, 5, |i, j| ((i * 7 + j * j * 5) % 11) as f32 / 11.);
        let terrain = SharedShape::heightfield(heights, vector![20., 6., 16.]);
        let (points, faces) = terrain.as_heightfield().unwrap().to_trimesh();
        let turn = Isometry::new(vector![3., 10., -4.], vector![0., 0.6, 0.]);
        let scene = |shape: SharedShape| {
            let (mut set, mut scene) = (ColliderSet::new(), Scene::default());
            let h = set.insert(ColliderBuilder::new(shape).position(turn));
            assert!(scene.insert(h, &set[h], SOLID));
            assert!(scene.relocate(h, &set[h]));
            scene
        };
        let (mut terrain, mut mesh) = (scene(terrain), scene(SharedShape::trimesh(points, faces)));
        let mut hits = 0;
        for i in 0..400 {
            let from = vector![(i % 20) as f32 * 1.3 - 9.5, 30., (i / 20) as f32 * 1.3 - 16.5];
            let motion = vector![0.7, -30., 0.4];
            let [a, b] = [&mut terrain, &mut mesh].map(|s| s.raycast_hit(from, motion, SOLID).map(|t| t.distance));
            assert_eq!(a.is_some(), b.is_some(), "{from}");
            let [a, b] = [a, b].map(Option::unwrap_or_default);
            assert!((a - b).abs() < 2e-3, "{from}: {a} {b}");
            hits += i32::from(a > 0.);
            let [a, b] = [&mut terrain, &mut mesh].map(|s| s.sphere_cast(from, 0.4, motion, SOLID).map(|t| t.distance));
            // On edges this steep both are up to a centimeter off the exact distance.
            assert!((a.unwrap_or_default() - b.unwrap_or_default()).abs() < 1e-2, "{from}: {a:?} {b:?}");
        }
        assert!(hits > 150, "{hits}");
    }

    #[test]
    fn the_surface_terrain_does_not_hold_up_a_frame() {
        let terrain = SharedShape::heightfield(DMatrix::repeat(1025, 1025, 0.5), vector![145., 26., 145.]);
        let (mut set, mut scene) = (ColliderSet::new(), Scene::default());
        let h = set.insert(ColliderBuilder::new(terrain));
        // About 20 ms. The same triangles as a mesh took over ten seconds.
        let start = std::time::Instant::now();
        assert!(scene.insert(h, &set[h], 1));
        assert!(start.elapsed().as_secs_f32() < 2., "{:?}", start.elapsed());
    }

    #[test]
    fn colliders_share_meshes_and_flat_hulls_stay_solid() {
        const SOLID: u32 = 1;
        // PhysX inflates a hull that is flat along an axis, and gives up on tilted ones.
        let quad = [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]].map(|[x, z]| point![x, x * 0.5 + z * 0.3, z]);
        let hull = SharedShape::convex_hull(&quad).unwrap();
        let mesh = SharedShape::trimesh(quad.to_vec(), vec![[0, 2, 1], [0, 3, 2]]);
        let (mut set, mut scene) = (ColliderSet::new(), Scene::default());
        let placed: Vec<_> = [&hull, &mesh, &hull, &mesh]
            .into_iter()
            .enumerate()
            .map(|(i, shape)| {
                let at = vector![i as f32 * 10., i as f32, 0.];
                let h = set.insert(ColliderBuilder::new(shape.clone()).translation(at));
                assert!(scene.insert(h, &set[h], SOLID));
                (h, at)
            })
            .collect();
        for (h, at) in placed {
            let above = at + vector![0.3, 2., 0.2];
            let hit = scene.raycast_hit(above, vector![0., -5., 0.], SOLID).unwrap();
            assert_eq!(hit.collider, h);
            assert!((hit.distance - 1.79).abs() < 1e-3, "{hit:?}");
            let touched = scene.sphere_cast_all(above, 0.1, vector![0., -5., 0.], SOLID);
            assert_eq!(touched.iter().map(|t| t.collider).collect::<Vec<_>>(), [h]);
        }
        // A mesh without area is nowhere, and does not get in the way of the others.
        let line = SharedShape::trimesh(vec![point![-1., 0., 0.], point![0., 0., 0.], point![1., 0., 0.]], vec![[0, 1, 2]]);
        assert!(!prepare(&line) && prepare(&mesh));
        let h = set.insert(ColliderBuilder::new(line).translation(vector![0., 100., 0.]));
        assert!(scene.insert(h, &set[h], SOLID) && scene.insert(h, &set[h], SOLID));
        assert!(scene.sphere_cast(vector![0., 102., 0.], 0.3, vector![0., -4., 0.], SOLID).is_none());
        let shared = |shape: &SharedShape| sdk().meshes.contains_key(&address(shape));
        assert!(shared(&hull) && shared(&mesh));
    }
}
