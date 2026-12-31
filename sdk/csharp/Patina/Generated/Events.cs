// Written by `cargo run -p sl-csharp`. Do not change it by hand.
#nullable enable
using System;
using System.Collections.Generic;
using System.Numerics;

namespace Patina;

/// <summary>Everything that happens in the game. Subscribe with <c>+=</c> in <c>OnEnable</c>.</summary>
/// <remarks>Most things have two events. The one ending in <c>ing</c> comes before: <c>Cancel</c> keeps it from
/// happening, and the properties that can be set change it. The other one comes after it really happened.</remarks>
public static partial class Events
{
    /// <summary>Every frame, with the seconds since the last one. A <c>timer</c> is cheaper for anything that can wait.</summary>
    public static event Action<Patina.ServerTick> ServerTick { add => On(value); remove => Off(value); }
    /// <summary>The facility is there and players can join.</summary>
    public static event Action<Patina.WaitingForPlayers> WaitingForPlayers { add => On(value); remove => Off(value); }
    /// <summary>Cancelling makes everybody wait for the whole lobby time again.</summary>
    public static event Action<Patina.RoundStarting> RoundStarting { add => On(value); remove => Off(value); }
    public static event Action<Patina.RoundStarted> RoundStarted { add => On(value); remove => Off(value); }
    /// <summary>The server looks whether the round is over, every few seconds. Change <c>CanEnd</c>.</summary>
    public static event Action<Patina.RoundEndCheck> RoundEndCheck { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Leading</c>, the team that wins.</summary>
    public static event Action<Patina.RoundEnding> RoundEnding { add => On(value); remove => Off(value); }
    public static event Action<Patina.RoundEnded> RoundEnded { add => On(value); remove => Off(value); }
    /// <summary>The round is over and everybody reconnects. Handles of this round stop working.</summary>
    public static event Action<Patina.RoundRestarted> RoundRestarted { add => On(value); remove => Off(value); }
    public static event Action<Patina.ServerShutdown> ServerShutdown { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Seed</c>. Cancelling keeps the random one.</summary>
    public static event Action<Patina.MapGenerating> MapGenerating { add => On(value); remove => Off(value); }
    public static event Action<Patina.MapGenerated> MapGenerated { add => On(value); remove => Off(value); }
    /// <summary>Somebody uses a command, of the game or of a plugin. Change <c>Name</c> and <c>Args</c>.</summary>
    public static event Action<Patina.CommandExecuting> CommandExecuting { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Response</c>, what the sender gets to read.</summary>
    public static event Action<Patina.CommandExecuted> CommandExecuted { add => On(value); remove => Off(value); }
    /// <summary>A ban goes to the list. Change <c>Ban</c>.</summary>
    public static event Action<Patina.BanIssuing> BanIssuing { add => On(value); remove => Off(value); }
    public static event Action<Patina.BanIssued> BanIssued { add => On(value); remove => Off(value); }
    public static event Action<Patina.BanRevoking> BanRevoking { add => On(value); remove => Off(value); }
    public static event Action<Patina.BanRevoked> BanRevoked { add => On(value); remove => Off(value); }
    /// <summary>An admin writes in the admin chat. Change <c>Message</c>.</summary>
    public static event Action<Patina.AdminChatSending> AdminChatSending { add => On(value); remove => Off(value); }
    public static event Action<Patina.AdminChatSent> AdminChatSent { add => On(value); remove => Off(value); }
    /// <summary>Another plugin called <c>Server.Publish</c>.</summary>
    public static event Action<Patina.PluginMessage> PluginMessage { add => On(value); remove => Off(value); }
    /// <summary>Somebody asks to join and the server is about to let them. Change <c>Reason</c>, the text they get when this is cancelled.</summary>
    public static event Action<Patina.PlayerPreAuthenticating> PlayerPreAuthenticating { add => On(value); remove => Off(value); }
    /// <summary>A player is in and their account is checked.</summary>
    public static event Action<Patina.PlayerJoined> PlayerJoined { add => On(value); remove => Off(value); }
    /// <summary>The player is leaving but still there.</summary>
    public static event Action<Patina.PlayerLeft> PlayerLeft { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Reason</c>.</summary>
    public static event Action<Patina.PlayerKicking> PlayerKicking { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerKicked> PlayerKicked { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Seconds</c> and <c>Reason</c>.</summary>
    public static event Action<Patina.PlayerBanning> PlayerBanning { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerBanned> PlayerBanned { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerMuting> PlayerMuting { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerMuted> PlayerMuted { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerUnmuting> PlayerUnmuting { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerUnmuted> PlayerUnmuted { add => On(value); remove => Off(value); }
    /// <summary>A player reports another one to the admins of the server. Change <c>Reason</c>.</summary>
    public static event Action<Patina.PlayerReporting> PlayerReporting { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerReported> PlayerReported { add => On(value); remove => Off(value); }
    /// <summary>A player reports a cheater to the global moderators.</summary>
    public static event Action<Patina.CheaterReporting> CheaterReporting { add => On(value); remove => Off(value); }
    public static event Action<Patina.CheaterReported> CheaterReported { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Name</c>, the display name.</summary>
    public static event Action<Patina.PlayerChangingNickname> PlayerChangingNickname { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerChangedNickname> PlayerChangedNickname { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Group</c>, the name in the Remote Admin config.</summary>
    public static event Action<Patina.PlayerChangingGroup> PlayerChangingGroup { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerChangedGroup> PlayerChangedGroup { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerChangingBadge> PlayerChangingBadge { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerChangedBadge> PlayerChangedBadge { add => On(value); remove => Off(value); }
    /// <summary>A player changed one of the settings of <c>Settings.Define</c>, or sends what they have chosen before.</summary>
    public static event Action<Patina.PlayerChangedSetting> PlayerChangedSetting { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerGotAchievement> PlayerGotAchievement { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Role</c>, <c>Reason</c> and <c>Flags</c>.</summary>
    public static event Action<Patina.PlayerChangingRole> PlayerChangingRole { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerChangedRole> PlayerChangedRole { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Position</c> and <c>Yaw</c>. Cancelling leaves the player where they are.</summary>
    public static event Action<Patina.PlayerSpawning> PlayerSpawning { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerSpawned> PlayerSpawned { add => On(value); remove => Off(value); }
    /// <summary>A new role brings items and ammo. Change <c>Items</c>, <c>Ammo</c> and <c>Clear</c>, whether the old items go away.</summary>
    public static event Action<Patina.PlayerReceivingLoadout> PlayerReceivingLoadout { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerReceivedLoadout> PlayerReceivedLoadout { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Damage.Amount</c>.</summary>
    public static event Action<Patina.PlayerHurting> PlayerHurting { add => On(value); remove => Off(value); }
    /// <summary><c>Damage.Amount</c> is what was left after armour and effects.</summary>
    public static event Action<Patina.PlayerHurt> PlayerHurt { add => On(value); remove => Off(value); }
    /// <summary>Cancelling keeps the player alive, with 1 health if nothing is left.</summary>
    public static event Action<Patina.PlayerDying> PlayerDying { add => On(value); remove => Off(value); }
    /// <summary>The player is a spectator now. <c>Old</c> and <c>Position</c> are from before.</summary>
    public static event Action<Patina.PlayerDied> PlayerDied { add => On(value); remove => Off(value); }
    public static event Action<Patina.RagdollSpawning> RagdollSpawning { add => On(value); remove => Off(value); }
    public static event Action<Patina.RagdollSpawned> RagdollSpawned { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Role</c>, or <c>Scenario</c>, which is what the player reads about it. With <c>null</c> nobody escapes. If this is cancelled it comes again in every frame the player stays there.</summary>
    public static event Action<Patina.PlayerEscaping> PlayerEscaping { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerEscaped> PlayerEscaped { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerCuffing> PlayerCuffing { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerCuffed> PlayerCuffed { add => On(value); remove => Off(value); }
    /// <summary><c>Player</c> is <c>null</c> if nobody unties them, like when the captor is gone.</summary>
    public static event Action<Patina.PlayerUncuffing> PlayerUncuffing { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerUncuffed> PlayerUncuffed { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Intensity</c> and <c>Seconds</c>.</summary>
    public static event Action<Patina.PlayerUpdatingEffect> PlayerUpdatingEffect { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerUpdatedEffect> PlayerUpdatedEffect { add => On(value); remove => Off(value); }
    public static event Action<Patina.HumeShieldBroken> HumeShieldBroken { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerChangedSpectator> PlayerChangedSpectator { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerJumped> PlayerJumped { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerChangedMovement> PlayerChangedMovement { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerChangedRoom> PlayerChangedRoom { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerChangedZone> PlayerChangedZone { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerTogglingNoclip> PlayerTogglingNoclip { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerToggledNoclip> PlayerToggledNoclip { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerEnteringPocket> PlayerEnteringPocket { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerEnteredPocket> PlayerEnteredPocket { add => On(value); remove => Off(value); }
    /// <summary>A player goes through an exit. Change <c>Success</c>: a wrong exit kills.</summary>
    public static event Action<Patina.PlayerLeavingPocket> PlayerLeavingPocket { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerLeftPocket> PlayerLeftPocket { add => On(value); remove => Off(value); }
    /// <summary>Comes again every frame while the player stays, if it is cancelled.</summary>
    public static event Action<Patina.PlayerEnteringHazard> PlayerEnteringHazard { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerEnteredHazard> PlayerEnteredHazard { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerLeftHazard> PlayerLeftHazard { add => On(value); remove => Off(value); }
    /// <summary>Somebody speaks. Comes with every packet, 100 times per second.</summary>
    public static event Action<Patina.PlayerSendingVoice> PlayerSendingVoice { add => On(value); remove => Off(value); }
    /// <summary><c>Player</c> is about to hear <c>Sender</c>. Comes once per packet and listener.</summary>
    public static event Action<Patina.PlayerReceivingVoice> PlayerReceivingVoice { add => On(value); remove => Off(value); }
    /// <summary>Comes again every frame while the player speaks, if it is cancelled.</summary>
    public static event Action<Patina.PlayerUsingIntercom> PlayerUsingIntercom { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerUsedIntercom> PlayerUsedIntercom { add => On(value); remove => Off(value); }
    /// <summary><c>kind</c> is what the player takes in the hands.</summary>
    public static event Action<Patina.PlayerChangingItem> PlayerChangingItem { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerChangedItem> PlayerChangedItem { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Throw</c>, whether the item flies away instead of falling.</summary>
    public static event Action<Patina.PlayerDroppingItem> PlayerDroppingItem { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerDroppedItem> PlayerDroppedItem { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Amount</c>.</summary>
    public static event Action<Patina.PlayerDroppingAmmo> PlayerDroppingAmmo { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerDroppedAmmo> PlayerDroppedAmmo { add => On(value); remove => Off(value); }
    /// <summary>A player starts to take something: items, ammo, armour or candies.</summary>
    public static event Action<Patina.PlayerSearchingPickup> PlayerSearchingPickup { add => On(value); remove => Off(value); }
    /// <summary>The time is over and the pickup becomes the player's, whatever it is.</summary>
    public static event Action<Patina.PlayerPickingUp> PlayerPickingUp { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerPickedUp> PlayerPickedUp { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerUsingItem> PlayerUsingItem { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerUsedItem> PlayerUsedItem { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerCancellingItem> PlayerCancellingItem { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerCancelledItem> PlayerCancelledItem { add => On(value); remove => Off(value); }
    /// <summary>Change <c>FullForce</c>.</summary>
    public static event Action<Patina.PlayerThrowingProjectile> PlayerThrowingProjectile { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerThrewProjectile> PlayerThrewProjectile { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Tails</c>.</summary>
    public static event Action<Patina.PlayerFlippingCoin> PlayerFlippingCoin { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerFlippedCoin> PlayerFlippedCoin { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerInspectingItem> PlayerInspectingItem { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerInspectedItem> PlayerInspectedItem { add => On(value); remove => Off(value); }
    /// <summary>A flashlight or lantern. Change <c>Enabled</c>.</summary>
    public static event Action<Patina.PlayerTogglingLight> PlayerTogglingLight { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerToggledLight> PlayerToggledLight { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerTogglingRadio> PlayerTogglingRadio { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerToggledRadio> PlayerToggledRadio { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Range</c>: 0 is short and 1 is long.</summary>
    public static event Action<Patina.PlayerChangingRadioRange> PlayerChangingRadioRange { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerChangedRadioRange> PlayerChangedRadioRange { add => On(value); remove => Off(value); }
    /// <summary>Takes candies from the bowl. Change <c>Candy</c> and <c>LoseHands</c>.</summary>
    public static event Action<Patina.PlayerTakingCandy> PlayerTakingCandy { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerTookCandy> PlayerTookCandy { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerShooting> PlayerShooting { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerShot> PlayerShot { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerDryFiring> PlayerDryFiring { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerDryFired> PlayerDryFired { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerReloading> PlayerReloading { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerReloaded> PlayerReloaded { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerUnloading> PlayerUnloading { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerUnloaded> PlayerUnloaded { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerAimed> PlayerAimed { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Code</c>.</summary>
    public static event Action<Patina.PlayerChangingAttachments> PlayerChangingAttachments { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerChangedAttachments> PlayerChangedAttachments { add => On(value); remove => Off(value); }
    /// <summary>The light of a firearm. Change <c>Enabled</c>.</summary>
    public static event Action<Patina.PlayerTogglingWeaponLight> PlayerTogglingWeaponLight { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerToggledWeaponLight> PlayerToggledWeaponLight { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Size</c>.</summary>
    public static event Action<Patina.HitmarkerSending> HitmarkerSending { add => On(value); remove => Off(value); }
    public static event Action<Patina.HitmarkerSent> HitmarkerSent { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Amount</c>.</summary>
    public static event Action<Patina.WindowDamaging> WindowDamaging { add => On(value); remove => Off(value); }
    public static event Action<Patina.WindowDamaged> WindowDamaged { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Amount</c>.</summary>
    public static event Action<Patina.ShootingTargetDamaging> ShootingTargetDamaging { add => On(value); remove => Off(value); }
    public static event Action<Patina.ShootingTargetDamaged> ShootingTargetDamaged { add => On(value); remove => Off(value); }
    /// <summary>Change <c>CanOpen</c>, whether the player's cards and role are enough. Cancelling does nothing at all, not even the sound of a refusal.</summary>
    public static event Action<Patina.PlayerInteractingDoor> PlayerInteractingDoor { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerInteractedDoor> PlayerInteractedDoor { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerInteractingElevator> PlayerInteractingElevator { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerInteractedElevator> PlayerInteractedElevator { add => On(value); remove => Off(value); }
    /// <summary>Change <c>CanOpen</c>.</summary>
    public static event Action<Patina.PlayerInteractingLocker> PlayerInteractingLocker { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerInteractedLocker> PlayerInteractedLocker { add => On(value); remove => Off(value); }
    /// <summary>A player touches a generator, before the events below.</summary>
    public static event Action<Patina.PlayerInteractingGenerator> PlayerInteractingGenerator { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerInteractedGenerator> PlayerInteractedGenerator { add => On(value); remove => Off(value); }
    /// <summary>Change <c>CanOpen</c>.</summary>
    public static event Action<Patina.PlayerUnlockingGenerator> PlayerUnlockingGenerator { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerUnlockedGenerator> PlayerUnlockedGenerator { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerOpeningGenerator> PlayerOpeningGenerator { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerOpenedGenerator> PlayerOpenedGenerator { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerClosingGenerator> PlayerClosingGenerator { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerClosedGenerator> PlayerClosedGenerator { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerActivatingGenerator> PlayerActivatingGenerator { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerActivatedGenerator> PlayerActivatedGenerator { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerDeactivatingGenerator> PlayerDeactivatingGenerator { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerDeactivatedGenerator> PlayerDeactivatedGenerator { add => On(value); remove => Off(value); }
    /// <summary>The countdown of a generator is over. Cancelling switches it off again.</summary>
    public static event Action<Patina.GeneratorEngaging> GeneratorEngaging { add => On(value); remove => Off(value); }
    public static event Action<Patina.GeneratorEngaged> GeneratorEngaged { add => On(value); remove => Off(value); }
    /// <summary>A player uses an interactable toy.</summary>
    public static event Action<Patina.PlayerInteractingToy> PlayerInteractingToy { add => On(value); remove => Off(value); }
    /// <summary>The player used it, for as long as it asks for.</summary>
    public static event Action<Patina.PlayerInteractedToy> PlayerInteractedToy { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerAbortedToy> PlayerAbortedToy { add => On(value); remove => Off(value); }
    /// <summary>A Tesla gate sees a player close enough to shock.</summary>
    public static event Action<Patina.TeslaTriggering> TeslaTriggering { add => On(value); remove => Off(value); }
    public static event Action<Patina.TeslaTriggered> TeslaTriggered { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Amount</c>.</summary>
    public static event Action<Patina.DoorDamaging> DoorDamaging { add => On(value); remove => Off(value); }
    public static event Action<Patina.DoorDamaged> DoorDamaged { add => On(value); remove => Off(value); }
    public static event Action<Patina.DoorRepairing> DoorRepairing { add => On(value); remove => Off(value); }
    public static event Action<Patina.DoorRepaired> DoorRepaired { add => On(value); remove => Off(value); }
    public static event Action<Patina.DoorLockChanged> DoorLockChanged { add => On(value); remove => Off(value); }
    public static event Action<Patina.ElevatorChanged> ElevatorChanged { add => On(value); remove => Off(value); }
    public static event Action<Patina.RoomLightsChanged> RoomLightsChanged { add => On(value); remove => Off(value); }
    public static event Action<Patina.RoomColorChanged> RoomColorChanged { add => On(value); remove => Off(value); }
    public static event Action<Patina.PickupCreated> PickupCreated { add => On(value); remove => Off(value); }
    public static event Action<Patina.PickupDestroyed> PickupDestroyed { add => On(value); remove => Off(value); }
    /// <summary>The map places an item. Change <c>Kind</c>.</summary>
    public static event Action<Patina.ItemSpawning> ItemSpawning { add => On(value); remove => Off(value); }
    public static event Action<Patina.ItemSpawned> ItemSpawned { add => On(value); remove => Off(value); }
    /// <summary>The fuse of a grenade or another projectile is over. Change <c>Position</c>.</summary>
    public static event Action<Patina.ProjectileExploding> ProjectileExploding { add => On(value); remove => Off(value); }
    public static event Action<Patina.ProjectileExploded> ProjectileExploded { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Position</c>.</summary>
    public static event Action<Patina.ExplosionSpawning> ExplosionSpawning { add => On(value); remove => Off(value); }
    public static event Action<Patina.ExplosionSpawned> ExplosionSpawned { add => On(value); remove => Off(value); }
    /// <summary><c>Player</c> is <c>null</c> if the server starts it.</summary>
    public static event Action<Patina.WarheadStarting> WarheadStarting { add => On(value); remove => Off(value); }
    public static event Action<Patina.WarheadStarted> WarheadStarted { add => On(value); remove => Off(value); }
    public static event Action<Patina.WarheadStopping> WarheadStopping { add => On(value); remove => Off(value); }
    public static event Action<Patina.WarheadStopped> WarheadStopped { add => On(value); remove => Off(value); }
    public static event Action<Patina.WarheadDetonating> WarheadDetonating { add => On(value); remove => Off(value); }
    public static event Action<Patina.WarheadDetonated> WarheadDetonated { add => On(value); remove => Off(value); }
    /// <summary>Nobody is left to come back, so the warhead starts for good.</summary>
    public static event Action<Patina.DeadmanActivating> DeadmanActivating { add => On(value); remove => Off(value); }
    public static event Action<Patina.DeadmanActivated> DeadmanActivated { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Enabled</c>.</summary>
    public static event Action<Patina.PlayerUsingWarheadLever> PlayerUsingWarheadLever { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerUsedWarheadLever> PlayerUsedWarheadLever { add => On(value); remove => Off(value); }
    /// <summary>The cover of the button on the surface. Change <c>CanOpen</c>.</summary>
    public static event Action<Patina.PlayerUnlockingWarhead> PlayerUnlockingWarhead { add => On(value); remove => Off(value); }
    public static event Action<Patina.PlayerUnlockedWarhead> PlayerUnlockedWarhead { add => On(value); remove => Off(value); }
    public static event Action<Patina.DecontaminationAnnounced> DecontaminationAnnounced { add => On(value); remove => Off(value); }
    public static event Action<Patina.DecontaminationStarting> DecontaminationStarting { add => On(value); remove => Off(value); }
    public static event Action<Patina.DecontaminationStarted> DecontaminationStarted { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Text</c> and <c>Subtitles</c>. The death of an SCP comes as <c>ScpTerminationAnnouncing</c> instead.</summary>
    public static event Action<Patina.CassieQueuing> CassieQueuing { add => On(value); remove => Off(value); }
    public static event Action<Patina.CassieQueued> CassieQueued { add => On(value); remove => Off(value); }
    public static event Action<Patina.CassiePlaying> CassiePlaying { add => On(value); remove => Off(value); }
    public static event Action<Patina.CassieFinished> CassieFinished { add => On(value); remove => Off(value); }
    /// <summary>The death of an SCP is about to be announced.</summary>
    public static event Action<Patina.ScpTerminationAnnouncing> ScpTerminationAnnouncing { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Players</c>, who spawns.</summary>
    public static event Action<Patina.WaveRespawning> WaveRespawning { add => On(value); remove => Off(value); }
    public static event Action<Patina.WaveRespawned> WaveRespawned { add => On(value); remove => Off(value); }
    /// <summary>The vehicle of a wave is about to leave.</summary>
    public static event Action<Patina.WaveArriving> WaveArriving { add => On(value); remove => Off(value); }
    public static event Action<Patina.WaveArrived> WaveArrived { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Amount</c>.</summary>
    public static event Action<Patina.InfluenceChanging> InfluenceChanging { add => On(value); remove => Off(value); }
    public static event Action<Patina.InfluenceChanged> InfluenceChanged { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Knob</c>.</summary>
    public static event Action<Patina.Scp914Activating> Scp914Activating { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp914Activated> Scp914Activated { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Knob</c>.</summary>
    public static event Action<Patina.Scp914KnobChanging> Scp914KnobChanging { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp914KnobChanged> Scp914KnobChanged { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Position</c>, where it comes out.</summary>
    public static event Action<Patina.Scp914ProcessingPickup> Scp914ProcessingPickup { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp914ProcessedPickup> Scp914ProcessedPickup { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp914ProcessingPlayer> Scp914ProcessingPlayer { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp914ProcessedPlayer> Scp914ProcessedPlayer { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp914ProcessingItem> Scp914ProcessingItem { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp914ProcessedItem> Scp914ProcessedItem { add => On(value); remove => Off(value); }
    /// <summary>SCP-049 hits somebody. Change <c>InstantKill</c>.</summary>
    public static event Action<Patina.Scp049Attacking> Scp049Attacking { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp049Attacked> Scp049Attacked { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp049StartingResurrection> Scp049StartingResurrection { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp049Resurrecting> Scp049Resurrecting { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp049Resurrected> Scp049Resurrected { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp049UsingCall> Scp049UsingCall { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp049UsedCall> Scp049UsedCall { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp049UsingSense> Scp049UsingSense { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp049UsedSense> Scp049UsedSense { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp049LostTarget> Scp049LostTarget { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp049KilledTarget> Scp049KilledTarget { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp0492ConsumingCorpse> Scp0492ConsumingCorpse { add => On(value); remove => Off(value); }
    /// <summary>The corpse is eaten.</summary>
    public static event Action<Patina.Scp0492ConsumedCorpse> Scp0492ConsumedCorpse { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Camera</c>.</summary>
    public static event Action<Patina.Scp079ChangingCamera> Scp079ChangingCamera { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079ChangedCamera> Scp079ChangedCamera { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Amount</c>.</summary>
    public static event Action<Patina.Scp079GainingExperience> Scp079GainingExperience { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079GainedExperience> Scp079GainedExperience { add => On(value); remove => Off(value); }
    /// <summary><c>Tier</c> counts from 1, like the levels players see.</summary>
    public static event Action<Patina.Scp079LevelingUp> Scp079LevelingUp { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079LeveledUp> Scp079LeveledUp { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079LockingDoor> Scp079LockingDoor { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079LockedDoor> Scp079LockedDoor { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079UnlockingDoor> Scp079UnlockingDoor { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079UnlockedDoor> Scp079UnlockedDoor { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079LockingRoom> Scp079LockingRoom { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079LockedRoom> Scp079LockedRoom { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079UnlockedRoom> Scp079UnlockedRoom { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079BlackingOutRoom> Scp079BlackingOutRoom { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079BlackedOutRoom> Scp079BlackedOutRoom { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079BlackingOutZone> Scp079BlackingOutZone { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079BlackedOutZone> Scp079BlackedOutZone { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079UsingTesla> Scp079UsingTesla { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079UsedTesla> Scp079UsedTesla { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Position</c> and <c>Ping</c>.</summary>
    public static event Action<Patina.Scp079Pinging> Scp079Pinging { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079Pinged> Scp079Pinged { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079Recontaining> Scp079Recontaining { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079Recontained> Scp079Recontained { add => On(value); remove => Off(value); }
    /// <summary>SCP-2176 cuts the signal, or gives it back with 0 <c>Seconds</c>. Change <c>Seconds</c>.</summary>
    public static event Action<Patina.Scp079LosingSignal> Scp079LosingSignal { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079LostSignal> Scp079LostSignal { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079StartedScan> Scp079StartedScan { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp079FinishedScan> Scp079FinishedScan { add => On(value); remove => Off(value); }
    /// <summary>Comes again every frame while they look, if it is cancelled.</summary>
    public static event Action<Patina.Scp096AddingTarget> Scp096AddingTarget { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp096AddedTarget> Scp096AddedTarget { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Seconds</c>.</summary>
    public static event Action<Patina.Scp096Enraging> Scp096Enraging { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp096Enraged> Scp096Enraged { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp096ChangedState> Scp096ChangedState { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp096Charging> Scp096Charging { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp096Charged> Scp096Charged { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp096PryingGate> Scp096PryingGate { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp096PriedGate> Scp096PriedGate { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp096TryingNotToCry> Scp096TryingNotToCry { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp096TriedNotToCry> Scp096TriedNotToCry { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp096StartedCrying> Scp096StartedCrying { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp096Attacking> Scp096Attacking { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp096Attacked> Scp096Attacked { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp106Attacking> Scp106Attacking { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp106Attacked> Scp106Attacked { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp106Teleporting> Scp106Teleporting { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp106Teleported> Scp106Teleported { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp106ChangingStalk> Scp106ChangingStalk { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp106ChangedStalk> Scp106ChangedStalk { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Position</c>.</summary>
    public static event Action<Patina.Scp106UsingAtlas> Scp106UsingAtlas { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp106UsedAtlas> Scp106UsedAtlas { add => On(value); remove => Off(value); }
    /// <summary>Comes again every frame while they look, if it is cancelled.</summary>
    public static event Action<Patina.Scp173AddingObserver> Scp173AddingObserver { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp173AddedObserver> Scp173AddedObserver { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp173RemovedObserver> Scp173RemovedObserver { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp173ChangingSpeed> Scp173ChangingSpeed { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp173ChangedSpeed> Scp173ChangedSpeed { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp173PlacingTantrum> Scp173PlacingTantrum { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp173PlacedTantrum> Scp173PlacedTantrum { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Position</c>.</summary>
    public static event Action<Patina.Scp173Teleporting> Scp173Teleporting { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp173Teleported> Scp173Teleported { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp173Snapping> Scp173Snapping { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp173Snapped> Scp173Snapped { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp939Attacking> Scp939Attacking { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp939Attacked> Scp939Attacked { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp939Lunging> Scp939Lunging { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp939Lunged> Scp939Lunged { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp939Focused> Scp939Focused { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp939PlacingCloud> Scp939PlacingCloud { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp939PlacedCloud> Scp939PlacedCloud { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp3114Disguising> Scp3114Disguising { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp3114Disguised> Scp3114Disguised { add => On(value); remove => Off(value); }
    /// <summary><c>Forced</c> when the disguise ran out. It then comes again every frame if it is cancelled.</summary>
    public static event Action<Patina.Scp3114Revealing> Scp3114Revealing { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp3114Revealed> Scp3114Revealed { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp3114Strangling> Scp3114Strangling { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp3114Strangled> Scp3114Strangled { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp3114Released> Scp3114Released { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp3114Danced> Scp3114Danced { add => On(value); remove => Off(value); }
    /// <summary>Change <c>Amount</c>.</summary>
    public static event Action<Patina.Scp127GainingExperience> Scp127GainingExperience { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp127GainedExperience> Scp127GainedExperience { add => On(value); remove => Off(value); }
    /// <summary><c>Tier</c> counts from 1. Comes again with the next experience if it is cancelled.</summary>
    public static event Action<Patina.Scp127LevelingUp> Scp127LevelingUp { add => On(value); remove => Off(value); }
    public static event Action<Patina.Scp127LeveledUp> Scp127LeveledUp { add => On(value); remove => Off(value); }
}

/// <summary>Every frame, with the seconds since the last one. A <c>timer</c> is cheaper for anything that can wait.</summary>
public sealed partial class ServerTick : Event, IEvent<ServerTick>
{
    public float Delta { get; internal init; }
    internal ServerTick() { }
    static uint IEvent<ServerTick>.Number => 0xd6fd6b54;
    static bool IEvent<ServerTick>.CanChange => false;
    static ServerTick IEvent<ServerTick>.Read(ref Reader r) => new()
    {
        Delta = r.Float(),
    };
    internal override void Write(Writer w)
    {
        w.Float(Delta);
    }
}

/// <summary>The facility is there and players can join.</summary>
public sealed partial class WaitingForPlayers : Event, IEvent<WaitingForPlayers>
{
    internal WaitingForPlayers() { }
    static uint IEvent<WaitingForPlayers>.Number => 0x17242997;
    static bool IEvent<WaitingForPlayers>.CanChange => false;
    static WaitingForPlayers IEvent<WaitingForPlayers>.Read(ref Reader r) => new()
    {
    };
    internal override void Write(Writer w)
    {
    }
}

/// <summary>Cancelling makes everybody wait for the whole lobby time again.</summary>
public sealed partial class RoundStarting : CancellableEvent, IEvent<RoundStarting>
{
    internal RoundStarting() { }
    static uint IEvent<RoundStarting>.Number => 0x7a192995;
    static bool IEvent<RoundStarting>.CanChange => true;
    static RoundStarting IEvent<RoundStarting>.Read(ref Reader r) => new()
    {
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.Bool(Allowed);
    }
}

public sealed partial class RoundStarted : Event, IEvent<RoundStarted>
{
    internal RoundStarted() { }
    static uint IEvent<RoundStarted>.Number => 0xb9b72240;
    static bool IEvent<RoundStarted>.CanChange => false;
    static RoundStarted IEvent<RoundStarted>.Read(ref Reader r) => new()
    {
    };
    internal override void Write(Writer w)
    {
    }
}

/// <summary>The server looks whether the round is over, every few seconds. Change <c>CanEnd</c>.</summary>
public sealed partial class RoundEndCheck : Event, IEvent<RoundEndCheck>
{
    public bool CanEnd { get; set; }
    internal RoundEndCheck() { }
    static uint IEvent<RoundEndCheck>.Number => 0x3bf512f8;
    static bool IEvent<RoundEndCheck>.CanChange => true;
    static RoundEndCheck IEvent<RoundEndCheck>.Read(ref Reader r) => new()
    {
        CanEnd = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.Bool(CanEnd);
    }
}

/// <summary>Change <c>Leading</c>, the team that wins.</summary>
public sealed partial class RoundEnding : CancellableEvent, IEvent<RoundEnding>
{
    public LeadingTeam Leading { get; set; }
    internal RoundEnding() { }
    static uint IEvent<RoundEnding>.Number => 0xf0c3bd95;
    static bool IEvent<RoundEnding>.CanChange => true;
    static RoundEnding IEvent<RoundEnding>.Read(ref Reader r) => new()
    {
        Leading = (LeadingTeam)r.UInt(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt((uint)Leading);
        w.Bool(Allowed);
    }
}

public sealed partial class RoundEnded : Event, IEvent<RoundEnded>
{
    public LeadingTeam Leading { get; internal init; }
    internal RoundEnded() { }
    static uint IEvent<RoundEnded>.Number => 0x3479a0a2;
    static bool IEvent<RoundEnded>.CanChange => false;
    static RoundEnded IEvent<RoundEnded>.Read(ref Reader r) => new()
    {
        Leading = (LeadingTeam)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt((uint)Leading);
    }
}

/// <summary>The round is over and everybody reconnects. Handles of this round stop working.</summary>
public sealed partial class RoundRestarted : Event, IEvent<RoundRestarted>
{
    internal RoundRestarted() { }
    static uint IEvent<RoundRestarted>.Number => 0x18f75dd3;
    static bool IEvent<RoundRestarted>.CanChange => false;
    static RoundRestarted IEvent<RoundRestarted>.Read(ref Reader r) => new()
    {
    };
    internal override void Write(Writer w)
    {
    }
}

public sealed partial class ServerShutdown : Event, IEvent<ServerShutdown>
{
    internal ServerShutdown() { }
    static uint IEvent<ServerShutdown>.Number => 0x285a3dc4;
    static bool IEvent<ServerShutdown>.CanChange => false;
    static ServerShutdown IEvent<ServerShutdown>.Read(ref Reader r) => new()
    {
    };
    internal override void Write(Writer w)
    {
    }
}

/// <summary>Change <c>Seed</c>. Cancelling keeps the random one.</summary>
public sealed partial class MapGenerating : CancellableEvent, IEvent<MapGenerating>
{
    public int Seed { get; set; }
    internal MapGenerating() { }
    static uint IEvent<MapGenerating>.Number => 0xa255e166;
    static bool IEvent<MapGenerating>.CanChange => true;
    static MapGenerating IEvent<MapGenerating>.Read(ref Reader r) => new()
    {
        Seed = r.Int(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.Int(Seed);
        w.Bool(Allowed);
    }
}

public sealed partial class MapGenerated : Event, IEvent<MapGenerated>
{
    public int Seed { get; internal init; }
    internal MapGenerated() { }
    static uint IEvent<MapGenerated>.Number => 0x210dd3bd;
    static bool IEvent<MapGenerated>.CanChange => false;
    static MapGenerated IEvent<MapGenerated>.Read(ref Reader r) => new()
    {
        Seed = r.Int(),
    };
    internal override void Write(Writer w)
    {
        w.Int(Seed);
    }
}

/// <summary>Somebody uses a command, of the game or of a plugin. Change <c>Name</c> and <c>Args</c>.</summary>
public sealed partial class CommandExecuting : CancellableEvent, IEvent<CommandExecuting>
{
    public Player? Player { get; internal init; }
    public CommandOrigin Origin { get; internal init; }
    public string Name { get; set; } = "";
    public List<string> Args { get; set; } = [];
    internal CommandExecuting() { }
    static uint IEvent<CommandExecuting>.Number => 0xb5600556;
    static bool IEvent<CommandExecuting>.CanChange => true;
    static CommandExecuting IEvent<CommandExecuting>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Origin = (CommandOrigin)r.UInt(),
        Name = r.Text(),
        Args = r.List(static (ref Reader r) => r.Text()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.UInt((uint)Origin);
        w.Text(Name);
        w.UInt((uint)Args.Count); foreach (var v0 in Args) { w.Text(v0); }
        w.Bool(Allowed);
    }
}

/// <summary>Change <c>Response</c>, what the sender gets to read.</summary>
public sealed partial class CommandExecuted : Event, IEvent<CommandExecuted>
{
    public Player? Player { get; internal init; }
    public CommandOrigin Origin { get; internal init; }
    public string Name { get; internal init; } = "";
    public List<string> Args { get; internal init; } = [];
    public bool Success { get; internal init; }
    public string Response { get; set; } = "";
    internal CommandExecuted() { }
    static uint IEvent<CommandExecuted>.Number => 0x7c92f734;
    static bool IEvent<CommandExecuted>.CanChange => true;
    static CommandExecuted IEvent<CommandExecuted>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Origin = (CommandOrigin)r.UInt(),
        Name = r.Text(),
        Args = r.List(static (ref Reader r) => r.Text()),
        Success = r.Bool(),
        Response = r.Text(),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.UInt((uint)Origin);
        w.Text(Name);
        w.UInt((uint)Args.Count); foreach (var v0 in Args) { w.Text(v0); }
        w.Bool(Success);
        w.Text(Response);
    }
}

/// <summary>A ban goes to the list. Change <c>Ban</c>.</summary>
public sealed partial class BanIssuing : CancellableEvent, IEvent<BanIssuing>
{
    public Ban Ban { get; set; } = null!;
    internal BanIssuing() { }
    static uint IEvent<BanIssuing>.Number => 0x7f94a5d2;
    static bool IEvent<BanIssuing>.CanChange => true;
    static BanIssuing IEvent<BanIssuing>.Read(ref Reader r) => new()
    {
        Ban = Ban.Read(ref r),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        Ban.Write(w);
        w.Bool(Allowed);
    }
}

public sealed partial class BanIssued : Event, IEvent<BanIssued>
{
    public Ban Ban { get; internal init; } = null!;
    internal BanIssued() { }
    static uint IEvent<BanIssued>.Number => 0x5ab0f241;
    static bool IEvent<BanIssued>.CanChange => false;
    static BanIssued IEvent<BanIssued>.Read(ref Reader r) => new()
    {
        Ban = Ban.Read(ref r),
    };
    internal override void Write(Writer w)
    {
        Ban.Write(w);
    }
}

public sealed partial class BanRevoking : CancellableEvent, IEvent<BanRevoking>
{
    public BanKind Kind { get; internal init; }
    public string Id { get; internal init; } = "";
    internal BanRevoking() { }
    static uint IEvent<BanRevoking>.Number => 0xed1aebfe;
    static bool IEvent<BanRevoking>.CanChange => true;
    static BanRevoking IEvent<BanRevoking>.Read(ref Reader r) => new()
    {
        Kind = (BanKind)r.UInt(),
        Id = r.Text(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt((uint)Kind);
        w.Text(Id);
        w.Bool(Allowed);
    }
}

public sealed partial class BanRevoked : Event, IEvent<BanRevoked>
{
    public BanKind Kind { get; internal init; }
    public string Id { get; internal init; } = "";
    internal BanRevoked() { }
    static uint IEvent<BanRevoked>.Number => 0x1424c95d;
    static bool IEvent<BanRevoked>.CanChange => false;
    static BanRevoked IEvent<BanRevoked>.Read(ref Reader r) => new()
    {
        Kind = (BanKind)r.UInt(),
        Id = r.Text(),
    };
    internal override void Write(Writer w)
    {
        w.UInt((uint)Kind);
        w.Text(Id);
    }
}

/// <summary>An admin writes in the admin chat. Change <c>Message</c>.</summary>
public sealed partial class AdminChatSending : CancellableEvent, IEvent<AdminChatSending>
{
    public Player? Player { get; internal init; }
    public string Message { get; set; } = "";
    internal AdminChatSending() { }
    static uint IEvent<AdminChatSending>.Number => 0xc3963d6d;
    static bool IEvent<AdminChatSending>.CanChange => true;
    static AdminChatSending IEvent<AdminChatSending>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Message = r.Text(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.Text(Message);
        w.Bool(Allowed);
    }
}

public sealed partial class AdminChatSent : Event, IEvent<AdminChatSent>
{
    public Player? Player { get; internal init; }
    public string Message { get; internal init; } = "";
    internal AdminChatSent() { }
    static uint IEvent<AdminChatSent>.Number => 0xec79415f;
    static bool IEvent<AdminChatSent>.CanChange => false;
    static AdminChatSent IEvent<AdminChatSent>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Message = r.Text(),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.Text(Message);
    }
}

/// <summary>Another plugin called <c>Server.Publish</c>.</summary>
public sealed partial class PluginMessage : Event, IEvent<PluginMessage>
{
    public string Topic { get; internal init; } = "";
    public byte[] Data { get; internal init; } = [];
    internal PluginMessage() { }
    static uint IEvent<PluginMessage>.Number => 0x8f6bfca2;
    static bool IEvent<PluginMessage>.CanChange => false;
    static PluginMessage IEvent<PluginMessage>.Read(ref Reader r) => new()
    {
        Topic = r.Text(),
        Data = r.Bytes(),
    };
    internal override void Write(Writer w)
    {
        w.Text(Topic);
        w.Bytes(Data);
    }
}

/// <summary>Somebody asks to join and the server is about to let them. Change <c>Reason</c>, the text they get when this is cancelled.</summary>
public sealed partial class PlayerPreAuthenticating : CancellableEvent, IEvent<PlayerPreAuthenticating>
{
    public string UserId { get; internal init; } = "";
    public string IpAddress { get; internal init; } = "";
    public string Country { get; internal init; } = "";
    public string Reason { get; set; } = "";
    internal PlayerPreAuthenticating() { }
    static uint IEvent<PlayerPreAuthenticating>.Number => 0xae308a7c;
    static bool IEvent<PlayerPreAuthenticating>.CanChange => true;
    static PlayerPreAuthenticating IEvent<PlayerPreAuthenticating>.Read(ref Reader r) => new()
    {
        UserId = r.Text(),
        IpAddress = r.Text(),
        Country = r.Text(),
        Reason = r.Text(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.Text(UserId);
        w.Text(IpAddress);
        w.Text(Country);
        w.Text(Reason);
        w.Bool(Allowed);
    }
}

/// <summary>A player is in and their account is checked.</summary>
public sealed partial class PlayerJoined : Event, IEvent<PlayerJoined>
{
    public Player Player { get; internal init; } = null!;
    internal PlayerJoined() { }
    static uint IEvent<PlayerJoined>.Number => 0x0660472d;
    static bool IEvent<PlayerJoined>.CanChange => false;
    static PlayerJoined IEvent<PlayerJoined>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
    }
}

/// <summary>The player is leaving but still there.</summary>
public sealed partial class PlayerLeft : Event, IEvent<PlayerLeft>
{
    public Player Player { get; internal init; } = null!;
    internal PlayerLeft() { }
    static uint IEvent<PlayerLeft>.Number => 0x00e0041d;
    static bool IEvent<PlayerLeft>.CanChange => false;
    static PlayerLeft IEvent<PlayerLeft>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
    }
}

/// <summary>Change <c>Reason</c>.</summary>
public sealed partial class PlayerKicking : CancellableEvent, IEvent<PlayerKicking>
{
    public Player Player { get; internal init; } = null!;
    public Player? Issuer { get; internal init; }
    public string Reason { get; set; } = "";
    internal PlayerKicking() { }
    static uint IEvent<PlayerKicking>.Number => 0x4a74ba74;
    static bool IEvent<PlayerKicking>.CanChange => true;
    static PlayerKicking IEvent<PlayerKicking>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Issuer = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Reason = r.Text(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Issuer is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.Text(Reason);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerKicked : Event, IEvent<PlayerKicked>
{
    public Player Player { get; internal init; } = null!;
    public Player? Issuer { get; internal init; }
    public string Reason { get; internal init; } = "";
    internal PlayerKicked() { }
    static uint IEvent<PlayerKicked>.Number => 0x7cf7385b;
    static bool IEvent<PlayerKicked>.CanChange => false;
    static PlayerKicked IEvent<PlayerKicked>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Issuer = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Reason = r.Text(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Issuer is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.Text(Reason);
    }
}

/// <summary>Change <c>Seconds</c> and <c>Reason</c>.</summary>
public sealed partial class PlayerBanning : CancellableEvent, IEvent<PlayerBanning>
{
    public Player Player { get; internal init; } = null!;
    public Player? Issuer { get; internal init; }
    public long Seconds { get; set; }
    public string Reason { get; set; } = "";
    internal PlayerBanning() { }
    static uint IEvent<PlayerBanning>.Number => 0x3f5b730f;
    static bool IEvent<PlayerBanning>.CanChange => true;
    static PlayerBanning IEvent<PlayerBanning>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Issuer = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Seconds = (long)r.ULong(),
        Reason = r.Text(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Issuer is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.ULong((ulong)Seconds);
        w.Text(Reason);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerBanned : Event, IEvent<PlayerBanned>
{
    public Player Player { get; internal init; } = null!;
    public Player? Issuer { get; internal init; }
    public long Seconds { get; internal init; }
    public string Reason { get; internal init; } = "";
    internal PlayerBanned() { }
    static uint IEvent<PlayerBanned>.Number => 0x918d1b2a;
    static bool IEvent<PlayerBanned>.CanChange => false;
    static PlayerBanned IEvent<PlayerBanned>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Issuer = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Seconds = (long)r.ULong(),
        Reason = r.Text(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Issuer is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.ULong((ulong)Seconds);
        w.Text(Reason);
    }
}

public sealed partial class PlayerMuting : CancellableEvent, IEvent<PlayerMuting>
{
    public Player Player { get; internal init; } = null!;
    public bool Intercom { get; internal init; }
    internal PlayerMuting() { }
    static uint IEvent<PlayerMuting>.Number => 0xead6b66f;
    static bool IEvent<PlayerMuting>.CanChange => true;
    static PlayerMuting IEvent<PlayerMuting>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Intercom = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Intercom);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerMuted : Event, IEvent<PlayerMuted>
{
    public Player Player { get; internal init; } = null!;
    public bool Intercom { get; internal init; }
    internal PlayerMuted() { }
    static uint IEvent<PlayerMuted>.Number => 0x70f3c910;
    static bool IEvent<PlayerMuted>.CanChange => false;
    static PlayerMuted IEvent<PlayerMuted>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Intercom = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Intercom);
    }
}

public sealed partial class PlayerUnmuting : CancellableEvent, IEvent<PlayerUnmuting>
{
    public Player Player { get; internal init; } = null!;
    public bool Intercom { get; internal init; }
    internal PlayerUnmuting() { }
    static uint IEvent<PlayerUnmuting>.Number => 0xabf8e8e8;
    static bool IEvent<PlayerUnmuting>.CanChange => true;
    static PlayerUnmuting IEvent<PlayerUnmuting>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Intercom = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Intercom);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerUnmuted : Event, IEvent<PlayerUnmuted>
{
    public Player Player { get; internal init; } = null!;
    public bool Intercom { get; internal init; }
    internal PlayerUnmuted() { }
    static uint IEvent<PlayerUnmuted>.Number => 0x587b7779;
    static bool IEvent<PlayerUnmuted>.CanChange => false;
    static PlayerUnmuted IEvent<PlayerUnmuted>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Intercom = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Intercom);
    }
}

/// <summary>A player reports another one to the admins of the server. Change <c>Reason</c>.</summary>
public sealed partial class PlayerReporting : CancellableEvent, IEvent<PlayerReporting>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    public string Reason { get; set; } = "";
    internal PlayerReporting() { }
    static uint IEvent<PlayerReporting>.Number => 0xc3cb7ef3;
    static bool IEvent<PlayerReporting>.CanChange => true;
    static PlayerReporting IEvent<PlayerReporting>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
        Reason = r.Text(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
        w.Text(Reason);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerReported : Event, IEvent<PlayerReported>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    public string Reason { get; internal init; } = "";
    internal PlayerReported() { }
    static uint IEvent<PlayerReported>.Number => 0x137bff88;
    static bool IEvent<PlayerReported>.CanChange => false;
    static PlayerReported IEvent<PlayerReported>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
        Reason = r.Text(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
        w.Text(Reason);
    }
}

/// <summary>A player reports a cheater to the global moderators.</summary>
public sealed partial class CheaterReporting : CancellableEvent, IEvent<CheaterReporting>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    public string Reason { get; internal init; } = "";
    internal CheaterReporting() { }
    static uint IEvent<CheaterReporting>.Number => 0x82bdbef2;
    static bool IEvent<CheaterReporting>.CanChange => true;
    static CheaterReporting IEvent<CheaterReporting>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
        Reason = r.Text(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
        w.Text(Reason);
        w.Bool(Allowed);
    }
}

public sealed partial class CheaterReported : Event, IEvent<CheaterReported>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    public string Reason { get; internal init; } = "";
    internal CheaterReported() { }
    static uint IEvent<CheaterReported>.Number => 0x2a9e6513;
    static bool IEvent<CheaterReported>.CanChange => false;
    static CheaterReported IEvent<CheaterReported>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
        Reason = r.Text(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
        w.Text(Reason);
    }
}

/// <summary>Change <c>Name</c>, the display name.</summary>
public sealed partial class PlayerChangingNickname : CancellableEvent, IEvent<PlayerChangingNickname>
{
    public Player Player { get; internal init; } = null!;
    public string? Old { get; internal init; }
    public string? Name { get; set; }
    internal PlayerChangingNickname() { }
    static uint IEvent<PlayerChangingNickname>.Number => 0x9ab79ee3;
    static bool IEvent<PlayerChangingNickname>.CanChange => true;
    static PlayerChangingNickname IEvent<PlayerChangingNickname>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Old = (r.Bool() ? r.Text() : (string?)null),
        Name = (r.Bool() ? r.Text() : (string?)null),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Old is { } v0) { w.Bool(true); w.Text(v0); } else { w.Bool(false); } }
        { if (Name is { } v0) { w.Bool(true); w.Text(v0); } else { w.Bool(false); } }
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerChangedNickname : Event, IEvent<PlayerChangedNickname>
{
    public Player Player { get; internal init; } = null!;
    public string? Old { get; internal init; }
    public string? Name { get; internal init; }
    internal PlayerChangedNickname() { }
    static uint IEvent<PlayerChangedNickname>.Number => 0xdfb7e4b8;
    static bool IEvent<PlayerChangedNickname>.CanChange => false;
    static PlayerChangedNickname IEvent<PlayerChangedNickname>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Old = (r.Bool() ? r.Text() : (string?)null),
        Name = (r.Bool() ? r.Text() : (string?)null),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Old is { } v0) { w.Bool(true); w.Text(v0); } else { w.Bool(false); } }
        { if (Name is { } v0) { w.Bool(true); w.Text(v0); } else { w.Bool(false); } }
    }
}

/// <summary>Change <c>Group</c>, the name in the Remote Admin config.</summary>
public sealed partial class PlayerChangingGroup : CancellableEvent, IEvent<PlayerChangingGroup>
{
    public Player Player { get; internal init; } = null!;
    public string? Group { get; set; }
    internal PlayerChangingGroup() { }
    static uint IEvent<PlayerChangingGroup>.Number => 0xf1f14c19;
    static bool IEvent<PlayerChangingGroup>.CanChange => true;
    static PlayerChangingGroup IEvent<PlayerChangingGroup>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Group = (r.Bool() ? r.Text() : (string?)null),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Group is { } v0) { w.Bool(true); w.Text(v0); } else { w.Bool(false); } }
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerChangedGroup : Event, IEvent<PlayerChangedGroup>
{
    public Player Player { get; internal init; } = null!;
    public string? Group { get; internal init; }
    internal PlayerChangedGroup() { }
    static uint IEvent<PlayerChangedGroup>.Number => 0x14a08e74;
    static bool IEvent<PlayerChangedGroup>.CanChange => false;
    static PlayerChangedGroup IEvent<PlayerChangedGroup>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Group = (r.Bool() ? r.Text() : (string?)null),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Group is { } v0) { w.Bool(true); w.Text(v0); } else { w.Bool(false); } }
    }
}

public sealed partial class PlayerChangingBadge : CancellableEvent, IEvent<PlayerChangingBadge>
{
    public Player Player { get; internal init; } = null!;
    public bool Visible { get; internal init; }
    internal PlayerChangingBadge() { }
    static uint IEvent<PlayerChangingBadge>.Number => 0xa049751a;
    static bool IEvent<PlayerChangingBadge>.CanChange => true;
    static PlayerChangingBadge IEvent<PlayerChangingBadge>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Visible = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Visible);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerChangedBadge : Event, IEvent<PlayerChangedBadge>
{
    public Player Player { get; internal init; } = null!;
    public bool Visible { get; internal init; }
    internal PlayerChangedBadge() { }
    static uint IEvent<PlayerChangedBadge>.Number => 0xaf4e0daf;
    static bool IEvent<PlayerChangedBadge>.CanChange => false;
    static PlayerChangedBadge IEvent<PlayerChangedBadge>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Visible = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Visible);
    }
}

/// <summary>A player changed one of the settings of <c>Settings.Define</c>, or sends what they have chosen before.</summary>
public sealed partial class PlayerChangedSetting : Event, IEvent<PlayerChangedSetting>
{
    public Player Player { get; internal init; } = null!;
    public int Id { get; internal init; }
    public SettingAnswer Answer { get; internal init; } = null!;
    internal PlayerChangedSetting() { }
    static uint IEvent<PlayerChangedSetting>.Number => 0x875399a9;
    static bool IEvent<PlayerChangedSetting>.CanChange => false;
    static PlayerChangedSetting IEvent<PlayerChangedSetting>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Id = r.Int(),
        Answer = SettingAnswer.Read(ref r),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Int(Id);
        Answer.Write(w);
    }
}

public sealed partial class PlayerGotAchievement : Event, IEvent<PlayerGotAchievement>
{
    public Player Player { get; internal init; } = null!;
    public Achievement Achievement { get; internal init; }
    internal PlayerGotAchievement() { }
    static uint IEvent<PlayerGotAchievement>.Number => 0x339b38d3;
    static bool IEvent<PlayerGotAchievement>.CanChange => false;
    static PlayerGotAchievement IEvent<PlayerGotAchievement>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Achievement = (Achievement)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Achievement);
    }
}

/// <summary>Change <c>Role</c>, <c>Reason</c> and <c>Flags</c>.</summary>
public sealed partial class PlayerChangingRole : CancellableEvent, IEvent<PlayerChangingRole>
{
    public Player Player { get; internal init; } = null!;
    public RoleTypeId Old { get; internal init; }
    public RoleTypeId Role { get; set; }
    public RoleChangeReason Reason { get; set; }
    public SpawnFlags Flags { get; set; }
    internal PlayerChangingRole() { }
    static uint IEvent<PlayerChangingRole>.Number => 0x115fd6cf;
    static bool IEvent<PlayerChangingRole>.CanChange => true;
    static PlayerChangingRole IEvent<PlayerChangingRole>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Old = (RoleTypeId)((int)r.UInt() - 1),
        Role = (RoleTypeId)((int)r.UInt() - 1),
        Reason = (RoleChangeReason)r.UInt(),
        Flags = (SpawnFlags)r.Byte(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)((int)Old + 1));
        w.UInt((uint)((int)Role + 1));
        w.UInt((uint)Reason);
        w.Byte((byte)Flags);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerChangedRole : Event, IEvent<PlayerChangedRole>
{
    public Player Player { get; internal init; } = null!;
    public RoleTypeId Old { get; internal init; }
    public RoleTypeId Role { get; internal init; }
    public RoleChangeReason Reason { get; internal init; }
    public SpawnFlags Flags { get; internal init; }
    internal PlayerChangedRole() { }
    static uint IEvent<PlayerChangedRole>.Number => 0x651e2ad2;
    static bool IEvent<PlayerChangedRole>.CanChange => false;
    static PlayerChangedRole IEvent<PlayerChangedRole>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Old = (RoleTypeId)((int)r.UInt() - 1),
        Role = (RoleTypeId)((int)r.UInt() - 1),
        Reason = (RoleChangeReason)r.UInt(),
        Flags = (SpawnFlags)r.Byte(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)((int)Old + 1));
        w.UInt((uint)((int)Role + 1));
        w.UInt((uint)Reason);
        w.Byte((byte)Flags);
    }
}

/// <summary>Change <c>Position</c> and <c>Yaw</c>. Cancelling leaves the player where they are.</summary>
public sealed partial class PlayerSpawning : CancellableEvent, IEvent<PlayerSpawning>
{
    public Player Player { get; internal init; } = null!;
    public RoleTypeId Role { get; internal init; }
    public Vector3 Position { get; set; }
    public float Yaw { get; set; }
    internal PlayerSpawning() { }
    static uint IEvent<PlayerSpawning>.Number => 0xe850c9c6;
    static bool IEvent<PlayerSpawning>.CanChange => true;
    static PlayerSpawning IEvent<PlayerSpawning>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Role = (RoleTypeId)((int)r.UInt() - 1),
        Position = r.Vector3(),
        Yaw = r.Float(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)((int)Role + 1));
        w.Vector3(Position);
        w.Float(Yaw);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerSpawned : Event, IEvent<PlayerSpawned>
{
    public Player Player { get; internal init; } = null!;
    public RoleTypeId Role { get; internal init; }
    public Vector3 Position { get; internal init; }
    public float Yaw { get; internal init; }
    internal PlayerSpawned() { }
    static uint IEvent<PlayerSpawned>.Number => 0x651785db;
    static bool IEvent<PlayerSpawned>.CanChange => false;
    static PlayerSpawned IEvent<PlayerSpawned>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Role = (RoleTypeId)((int)r.UInt() - 1),
        Position = r.Vector3(),
        Yaw = r.Float(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)((int)Role + 1));
        w.Vector3(Position);
        w.Float(Yaw);
    }
}

/// <summary>A new role brings items and ammo. Change <c>Items</c>, <c>Ammo</c> and <c>Clear</c>, whether the old items go away.</summary>
public sealed partial class PlayerReceivingLoadout : CancellableEvent, IEvent<PlayerReceivingLoadout>
{
    public Player Player { get; internal init; } = null!;
    public List<ItemType> Items { get; set; } = [];
    public List<(ItemType, int)> Ammo { get; set; } = [];
    public bool Clear { get; set; }
    internal PlayerReceivingLoadout() { }
    static uint IEvent<PlayerReceivingLoadout>.Number => 0x8d78fc58;
    static bool IEvent<PlayerReceivingLoadout>.CanChange => true;
    static PlayerReceivingLoadout IEvent<PlayerReceivingLoadout>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Items = r.List(static (ref Reader r) => (ItemType)((int)r.UInt() - 1)),
        Ammo = r.List(static (ref Reader r) => ((ItemType)((int)r.UInt() - 1), (int)r.UInt())),
        Clear = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Items.Count); foreach (var v0 in Items) { w.UInt((uint)((int)v0 + 1)); }
        w.UInt((uint)Ammo.Count); foreach (var v0 in Ammo) { w.UInt((uint)((int)v0.Item1 + 1)); w.UInt((uint)Math.Clamp(v0.Item2, 0, 0xffff)); }
        w.Bool(Clear);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerReceivedLoadout : Event, IEvent<PlayerReceivedLoadout>
{
    public Player Player { get; internal init; } = null!;
    public List<ItemType> Items { get; internal init; } = [];
    public List<(ItemType, int)> Ammo { get; internal init; } = [];
    public bool Clear { get; internal init; }
    internal PlayerReceivedLoadout() { }
    static uint IEvent<PlayerReceivedLoadout>.Number => 0xd533e1b9;
    static bool IEvent<PlayerReceivedLoadout>.CanChange => false;
    static PlayerReceivedLoadout IEvent<PlayerReceivedLoadout>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Items = r.List(static (ref Reader r) => (ItemType)((int)r.UInt() - 1)),
        Ammo = r.List(static (ref Reader r) => ((ItemType)((int)r.UInt() - 1), (int)r.UInt())),
        Clear = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Items.Count); foreach (var v0 in Items) { w.UInt((uint)((int)v0 + 1)); }
        w.UInt((uint)Ammo.Count); foreach (var v0 in Ammo) { w.UInt((uint)((int)v0.Item1 + 1)); w.UInt((uint)Math.Clamp(v0.Item2, 0, 0xffff)); }
        w.Bool(Clear);
    }
}

/// <summary>Change <c>Damage.Amount</c>.</summary>
public sealed partial class PlayerHurting : CancellableEvent, IEvent<PlayerHurting>
{
    public Player Player { get; internal init; } = null!;
    public Player? Attacker { get; internal init; }
    public Damage Damage { get; internal init; } = null!;
    internal PlayerHurting() { }
    static uint IEvent<PlayerHurting>.Number => 0xdcff7992;
    static bool IEvent<PlayerHurting>.CanChange => true;
    static PlayerHurting IEvent<PlayerHurting>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Attacker = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Damage = Damage.Read(ref r),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Attacker is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        Damage.Write(w);
        w.Bool(Allowed);
    }
}

/// <summary><c>Damage.Amount</c> is what was left after armour and effects.</summary>
public sealed partial class PlayerHurt : Event, IEvent<PlayerHurt>
{
    public Player Player { get; internal init; } = null!;
    public Player? Attacker { get; internal init; }
    public Damage Damage { get; internal init; } = null!;
    internal PlayerHurt() { }
    static uint IEvent<PlayerHurt>.Number => 0x400bf3d6;
    static bool IEvent<PlayerHurt>.CanChange => false;
    static PlayerHurt IEvent<PlayerHurt>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Attacker = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Damage = Damage.Read(ref r),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Attacker is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        Damage.Write(w);
    }
}

/// <summary>Cancelling keeps the player alive, with 1 health if nothing is left.</summary>
public sealed partial class PlayerDying : CancellableEvent, IEvent<PlayerDying>
{
    public Player Player { get; internal init; } = null!;
    public Player? Attacker { get; internal init; }
    public Damage Damage { get; internal init; } = null!;
    internal PlayerDying() { }
    static uint IEvent<PlayerDying>.Number => 0x15b72858;
    static bool IEvent<PlayerDying>.CanChange => true;
    static PlayerDying IEvent<PlayerDying>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Attacker = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Damage = Damage.Read(ref r),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Attacker is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        Damage.Write(w);
        w.Bool(Allowed);
    }
}

/// <summary>The player is a spectator now. <c>Old</c> and <c>Position</c> are from before.</summary>
public sealed partial class PlayerDied : Event, IEvent<PlayerDied>
{
    public Player Player { get; internal init; } = null!;
    public Player? Attacker { get; internal init; }
    public Damage Damage { get; internal init; } = null!;
    public RoleTypeId Old { get; internal init; }
    public Vector3 Position { get; internal init; }
    internal PlayerDied() { }
    static uint IEvent<PlayerDied>.Number => 0x8118e1b5;
    static bool IEvent<PlayerDied>.CanChange => false;
    static PlayerDied IEvent<PlayerDied>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Attacker = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Damage = Damage.Read(ref r),
        Old = (RoleTypeId)((int)r.UInt() - 1),
        Position = r.Vector3(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Attacker is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        Damage.Write(w);
        w.UInt((uint)((int)Old + 1));
        w.Vector3(Position);
    }
}

public sealed partial class RagdollSpawning : CancellableEvent, IEvent<RagdollSpawning>
{
    public Player Player { get; internal init; } = null!;
    public RoleTypeId Role { get; internal init; }
    public Damage Damage { get; internal init; } = null!;
    internal RagdollSpawning() { }
    static uint IEvent<RagdollSpawning>.Number => 0xc2d811fc;
    static bool IEvent<RagdollSpawning>.CanChange => true;
    static RagdollSpawning IEvent<RagdollSpawning>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Role = (RoleTypeId)((int)r.UInt() - 1),
        Damage = Damage.Read(ref r),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)((int)Role + 1));
        Damage.Write(w);
        w.Bool(Allowed);
    }
}

public sealed partial class RagdollSpawned : Event, IEvent<RagdollSpawned>
{
    public Player Player { get; internal init; } = null!;
    public Ragdoll Ragdoll { get; internal init; } = null!;
    public Damage Damage { get; internal init; } = null!;
    internal RagdollSpawned() { }
    static uint IEvent<RagdollSpawned>.Number => 0x0988f0b4;
    static bool IEvent<RagdollSpawned>.CanChange => false;
    static RagdollSpawned IEvent<RagdollSpawned>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Ragdoll = new Ragdoll(r.UInt()),
        Damage = Damage.Read(ref r),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Ragdoll.Id);
        Damage.Write(w);
    }
}

/// <summary>Change <c>Role</c>, or <c>Scenario</c>, which is what the player reads about it. With <c>null</c> nobody escapes. If this is cancelled it comes again in every frame the player stays there.</summary>
public sealed partial class PlayerEscaping : CancellableEvent, IEvent<PlayerEscaping>
{
    public Player Player { get; internal init; } = null!;
    public RoleTypeId Old { get; internal init; }
    public RoleTypeId Role { get; set; }
    public EscapeScenario Scenario { get; set; }
    internal PlayerEscaping() { }
    static uint IEvent<PlayerEscaping>.Number => 0xe57cb21a;
    static bool IEvent<PlayerEscaping>.CanChange => true;
    static PlayerEscaping IEvent<PlayerEscaping>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Old = (RoleTypeId)((int)r.UInt() - 1),
        Role = (RoleTypeId)((int)r.UInt() - 1),
        Scenario = (EscapeScenario)r.UInt(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)((int)Old + 1));
        w.UInt((uint)((int)Role + 1));
        w.UInt((uint)Scenario);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerEscaped : Event, IEvent<PlayerEscaped>
{
    public Player Player { get; internal init; } = null!;
    public RoleTypeId Old { get; internal init; }
    public RoleTypeId Role { get; internal init; }
    public EscapeScenario Scenario { get; internal init; }
    internal PlayerEscaped() { }
    static uint IEvent<PlayerEscaped>.Number => 0x1ea9b993;
    static bool IEvent<PlayerEscaped>.CanChange => false;
    static PlayerEscaped IEvent<PlayerEscaped>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Old = (RoleTypeId)((int)r.UInt() - 1),
        Role = (RoleTypeId)((int)r.UInt() - 1),
        Scenario = (EscapeScenario)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)((int)Old + 1));
        w.UInt((uint)((int)Role + 1));
        w.UInt((uint)Scenario);
    }
}

public sealed partial class PlayerCuffing : CancellableEvent, IEvent<PlayerCuffing>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal PlayerCuffing() { }
    static uint IEvent<PlayerCuffing>.Number => 0xaf52f006;
    static bool IEvent<PlayerCuffing>.CanChange => true;
    static PlayerCuffing IEvent<PlayerCuffing>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerCuffed : Event, IEvent<PlayerCuffed>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal PlayerCuffed() { }
    static uint IEvent<PlayerCuffed>.Number => 0x9ca6d5e5;
    static bool IEvent<PlayerCuffed>.CanChange => false;
    static PlayerCuffed IEvent<PlayerCuffed>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
    }
}

/// <summary><c>Player</c> is <c>null</c> if nobody unties them, like when the captor is gone.</summary>
public sealed partial class PlayerUncuffing : CancellableEvent, IEvent<PlayerUncuffing>
{
    public Player? Player { get; internal init; }
    public Player Target { get; internal init; } = null!;
    internal PlayerUncuffing() { }
    static uint IEvent<PlayerUncuffing>.Number => 0x71a89af6;
    static bool IEvent<PlayerUncuffing>.CanChange => true;
    static PlayerUncuffing IEvent<PlayerUncuffing>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Target = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.UInt(Target.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerUncuffed : Event, IEvent<PlayerUncuffed>
{
    public Player? Player { get; internal init; }
    public Player Target { get; internal init; } = null!;
    internal PlayerUncuffed() { }
    static uint IEvent<PlayerUncuffed>.Number => 0x77e58d0b;
    static bool IEvent<PlayerUncuffed>.CanChange => false;
    static PlayerUncuffed IEvent<PlayerUncuffed>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Target = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.UInt(Target.Id);
    }
}

/// <summary>Change <c>Intensity</c> and <c>Seconds</c>.</summary>
public sealed partial class PlayerUpdatingEffect : CancellableEvent, IEvent<PlayerUpdatingEffect>
{
    public Player Player { get; internal init; } = null!;
    public Effect Effect { get; internal init; }
    public int Old { get; internal init; }
    public int Intensity { get; set; }
    public float Seconds { get; set; }
    internal PlayerUpdatingEffect() { }
    static uint IEvent<PlayerUpdatingEffect>.Number => 0x188cfa35;
    static bool IEvent<PlayerUpdatingEffect>.CanChange => true;
    static PlayerUpdatingEffect IEvent<PlayerUpdatingEffect>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Effect = (Effect)r.UInt(),
        Old = (int)r.Byte(),
        Intensity = (int)r.Byte(),
        Seconds = r.Float(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Effect);
        w.Byte((byte)Math.Clamp(Old, 0, 0xff));
        w.Byte((byte)Math.Clamp(Intensity, 0, 0xff));
        w.Float(Seconds);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerUpdatedEffect : Event, IEvent<PlayerUpdatedEffect>
{
    public Player Player { get; internal init; } = null!;
    public Effect Effect { get; internal init; }
    public int Old { get; internal init; }
    public int Intensity { get; internal init; }
    public float Seconds { get; internal init; }
    internal PlayerUpdatedEffect() { }
    static uint IEvent<PlayerUpdatedEffect>.Number => 0xc3346f4e;
    static bool IEvent<PlayerUpdatedEffect>.CanChange => false;
    static PlayerUpdatedEffect IEvent<PlayerUpdatedEffect>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Effect = (Effect)r.UInt(),
        Old = (int)r.Byte(),
        Intensity = (int)r.Byte(),
        Seconds = r.Float(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Effect);
        w.Byte((byte)Math.Clamp(Old, 0, 0xff));
        w.Byte((byte)Math.Clamp(Intensity, 0, 0xff));
        w.Float(Seconds);
    }
}

public sealed partial class HumeShieldBroken : Event, IEvent<HumeShieldBroken>
{
    public Player Player { get; internal init; } = null!;
    internal HumeShieldBroken() { }
    static uint IEvent<HumeShieldBroken>.Number => 0xabf9d66c;
    static bool IEvent<HumeShieldBroken>.CanChange => false;
    static HumeShieldBroken IEvent<HumeShieldBroken>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
    }
}

public sealed partial class PlayerChangedSpectator : Event, IEvent<PlayerChangedSpectator>
{
    public Player Player { get; internal init; } = null!;
    public Player? Old { get; internal init; }
    public Player? Target { get; internal init; }
    internal PlayerChangedSpectator() { }
    static uint IEvent<PlayerChangedSpectator>.Number => 0x1cd81b11;
    static bool IEvent<PlayerChangedSpectator>.CanChange => false;
    static PlayerChangedSpectator IEvent<PlayerChangedSpectator>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Old = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Target = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Old is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        { if (Target is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
    }
}

public sealed partial class PlayerJumped : Event, IEvent<PlayerJumped>
{
    public Player Player { get; internal init; } = null!;
    public float Strength { get; internal init; }
    internal PlayerJumped() { }
    static uint IEvent<PlayerJumped>.Number => 0x8226e9f9;
    static bool IEvent<PlayerJumped>.CanChange => false;
    static PlayerJumped IEvent<PlayerJumped>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Strength = r.Float(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Float(Strength);
    }
}

public sealed partial class PlayerChangedMovement : Event, IEvent<PlayerChangedMovement>
{
    public Player Player { get; internal init; } = null!;
    public MovementState Old { get; internal init; }
    public MovementState State { get; internal init; }
    internal PlayerChangedMovement() { }
    static uint IEvent<PlayerChangedMovement>.Number => 0x7ebcf13d;
    static bool IEvent<PlayerChangedMovement>.CanChange => false;
    static PlayerChangedMovement IEvent<PlayerChangedMovement>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Old = (MovementState)r.UInt(),
        State = (MovementState)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Old);
        w.UInt((uint)State);
    }
}

public sealed partial class PlayerChangedRoom : Event, IEvent<PlayerChangedRoom>
{
    public Player Player { get; internal init; } = null!;
    public Room? Old { get; internal init; }
    public Room? Room { get; internal init; }
    internal PlayerChangedRoom() { }
    static uint IEvent<PlayerChangedRoom>.Number => 0x283470b5;
    static bool IEvent<PlayerChangedRoom>.CanChange => false;
    static PlayerChangedRoom IEvent<PlayerChangedRoom>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Old = (r.Bool() ? new Room(r.UInt()) : (Room?)null),
        Room = (r.Bool() ? new Room(r.UInt()) : (Room?)null),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Old is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        { if (Room is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
    }
}

public sealed partial class PlayerChangedZone : Event, IEvent<PlayerChangedZone>
{
    public Player Player { get; internal init; } = null!;
    public FacilityZone Old { get; internal init; }
    public FacilityZone Zone { get; internal init; }
    internal PlayerChangedZone() { }
    static uint IEvent<PlayerChangedZone>.Number => 0xcad86641;
    static bool IEvent<PlayerChangedZone>.CanChange => false;
    static PlayerChangedZone IEvent<PlayerChangedZone>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Old = (FacilityZone)r.UInt(),
        Zone = (FacilityZone)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Old);
        w.UInt((uint)Zone);
    }
}

public sealed partial class PlayerTogglingNoclip : CancellableEvent, IEvent<PlayerTogglingNoclip>
{
    public Player Player { get; internal init; } = null!;
    public bool Enabled { get; internal init; }
    internal PlayerTogglingNoclip() { }
    static uint IEvent<PlayerTogglingNoclip>.Number => 0x29220abb;
    static bool IEvent<PlayerTogglingNoclip>.CanChange => true;
    static PlayerTogglingNoclip IEvent<PlayerTogglingNoclip>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Enabled = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Enabled);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerToggledNoclip : Event, IEvent<PlayerToggledNoclip>
{
    public Player Player { get; internal init; } = null!;
    public bool Enabled { get; internal init; }
    internal PlayerToggledNoclip() { }
    static uint IEvent<PlayerToggledNoclip>.Number => 0x84d854b0;
    static bool IEvent<PlayerToggledNoclip>.CanChange => false;
    static PlayerToggledNoclip IEvent<PlayerToggledNoclip>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Enabled = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Enabled);
    }
}

public sealed partial class PlayerEnteringPocket : CancellableEvent, IEvent<PlayerEnteringPocket>
{
    public Player Player { get; internal init; } = null!;
    internal PlayerEnteringPocket() { }
    static uint IEvent<PlayerEnteringPocket>.Number => 0x09d88d36;
    static bool IEvent<PlayerEnteringPocket>.CanChange => true;
    static PlayerEnteringPocket IEvent<PlayerEnteringPocket>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerEnteredPocket : Event, IEvent<PlayerEnteredPocket>
{
    public Player Player { get; internal init; } = null!;
    internal PlayerEnteredPocket() { }
    static uint IEvent<PlayerEnteredPocket>.Number => 0x026ecfb1;
    static bool IEvent<PlayerEnteredPocket>.CanChange => false;
    static PlayerEnteredPocket IEvent<PlayerEnteredPocket>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
    }
}

/// <summary>A player goes through an exit. Change <c>Success</c>: a wrong exit kills.</summary>
public sealed partial class PlayerLeavingPocket : CancellableEvent, IEvent<PlayerLeavingPocket>
{
    public Player Player { get; internal init; } = null!;
    public bool Success { get; set; }
    internal PlayerLeavingPocket() { }
    static uint IEvent<PlayerLeavingPocket>.Number => 0x143f9ee5;
    static bool IEvent<PlayerLeavingPocket>.CanChange => true;
    static PlayerLeavingPocket IEvent<PlayerLeavingPocket>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Success = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Success);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerLeftPocket : Event, IEvent<PlayerLeftPocket>
{
    public Player Player { get; internal init; } = null!;
    public bool Success { get; internal init; }
    internal PlayerLeftPocket() { }
    static uint IEvent<PlayerLeftPocket>.Number => 0xf315a254;
    static bool IEvent<PlayerLeftPocket>.CanChange => false;
    static PlayerLeftPocket IEvent<PlayerLeftPocket>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Success = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Success);
    }
}

/// <summary>Comes again every frame while the player stays, if it is cancelled.</summary>
public sealed partial class PlayerEnteringHazard : CancellableEvent, IEvent<PlayerEnteringHazard>
{
    public Player Player { get; internal init; } = null!;
    public Hazard Hazard { get; internal init; } = null!;
    internal PlayerEnteringHazard() { }
    static uint IEvent<PlayerEnteringHazard>.Number => 0x18f8584e;
    static bool IEvent<PlayerEnteringHazard>.CanChange => true;
    static PlayerEnteringHazard IEvent<PlayerEnteringHazard>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Hazard = new Hazard(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Hazard.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerEnteredHazard : Event, IEvent<PlayerEnteredHazard>
{
    public Player Player { get; internal init; } = null!;
    public Hazard Hazard { get; internal init; } = null!;
    internal PlayerEnteredHazard() { }
    static uint IEvent<PlayerEnteredHazard>.Number => 0xc478c9ed;
    static bool IEvent<PlayerEnteredHazard>.CanChange => false;
    static PlayerEnteredHazard IEvent<PlayerEnteredHazard>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Hazard = new Hazard(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Hazard.Id);
    }
}

public sealed partial class PlayerLeftHazard : Event, IEvent<PlayerLeftHazard>
{
    public Player Player { get; internal init; } = null!;
    public Hazard Hazard { get; internal init; } = null!;
    internal PlayerLeftHazard() { }
    static uint IEvent<PlayerLeftHazard>.Number => 0xaeb0ed1b;
    static bool IEvent<PlayerLeftHazard>.CanChange => false;
    static PlayerLeftHazard IEvent<PlayerLeftHazard>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Hazard = new Hazard(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Hazard.Id);
    }
}

/// <summary>Somebody speaks. Comes with every packet, 100 times per second.</summary>
public sealed partial class PlayerSendingVoice : CancellableEvent, IEvent<PlayerSendingVoice>
{
    public Player Player { get; internal init; } = null!;
    internal PlayerSendingVoice() { }
    static uint IEvent<PlayerSendingVoice>.Number => 0xda275bda;
    static bool IEvent<PlayerSendingVoice>.CanChange => true;
    static PlayerSendingVoice IEvent<PlayerSendingVoice>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Allowed);
    }
}

/// <summary><c>Player</c> is about to hear <c>Sender</c>. Comes once per packet and listener.</summary>
public sealed partial class PlayerReceivingVoice : CancellableEvent, IEvent<PlayerReceivingVoice>
{
    public Player Player { get; internal init; } = null!;
    public Player Sender { get; internal init; } = null!;
    internal PlayerReceivingVoice() { }
    static uint IEvent<PlayerReceivingVoice>.Number => 0x087143ce;
    static bool IEvent<PlayerReceivingVoice>.CanChange => true;
    static PlayerReceivingVoice IEvent<PlayerReceivingVoice>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Sender = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Sender.Id);
        w.Bool(Allowed);
    }
}

/// <summary>Comes again every frame while the player speaks, if it is cancelled.</summary>
public sealed partial class PlayerUsingIntercom : CancellableEvent, IEvent<PlayerUsingIntercom>
{
    public Player Player { get; internal init; } = null!;
    public IntercomState State { get; internal init; }
    internal PlayerUsingIntercom() { }
    static uint IEvent<PlayerUsingIntercom>.Number => 0x617a50e2;
    static bool IEvent<PlayerUsingIntercom>.CanChange => true;
    static PlayerUsingIntercom IEvent<PlayerUsingIntercom>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        State = (IntercomState)r.UInt(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)State);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerUsedIntercom : Event, IEvent<PlayerUsedIntercom>
{
    public Player? Player { get; internal init; }
    public IntercomState State { get; internal init; }
    internal PlayerUsedIntercom() { }
    static uint IEvent<PlayerUsedIntercom>.Number => 0x105ed9d4;
    static bool IEvent<PlayerUsedIntercom>.CanChange => false;
    static PlayerUsedIntercom IEvent<PlayerUsedIntercom>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        State = (IntercomState)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.UInt((uint)State);
    }
}

/// <summary><c>kind</c> is what the player takes in the hands.</summary>
public sealed partial class PlayerChangingItem : CancellableEvent, IEvent<PlayerChangingItem>
{
    public Player Player { get; internal init; } = null!;
    public Item? Old { get; internal init; }
    public Item? Item { get; internal init; }
    internal PlayerChangingItem() { }
    static uint IEvent<PlayerChangingItem>.Number => 0x397deb42;
    static bool IEvent<PlayerChangingItem>.CanChange => true;
    static PlayerChangingItem IEvent<PlayerChangingItem>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Old = (r.Bool() ? new Item(r.UInt()) : (Item?)null),
        Item = (r.Bool() ? new Item(r.UInt()) : (Item?)null),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Old is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        { if (Item is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerChangedItem : Event, IEvent<PlayerChangedItem>
{
    public Player Player { get; internal init; } = null!;
    public Item? Old { get; internal init; }
    public Item? Item { get; internal init; }
    internal PlayerChangedItem() { }
    static uint IEvent<PlayerChangedItem>.Number => 0x578ca3d9;
    static bool IEvent<PlayerChangedItem>.CanChange => false;
    static PlayerChangedItem IEvent<PlayerChangedItem>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Old = (r.Bool() ? new Item(r.UInt()) : (Item?)null),
        Item = (r.Bool() ? new Item(r.UInt()) : (Item?)null),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Old is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        { if (Item is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
    }
}

/// <summary>Change <c>Throw</c>, whether the item flies away instead of falling.</summary>
public sealed partial class PlayerDroppingItem : CancellableEvent, IEvent<PlayerDroppingItem>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    public bool Throw { get; set; }
    internal PlayerDroppingItem() { }
    static uint IEvent<PlayerDroppingItem>.Number => 0x90349e21;
    static bool IEvent<PlayerDroppingItem>.CanChange => true;
    static PlayerDroppingItem IEvent<PlayerDroppingItem>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
        Throw = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.UInt((uint)((int)Kind + 1));
        w.Bool(Throw);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerDroppedItem : Event, IEvent<PlayerDroppedItem>
{
    public Player Player { get; internal init; } = null!;
    public Pickup Pickup { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    public bool Throw { get; internal init; }
    internal PlayerDroppedItem() { }
    static uint IEvent<PlayerDroppedItem>.Number => 0xf077f7c4;
    static bool IEvent<PlayerDroppedItem>.CanChange => false;
    static PlayerDroppedItem IEvent<PlayerDroppedItem>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Pickup = new Pickup(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
        Throw = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Pickup.Id);
        w.UInt((uint)((int)Kind + 1));
        w.Bool(Throw);
    }
}

/// <summary>Change <c>Amount</c>.</summary>
public sealed partial class PlayerDroppingAmmo : CancellableEvent, IEvent<PlayerDroppingAmmo>
{
    public Player Player { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    public int Amount { get; set; }
    internal PlayerDroppingAmmo() { }
    static uint IEvent<PlayerDroppingAmmo>.Number => 0x9fac43fe;
    static bool IEvent<PlayerDroppingAmmo>.CanChange => true;
    static PlayerDroppingAmmo IEvent<PlayerDroppingAmmo>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
        Amount = (int)r.UInt(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)((int)Kind + 1));
        w.UInt((uint)Math.Clamp(Amount, 0, 0xffff));
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerDroppedAmmo : Event, IEvent<PlayerDroppedAmmo>
{
    public Player Player { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    public int Amount { get; internal init; }
    public Pickup Pickup { get; internal init; } = null!;
    internal PlayerDroppedAmmo() { }
    static uint IEvent<PlayerDroppedAmmo>.Number => 0x98e46f2b;
    static bool IEvent<PlayerDroppedAmmo>.CanChange => false;
    static PlayerDroppedAmmo IEvent<PlayerDroppedAmmo>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
        Amount = (int)r.UInt(),
        Pickup = new Pickup(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)((int)Kind + 1));
        w.UInt((uint)Math.Clamp(Amount, 0, 0xffff));
        w.UInt(Pickup.Id);
    }
}

/// <summary>A player starts to take something: items, ammo, armour or candies.</summary>
public sealed partial class PlayerSearchingPickup : CancellableEvent, IEvent<PlayerSearchingPickup>
{
    public Player Player { get; internal init; } = null!;
    public Pickup Pickup { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    internal PlayerSearchingPickup() { }
    static uint IEvent<PlayerSearchingPickup>.Number => 0x0d1d6f5f;
    static bool IEvent<PlayerSearchingPickup>.CanChange => true;
    static PlayerSearchingPickup IEvent<PlayerSearchingPickup>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Pickup = new Pickup(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Pickup.Id);
        w.UInt((uint)((int)Kind + 1));
        w.Bool(Allowed);
    }
}

/// <summary>The time is over and the pickup becomes the player's, whatever it is.</summary>
public sealed partial class PlayerPickingUp : CancellableEvent, IEvent<PlayerPickingUp>
{
    public Player Player { get; internal init; } = null!;
    public Pickup Pickup { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    internal PlayerPickingUp() { }
    static uint IEvent<PlayerPickingUp>.Number => 0xb7f7005d;
    static bool IEvent<PlayerPickingUp>.CanChange => true;
    static PlayerPickingUp IEvent<PlayerPickingUp>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Pickup = new Pickup(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Pickup.Id);
        w.UInt((uint)((int)Kind + 1));
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerPickedUp : Event, IEvent<PlayerPickedUp>
{
    public Player Player { get; internal init; } = null!;
    public Item? Item { get; internal init; }
    public ItemType Kind { get; internal init; }
    internal PlayerPickedUp() { }
    static uint IEvent<PlayerPickedUp>.Number => 0xbf11b607;
    static bool IEvent<PlayerPickedUp>.CanChange => false;
    static PlayerPickedUp IEvent<PlayerPickedUp>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = (r.Bool() ? new Item(r.UInt()) : (Item?)null),
        Kind = (ItemType)((int)r.UInt() - 1),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Item is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.UInt((uint)((int)Kind + 1));
    }
}

public sealed partial class PlayerUsingItem : CancellableEvent, IEvent<PlayerUsingItem>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    internal PlayerUsingItem() { }
    static uint IEvent<PlayerUsingItem>.Number => 0x3cb2381e;
    static bool IEvent<PlayerUsingItem>.CanChange => true;
    static PlayerUsingItem IEvent<PlayerUsingItem>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.UInt((uint)((int)Kind + 1));
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerUsedItem : Event, IEvent<PlayerUsedItem>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    internal PlayerUsedItem() { }
    static uint IEvent<PlayerUsedItem>.Number => 0x8f0f89f9;
    static bool IEvent<PlayerUsedItem>.CanChange => false;
    static PlayerUsedItem IEvent<PlayerUsedItem>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.UInt((uint)((int)Kind + 1));
    }
}

public sealed partial class PlayerCancellingItem : CancellableEvent, IEvent<PlayerCancellingItem>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    internal PlayerCancellingItem() { }
    static uint IEvent<PlayerCancellingItem>.Number => 0x1cfdcae4;
    static bool IEvent<PlayerCancellingItem>.CanChange => true;
    static PlayerCancellingItem IEvent<PlayerCancellingItem>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.UInt((uint)((int)Kind + 1));
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerCancelledItem : Event, IEvent<PlayerCancelledItem>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    internal PlayerCancelledItem() { }
    static uint IEvent<PlayerCancelledItem>.Number => 0x8f744547;
    static bool IEvent<PlayerCancelledItem>.CanChange => false;
    static PlayerCancelledItem IEvent<PlayerCancelledItem>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.UInt((uint)((int)Kind + 1));
    }
}

/// <summary>Change <c>FullForce</c>.</summary>
public sealed partial class PlayerThrowingProjectile : CancellableEvent, IEvent<PlayerThrowingProjectile>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    public bool FullForce { get; set; }
    internal PlayerThrowingProjectile() { }
    static uint IEvent<PlayerThrowingProjectile>.Number => 0xde0035e3;
    static bool IEvent<PlayerThrowingProjectile>.CanChange => true;
    static PlayerThrowingProjectile IEvent<PlayerThrowingProjectile>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
        FullForce = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.UInt((uint)((int)Kind + 1));
        w.Bool(FullForce);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerThrewProjectile : Event, IEvent<PlayerThrewProjectile>
{
    public Player Player { get; internal init; } = null!;
    public Pickup Pickup { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    public bool FullForce { get; internal init; }
    internal PlayerThrewProjectile() { }
    static uint IEvent<PlayerThrewProjectile>.Number => 0xf3959a49;
    static bool IEvent<PlayerThrewProjectile>.CanChange => false;
    static PlayerThrewProjectile IEvent<PlayerThrewProjectile>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Pickup = new Pickup(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
        FullForce = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Pickup.Id);
        w.UInt((uint)((int)Kind + 1));
        w.Bool(FullForce);
    }
}

/// <summary>Change <c>Tails</c>.</summary>
public sealed partial class PlayerFlippingCoin : CancellableEvent, IEvent<PlayerFlippingCoin>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public bool Tails { get; set; }
    internal PlayerFlippingCoin() { }
    static uint IEvent<PlayerFlippingCoin>.Number => 0xe9df6ec9;
    static bool IEvent<PlayerFlippingCoin>.CanChange => true;
    static PlayerFlippingCoin IEvent<PlayerFlippingCoin>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Tails = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.Bool(Tails);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerFlippedCoin : Event, IEvent<PlayerFlippedCoin>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public bool Tails { get; internal init; }
    internal PlayerFlippedCoin() { }
    static uint IEvent<PlayerFlippedCoin>.Number => 0x580c4c56;
    static bool IEvent<PlayerFlippedCoin>.CanChange => false;
    static PlayerFlippedCoin IEvent<PlayerFlippedCoin>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Tails = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.Bool(Tails);
    }
}

public sealed partial class PlayerInspectingItem : CancellableEvent, IEvent<PlayerInspectingItem>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    internal PlayerInspectingItem() { }
    static uint IEvent<PlayerInspectingItem>.Number => 0x1dc43da1;
    static bool IEvent<PlayerInspectingItem>.CanChange => true;
    static PlayerInspectingItem IEvent<PlayerInspectingItem>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerInspectedItem : Event, IEvent<PlayerInspectedItem>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    internal PlayerInspectedItem() { }
    static uint IEvent<PlayerInspectedItem>.Number => 0x81ec2cc6;
    static bool IEvent<PlayerInspectedItem>.CanChange => false;
    static PlayerInspectedItem IEvent<PlayerInspectedItem>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
    }
}

/// <summary>A flashlight or lantern. Change <c>Enabled</c>.</summary>
public sealed partial class PlayerTogglingLight : CancellableEvent, IEvent<PlayerTogglingLight>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public bool Enabled { get; set; }
    internal PlayerTogglingLight() { }
    static uint IEvent<PlayerTogglingLight>.Number => 0x070f774a;
    static bool IEvent<PlayerTogglingLight>.CanChange => true;
    static PlayerTogglingLight IEvent<PlayerTogglingLight>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Enabled = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.Bool(Enabled);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerToggledLight : Event, IEvent<PlayerToggledLight>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public bool Enabled { get; internal init; }
    internal PlayerToggledLight() { }
    static uint IEvent<PlayerToggledLight>.Number => 0x64b1952f;
    static bool IEvent<PlayerToggledLight>.CanChange => false;
    static PlayerToggledLight IEvent<PlayerToggledLight>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Enabled = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.Bool(Enabled);
    }
}

public sealed partial class PlayerTogglingRadio : CancellableEvent, IEvent<PlayerTogglingRadio>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public bool Enabled { get; internal init; }
    internal PlayerTogglingRadio() { }
    static uint IEvent<PlayerTogglingRadio>.Number => 0x2506aa9b;
    static bool IEvent<PlayerTogglingRadio>.CanChange => true;
    static PlayerTogglingRadio IEvent<PlayerTogglingRadio>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Enabled = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.Bool(Enabled);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerToggledRadio : Event, IEvent<PlayerToggledRadio>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public bool Enabled { get; internal init; }
    internal PlayerToggledRadio() { }
    static uint IEvent<PlayerToggledRadio>.Number => 0x25773452;
    static bool IEvent<PlayerToggledRadio>.CanChange => false;
    static PlayerToggledRadio IEvent<PlayerToggledRadio>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Enabled = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.Bool(Enabled);
    }
}

/// <summary>Change <c>Range</c>: 0 is short and 1 is long.</summary>
public sealed partial class PlayerChangingRadioRange : CancellableEvent, IEvent<PlayerChangingRadioRange>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public int Range { get; set; }
    internal PlayerChangingRadioRange() { }
    static uint IEvent<PlayerChangingRadioRange>.Number => 0x560353bd;
    static bool IEvent<PlayerChangingRadioRange>.CanChange => true;
    static PlayerChangingRadioRange IEvent<PlayerChangingRadioRange>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Range = (int)r.Byte(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.Byte((byte)Math.Clamp(Range, 0, 0xff));
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerChangedRadioRange : Event, IEvent<PlayerChangedRadioRange>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public int Range { get; internal init; }
    internal PlayerChangedRadioRange() { }
    static uint IEvent<PlayerChangedRadioRange>.Number => 0xa6254372;
    static bool IEvent<PlayerChangedRadioRange>.CanChange => false;
    static PlayerChangedRadioRange IEvent<PlayerChangedRadioRange>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Range = (int)r.Byte(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.Byte((byte)Math.Clamp(Range, 0, 0xff));
    }
}

/// <summary>Takes candies from the bowl. Change <c>Candy</c> and <c>LoseHands</c>.</summary>
public sealed partial class PlayerTakingCandy : CancellableEvent, IEvent<PlayerTakingCandy>
{
    public Player Player { get; internal init; } = null!;
    public int Uses { get; internal init; }
    public Candy Candy { get; set; }
    public bool LoseHands { get; set; }
    internal PlayerTakingCandy() { }
    static uint IEvent<PlayerTakingCandy>.Number => 0x4f4da773;
    static bool IEvent<PlayerTakingCandy>.CanChange => true;
    static PlayerTakingCandy IEvent<PlayerTakingCandy>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Uses = (int)r.UInt(),
        Candy = (Candy)r.UInt(),
        LoseHands = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Uses);
        w.UInt((uint)Candy);
        w.Bool(LoseHands);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerTookCandy : Event, IEvent<PlayerTookCandy>
{
    public Player Player { get; internal init; } = null!;
    public int Uses { get; internal init; }
    public Candy Candy { get; internal init; }
    public bool LoseHands { get; internal init; }
    internal PlayerTookCandy() { }
    static uint IEvent<PlayerTookCandy>.Number => 0x06405866;
    static bool IEvent<PlayerTookCandy>.CanChange => false;
    static PlayerTookCandy IEvent<PlayerTookCandy>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Uses = (int)r.UInt(),
        Candy = (Candy)r.UInt(),
        LoseHands = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Uses);
        w.UInt((uint)Candy);
        w.Bool(LoseHands);
    }
}

public sealed partial class PlayerShooting : CancellableEvent, IEvent<PlayerShooting>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    internal PlayerShooting() { }
    static uint IEvent<PlayerShooting>.Number => 0xbb9fbee0;
    static bool IEvent<PlayerShooting>.CanChange => true;
    static PlayerShooting IEvent<PlayerShooting>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.UInt((uint)((int)Kind + 1));
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerShot : Event, IEvent<PlayerShot>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    internal PlayerShot() { }
    static uint IEvent<PlayerShot>.Number => 0x86c3601b;
    static bool IEvent<PlayerShot>.CanChange => false;
    static PlayerShot IEvent<PlayerShot>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.UInt((uint)((int)Kind + 1));
    }
}

public sealed partial class PlayerDryFiring : CancellableEvent, IEvent<PlayerDryFiring>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    internal PlayerDryFiring() { }
    static uint IEvent<PlayerDryFiring>.Number => 0x4bae5230;
    static bool IEvent<PlayerDryFiring>.CanChange => true;
    static PlayerDryFiring IEvent<PlayerDryFiring>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerDryFired : Event, IEvent<PlayerDryFired>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    internal PlayerDryFired() { }
    static uint IEvent<PlayerDryFired>.Number => 0x027731b3;
    static bool IEvent<PlayerDryFired>.CanChange => false;
    static PlayerDryFired IEvent<PlayerDryFired>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
    }
}

public sealed partial class PlayerReloading : CancellableEvent, IEvent<PlayerReloading>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    internal PlayerReloading() { }
    static uint IEvent<PlayerReloading>.Number => 0x1b1db3b1;
    static bool IEvent<PlayerReloading>.CanChange => true;
    static PlayerReloading IEvent<PlayerReloading>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerReloaded : Event, IEvent<PlayerReloaded>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    internal PlayerReloaded() { }
    static uint IEvent<PlayerReloaded>.Number => 0x20cb89a8;
    static bool IEvent<PlayerReloaded>.CanChange => false;
    static PlayerReloaded IEvent<PlayerReloaded>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
    }
}

public sealed partial class PlayerUnloading : CancellableEvent, IEvent<PlayerUnloading>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    internal PlayerUnloading() { }
    static uint IEvent<PlayerUnloading>.Number => 0x40f575b7;
    static bool IEvent<PlayerUnloading>.CanChange => true;
    static PlayerUnloading IEvent<PlayerUnloading>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerUnloaded : Event, IEvent<PlayerUnloaded>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    internal PlayerUnloaded() { }
    static uint IEvent<PlayerUnloaded>.Number => 0x8990e6da;
    static bool IEvent<PlayerUnloaded>.CanChange => false;
    static PlayerUnloaded IEvent<PlayerUnloaded>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
    }
}

public sealed partial class PlayerAimed : Event, IEvent<PlayerAimed>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public bool Aiming { get; internal init; }
    internal PlayerAimed() { }
    static uint IEvent<PlayerAimed>.Number => 0x41b52fef;
    static bool IEvent<PlayerAimed>.CanChange => false;
    static PlayerAimed IEvent<PlayerAimed>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Aiming = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.Bool(Aiming);
    }
}

/// <summary>Change <c>Code</c>.</summary>
public sealed partial class PlayerChangingAttachments : CancellableEvent, IEvent<PlayerChangingAttachments>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public int Old { get; internal init; }
    public int Code { get; set; }
    internal PlayerChangingAttachments() { }
    static uint IEvent<PlayerChangingAttachments>.Number => 0x23905a87;
    static bool IEvent<PlayerChangingAttachments>.CanChange => true;
    static PlayerChangingAttachments IEvent<PlayerChangingAttachments>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Old = (int)r.UInt(),
        Code = (int)r.UInt(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.UInt((uint)Old);
        w.UInt((uint)Code);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerChangedAttachments : Event, IEvent<PlayerChangedAttachments>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public int Old { get; internal init; }
    public int Code { get; internal init; }
    internal PlayerChangedAttachments() { }
    static uint IEvent<PlayerChangedAttachments>.Number => 0x95da9f1e;
    static bool IEvent<PlayerChangedAttachments>.CanChange => false;
    static PlayerChangedAttachments IEvent<PlayerChangedAttachments>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Old = (int)r.UInt(),
        Code = (int)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.UInt((uint)Old);
        w.UInt((uint)Code);
    }
}

/// <summary>The light of a firearm. Change <c>Enabled</c>.</summary>
public sealed partial class PlayerTogglingWeaponLight : CancellableEvent, IEvent<PlayerTogglingWeaponLight>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public bool Enabled { get; set; }
    internal PlayerTogglingWeaponLight() { }
    static uint IEvent<PlayerTogglingWeaponLight>.Number => 0x60e46a4e;
    static bool IEvent<PlayerTogglingWeaponLight>.CanChange => true;
    static PlayerTogglingWeaponLight IEvent<PlayerTogglingWeaponLight>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Enabled = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.Bool(Enabled);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerToggledWeaponLight : Event, IEvent<PlayerToggledWeaponLight>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public bool Enabled { get; internal init; }
    internal PlayerToggledWeaponLight() { }
    static uint IEvent<PlayerToggledWeaponLight>.Number => 0x58262beb;
    static bool IEvent<PlayerToggledWeaponLight>.CanChange => false;
    static PlayerToggledWeaponLight IEvent<PlayerToggledWeaponLight>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Enabled = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.Bool(Enabled);
    }
}

/// <summary>Change <c>Size</c>.</summary>
public sealed partial class HitmarkerSending : CancellableEvent, IEvent<HitmarkerSending>
{
    public Player Player { get; internal init; } = null!;
    public float Size { get; set; }
    internal HitmarkerSending() { }
    static uint IEvent<HitmarkerSending>.Number => 0x1115b5e6;
    static bool IEvent<HitmarkerSending>.CanChange => true;
    static HitmarkerSending IEvent<HitmarkerSending>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Size = r.Float(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Float(Size);
        w.Bool(Allowed);
    }
}

public sealed partial class HitmarkerSent : Event, IEvent<HitmarkerSent>
{
    public Player Player { get; internal init; } = null!;
    public float Size { get; internal init; }
    internal HitmarkerSent() { }
    static uint IEvent<HitmarkerSent>.Number => 0x51f31168;
    static bool IEvent<HitmarkerSent>.CanChange => false;
    static HitmarkerSent IEvent<HitmarkerSent>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Size = r.Float(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Float(Size);
    }
}

/// <summary>Change <c>Amount</c>.</summary>
public sealed partial class WindowDamaging : CancellableEvent, IEvent<WindowDamaging>
{
    public Player? Player { get; internal init; }
    public Window Window { get; internal init; } = null!;
    public float Amount { get; set; }
    internal WindowDamaging() { }
    static uint IEvent<WindowDamaging>.Number => 0x47b0bb19;
    static bool IEvent<WindowDamaging>.CanChange => true;
    static WindowDamaging IEvent<WindowDamaging>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Window = new Window(r.UInt()),
        Amount = r.Float(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.UInt(Window.Id);
        w.Float(Amount);
        w.Bool(Allowed);
    }
}

public sealed partial class WindowDamaged : Event, IEvent<WindowDamaged>
{
    public Player? Player { get; internal init; }
    public Window Window { get; internal init; } = null!;
    public float Amount { get; internal init; }
    internal WindowDamaged() { }
    static uint IEvent<WindowDamaged>.Number => 0x41ea8672;
    static bool IEvent<WindowDamaged>.CanChange => false;
    static WindowDamaged IEvent<WindowDamaged>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Window = new Window(r.UInt()),
        Amount = r.Float(),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.UInt(Window.Id);
        w.Float(Amount);
    }
}

/// <summary>Change <c>Amount</c>.</summary>
public sealed partial class ShootingTargetDamaging : CancellableEvent, IEvent<ShootingTargetDamaging>
{
    public Player Player { get; internal init; } = null!;
    public Toy Toy { get; internal init; } = null!;
    public float Amount { get; set; }
    internal ShootingTargetDamaging() { }
    static uint IEvent<ShootingTargetDamaging>.Number => 0x14ce3786;
    static bool IEvent<ShootingTargetDamaging>.CanChange => true;
    static ShootingTargetDamaging IEvent<ShootingTargetDamaging>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Toy = new Toy(r.UInt()),
        Amount = r.Float(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Toy.Id);
        w.Float(Amount);
        w.Bool(Allowed);
    }
}

public sealed partial class ShootingTargetDamaged : Event, IEvent<ShootingTargetDamaged>
{
    public Player Player { get; internal init; } = null!;
    public Toy Toy { get; internal init; } = null!;
    public float Amount { get; internal init; }
    internal ShootingTargetDamaged() { }
    static uint IEvent<ShootingTargetDamaged>.Number => 0x1eef9bb9;
    static bool IEvent<ShootingTargetDamaged>.CanChange => false;
    static ShootingTargetDamaged IEvent<ShootingTargetDamaged>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Toy = new Toy(r.UInt()),
        Amount = r.Float(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Toy.Id);
        w.Float(Amount);
    }
}

/// <summary>Change <c>CanOpen</c>, whether the player's cards and role are enough. Cancelling does nothing at all, not even the sound of a refusal.</summary>
public sealed partial class PlayerInteractingDoor : CancellableEvent, IEvent<PlayerInteractingDoor>
{
    public Player Player { get; internal init; } = null!;
    public Door Door { get; internal init; } = null!;
    public bool CanOpen { get; set; }
    internal PlayerInteractingDoor() { }
    static uint IEvent<PlayerInteractingDoor>.Number => 0xdaaaf6b1;
    static bool IEvent<PlayerInteractingDoor>.CanChange => true;
    static PlayerInteractingDoor IEvent<PlayerInteractingDoor>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Door = new Door(r.UInt()),
        CanOpen = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Door.Id);
        w.Bool(CanOpen);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerInteractedDoor : Event, IEvent<PlayerInteractedDoor>
{
    public Player Player { get; internal init; } = null!;
    public Door Door { get; internal init; } = null!;
    public bool CanOpen { get; internal init; }
    internal PlayerInteractedDoor() { }
    static uint IEvent<PlayerInteractedDoor>.Number => 0xca9c1ffa;
    static bool IEvent<PlayerInteractedDoor>.CanChange => false;
    static PlayerInteractedDoor IEvent<PlayerInteractedDoor>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Door = new Door(r.UInt()),
        CanOpen = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Door.Id);
        w.Bool(CanOpen);
    }
}

public sealed partial class PlayerInteractingElevator : CancellableEvent, IEvent<PlayerInteractingElevator>
{
    public Player Player { get; internal init; } = null!;
    public Elevator Elevator { get; internal init; } = null!;
    internal PlayerInteractingElevator() { }
    static uint IEvent<PlayerInteractingElevator>.Number => 0xf0cefa8c;
    static bool IEvent<PlayerInteractingElevator>.CanChange => true;
    static PlayerInteractingElevator IEvent<PlayerInteractingElevator>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Elevator = new Elevator(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Elevator.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerInteractedElevator : Event, IEvent<PlayerInteractedElevator>
{
    public Player Player { get; internal init; } = null!;
    public Elevator Elevator { get; internal init; } = null!;
    internal PlayerInteractedElevator() { }
    static uint IEvent<PlayerInteractedElevator>.Number => 0xaff89d33;
    static bool IEvent<PlayerInteractedElevator>.CanChange => false;
    static PlayerInteractedElevator IEvent<PlayerInteractedElevator>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Elevator = new Elevator(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Elevator.Id);
    }
}

/// <summary>Change <c>CanOpen</c>.</summary>
public sealed partial class PlayerInteractingLocker : CancellableEvent, IEvent<PlayerInteractingLocker>
{
    public Player Player { get; internal init; } = null!;
    public Locker Locker { get; internal init; } = null!;
    public int Chamber { get; internal init; }
    public bool CanOpen { get; set; }
    internal PlayerInteractingLocker() { }
    static uint IEvent<PlayerInteractingLocker>.Number => 0x2c8f51b3;
    static bool IEvent<PlayerInteractingLocker>.CanChange => true;
    static PlayerInteractingLocker IEvent<PlayerInteractingLocker>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Locker = new Locker(r.UInt()),
        Chamber = (int)r.UInt(),
        CanOpen = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Locker.Id);
        w.UInt((uint)Chamber);
        w.Bool(CanOpen);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerInteractedLocker : Event, IEvent<PlayerInteractedLocker>
{
    public Player Player { get; internal init; } = null!;
    public Locker Locker { get; internal init; } = null!;
    public int Chamber { get; internal init; }
    public bool CanOpen { get; internal init; }
    internal PlayerInteractedLocker() { }
    static uint IEvent<PlayerInteractedLocker>.Number => 0x176fdc78;
    static bool IEvent<PlayerInteractedLocker>.CanChange => false;
    static PlayerInteractedLocker IEvent<PlayerInteractedLocker>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Locker = new Locker(r.UInt()),
        Chamber = (int)r.UInt(),
        CanOpen = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Locker.Id);
        w.UInt((uint)Chamber);
        w.Bool(CanOpen);
    }
}

/// <summary>A player touches a generator, before the events below.</summary>
public sealed partial class PlayerInteractingGenerator : CancellableEvent, IEvent<PlayerInteractingGenerator>
{
    public Player Player { get; internal init; } = null!;
    public Generator Generator { get; internal init; } = null!;
    public bool Lever { get; internal init; }
    internal PlayerInteractingGenerator() { }
    static uint IEvent<PlayerInteractingGenerator>.Number => 0x6ddb7ee5;
    static bool IEvent<PlayerInteractingGenerator>.CanChange => true;
    static PlayerInteractingGenerator IEvent<PlayerInteractingGenerator>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Generator = new Generator(r.UInt()),
        Lever = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Generator.Id);
        w.Bool(Lever);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerInteractedGenerator : Event, IEvent<PlayerInteractedGenerator>
{
    public Player Player { get; internal init; } = null!;
    public Generator Generator { get; internal init; } = null!;
    public bool Lever { get; internal init; }
    internal PlayerInteractedGenerator() { }
    static uint IEvent<PlayerInteractedGenerator>.Number => 0x311dc822;
    static bool IEvent<PlayerInteractedGenerator>.CanChange => false;
    static PlayerInteractedGenerator IEvent<PlayerInteractedGenerator>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Generator = new Generator(r.UInt()),
        Lever = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Generator.Id);
        w.Bool(Lever);
    }
}

/// <summary>Change <c>CanOpen</c>.</summary>
public sealed partial class PlayerUnlockingGenerator : CancellableEvent, IEvent<PlayerUnlockingGenerator>
{
    public Player Player { get; internal init; } = null!;
    public Generator Generator { get; internal init; } = null!;
    public bool CanOpen { get; set; }
    internal PlayerUnlockingGenerator() { }
    static uint IEvent<PlayerUnlockingGenerator>.Number => 0x27ac0d76;
    static bool IEvent<PlayerUnlockingGenerator>.CanChange => true;
    static PlayerUnlockingGenerator IEvent<PlayerUnlockingGenerator>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Generator = new Generator(r.UInt()),
        CanOpen = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Generator.Id);
        w.Bool(CanOpen);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerUnlockedGenerator : Event, IEvent<PlayerUnlockedGenerator>
{
    public Player Player { get; internal init; } = null!;
    public Generator Generator { get; internal init; } = null!;
    internal PlayerUnlockedGenerator() { }
    static uint IEvent<PlayerUnlockedGenerator>.Number => 0x9960599c;
    static bool IEvent<PlayerUnlockedGenerator>.CanChange => false;
    static PlayerUnlockedGenerator IEvent<PlayerUnlockedGenerator>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Generator = new Generator(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Generator.Id);
    }
}

public sealed partial class PlayerOpeningGenerator : CancellableEvent, IEvent<PlayerOpeningGenerator>
{
    public Player Player { get; internal init; } = null!;
    public Generator Generator { get; internal init; } = null!;
    internal PlayerOpeningGenerator() { }
    static uint IEvent<PlayerOpeningGenerator>.Number => 0x78714e51;
    static bool IEvent<PlayerOpeningGenerator>.CanChange => true;
    static PlayerOpeningGenerator IEvent<PlayerOpeningGenerator>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Generator = new Generator(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Generator.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerOpenedGenerator : Event, IEvent<PlayerOpenedGenerator>
{
    public Player Player { get; internal init; } = null!;
    public Generator Generator { get; internal init; } = null!;
    internal PlayerOpenedGenerator() { }
    static uint IEvent<PlayerOpenedGenerator>.Number => 0x3e9c7bd0;
    static bool IEvent<PlayerOpenedGenerator>.CanChange => false;
    static PlayerOpenedGenerator IEvent<PlayerOpenedGenerator>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Generator = new Generator(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Generator.Id);
    }
}

public sealed partial class PlayerClosingGenerator : CancellableEvent, IEvent<PlayerClosingGenerator>
{
    public Player Player { get; internal init; } = null!;
    public Generator Generator { get; internal init; } = null!;
    internal PlayerClosingGenerator() { }
    static uint IEvent<PlayerClosingGenerator>.Number => 0x0bcbd0ec;
    static bool IEvent<PlayerClosingGenerator>.CanChange => true;
    static PlayerClosingGenerator IEvent<PlayerClosingGenerator>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Generator = new Generator(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Generator.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerClosedGenerator : Event, IEvent<PlayerClosedGenerator>
{
    public Player Player { get; internal init; } = null!;
    public Generator Generator { get; internal init; } = null!;
    internal PlayerClosedGenerator() { }
    static uint IEvent<PlayerClosedGenerator>.Number => 0x5a613f43;
    static bool IEvent<PlayerClosedGenerator>.CanChange => false;
    static PlayerClosedGenerator IEvent<PlayerClosedGenerator>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Generator = new Generator(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Generator.Id);
    }
}

public sealed partial class PlayerActivatingGenerator : CancellableEvent, IEvent<PlayerActivatingGenerator>
{
    public Player Player { get; internal init; } = null!;
    public Generator Generator { get; internal init; } = null!;
    internal PlayerActivatingGenerator() { }
    static uint IEvent<PlayerActivatingGenerator>.Number => 0x96663f3b;
    static bool IEvent<PlayerActivatingGenerator>.CanChange => true;
    static PlayerActivatingGenerator IEvent<PlayerActivatingGenerator>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Generator = new Generator(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Generator.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerActivatedGenerator : Event, IEvent<PlayerActivatedGenerator>
{
    public Player Player { get; internal init; } = null!;
    public Generator Generator { get; internal init; } = null!;
    internal PlayerActivatedGenerator() { }
    static uint IEvent<PlayerActivatedGenerator>.Number => 0xcc261dda;
    static bool IEvent<PlayerActivatedGenerator>.CanChange => false;
    static PlayerActivatedGenerator IEvent<PlayerActivatedGenerator>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Generator = new Generator(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Generator.Id);
    }
}

public sealed partial class PlayerDeactivatingGenerator : CancellableEvent, IEvent<PlayerDeactivatingGenerator>
{
    public Player Player { get; internal init; } = null!;
    public Generator Generator { get; internal init; } = null!;
    internal PlayerDeactivatingGenerator() { }
    static uint IEvent<PlayerDeactivatingGenerator>.Number => 0x0e555d1a;
    static bool IEvent<PlayerDeactivatingGenerator>.CanChange => true;
    static PlayerDeactivatingGenerator IEvent<PlayerDeactivatingGenerator>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Generator = new Generator(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Generator.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerDeactivatedGenerator : Event, IEvent<PlayerDeactivatedGenerator>
{
    public Player Player { get; internal init; } = null!;
    public Generator Generator { get; internal init; } = null!;
    internal PlayerDeactivatedGenerator() { }
    static uint IEvent<PlayerDeactivatedGenerator>.Number => 0x56bf768d;
    static bool IEvent<PlayerDeactivatedGenerator>.CanChange => false;
    static PlayerDeactivatedGenerator IEvent<PlayerDeactivatedGenerator>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Generator = new Generator(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Generator.Id);
    }
}

/// <summary>The countdown of a generator is over. Cancelling switches it off again.</summary>
public sealed partial class GeneratorEngaging : CancellableEvent, IEvent<GeneratorEngaging>
{
    public Generator Generator { get; internal init; } = null!;
    internal GeneratorEngaging() { }
    static uint IEvent<GeneratorEngaging>.Number => 0x29c98c4e;
    static bool IEvent<GeneratorEngaging>.CanChange => true;
    static GeneratorEngaging IEvent<GeneratorEngaging>.Read(ref Reader r) => new()
    {
        Generator = new Generator(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Generator.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class GeneratorEngaged : Event, IEvent<GeneratorEngaged>
{
    public Generator Generator { get; internal init; } = null!;
    internal GeneratorEngaged() { }
    static uint IEvent<GeneratorEngaged>.Number => 0x48ba2389;
    static bool IEvent<GeneratorEngaged>.CanChange => false;
    static GeneratorEngaged IEvent<GeneratorEngaged>.Read(ref Reader r) => new()
    {
        Generator = new Generator(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Generator.Id);
    }
}

/// <summary>A player uses an interactable toy.</summary>
public sealed partial class PlayerInteractingToy : CancellableEvent, IEvent<PlayerInteractingToy>
{
    public Player Player { get; internal init; } = null!;
    public Toy Toy { get; internal init; } = null!;
    internal PlayerInteractingToy() { }
    static uint IEvent<PlayerInteractingToy>.Number => 0xf7dec28a;
    static bool IEvent<PlayerInteractingToy>.CanChange => true;
    static PlayerInteractingToy IEvent<PlayerInteractingToy>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Toy = new Toy(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Toy.Id);
        w.Bool(Allowed);
    }
}

/// <summary>The player used it, for as long as it asks for.</summary>
public sealed partial class PlayerInteractedToy : Event, IEvent<PlayerInteractedToy>
{
    public Player Player { get; internal init; } = null!;
    public Toy Toy { get; internal init; } = null!;
    internal PlayerInteractedToy() { }
    static uint IEvent<PlayerInteractedToy>.Number => 0x8cc927c3;
    static bool IEvent<PlayerInteractedToy>.CanChange => false;
    static PlayerInteractedToy IEvent<PlayerInteractedToy>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Toy = new Toy(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Toy.Id);
    }
}

public sealed partial class PlayerAbortedToy : Event, IEvent<PlayerAbortedToy>
{
    public Player Player { get; internal init; } = null!;
    public Toy Toy { get; internal init; } = null!;
    internal PlayerAbortedToy() { }
    static uint IEvent<PlayerAbortedToy>.Number => 0xb5010557;
    static bool IEvent<PlayerAbortedToy>.CanChange => false;
    static PlayerAbortedToy IEvent<PlayerAbortedToy>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Toy = new Toy(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Toy.Id);
    }
}

/// <summary>A Tesla gate sees a player close enough to shock.</summary>
public sealed partial class TeslaTriggering : CancellableEvent, IEvent<TeslaTriggering>
{
    public Player Player { get; internal init; } = null!;
    public Tesla Tesla { get; internal init; } = null!;
    internal TeslaTriggering() { }
    static uint IEvent<TeslaTriggering>.Number => 0xa93b3cb0;
    static bool IEvent<TeslaTriggering>.CanChange => true;
    static TeslaTriggering IEvent<TeslaTriggering>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Tesla = new Tesla(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Tesla.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class TeslaTriggered : Event, IEvent<TeslaTriggered>
{
    public Player Player { get; internal init; } = null!;
    public Tesla Tesla { get; internal init; } = null!;
    internal TeslaTriggered() { }
    static uint IEvent<TeslaTriggered>.Number => 0x66de127b;
    static bool IEvent<TeslaTriggered>.CanChange => false;
    static TeslaTriggered IEvent<TeslaTriggered>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Tesla = new Tesla(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Tesla.Id);
    }
}

/// <summary>Change <c>Amount</c>.</summary>
public sealed partial class DoorDamaging : CancellableEvent, IEvent<DoorDamaging>
{
    public Door Door { get; internal init; } = null!;
    public float Amount { get; set; }
    internal DoorDamaging() { }
    static uint IEvent<DoorDamaging>.Number => 0x8a801032;
    static bool IEvent<DoorDamaging>.CanChange => true;
    static DoorDamaging IEvent<DoorDamaging>.Read(ref Reader r) => new()
    {
        Door = new Door(r.UInt()),
        Amount = r.Float(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Door.Id);
        w.Float(Amount);
        w.Bool(Allowed);
    }
}

public sealed partial class DoorDamaged : Event, IEvent<DoorDamaged>
{
    public Door Door { get; internal init; } = null!;
    public float Amount { get; internal init; }
    internal DoorDamaged() { }
    static uint IEvent<DoorDamaged>.Number => 0x6ddd51a1;
    static bool IEvent<DoorDamaged>.CanChange => false;
    static DoorDamaged IEvent<DoorDamaged>.Read(ref Reader r) => new()
    {
        Door = new Door(r.UInt()),
        Amount = r.Float(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Door.Id);
        w.Float(Amount);
    }
}

public sealed partial class DoorRepairing : CancellableEvent, IEvent<DoorRepairing>
{
    public Door Door { get; internal init; } = null!;
    internal DoorRepairing() { }
    static uint IEvent<DoorRepairing>.Number => 0x2d695044;
    static bool IEvent<DoorRepairing>.CanChange => true;
    static DoorRepairing IEvent<DoorRepairing>.Read(ref Reader r) => new()
    {
        Door = new Door(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Door.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class DoorRepaired : Event, IEvent<DoorRepaired>
{
    public Door Door { get; internal init; } = null!;
    internal DoorRepaired() { }
    static uint IEvent<DoorRepaired>.Number => 0x85389b17;
    static bool IEvent<DoorRepaired>.CanChange => false;
    static DoorRepaired IEvent<DoorRepaired>.Read(ref Reader r) => new()
    {
        Door = new Door(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Door.Id);
    }
}

public sealed partial class DoorLockChanged : Event, IEvent<DoorLockChanged>
{
    public Door Door { get; internal init; } = null!;
    public DoorLock Old { get; internal init; }
    public DoorLock Locks { get; internal init; }
    internal DoorLockChanged() { }
    static uint IEvent<DoorLockChanged>.Number => 0xffe0b93b;
    static bool IEvent<DoorLockChanged>.CanChange => false;
    static DoorLockChanged IEvent<DoorLockChanged>.Read(ref Reader r) => new()
    {
        Door = new Door(r.UInt()),
        Old = (DoorLock)r.UInt(),
        Locks = (DoorLock)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Door.Id);
        w.UInt((uint)Old);
        w.UInt((uint)Locks);
    }
}

public sealed partial class ElevatorChanged : Event, IEvent<ElevatorChanged>
{
    public Elevator Elevator { get; internal init; } = null!;
    public ElevatorSequence Old { get; internal init; }
    public ElevatorSequence Sequence { get; internal init; }
    internal ElevatorChanged() { }
    static uint IEvent<ElevatorChanged>.Number => 0x514e4327;
    static bool IEvent<ElevatorChanged>.CanChange => false;
    static ElevatorChanged IEvent<ElevatorChanged>.Read(ref Reader r) => new()
    {
        Elevator = new Elevator(r.UInt()),
        Old = (ElevatorSequence)r.UInt(),
        Sequence = (ElevatorSequence)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Elevator.Id);
        w.UInt((uint)Old);
        w.UInt((uint)Sequence);
    }
}

public sealed partial class RoomLightsChanged : Event, IEvent<RoomLightsChanged>
{
    public Room Room { get; internal init; } = null!;
    public bool On { get; internal init; }
    internal RoomLightsChanged() { }
    static uint IEvent<RoomLightsChanged>.Number => 0xddcc89bc;
    static bool IEvent<RoomLightsChanged>.CanChange => false;
    static RoomLightsChanged IEvent<RoomLightsChanged>.Read(ref Reader r) => new()
    {
        Room = new Room(r.UInt()),
        On = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Room.Id);
        w.Bool(On);
    }
}

public sealed partial class RoomColorChanged : Event, IEvent<RoomColorChanged>
{
    public Room Room { get; internal init; } = null!;
    public Color? Color { get; internal init; }
    internal RoomColorChanged() { }
    static uint IEvent<RoomColorChanged>.Number => 0x3befa21a;
    static bool IEvent<RoomColorChanged>.CanChange => false;
    static RoomColorChanged IEvent<RoomColorChanged>.Read(ref Reader r) => new()
    {
        Room = new Room(r.UInt()),
        Color = (r.Bool() ? r.Color() : (Color?)null),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Room.Id);
        { if (Color is { } v0) { w.Bool(true); w.Color(v0); } else { w.Bool(false); } }
    }
}

public sealed partial class PickupCreated : Event, IEvent<PickupCreated>
{
    public Pickup Pickup { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    internal PickupCreated() { }
    static uint IEvent<PickupCreated>.Number => 0x3736e966;
    static bool IEvent<PickupCreated>.CanChange => false;
    static PickupCreated IEvent<PickupCreated>.Read(ref Reader r) => new()
    {
        Pickup = new Pickup(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Pickup.Id);
        w.UInt((uint)((int)Kind + 1));
    }
}

public sealed partial class PickupDestroyed : Event, IEvent<PickupDestroyed>
{
    public Pickup Pickup { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    internal PickupDestroyed() { }
    static uint IEvent<PickupDestroyed>.Number => 0x79e3ed29;
    static bool IEvent<PickupDestroyed>.CanChange => false;
    static PickupDestroyed IEvent<PickupDestroyed>.Read(ref Reader r) => new()
    {
        Pickup = new Pickup(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Pickup.Id);
        w.UInt((uint)((int)Kind + 1));
    }
}

/// <summary>The map places an item. Change <c>Kind</c>.</summary>
public sealed partial class ItemSpawning : CancellableEvent, IEvent<ItemSpawning>
{
    public ItemType Kind { get; set; }
    public Vector3 Position { get; internal init; }
    internal ItemSpawning() { }
    static uint IEvent<ItemSpawning>.Number => 0xc2cdb196;
    static bool IEvent<ItemSpawning>.CanChange => true;
    static ItemSpawning IEvent<ItemSpawning>.Read(ref Reader r) => new()
    {
        Kind = (ItemType)((int)r.UInt() - 1),
        Position = r.Vector3(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt((uint)((int)Kind + 1));
        w.Vector3(Position);
        w.Bool(Allowed);
    }
}

public sealed partial class ItemSpawned : Event, IEvent<ItemSpawned>
{
    public Pickup Pickup { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    internal ItemSpawned() { }
    static uint IEvent<ItemSpawned>.Number => 0x30ab74f9;
    static bool IEvent<ItemSpawned>.CanChange => false;
    static ItemSpawned IEvent<ItemSpawned>.Read(ref Reader r) => new()
    {
        Pickup = new Pickup(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Pickup.Id);
        w.UInt((uint)((int)Kind + 1));
    }
}

/// <summary>The fuse of a grenade or another projectile is over. Change <c>Position</c>.</summary>
public sealed partial class ProjectileExploding : CancellableEvent, IEvent<ProjectileExploding>
{
    public Pickup Pickup { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    public Player? Player { get; internal init; }
    public Vector3 Position { get; set; }
    internal ProjectileExploding() { }
    static uint IEvent<ProjectileExploding>.Number => 0x9e8fa36a;
    static bool IEvent<ProjectileExploding>.CanChange => true;
    static ProjectileExploding IEvent<ProjectileExploding>.Read(ref Reader r) => new()
    {
        Pickup = new Pickup(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Position = r.Vector3(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Pickup.Id);
        w.UInt((uint)((int)Kind + 1));
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.Vector3(Position);
        w.Bool(Allowed);
    }
}

public sealed partial class ProjectileExploded : Event, IEvent<ProjectileExploded>
{
    public ItemType Kind { get; internal init; }
    public Player? Player { get; internal init; }
    public Vector3 Position { get; internal init; }
    internal ProjectileExploded() { }
    static uint IEvent<ProjectileExploded>.Number => 0x508cba7f;
    static bool IEvent<ProjectileExploded>.CanChange => false;
    static ProjectileExploded IEvent<ProjectileExploded>.Read(ref Reader r) => new()
    {
        Kind = (ItemType)((int)r.UInt() - 1),
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Position = r.Vector3(),
    };
    internal override void Write(Writer w)
    {
        w.UInt((uint)((int)Kind + 1));
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.Vector3(Position);
    }
}

/// <summary>Change <c>Position</c>.</summary>
public sealed partial class ExplosionSpawning : CancellableEvent, IEvent<ExplosionSpawning>
{
    public Player? Player { get; internal init; }
    public Vector3 Position { get; set; }
    public ExplosionKind Kind { get; internal init; }
    internal ExplosionSpawning() { }
    static uint IEvent<ExplosionSpawning>.Number => 0x9c294669;
    static bool IEvent<ExplosionSpawning>.CanChange => true;
    static ExplosionSpawning IEvent<ExplosionSpawning>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Position = r.Vector3(),
        Kind = (ExplosionKind)r.UInt(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.Vector3(Position);
        w.UInt((uint)Kind);
        w.Bool(Allowed);
    }
}

public sealed partial class ExplosionSpawned : Event, IEvent<ExplosionSpawned>
{
    public Player? Player { get; internal init; }
    public Vector3 Position { get; internal init; }
    public ExplosionKind Kind { get; internal init; }
    internal ExplosionSpawned() { }
    static uint IEvent<ExplosionSpawned>.Number => 0xea9140e6;
    static bool IEvent<ExplosionSpawned>.CanChange => false;
    static ExplosionSpawned IEvent<ExplosionSpawned>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Position = r.Vector3(),
        Kind = (ExplosionKind)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.Vector3(Position);
        w.UInt((uint)Kind);
    }
}

/// <summary><c>Player</c> is <c>null</c> if the server starts it.</summary>
public sealed partial class WarheadStarting : CancellableEvent, IEvent<WarheadStarting>
{
    public Player? Player { get; internal init; }
    public bool Automatic { get; internal init; }
    internal WarheadStarting() { }
    static uint IEvent<WarheadStarting>.Number => 0xa04576c5;
    static bool IEvent<WarheadStarting>.CanChange => true;
    static WarheadStarting IEvent<WarheadStarting>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Automatic = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.Bool(Automatic);
        w.Bool(Allowed);
    }
}

public sealed partial class WarheadStarted : Event, IEvent<WarheadStarted>
{
    public Player? Player { get; internal init; }
    public bool Automatic { get; internal init; }
    internal WarheadStarted() { }
    static uint IEvent<WarheadStarted>.Number => 0xf92c6002;
    static bool IEvent<WarheadStarted>.CanChange => false;
    static WarheadStarted IEvent<WarheadStarted>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Automatic = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.Bool(Automatic);
    }
}

public sealed partial class WarheadStopping : CancellableEvent, IEvent<WarheadStopping>
{
    public Player? Player { get; internal init; }
    internal WarheadStopping() { }
    static uint IEvent<WarheadStopping>.Number => 0x5ddb9494;
    static bool IEvent<WarheadStopping>.CanChange => true;
    static WarheadStopping IEvent<WarheadStopping>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.Bool(Allowed);
    }
}

public sealed partial class WarheadStopped : Event, IEvent<WarheadStopped>
{
    public Player? Player { get; internal init; }
    internal WarheadStopped() { }
    static uint IEvent<WarheadStopped>.Number => 0x746a306d;
    static bool IEvent<WarheadStopped>.CanChange => false;
    static WarheadStopped IEvent<WarheadStopped>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
    }
}

public sealed partial class WarheadDetonating : CancellableEvent, IEvent<WarheadDetonating>
{
    public Player? Player { get; internal init; }
    internal WarheadDetonating() { }
    static uint IEvent<WarheadDetonating>.Number => 0x2cdac453;
    static bool IEvent<WarheadDetonating>.CanChange => true;
    static WarheadDetonating IEvent<WarheadDetonating>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.Bool(Allowed);
    }
}

public sealed partial class WarheadDetonated : Event, IEvent<WarheadDetonated>
{
    public Player? Player { get; internal init; }
    internal WarheadDetonated() { }
    static uint IEvent<WarheadDetonated>.Number => 0x1da95a38;
    static bool IEvent<WarheadDetonated>.CanChange => false;
    static WarheadDetonated IEvent<WarheadDetonated>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
    }
}

/// <summary>Nobody is left to come back, so the warhead starts for good.</summary>
public sealed partial class DeadmanActivating : CancellableEvent, IEvent<DeadmanActivating>
{
    internal DeadmanActivating() { }
    static uint IEvent<DeadmanActivating>.Number => 0x3910a9f5;
    static bool IEvent<DeadmanActivating>.CanChange => true;
    static DeadmanActivating IEvent<DeadmanActivating>.Read(ref Reader r) => new()
    {
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.Bool(Allowed);
    }
}

public sealed partial class DeadmanActivated : Event, IEvent<DeadmanActivated>
{
    internal DeadmanActivated() { }
    static uint IEvent<DeadmanActivated>.Number => 0x1c84a750;
    static bool IEvent<DeadmanActivated>.CanChange => false;
    static DeadmanActivated IEvent<DeadmanActivated>.Read(ref Reader r) => new()
    {
    };
    internal override void Write(Writer w)
    {
    }
}

/// <summary>Change <c>Enabled</c>.</summary>
public sealed partial class PlayerUsingWarheadLever : CancellableEvent, IEvent<PlayerUsingWarheadLever>
{
    public Player Player { get; internal init; } = null!;
    public bool Enabled { get; set; }
    internal PlayerUsingWarheadLever() { }
    static uint IEvent<PlayerUsingWarheadLever>.Number => 0xc0df8601;
    static bool IEvent<PlayerUsingWarheadLever>.CanChange => true;
    static PlayerUsingWarheadLever IEvent<PlayerUsingWarheadLever>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Enabled = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Enabled);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerUsedWarheadLever : Event, IEvent<PlayerUsedWarheadLever>
{
    public Player Player { get; internal init; } = null!;
    public bool Enabled { get; internal init; }
    internal PlayerUsedWarheadLever() { }
    static uint IEvent<PlayerUsedWarheadLever>.Number => 0x71f564f4;
    static bool IEvent<PlayerUsedWarheadLever>.CanChange => false;
    static PlayerUsedWarheadLever IEvent<PlayerUsedWarheadLever>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Enabled = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Enabled);
    }
}

/// <summary>The cover of the button on the surface. Change <c>CanOpen</c>.</summary>
public sealed partial class PlayerUnlockingWarhead : CancellableEvent, IEvent<PlayerUnlockingWarhead>
{
    public Player Player { get; internal init; } = null!;
    public bool CanOpen { get; set; }
    internal PlayerUnlockingWarhead() { }
    static uint IEvent<PlayerUnlockingWarhead>.Number => 0x29be534d;
    static bool IEvent<PlayerUnlockingWarhead>.CanChange => true;
    static PlayerUnlockingWarhead IEvent<PlayerUnlockingWarhead>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        CanOpen = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(CanOpen);
        w.Bool(Allowed);
    }
}

public sealed partial class PlayerUnlockedWarhead : Event, IEvent<PlayerUnlockedWarhead>
{
    public Player Player { get; internal init; } = null!;
    internal PlayerUnlockedWarhead() { }
    static uint IEvent<PlayerUnlockedWarhead>.Number => 0x8a8e4fd7;
    static bool IEvent<PlayerUnlockedWarhead>.CanChange => false;
    static PlayerUnlockedWarhead IEvent<PlayerUnlockedWarhead>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
    }
}

public sealed partial class DecontaminationAnnounced : Event, IEvent<DecontaminationAnnounced>
{
    public int Phase { get; internal init; }
    internal DecontaminationAnnounced() { }
    static uint IEvent<DecontaminationAnnounced>.Number => 0x21c0891a;
    static bool IEvent<DecontaminationAnnounced>.CanChange => false;
    static DecontaminationAnnounced IEvent<DecontaminationAnnounced>.Read(ref Reader r) => new()
    {
        Phase = (int)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt((uint)Phase);
    }
}

public sealed partial class DecontaminationStarting : CancellableEvent, IEvent<DecontaminationStarting>
{
    internal DecontaminationStarting() { }
    static uint IEvent<DecontaminationStarting>.Number => 0x5cc4e35a;
    static bool IEvent<DecontaminationStarting>.CanChange => true;
    static DecontaminationStarting IEvent<DecontaminationStarting>.Read(ref Reader r) => new()
    {
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.Bool(Allowed);
    }
}

public sealed partial class DecontaminationStarted : Event, IEvent<DecontaminationStarted>
{
    internal DecontaminationStarted() { }
    static uint IEvent<DecontaminationStarted>.Number => 0x75705b5d;
    static bool IEvent<DecontaminationStarted>.CanChange => false;
    static DecontaminationStarted IEvent<DecontaminationStarted>.Read(ref Reader r) => new()
    {
    };
    internal override void Write(Writer w)
    {
    }
}

/// <summary>Change <c>Text</c> and <c>Subtitles</c>. The death of an SCP comes as <c>ScpTerminationAnnouncing</c> instead.</summary>
public sealed partial class CassieQueuing : CancellableEvent, IEvent<CassieQueuing>
{
    public string Text { get; set; } = "";
    public string? Subtitles { get; set; }
    internal CassieQueuing() { }
    static uint IEvent<CassieQueuing>.Number => 0x10d3e0a6;
    static bool IEvent<CassieQueuing>.CanChange => true;
    static CassieQueuing IEvent<CassieQueuing>.Read(ref Reader r) => new()
    {
        Text = r.Text(),
        Subtitles = (r.Bool() ? r.Text() : (string?)null),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.Text(Text);
        { if (Subtitles is { } v0) { w.Bool(true); w.Text(v0); } else { w.Bool(false); } }
        w.Bool(Allowed);
    }
}

public sealed partial class CassieQueued : Event, IEvent<CassieQueued>
{
    public string Text { get; internal init; } = "";
    internal CassieQueued() { }
    static uint IEvent<CassieQueued>.Number => 0x9471896e;
    static bool IEvent<CassieQueued>.CanChange => false;
    static CassieQueued IEvent<CassieQueued>.Read(ref Reader r) => new()
    {
        Text = r.Text(),
    };
    internal override void Write(Writer w)
    {
        w.Text(Text);
    }
}

public sealed partial class CassiePlaying : Event, IEvent<CassiePlaying>
{
    public string Text { get; internal init; } = "";
    internal CassiePlaying() { }
    static uint IEvent<CassiePlaying>.Number => 0x26c5d73b;
    static bool IEvent<CassiePlaying>.CanChange => false;
    static CassiePlaying IEvent<CassiePlaying>.Read(ref Reader r) => new()
    {
        Text = r.Text(),
    };
    internal override void Write(Writer w)
    {
        w.Text(Text);
    }
}

public sealed partial class CassieFinished : Event, IEvent<CassieFinished>
{
    internal CassieFinished() { }
    static uint IEvent<CassieFinished>.Number => 0x21b3150b;
    static bool IEvent<CassieFinished>.CanChange => false;
    static CassieFinished IEvent<CassieFinished>.Read(ref Reader r) => new()
    {
    };
    internal override void Write(Writer w)
    {
    }
}

/// <summary>The death of an SCP is about to be announced.</summary>
public sealed partial class ScpTerminationAnnouncing : CancellableEvent, IEvent<ScpTerminationAnnouncing>
{
    public Player Player { get; internal init; } = null!;
    public RoleTypeId Role { get; internal init; }
    internal ScpTerminationAnnouncing() { }
    static uint IEvent<ScpTerminationAnnouncing>.Number => 0xfc7647e8;
    static bool IEvent<ScpTerminationAnnouncing>.CanChange => true;
    static ScpTerminationAnnouncing IEvent<ScpTerminationAnnouncing>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Role = (RoleTypeId)((int)r.UInt() - 1),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)((int)Role + 1));
        w.Bool(Allowed);
    }
}

/// <summary>Change <c>Players</c>, who spawns.</summary>
public sealed partial class WaveRespawning : CancellableEvent, IEvent<WaveRespawning>
{
    public WaveKind Wave { get; internal init; }
    public List<Player> Players { get; set; } = [];
    internal WaveRespawning() { }
    static uint IEvent<WaveRespawning>.Number => 0xdb1cd533;
    static bool IEvent<WaveRespawning>.CanChange => true;
    static WaveRespawning IEvent<WaveRespawning>.Read(ref Reader r) => new()
    {
        Wave = (WaveKind)r.UInt(),
        Players = r.List(static (ref Reader r) => new Player(r.UInt())),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt((uint)Wave);
        w.UInt((uint)Players.Count); foreach (var v0 in Players) { w.UInt(v0.Id); }
        w.Bool(Allowed);
    }
}

public sealed partial class WaveRespawned : Event, IEvent<WaveRespawned>
{
    public WaveKind Wave { get; internal init; }
    public List<Player> Players { get; internal init; } = [];
    internal WaveRespawned() { }
    static uint IEvent<WaveRespawned>.Number => 0x084ad9d4;
    static bool IEvent<WaveRespawned>.CanChange => false;
    static WaveRespawned IEvent<WaveRespawned>.Read(ref Reader r) => new()
    {
        Wave = (WaveKind)r.UInt(),
        Players = r.List(static (ref Reader r) => new Player(r.UInt())),
    };
    internal override void Write(Writer w)
    {
        w.UInt((uint)Wave);
        w.UInt((uint)Players.Count); foreach (var v0 in Players) { w.UInt(v0.Id); }
    }
}

/// <summary>The vehicle of a wave is about to leave.</summary>
public sealed partial class WaveArriving : CancellableEvent, IEvent<WaveArriving>
{
    public WaveKind Wave { get; internal init; }
    internal WaveArriving() { }
    static uint IEvent<WaveArriving>.Number => 0xdbc2e880;
    static bool IEvent<WaveArriving>.CanChange => true;
    static WaveArriving IEvent<WaveArriving>.Read(ref Reader r) => new()
    {
        Wave = (WaveKind)r.UInt(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt((uint)Wave);
        w.Bool(Allowed);
    }
}

public sealed partial class WaveArrived : Event, IEvent<WaveArrived>
{
    public WaveKind Wave { get; internal init; }
    internal WaveArrived() { }
    static uint IEvent<WaveArrived>.Number => 0x6eadab83;
    static bool IEvent<WaveArrived>.CanChange => false;
    static WaveArrived IEvent<WaveArrived>.Read(ref Reader r) => new()
    {
        Wave = (WaveKind)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt((uint)Wave);
    }
}

/// <summary>Change <c>Amount</c>.</summary>
public sealed partial class InfluenceChanging : CancellableEvent, IEvent<InfluenceChanging>
{
    public Faction Faction { get; internal init; }
    public float Amount { get; set; }
    internal InfluenceChanging() { }
    static uint IEvent<InfluenceChanging>.Number => 0x4931eb7e;
    static bool IEvent<InfluenceChanging>.CanChange => true;
    static InfluenceChanging IEvent<InfluenceChanging>.Read(ref Reader r) => new()
    {
        Faction = (Faction)r.UInt(),
        Amount = r.Float(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt((uint)Faction);
        w.Float(Amount);
        w.Bool(Allowed);
    }
}

public sealed partial class InfluenceChanged : Event, IEvent<InfluenceChanged>
{
    public Faction Faction { get; internal init; }
    public float Influence { get; internal init; }
    internal InfluenceChanged() { }
    static uint IEvent<InfluenceChanged>.Number => 0x291f10e4;
    static bool IEvent<InfluenceChanged>.CanChange => false;
    static InfluenceChanged IEvent<InfluenceChanged>.Read(ref Reader r) => new()
    {
        Faction = (Faction)r.UInt(),
        Influence = r.Float(),
    };
    internal override void Write(Writer w)
    {
        w.UInt((uint)Faction);
        w.Float(Influence);
    }
}

/// <summary>Change <c>Knob</c>.</summary>
public sealed partial class Scp914Activating : CancellableEvent, IEvent<Scp914Activating>
{
    public Player? Player { get; internal init; }
    public KnobSetting Knob { get; set; }
    internal Scp914Activating() { }
    static uint IEvent<Scp914Activating>.Number => 0x454fe184;
    static bool IEvent<Scp914Activating>.CanChange => true;
    static Scp914Activating IEvent<Scp914Activating>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Knob = (KnobSetting)r.UInt(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.UInt((uint)Knob);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp914Activated : Event, IEvent<Scp914Activated>
{
    public Player? Player { get; internal init; }
    public KnobSetting Knob { get; internal init; }
    internal Scp914Activated() { }
    static uint IEvent<Scp914Activated>.Number => 0x51a03bc3;
    static bool IEvent<Scp914Activated>.CanChange => false;
    static Scp914Activated IEvent<Scp914Activated>.Read(ref Reader r) => new()
    {
        Player = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Knob = (KnobSetting)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        { if (Player is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.UInt((uint)Knob);
    }
}

/// <summary>Change <c>Knob</c>.</summary>
public sealed partial class Scp914KnobChanging : CancellableEvent, IEvent<Scp914KnobChanging>
{
    public Player Player { get; internal init; } = null!;
    public KnobSetting Old { get; internal init; }
    public KnobSetting Knob { get; set; }
    internal Scp914KnobChanging() { }
    static uint IEvent<Scp914KnobChanging>.Number => 0x988c0ed9;
    static bool IEvent<Scp914KnobChanging>.CanChange => true;
    static Scp914KnobChanging IEvent<Scp914KnobChanging>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Old = (KnobSetting)r.UInt(),
        Knob = (KnobSetting)r.UInt(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Old);
        w.UInt((uint)Knob);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp914KnobChanged : Event, IEvent<Scp914KnobChanged>
{
    public Player Player { get; internal init; } = null!;
    public KnobSetting Old { get; internal init; }
    public KnobSetting Knob { get; internal init; }
    internal Scp914KnobChanged() { }
    static uint IEvent<Scp914KnobChanged>.Number => 0x4f978760;
    static bool IEvent<Scp914KnobChanged>.CanChange => false;
    static Scp914KnobChanged IEvent<Scp914KnobChanged>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Old = (KnobSetting)r.UInt(),
        Knob = (KnobSetting)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Old);
        w.UInt((uint)Knob);
    }
}

/// <summary>Change <c>Position</c>, where it comes out.</summary>
public sealed partial class Scp914ProcessingPickup : CancellableEvent, IEvent<Scp914ProcessingPickup>
{
    public Pickup Pickup { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    public KnobSetting Knob { get; internal init; }
    public Vector3 Position { get; set; }
    internal Scp914ProcessingPickup() { }
    static uint IEvent<Scp914ProcessingPickup>.Number => 0x2c889e5f;
    static bool IEvent<Scp914ProcessingPickup>.CanChange => true;
    static Scp914ProcessingPickup IEvent<Scp914ProcessingPickup>.Read(ref Reader r) => new()
    {
        Pickup = new Pickup(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
        Knob = (KnobSetting)r.UInt(),
        Position = r.Vector3(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Pickup.Id);
        w.UInt((uint)((int)Kind + 1));
        w.UInt((uint)Knob);
        w.Vector3(Position);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp914ProcessedPickup : Event, IEvent<Scp914ProcessedPickup>
{
    public ItemType Old { get; internal init; }
    public List<Pickup> Pickups { get; internal init; } = [];
    public KnobSetting Knob { get; internal init; }
    internal Scp914ProcessedPickup() { }
    static uint IEvent<Scp914ProcessedPickup>.Number => 0x245788ba;
    static bool IEvent<Scp914ProcessedPickup>.CanChange => false;
    static Scp914ProcessedPickup IEvent<Scp914ProcessedPickup>.Read(ref Reader r) => new()
    {
        Old = (ItemType)((int)r.UInt() - 1),
        Pickups = r.List(static (ref Reader r) => new Pickup(r.UInt())),
        Knob = (KnobSetting)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt((uint)((int)Old + 1));
        w.UInt((uint)Pickups.Count); foreach (var v0 in Pickups) { w.UInt(v0.Id); }
        w.UInt((uint)Knob);
    }
}

public sealed partial class Scp914ProcessingPlayer : CancellableEvent, IEvent<Scp914ProcessingPlayer>
{
    public Player Player { get; internal init; } = null!;
    public KnobSetting Knob { get; internal init; }
    public Vector3 Position { get; internal init; }
    internal Scp914ProcessingPlayer() { }
    static uint IEvent<Scp914ProcessingPlayer>.Number => 0x34929f07;
    static bool IEvent<Scp914ProcessingPlayer>.CanChange => true;
    static Scp914ProcessingPlayer IEvent<Scp914ProcessingPlayer>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Knob = (KnobSetting)r.UInt(),
        Position = r.Vector3(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Knob);
        w.Vector3(Position);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp914ProcessedPlayer : Event, IEvent<Scp914ProcessedPlayer>
{
    public Player Player { get; internal init; } = null!;
    public KnobSetting Knob { get; internal init; }
    internal Scp914ProcessedPlayer() { }
    static uint IEvent<Scp914ProcessedPlayer>.Number => 0x563eeeba;
    static bool IEvent<Scp914ProcessedPlayer>.CanChange => false;
    static Scp914ProcessedPlayer IEvent<Scp914ProcessedPlayer>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Knob = (KnobSetting)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Knob);
    }
}

public sealed partial class Scp914ProcessingItem : CancellableEvent, IEvent<Scp914ProcessingItem>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public ItemType Kind { get; internal init; }
    public KnobSetting Knob { get; internal init; }
    internal Scp914ProcessingItem() { }
    static uint IEvent<Scp914ProcessingItem>.Number => 0xe50cd568;
    static bool IEvent<Scp914ProcessingItem>.CanChange => true;
    static Scp914ProcessingItem IEvent<Scp914ProcessingItem>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Kind = (ItemType)((int)r.UInt() - 1),
        Knob = (KnobSetting)r.UInt(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.UInt((uint)((int)Kind + 1));
        w.UInt((uint)Knob);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp914ProcessedItem : Event, IEvent<Scp914ProcessedItem>
{
    public Player Player { get; internal init; } = null!;
    public Item? Item { get; internal init; }
    public ItemType Old { get; internal init; }
    public KnobSetting Knob { get; internal init; }
    internal Scp914ProcessedItem() { }
    static uint IEvent<Scp914ProcessedItem>.Number => 0x02d3e125;
    static bool IEvent<Scp914ProcessedItem>.CanChange => false;
    static Scp914ProcessedItem IEvent<Scp914ProcessedItem>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = (r.Bool() ? new Item(r.UInt()) : (Item?)null),
        Old = (ItemType)((int)r.UInt() - 1),
        Knob = (KnobSetting)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Item is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.UInt((uint)((int)Old + 1));
        w.UInt((uint)Knob);
    }
}

/// <summary>SCP-049 hits somebody. Change <c>InstantKill</c>.</summary>
public sealed partial class Scp049Attacking : CancellableEvent, IEvent<Scp049Attacking>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    public bool InstantKill { get; set; }
    internal Scp049Attacking() { }
    static uint IEvent<Scp049Attacking>.Number => 0xb52b67d2;
    static bool IEvent<Scp049Attacking>.CanChange => true;
    static Scp049Attacking IEvent<Scp049Attacking>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
        InstantKill = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
        w.Bool(InstantKill);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp049Attacked : Event, IEvent<Scp049Attacked>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    public bool InstantKill { get; internal init; }
    internal Scp049Attacked() { }
    static uint IEvent<Scp049Attacked>.Number => 0xef36bba1;
    static bool IEvent<Scp049Attacked>.CanChange => false;
    static Scp049Attacked IEvent<Scp049Attacked>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
        InstantKill = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
        w.Bool(InstantKill);
    }
}

public sealed partial class Scp049StartingResurrection : CancellableEvent, IEvent<Scp049StartingResurrection>
{
    public Player Player { get; internal init; } = null!;
    public Ragdoll Ragdoll { get; internal init; } = null!;
    public Player? Target { get; internal init; }
    internal Scp049StartingResurrection() { }
    static uint IEvent<Scp049StartingResurrection>.Number => 0xbba77a4a;
    static bool IEvent<Scp049StartingResurrection>.CanChange => true;
    static Scp049StartingResurrection IEvent<Scp049StartingResurrection>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Ragdoll = new Ragdoll(r.UInt()),
        Target = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Ragdoll.Id);
        { if (Target is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.Bool(Allowed);
    }
}

public sealed partial class Scp049Resurrecting : CancellableEvent, IEvent<Scp049Resurrecting>
{
    public Player Player { get; internal init; } = null!;
    public Ragdoll Ragdoll { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp049Resurrecting() { }
    static uint IEvent<Scp049Resurrecting>.Number => 0x6a48611d;
    static bool IEvent<Scp049Resurrecting>.CanChange => true;
    static Scp049Resurrecting IEvent<Scp049Resurrecting>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Ragdoll = new Ragdoll(r.UInt()),
        Target = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Ragdoll.Id);
        w.UInt(Target.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp049Resurrected : Event, IEvent<Scp049Resurrected>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp049Resurrected() { }
    static uint IEvent<Scp049Resurrected>.Number => 0xe7c5e60e;
    static bool IEvent<Scp049Resurrected>.CanChange => false;
    static Scp049Resurrected IEvent<Scp049Resurrected>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
    }
}

public sealed partial class Scp049UsingCall : CancellableEvent, IEvent<Scp049UsingCall>
{
    public Player Player { get; internal init; } = null!;
    internal Scp049UsingCall() { }
    static uint IEvent<Scp049UsingCall>.Number => 0x73fd29da;
    static bool IEvent<Scp049UsingCall>.CanChange => true;
    static Scp049UsingCall IEvent<Scp049UsingCall>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp049UsedCall : Event, IEvent<Scp049UsedCall>
{
    public Player Player { get; internal init; } = null!;
    internal Scp049UsedCall() { }
    static uint IEvent<Scp049UsedCall>.Number => 0x592385d9;
    static bool IEvent<Scp049UsedCall>.CanChange => false;
    static Scp049UsedCall IEvent<Scp049UsedCall>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
    }
}

public sealed partial class Scp049UsingSense : CancellableEvent, IEvent<Scp049UsingSense>
{
    public Player Player { get; internal init; } = null!;
    public Player? Target { get; internal init; }
    internal Scp049UsingSense() { }
    static uint IEvent<Scp049UsingSense>.Number => 0x7b978549;
    static bool IEvent<Scp049UsingSense>.CanChange => true;
    static Scp049UsingSense IEvent<Scp049UsingSense>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Target is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.Bool(Allowed);
    }
}

public sealed partial class Scp049UsedSense : Event, IEvent<Scp049UsedSense>
{
    public Player Player { get; internal init; } = null!;
    public Player? Target { get; internal init; }
    internal Scp049UsedSense() { }
    static uint IEvent<Scp049UsedSense>.Number => 0x9602545c;
    static bool IEvent<Scp049UsedSense>.CanChange => false;
    static Scp049UsedSense IEvent<Scp049UsedSense>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Target is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
    }
}

public sealed partial class Scp049LostTarget : Event, IEvent<Scp049LostTarget>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp049LostTarget() { }
    static uint IEvent<Scp049LostTarget>.Number => 0x9e76475f;
    static bool IEvent<Scp049LostTarget>.CanChange => false;
    static Scp049LostTarget IEvent<Scp049LostTarget>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
    }
}

public sealed partial class Scp049KilledTarget : Event, IEvent<Scp049KilledTarget>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp049KilledTarget() { }
    static uint IEvent<Scp049KilledTarget>.Number => 0x3c2acd20;
    static bool IEvent<Scp049KilledTarget>.CanChange => false;
    static Scp049KilledTarget IEvent<Scp049KilledTarget>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
    }
}

public sealed partial class Scp0492ConsumingCorpse : CancellableEvent, IEvent<Scp0492ConsumingCorpse>
{
    public Player Player { get; internal init; } = null!;
    public Ragdoll Ragdoll { get; internal init; } = null!;
    internal Scp0492ConsumingCorpse() { }
    static uint IEvent<Scp0492ConsumingCorpse>.Number => 0xb02daa7f;
    static bool IEvent<Scp0492ConsumingCorpse>.CanChange => true;
    static Scp0492ConsumingCorpse IEvent<Scp0492ConsumingCorpse>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Ragdoll = new Ragdoll(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Ragdoll.Id);
        w.Bool(Allowed);
    }
}

/// <summary>The corpse is eaten.</summary>
public sealed partial class Scp0492ConsumedCorpse : Event, IEvent<Scp0492ConsumedCorpse>
{
    public Player Player { get; internal init; } = null!;
    public Ragdoll Ragdoll { get; internal init; } = null!;
    internal Scp0492ConsumedCorpse() { }
    static uint IEvent<Scp0492ConsumedCorpse>.Number => 0x6c9fca6e;
    static bool IEvent<Scp0492ConsumedCorpse>.CanChange => false;
    static Scp0492ConsumedCorpse IEvent<Scp0492ConsumedCorpse>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Ragdoll = new Ragdoll(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Ragdoll.Id);
    }
}

/// <summary>Change <c>Camera</c>.</summary>
public sealed partial class Scp079ChangingCamera : CancellableEvent, IEvent<Scp079ChangingCamera>
{
    public Player Player { get; internal init; } = null!;
    public Camera Camera { get; set; } = null!;
    internal Scp079ChangingCamera() { }
    static uint IEvent<Scp079ChangingCamera>.Number => 0xa6dad4b9;
    static bool IEvent<Scp079ChangingCamera>.CanChange => true;
    static Scp079ChangingCamera IEvent<Scp079ChangingCamera>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Camera = new Camera(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Camera.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp079ChangedCamera : Event, IEvent<Scp079ChangedCamera>
{
    public Player Player { get; internal init; } = null!;
    public Camera Camera { get; internal init; } = null!;
    internal Scp079ChangedCamera() { }
    static uint IEvent<Scp079ChangedCamera>.Number => 0xd355821e;
    static bool IEvent<Scp079ChangedCamera>.CanChange => false;
    static Scp079ChangedCamera IEvent<Scp079ChangedCamera>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Camera = new Camera(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Camera.Id);
    }
}

/// <summary>Change <c>Amount</c>.</summary>
public sealed partial class Scp079GainingExperience : CancellableEvent, IEvent<Scp079GainingExperience>
{
    public Player Player { get; internal init; } = null!;
    public int Amount { get; set; }
    internal Scp079GainingExperience() { }
    static uint IEvent<Scp079GainingExperience>.Number => 0x0328edf0;
    static bool IEvent<Scp079GainingExperience>.CanChange => true;
    static Scp079GainingExperience IEvent<Scp079GainingExperience>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Amount = (int)r.UInt(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Amount);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp079GainedExperience : Event, IEvent<Scp079GainedExperience>
{
    public Player Player { get; internal init; } = null!;
    public int Amount { get; internal init; }
    internal Scp079GainedExperience() { }
    static uint IEvent<Scp079GainedExperience>.Number => 0x62b6f4ed;
    static bool IEvent<Scp079GainedExperience>.CanChange => false;
    static Scp079GainedExperience IEvent<Scp079GainedExperience>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Amount = (int)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Amount);
    }
}

/// <summary><c>Tier</c> counts from 1, like the levels players see.</summary>
public sealed partial class Scp079LevelingUp : CancellableEvent, IEvent<Scp079LevelingUp>
{
    public Player Player { get; internal init; } = null!;
    public int Tier { get; internal init; }
    internal Scp079LevelingUp() { }
    static uint IEvent<Scp079LevelingUp>.Number => 0x9aa50788;
    static bool IEvent<Scp079LevelingUp>.CanChange => true;
    static Scp079LevelingUp IEvent<Scp079LevelingUp>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Tier = (int)r.UInt(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Tier);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp079LeveledUp : Event, IEvent<Scp079LeveledUp>
{
    public Player Player { get; internal init; } = null!;
    public int Tier { get; internal init; }
    internal Scp079LeveledUp() { }
    static uint IEvent<Scp079LeveledUp>.Number => 0x387b0233;
    static bool IEvent<Scp079LeveledUp>.CanChange => false;
    static Scp079LeveledUp IEvent<Scp079LeveledUp>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Tier = (int)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Tier);
    }
}

public sealed partial class Scp079LockingDoor : CancellableEvent, IEvent<Scp079LockingDoor>
{
    public Player Player { get; internal init; } = null!;
    public Door Door { get; internal init; } = null!;
    internal Scp079LockingDoor() { }
    static uint IEvent<Scp079LockingDoor>.Number => 0x97e5033c;
    static bool IEvent<Scp079LockingDoor>.CanChange => true;
    static Scp079LockingDoor IEvent<Scp079LockingDoor>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Door = new Door(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Door.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp079LockedDoor : Event, IEvent<Scp079LockedDoor>
{
    public Player Player { get; internal init; } = null!;
    public Door Door { get; internal init; } = null!;
    internal Scp079LockedDoor() { }
    static uint IEvent<Scp079LockedDoor>.Number => 0xe2ca8d73;
    static bool IEvent<Scp079LockedDoor>.CanChange => false;
    static Scp079LockedDoor IEvent<Scp079LockedDoor>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Door = new Door(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Door.Id);
    }
}

public sealed partial class Scp079UnlockingDoor : CancellableEvent, IEvent<Scp079UnlockingDoor>
{
    public Player Player { get; internal init; } = null!;
    public Door Door { get; internal init; } = null!;
    internal Scp079UnlockingDoor() { }
    static uint IEvent<Scp079UnlockingDoor>.Number => 0x34252505;
    static bool IEvent<Scp079UnlockingDoor>.CanChange => true;
    static Scp079UnlockingDoor IEvent<Scp079UnlockingDoor>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Door = new Door(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Door.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp079UnlockedDoor : Event, IEvent<Scp079UnlockedDoor>
{
    public Player Player { get; internal init; } = null!;
    public Door Door { get; internal init; } = null!;
    internal Scp079UnlockedDoor() { }
    static uint IEvent<Scp079UnlockedDoor>.Number => 0xf1b7830c;
    static bool IEvent<Scp079UnlockedDoor>.CanChange => false;
    static Scp079UnlockedDoor IEvent<Scp079UnlockedDoor>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Door = new Door(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Door.Id);
    }
}

public sealed partial class Scp079LockingRoom : CancellableEvent, IEvent<Scp079LockingRoom>
{
    public Player Player { get; internal init; } = null!;
    public Room Room { get; internal init; } = null!;
    internal Scp079LockingRoom() { }
    static uint IEvent<Scp079LockingRoom>.Number => 0x566c235d;
    static bool IEvent<Scp079LockingRoom>.CanChange => true;
    static Scp079LockingRoom IEvent<Scp079LockingRoom>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Room = new Room(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Room.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp079LockedRoom : Event, IEvent<Scp079LockedRoom>
{
    public Player Player { get; internal init; } = null!;
    public Room Room { get; internal init; } = null!;
    internal Scp079LockedRoom() { }
    static uint IEvent<Scp079LockedRoom>.Number => 0xa6ef728e;
    static bool IEvent<Scp079LockedRoom>.CanChange => false;
    static Scp079LockedRoom IEvent<Scp079LockedRoom>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Room = new Room(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Room.Id);
    }
}

public sealed partial class Scp079UnlockedRoom : Event, IEvent<Scp079UnlockedRoom>
{
    public Player Player { get; internal init; } = null!;
    public Room Room { get; internal init; } = null!;
    internal Scp079UnlockedRoom() { }
    static uint IEvent<Scp079UnlockedRoom>.Number => 0xd92c81ad;
    static bool IEvent<Scp079UnlockedRoom>.CanChange => false;
    static Scp079UnlockedRoom IEvent<Scp079UnlockedRoom>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Room = new Room(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Room.Id);
    }
}

public sealed partial class Scp079BlackingOutRoom : CancellableEvent, IEvent<Scp079BlackingOutRoom>
{
    public Player Player { get; internal init; } = null!;
    public Room Room { get; internal init; } = null!;
    internal Scp079BlackingOutRoom() { }
    static uint IEvent<Scp079BlackingOutRoom>.Number => 0x1c30d837;
    static bool IEvent<Scp079BlackingOutRoom>.CanChange => true;
    static Scp079BlackingOutRoom IEvent<Scp079BlackingOutRoom>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Room = new Room(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Room.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp079BlackedOutRoom : Event, IEvent<Scp079BlackedOutRoom>
{
    public Player Player { get; internal init; } = null!;
    public Room Room { get; internal init; } = null!;
    internal Scp079BlackedOutRoom() { }
    static uint IEvent<Scp079BlackedOutRoom>.Number => 0xba9617be;
    static bool IEvent<Scp079BlackedOutRoom>.CanChange => false;
    static Scp079BlackedOutRoom IEvent<Scp079BlackedOutRoom>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Room = new Room(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Room.Id);
    }
}

public sealed partial class Scp079BlackingOutZone : CancellableEvent, IEvent<Scp079BlackingOutZone>
{
    public Player Player { get; internal init; } = null!;
    public FacilityZone Zone { get; internal init; }
    internal Scp079BlackingOutZone() { }
    static uint IEvent<Scp079BlackingOutZone>.Number => 0x1407172d;
    static bool IEvent<Scp079BlackingOutZone>.CanChange => true;
    static Scp079BlackingOutZone IEvent<Scp079BlackingOutZone>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Zone = (FacilityZone)r.UInt(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Zone);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp079BlackedOutZone : Event, IEvent<Scp079BlackedOutZone>
{
    public Player Player { get; internal init; } = null!;
    public FacilityZone Zone { get; internal init; }
    internal Scp079BlackedOutZone() { }
    static uint IEvent<Scp079BlackedOutZone>.Number => 0x7cfd5170;
    static bool IEvent<Scp079BlackedOutZone>.CanChange => false;
    static Scp079BlackedOutZone IEvent<Scp079BlackedOutZone>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Zone = (FacilityZone)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)Zone);
    }
}

public sealed partial class Scp079UsingTesla : CancellableEvent, IEvent<Scp079UsingTesla>
{
    public Player Player { get; internal init; } = null!;
    public Tesla Tesla { get; internal init; } = null!;
    internal Scp079UsingTesla() { }
    static uint IEvent<Scp079UsingTesla>.Number => 0xd04b6c6c;
    static bool IEvent<Scp079UsingTesla>.CanChange => true;
    static Scp079UsingTesla IEvent<Scp079UsingTesla>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Tesla = new Tesla(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Tesla.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp079UsedTesla : Event, IEvent<Scp079UsedTesla>
{
    public Player Player { get; internal init; } = null!;
    public Tesla Tesla { get; internal init; } = null!;
    internal Scp079UsedTesla() { }
    static uint IEvent<Scp079UsedTesla>.Number => 0x4916a97f;
    static bool IEvent<Scp079UsedTesla>.CanChange => false;
    static Scp079UsedTesla IEvent<Scp079UsedTesla>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Tesla = new Tesla(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Tesla.Id);
    }
}

/// <summary>Change <c>Position</c> and <c>Ping</c>.</summary>
public sealed partial class Scp079Pinging : CancellableEvent, IEvent<Scp079Pinging>
{
    public Player Player { get; internal init; } = null!;
    public Vector3 Position { get; set; }
    public PingType Ping { get; set; }
    internal Scp079Pinging() { }
    static uint IEvent<Scp079Pinging>.Number => 0x927521cd;
    static bool IEvent<Scp079Pinging>.CanChange => true;
    static Scp079Pinging IEvent<Scp079Pinging>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Position = r.Vector3(),
        Ping = (PingType)r.UInt(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Vector3(Position);
        w.UInt((uint)Ping);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp079Pinged : Event, IEvent<Scp079Pinged>
{
    public Player Player { get; internal init; } = null!;
    public Vector3 Position { get; internal init; }
    public PingType Ping { get; internal init; }
    internal Scp079Pinged() { }
    static uint IEvent<Scp079Pinged>.Number => 0x3c16dc9c;
    static bool IEvent<Scp079Pinged>.CanChange => false;
    static Scp079Pinged IEvent<Scp079Pinged>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Position = r.Vector3(),
        Ping = (PingType)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Vector3(Position);
        w.UInt((uint)Ping);
    }
}

public sealed partial class Scp079Recontaining : CancellableEvent, IEvent<Scp079Recontaining>
{
    public Player Player { get; internal init; } = null!;
    public Player? Activator { get; internal init; }
    internal Scp079Recontaining() { }
    static uint IEvent<Scp079Recontaining>.Number => 0x3087e585;
    static bool IEvent<Scp079Recontaining>.CanChange => true;
    static Scp079Recontaining IEvent<Scp079Recontaining>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Activator = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Activator is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
        w.Bool(Allowed);
    }
}

public sealed partial class Scp079Recontained : Event, IEvent<Scp079Recontained>
{
    public Player Player { get; internal init; } = null!;
    public Player? Activator { get; internal init; }
    internal Scp079Recontained() { }
    static uint IEvent<Scp079Recontained>.Number => 0xd5f29b10;
    static bool IEvent<Scp079Recontained>.CanChange => false;
    static Scp079Recontained IEvent<Scp079Recontained>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Activator = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Activator is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
    }
}

/// <summary>SCP-2176 cuts the signal, or gives it back with 0 <c>Seconds</c>. Change <c>Seconds</c>.</summary>
public sealed partial class Scp079LosingSignal : CancellableEvent, IEvent<Scp079LosingSignal>
{
    public Player Player { get; internal init; } = null!;
    public float Seconds { get; set; }
    internal Scp079LosingSignal() { }
    static uint IEvent<Scp079LosingSignal>.Number => 0x941f105f;
    static bool IEvent<Scp079LosingSignal>.CanChange => true;
    static Scp079LosingSignal IEvent<Scp079LosingSignal>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Seconds = r.Float(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Float(Seconds);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp079LostSignal : Event, IEvent<Scp079LostSignal>
{
    public Player Player { get; internal init; } = null!;
    public float Seconds { get; internal init; }
    internal Scp079LostSignal() { }
    static uint IEvent<Scp079LostSignal>.Number => 0x107d2cd1;
    static bool IEvent<Scp079LostSignal>.CanChange => false;
    static Scp079LostSignal IEvent<Scp079LostSignal>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Seconds = r.Float(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Float(Seconds);
    }
}

public sealed partial class Scp079StartedScan : Event, IEvent<Scp079StartedScan>
{
    public Player Player { get; internal init; } = null!;
    internal Scp079StartedScan() { }
    static uint IEvent<Scp079StartedScan>.Number => 0xeba50b99;
    static bool IEvent<Scp079StartedScan>.CanChange => false;
    static Scp079StartedScan IEvent<Scp079StartedScan>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
    }
}

public sealed partial class Scp079FinishedScan : Event, IEvent<Scp079FinishedScan>
{
    public Player Player { get; internal init; } = null!;
    public Player? Target { get; internal init; }
    internal Scp079FinishedScan() { }
    static uint IEvent<Scp079FinishedScan>.Number => 0xcd53354d;
    static bool IEvent<Scp079FinishedScan>.CanChange => false;
    static Scp079FinishedScan IEvent<Scp079FinishedScan>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = (r.Bool() ? new Player(r.UInt()) : (Player?)null),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        { if (Target is { } v0) { w.Bool(true); w.UInt(v0.Id); } else { w.Bool(false); } }
    }
}

/// <summary>Comes again every frame while they look, if it is cancelled.</summary>
public sealed partial class Scp096AddingTarget : CancellableEvent, IEvent<Scp096AddingTarget>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    public bool Looking { get; internal init; }
    internal Scp096AddingTarget() { }
    static uint IEvent<Scp096AddingTarget>.Number => 0x86d8d5d9;
    static bool IEvent<Scp096AddingTarget>.CanChange => true;
    static Scp096AddingTarget IEvent<Scp096AddingTarget>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
        Looking = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
        w.Bool(Looking);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp096AddedTarget : Event, IEvent<Scp096AddedTarget>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    public bool Looking { get; internal init; }
    internal Scp096AddedTarget() { }
    static uint IEvent<Scp096AddedTarget>.Number => 0x1c45e842;
    static bool IEvent<Scp096AddedTarget>.CanChange => false;
    static Scp096AddedTarget IEvent<Scp096AddedTarget>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
        Looking = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
        w.Bool(Looking);
    }
}

/// <summary>Change <c>Seconds</c>.</summary>
public sealed partial class Scp096Enraging : CancellableEvent, IEvent<Scp096Enraging>
{
    public Player Player { get; internal init; } = null!;
    public float Seconds { get; set; }
    internal Scp096Enraging() { }
    static uint IEvent<Scp096Enraging>.Number => 0xabf2f763;
    static bool IEvent<Scp096Enraging>.CanChange => true;
    static Scp096Enraging IEvent<Scp096Enraging>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Seconds = r.Float(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Float(Seconds);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp096Enraged : Event, IEvent<Scp096Enraged>
{
    public Player Player { get; internal init; } = null!;
    public float Seconds { get; internal init; }
    internal Scp096Enraged() { }
    static uint IEvent<Scp096Enraged>.Number => 0x8f785722;
    static bool IEvent<Scp096Enraged>.CanChange => false;
    static Scp096Enraged IEvent<Scp096Enraged>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Seconds = r.Float(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Float(Seconds);
    }
}

public sealed partial class Scp096ChangedState : Event, IEvent<Scp096ChangedState>
{
    public Player Player { get; internal init; } = null!;
    public Scp096State State { get; internal init; }
    internal Scp096ChangedState() { }
    static uint IEvent<Scp096ChangedState>.Number => 0xb3751310;
    static bool IEvent<Scp096ChangedState>.CanChange => false;
    static Scp096ChangedState IEvent<Scp096ChangedState>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        State = (Scp096State)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)State);
    }
}

public sealed partial class Scp096Charging : CancellableEvent, IEvent<Scp096Charging>
{
    public Player Player { get; internal init; } = null!;
    internal Scp096Charging() { }
    static uint IEvent<Scp096Charging>.Number => 0x208b3bcd;
    static bool IEvent<Scp096Charging>.CanChange => true;
    static Scp096Charging IEvent<Scp096Charging>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp096Charged : Event, IEvent<Scp096Charged>
{
    public Player Player { get; internal init; } = null!;
    internal Scp096Charged() { }
    static uint IEvent<Scp096Charged>.Number => 0x03a3156c;
    static bool IEvent<Scp096Charged>.CanChange => false;
    static Scp096Charged IEvent<Scp096Charged>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
    }
}

public sealed partial class Scp096PryingGate : CancellableEvent, IEvent<Scp096PryingGate>
{
    public Player Player { get; internal init; } = null!;
    public Door Door { get; internal init; } = null!;
    internal Scp096PryingGate() { }
    static uint IEvent<Scp096PryingGate>.Number => 0xedc43a44;
    static bool IEvent<Scp096PryingGate>.CanChange => true;
    static Scp096PryingGate IEvent<Scp096PryingGate>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Door = new Door(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Door.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp096PriedGate : Event, IEvent<Scp096PriedGate>
{
    public Player Player { get; internal init; } = null!;
    public Door Door { get; internal init; } = null!;
    internal Scp096PriedGate() { }
    static uint IEvent<Scp096PriedGate>.Number => 0x617aaae5;
    static bool IEvent<Scp096PriedGate>.CanChange => false;
    static Scp096PriedGate IEvent<Scp096PriedGate>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Door = new Door(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Door.Id);
    }
}

public sealed partial class Scp096TryingNotToCry : CancellableEvent, IEvent<Scp096TryingNotToCry>
{
    public Player Player { get; internal init; } = null!;
    internal Scp096TryingNotToCry() { }
    static uint IEvent<Scp096TryingNotToCry>.Number => 0xebb455c1;
    static bool IEvent<Scp096TryingNotToCry>.CanChange => true;
    static Scp096TryingNotToCry IEvent<Scp096TryingNotToCry>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp096TriedNotToCry : Event, IEvent<Scp096TriedNotToCry>
{
    public Player Player { get; internal init; } = null!;
    internal Scp096TriedNotToCry() { }
    static uint IEvent<Scp096TriedNotToCry>.Number => 0x9dfa7e04;
    static bool IEvent<Scp096TriedNotToCry>.CanChange => false;
    static Scp096TriedNotToCry IEvent<Scp096TriedNotToCry>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
    }
}

public sealed partial class Scp096StartedCrying : Event, IEvent<Scp096StartedCrying>
{
    public Player Player { get; internal init; } = null!;
    internal Scp096StartedCrying() { }
    static uint IEvent<Scp096StartedCrying>.Number => 0x497048d1;
    static bool IEvent<Scp096StartedCrying>.CanChange => false;
    static Scp096StartedCrying IEvent<Scp096StartedCrying>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
    }
}

public sealed partial class Scp096Attacking : CancellableEvent, IEvent<Scp096Attacking>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp096Attacking() { }
    static uint IEvent<Scp096Attacking>.Number => 0x2df40bde;
    static bool IEvent<Scp096Attacking>.CanChange => true;
    static Scp096Attacking IEvent<Scp096Attacking>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp096Attacked : Event, IEvent<Scp096Attacked>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp096Attacked() { }
    static uint IEvent<Scp096Attacked>.Number => 0x6c478289;
    static bool IEvent<Scp096Attacked>.CanChange => false;
    static Scp096Attacked IEvent<Scp096Attacked>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
    }
}

public sealed partial class Scp106Attacking : CancellableEvent, IEvent<Scp106Attacking>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp106Attacking() { }
    static uint IEvent<Scp106Attacking>.Number => 0x51a0f02c;
    static bool IEvent<Scp106Attacking>.CanChange => true;
    static Scp106Attacking IEvent<Scp106Attacking>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp106Attacked : Event, IEvent<Scp106Attacked>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp106Attacked() { }
    static uint IEvent<Scp106Attacked>.Number => 0x1810a3bb;
    static bool IEvent<Scp106Attacked>.CanChange => false;
    static Scp106Attacked IEvent<Scp106Attacked>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
    }
}

public sealed partial class Scp106Teleporting : CancellableEvent, IEvent<Scp106Teleporting>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp106Teleporting() { }
    static uint IEvent<Scp106Teleporting>.Number => 0x7324aae1;
    static bool IEvent<Scp106Teleporting>.CanChange => true;
    static Scp106Teleporting IEvent<Scp106Teleporting>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp106Teleported : Event, IEvent<Scp106Teleported>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp106Teleported() { }
    static uint IEvent<Scp106Teleported>.Number => 0x7fb0329c;
    static bool IEvent<Scp106Teleported>.CanChange => false;
    static Scp106Teleported IEvent<Scp106Teleported>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
    }
}

public sealed partial class Scp106ChangingStalk : CancellableEvent, IEvent<Scp106ChangingStalk>
{
    public Player Player { get; internal init; } = null!;
    public bool Active { get; internal init; }
    internal Scp106ChangingStalk() { }
    static uint IEvent<Scp106ChangingStalk>.Number => 0xcc0e3422;
    static bool IEvent<Scp106ChangingStalk>.CanChange => true;
    static Scp106ChangingStalk IEvent<Scp106ChangingStalk>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Active = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Active);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp106ChangedStalk : Event, IEvent<Scp106ChangedStalk>
{
    public Player Player { get; internal init; } = null!;
    public bool Active { get; internal init; }
    internal Scp106ChangedStalk() { }
    static uint IEvent<Scp106ChangedStalk>.Number => 0x565ed8bd;
    static bool IEvent<Scp106ChangedStalk>.CanChange => false;
    static Scp106ChangedStalk IEvent<Scp106ChangedStalk>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Active = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Active);
    }
}

/// <summary>Change <c>Position</c>.</summary>
public sealed partial class Scp106UsingAtlas : CancellableEvent, IEvent<Scp106UsingAtlas>
{
    public Player Player { get; internal init; } = null!;
    public Vector3 Position { get; set; }
    internal Scp106UsingAtlas() { }
    static uint IEvent<Scp106UsingAtlas>.Number => 0xeb9cba27;
    static bool IEvent<Scp106UsingAtlas>.CanChange => true;
    static Scp106UsingAtlas IEvent<Scp106UsingAtlas>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Position = r.Vector3(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Vector3(Position);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp106UsedAtlas : Event, IEvent<Scp106UsedAtlas>
{
    public Player Player { get; internal init; } = null!;
    public Vector3 From { get; internal init; }
    internal Scp106UsedAtlas() { }
    static uint IEvent<Scp106UsedAtlas>.Number => 0xd750a3e7;
    static bool IEvent<Scp106UsedAtlas>.CanChange => false;
    static Scp106UsedAtlas IEvent<Scp106UsedAtlas>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        From = r.Vector3(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Vector3(From);
    }
}

/// <summary>Comes again every frame while they look, if it is cancelled.</summary>
public sealed partial class Scp173AddingObserver : CancellableEvent, IEvent<Scp173AddingObserver>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp173AddingObserver() { }
    static uint IEvent<Scp173AddingObserver>.Number => 0xc25dccb7;
    static bool IEvent<Scp173AddingObserver>.CanChange => true;
    static Scp173AddingObserver IEvent<Scp173AddingObserver>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp173AddedObserver : Event, IEvent<Scp173AddedObserver>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp173AddedObserver() { }
    static uint IEvent<Scp173AddedObserver>.Number => 0x465d306a;
    static bool IEvent<Scp173AddedObserver>.CanChange => false;
    static Scp173AddedObserver IEvent<Scp173AddedObserver>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
    }
}

public sealed partial class Scp173RemovedObserver : Event, IEvent<Scp173RemovedObserver>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp173RemovedObserver() { }
    static uint IEvent<Scp173RemovedObserver>.Number => 0xdeb96178;
    static bool IEvent<Scp173RemovedObserver>.CanChange => false;
    static Scp173RemovedObserver IEvent<Scp173RemovedObserver>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
    }
}

public sealed partial class Scp173ChangingSpeed : CancellableEvent, IEvent<Scp173ChangingSpeed>
{
    public Player Player { get; internal init; } = null!;
    public bool Active { get; internal init; }
    internal Scp173ChangingSpeed() { }
    static uint IEvent<Scp173ChangingSpeed>.Number => 0x43843ec6;
    static bool IEvent<Scp173ChangingSpeed>.CanChange => true;
    static Scp173ChangingSpeed IEvent<Scp173ChangingSpeed>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Active = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Active);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp173ChangedSpeed : Event, IEvent<Scp173ChangedSpeed>
{
    public Player Player { get; internal init; } = null!;
    public bool Active { get; internal init; }
    internal Scp173ChangedSpeed() { }
    static uint IEvent<Scp173ChangedSpeed>.Number => 0xcd560379;
    static bool IEvent<Scp173ChangedSpeed>.CanChange => false;
    static Scp173ChangedSpeed IEvent<Scp173ChangedSpeed>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Active = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Active);
    }
}

public sealed partial class Scp173PlacingTantrum : CancellableEvent, IEvent<Scp173PlacingTantrum>
{
    public Player Player { get; internal init; } = null!;
    internal Scp173PlacingTantrum() { }
    static uint IEvent<Scp173PlacingTantrum>.Number => 0xf90f141b;
    static bool IEvent<Scp173PlacingTantrum>.CanChange => true;
    static Scp173PlacingTantrum IEvent<Scp173PlacingTantrum>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp173PlacedTantrum : Event, IEvent<Scp173PlacedTantrum>
{
    public Player Player { get; internal init; } = null!;
    public Hazard Hazard { get; internal init; } = null!;
    internal Scp173PlacedTantrum() { }
    static uint IEvent<Scp173PlacedTantrum>.Number => 0xdbc37c7c;
    static bool IEvent<Scp173PlacedTantrum>.CanChange => false;
    static Scp173PlacedTantrum IEvent<Scp173PlacedTantrum>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Hazard = new Hazard(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Hazard.Id);
    }
}

/// <summary>Change <c>Position</c>.</summary>
public sealed partial class Scp173Teleporting : CancellableEvent, IEvent<Scp173Teleporting>
{
    public Player Player { get; internal init; } = null!;
    public Vector3 Position { get; set; }
    internal Scp173Teleporting() { }
    static uint IEvent<Scp173Teleporting>.Number => 0x16d6bb4d;
    static bool IEvent<Scp173Teleporting>.CanChange => true;
    static Scp173Teleporting IEvent<Scp173Teleporting>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Position = r.Vector3(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Vector3(Position);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp173Teleported : Event, IEvent<Scp173Teleported>
{
    public Player Player { get; internal init; } = null!;
    public Vector3 Position { get; internal init; }
    internal Scp173Teleported() { }
    static uint IEvent<Scp173Teleported>.Number => 0x6d2199b0;
    static bool IEvent<Scp173Teleported>.CanChange => false;
    static Scp173Teleported IEvent<Scp173Teleported>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Position = r.Vector3(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Vector3(Position);
    }
}

public sealed partial class Scp173Snapping : CancellableEvent, IEvent<Scp173Snapping>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp173Snapping() { }
    static uint IEvent<Scp173Snapping>.Number => 0xa60f8bf0;
    static bool IEvent<Scp173Snapping>.CanChange => true;
    static Scp173Snapping IEvent<Scp173Snapping>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp173Snapped : Event, IEvent<Scp173Snapped>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp173Snapped() { }
    static uint IEvent<Scp173Snapped>.Number => 0xcbe1b157;
    static bool IEvent<Scp173Snapped>.CanChange => false;
    static Scp173Snapped IEvent<Scp173Snapped>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
    }
}

public sealed partial class Scp939Attacking : CancellableEvent, IEvent<Scp939Attacking>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    public float Amount { get; internal init; }
    internal Scp939Attacking() { }
    static uint IEvent<Scp939Attacking>.Number => 0xb9027d95;
    static bool IEvent<Scp939Attacking>.CanChange => true;
    static Scp939Attacking IEvent<Scp939Attacking>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
        Amount = r.Float(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
        w.Float(Amount);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp939Attacked : Event, IEvent<Scp939Attacked>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    public float Amount { get; internal init; }
    internal Scp939Attacked() { }
    static uint IEvent<Scp939Attacked>.Number => 0x4e1d5b40;
    static bool IEvent<Scp939Attacked>.CanChange => false;
    static Scp939Attacked IEvent<Scp939Attacked>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
        Amount = r.Float(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
        w.Float(Amount);
    }
}

public sealed partial class Scp939Lunging : CancellableEvent, IEvent<Scp939Lunging>
{
    public Player Player { get; internal init; } = null!;
    internal Scp939Lunging() { }
    static uint IEvent<Scp939Lunging>.Number => 0x25b95e4e;
    static bool IEvent<Scp939Lunging>.CanChange => true;
    static Scp939Lunging IEvent<Scp939Lunging>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp939Lunged : Event, IEvent<Scp939Lunged>
{
    public Player Player { get; internal init; } = null!;
    public LungeState State { get; internal init; }
    internal Scp939Lunged() { }
    static uint IEvent<Scp939Lunged>.Number => 0xbe748f34;
    static bool IEvent<Scp939Lunged>.CanChange => false;
    static Scp939Lunged IEvent<Scp939Lunged>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        State = (LungeState)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt((uint)State);
    }
}

public sealed partial class Scp939Focused : Event, IEvent<Scp939Focused>
{
    public Player Player { get; internal init; } = null!;
    public bool Focused { get; internal init; }
    internal Scp939Focused() { }
    static uint IEvent<Scp939Focused>.Number => 0xef737518;
    static bool IEvent<Scp939Focused>.CanChange => false;
    static Scp939Focused IEvent<Scp939Focused>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Focused = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Focused);
    }
}

public sealed partial class Scp939PlacingCloud : CancellableEvent, IEvent<Scp939PlacingCloud>
{
    public Player Player { get; internal init; } = null!;
    internal Scp939PlacingCloud() { }
    static uint IEvent<Scp939PlacingCloud>.Number => 0xf34a81b3;
    static bool IEvent<Scp939PlacingCloud>.CanChange => true;
    static Scp939PlacingCloud IEvent<Scp939PlacingCloud>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp939PlacedCloud : Event, IEvent<Scp939PlacedCloud>
{
    public Player Player { get; internal init; } = null!;
    public Hazard Hazard { get; internal init; } = null!;
    internal Scp939PlacedCloud() { }
    static uint IEvent<Scp939PlacedCloud>.Number => 0xbc266d10;
    static bool IEvent<Scp939PlacedCloud>.CanChange => false;
    static Scp939PlacedCloud IEvent<Scp939PlacedCloud>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Hazard = new Hazard(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Hazard.Id);
    }
}

public sealed partial class Scp3114Disguising : CancellableEvent, IEvent<Scp3114Disguising>
{
    public Player Player { get; internal init; } = null!;
    public Ragdoll Ragdoll { get; internal init; } = null!;
    internal Scp3114Disguising() { }
    static uint IEvent<Scp3114Disguising>.Number => 0x027f79f8;
    static bool IEvent<Scp3114Disguising>.CanChange => true;
    static Scp3114Disguising IEvent<Scp3114Disguising>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Ragdoll = new Ragdoll(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Ragdoll.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp3114Disguised : Event, IEvent<Scp3114Disguised>
{
    public Player Player { get; internal init; } = null!;
    public Ragdoll Ragdoll { get; internal init; } = null!;
    internal Scp3114Disguised() { }
    static uint IEvent<Scp3114Disguised>.Number => 0x4ba7d79f;
    static bool IEvent<Scp3114Disguised>.CanChange => false;
    static Scp3114Disguised IEvent<Scp3114Disguised>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Ragdoll = new Ragdoll(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Ragdoll.Id);
    }
}

/// <summary><c>Forced</c> when the disguise ran out. It then comes again every frame if it is cancelled.</summary>
public sealed partial class Scp3114Revealing : CancellableEvent, IEvent<Scp3114Revealing>
{
    public Player Player { get; internal init; } = null!;
    public bool Forced { get; internal init; }
    internal Scp3114Revealing() { }
    static uint IEvent<Scp3114Revealing>.Number => 0x01e8c488;
    static bool IEvent<Scp3114Revealing>.CanChange => true;
    static Scp3114Revealing IEvent<Scp3114Revealing>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Forced = r.Bool(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Forced);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp3114Revealed : Event, IEvent<Scp3114Revealed>
{
    public Player Player { get; internal init; } = null!;
    public bool Forced { get; internal init; }
    internal Scp3114Revealed() { }
    static uint IEvent<Scp3114Revealed>.Number => 0x7b9a8ed5;
    static bool IEvent<Scp3114Revealed>.CanChange => false;
    static Scp3114Revealed IEvent<Scp3114Revealed>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Forced = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Bool(Forced);
    }
}

public sealed partial class Scp3114Strangling : CancellableEvent, IEvent<Scp3114Strangling>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp3114Strangling() { }
    static uint IEvent<Scp3114Strangling>.Number => 0xbaaa9517;
    static bool IEvent<Scp3114Strangling>.CanChange => true;
    static Scp3114Strangling IEvent<Scp3114Strangling>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp3114Strangled : Event, IEvent<Scp3114Strangled>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp3114Strangled() { }
    static uint IEvent<Scp3114Strangled>.Number => 0xc929eabe;
    static bool IEvent<Scp3114Strangled>.CanChange => false;
    static Scp3114Strangled IEvent<Scp3114Strangled>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
    }
}

public sealed partial class Scp3114Released : Event, IEvent<Scp3114Released>
{
    public Player Player { get; internal init; } = null!;
    public Player Target { get; internal init; } = null!;
    internal Scp3114Released() { }
    static uint IEvent<Scp3114Released>.Number => 0xddcca847;
    static bool IEvent<Scp3114Released>.CanChange => false;
    static Scp3114Released IEvent<Scp3114Released>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Target = new Player(r.UInt()),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Target.Id);
    }
}

public sealed partial class Scp3114Danced : Event, IEvent<Scp3114Danced>
{
    public Player Player { get; internal init; } = null!;
    public int Dance { get; internal init; }
    internal Scp3114Danced() { }
    static uint IEvent<Scp3114Danced>.Number => 0xa9f087f3;
    static bool IEvent<Scp3114Danced>.CanChange => false;
    static Scp3114Danced IEvent<Scp3114Danced>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Dance = (int)r.Byte(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.Byte((byte)Math.Clamp(Dance, 0, 0xff));
    }
}

/// <summary>Change <c>Amount</c>.</summary>
public sealed partial class Scp127GainingExperience : CancellableEvent, IEvent<Scp127GainingExperience>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public float Amount { get; set; }
    internal Scp127GainingExperience() { }
    static uint IEvent<Scp127GainingExperience>.Number => 0x4e9e5849;
    static bool IEvent<Scp127GainingExperience>.CanChange => true;
    static Scp127GainingExperience IEvent<Scp127GainingExperience>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Amount = r.Float(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.Float(Amount);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp127GainedExperience : Event, IEvent<Scp127GainedExperience>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public float Amount { get; internal init; }
    internal Scp127GainedExperience() { }
    static uint IEvent<Scp127GainedExperience>.Number => 0x572f917c;
    static bool IEvent<Scp127GainedExperience>.CanChange => false;
    static Scp127GainedExperience IEvent<Scp127GainedExperience>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Amount = r.Float(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.Float(Amount);
    }
}

/// <summary><c>Tier</c> counts from 1. Comes again with the next experience if it is cancelled.</summary>
public sealed partial class Scp127LevelingUp : CancellableEvent, IEvent<Scp127LevelingUp>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public int Tier { get; internal init; }
    internal Scp127LevelingUp() { }
    static uint IEvent<Scp127LevelingUp>.Number => 0xe216cc0c;
    static bool IEvent<Scp127LevelingUp>.CanChange => true;
    static Scp127LevelingUp IEvent<Scp127LevelingUp>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Tier = (int)r.UInt(),
        Allowed = r.Bool(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.UInt((uint)Tier);
        w.Bool(Allowed);
    }
}

public sealed partial class Scp127LeveledUp : Event, IEvent<Scp127LeveledUp>
{
    public Player Player { get; internal init; } = null!;
    public Item Item { get; internal init; } = null!;
    public int Tier { get; internal init; }
    internal Scp127LeveledUp() { }
    static uint IEvent<Scp127LeveledUp>.Number => 0x32658933;
    static bool IEvent<Scp127LeveledUp>.CanChange => false;
    static Scp127LeveledUp IEvent<Scp127LeveledUp>.Read(ref Reader r) => new()
    {
        Player = new Player(r.UInt()),
        Item = new Item(r.UInt()),
        Tier = (int)r.UInt(),
    };
    internal override void Write(Writer w)
    {
        w.UInt(Player.Id);
        w.UInt(Item.Id);
        w.UInt((uint)Tier);
    }
}
