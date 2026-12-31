//! CentralAuth.AuthenticationResponse and SignedToken validation.
use base64::{engine::general_purpose::STANDARD, Engine};
use p384::{
    ecdh::EphemeralSecret,
    pkcs8::{DecodePublicKey, EncodePublicKey, LineEnding},
    PublicKey,
};
use rand::{
    distributions::{Alphanumeric, DistString},
    rngs::OsRng,
};
use serde::Deserialize;
use sha2::{Digest, Sha256, Sha512};
use sl_auth::{ecdsa, keys::CentralKey, preauth::SharedPreauth};
use sl_config::GameConfig;
use sl_mirror::{NetworkReader, NetworkWriter};
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

type Check<T> = Result<T, &'static str>;

/// Why PlayerAuthenticationManager refuses a player.
#[derive(Debug, PartialEq)]
pub enum Refusal {
    /// RejectAuthentication: the reason, the user when known and red lines for the
    /// game console of the client.
    Rejected { reason: String, user: Option<String>, console: Vec<String> },
    /// CheckBans: the disconnection message, red lines for the client and what the
    /// server console says.
    Kicked { message: String, console: Vec<String>, log: String },
    /// What the original throws while it reads the response.
    Exception(&'static str),
}
impl From<&'static str> for Refusal {
    fn from(cause: &'static str) -> Self {
        Self::Exception(cause)
    }
}
fn rejected(reason: impl Into<String>, user: Option<&str>) -> Refusal {
    Refusal::Rejected { reason: reason.into(), user: user.map(Into::into), console: Vec::new() }
}

/// Names NicknameSync refuses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BadNick {
    Null,
    TooLong,
    Empty,
}
impl BadNick {
    /// The nickname the player gets instead.
    pub fn nick(self) -> &'static str {
        match self {
            Self::Null => "(null)",
            Self::TooLong => "(too long)",
            Self::Empty => "Empty Name",
        }
    }
}
pub trait Moderation: Send + Sync {
    fn verified(&self) -> bool;
    /// Whether `ServerConsole.Password`, the verification token, is set.
    fn has_token(&self) -> bool {
        false
    }
    fn bans(&self) -> Option<&sl_auth::bans::BanHandler> {
        None
    }
    fn banned(&self, user: &str) -> bool {
        self.bans()
            .is_some_and(|store| store.query(sl_auth::bans::BanType::UserId, user).is_some())
    }
    /// `ReservedSlot.Users`.
    fn reserved_slot(&self, _user: &str) -> bool {
        false
    }
    /// `WhiteList.Users`.
    fn whitelisted(&self, _user: &str) -> bool {
        false
    }
    fn muted(&self, user: &str, intercom: bool) -> bool;
    fn set_muted(&self, _user: &str, _intercom: bool, _mute: bool) -> std::io::Result<()> {
        Ok(())
    }
}
pub struct Auth {
    pub test_central: bool,
    pub moderation: Option<Arc<dyn Moderation>>,
    pub config: GameConfig,
    pub preauth: Arc<SharedPreauth>,
    pub central: Arc<CentralKey>,
}
pub fn random(len: usize) -> String {
    #[cfg(test)]
    if crate::chance::SEEDED.with_borrow(|rng| rng.is_some()) {
        return Alphanumeric.sample_string(&mut crate::chance::Chance, len);
    }
    Alphanumeric.sample_string(&mut OsRng, len)
}
pub fn hash_id(id: &str) -> String {
    format!("{:X}", Sha512::digest(id.as_bytes()))
}

pub struct Challenge {
    nonce: String,
    secret: EphemeralSecret,
}
impl Challenge {
    pub fn new() -> Self {
        Self {
            nonce: random(24),
            secret: EphemeralSecret::random(&mut OsRng),
        }
    }
    /// `ECDSA.KeyToString` of our half of the exchange.
    pub fn public_pem(&self) -> String {
        self.secret.public_key().to_public_key_pem(LineEnding::CRLF).expect("P-384 PEM")
    }
    pub fn payload(&self) -> NetworkWriter {
        let mut w = NetworkWriter::new();
        let pem = self.public_pem();
        w.write_string(Some(&self.nonce)).unwrap();
        w.write_string(Some(&pem)).unwrap();
        w
    }
    pub(crate) fn derive(&self, pem: &str) -> Check<[u8; 32]> {
        let peer = PublicKey::from_public_key_pem(pem.trim()).map_err(|_| "invalid ECDH key")?;
        let shared = self.secret.diffie_hellman(&peer);
        // BouncyCastle BigInteger.ToByteArray uses minimal signed big-endian form.
        let raw = shared.raw_secret_bytes();
        let bytes = &raw[raw.iter().position(|&x| x != 0).unwrap_or(raw.len() - 1)..];
        let mut sha = Sha256::new();
        if bytes[0] >= 128 {
            sha.update([0]);
        }
        Ok(sha.chain_update(bytes).finalize().into())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Token {
    token_version: i32,
    usage: String,
    expiration_time: String,
    issuance_time: String,
    #[serde(default)]
    test_signature: bool,
    user_id: String,
    nickname: String,
    serial: String,
    challenge: Option<String>,
    public_key: Option<String>,
    #[serde(default)]
    asn: i32,
    vac_session: Option<String>,
    player_id: Option<i32>,
    game_version: Option<String>,
    request_ip: Option<String>,
    #[serde(default)]
    bypass_bans: bool,
    global_ban: Option<String>,
    #[serde(default)]
    skip_ip_check: bool,
    #[serde(default)]
    do_not_track: bool,
    #[serde(default)]
    sync_hashed: bool,
    badge_text: Option<String>,
    badge_color: Option<String>,
    #[serde(default)]
    badge_type: i32,
    #[serde(flatten)]
    claims: crate::permissions::Claims,
}

#[derive(Clone, serde::Serialize)]
pub struct Signed {
    pub token: String,
    pub signature: String,
}
fn string(r: &mut NetworkReader<'_>) -> Check<String> {
    r.read_string()
        .ok()
        .flatten()
        .map(str::to_owned)
        .ok_or("missing authentication field")
}
impl Signed {
    fn read(r: &mut NetworkReader<'_>) -> Check<Self> {
        Ok(Self {
            token: string(r)?,
            signature: string(r)?,
        })
    }
    /// TryGetToken.
    fn verify(&self, key: &ecdsa::PublicKey, usage: &str, test: bool) -> Result<Token, Refusal> {
        if !ecdsa::verify_b64(&self.token, &self.signature, key) {
            return Err(rejected(format!("invalid signature of token used for {usage}"), None));
        }
        let json = STANDARD
            .decode(&self.token)
            .map_err(|_| "invalid token encoding")?;
        let t: Token = serde_json::from_slice(&json).map_err(|_| "invalid token JSON")?;
        let error = |reason: String| Err(rejected(reason, t.user_id.split('$').next()));
        if t.token_version != 2 {
            return error(format!("invalid token version. Expected: 2, got: {}", t.token_version));
        }
        if t.usage != usage {
            return error(format!("invalid token usage. Expected: {usage}, got: {}", t.usage));
        }
        let parse =
            |s: &str| OffsetDateTime::parse(s, &Rfc3339).map_err(|_| "invalid token timestamp");
        let now = crate::chance::utc();
        if parse(&t.expiration_time)? < now {
            return error(format!("expired token used for {usage}"));
        }
        if parse(&t.issuance_time)? > now + time::Duration::minutes(20) {
            return error(format!("non-issued token used for {usage}"));
        }
        if t.test_signature && !test {
            return error(format!("test-only token used for {usage}"));
        }
        Ok(t)
    }
}
fn nickname(t: &Token) -> Check<String> {
    let bytes = STANDARD
        .decode(&t.nickname)
        .map_err(|_| "invalid nickname encoding")?;
    String::from_utf8(bytes).map_err(|_| "invalid nickname")
}
/// NicknameSync.UpdateNickname, and CmdSetNick when `offline`.
pub fn clean_nick(name: Option<&str>, offline: bool) -> Result<String, BadNick> {
    clean_utf16(&name.ok_or(BadNick::Null)?.encode_utf16().collect::<Vec<_>>(), offline)
}

fn clean_utf16(name: &[u16], offline: bool) -> Result<String, BadNick> {
    if name.len() > 1024 {
        return Err(BadNick::TooLong);
    }
    use icu_properties::{
        props::{GeneralCategory, GeneralCategoryGroup as G},
        CodePointMapData,
    };
    let categories = CodePointMapData::<GeneralCategory>::new();
    let allowed = G::Letter
        .union(G::DecimalNumber)
        .union(G::Punctuation)
        .union(G::Symbol);
    let mut printable = false;
    let mut high = None;
    let mut units = Vec::new();
    for &unit in name {
        match unit {
            0xd800..=0xdbff => high = Some(unit),
            0xdc00..=0xdfff => {
                if let Some(h) = high {
                    units.extend([h, unit]);
                    printable = true;
                }
            }
            _ => {
                let c = char::from_u32(unit.into()).unwrap();
                if allowed.contains(categories.get(c)) {
                    printable = true;
                } else if !c.is_whitespace() || matches!(c, '\r' | '\n' | '\t') {
                    continue;
                }
                units.push(unit);
            }
        }
    }
    if !printable {
        return Err(BadNick::Empty);
    }
    fn sanitize(s: &str) -> String {
        s.replace('<', "＜")
            .replace(r"\u003c", "＜")
            .replace('>', "＞")
            .replace(r"\u003e", "＞")
    }
    if offline {
        let text = sanitize(&String::from_utf16(&units).unwrap())
            .replace('[', "(")
            .replace(']', ")");
        units = text.encode_utf16().collect();
    }
    units.truncate(48);
    if matches!(units.last(), Some(0xd800..=0xdbff)) {
        units.pop();
    }
    Ok(sanitize(&String::from_utf16_lossy(&units)))
}

#[derive(Default, Debug, PartialEq)]
pub struct Mutes(pub u8);
impl Mutes {
    pub fn blocks(&self, intercom: bool) -> bool {
        if intercom {
            self.0 != 0
        } else {
            self.0 & (1 | 4) != 0
        }
    }
    pub fn notices(&self) -> impl Iterator<Item = &'static str> + '_ {
        [
            (
                1,
                "You are muted on the voice chat by the server administrator.",
            ),
            (4, "You are globally muted on the voice chat."),
            (
                2,
                "You are muted on the intercom by the server administrator.",
            ),
            (8, "You are globally muted on the intercom."),
        ]
        .into_iter()
        .filter_map(|(mask, text)| (self.0 & mask != 0).then_some(text))
    }
}
pub struct Badge {
    pub text: Option<String>,
    pub signed: Option<Signed>,
    pub hidden: bool,
    pub claims: crate::permissions::Claims,
}
/// `AuthenticatorPlayerObject`, for the public server list.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct NewPlayer {
    pub id: String,
    pub ip: String,
    pub request_ip: Option<String>,
    pub asn: String,
    #[serde(rename = "AuthSerial")]
    pub serial: String,
    #[serde(rename = "VacSession")]
    pub vac: Option<String>,
}
pub struct Accepted {
    pub do_not_track: bool,
    pub bypass_bans: bool,
    pub mute_notices: Mutes,
    pub mutes: Mutes,
    pub user: String,
    pub synced: String,
    pub signed: Signed,
    pub pem: String,
    pub new_player: NewPlayer,
    pub nick: Result<String, BadNick>,
    pub serial: String,
    pub key: [u8; 32],
    pub badge: Result<Option<Badge>, String>,
}

fn check_ip(t: &Token, addr: &str, cfg: &GameConfig) -> Result<(), Refusal> {
    if !cfg.enforce_same_ip || t.skip_ip_check || t.request_ip.as_deref() == Some("N/A") {
        return Ok(());
    }
    let ip = addr.parse::<IpAddr>().map_err(|_| "invalid IP address")?;
    let expected = t
        .request_ip
        .as_deref()
        .unwrap_or_default()
        .parse::<IpAddr>()
        .map_err(|_| "invalid token IP")?;
    if ip.is_ipv4() != expected.is_ipv4() || ip == expected {
        return Ok(());
    }
    if cfg.no_enforcement_for_local_ip_addresses
        && matches!(ip,IpAddr::V4(v) if v.is_private() || v==std::net::Ipv4Addr::LOCALHOST)
    {
        return Ok(());
    }
    Err(Refusal::Kicked {
        message: "Authentication token has been issued to a different IP address. You can find details in the game console.".into(),
        console: vec![
            "Authentication token has been issued to a different IP address.".into(),
            format!("Your IP address: {addr}"),
            format!("Issued to: {expected}"),
        ],
        log: "Player kicked due to IP addresses mismatch.".into(),
    })
}

pub struct Response {
    flags: u8,
    signed: Option<Signed>,
    badge: Option<Signed>,
    pem: String,
    ecdh: String,
    sig: Vec<u8>,
}
impl Response {
    pub fn read(r: &mut NetworkReader<'_>) -> Check<Self> {
        let flags = r.read_u8().map_err(|_| "missing auth flags")?;
        let signed = (flags & 1 != 0).then(|| Signed::read(r)).transpose()?;
        let badge = (flags & 2 != 0).then(|| Signed::read(r)).transpose()?;
        let pem = string(r)?;
        let ecdh = string(r)?;
        let sig = r
            .read_array::<u8>()
            .ok()
            .flatten()
            .ok_or("missing ECDH signature")?;
        Ok(Self {
            flags,
            signed,
            badge,
            pem,
            ecdh,
            sig,
        })
    }
}
impl Auth {
    pub fn verified(&self) -> bool {
        self.moderation.as_ref().is_some_and(|m| m.verified())
    }
    fn check_bans(&self, user: &str, bypass: bool, global: Option<&str>) -> Result<Mutes, Refusal> {
        let verified = self.verified();
        let local = self.moderation.as_ref();
        if !(verified && bypass) && local.is_some_and(|m| m.banned(user)) {
            return Err(Refusal::Kicked {
                message: "You are banned from this server.".into(),
                console: vec!["You are banned from this server.".into()],
                log: "Player kicked due to local UserID ban.".into(),
            });
        }
        if (verified || self.config.use_global_bans) && !matches!(global, Some("NO" | "M1" | "M2"))
        {
            let ban = global.unwrap_or_default();
            return Err(Refusal::Kicked {
                message: ban.into(),
                console: vec![ban.into()],
                log: format!("Player {user} has been kicked due to an active global ban: {ban}"),
            });
        }
        let mut flags = u8::from(local.is_some_and(|m| m.muted(user, false)));
        if global == Some("M1") && (verified || self.config.global_mutes_voicechat) {
            flags |= 4;
        }
        if local.is_some_and(|m| m.muted(user, true)) {
            flags |= 2;
        } else if global == Some("M2") && (verified || self.config.global_mutes_intercom) {
            flags |= 8;
        }
        Ok(Mutes(flags))
    }
    pub fn verify(
        &self,
        response: Response,
        challenge: &Challenge,
        player: i32,
        endpoint: SocketAddr,
        addr: &str,
    ) -> Result<Accepted, Refusal> {
        let Response {
            flags,
            signed,
            badge,
            pem,
            ecdh,
            sig,
        } = response;
        let signed = signed.ok_or_else(|| rejected("authentication token not provided.", None))?;
        let central = self.central.get().ok_or("central key unavailable")?;
        let t = signed.verify(&central, "Authentication", self.test_central)?;
        let reject = |reason: String| Err(rejected(reason, Some(&t.user_id)));
        if t.challenge.as_ref() != Some(&challenge.nonce) {
            return reject("invalid authentication challenge.".into());
        }
        let hash = STANDARD.encode(format!("{:X}", Sha256::digest(pem.as_bytes())));
        if t.public_key.as_ref() != Some(&hash) {
            return reject("public key hash mismatch.".into());
        }
        if t.player_id != Some(player) {
            let id = t.player_id.unwrap_or_default();
            return reject(format!("PlayerID Mismatch.\nYour ID: {player}\nAuth ID: {id}"));
        }
        if let Some(v) = &t.game_version {
            let parts = v
                .split('.')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "invalid version")?;
            if !(2..=4).contains(&parts.len()) || parts.as_slice() < &[15, 0, 0][..] {
                return reject(format!(
                    "Version mismatch\nAuthentication token is only valid until version: {v}\nGame server version: 15.0.0"
                ));
            }
        }
        let user = t.user_id.split('$').next().unwrap_or_default();
        let matched = self
            .preauth
            .user_ids
            .get(&endpoint)
            .is_some_and(|item| item.user_id == user);
        if user.is_empty() || (!matched && !self.preauth.user_id_fast_reload.contains_key(user)) {
            let reason = "UserID mismatch between authentication and preauthentication token.";
            let preauth = self.preauth.user_ids.get(&endpoint).map_or("(null)".into(), |item| item.user_id.clone());
            return Err(Refusal::Rejected {
                reason: format!("{reason} Check the game console for more details."),
                user: Some(user.into()),
                console: vec![reason.into(), format!("Preauth: {preauth}"), format!("Auth: {user}")],
            });
        }
        self.preauth.user_ids.remove(&endpoint);
        self.preauth.user_id_fast_reload.remove(user);
        let key = ecdsa::PublicKey::from_pem(&pem).map_err(|_| "invalid signing key")?;
        if !ecdsa::verify_bytes(&ecdh, &sig, &key) {
            return reject("invalid ECDH exchange public key signature.".into());
        }
        let mutes = self.check_bans(user, t.bypass_bans, t.global_ban.as_deref())?;
        check_ip(&t, addr, &self.config)?;
        let key = challenge.derive(&ecdh)?;
        let nick = clean_nick(Some(&nickname(&t)?), false);
        let shown = nick.as_deref().unwrap_or_else(|bad| bad.nick());
        let hashed = hash_id(&t.user_id);
        // The client or its token can ask for it.
        let do_not_track = t.do_not_track || flags & 4 != 0;
        let synced =
            if t.user_id.ends_with("@steam") && !do_not_track && !t.sync_hashed
            {
                t.user_id.clone()
            } else {
                hashed.clone()
            };
        let badge = match badge {
            None => Ok(None),
            Some(b) => match b.verify(&central, "Badge request", self.test_central) {
                Ok(bt) if bt.serial != t.serial => {
                    return Err(rejected("token serial number mismatch.", None));
                }
                Ok(bt) if bt.user_id != hashed => Err("badge token UserID mismatch.".into()),
                Ok(bt) if nickname(&bt)? != shown => Err("badge token nickname mismatch.".into()),
                Ok(bt) => {
                    let display = [&bt.badge_text, &bt.badge_color]
                        .into_iter()
                        .flatten()
                        .any(|s| s != "(none)");
                    let hidden = flags & 8 != 0
                        || match bt.badge_type {
                            0 => self.config.hide_patreon_badges_by_default && !self.verified(),
                            1 => self.config.hide_staff_badges_by_default,
                            2 => self.config.hide_management_badges_by_default,
                            3 => true,
                            _ => false,
                        };
                    Ok(Some(Badge {
                        text: bt.badge_text,
                        signed: display.then_some(b),
                        hidden,
                        claims: bt.claims,
                    }))
                }
                Err(Refusal::Rejected { reason, .. }) => Err(reason),
                Err(e) => return Err(e),
            },
        };
        Ok(Accepted {
            do_not_track,
            bypass_bans: t.bypass_bans,
            mutes: if t.bypass_bans {
                Mutes(0)
            } else {
                Mutes(mutes.0)
            },
            mute_notices: mutes,
            user: user.to_owned(),
            synced,
            signed,
            pem,
            new_player: NewPlayer {
                id: user.to_owned(),
                ip: addr.to_owned(),
                request_ip: t.request_ip.clone(),
                asn: t.asn.to_string(),
                serial: t.serial.clone(),
                vac: t.vac_session.clone(),
            },
            nick,
            serial: t.serial.clone(),
            key,
            badge,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use p384::ecdsa::{signature::hazmat::PrehashSigner, Signature, SigningKey};
    use serde_json::json;
    use sl_auth::preauth::PreauthItem;

    #[test]
    fn nickname_categories_and_utf16_limit() {
        for n in [" \u{301}", "\u{200b}\u{feff}", "²", "\n\r\t"] {
            assert_eq!(clean_nick(Some(n), false), Err(BadNick::Empty));
        }
        assert_eq!(clean_nick(None, true), Err(BadNick::Null));
        assert_eq!(clean_nick(Some(&"a".repeat(1025)), false), Err(BadNick::TooLong));
        assert_eq!(clean_nick(Some("A\u{301}٢!?+🦀"), false).unwrap(), "A٢!?+🦀");
        assert_eq!(
            clean_nick(Some(&"🦀".repeat(25)), false).unwrap(),
            "🦀".repeat(24)
        );
        assert_eq!(
            clean_nick(Some(&format!("{}🦀", "a".repeat(47))), false),
            Ok("a".repeat(47))
        );
        assert_eq!(
            clean_utf16(&[0xd800, 65, 0xdc00, 0xdc00], false).unwrap(),
            "A𐀀𐀀"
        );
        assert_eq!(clean_utf16(&[0xdc00, 65, 0xd800], false).unwrap(), "A");
        let n = format!(r"\u003c{}\u003e", "A".repeat(42));
        assert_eq!(
            clean_nick(Some(&n), false).unwrap(),
            format!("＜{}", "A".repeat(42))
        );
        assert_eq!(
            clean_nick(Some(&n), true).unwrap(),
            format!("＜{}＞", "A".repeat(42))
        );
    }
    #[test]
    fn live_ban_bypass_and_mutes() {
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        #[derive(Default)]
        struct Store(AtomicBool, AtomicBool);
        impl Moderation for Store {
            fn verified(&self) -> bool {
                self.0.load(Relaxed)
            }
            fn banned(&self, _: &str) -> bool {
                self.1.load(Relaxed)
            }
            fn muted(&self, user: &str, intercom: bool) -> bool {
                user == "local" || (!intercom && user == "voice")
            }
        }
        assert!(Mutes(4).blocks(false));
        assert!(Mutes(4).blocks(true));
        assert!(!Mutes(8).blocks(false));
        assert!(Mutes(8).blocks(true));
        let store = Arc::new(Store::default());
        let mut a = Auth {
            config: GameConfig::from_yaml(&Default::default(), &Default::default(), 0),
            test_central: false,
            moderation: Some(store.clone()),
            central: Default::default(),
            preauth: Default::default(),
        };
        assert_eq!(a.check_bans("local", false, Some("M1")), Ok(Mutes(7)));
        assert_eq!(a.check_bans("local", false, Some("M2")), Ok(Mutes(3)));
        assert_eq!(a.check_bans("voice", false, Some("M2")), Ok(Mutes(9)));
        a.config.use_global_bans = false;
        a.config.global_mutes_voicechat = false;
        assert_eq!(a.check_bans("abc", false, Some("M1")), Ok(Mutes(0)));
        store.1.store(true, Relaxed);
        assert!(a.check_bans("abc", true, Some("NO")).is_err());
        store.0.store(true, Relaxed);
        assert_eq!(a.check_bans("local", true, Some("M1")), Ok(Mutes(7)));
        assert!(a.check_bans("abc", true, Some("BAN")).is_err());
        store.1.store(false, Relaxed);
        assert_eq!(a.check_bans("abc", false, Some("M1")), Ok(Mutes(4)));
    }

    fn sign(key: &SigningKey, text: &str) -> Vec<u8> {
        let sig: Signature = key.sign_prehash(&Sha256::digest(text.as_bytes())).unwrap();
        sig.to_der().as_bytes().to_vec()
    }

    #[test]
    fn signed_response_binds_both_keys_challenge_endpoint_and_badge() {
        let mut cfg = GameConfig::from_yaml(&Default::default(), &Default::default(), 0);
        cfg.enforce_same_ip = true;
        cfg.disable_global_badges = false;
        cfg.hide_global_badges = false;
        let auth = Auth {
            test_central: false,
            moderation: None,
            config: cfg,
            central: Default::default(),
            preauth: Default::default(),
        };
        let server = SigningKey::random(&mut OsRng);
        let client = SigningKey::random(&mut OsRng);
        let pem = client
            .verifying_key()
            .to_public_key_pem(LineEnding::CRLF)
            .unwrap();
        auth.central
            .set(ecdsa::PublicKey::P384(*server.verifying_key()));
        let challenge = Challenge::new();
        let remote = Challenge::new();
        let ecdh = remote
            .secret
            .public_key()
            .to_public_key_pem(LineEnding::LF)
            .unwrap();
        let mut t = json!({
           "TokenVersion":2,"Usage":"Authentication","Serial":"123","IssuanceTime":"2026-01-01T00:00:00+00:00",
           "ExpirationTime":"2099-01-01T00:00:00.0000000Z","Nickname":STANDARD.encode("Jo"),
           "UserId":"abc@steam","Challenge":challenge.nonce,"PlayerId":2,"GameVersion":"15.0.0",
           "PublicKey":STANDARD.encode(format!("{:X}",Sha256::digest(pem.as_bytes()))),
           "RequestIp":"192.0.2.5","GlobalBan":"M1","BypassBans":true
        });
        let test_token = STANDARD.encode({
            let mut test = t.clone();
            test["TestSignature"] = json!(true);
            test.to_string()
        });
        let signed = Signed {
            signature: STANDARD.encode(sign(&server, &test_token)),
            token: test_token,
        };
        let key = auth.central.get().unwrap();
        assert!(signed.verify(&key, "Authentication", false).is_err());
        assert!(signed.verify(&key, "Authentication", true).is_ok());
        assert!(signed
            .verify(
                &ecdsa::PublicKey::P384(*client.verifying_key()),
                "Authentication",
                true
            )
            .is_err());
        let mut badge = t.clone();
        badge["Usage"] = json!("Badge request");
        badge["UserId"] = json!(hash_id("abc@steam"));
        badge["BadgeText"] = json!("Test");
        badge["Management"] = json!(true);
        badge["RaPermissions"] = json!(2048);
        let response = |token: &serde_json::Value| {
            let mut w = NetworkWriter::new();
            w.write_u8(7);
            for value in [token, &badge] {
                let encoded = STANDARD.encode(value.to_string());
                w.write_string(Some(&encoded)).unwrap();
                w.write_string(Some(&STANDARD.encode(sign(&server, &encoded))))
                    .unwrap();
            }
            w.write_string(Some(&pem)).unwrap();
            w.write_string(Some(&ecdh)).unwrap();
            w.write_array(Some(&sign(&client, &ecdh))).unwrap();
            w
        };
        let addr = "192.0.2.5:7777".parse().unwrap();
        let check = |w: &NetworkWriter, ch: &Challenge, player, ip: &str| {
            auth.verify(
                Response::read(&mut NetworkReader::new(w.as_slice())).unwrap(),
                ch,
                player,
                addr,
                ip,
            )
        };
        let w = response(&t);
        assert_eq!(
            check(&w, &challenge, 2, "192.0.2.5").err(),
            Some(Refusal::Rejected {
                reason: "UserID mismatch between authentication and preauthentication token. Check the game console for more details.".into(),
                user: Some("abc@steam".into()),
                console: vec![
                    "UserID mismatch between authentication and preauthentication token.".into(),
                    "Preauth: (null)".into(),
                    "Auth: abc@steam".into()
                ]
            })
        );
        let preauthenticate = || {
            let item = PreauthItem { user_id: "abc@steam".into(), added: std::time::Instant::now() };
            auth.preauth.user_ids.insert(addr, item);
        };
        preauthenticate();
        assert!(check(&w, &remote, 2, "192.0.2.5").is_err());
        assert!(check(&w, &challenge, 3, "192.0.2.5").is_err());
        assert!(matches!(check(&w, &challenge, 2, "192.0.2.6"), Err(Refusal::Kicked { .. })));
        // The preauthentication counts once.
        preauthenticate();
        t["ExpirationTime"] = json!("2000-01-01T00:00:00Z");
        assert_eq!(
            check(&response(&t), &challenge, 2, "192.0.2.5").err(),
            Some(rejected("expired token used for Authentication", Some("abc@steam")))
        );
        let mut damaged = w.as_slice().to_vec();
        *damaged.last_mut().unwrap() ^= 1;
        assert!(auth
            .verify(
                Response::read(&mut NetworkReader::new(&damaged)).unwrap(),
                &challenge,
                2,
                addr,
                "192.0.2.5"
            )
            .is_err());
        preauthenticate();
        let accepted = check(&w, &challenge, 2, "192.0.2.5").unwrap();
        assert!(accepted.do_not_track);
        assert_eq!(accepted.synced, hash_id("abc@steam"));
        assert_eq!(accepted.nick.as_deref(), Ok("Jo"));
        assert_eq!(accepted.mute_notices, Mutes(4));
        assert_eq!(accepted.mutes, Mutes(0));
        assert!(matches!(
            accepted.badge,
            Ok(Some(Badge {
                signed: Some(_),
                hidden: false,
                ..
            }))
        ));
        let claims = accepted.badge.unwrap().unwrap().claims;
        let permissions = crate::permissions::Permissions::load(&Default::default());
        assert_eq!(
            crate::permissions::access(permissions.global(&claims, false)),
            (true, true)
        );
        let public = challenge
            .secret
            .public_key()
            .to_public_key_pem(LineEnding::CRLF)
            .unwrap();
        assert_eq!(accepted.key, remote.derive(&public).unwrap());
        assert!(!auth.preauth.user_ids.contains_key(&addr));
    }
}
