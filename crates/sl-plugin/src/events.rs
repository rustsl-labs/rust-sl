//! What happens in the game.
//!
//! Most things have two events. The one ending in `-ing` comes before: it can be cancelled with
//! `cancel`, and the fields its text names can be changed. The other one comes after, once
//! it has really happened.
use crate::api::*;
use crate::command::CommandOrigin;
use crate::math::{Color, Vec3};
use crate::settings::SettingAnswer;
use crate::types::*;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

#[doc(hidden)]
pub trait Event: Serialize + DeserializeOwned + 'static {
    const ID: u32;
    const NAME: &'static str;
    /// The place in [`EVENTS`].
    const INDEX: usize;
    /// Whether the server looks at what the handlers changed.
    const MUTABLE: bool;
}

/// Damage a player takes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Damage {
    pub kind: DamageKind,
    /// The amount before armour and effects. -1 kills whatever the health is.
    pub amount: f32,
    pub hitbox: Hitbox,
    pub weapon: Option<ItemType>,
    /// A text that says what happened.
    pub reason: String,
}

macro_rules! mutable {
    (after) => {
        false
    };
    ($other:ident) => {
        true
    };
}
macro_rules! cancellable {
    (cancel) => {
        true
    };
    ($other:ident) => {
        false
    };
}
macro_rules! event {
    ($(#[$meta:meta])* cancel $name:ident { $($(#[$fmeta:meta])* $field:ident: $ty:ty),* }) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        pub struct $name {
            $($(#[$fmeta])* pub $field: $ty,)*
            /// False if a handler cancelled this.
            pub allowed: bool,
        }
        impl $name {
            /// Keeps this from happening.
            pub fn cancel(&mut self) {
                self.allowed = false;
            }
        }
    };
    ($(#[$meta:meta])* $kind:ident $name:ident { $($(#[$fmeta:meta])* $field:ident: $ty:ty),* }) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        pub struct $name { $($(#[$fmeta])* pub $field: $ty,)* }
    };
}
macro_rules! events {
    ($($(#[$meta:meta])* $kind:ident $name:ident { $($(#[$fmeta:meta])* $field:ident: $ty:ty),* $(,)? })*) => {
        #[allow(clippy::upper_case_acronyms)]
        enum Index { $($name),* }
        /// The number and the name of every event.
        #[doc(hidden)]
        pub const EVENTS: &[(u32, &str)] = &[$(($name::ID, $name::NAME)),*];
        /// Reads an event and writes it again. For the tests of the API in other languages.
        #[doc(hidden)]
        pub fn canonical_event(index: usize, data: &[u8]) -> Option<Vec<u8>> {
            const READ: &[fn(&[u8]) -> postcard::Result<Vec<u8>>] = &[$(|data| canonical_as::<$name>(data)),*];
            READ.get(index)?(data).ok()
        }
        /// Which events of [`EVENTS`] can be cancelled.
        #[doc(hidden)]
        pub const CANCELLABLE: &[bool] = &[$(cancellable!($kind)),*];
        $(
            event!($(#[$meta])* $kind $name { $($(#[$fmeta])* $field: $ty),* });
            impl Event for $name {
                const ID: u32 = crate::abi::id(concat!(stringify!($kind), stringify!($name), "{", $(stringify!($field), ":", stringify!($ty), ",",)* "}"));
                const NAME: &'static str = stringify!($name);
                const INDEX: usize = Index::$name as usize;
                const MUTABLE: bool = mutable!($kind);
            }
        )*
    };
}

events! {
    // --- The server and the round.
    /// Every frame, with the seconds since the last one. A [`timer`](crate::timer) is cheaper
    /// for anything that can wait.
    after ServerTick { delta: f32 }
    /// The facility is there and players can join.
    after WaitingForPlayers {}
    /// Cancelling makes everybody wait for the whole lobby time again.
    cancel RoundStarting {}
    after RoundStarted {}
    /// The server looks whether the round is over, every few seconds. Change `can_end`.
    change RoundEndCheck { can_end: bool }
    /// Change `leading`, the team that wins.
    cancel RoundEnding { leading: LeadingTeam }
    after RoundEnded { leading: LeadingTeam }
    /// The round is over and everybody reconnects. Handles of this round stop working.
    after RoundRestarted {}
    after ServerShutdown {}
    /// Change `seed`. Cancelling keeps the random one.
    cancel MapGenerating { seed: i32 }
    after MapGenerated { seed: i32 }
    /// Somebody uses a command, of the game or of a plugin. Change `name` and `args`.
    cancel CommandExecuting { player: Option<Player>, origin: CommandOrigin, name: String, args: Vec<String> }
    /// Change `response`, what the sender gets to read.
    change CommandExecuted {
        player: Option<Player>,
        origin: CommandOrigin,
        name: String,
        args: Vec<String>,
        success: bool,
        response: String,
    }
    /// A ban goes to the list. Change `ban`.
    cancel BanIssuing { ban: Ban }
    after BanIssued { ban: Ban }
    cancel BanRevoking { kind: BanKind, id: String }
    after BanRevoked { kind: BanKind, id: String }
    /// An admin writes in the admin chat. Change `message`.
    cancel AdminChatSending { player: Option<Player>, message: String }
    after AdminChatSent { player: Option<Player>, message: String }
    /// Another plugin called [`server::publish`].
    after PluginMessage { topic: String, data: Vec<u8> }

    // --- Joining and leaving.
    /// Somebody asks to join and the server is about to let them. Change `reason`, the text
    /// they get when this is cancelled.
    cancel PlayerPreAuthenticating { user_id: String, ip_address: String, country: String, reason: String }
    /// A player is in and their account is checked.
    after PlayerJoined { player: Player }
    /// The player is leaving but still there.
    after PlayerLeft { player: Player }
    /// Change `reason`.
    cancel PlayerKicking { player: Player, issuer: Option<Player>, reason: String }
    after PlayerKicked { player: Player, issuer: Option<Player>, reason: String }
    /// Change `seconds` and `reason`.
    cancel PlayerBanning { player: Player, issuer: Option<Player>, seconds: u64, reason: String }
    after PlayerBanned { player: Player, issuer: Option<Player>, seconds: u64, reason: String }
    cancel PlayerMuting { player: Player, intercom: bool }
    after PlayerMuted { player: Player, intercom: bool }
    cancel PlayerUnmuting { player: Player, intercom: bool }
    after PlayerUnmuted { player: Player, intercom: bool }
    /// A player reports another one to the admins of the server. Change `reason`.
    cancel PlayerReporting { player: Player, target: Player, reason: String }
    after PlayerReported { player: Player, target: Player, reason: String }
    /// A player reports a cheater to the global moderators.
    cancel CheaterReporting { player: Player, target: Player, reason: String }
    after CheaterReported { player: Player, target: Player, reason: String }
    /// Change `name`, the display name.
    cancel PlayerChangingNickname { player: Player, old: Option<String>, name: Option<String> }
    after PlayerChangedNickname { player: Player, old: Option<String>, name: Option<String> }
    /// Change `group`, the name in the Remote Admin config.
    cancel PlayerChangingGroup { player: Player, group: Option<String> }
    after PlayerChangedGroup { player: Player, group: Option<String> }
    cancel PlayerChangingBadge { player: Player, visible: bool }
    after PlayerChangedBadge { player: Player, visible: bool }
    /// A player changed one of the settings of [`settings::define`], or sends what they have
    /// chosen before.
    after PlayerChangedSetting { player: Player, id: i32, answer: SettingAnswer }
    after PlayerGotAchievement { player: Player, achievement: Achievement }

    // --- Roles and life.
    /// Change `role`, `reason` and `flags`.
    cancel PlayerChangingRole {
        player: Player,
        old: RoleTypeId,
        role: RoleTypeId,
        reason: RoleChangeReason,
        flags: SpawnFlags,
    }
    after PlayerChangedRole { player: Player, old: RoleTypeId, role: RoleTypeId, reason: RoleChangeReason, flags: SpawnFlags }
    /// Change `position` and `yaw`. Cancelling leaves the player where they are.
    cancel PlayerSpawning { player: Player, role: RoleTypeId, position: Vec3, yaw: f32 }
    after PlayerSpawned { player: Player, role: RoleTypeId, position: Vec3, yaw: f32 }
    /// A new role brings items and ammo. Change `items`, `ammo` and `clear`, whether the old
    /// items go away.
    cancel PlayerReceivingLoadout { player: Player, items: Vec<ItemType>, ammo: Vec<(ItemType, u16)>, clear: bool }
    after PlayerReceivedLoadout { player: Player, items: Vec<ItemType>, ammo: Vec<(ItemType, u16)>, clear: bool }
    /// Change `damage.amount`.
    cancel PlayerHurting { player: Player, attacker: Option<Player>, damage: Damage }
    /// `damage.amount` is what was left after armour and effects.
    after PlayerHurt { player: Player, attacker: Option<Player>, damage: Damage }
    /// Cancelling keeps the player alive, with 1 health if nothing is left.
    cancel PlayerDying { player: Player, attacker: Option<Player>, damage: Damage }
    /// The player is a spectator now. `old` and `position` are from before.
    after PlayerDied { player: Player, attacker: Option<Player>, damage: Damage, old: RoleTypeId, position: Vec3 }
    cancel RagdollSpawning { player: Player, role: RoleTypeId, damage: Damage }
    after RagdollSpawned { player: Player, ragdoll: Ragdoll, damage: Damage }
    /// Change `role`, or `scenario`, which is what the player reads about it. With `None` nobody escapes. If this is cancelled it comes again
    /// in every frame the player stays there.
    cancel PlayerEscaping { player: Player, old: RoleTypeId, role: RoleTypeId, scenario: EscapeScenario }
    after PlayerEscaped { player: Player, old: RoleTypeId, role: RoleTypeId, scenario: EscapeScenario }
    cancel PlayerCuffing { player: Player, target: Player }
    after PlayerCuffed { player: Player, target: Player }
    /// `player` is `None` if nobody unties them, like when the captor is gone.
    cancel PlayerUncuffing { player: Option<Player>, target: Player }
    after PlayerUncuffed { player: Option<Player>, target: Player }
    /// Change `intensity` and `seconds`.
    cancel PlayerUpdatingEffect { player: Player, effect: Effect, old: u8, intensity: u8, seconds: f32 }
    after PlayerUpdatedEffect { player: Player, effect: Effect, old: u8, intensity: u8, seconds: f32 }
    after HumeShieldBroken { player: Player }
    after PlayerChangedSpectator { player: Player, old: Option<Player>, target: Option<Player> }

    // --- Moving around.
    after PlayerJumped { player: Player, strength: f32 }
    after PlayerChangedMovement { player: Player, old: MovementState, state: MovementState }
    after PlayerChangedRoom { player: Player, old: Option<Room>, room: Option<Room> }
    after PlayerChangedZone { player: Player, old: FacilityZone, zone: FacilityZone }
    cancel PlayerTogglingNoclip { player: Player, enabled: bool }
    after PlayerToggledNoclip { player: Player, enabled: bool }
    cancel PlayerEnteringPocket { player: Player }
    after PlayerEnteredPocket { player: Player }
    /// A player goes through an exit. Change `success`: a wrong exit kills.
    cancel PlayerLeavingPocket { player: Player, success: bool }
    after PlayerLeftPocket { player: Player, success: bool }
    /// Comes again every frame while the player stays, if it is cancelled.
    cancel PlayerEnteringHazard { player: Player, hazard: Hazard }
    after PlayerEnteredHazard { player: Player, hazard: Hazard }
    after PlayerLeftHazard { player: Player, hazard: Hazard }

    // --- Voice.
    /// Somebody speaks. Comes with every packet, 100 times per second.
    cancel PlayerSendingVoice { player: Player }
    /// `player` is about to hear `sender`. Comes once per packet and listener.
    cancel PlayerReceivingVoice { player: Player, sender: Player }
    /// Comes again every frame while the player speaks, if it is cancelled.
    cancel PlayerUsingIntercom { player: Player, state: IntercomState }
    after PlayerUsedIntercom { player: Option<Player>, state: IntercomState }

    // --- Items.
    /// `kind` is what the player takes in the hands.
    cancel PlayerChangingItem { player: Player, old: Option<Item>, item: Option<Item> }
    after PlayerChangedItem { player: Player, old: Option<Item>, item: Option<Item> }
    /// Change `throw`, whether the item flies away instead of falling.
    cancel PlayerDroppingItem { player: Player, item: Item, kind: ItemType, throw: bool }
    after PlayerDroppedItem { player: Player, pickup: Pickup, kind: ItemType, throw: bool }
    /// Change `amount`.
    cancel PlayerDroppingAmmo { player: Player, kind: ItemType, amount: u16 }
    after PlayerDroppedAmmo { player: Player, kind: ItemType, amount: u16, pickup: Pickup }
    /// A player starts to take something: items, ammo, armour or candies.
    cancel PlayerSearchingPickup { player: Player, pickup: Pickup, kind: ItemType }
    /// The time is over and the pickup becomes the player's, whatever it is.
    cancel PlayerPickingUp { player: Player, pickup: Pickup, kind: ItemType }
    after PlayerPickedUp { player: Player, item: Option<Item>, kind: ItemType }
    cancel PlayerUsingItem { player: Player, item: Item, kind: ItemType }
    after PlayerUsedItem { player: Player, item: Item, kind: ItemType }
    cancel PlayerCancellingItem { player: Player, item: Item, kind: ItemType }
    after PlayerCancelledItem { player: Player, item: Item, kind: ItemType }
    /// Change `full_force`.
    cancel PlayerThrowingProjectile { player: Player, item: Item, kind: ItemType, full_force: bool }
    after PlayerThrewProjectile { player: Player, pickup: Pickup, kind: ItemType, full_force: bool }
    /// Change `tails`.
    cancel PlayerFlippingCoin { player: Player, item: Item, tails: bool }
    after PlayerFlippedCoin { player: Player, item: Item, tails: bool }
    cancel PlayerInspectingItem { player: Player, item: Item }
    after PlayerInspectedItem { player: Player, item: Item }
    /// A flashlight or lantern. Change `enabled`.
    cancel PlayerTogglingLight { player: Player, item: Item, enabled: bool }
    after PlayerToggledLight { player: Player, item: Item, enabled: bool }
    cancel PlayerTogglingRadio { player: Player, item: Item, enabled: bool }
    after PlayerToggledRadio { player: Player, item: Item, enabled: bool }
    /// Change `range`: 0 is short and 1 is long.
    cancel PlayerChangingRadioRange { player: Player, item: Item, range: u8 }
    after PlayerChangedRadioRange { player: Player, item: Item, range: u8 }
    /// Takes candies from the bowl. Change `candy` and `lose_hands`.
    cancel PlayerTakingCandy { player: Player, uses: u32, candy: Candy, lose_hands: bool }
    after PlayerTookCandy { player: Player, uses: u32, candy: Candy, lose_hands: bool }

    // --- Firearms.
    cancel PlayerShooting { player: Player, item: Item, kind: ItemType }
    after PlayerShot { player: Player, item: Item, kind: ItemType }
    cancel PlayerDryFiring { player: Player, item: Item }
    after PlayerDryFired { player: Player, item: Item }
    cancel PlayerReloading { player: Player, item: Item }
    after PlayerReloaded { player: Player, item: Item }
    cancel PlayerUnloading { player: Player, item: Item }
    after PlayerUnloaded { player: Player, item: Item }
    after PlayerAimed { player: Player, item: Item, aiming: bool }
    /// Change `code`.
    cancel PlayerChangingAttachments { player: Player, item: Item, old: u32, code: u32 }
    after PlayerChangedAttachments { player: Player, item: Item, old: u32, code: u32 }
    /// The light of a firearm. Change `enabled`.
    cancel PlayerTogglingWeaponLight { player: Player, item: Item, enabled: bool }
    after PlayerToggledWeaponLight { player: Player, item: Item, enabled: bool }
    /// Change `size`.
    cancel HitmarkerSending { player: Player, size: f32 }
    after HitmarkerSent { player: Player, size: f32 }
    /// Change `amount`.
    cancel WindowDamaging { player: Option<Player>, window: Window, amount: f32 }
    after WindowDamaged { player: Option<Player>, window: Window, amount: f32 }
    /// Change `amount`.
    cancel ShootingTargetDamaging { player: Player, toy: Toy, amount: f32 }
    after ShootingTargetDamaged { player: Player, toy: Toy, amount: f32 }

    // --- Doors, lifts and other things to use.
    /// Change `can_open`, whether the player's cards and role are enough. Cancelling does
    /// nothing at all, not even the sound of a refusal.
    cancel PlayerInteractingDoor { player: Player, door: Door, can_open: bool }
    after PlayerInteractedDoor { player: Player, door: Door, can_open: bool }
    cancel PlayerInteractingElevator { player: Player, elevator: Elevator }
    after PlayerInteractedElevator { player: Player, elevator: Elevator }
    /// Change `can_open`.
    cancel PlayerInteractingLocker { player: Player, locker: Locker, chamber: u32, can_open: bool }
    after PlayerInteractedLocker { player: Player, locker: Locker, chamber: u32, can_open: bool }
    /// A player touches a generator, before the events below.
    cancel PlayerInteractingGenerator { player: Player, generator: Generator, lever: bool }
    after PlayerInteractedGenerator { player: Player, generator: Generator, lever: bool }
    /// Change `can_open`.
    cancel PlayerUnlockingGenerator { player: Player, generator: Generator, can_open: bool }
    after PlayerUnlockedGenerator { player: Player, generator: Generator }
    cancel PlayerOpeningGenerator { player: Player, generator: Generator }
    after PlayerOpenedGenerator { player: Player, generator: Generator }
    cancel PlayerClosingGenerator { player: Player, generator: Generator }
    after PlayerClosedGenerator { player: Player, generator: Generator }
    cancel PlayerActivatingGenerator { player: Player, generator: Generator }
    after PlayerActivatedGenerator { player: Player, generator: Generator }
    cancel PlayerDeactivatingGenerator { player: Player, generator: Generator }
    after PlayerDeactivatedGenerator { player: Player, generator: Generator }
    /// The countdown of a generator is over. Cancelling switches it off again.
    cancel GeneratorEngaging { generator: Generator }
    after GeneratorEngaged { generator: Generator }
    /// A player uses an interactable toy.
    cancel PlayerInteractingToy { player: Player, toy: Toy }
    /// The player used it, for as long as it asks for.
    after PlayerInteractedToy { player: Player, toy: Toy }
    after PlayerAbortedToy { player: Player, toy: Toy }
    /// A Tesla gate sees a player close enough to shock.
    cancel TeslaTriggering { player: Player, tesla: Tesla }
    after TeslaTriggered { player: Player, tesla: Tesla }
    /// Change `amount`.
    cancel DoorDamaging { door: Door, amount: f32 }
    after DoorDamaged { door: Door, amount: f32 }
    cancel DoorRepairing { door: Door }
    after DoorRepaired { door: Door }
    after DoorLockChanged { door: Door, old: DoorLock, locks: DoorLock }
    after ElevatorChanged { elevator: Elevator, old: ElevatorSequence, sequence: ElevatorSequence }
    after RoomLightsChanged { room: Room, on: bool }
    after RoomColorChanged { room: Room, color: Option<Color> }

    // --- Things in the world.
    after PickupCreated { pickup: Pickup, kind: ItemType }
    after PickupDestroyed { pickup: Pickup, kind: ItemType }
    /// The map places an item. Change `kind`.
    cancel ItemSpawning { kind: ItemType, position: Vec3 }
    after ItemSpawned { pickup: Pickup, kind: ItemType }
    /// The fuse of a grenade or another projectile is over. Change `position`.
    cancel ProjectileExploding { pickup: Pickup, kind: ItemType, player: Option<Player>, position: Vec3 }
    after ProjectileExploded { kind: ItemType, player: Option<Player>, position: Vec3 }
    /// Change `position`.
    cancel ExplosionSpawning { player: Option<Player>, position: Vec3, kind: ExplosionKind }
    after ExplosionSpawned { player: Option<Player>, position: Vec3, kind: ExplosionKind }

    // --- The warhead and decontamination.
    /// `player` is `None` if the server starts it.
    cancel WarheadStarting { player: Option<Player>, automatic: bool }
    after WarheadStarted { player: Option<Player>, automatic: bool }
    cancel WarheadStopping { player: Option<Player> }
    after WarheadStopped { player: Option<Player> }
    cancel WarheadDetonating { player: Option<Player> }
    after WarheadDetonated { player: Option<Player> }
    /// Nobody is left to come back, so the warhead starts for good.
    cancel DeadmanActivating {}
    after DeadmanActivated {}
    /// Change `enabled`.
    cancel PlayerUsingWarheadLever { player: Player, enabled: bool }
    after PlayerUsedWarheadLever { player: Player, enabled: bool }
    /// The cover of the button on the surface. Change `can_open`.
    cancel PlayerUnlockingWarhead { player: Player, can_open: bool }
    after PlayerUnlockedWarhead { player: Player }
    after DecontaminationAnnounced { phase: u32 }
    cancel DecontaminationStarting {}
    after DecontaminationStarted {}

    // --- C.A.S.S.I.E. and the waves.
    /// Change `text` and `subtitles`. The death of an SCP comes as
    /// [`ScpTerminationAnnouncing`] instead.
    cancel CassieQueuing { text: String, subtitles: Option<String> }
    after CassieQueued { text: String }
    after CassiePlaying { text: String }
    after CassieFinished {}
    /// The death of an SCP is about to be announced.
    cancel ScpTerminationAnnouncing { player: Player, role: RoleTypeId }
    /// Change `players`, who spawns.
    cancel WaveRespawning { wave: WaveKind, players: Vec<Player> }
    after WaveRespawned { wave: WaveKind, players: Vec<Player> }
    /// The vehicle of a wave is about to leave.
    cancel WaveArriving { wave: WaveKind }
    after WaveArrived { wave: WaveKind }
    /// Change `amount`.
    cancel InfluenceChanging { faction: Faction, amount: f32 }
    after InfluenceChanged { faction: Faction, influence: f32 }

    // --- SCP-914.
    /// Change `knob`.
    cancel Scp914Activating { player: Option<Player>, knob: KnobSetting }
    after Scp914Activated { player: Option<Player>, knob: KnobSetting }
    /// Change `knob`.
    cancel Scp914KnobChanging { player: Player, old: KnobSetting, knob: KnobSetting }
    after Scp914KnobChanged { player: Player, old: KnobSetting, knob: KnobSetting }
    /// Change `position`, where it comes out.
    cancel Scp914ProcessingPickup { pickup: Pickup, kind: ItemType, knob: KnobSetting, position: Vec3 }
    after Scp914ProcessedPickup { old: ItemType, pickups: Vec<Pickup>, knob: KnobSetting }
    cancel Scp914ProcessingPlayer { player: Player, knob: KnobSetting, position: Vec3 }
    after Scp914ProcessedPlayer { player: Player, knob: KnobSetting }
    cancel Scp914ProcessingItem { player: Player, item: Item, kind: ItemType, knob: KnobSetting }
    after Scp914ProcessedItem { player: Player, item: Option<Item>, old: ItemType, knob: KnobSetting }

    // --- SCPs.
    /// SCP-049 hits somebody. Change `instant_kill`.
    cancel Scp049Attacking { player: Player, target: Player, instant_kill: bool }
    after Scp049Attacked { player: Player, target: Player, instant_kill: bool }
    cancel Scp049StartingResurrection { player: Player, ragdoll: Ragdoll, target: Option<Player> }
    cancel Scp049Resurrecting { player: Player, ragdoll: Ragdoll, target: Player }
    after Scp049Resurrected { player: Player, target: Player }
    cancel Scp049UsingCall { player: Player }
    after Scp049UsedCall { player: Player }
    cancel Scp049UsingSense { player: Player, target: Option<Player> }
    after Scp049UsedSense { player: Player, target: Option<Player> }
    after Scp049LostTarget { player: Player, target: Player }
    after Scp049KilledTarget { player: Player, target: Player }
    cancel Scp0492ConsumingCorpse { player: Player, ragdoll: Ragdoll }
    /// The corpse is eaten.
    after Scp0492ConsumedCorpse { player: Player, ragdoll: Ragdoll }
    /// Change `camera`.
    cancel Scp079ChangingCamera { player: Player, camera: Camera }
    after Scp079ChangedCamera { player: Player, camera: Camera }
    /// Change `amount`.
    cancel Scp079GainingExperience { player: Player, amount: u32 }
    after Scp079GainedExperience { player: Player, amount: u32 }
    /// `tier` counts from 1, like the levels players see.
    cancel Scp079LevelingUp { player: Player, tier: u32 }
    after Scp079LeveledUp { player: Player, tier: u32 }
    cancel Scp079LockingDoor { player: Player, door: Door }
    after Scp079LockedDoor { player: Player, door: Door }
    cancel Scp079UnlockingDoor { player: Player, door: Door }
    after Scp079UnlockedDoor { player: Player, door: Door }
    cancel Scp079LockingRoom { player: Player, room: Room }
    after Scp079LockedRoom { player: Player, room: Room }
    after Scp079UnlockedRoom { player: Player, room: Room }
    cancel Scp079BlackingOutRoom { player: Player, room: Room }
    after Scp079BlackedOutRoom { player: Player, room: Room }
    cancel Scp079BlackingOutZone { player: Player, zone: FacilityZone }
    after Scp079BlackedOutZone { player: Player, zone: FacilityZone }
    cancel Scp079UsingTesla { player: Player, tesla: Tesla }
    after Scp079UsedTesla { player: Player, tesla: Tesla }
    /// Change `position` and `ping`.
    cancel Scp079Pinging { player: Player, position: Vec3, ping: PingType }
    after Scp079Pinged { player: Player, position: Vec3, ping: PingType }
    cancel Scp079Recontaining { player: Player, activator: Option<Player> }
    after Scp079Recontained { player: Player, activator: Option<Player> }
    /// SCP-2176 cuts the signal, or gives it back with 0 `seconds`. Change `seconds`.
    cancel Scp079LosingSignal { player: Player, seconds: f32 }
    after Scp079LostSignal { player: Player, seconds: f32 }
    after Scp079StartedScan { player: Player }
    after Scp079FinishedScan { player: Player, target: Option<Player> }
    /// Comes again every frame while they look, if it is cancelled.
    cancel Scp096AddingTarget { player: Player, target: Player, looking: bool }
    after Scp096AddedTarget { player: Player, target: Player, looking: bool }
    /// Change `seconds`.
    cancel Scp096Enraging { player: Player, seconds: f32 }
    after Scp096Enraged { player: Player, seconds: f32 }
    after Scp096ChangedState { player: Player, state: Scp096State }
    cancel Scp096Charging { player: Player }
    after Scp096Charged { player: Player }
    cancel Scp096PryingGate { player: Player, door: Door }
    after Scp096PriedGate { player: Player, door: Door }
    cancel Scp096TryingNotToCry { player: Player }
    after Scp096TriedNotToCry { player: Player }
    after Scp096StartedCrying { player: Player }
    cancel Scp096Attacking { player: Player, target: Player }
    after Scp096Attacked { player: Player, target: Player }
    cancel Scp106Attacking { player: Player, target: Player }
    after Scp106Attacked { player: Player, target: Player }
    cancel Scp106Teleporting { player: Player, target: Player }
    after Scp106Teleported { player: Player, target: Player }
    cancel Scp106ChangingStalk { player: Player, active: bool }
    after Scp106ChangedStalk { player: Player, active: bool }
    /// Change `position`.
    cancel Scp106UsingAtlas { player: Player, position: Vec3 }
    after Scp106UsedAtlas { player: Player, from: Vec3 }
    /// Comes again every frame while they look, if it is cancelled.
    cancel Scp173AddingObserver { player: Player, target: Player }
    after Scp173AddedObserver { player: Player, target: Player }
    after Scp173RemovedObserver { player: Player, target: Player }
    cancel Scp173ChangingSpeed { player: Player, active: bool }
    after Scp173ChangedSpeed { player: Player, active: bool }
    cancel Scp173PlacingTantrum { player: Player }
    after Scp173PlacedTantrum { player: Player, hazard: Hazard }
    /// Change `position`.
    cancel Scp173Teleporting { player: Player, position: Vec3 }
    after Scp173Teleported { player: Player, position: Vec3 }
    cancel Scp173Snapping { player: Player, target: Player }
    after Scp173Snapped { player: Player, target: Player }
    cancel Scp939Attacking { player: Player, target: Player, amount: f32 }
    after Scp939Attacked { player: Player, target: Player, amount: f32 }
    cancel Scp939Lunging { player: Player }
    after Scp939Lunged { player: Player, state: LungeState }
    after Scp939Focused { player: Player, focused: bool }
    cancel Scp939PlacingCloud { player: Player }
    after Scp939PlacedCloud { player: Player, hazard: Hazard }
    cancel Scp3114Disguising { player: Player, ragdoll: Ragdoll }
    after Scp3114Disguised { player: Player, ragdoll: Ragdoll }
    /// `forced` when the disguise ran out. It then comes again every frame if it is cancelled.
    cancel Scp3114Revealing { player: Player, forced: bool }
    after Scp3114Revealed { player: Player, forced: bool }
    cancel Scp3114Strangling { player: Player, target: Player }
    after Scp3114Strangled { player: Player, target: Player }
    after Scp3114Released { player: Player, target: Player }
    after Scp3114Danced { player: Player, dance: u8 }
    /// Change `amount`.
    cancel Scp127GainingExperience { player: Player, item: Item, amount: f32 }
    after Scp127GainedExperience { player: Player, item: Item, amount: f32 }
    /// `tier` counts from 1. Comes again with the next experience if it is cancelled.
    cancel Scp127LevelingUp { player: Player, item: Item, tier: u32 }
    after Scp127LeveledUp { player: Player, item: Item, tier: u32 }
}

impl PluginMessage {
    /// Reads what the other plugin wrote with [`publish`].
    pub fn read<T: DeserializeOwned>(&self) -> Option<T> {
        postcard::from_bytes(&self.data).ok()
    }
}
/// Sends a value to every plugin that listens to [`PluginMessage`], this one included. The
/// other side reads it with a type that has the same fields.
pub fn publish(topic: &str, value: &impl Serialize) -> crate::Result<()> {
    server::publish(topic, &postcard::to_stdvec(value)?);
    Ok(())
}

#[test]
fn numbers_are_unique_and_match_their_place() {
    let mut ids: Vec<u32> = EVENTS.iter().map(|e| e.0).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), EVENTS.len());
    assert_eq!(EVENTS[PlayerHurting::INDEX], (PlayerHurting::ID, "PlayerHurting"));
}
